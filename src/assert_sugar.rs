//! Class-level `assert` restoration (ADR 0030 §3).
//!
//! Recognition is atomic per classfile: the synthetic field, its `<clinit>`
//! store, every guard and every detail overload must all match before any body
//! is rewritten. A miss leaves the whole class desugared, silently.

use crate::ir::body::{Body, Expr, ExprKind, LValue, Stmt};
use crate::ir::table::{TypeTable, TypeVarId};
use crate::ir::value::LocalId;
use crate::ir::walk;
use crate::model::{
    AccessFlags, BinOpKind, ClassFile, Constant, InvokeKind, Primitive, TypeRef, UnOpKind,
};

const ASSERTION_FIELD: &str = "$assertionsDisabled";

/// Restore every recognized assert guard of `class` in `bodies` (including the
/// `<clinit>` body and nested lambda bodies), then remove the matching
/// `<clinit>` store. All or nothing: the candidate edit is built on a clone and
/// committed only after a final scan proves no reference to the field remains.
pub(crate) fn restore(class: &ClassFile, bodies: &mut [Option<Body>]) {
    if !has_assertion_field(class) {
        return;
    }
    let Some(clinit_index) = class
        .methods
        .iter()
        .position(|method| &*method.name == "<clinit>")
    else {
        return;
    };
    let Some(clinit_body) = bodies.get(clinit_index).and_then(Option::as_ref) else {
        return;
    };
    let Some(store_index) = prove_clinit_store(class, clinit_body) else {
        return;
    };
    let mut trial = bodies.to_vec();
    let Some(trial_clinit) = trial.get_mut(clinit_index).and_then(Option::as_mut) else {
        return;
    };
    if !remove_clinit_store(trial_clinit, class, store_index) {
        return;
    }
    for body in trial.iter_mut().flatten() {
        rewrite_body(body, class);
    }
    for body in trial.iter().flatten() {
        if body_uses_assertion_field(body, class) {
            return;
        }
    }
    for (slot, body) in bodies.iter_mut().zip(trial) {
        *slot = body;
    }
}

fn has_assertion_field(class: &ClassFile) -> bool {
    class.fields.iter().any(|field| {
        &*field.name == ASSERTION_FIELD
            && field.desc == TypeRef::boolean()
            && field
                .flags
                .contains(AccessFlags::STATIC | AccessFlags::FINAL | AccessFlags::SYNTHETIC)
    })
}

fn is_assertion_field_get(expr: &Expr, class: &ClassFile) -> bool {
    matches!(
        &expr.kind,
        ExprKind::FieldGet {
            owner,
            name,
            desc,
            is_static: true,
            ..
        } if owner == &class.this_class
            && &**name == ASSERTION_FIELD
            && *desc == TypeRef::boolean()
    )
}

fn is_not_field_guard(expr: &Expr, class: &ClassFile) -> bool {
    matches!(
        &expr.kind,
        ExprKind::UnOp {
            op: UnOpKind::Not,
            value,
        } if is_assertion_field_get(value, class)
    )
}

fn is_assertion_field_store(target: &LValue, class: &ClassFile) -> bool {
    matches!(
        target,
        LValue::Field {
            target: None,
            owner,
            name,
            desc,
            is_static: true,
        } if owner == &class.this_class
            && &**name == ASSERTION_FIELD
            && *desc == TypeRef::boolean()
    )
}

fn lvalue_uses_assertion_field(target: &LValue, class: &ClassFile) -> bool {
    matches!(
        target,
        LValue::Field {
            owner,
            name,
            desc,
            is_static: true,
            ..
        } if owner == &class.this_class
            && &**name == ASSERTION_FIELD
            && *desc == TypeRef::boolean()
    )
}

fn prove_clinit_store(class: &ClassFile, body: &Body) -> Option<usize> {
    let Stmt::Seq(items) = &body.root else {
        return None;
    };
    let mut found = None;
    for (index, stmt) in items.iter().enumerate() {
        let Stmt::Assign {
            target,
            op: None,
            value,
        } = stmt
        else {
            continue;
        };
        if !is_assertion_field_store(target, class) {
            continue;
        }
        if found.is_some() {
            return None;
        }
        if !prove_negated_desired_status(class, body, value, 4) {
            return None;
        }
        found = Some(index);
    }
    found
}

