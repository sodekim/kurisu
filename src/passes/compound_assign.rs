//! Restore statement-position compound assignment: `x = x + k` becomes
//! `x += k`, and the `+1`/`-1` forms render as `x++`/`x--`.
//!
//! The pass only looks at assignment statements. A postfix increment used as a
//! value has already been split by `convert` into `y = x; x = x + 1;`, and the
//! split is preserved (ADR 0002 §6). Array/field targets are accepted only
//! when their receiver and index are stable expressions, so the rewrite cannot
//! duplicate a side effect.

use crate::diag::PassStats;
use crate::ir::body::{Body, Expr, ExprKind, LValue, Stmt};
use crate::model::{BinOpKind, Ctx};

pub(crate) fn run(body: &mut Body, _ctx: &dyn Ctx) -> PassStats {
    let mut stats = PassStats::default();
    rewrite(&mut body.root, &mut stats);
    stats
}

fn rewrite(stmt: &mut Stmt, stats: &mut PassStats) {
    match stmt {
        Stmt::Seq(items) => {
            for item in items {
                rewrite(item, stats);
            }
        }
        Stmt::If { then_, else_, .. } => {
            rewrite(then_, stats);
            if let Some(else_) = else_ {
                rewrite(else_, stats);
            }
        }
        Stmt::Switch { cases, default, .. } => {
            for case in cases {
                for stmt in &mut case.body {
                    rewrite(stmt, stats);
                }
            }
            if let Some(default) = default {
                rewrite(default, stats);
            }
        }
        Stmt::While { body, .. }
        | Stmt::DoWhile { body, .. }
        | Stmt::Labeled { body, .. }
        | Stmt::Synchronized { body, .. } => rewrite(body, stats),
        Stmt::For {
            init, update, body, ..
        } => {
            for stmt in init.iter_mut().chain(update.iter_mut()) {
                rewrite(stmt, stats);
            }
            rewrite(body, stats);
        }
        Stmt::ForEach { body, .. } => rewrite(body, stats),
        Stmt::Assign {
            target,
            op: None,
            value,
        } => {
            if let Some((op, rhs)) = compound(target, value) {
                if let Stmt::Assign {
                    op: slot, value, ..
                } = stmt
                {
                    *slot = Some(op);
                    *value = rhs;
                    stats.changed = true;
                    stats.rewritten = stats.rewritten.saturating_add(1);
                }
            }
        }
        Stmt::Assign { .. } => {}
        _ => {}
    }
}

fn compound(target: &LValue, value: &Expr) -> Option<(BinOpKind, Expr)> {
    let ExprKind::BinOp { op, lhs, rhs } = &value.kind else {
        return None;
    };
    if !is_compound(*op) {
        return None;
    }
    match target {
        LValue::Local(local) => match &lhs.kind {
            ExprKind::Local(read) if read == local => Some((*op, (**rhs).clone())),
            _ => None,
        },
        LValue::Field {
            target: receiver,
            owner,
            name,
            desc,
            is_static,
        } => {
            if !receiver.as_ref().is_none_or(is_stable) {
                return None;
            }
            let ExprKind::FieldGet {
                target: lhs_receiver,
                owner: lhs_owner,
                name: lhs_name,
                desc: lhs_desc,
                is_static: lhs_static,
            } = &lhs.kind
            else {
                return None;
            };
            if lhs_receiver.as_deref() != receiver.as_ref()
                || lhs_owner != owner
                || lhs_name != name
                || lhs_desc != desc
                || lhs_static != is_static
            {
                return None;
            }
            Some((*op, (**rhs).clone()))
        }
        LValue::Array { array, index } => {
            if !is_stable(array) || !is_stable(index) {
                return None;
            }
            let ExprKind::ArrayLoad {
                array: lhs_array,
                index: lhs_index,
            } = &lhs.kind
            else {
                return None;
            };
            if lhs_array.as_ref() != array.as_ref() || lhs_index.as_ref() != index.as_ref() {
                return None;
            }
            Some((*op, (**rhs).clone()))
        }
    }
}

fn is_compound(op: BinOpKind) -> bool {
    matches!(
        op,
        BinOpKind::Add
            | BinOpKind::Sub
            | BinOpKind::Mul
            | BinOpKind::Div
            | BinOpKind::Rem
            | BinOpKind::And
            | BinOpKind::Or
            | BinOpKind::Xor
            | BinOpKind::Shl
            | BinOpKind::Shr
            | BinOpKind::UShr
    )
}

