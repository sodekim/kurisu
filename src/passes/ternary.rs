//! Fold a two-arm value diamond back into `?:` when the shape is unique.
//!
//! Convert lowers a conditional-expression stack phi into a temporary plus one
//! assignment per arm. This pass recognizes exactly that shape. A diamond whose
//! arms do more than one assignment, or assign different locals, is left as
//! `if`/`else` (the golden failure path).

use crate::diag::PassStats;
use crate::ir::body::{Body, Expr, ExprKind, LValue, Stmt};
use crate::ir::table::{TypeTable, TypeVarId, VarTable};
use crate::ir::value::LocalId;
use crate::model::{Constant, Ctx, TypeRef};

use super::short_circuit::negate;

pub(crate) fn run(body: &mut Body, _ctx: &dyn Ctx) -> PassStats {
    let mut stats = PassStats::default();
    rewrite(&mut body.root, &mut stats, &mut body.types, &body.vars);
    simplify_seq(&mut body.root);
    stats
}

fn rewrite(stmt: &mut Stmt, stats: &mut PassStats, types: &mut TypeTable, vars: &VarTable) {
    match stmt {
        Stmt::Seq(items) => {
            for item in items {
                rewrite(item, stats, types, vars);
            }
        }
        Stmt::If { cond, then_, else_ } => {
            rewrite(then_, stats, types, vars);
            if let Some(else_) = else_ {
                rewrite(else_, stats, types, vars);
            }
            if let Some(assign) = fold_if(cond, then_, else_, types, vars) {
                *stmt = assign;
                stats.rewritten = stats.rewritten.saturating_add(1);
                stats.changed = true;
            }
        }
        Stmt::Switch { cases, default, .. } => {
            for case in cases {
                for stmt in &mut case.body {
                    rewrite(stmt, stats, types, vars);
                }
            }
            if let Some(default) = default {
                rewrite(default, stats, types, vars);
            }
        }
        Stmt::While { body, .. }
        | Stmt::DoWhile { body, .. }
        | Stmt::Labeled { body, .. }
        | Stmt::Synchronized { body, .. } => rewrite(body, stats, types, vars),
        Stmt::For {
            init, update, body, ..
        } => {
            for stmt in init.iter_mut().chain(update.iter_mut()) {
                rewrite(stmt, stats, types, vars);
            }
            rewrite(body, stats, types, vars);
        }
        Stmt::ForEach { body, .. } => rewrite(body, stats, types, vars),
        _ => {}
    }
}

fn fold_if(
    cond: &Expr,
    then_: &Stmt,
    else_: &Option<Box<Stmt>>,
    types: &mut TypeTable,
    vars: &VarTable,
) -> Option<Stmt> {
    let Some(else_) = else_ else {
        return None;
    };
    let (then_local, then_value) = single_assign(then_)?;
    let (else_local, else_value) = single_assign(else_)?;
    if then_local != else_local {
        return None;
    }
    if let Some(folded) = boolean_shortcut(cond, &then_value, &else_value, types) {
        return Some(Stmt::Assign {
            target: LValue::Local(then_local),
            op: None,
            value: folded,
        });
    }
    let ty = ternary_type(types, vars, then_local);
    Some(Stmt::Assign {
        target: LValue::Local(then_local),
        op: None,
        value: ternary(cond.clone(), then_value, else_value, ty),
    })
}

/// The Ternary's own `TypeVar` (ADR 0023 §2). Its seed is the assigned
/// local's solved type; `Unknown` becomes an unresolved variable so the merge
/// evidence (not a fallback `int`) decides later.
fn ternary_type(types: &mut TypeTable, vars: &VarTable, local: LocalId) -> TypeVarId {
    let seed = vars
        .get(local)
        .and_then(|info| types.get(info.ty))
        .and_then(|var| var.resolved.clone())
        .filter(|ty| !ty.is_unknown());
    match seed {
        Some(seed) => types.add_resolved(seed),
        None => types.add(TypeRef::Unknown, TypeRef::Unknown),
    }
}