fn prove_negated_desired_status(class: &ClassFile, body: &Body, expr: &Expr, depth: u32) -> bool {
    if depth == 0 {
        return false;
    }
    match &expr.kind {
        ExprKind::UnOp {
            op: UnOpKind::Not,
            value,
        } => prove_desired_status_call(class, body, value, depth - 1),
        ExprKind::Local(local) => unique_local_value(body, *local)
            .is_some_and(|value| prove_negated_desired_status(class, body, &value, depth - 1)),
        _ => false,
    }
}

fn prove_desired_status_call(class: &ClassFile, body: &Body, expr: &Expr, depth: u32) -> bool {
    if depth == 0 {
        return false;
    }
    match &expr.kind {
        ExprKind::Invoke {
            kind: InvokeKind::Virtual,
            owner,
            name,
            desc,
            args,
        } => {
            owner.as_str() == "java/lang/Class"
                && &**name == "desiredAssertionStatus"
                && desc.params.is_empty()
                && desc.ret == TypeRef::boolean()
                && args.len() == 1
                && is_class_literal(class, &args[0])
        }
        ExprKind::Local(local) => unique_local_value(body, *local)
            .is_some_and(|value| prove_desired_status_call(class, body, &value, depth - 1)),
        _ => false,
    }
}

fn is_class_literal(class: &ClassFile, expr: &Expr) -> bool {
    matches!(
        &expr.kind,
        ExprKind::Const(Constant::Class(ty))
            if *ty == TypeRef::Class(class.this_class.clone())
    )
}

fn unique_local_value(body: &Body, target: LocalId) -> Option<Expr> {
    let mut count = 0u32;
    let mut value = None;
    walk::for_each_stmt(&body.root, &mut |stmt| match stmt {
        Stmt::VarDecl {
            local,
            init: Some(init),
            ..
        } if *local == target => {
            count = count.saturating_add(1);
            value = Some(init.clone());
        }
        Stmt::Assign {
            target: LValue::Local(local),
            op,
            value: assigned,
        } if *local == target => {
            count = count.saturating_add(1);
            if op.is_none() {
                value = Some(assigned.clone());
            } else {
                value = None;
            }
        }
        _ => {}
    });
    if count == 1 {
        value
    } else {
        None
    }
}

fn remove_clinit_store(body: &mut Body, class: &ClassFile, index: usize) -> bool {
    let Stmt::Seq(items) = &mut body.root else {
        return false;
    };
    let Some(stmt) = items.get(index) else {
        return false;
    };
    let matches_store = matches!(
        stmt,
        Stmt::Assign {
            target,
            op: None,
            ..
        } if is_assertion_field_store(target, class)
    );
    if !matches_store {
        return false;
    }
    items.remove(index);
    true
}

struct Guard {
    cond: Expr,
    detail: Option<Expr>,
    failure_is_then: bool,
}

fn rewrite_body(body: &mut Body, class: &ClassFile) {
    let Body { root, types, .. } = body;
    rewrite_stmt(root, types, class);
}

fn rewrite_stmt(stmt: &mut Stmt, types: &TypeTable, class: &ClassFile) {
    if let Stmt::Seq(items) = stmt {
        let old = std::mem::take(items);
        let mut out = Vec::new();
        for item in old {
            rewrite_item(item, types, class, &mut out);
        }
        *items = out;
        return;
    }
    let old = std::mem::replace(stmt, Stmt::Empty);
    let mut out = Vec::new();
    rewrite_item(old, types, class, &mut out);
    *stmt = match out.len() {
        0 => Stmt::Empty,
        1 => match out.pop() {
            Some(only) => only,
            None => Stmt::Empty,
        },
        _ => Stmt::Seq(out),
    };
}

