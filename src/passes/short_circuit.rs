//! Fold the javac short-circuit shapes back into `&&` / `||`.
//!
//! javac lowers `a && b` to two nested guards and `a || b` to a diamond whose
//! true body is repeated. The rewrite is deliberately conservative: only the
//! two-arm/nested-if shapes below are recognized, and an arm must match
//! structurally. Anything else is left as nested `if`/`if-else` (the golden
//! failure path).

use crate::diag::PassStats;
use crate::ir::body::{Body, Expr, ExprKind, Stmt};
use crate::ir::table::TypeTable;
use crate::model::{BinOpKind, Ctx, Primitive, TypeRef, UnOpKind};

pub(crate) fn run(body: &mut Body, _ctx: &dyn Ctx) -> PassStats {
    let mut stats = PassStats::default();
    rewrite(&mut body.root, &mut stats, &body.types);
    stats
}

fn rewrite(stmt: &mut Stmt, stats: &mut PassStats, types: &TypeTable) {
    match stmt {
        Stmt::Seq(items) => {
            for item in items {
                rewrite(item, stats, types);
            }
        }
        Stmt::If { cond, then_, else_ } => {
            rewrite(then_, stats, types);
            if let Some(else_) = else_ {
                rewrite(else_, stats, types);
            }
            if fold_if(cond, then_, else_, types) {
                stats.rewritten = stats.rewritten.saturating_add(1);
                stats.changed = true;
            }
        }
        Stmt::Switch { cases, default, .. } => {
            for case in cases {
                for stmt in &mut case.body {
                    rewrite(stmt, stats, types);
                }
            }
            if let Some(default) = default {
                rewrite(default, stats, types);
            }
        }
        Stmt::While { body, .. }
        | Stmt::DoWhile { body, .. }
        | Stmt::Labeled { body, .. }
        | Stmt::Synchronized { body, .. } => rewrite(body, stats, types),
        Stmt::For {
            init, update, body, ..
        } => {
            for stmt in init.iter_mut().chain(update.iter_mut()) {
                rewrite(stmt, stats, types);
            }
            rewrite(body, stats, types);
        }
        Stmt::ForEach { body, .. } => rewrite(body, stats, types),
        _ => {}
    }
}

fn fold_if(
    cond: &mut Expr,
    then_: &mut Box<Stmt>,
    else_: &mut Option<Box<Stmt>>,
    types: &TypeTable,
) -> bool {
    // `if (A) { if (B) X }` -> `if (A && B) X` (outer else is preserved).
    if let Some(inner) = single_if(then_) {
        if inner.else_.is_none() {
            let combined = logical(BinOpKind::LogicalAnd, (*cond).clone(), inner.cond.clone());
            *cond = combined;
            **then_ = inner.then_.clone();
            return true;
        }
    }

    let Some(inner) = else_.as_deref().and_then(single_if) else {
        return false;
    };
    let inner_cond = inner.cond.clone();
    let inner_then = inner.then_.clone();
    let inner_else = inner.else_.cloned().map(Box::new);

    // `if (A) T else { if (B) T else E }` -> `if (!A && !B) E else T`.
    if let Some(inner_else) = &inner_else {
        if arm_body(then_) == arm_body(&inner_then) {
            let combined = logical(
                BinOpKind::LogicalAnd,
                negate((*cond).clone(), types),
                negate(inner_cond, types),
            );
            let new_then = inner_else.clone();
            let new_else = if arm_body(then_).is_some() {
                Some(then_.clone())
            } else {
                None
            };
            *cond = combined;
            **then_ = (*new_then).clone();
            *else_ = new_else;
            return true;
        }
        // `if (A) T else { if (B) E else T }` -> `if (A || !B) T else E`.
        if arm_body(then_) == arm_body(inner_else) {
            let combined = logical(
                BinOpKind::LogicalOr,
                (*cond).clone(),
                negate(inner_cond, types),
            );
            *cond = combined;
            *else_ = Some(Box::new(inner_then));
            return true;
        }
    }

    // `if (A) T else { if (B) T ... }` -> `if (A || B) T ...`.
    if arm_body(then_) == arm_body(&inner_then) {
        let combined = logical(BinOpKind::LogicalOr, (*cond).clone(), inner_cond);
        *cond = combined;
        *else_ = inner_else;
        return true;
    }
    false
}

struct IfParts<'a> {
    cond: &'a Expr,
    then_: &'a Stmt,
    else_: Option<&'a Stmt>,
}

fn single_if(stmt: &Stmt) -> Option<IfParts<'_>> {
    match stmt {
        Stmt::Seq(items) if items.len() == 1 => single_if(&items[0]),
        Stmt::If { cond, then_, else_ } => Some(IfParts {
            cond,
            then_,
            else_: else_.as_deref(),
        }),
        _ => None,
    }
}

fn arm_body(stmt: &Stmt) -> Option<&Stmt> {
    match stmt {
        Stmt::Seq(items) if items.is_empty() => None,
        Stmt::Seq(items) if items.len() == 1 => Some(&items[0]),
        other => Some(other),
    }
}

fn logical(op: BinOpKind, lhs: Expr, rhs: Expr) -> Expr {
    let ty = lhs.ty;
    let bci = lhs.bci.min(rhs.bci);
    Expr::new(
        ExprKind::BinOp {
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
        },
        ty,
        bci,
    )
}