fn boolean_shortcut(
    cond: &Expr,
    then_value: &Expr,
    else_value: &Expr,
    types: &TypeTable,
) -> Option<Expr> {
    let then_true = is_bool(then_value, true);
    let then_false = is_bool(then_value, false);
    let else_true = is_bool(else_value, true);
    let else_false = is_bool(else_value, false);
    if then_true && else_false {
        return Some(cond.clone());
    }
    if then_false && else_true {
        return Some(negate(cond.clone(), types));
    }
    None
}

fn is_bool(expr: &Expr, value: bool) -> bool {
    matches!(&expr.kind, ExprKind::Const(Constant::Boolean(actual)) if *actual == value)
}

fn ternary(cond: Expr, then_: Expr, else_: Expr, ty: TypeVarId) -> Expr {
    let bci = cond.bci.min(then_.bci).min(else_.bci);
    Expr::new(
        ExprKind::Ternary {
            cond: Box::new(cond),
            then_: Box::new(then_),
            else_: Box::new(else_),
        },
        ty,
        bci,
    )
}

fn single_assign(stmt: &Stmt) -> Option<(LocalId, Expr)> {
    match stmt {
        Stmt::Seq(items) if items.len() == 1 => single_assign(&items[0]),
        Stmt::Assign {
            target: LValue::Local(local),
            op: None,
            value,
        } => Some((*local, value.clone())),
        _ => None,
    }
}

fn simplify_seq(stmt: &mut Stmt) {
    match stmt {
        Stmt::Seq(items) => {
            for item in items.iter_mut() {
                simplify_seq(item);
            }
            let mut index = 0;
            while index + 2 < items.len() {
                let pattern = matches!(
                    (&items[index], &items[index + 1], &items[index + 2]),
                    (
                        Stmt::VarDecl { init: None, .. },
                        Stmt::Assign {
                            target: LValue::Local(_),
                            ..
                        },
                        Stmt::Return(Some(Expr {
                            kind: ExprKind::Local(_),
                            ..
                        })),
                    )
                );
                if pattern {
                    let Some(local) = (match (&items[index], &items[index + 1], &items[index + 2]) {
                        (
                            Stmt::VarDecl { local, .. },
                            Stmt::Assign {
                                target: LValue::Local(target),
                                ..
                            },
                            Stmt::Return(Some(Expr {
                                kind: ExprKind::Local(used),
                                ..
                            })),
                        ) => Some((*local, *target, *used)),
                        _ => None,
                    }) else {
                        index += 1;
                        continue;
                    };
                    if local.0 == local.1
                        && local.0 == local.2
                        && items
                            .iter()
                            .map(|item| local_uses(item, local.0))
                            .sum::<u32>()
                            == 1
                    {
                        let Some(value) = (match &items[index + 1] {
                            Stmt::Assign { value, .. } => Some(value.clone()),
                            _ => None,
                        }) else {
                            index += 1;
                            continue;
                        };
                        items.splice(index..index + 3, std::iter::once(Stmt::Return(Some(value))));
                        continue;
                    }
                }
                index += 1;
            }
        }
        Stmt::If { then_, else_, .. } => {
            simplify_seq(then_);
            if let Some(else_) = else_ {
                simplify_seq(else_);
            }
        }
        Stmt::Switch { cases, default, .. } => {
            for case in cases {
                for stmt in &mut case.body {
                    simplify_seq(stmt);
                }
            }
            if let Some(default) = default {
                simplify_seq(default);
            }
        }
        Stmt::While { body, .. }
        | Stmt::DoWhile { body, .. }
        | Stmt::Labeled { body, .. }
        | Stmt::Synchronized { body, .. } => simplify_seq(body),
        Stmt::For {
            init, update, body, ..
        } => {
            for stmt in init.iter_mut().chain(update.iter_mut()) {
                simplify_seq(stmt);
            }
            simplify_seq(body);
        }
        Stmt::ForEach { body, .. } => simplify_seq(body),
        _ => {}
    }
}