fn rewrite_item(stmt: Stmt, types: &TypeTable, class: &ClassFile, out: &mut Vec<Stmt>) {
    match stmt {
        Stmt::Seq(items) => {
            let mut rewritten = Vec::new();
            for item in items {
                rewrite_item(item, types, class, &mut rewritten);
            }
            out.push(Stmt::Seq(rewritten));
        }
        Stmt::Empty => out.push(Stmt::Empty),
        Stmt::If { cond, then_, else_ } => {
            if let Some(plan) = match_guard(&cond, &then_, &else_, class, types) {
                let mut cond_expr = plan.cond;
                rewrite_expr_lambdas(&mut cond_expr, class);
                let mut detail_expr = plan.detail;
                if let Some(detail) = &mut detail_expr {
                    rewrite_expr_lambdas(detail, class);
                }
                out.push(Stmt::Assert {
                    cond: cond_expr,
                    detail: detail_expr,
                });
                let normal = if plan.failure_is_then {
                    else_
                } else {
                    Some(then_)
                };
                if let Some(normal) = normal {
                    match *normal {
                        Stmt::Seq(items) => {
                            for item in items {
                                rewrite_item(item, types, class, out);
                            }
                        }
                        Stmt::Empty => {}
                        other => rewrite_item(other, types, class, out),
                    }
                }
                return;
            }
            let mut cond = cond;
            rewrite_expr_lambdas(&mut cond, class);
            let mut then_ = then_;
            rewrite_stmt(&mut then_, types, class);
            let mut else_ = else_;
            if let Some(else_) = &mut else_ {
                rewrite_stmt(else_, types, class);
            }
            out.push(Stmt::If { cond, then_, else_ });
        }
        mut other => {
            for expr in walk::stmt_exprs_mut(&mut other) {
                rewrite_expr_lambdas(expr, class);
            }
            for child in walk::stmt_children_mut(&mut other) {
                rewrite_stmt(child, types, class);
            }
            out.push(other);
        }
    }
}

/// Mutable lambda-body walk used for expressions inside a statement.
fn rewrite_expr_lambdas(expr: &mut Expr, class: &ClassFile) {
    if let ExprKind::Lambda { body, .. } = &mut expr.kind {
        rewrite_body(body, class);
    }
    let children = walk::expr_children_mut(expr);
    for child in children {
        rewrite_expr_lambdas(child, class);
    }
}

fn match_guard(
    cond: &Expr,
    then_: &Stmt,
    else_: &Option<Box<Stmt>>,
    class: &ClassFile,
    types: &TypeTable,
) -> Option<Guard> {
    let then_throw = single_throw(then_);
    let else_throw = else_.as_deref().and_then(single_throw);
    let (failure_is_then, throw_expr) = match (then_throw, else_throw) {
        (Some(expr), None) => (true, expr),
        (None, Some(expr)) => (false, expr),
        _ => return None,
    };
    let detail = assertion_detail(throw_expr)?;
    let failure = if failure_is_then {
        nnf(cond, types)
    } else {
        negate_nnf(cond, types)
    };
    let cond_expr = extract_condition(&failure, class, types, cond.ty)?;
    Some(Guard {
        cond: cond_expr,
        detail,
        failure_is_then,
    })
}

fn single_throw(stmt: &Stmt) -> Option<&Expr> {
    match stmt {
        Stmt::Throw(expr) => Some(expr),
        Stmt::Seq(items) if items.len() == 1 => items.first().and_then(single_throw),
        _ => None,
    }
}

/// `Some(None)` for `()`/`()V`-style no-detail throws, `Some(Some(detail))`
/// for one of the seven one-argument overloads, `None` for anything else.
fn assertion_detail(expr: &Expr) -> Option<Option<Expr>> {
    let ExprKind::Invoke {
        kind: InvokeKind::Special,
        owner,
        name,
        desc,
        args,
    } = &expr.kind
    else {
        return None;
    };
    if owner.as_str() != "java/lang/AssertionError"
        || &**name != "<init>"
        || desc.ret != TypeRef::void()
        || args.len() != desc.params.len() + 1
    {
        return None;
    }
    let Some(Expr {
        kind: ExprKind::New(class),
        ..
    }) = args.first()
    else {
        return None;
    };
    if class.as_str() != "java/lang/AssertionError" {
        return None;
    }
    match desc.params.as_slice() {
        [] => Some(None),
        [param] if is_assertion_error_param(param) => args.get(1).cloned().map(Some),
        _ => None,
    }
}

fn is_assertion_error_param(ty: &TypeRef) -> bool {
    match ty {
        TypeRef::Class(class) => class.as_str() == "java/lang/Object",
        TypeRef::Primitive(
            Primitive::Int
            | Primitive::Long
            | Primitive::Float
            | Primitive::Double
            | Primitive::Char
            | Primitive::Boolean,
        ) => true,
        _ => false,
    }
}