fn is_stable(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Const(_) | ExprKind::Local(_) => true,
        ExprKind::FieldGet {
            target, is_static, ..
        } => {
            if *is_static {
                true
            } else {
                target.as_deref().is_some_and(is_stable)
            }
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::body::{Body, LValue, Stmt};
    use crate::ir::table::{TypeTable, TypeVarId, VarTable};
    use crate::ir::value::LocalId;
    use crate::model::{AccessFlags, ClassFile, ClassRef, Constant, MethodDescriptor, TypeRef};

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

    fn local(id: LocalId, ty: TypeVarId) -> Expr {
        Expr::new(ExprKind::Local(id), ty, 0)
    }

    fn add(lhs: Expr, rhs: Expr, ty: TypeVarId) -> Expr {
        Expr::new(
            ExprKind::BinOp {
                op: BinOpKind::Add,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            },
            ty,
            0,
        )
    }

    fn body(root: Stmt, types: TypeTable) -> Body {
        Body {
            root,
            types,
            vars: VarTable::default(),
        }
    }

    #[test]
    fn local_add_becomes_compound_assignment() {
        let mut types = TypeTable::default();
        let int = types.add_resolved(TypeRef::int());
        let target = LocalId::new(1, 0);
        let root = Stmt::Assign {
            target: LValue::Local(target),
            op: None,
            value: add(
                local(target, int),
                Expr::new(ExprKind::Const(Constant::Int(1)), int, 0),
                int,
            ),
        };
        let mut body = body(root, types);
        let stats = run(&mut body, &ctx());
        assert!(stats.changed);
        let Stmt::Assign { op, value, .. } = &body.root else {
            panic!("expected assignment");
        };
        assert_eq!(*op, Some(BinOpKind::Add));
        assert!(matches!(value.kind, ExprKind::Const(Constant::Int(1))));
    }

    #[test]
    fn array_increment_requires_a_stable_index() {
        let mut types = TypeTable::default();
        let int = types.add_resolved(TypeRef::int());
        let array_ty = types.add_resolved(TypeRef::Array(Box::new(TypeRef::int()), 1));
        let array = LocalId::new(2, 0);
        let base = local(array, array_ty);
        let index = Expr::new(ExprKind::Const(Constant::Int(0)), int, 0);
        let lhs = Expr::new(
            ExprKind::ArrayLoad {
                array: Box::new(base.clone()),
                index: Box::new(index.clone()),
            },
            int,
            0,
        );
        let root = Stmt::Assign {
            target: LValue::Array {
                array: Box::new(base),
                index: Box::new(index),
            },
            op: None,
            value: add(
                lhs,
                Expr::new(ExprKind::Const(Constant::Int(1)), int, 0),
                int,
            ),
        };
        let mut body = body(root, types);
        let stats = run(&mut body, &ctx());
        assert!(stats.changed);
        assert!(matches!(
            body.root,
            Stmt::Assign {
                op: Some(BinOpKind::Add),
                ..
            }
        ));
    }

    #[test]
    fn field_increment_requires_the_same_field() {
        let mut types = TypeTable::default();
        let int = types.add_resolved(TypeRef::int());
        let owner = ClassRef::new("demo/T");
        let receiver = LocalId::new(0, 0);
        let this = local(receiver, types.add_resolved(TypeRef::Class(owner.clone())));
        let target = LValue::Field {
            target: Some(this.clone()),
            owner: owner.clone(),
            name: "value".into(),
            desc: TypeRef::int(),
            is_static: false,
        };
        let read = Expr::new(
            ExprKind::FieldGet {
                target: Some(Box::new(this)),
                owner,
                name: "value".into(),
                desc: TypeRef::int(),
                is_static: false,
            },
            int,
            0,
        );
        let root = Stmt::Assign {
            target,
            op: None,
            value: add(
                read,
                Expr::new(ExprKind::Const(Constant::Int(1)), int, 0),
                int,
            ),
        };
        let mut body = body(root, types);
        let stats = run(&mut body, &ctx());
        assert!(stats.changed);
        assert!(matches!(
            body.root,
            Stmt::Assign {
                op: Some(BinOpKind::Add),
                ..
            }
        ));
    }

    #[test]
    fn value_position_increment_is_not_an_assignment_pattern() {
        let mut types = TypeTable::default();
        let int = types.add_resolved(TypeRef::int());
        let x = LocalId::new(1, 0);
        let y = LocalId::new(2, 0);
        let root = Stmt::Seq(vec![
            Stmt::VarDecl {
                local: y,
                ty: int,
                init: Some(local(x, int)),
            },
            Stmt::Assign {
                target: LValue::Local(x),
                op: None,
                value: add(
                    local(x, int),
                    Expr::new(ExprKind::Const(Constant::Int(1)), int, 0),
                    int,
                ),
            },
        ]);
        let mut body = body(root, types);
        let stats = run(&mut body, &ctx());
        assert!(stats.changed);
        let Stmt::Seq(items) = &body.root else {
            panic!("expected seq");
        };
        assert!(matches!(
            items[0],
            Stmt::VarDecl {
                init: Some(Expr {
                    kind: ExprKind::Local(_),
                    ..
                }),
                ..
            }
        ));
        assert!(matches!(
            items[1],
            Stmt::Assign {
                op: Some(BinOpKind::Add),
                ..
            }
        ));
    }

    #[allow(dead_code)]
    fn _descriptor(_: MethodDescriptor) {}
}