fn local_uses(stmt: &Stmt, local: LocalId) -> u32 {
    match stmt {
        Stmt::LocalClass(_) => 0,
        Stmt::Seq(items) => items.iter().map(|item| local_uses(item, local)).sum(),
        Stmt::VarDecl { init, .. } => init.as_ref().map_or(0, |expr| expr_uses(expr, local)),
        Stmt::Assign { value, .. } => expr_uses(value, local),
        Stmt::CtorCall { args, .. } => args.iter().map(|arg| expr_uses(arg, local)).sum(),
        Stmt::Expr(expr) | Stmt::Return(Some(expr)) | Stmt::Throw(expr) => expr_uses(expr, local),
        Stmt::Assert { cond, detail } => {
            expr_uses(cond, local) + detail.as_ref().map_or(0, |detail| expr_uses(detail, local))
        }
        Stmt::MonitorEnter(expr) | Stmt::MonitorExit(expr) => expr_uses(expr, local),
        Stmt::Synchronized { lock, body } => expr_uses(lock, local) + local_uses(body, local),
        Stmt::If { cond, then_, else_ } => {
            expr_uses(cond, local)
                + local_uses(then_, local)
                + else_.as_ref().map_or(0, |else_| local_uses(else_, local))
        }
        Stmt::Switch {
            selector,
            cases,
            default,
        } => {
            expr_uses(selector, local)
                + cases
                    .iter()
                    .map(|case| {
                        case.body
                            .iter()
                            .map(|stmt| local_uses(stmt, local))
                            .sum::<u32>()
                    })
                    .sum::<u32>()
                + default
                    .as_ref()
                    .map_or(0, |default| local_uses(default, local))
        }
        Stmt::While { cond, body } => expr_uses(cond, local) + local_uses(body, local),
        Stmt::DoWhile { body, cond } => local_uses(body, local) + expr_uses(cond, local),
        Stmt::For {
            init,
            cond,
            update,
            body,
        } => {
            init.iter().map(|stmt| local_uses(stmt, local)).sum::<u32>()
                + cond.as_ref().map_or(0, |cond| expr_uses(cond, local))
                + update
                    .iter()
                    .map(|stmt| local_uses(stmt, local))
                    .sum::<u32>()
                + local_uses(body, local)
        }
        Stmt::ForEach { iterable, body, .. } => {
            expr_uses(iterable, local) + local_uses(body, local)
        }
        Stmt::Try {
            resources,
            body,
            catches,
            finally_,
        } => {
            resources
                .iter()
                .map(|resource| expr_uses(&resource.init, local))
                .sum::<u32>()
                + local_uses(body, local)
                + catches
                    .iter()
                    .map(|clause| local_uses(&clause.body, local))
                    .sum::<u32>()
                + finally_
                    .as_ref()
                    .map_or(0, |finally_| local_uses(finally_, local))
        }
        Stmt::Labeled { body, .. } => local_uses(body, local),
        Stmt::Break(_) | Stmt::Continue(_) => 0,
        Stmt::Return(None) | Stmt::Empty => 0,
    }
}

fn expr_uses(expr: &Expr, local: LocalId) -> u32 {
    let own = u32::from(matches!(&expr.kind, ExprKind::Local(id) if *id == local));
    let children = match &expr.kind {
        ExprKind::NewAnon { args, .. } => args.iter().map(|arg| expr_uses(arg, local)).sum(),
        ExprKind::Capture { .. } => 0,
        ExprKind::FieldGet { target, .. } => {
            target.as_ref().map_or(0, |target| expr_uses(target, local))
        }
        ExprKind::ArrayLoad { array, index } => expr_uses(array, local) + expr_uses(index, local),
        ExprKind::Invoke { args, .. } => args.iter().map(|arg| expr_uses(arg, local)).sum(),
        ExprKind::NewArray { dims, .. } | ExprKind::ArrayInit { values: dims, .. } => {
            dims.iter().map(|dim| expr_uses(dim, local)).sum()
        }
        ExprKind::Cast { value, .. }
        | ExprKind::UnOp { value, .. }
        | ExprKind::InstanceOf { value, .. }
        | ExprKind::Length(value) => expr_uses(value, local),
        ExprKind::BinOp { lhs, rhs, .. } => expr_uses(lhs, local) + expr_uses(rhs, local),
        ExprKind::Ternary { cond, then_, else_ } => {
            expr_uses(cond, local) + expr_uses(then_, local) + expr_uses(else_, local)
        }
        ExprKind::Lambda { captures, .. } => captures
            .iter()
            .map(|capture| expr_uses(capture, local))
            .sum(),
        ExprKind::MethodRef { receiver, .. } => receiver
            .as_ref()
            .map_or(0, |receiver| expr_uses(receiver, local)),
        ExprKind::Const(_) | ExprKind::Local(_) | ExprKind::New(_) | ExprKind::OuterThis { .. } => {
            0
        }
    };
    own + children
}