fn extract_condition(
    failure: &Expr,
    class: &ClassFile,
    types: &TypeTable,
    bool_ty: TypeVarId,
) -> Option<Expr> {
    if let ExprKind::UnOp {
        op: UnOpKind::Not,
        value,
    } = &failure.kind
    {
        if is_assertion_field_get(value, class) {
            return Some(false_expr(bool_ty, failure.bci));
        }
    }
    let mut operands: Vec<&Expr> = Vec::new();
    flatten_and(failure, &mut operands);
    if operands.len() < 2 {
        return None;
    }
    let mut guard_index = None;
    for (index, operand) in operands.iter().enumerate() {
        if is_not_field_guard(operand, class) {
            if guard_index.is_some() {
                return None;
            }
            guard_index = Some(index);
        }
    }
    let guard_index = guard_index?;
    let rest: Vec<Expr> = operands
        .iter()
        .enumerate()
        .filter(|(index, _)| *index != guard_index)
        .map(|(_, operand)| (*operand).clone())
        .collect();
    if rest
        .iter()
        .any(|operand| expr_uses_assertion_field(operand, class))
    {
        return None;
    }
    let failure_cond = combine_and(rest)?;
    let source = negate_nnf(&failure_cond, types);
    if expr_uses_assertion_field(&source, class) {
        return None;
    }
    Some(source)
}

fn flatten_and<'a>(expr: &'a Expr, out: &mut Vec<&'a Expr>) {
    if let ExprKind::BinOp {
        op: BinOpKind::LogicalAnd,
        lhs,
        rhs,
    } = &expr.kind
    {
        flatten_and(lhs, out);
        flatten_and(rhs, out);
    } else {
        out.push(expr);
    }
}

fn combine_and(mut operands: Vec<Expr>) -> Option<Expr> {
    let mut iter = operands.drain(..);
    let mut acc = iter.next()?;
    for operand in iter {
        let ty = acc.ty;
        let bci = acc.bci.min(operand.bci);
        acc = Expr::new(
            ExprKind::BinOp {
                op: BinOpKind::LogicalAnd,
                lhs: Box::new(acc),
                rhs: Box::new(operand),
            },
            ty,
            bci,
        );
    }
    Some(acc)
}

fn false_expr(ty: TypeVarId, bci: u32) -> Expr {
    Expr::new(ExprKind::Const(Constant::Boolean(false)), ty, bci)
}

fn nnf(expr: &Expr, types: &TypeTable) -> Expr {
    match &expr.kind {
        ExprKind::UnOp {
            op: UnOpKind::Not,
            value,
        } => negate_nnf(value, types),
        ExprKind::BinOp {
            op: BinOpKind::LogicalAnd,
            lhs,
            rhs,
        } => logical_binop(
            BinOpKind::LogicalAnd,
            nnf(lhs, types),
            nnf(rhs, types),
            expr,
        ),
        ExprKind::BinOp {
            op: BinOpKind::LogicalOr,
            lhs,
            rhs,
        } => logical_binop(BinOpKind::LogicalOr, nnf(lhs, types), nnf(rhs, types), expr),
        _ => expr.clone(),
    }
}

fn negate_nnf(expr: &Expr, types: &TypeTable) -> Expr {
    match &expr.kind {
        ExprKind::UnOp {
            op: UnOpKind::Not,
            value,
        } => nnf(value, types),
        ExprKind::BinOp {
            op: BinOpKind::LogicalAnd,
            lhs,
            rhs,
        } => logical_binop(
            BinOpKind::LogicalOr,
            negate_nnf(lhs, types),
            negate_nnf(rhs, types),
            expr,
        ),
        ExprKind::BinOp {
            op: BinOpKind::LogicalOr,
            lhs,
            rhs,
        } => logical_binop(
            BinOpKind::LogicalAnd,
            negate_nnf(lhs, types),
            negate_nnf(rhs, types),
            expr,
        ),
        ExprKind::BinOp { op, lhs, rhs } => match flip_comparison(*op, lhs, rhs, types) {
            Some(flipped) => Expr::new(
                ExprKind::BinOp {
                    op: flipped,
                    lhs: lhs.clone(),
                    rhs: rhs.clone(),
                },
                expr.ty,
                expr.bci,
            ),
            None => not_expr(expr.clone(), expr.ty, expr.bci),
        },
        _ => not_expr(expr.clone(), expr.ty, expr.bci),
    }
}

