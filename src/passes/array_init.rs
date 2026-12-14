//! Restore `new T[] { e0, e1, ... }` from a dimensioned allocation followed by
//! contiguous `0..n-1` stores.
//!
//! The rewrite requires a one-dimensional allocation of a constant length, a
//! contiguous run of stores with exactly those indices immediately after the
//! declaration, and store values that do not read the array being initialized.
//! Any other shape keeps `new T[n]` plus the per-element assignments (ADR
//! 0002 §6).

use crate::diag::PassStats;
use crate::ir::body::{Body, Expr, ExprKind, LValue, Stmt};
use crate::ir::value::LocalId;
use crate::model::{Constant, Ctx, TypeRef};

pub(crate) fn run(body: &mut Body, _ctx: &dyn Ctx) -> PassStats {
    let mut stats = PassStats::default();
    rewrite(&mut body.root, &mut stats);
    stats
}

fn rewrite(stmt: &mut Stmt, stats: &mut PassStats) {
    match stmt {
        Stmt::Seq(items) => {
            for item in items.iter_mut() {
                rewrite(item, stats);
            }
            fold_seq(items, stats);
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
        _ => {}
    }
}

struct Allocation {
    local: LocalId,
    ty: crate::ir::table::TypeVarId,
    elem: TypeRef,
    len: usize,
    bci: u32,
}

fn allocation(stmt: &Stmt) -> Option<Allocation> {
    let Stmt::VarDecl {
        local,
        ty,
        init:
            Some(Expr {
                kind: ExprKind::NewArray { elem, dims },
                bci,
                ..
            }),
    } = stmt
    else {
        return None;
    };
    if elem.rank() != 1 || dims.len() != 1 {
        return None;
    }
    let Expr {
        kind: ExprKind::Const(Constant::Int(len)),
        ..
    } = &dims[0]
    else {
        return None;
    };
    let len = usize::try_from(*len).ok()?;
    Some(Allocation {
        local: *local,
        ty: *ty,
        elem: elem.clone(),
        len,
        bci: *bci,
    })
}

fn array_store(stmt: &Stmt, local: LocalId) -> Option<(i32, &Expr)> {
    let Stmt::Assign {
        target: LValue::Array { array, index },
        op: None,
        value,
    } = stmt
    else {
        return None;
    };
    if !matches!(array.kind, ExprKind::Local(used) if used == local) {
        return None;
    }
    let Expr {
        kind: ExprKind::Const(Constant::Int(index)),
        ..
    } = &**index
    else {
        return None;
    };
    Some((*index, value))
}

fn fold_seq(items: &mut Vec<Stmt>, stats: &mut PassStats) {
    let mut index = 0;
    while index < items.len() {
        let Some(allocation) = allocation(&items[index]) else {
            index += 1;
            continue;
        };
        let mut values = Vec::with_capacity(allocation.len);
        let mut next = index + 1;
        while values.len() < allocation.len {
            let Some((store_index, value)) = items
                .get(next)
                .and_then(|stmt| array_store(stmt, allocation.local))
            else {
                break;
            };
            if store_index != i32::try_from(values.len()).unwrap_or(i32::MAX)
                || expr_reads(value, allocation.local)
            {
                break;
            }
            values.push(value.clone());
            next += 1;
        }
        if values.len() != allocation.len
            || items
                .get(next)
                .and_then(|stmt| array_store(stmt, allocation.local))
                .is_some()
        {
            index += 1;
            continue;
        }
        let init = Expr::new(
            ExprKind::ArrayInit {
                elem: allocation.elem,
                values,
            },
            allocation.ty,
            allocation.bci,
        );
        let Stmt::VarDecl { init: slot, .. } = &mut items[index] else {
            index += 1;
            continue;
        };
        *slot = Some(init);
        items.drain(index + 1..next);
        stats.changed = true;
        stats.rewritten = stats.rewritten.saturating_add(1);
        index += 1;
    }
}

fn expr_reads(expr: &Expr, local: LocalId) -> bool {
    match &expr.kind {
        ExprKind::NewAnon { args, .. } => args.iter().any(|arg| expr_reads(arg, local)),
        ExprKind::Capture { .. } => false,
        ExprKind::Const(_) | ExprKind::New(_) | ExprKind::OuterThis { .. } => false,
        ExprKind::Local(used) => *used == local,
        ExprKind::FieldGet { target, .. } => target
            .as_ref()
            .is_some_and(|target| expr_reads(target, local)),
        ExprKind::ArrayLoad { array, index } => {
            expr_reads(array, local) || expr_reads(index, local)
        }
        ExprKind::Invoke { args, .. } => args.iter().any(|arg| expr_reads(arg, local)),
        ExprKind::NewArray { dims, .. } => dims.iter().any(|dim| expr_reads(dim, local)),
        ExprKind::ArrayInit { values, .. } => values.iter().any(|value| expr_reads(value, local)),
        ExprKind::Cast { value, .. }
        | ExprKind::UnOp { value, .. }
        | ExprKind::InstanceOf { value, .. }
        | ExprKind::Length(value) => expr_reads(value, local),
        ExprKind::BinOp { lhs, rhs, .. } => expr_reads(lhs, local) || expr_reads(rhs, local),
        ExprKind::Ternary { cond, then_, else_ } => {
            expr_reads(cond, local) || expr_reads(then_, local) || expr_reads(else_, local)
        }
        ExprKind::Lambda { captures, .. } => {
            captures.iter().any(|capture| expr_reads(capture, local))
        }
        ExprKind::MethodRef { receiver, .. } => receiver
            .as_ref()
            .is_some_and(|receiver| expr_reads(receiver, local)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::body::Body;
    use crate::ir::table::{TypeTable, VarTable};
    use crate::ir::value::LocalId;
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

    fn store(array: LocalId, index: i32, value: Expr) -> Stmt {
        Stmt::Assign {
            target: LValue::Array {
                array: Box::new(Expr::new(ExprKind::Local(array), value.ty, 0)),
                index: Box::new(Expr::new(
                    ExprKind::Const(Constant::Int(index)),
                    value.ty,
                    0,
                )),
            },
            op: None,
            value,
        }
    }

    #[test]
    fn contiguous_stores_become_array_initializer() {
        let mut types = TypeTable::default();
        let int = types.add_resolved(TypeRef::int());
        let array_ty = types.add_resolved(TypeRef::Array(Box::new(TypeRef::int()), 1));
        let array = LocalId::new(1, 0);
        let init = Expr::new(
            ExprKind::NewArray {
                elem: TypeRef::Array(Box::new(TypeRef::int()), 1),
                dims: vec![Expr::new(ExprKind::Const(Constant::Int(2)), int, 0)],
            },
            array_ty,
            1,
        );
        let one = Expr::new(ExprKind::Const(Constant::Int(1)), int, 2);
        let two = Expr::new(ExprKind::Const(Constant::Int(2)), int, 3);
        let root = Stmt::Seq(vec![
            Stmt::VarDecl {
                local: array,
                ty: array_ty,
                init: Some(init),
            },
            store(array, 0, one),
            store(array, 1, two),
        ]);
        let mut body = Body {
            root,
            types,
            vars: VarTable::default(),
        };
        let stats = run(&mut body, &ctx());
        assert!(stats.changed);
        let Stmt::Seq(items) = &body.root else {
            panic!("expected seq");
        };
        assert_eq!(items.len(), 1);
        let Stmt::VarDecl {
            init: Some(init), ..
        } = &items[0]
        else {
            panic!("expected initialized declaration");
        };
        assert!(matches!(
            init.kind,
            ExprKind::ArrayInit { ref values, .. } if values.len() == 2
        ));
    }

    #[test]
    fn gapped_stores_keep_the_explicit_allocation() {
        let mut types = TypeTable::default();
        let int = types.add_resolved(TypeRef::int());
        let array_ty = types.add_resolved(TypeRef::Array(Box::new(TypeRef::int()), 1));
        let array = LocalId::new(1, 0);
        let init = Expr::new(
            ExprKind::NewArray {
                elem: TypeRef::Array(Box::new(TypeRef::int()), 1),
                dims: vec![Expr::new(ExprKind::Const(Constant::Int(2)), int, 0)],
            },
            array_ty,
            1,
        );
        let one = Expr::new(ExprKind::Const(Constant::Int(1)), int, 2);
        let two = Expr::new(ExprKind::Const(Constant::Int(2)), int, 3);
        let root = Stmt::Seq(vec![
            Stmt::VarDecl {
                local: array,
                ty: array_ty,
                init: Some(init),
            },
            store(array, 0, one),
            store(array, 2, two),
        ]);
        let original = root.clone();
        let mut body = Body {
            root,
            types,
            vars: VarTable::default(),
        };
        let stats = run(&mut body, &ctx());
        assert!(!stats.changed);
        assert_eq!(body.root, original);
    }
}