pub(crate) fn negate(expr: Expr, types: &TypeTable) -> Expr {
    let ty = expr.ty;
    let bci = expr.bci;
    match expr.kind {
        ExprKind::UnOp {
            op: UnOpKind::Not,
            value,
        } => *value,
        ExprKind::BinOp { op, lhs, rhs } => {
            let flipped = match op {
                BinOpKind::Eq => Some(BinOpKind::Ne),
                BinOpKind::Ne => Some(BinOpKind::Eq),
                // `!(a < b)` is not `a >= b` when either side is NaN: both
                // are false for the plain order but the negation of a NaN
                // comparison is true. Ordered operators therefore only flip
                // when the operands provably cannot be floating point; the
                // exact form is `!(a < b)`, which the printer keeps as is.
                BinOpKind::Lt | BinOpKind::Le | BinOpKind::Gt | BinOpKind::Ge
                    if ordered_flip_is_exact(&lhs, &rhs, types) =>
                {
                    Some(match op {
                        BinOpKind::Lt => BinOpKind::Ge,
                        BinOpKind::Le => BinOpKind::Gt,
                        BinOpKind::Gt => BinOpKind::Le,
                        _ => BinOpKind::Lt,
                    })
                }
                _ => None,
            };
            match flipped {
                Some(op) => Expr::new(ExprKind::BinOp { op, lhs, rhs }, ty, bci),
                None => Expr::new(
                    ExprKind::UnOp {
                        op: UnOpKind::Not,
                        value: Box::new(Expr::new(ExprKind::BinOp { op, lhs, rhs }, ty, bci)),
                    },
                    ty,
                    bci,
                ),
            }
        }
        kind => Expr::new(
            ExprKind::UnOp {
                op: UnOpKind::Not,
                value: Box::new(Expr::new(kind, ty, bci)),
            },
            ty,
            bci,
        ),
    }
}

/// Whether `!(lhs <op> rhs)` can be written as the opposite operator. It cannot
/// for `float`/`double`, and an unresolved operand keeps the `!` form: a wrong
/// flip is silent, a redundant `!` is not.
fn ordered_flip_is_exact(lhs: &Expr, rhs: &Expr, types: &TypeTable) -> bool {
    let floating = |expr: &Expr| {
        matches!(
            types.resolved(expr.ty),
            TypeRef::Primitive(Primitive::Float | Primitive::Double) | TypeRef::Unknown
        )
    };
    !floating(lhs) && !floating(rhs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::body::{Body, LValue, Stmt};
    use crate::ir::table::{TypeTable, TypeVarId, VarTable};
    use crate::ir::value::LocalId;
    use crate::model::{AccessFlags, ClassFile, ClassRef, TypeRef};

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

    fn local(local_id: LocalId, ty: TypeVarId) -> Expr {
        Expr::new(ExprKind::Local(local_id), ty, 0)
    }

    fn assign(local: LocalId, ty: TypeVarId) -> Stmt {
        Stmt::Assign {
            target: LValue::Local(local),
            op: None,
            value: local_value(local, ty),
        }
    }

    fn local_value(local_id: LocalId, ty: TypeVarId) -> Expr {
        local(local_id, ty)
    }

    fn body(root: Stmt, types: TypeTable) -> Body {
        Body {
            root,
            types,
            vars: VarTable::default(),
        }
    }

    fn if_(cond: Expr, then_: Stmt, else_: Option<Stmt>) -> Stmt {
        Stmt::If {
            cond,
            then_: Box::new(then_),
            else_: else_.map(Box::new),
        }
    }

    #[test]
    fn nested_then_guards_fold_to_logical_and() {
        let mut types = TypeTable::default();
        let bool_ty = types.add_resolved(TypeRef::boolean());
        let target = LocalId::new(1, 0);
        let a = local(LocalId::new(0, 0), bool_ty);
        let b = local(LocalId::new(2, 0), bool_ty);
        let root = if_(
            a.clone(),
            if_(b.clone(), assign(target, bool_ty), None),
            None,
        );
        let mut body = body(root, types);
        let stats = run(&mut body, &ctx());
        assert!(stats.changed);
        match &body.root {
            Stmt::If { cond, then_, else_ } => {
                assert!(matches!(
                    &cond.kind,
                    ExprKind::BinOp {
                        op: BinOpKind::LogicalAnd,
                        ..
                    }
                ));
                assert!(else_.is_none());
                assert!(matches!(**then_, Stmt::Assign { .. }));
            }
            other => panic!("unexpected root: {other:?}"),
        }
    }

    #[test]
    fn diamond_with_repeated_true_arm_folds_to_logical_or() {
        let mut types = TypeTable::default();
        let bool_ty = types.add_resolved(TypeRef::boolean());
        let target = LocalId::new(1, 0);
        let a = local(LocalId::new(0, 0), bool_ty);
        let b = local(LocalId::new(2, 0), bool_ty);
        let then_ = assign(target, bool_ty);
        let root = if_(a, then_.clone(), Some(if_(b, Stmt::Empty, Some(then_))));
        let mut body = body(root, types);
        let stats = run(&mut body, &ctx());
        assert!(stats.changed);
        match &body.root {
            Stmt::If { cond, .. } => assert!(matches!(
                &cond.kind,
                ExprKind::BinOp {
                    op: BinOpKind::LogicalOr,
                    ..
                }
            )),
            other => panic!("unexpected root: {other:?}"),
        }
    }

    #[test]
    fn non_uniform_arms_are_left_as_nested_if() {
        let mut types = TypeTable::default();
        let bool_ty = types.add_resolved(TypeRef::boolean());
        let a = local(LocalId::new(0, 0), bool_ty);
        let b = local(LocalId::new(2, 0), bool_ty);
        let root = if_(
            a,
            Stmt::Empty,
            Some(if_(
                b,
                Stmt::Expr(local_value(LocalId::new(3, 0), bool_ty)),
                None,
            )),
        );
        let original = root.clone();
        let mut body = body(root, types);
        let stats = run(&mut body, &ctx());
        assert!(!stats.changed);
        assert_eq!(body.root, original);
    }
}