fn logical_binop(op: BinOpKind, lhs: Expr, rhs: Expr, original: &Expr) -> Expr {
    Expr::new(
        ExprKind::BinOp {
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
        },
        original.ty,
        original.bci,
    )
}

fn not_expr(inner: Expr, ty: TypeVarId, bci: u32) -> Expr {
    Expr::new(
        ExprKind::UnOp {
            op: UnOpKind::Not,
            value: Box::new(inner),
        },
        ty,
        bci,
    )
}

fn flip_comparison(op: BinOpKind, lhs: &Expr, rhs: &Expr, types: &TypeTable) -> Option<BinOpKind> {
    match op {
        BinOpKind::Eq => Some(BinOpKind::Ne),
        BinOpKind::Ne => Some(BinOpKind::Eq),
        BinOpKind::Lt | BinOpKind::Le | BinOpKind::Gt | BinOpKind::Ge
            if ordered_flip_is_exact(lhs, rhs, types) =>
        {
            Some(match op {
                BinOpKind::Lt => BinOpKind::Ge,
                BinOpKind::Le => BinOpKind::Gt,
                BinOpKind::Gt => BinOpKind::Le,
                _ => BinOpKind::Lt,
            })
        }
        _ => None,
    }
}

fn ordered_flip_is_exact(lhs: &Expr, rhs: &Expr, types: &TypeTable) -> bool {
    let floating = |expr: &Expr| {
        matches!(
            types.resolved(expr.ty),
            TypeRef::Primitive(Primitive::Float | Primitive::Double) | TypeRef::Unknown
        )
    };
    !floating(lhs) && !floating(rhs)
}

fn body_uses_assertion_field(body: &Body, class: &ClassFile) -> bool {
    let mut found = false;
    walk::for_each_stmt(&body.root, &mut |stmt| {
        if found {
            return;
        }
        if let Stmt::Assign { target, .. } = stmt {
            if lvalue_uses_assertion_field(target, class) {
                found = true;
                return;
            }
        }
        for expr in walk::stmt_exprs(stmt) {
            if expr_uses_assertion_field(expr, class) {
                found = true;
                return;
            }
        }
    });
    found
}