#[allow(dead_code)]
fn _type_ref(_: &TypeRef) {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::body::{Body, LValue, Stmt};
    use crate::ir::table::{TypeTable, TypeVarId, VarTable};
    use crate::model::{AccessFlags, ClassFile, ClassRef};

    fn ctx() -> ClassFile {
        ClassFile {
            major: 52,
            signature: None,
            access: AccessFlags::PUBLIC,
            this_class: ClassRef::new("T"),
            super_class: Some(ClassRef::new("java/lang/Object")),
            interfaces: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            inner_classes: Vec::new(),
            enclosing: None,
            source_file: None,
        }
    }

    fn expr(local: LocalId, ty: TypeVarId, bci: u32) -> Expr {
        Expr::new(ExprKind::Local(local), ty, bci)
    }

    fn assign(target: LocalId, value: Expr) -> Stmt {
        Stmt::Assign {
            target: LValue::Local(target),
            op: None,
            value,
        }
    }

    fn body(root: Stmt, types: TypeTable) -> Body {
        Body {
            root,
            types,
            vars: VarTable::default(),
        }
    }

    #[test]
    fn two_single_assignment_arms_fold_to_ternary() {
        let mut types = TypeTable::default();
        let bool_ty = types.add_resolved(TypeRef::boolean());
        let int_ty = types.add_resolved(TypeRef::int());
        let target = LocalId::new(3, 0);
        let cond = expr(LocalId::new(0, 0), bool_ty, 1);
        let root = Stmt::Seq(vec![
            Stmt::VarDecl {
                local: target,
                ty: int_ty,
                init: None,
            },
            Stmt::If {
                cond,
                then_: Box::new(assign(target, expr(LocalId::new(1, 0), int_ty, 4))),
                else_: Some(Box::new(assign(
                    target,
                    expr(LocalId::new(2, 0), int_ty, 8),
                ))),
            },
            Stmt::Return(Some(expr(target, int_ty, 9))),
        ]);
        let mut body = body(root, types);
        body.vars.insert(crate::ir::table::VarInfo {
            local: target,
            name: Some(std::sync::Arc::from("t0")),
            ty: int_ty,
            decl_bci: Some(0),
            range: None,
            is_param: false,
            is_this: false,
            synthetic: true,
        });
        let stats = run(&mut body, &ctx());
        assert!(stats.changed);
        let ternary_ty = match &body.root {
            Stmt::Seq(items) => {
                assert_eq!(items.len(), 1);
                match &items[0] {
                    Stmt::Return(Some(Expr {
                        kind: ExprKind::Ternary { .. },
                        ty,
                        ..
                    })) => *ty,
                    other => panic!("unexpected root: {other:?}"),
                }
            }
            other => panic!("unexpected root: {other:?}"),
        };
        assert_ne!(
            ternary_ty, int_ty,
            "the Ternary gets its own TypeVar, never the assigned local's"
        );
        assert_eq!(body.types.resolved(ternary_ty), TypeRef::int());
        assert_eq!(
            body.types.resolved(int_ty),
            TypeRef::int(),
            "the assigned local keeps its own type"
        );
    }

    #[test]
    fn extra_statement_in_an_arm_keeps_if_else() {
        let mut types = TypeTable::default();
        let bool_ty = types.add_resolved(TypeRef::boolean());
        let int_ty = types.add_resolved(TypeRef::int());
        let target = LocalId::new(3, 0);
        let then_ = Stmt::Seq(vec![
            assign(target, expr(LocalId::new(1, 0), int_ty, 4)),
            Stmt::Expr(expr(LocalId::new(2, 0), int_ty, 5)),
        ]);
        let root = Stmt::If {
            cond: expr(LocalId::new(0, 0), bool_ty, 1),
            then_: Box::new(then_),
            else_: Some(Box::new(assign(
                target,
                expr(LocalId::new(2, 0), int_ty, 8),
            ))),
        };
        let original = root.clone();
        let mut body = body(root, types);
        let stats = run(&mut body, &ctx());
        assert!(!stats.changed);
        assert_eq!(body.root, original);
    }
}