fn expr_uses_assertion_field(expr: &Expr, class: &ClassFile) -> bool {
    let mut found = false;
    walk::for_each_expr_deep(expr, &mut |candidate| {
        if found {
            return;
        }
        if is_assertion_field_get(candidate, class) {
            found = true;
            return;
        }
        if let ExprKind::Lambda { body, .. } = &candidate.kind {
            if body_uses_assertion_field(body, class) {
                found = true;
            }
        }
    });
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::body::Body;
    use crate::model::{ClassRef, FieldInfo, MethodDescriptor, MethodInfo};
    use std::sync::Arc;

    struct Fixture {
        class: ClassFile,
        types: TypeTable,
        bool_ty: TypeVarId,
        int_ty: TypeVarId,
        string_ty: TypeVarId,
        ae_ty: TypeVarId,
        class_ty: TypeVarId,
    }

    impl Fixture {
        fn new() -> Self {
            let mut types = TypeTable::default();
            let bool_ty = types.add_resolved(TypeRef::boolean());
            let int_ty = types.add_resolved(TypeRef::int());
            let string_ty = types.add_resolved(TypeRef::Class(ClassRef::new("java/lang/String")));
            let ae_ty =
                types.add_resolved(TypeRef::Class(ClassRef::new("java/lang/AssertionError")));
            let class_ty = types.add_resolved(TypeRef::Class(ClassRef::new("java/lang/Class")));
            let class = ClassFile {
                major: 52,
                access: AccessFlags::PUBLIC,
                this_class: ClassRef::new("demo/T"),
                super_class: Some(ClassRef::new("java/lang/Object")),
                interfaces: Vec::new(),
                signature: None,
                fields: vec![Arc::new(FieldInfo {
                    flags: AccessFlags::STATIC | AccessFlags::FINAL | AccessFlags::SYNTHETIC,
                    name: Arc::from(ASSERTION_FIELD),
                    desc: TypeRef::boolean(),
                    signature: None,
                    constant: None,
                })],
                methods: vec![
                    Arc::new(MethodInfo {
                        flags: AccessFlags::STATIC,
                        name: Arc::from("<clinit>"),
                        desc: MethodDescriptor::parse("()V").unwrap(),
                        signature: None,
                        exceptions: Vec::new(),
                        code: None,
                    }),
                    Arc::new(MethodInfo {
                        flags: AccessFlags::STATIC,
                        name: Arc::from("m"),
                        desc: MethodDescriptor::parse("(I)V").unwrap(),
                        signature: None,
                        exceptions: Vec::new(),
                        code: None,
                    }),
                ],
                inner_classes: Vec::new(),
                enclosing: None,
                source_file: None,
            };
            Self {
                class,
                types,
                bool_ty,
                int_ty,
                string_ty,
                ae_ty,
                class_ty,
            }
        }

        fn field_get(&self) -> Expr {
            Expr::new(
                ExprKind::FieldGet {
                    target: None,
                    owner: ClassRef::new("demo/T"),
                    name: Arc::from(ASSERTION_FIELD),
                    desc: TypeRef::boolean(),
                    is_static: true,
                },
                self.bool_ty,
                0,
            )
        }

        fn int_const(&self, value: i32) -> Expr {
            Expr::new(ExprKind::Const(Constant::Int(value)), self.int_ty, 0)
        }

        fn desired_status(&self) -> Expr {
            let class_lit = Expr::new(
                ExprKind::Const(Constant::Class(TypeRef::Class(ClassRef::new("demo/T")))),
                self.class_ty,
                0,
            );
            let call = Expr::new(
                ExprKind::Invoke {
                    kind: InvokeKind::Virtual,
                    owner: ClassRef::new("java/lang/Class"),
                    name: Arc::from("desiredAssertionStatus"),
                    desc: MethodDescriptor::parse("()Z").unwrap(),
                    args: vec![class_lit],
                },
                self.bool_ty,
                2,
            );
            Expr::new(
                ExprKind::UnOp {
                    op: UnOpKind::Not,
                    value: Box::new(call),
                },
                self.bool_ty,
                2,
            )
        }

        fn clinit_body(&self, store_value: Expr) -> Body {
            let local = LocalId::new(10, 0);
            Body {
                root: Stmt::Seq(vec![
                    Stmt::VarDecl {
                        local,
                        ty: self.bool_ty,
                        init: None,
                    },
                    Stmt::Assign {
                        target: LValue::Local(local),
                        op: None,
                        value: self.desired_status(),
                    },
                    Stmt::Assign {
                        target: LValue::Field {
                            target: None,
                            owner: ClassRef::new("demo/T"),
                            name: Arc::from(ASSERTION_FIELD),
                            desc: TypeRef::boolean(),
                            is_static: true,
                        },
                        op: None,
                        value: store_value,
                    },
                    Stmt::Return(None),
                ]),
                types: self.types.clone(),
                vars: crate::ir::table::VarTable::default(),
            }
        }

        fn clinit_with_local_store(&self) -> Body {
            self.clinit_body(Expr::new(
                ExprKind::Local(LocalId::new(10, 0)),
                self.bool_ty,
                2,
            ))
        }

        fn throw_assertion(&self, detail: Option<Expr>, desc: &str) -> Stmt {
            let mut args = vec![Expr::new(
                ExprKind::New(ClassRef::new("java/lang/AssertionError")),
                self.ae_ty,
                10,
            )];
            if let Some(detail) = detail {
                args.push(detail);
            }
            Stmt::Throw(Expr::new(
                ExprKind::Invoke {
                    kind: InvokeKind::Special,
                    owner: ClassRef::new("java/lang/AssertionError"),
                    name: Arc::from("<init>"),
                    desc: MethodDescriptor::parse(desc).unwrap(),
                    args,
                },
                self.ae_ty,
                12,
            ))
        }

        fn guard(&self, cond_rest: Expr, detail: Option<Expr>, ctor: &str) -> Stmt {
            let cond = Expr::new(
                ExprKind::BinOp {
                    op: BinOpKind::LogicalAnd,
                    lhs: Box::new(Expr::new(
                        ExprKind::UnOp {
                            op: UnOpKind::Not,
                            value: Box::new(self.field_get()),
                        },
                        self.bool_ty,
                        0,
                    )),
                    rhs: Box::new(cond_rest),
                },
                self.bool_ty,
                0,
            );
            Stmt::If {
                cond,
                then_: Box::new(Stmt::Seq(vec![self.throw_assertion(detail, ctor)])),
                else_: Some(Box::new(Stmt::Seq(vec![Stmt::Return(None)]))),
            }
        }

        fn method_body(&self, root: Stmt) -> Body {
            Body {
                root,
                types: self.types.clone(),
                vars: crate::ir::table::VarTable::default(),
            }
        }
    }

    #[test]
    fn restores_no_detail_and_detail_guards_and_removes_the_store() {
        let f = Fixture::new();
        let le = Expr::new(
            ExprKind::BinOp {
                op: BinOpKind::Le,
                lhs: Box::new(Expr::new(ExprKind::Local(LocalId::new(0, 0)), f.int_ty, 0)),
                rhs: Box::new(f.int_const(0)),
            },
            f.bool_ty,
            7,
        );
        let detail = Expr::new(
            ExprKind::Const(Constant::String(Arc::from("bad"))),
            f.string_ty,
            14,
        );
        let body = f.method_body(Stmt::Seq(vec![
            f.guard(le.clone(), None, "()V"),
            f.guard(le, Some(detail), "(Ljava/lang/Object;)V"),
        ]));
        let mut bodies = vec![Some(f.clinit_with_local_store()), Some(body)];
        restore(&f.class, &mut bodies);
        let clinit = bodies[0].as_ref().unwrap();
        assert!(!body_uses_assertion_field(clinit, &f.class));
        let method = bodies[1].as_ref().unwrap();
        assert!(!body_uses_assertion_field(method, &f.class));
        let Stmt::Seq(items) = &method.root else {
            panic!("expected seq");
        };
        let asserts: Vec<&Stmt> = items
            .iter()
            .filter(|item| matches!(item, Stmt::Assert { .. }))
            .collect();
        assert_eq!(asserts.len(), 2);
        let Stmt::Assert { cond, detail } = asserts[0] else {
            panic!("expected assert");
        };
        assert!(detail.is_none());
        assert!(matches!(
            cond.kind,
            ExprKind::BinOp {
                op: BinOpKind::Gt,
                ..
            }
        ));
        let Stmt::Assert { detail, .. } = asserts[1] else {
            panic!("expected detail assert");
        };
        assert!(matches!(
            detail.as_ref().map(|d| &d.kind),
            Some(ExprKind::Const(Constant::String(_)))
        ));
    }

    #[test]
    fn guard_only_becomes_assert_false() {
        let f = Fixture::new();
        let guard = Stmt::If {
            cond: Expr::new(
                ExprKind::UnOp {
                    op: UnOpKind::Not,
                    value: Box::new(f.field_get()),
                },
                f.bool_ty,
                0,
            ),
            then_: Box::new(Stmt::Seq(vec![f.throw_assertion(None, "()V")])),
            else_: Some(Box::new(Stmt::Seq(vec![Stmt::Return(None)]))),
        };
        let mut bodies = vec![
            Some(f.clinit_with_local_store()),
            Some(f.method_body(Stmt::Seq(vec![guard]))),
        ];
        restore(&f.class, &mut bodies);
        let method = bodies[1].as_ref().unwrap();
        let Stmt::Seq(items) = &method.root else {
            panic!("expected seq");
        };
        let Stmt::Assert { cond, detail } = &items[0] else {
            panic!("expected assert");
        };
        assert!(detail.is_none());
        assert!(matches!(
            cond.kind,
            ExprKind::Const(Constant::Boolean(false))
        ));
    }

    #[test]
    fn one_unrecognized_read_keeps_the_whole_class_desugared() {
        let f = Fixture::new();
        let le = Expr::new(
            ExprKind::BinOp {
                op: BinOpKind::Le,
                lhs: Box::new(Expr::new(ExprKind::Local(LocalId::new(0, 0)), f.int_ty, 0)),
                rhs: Box::new(f.int_const(0)),
            },
            f.bool_ty,
            7,
        );
        let valid = f.guard(le, None, "()V");
        let bad = Stmt::Expr(f.field_get());
        let original = vec![
            Some(f.clinit_with_local_store()),
            Some(f.method_body(Stmt::Seq(vec![valid, bad]))),
        ];
        let mut bodies = original.clone();
        restore(&f.class, &mut bodies);
        assert_eq!(bodies, original);
    }

    #[test]
    fn wrong_store_shape_or_missing_synthetic_flag_keeps_desugared() {
        let f = Fixture::new();
        let le = Expr::new(
            ExprKind::BinOp {
                op: BinOpKind::Le,
                lhs: Box::new(Expr::new(ExprKind::Local(LocalId::new(0, 0)), f.int_ty, 0)),
                rhs: Box::new(f.int_const(0)),
            },
            f.bool_ty,
            7,
        );
        let guard = f.guard(le, None, "()V");
        let original = vec![
            Some(f.clinit_body(Expr::new(
                ExprKind::Const(Constant::Boolean(true)),
                f.bool_ty,
                2,
            ))),
            Some(f.method_body(Stmt::Seq(vec![guard.clone()]))),
        ];
        let mut bodies = original.clone();
        restore(&f.class, &mut bodies);
        assert_eq!(bodies, original);

        let mut class = f.class.clone();
        class.fields = vec![Arc::new(FieldInfo {
            flags: AccessFlags::STATIC | AccessFlags::FINAL,
            name: Arc::from(ASSERTION_FIELD),
            desc: TypeRef::boolean(),
            signature: None,
            constant: None,
        })];
        let mut bodies = original.clone();
        restore(&class, &mut bodies);
        assert_eq!(bodies, original);
    }

    #[test]
    fn unsupported_detail_overload_keeps_the_whole_class_desugared() {
        let f = Fixture::new();
        let le = Expr::new(
            ExprKind::BinOp {
                op: BinOpKind::Le,
                lhs: Box::new(Expr::new(ExprKind::Local(LocalId::new(0, 0)), f.int_ty, 0)),
                rhs: Box::new(f.int_const(0)),
            },
            f.bool_ty,
            7,
        );
        let detail = Expr::new(
            ExprKind::Const(Constant::String(Arc::from("bad"))),
            f.string_ty,
            14,
        );
        let guard = f.guard(le, Some(detail), "(Ljava/lang/String;)V");
        let original = vec![
            Some(f.clinit_with_local_store()),
            Some(f.method_body(Stmt::Seq(vec![guard]))),
        ];
        let mut bodies = original.clone();
        restore(&f.class, &mut bodies);
        assert_eq!(bodies, original);
    }

    #[test]
    fn nested_lambda_body_guards_are_restored_too() {
        let f = Fixture::new();
        let le = Expr::new(
            ExprKind::BinOp {
                op: BinOpKind::Le,
                lhs: Box::new(Expr::new(ExprKind::Local(LocalId::new(0, 0)), f.int_ty, 0)),
                rhs: Box::new(f.int_const(0)),
            },
            f.bool_ty,
            7,
        );
        let lambda_body = f.method_body(Stmt::Seq(vec![f.guard(le, None, "()V")]));
        let mut types = f.types.clone();
        let fn_ty = types.add_resolved(TypeRef::Class(ClassRef::new("demo/Fn")));
        let lambda = Expr::new(
            ExprKind::Lambda {
                params: Vec::new(),
                body: Box::new(lambda_body),
                captures: Vec::new(),
                anon: None,
            },
            fn_ty,
            1,
        );
        let mut method = f.method_body(Stmt::Seq(vec![Stmt::Expr(lambda)]));
        method.types = types;
        let mut bodies = vec![Some(f.clinit_with_local_store()), Some(method)];
        restore(&f.class, &mut bodies);
        let method = bodies[1].as_ref().unwrap();
        assert!(!body_uses_assertion_field(method, &f.class));
        let Stmt::Seq(items) = &method.root else {
            panic!("expected seq");
        };
        let Stmt::Expr(lambda) = &items[0] else {
            panic!("expected lambda");
        };
        let ExprKind::Lambda { body, .. } = &lambda.kind else {
            panic!("expected lambda body");
        };
        let Stmt::Seq(inner) = &body.root else {
            panic!("expected inner seq");
        };
        assert!(matches!(inner[0], Stmt::Assert { .. }));
    }
}
