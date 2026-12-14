//! Promote the canonical `while` shapes emitted by `convert` back to `for` and
//! enhanced `for`. Every rewrite is guarded: a loop whose init/update is not
//! separable, whose loop variable is also written in the body, or whose body
//! contains an unlabeled `continue` stays a `while` (the golden failure path).

use crate::diag::PassStats;
use crate::ir::body::{Body, Expr, ExprKind, LValue, Stmt};
use crate::ir::table::TypeTable;
use crate::ir::value::LocalId;
use crate::model::{BinOpKind, Constant, Ctx, UnOpKind};

pub(crate) fn run(body: &mut Body, _ctx: &dyn Ctx) -> PassStats {
    let mut stats = PassStats::default();
    let Body {
        root,
        types,
        vars: _,
    } = body;
    rewrite(root, types, &mut stats);
    stats
}

fn rewrite(stmt: &mut Stmt, types: &TypeTable, stats: &mut PassStats) {
    match stmt {
        Stmt::Seq(items) => {
            for item in items.iter_mut() {
                rewrite(item, types, stats);
            }
            promote_seq(items, types, stats);
        }
        Stmt::If { then_, else_, .. } => {
            rewrite(then_, types, stats);
            if let Some(else_) = else_ {
                rewrite(else_, types, stats);
            }
        }
        Stmt::While { body, .. }
        | Stmt::DoWhile { body, .. }
        | Stmt::For { body, .. }
        | Stmt::ForEach { body, .. }
        | Stmt::Labeled { body, .. }
        | Stmt::Synchronized { body, .. } => rewrite(body, types, stats),
        _ => {}
    }
}

fn promote_seq(items: &mut Vec<Stmt>, types: &TypeTable, stats: &mut PassStats) {
    let mut index = 0;
    while index < items.len() {
        if matches!(items.get(index), Some(Stmt::While { .. })) {
            if try_array_foreach(items, index, stats) {
                continue;
            }
            if try_collection_foreach(items, index, stats) {
                continue;
            }
            if try_for(items, index, types, stats) {
                continue;
            }
        }
        index += 1;
    }
}

fn try_array_foreach(items: &mut Vec<Stmt>, index: usize, stats: &mut PassStats) -> bool {
    let Some(Stmt::While { cond, .. }) = items.get(index) else {
        return false;
    };
    let Some((index_local, len_local)) = while_less_than(cond) else {
        return false;
    };
    let Some((index_index, declared_index)) = index_decl(items, index) else {
        return false;
    };
    if declared_index != index_local {
        return false;
    }
    let Some((len_index, array_local, length_expr)) = length_decl(items, index_index, len_local)
    else {
        return false;
    };
    let Some((array_index, Some(array_decl))) = array_decl(items, len_index, array_local) else {
        return false;
    };
    if used_after(items, index + 1, len_local)
        || used_after(items, index + 1, index_local)
        || used_after(items, index + 1, array_local)
    {
        return false;
    }
    let Some(Stmt::While {
        body: loop_body, ..
    }) = items.get(index)
    else {
        return false;
    };
    let Stmt::Seq(body_items) = &**loop_body else {
        return false;
    };
    if body_items.len() < 2 {
        return false;
    }
    let Some(Stmt::VarDecl {
        local: element,
        ty: element_ty,
        init: Some(init),
    }) = body_items.first()
    else {
        return false;
    };
    let Some((array, index_expr)) = array_load(init) else {
        return false;
    };
    if array != array_local || index_expr != index_local {
        return false;
    }
    let Some(last) = body_items.last() else {
        return false;
    };
    if !is_increment(last, index_local) {
        return false;
    }
    if used_after(items, index + 1, *element) {
        return false;
    }
    let element = *element;
    let element_ty = *element_ty;
    let mut remaining = body_items.clone();
    remaining.remove(0);
    remaining.pop();
    let body = Stmt::Seq(remaining);
    let iterable = match array_decl {
        Stmt::VarDecl {
            init: Some(init), ..
        } => init,
        _ => {
            let _ = length_expr;
            return false;
        }
    };
    let foreach = Stmt::ForEach {
        local: element,
        ty: element_ty,
        iterable,
        body: Box::new(body),
    };
    items.splice(array_index..=index, std::iter::once(foreach));
    stats.changed = true;
    stats.rewritten = stats.rewritten.saturating_add(1);
    true
}

fn try_collection_foreach(items: &mut Vec<Stmt>, index: usize, stats: &mut PassStats) -> bool {
    let Some(Stmt::While { cond, .. }) = items.get(index) else {
        return false;
    };
    let Some(iterator_index) = index.checked_sub(1) else {
        return false;
    };
    let Some(Stmt::VarDecl {
        local: iterator,
        init: Some(iterator_init),
        ..
    }) = items.get(iterator_index)
    else {
        return false;
    };
    let Some(receiver) = iterator_receiver(iterator_init) else {
        return false;
    };
    if !while_has_next(cond, *iterator) {
        return false;
    }
    if used_after(items, index + 1, *iterator) {
        return false;
    }
    let Some(Stmt::While {
        body: loop_body, ..
    }) = items.get(index)
    else {
        return false;
    };
    let Stmt::Seq(body_items) = &**loop_body else {
        return false;
    };
    let Some(element_decl) = body_items.first() else {
        return false;
    };
    let Stmt::VarDecl {
        local: element,
        ty: element_ty,
        init: Some(init),
    } = element_decl
    else {
        return false;
    };
    if used_after(items, index + 1, *element) {
        return false;
    }
    if replace_next(init, *iterator).is_none() {
        return false;
    }
    // Keep the element local as the enhanced-for variable. That preserves the
    // LVTT declaration (`for (T item : ...)`) instead of exposing the erased
    // `Iterator.next()` type and adding a cast inside the body.
    let remaining: Vec<Stmt> = body_items.iter().skip(1).cloned().collect();
    let body = Stmt::Seq(remaining);
    let iterable = receiver.clone();
    let foreach = Stmt::ForEach {
        local: *element,
        ty: *element_ty,
        iterable,
        body: Box::new(body),
    };
    items.splice(iterator_index..=index, std::iter::once(foreach));
    stats.changed = true;
    stats.rewritten = stats.rewritten.saturating_add(1);
    true
}

fn try_for(items: &mut Vec<Stmt>, index: usize, types: &TypeTable, stats: &mut PassStats) -> bool {
    let Some(Stmt::While {
        cond,
        body: loop_body,
    }) = items.get(index)
    else {
        return false;
    };
    let cond = cond.clone();
    let Stmt::Seq(body_items) = &**loop_body else {
        return false;
    };
    let Some(last) = body_items.last() else {
        return false;
    };
    let Some(update_local) = assigned_local(last) else {
        return false;
    };
    if !is_simple_update(last, update_local) {
        return false;
    }
    if body_items
        .iter()
        .take(body_items.len().saturating_sub(1))
        .any(|stmt| writes_local(stmt, update_local))
    {
        return false;
    }
    if body_items.iter().any(has_current_continue) {
        return false;
    }
    let mut start = index;
    while let Some(previous) = start.checked_sub(1).and_then(|i| items.get(i)) {
        match previous {
            Stmt::VarDecl { local, .. } if !used_after(items, index + 1, *local) => {
                start -= 1;
            }
            Stmt::Assign {
                target: LValue::Local(_),
                ..
            } => start -= 1,
            _ => break,
        }
    }
    if start == index {
        return false;
    }
    let mut remaining = body_items.clone();
    let update = remaining.pop();
    let Some(update) = update else {
        return false;
    };
    let body = Stmt::Seq(remaining);
    // Only the longest homogeneous suffix may enter the header: `ForInit` is
    // either one declaration list of a single type or an expression list
    // (JLS 8 §14.14.1), so a mixed prefix stays where it is.
    let split = init_split(items, start, index, types);
    let init: Vec<Stmt> = items.drain(split..index).collect();
    let for_stmt = Stmt::For {
        init,
        cond: Some(cond),
        update: vec![update],
        body: Box::new(body),
    };
    if let Some(slot) = items.get_mut(split) {
        *slot = for_stmt;
    }
    stats.changed = true;
    stats.rewritten = stats.rewritten.saturating_add(1);
    true
}

/// First index of the homogeneous suffix of `items[start..index]`.
///
/// The last candidate decides the form. A declaration extends left over the
/// declarations whose *resolved* type is equal (`TypeVarId` equality does not
/// imply equal text); anything else extends left over the non-declarations.
/// The last statement is always part of its own suffix, so the result is
/// always `< index`.
fn init_split(items: &[Stmt], start: usize, index: usize, types: &TypeTable) -> usize {
    let mut split = index.saturating_sub(1);
    match items.get(split) {
        Some(Stmt::VarDecl { ty, .. }) => {
            let ty = types.resolved(*ty);
            while split > start {
                match items.get(split - 1) {
                    Some(Stmt::VarDecl { ty: previous, .. }) if types.resolved(*previous) == ty => {
                        split -= 1;
                    }
                    _ => break,
                }
            }
        }
        _ => {
            while split > start {
                match items.get(split - 1) {
                    Some(Stmt::VarDecl { .. }) => break,
                    _ => split -= 1,
                }
            }
        }
    }
    split
}

fn while_less_than(cond: &Expr) -> Option<(LocalId, LocalId)> {
    let inner = match &cond.kind {
        ExprKind::BinOp {
            op: BinOpKind::Lt,
            lhs,
            rhs,
        } => (lhs, rhs),
        ExprKind::UnOp {
            op: UnOpKind::Not,
            value,
        } => match &value.kind {
            ExprKind::BinOp {
                op: BinOpKind::Ge,
                lhs,
                rhs,
            }
            | ExprKind::BinOp {
                op: BinOpKind::Le,
                lhs,
                rhs,
            } => (lhs, rhs),
            _ => return None,
        },
        _ => return None,
    };
    let left = local_of(inner.0)?;
    let right = local_of(inner.1)?;
    Some((left, right))
}

fn length_decl(
    items: &[Stmt],
    index_index: usize,
    len_local: LocalId,
) -> Option<(usize, LocalId, Expr)> {
    let len_index = index_index.checked_sub(1)?;
    let Stmt::VarDecl {
        local,
        init: Some(init),
        ..
    } = items.get(len_index)?
    else {
        return None;
    };
    if *local != len_local {
        return None;
    }
    let ExprKind::Length(array) = &init.kind else {
        return None;
    };
    let array_local = local_of(array)?;
    Some((len_index, array_local, init.clone()))
}

fn index_decl(items: &[Stmt], while_index: usize) -> Option<(usize, LocalId)> {
    let index_index = while_index.checked_sub(1)?;
    let Stmt::VarDecl {
        local,
        init: Some(init),
        ..
    } = items.get(index_index)?
    else {
        return None;
    };
    if !matches!(init.kind, ExprKind::Const(Constant::Int(0))) {
        return None;
    }
    Some((index_index, *local))
}

fn array_decl(
    items: &[Stmt],
    index_index: usize,
    array_local: LocalId,
) -> Option<(usize, Option<Stmt>)> {
    if let Some(array_index) = index_index.checked_sub(1) {
        if let Some(Stmt::VarDecl { local, .. }) = items.get(array_index) {
            if *local == array_local {
                return Some((array_index, items.get(array_index).cloned()));
            }
        }
    }
    Some((index_index, None))
}

fn array_load(expr: &Expr) -> Option<(LocalId, LocalId)> {
    let ExprKind::ArrayLoad { array, index } = &expr.kind else {
        return None;
    };
    Some((local_of(array)?, local_of(index)?))
}

fn is_increment(stmt: &Stmt, local: LocalId) -> bool {
    let Stmt::Assign {
        target: LValue::Local(target),
        op: _,
        value,
    } = stmt
    else {
        return false;
    };
    if *target != local {
        return false;
    }
    let ExprKind::BinOp {
        op: BinOpKind::Add,
        lhs,
        rhs,
    } = &value.kind
    else {
        return false;
    };
    local_of(lhs) == Some(local) && matches!(rhs.kind, ExprKind::Const(Constant::Int(1)))
}

fn iterator_receiver(expr: &Expr) -> Option<&Expr> {
    let ExprKind::Invoke { name, args, .. } = &expr.kind else {
        return None;
    };
    if &**name != "iterator" {
        return None;
    }
    args.first()
}

fn while_has_next(cond: &Expr, iterator: LocalId) -> bool {
    let mut expr = cond;
    let mut nots = 0;
    while let ExprKind::UnOp {
        op: UnOpKind::Not,
        value,
    } = &expr.kind
    {
        expr = value;
        nots += 1;
    }
    if nots % 2 != 0 {
        return false;
    }
    let ExprKind::Invoke { name, args, .. } = &expr.kind else {
        return false;
    };
    &**name == "hasNext" && args.first().and_then(local_of) == Some(iterator)
}

fn replace_next(expr: &Expr, iterator: LocalId) -> Option<(crate::ir::table::TypeVarId, Expr)> {
    if let ExprKind::Invoke { name, args, .. } = &expr.kind {
        if &**name == "next" && args.first().and_then(local_of) == Some(iterator) {
            return Some((
                expr.ty,
                Expr::new(ExprKind::Local(iterator), expr.ty, expr.bci),
            ));
        }
    }
    let (changed, kind) = match &expr.kind {
        ExprKind::NewAnon { .. } | ExprKind::Capture { .. } => (expr.ty, expr.kind.clone()),
        ExprKind::Cast { value, to } => {
            let (changed, value) = replace_next(value, iterator)?;
            (
                changed,
                ExprKind::Cast {
                    value: Box::new(value),
                    to: to.clone(),
                },
            )
        }
        ExprKind::Invoke {
            kind,
            owner,
            name,
            desc,
            args,
        } => {
            let mut changed = None;
            let mut new_args = Vec::with_capacity(args.len());
            for arg in args {
                match replace_next(arg, iterator) {
                    Some((ty, arg)) => {
                        changed = Some(ty);
                        new_args.push(arg);
                    }
                    None => new_args.push(arg.clone()),
                }
            }
            let changed = changed?;
            (
                changed,
                ExprKind::Invoke {
                    kind: kind.clone(),
                    owner: owner.clone(),
                    name: name.clone(),
                    desc: desc.clone(),
                    args: new_args,
                },
            )
        }
        ExprKind::FieldGet {
            target,
            owner,
            name,
            desc,
            is_static,
        } => {
            let (changed, target) = replace_next(target.as_ref()?, iterator)?;
            (
                changed,
                ExprKind::FieldGet {
                    target: Some(Box::new(target)),
                    owner: owner.clone(),
                    name: name.clone(),
                    desc: desc.clone(),
                    is_static: *is_static,
                },
            )
        }
        ExprKind::ArrayLoad { array, index } => {
            if let Some((changed, array)) = replace_next(array, iterator) {
                (
                    changed,
                    ExprKind::ArrayLoad {
                        array: Box::new(array),
                        index: index.clone(),
                    },
                )
            } else {
                let (changed, index) = replace_next(index, iterator)?;
                (
                    changed,
                    ExprKind::ArrayLoad {
                        array: array.clone(),
                        index: Box::new(index),
                    },
                )
            }
        }
        ExprKind::NewArray { elem, dims } => {
            let mut changed = None;
            let mut new_dims = Vec::with_capacity(dims.len());
            for dim in dims {
                match replace_next(dim, iterator) {
                    Some((ty, dim)) => {
                        changed = Some(ty);
                        new_dims.push(dim);
                    }
                    None => new_dims.push(dim.clone()),
                }
            }
            let changed = changed?;
            (
                changed,
                ExprKind::NewArray {
                    elem: elem.clone(),
                    dims: new_dims,
                },
            )
        }
        ExprKind::ArrayInit { elem, values } => {
            let mut changed = None;
            let mut new_values = Vec::with_capacity(values.len());
            for value in values {
                match replace_next(value, iterator) {
                    Some((ty, value)) => {
                        changed = Some(ty);
                        new_values.push(value);
                    }
                    None => new_values.push(value.clone()),
                }
            }
            let changed = changed?;
            (
                changed,
                ExprKind::ArrayInit {
                    elem: elem.clone(),
                    values: new_values,
                },
            )
        }
        ExprKind::BinOp { op, lhs, rhs } => {
            if let Some((changed, lhs)) = replace_next(lhs, iterator) {
                (
                    changed,
                    ExprKind::BinOp {
                        op: *op,
                        lhs: Box::new(lhs),
                        rhs: rhs.clone(),
                    },
                )
            } else {
                let (changed, rhs) = replace_next(rhs, iterator)?;
                (
                    changed,
                    ExprKind::BinOp {
                        op: *op,
                        lhs: lhs.clone(),
                        rhs: Box::new(rhs),
                    },
                )
            }
        }
        // A lambda body is finished IR-B and method-reference receivers are
        // creation-point values; neither is rewritten by loop shaping.
        ExprKind::Lambda { .. } | ExprKind::MethodRef { .. } => return None,
        ExprKind::UnOp { op, value } => {
            let (changed, value) = replace_next(value, iterator)?;
            (
                changed,
                ExprKind::UnOp {
                    op: *op,
                    value: Box::new(value),
                },
            )
        }
        ExprKind::InstanceOf { value, ty } => {
            let (changed, value) = replace_next(value, iterator)?;
            (
                changed,
                ExprKind::InstanceOf {
                    value: Box::new(value),
                    ty: ty.clone(),
                },
            )
        }
        ExprKind::Length(value) => {
            let (changed, value) = replace_next(value, iterator)?;
            (changed, ExprKind::Length(Box::new(value)))
        }
        ExprKind::Ternary { cond, then_, else_ } => {
            if let Some((changed, cond)) = replace_next(cond, iterator) {
                (
                    changed,
                    ExprKind::Ternary {
                        cond: Box::new(cond),
                        then_: then_.clone(),
                        else_: else_.clone(),
                    },
                )
            } else if let Some((changed, then_)) = replace_next(then_, iterator) {
                (
                    changed,
                    ExprKind::Ternary {
                        cond: cond.clone(),
                        then_: Box::new(then_),
                        else_: else_.clone(),
                    },
                )
            } else {
                let (changed, else_) = replace_next(else_, iterator)?;
                (
                    changed,
                    ExprKind::Ternary {
                        cond: cond.clone(),
                        then_: then_.clone(),
                        else_: Box::new(else_),
                    },
                )
            }
        }
        ExprKind::Const(_) | ExprKind::Local(_) | ExprKind::New(_) | ExprKind::OuterThis { .. } => {
            return None
        }
    };
    Some((changed, Expr::new(kind, expr.ty, expr.bci)))
}

fn local_of(expr: &Expr) -> Option<LocalId> {
    match &expr.kind {
        ExprKind::Local(local) => Some(*local),
        _ => None,
    }
}

fn assigned_local(stmt: &Stmt) -> Option<LocalId> {
    match stmt {
        Stmt::Assign {
            target: LValue::Local(local),
            ..
        } => Some(*local),
        _ => None,
    }
}

fn is_simple_update(stmt: &Stmt, local: LocalId) -> bool {
    match stmt {
        Stmt::Assign {
            target: LValue::Local(target),
            op: _,
            value,
        } if *target == local => matches!(
            value.kind,
            ExprKind::BinOp {
                op: BinOpKind::Add | BinOpKind::Sub,
                ..
            } | ExprKind::UnOp { .. }
        ),
        _ => false,
    }
}

/// Whether any statement from `start` on reads or writes `local`.
///
/// A write counts: a declaration promoted into a `for` header leaves scope
/// after the loop, so a later write would not compile.
fn used_after(items: &[Stmt], start: usize, local: LocalId) -> bool {
    items
        .iter()
        .skip(start)
        .any(|stmt| reads_local(stmt, local))
}

fn reads_local(stmt: &Stmt, local: LocalId) -> bool {
    match stmt {
        Stmt::LocalClass(_) => false,
        Stmt::Seq(items) => items.iter().any(|stmt| reads_local(stmt, local)),
        Stmt::VarDecl { init, .. } => init.as_ref().is_some_and(|init| expr_reads(init, local)),
        Stmt::Assign {
            target,
            op: _,
            value,
        } => lvalue_uses(target, local) || expr_reads(value, local),
        Stmt::CtorCall { args, .. } => args.iter().any(|arg| expr_reads(arg, local)),
        Stmt::Expr(expr) | Stmt::Return(Some(expr)) | Stmt::Throw(expr) => expr_reads(expr, local),
        Stmt::Assert { cond, detail } => {
            expr_reads(cond, local)
                || detail
                    .as_ref()
                    .is_some_and(|detail| expr_reads(detail, local))
        }
        Stmt::MonitorEnter(expr) | Stmt::MonitorExit(expr) => expr_reads(expr, local),
        Stmt::Synchronized { lock, body } => expr_reads(lock, local) || reads_local(body, local),
        Stmt::If { cond, then_, else_ } => {
            expr_reads(cond, local)
                || reads_local(then_, local)
                || else_
                    .as_ref()
                    .is_some_and(|else_| reads_local(else_, local))
        }
        Stmt::While { cond, body } => expr_reads(cond, local) || reads_local(body, local),
        Stmt::DoWhile { body, cond } => reads_local(body, local) || expr_reads(cond, local),
        Stmt::For {
            init,
            cond,
            update,
            body,
        } => {
            init.iter().any(|stmt| reads_local(stmt, local))
                || cond.as_ref().is_some_and(|cond| expr_reads(cond, local))
                || update.iter().any(|stmt| reads_local(stmt, local))
                || reads_local(body, local)
        }
        Stmt::ForEach { iterable, body, .. } => {
            expr_reads(iterable, local) || reads_local(body, local)
        }
        Stmt::Try {
            resources,
            body,
            catches,
            finally_,
        } => {
            resources
                .iter()
                .any(|resource| expr_reads(&resource.init, local))
                || reads_local(body, local)
                || catches
                    .iter()
                    .any(|clause| reads_local(&clause.body, local))
                || finally_
                    .as_ref()
                    .is_some_and(|finally_| reads_local(finally_, local))
        }
        Stmt::Labeled { body, .. } => reads_local(body, local),
        Stmt::Switch {
            selector,
            cases,
            default,
        } => {
            expr_reads(selector, local)
                || cases
                    .iter()
                    .any(|case| case.body.iter().any(|stmt| reads_local(stmt, local)))
                || default
                    .as_ref()
                    .is_some_and(|default| reads_local(default, local))
        }
        Stmt::Break(_) | Stmt::Continue(_) | Stmt::Return(None) | Stmt::Empty => false,
    }
}

/// Whether rendering `target` reads or writes `local`. A local store is a
/// *use* of the local: `used_after` must not promote a declaration whose
/// variable is written after the loop (ADR 0029 §3, JLS 8 §14.14.1.1).
fn lvalue_uses(target: &LValue, local: LocalId) -> bool {
    match target {
        LValue::Local(target) => *target == local,
        LValue::Field { target, .. } => target
            .as_ref()
            .is_some_and(|target| expr_reads(target, local)),
        LValue::Array { array, index } => expr_reads(array, local) || expr_reads(index, local),
    }
}

fn expr_reads(expr: &Expr, local: LocalId) -> bool {
    match &expr.kind {
        ExprKind::NewAnon { args, .. } => args.iter().any(|arg| expr_reads(arg, local)),
        ExprKind::Capture { .. } => false,
        ExprKind::Local(used) => *used == local,
        ExprKind::Const(_) | ExprKind::New(_) | ExprKind::OuterThis { .. } => false,
        ExprKind::FieldGet { target, .. } => target
            .as_ref()
            .is_some_and(|target| expr_reads(target, local)),
        ExprKind::ArrayLoad { array, index } => {
            expr_reads(array, local) || expr_reads(index, local)
        }
        ExprKind::Invoke { args, .. } => args.iter().any(|arg| expr_reads(arg, local)),
        ExprKind::NewArray { dims, .. } | ExprKind::ArrayInit { values: dims, .. } => {
            dims.iter().any(|dim| expr_reads(dim, local))
        }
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

fn writes_local(stmt: &Stmt, local: LocalId) -> bool {
    match stmt {
        Stmt::Seq(items) => items.iter().any(|stmt| writes_local(stmt, local)),
        Stmt::VarDecl {
            local: declared, ..
        } => *declared == local,
        Stmt::Assign { target, .. } => {
            matches!(target, LValue::Local(target) if *target == local)
        }
        Stmt::If { then_, else_, .. } => {
            writes_local(then_, local)
                || else_
                    .as_ref()
                    .is_some_and(|else_| writes_local(else_, local))
        }
        Stmt::While { body, .. }
        | Stmt::DoWhile { body, .. }
        | Stmt::ForEach { body, .. }
        | Stmt::Labeled { body, .. } => writes_local(body, local),
        Stmt::For {
            init, update, body, ..
        } => {
            init.iter().any(|stmt| writes_local(stmt, local))
                || update.iter().any(|stmt| writes_local(stmt, local))
                || writes_local(body, local)
        }
        _ => false,
    }
}

fn has_current_continue(stmt: &Stmt) -> bool {
    match stmt {
        Stmt::Seq(items) => items.iter().any(has_current_continue),
        Stmt::If { then_, else_, .. } => {
            has_current_continue(then_)
                || else_
                    .as_ref()
                    .is_some_and(|else_| has_current_continue(else_))
        }
        Stmt::Labeled { body, .. } => has_current_continue(body),
        Stmt::Continue(None) => true,
        Stmt::While { .. }
        | Stmt::DoWhile { .. }
        | Stmt::For { .. }
        | Stmt::ForEach { .. }
        | Stmt::Continue(Some(_)) => false,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::body::{Body, Expr, ExprKind, LValue, Stmt};
    use crate::ir::table::TypeTable;
    use crate::ir::value::LocalId;
    use crate::model::{AccessFlags, ClassFile, ClassRef, TypeRef};

    fn ctx() -> ClassFile {
        ClassFile {
            major: 52,
            access: AccessFlags::PUBLIC,
            signature: None,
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

    fn local_expr(local: LocalId, ty: crate::ir::table::TypeVarId) -> Expr {
        Expr::new(ExprKind::Local(local), ty, 0)
    }

    fn assign(target: LocalId, value: Expr) -> Stmt {
        Stmt::Assign {
            target: LValue::Local(target),
            op: None,
            value,
        }
    }

    fn inc(target: LocalId, ty: crate::ir::table::TypeVarId) -> Stmt {
        assign(
            target,
            Expr::new(
                ExprKind::BinOp {
                    op: BinOpKind::Add,
                    lhs: Box::new(local_expr(target, ty)),
                    rhs: Box::new(Expr::new(ExprKind::Const(Constant::Int(1)), ty, 0)),
                },
                ty,
                0,
            ),
        )
    }

    fn body(root: Stmt, types: TypeTable) -> Body {
        Body {
            root,
            types,
            vars: Default::default(),
        }
    }

    #[test]
    fn canonical_while_with_init_and_update_becomes_for() {
        let mut types = TypeTable::default();
        let int_ty = types.add_resolved(TypeRef::int());
        let bool_ty = types.add_resolved(TypeRef::boolean());
        let i = LocalId::new(1, 0);
        let n = LocalId::new(0, 0);
        let sum = LocalId::new(2, 0);
        let root = Stmt::Seq(vec![
            Stmt::VarDecl {
                local: i,
                ty: int_ty,
                init: Some(Expr::new(ExprKind::Const(Constant::Int(0)), int_ty, 0)),
            },
            Stmt::While {
                cond: Expr::new(
                    ExprKind::BinOp {
                        op: BinOpKind::Lt,
                        lhs: Box::new(local_expr(i, int_ty)),
                        rhs: Box::new(local_expr(n, int_ty)),
                    },
                    bool_ty,
                    0,
                ),
                body: Box::new(Stmt::Seq(vec![
                    assign(
                        sum,
                        Expr::new(
                            ExprKind::BinOp {
                                op: BinOpKind::Add,
                                lhs: Box::new(local_expr(sum, int_ty)),
                                rhs: Box::new(local_expr(i, int_ty)),
                            },
                            int_ty,
                            0,
                        ),
                    ),
                    inc(i, int_ty),
                ])),
            },
        ]);
        let mut body = body(root, types);
        let stats = run(&mut body, &ctx());
        assert!(stats.changed);
        match &body.root {
            Stmt::Seq(items) => assert!(matches!(items.first(), Some(Stmt::For { .. }))),
            other => panic!("unexpected root: {other:?}"),
        }
    }

    #[test]
    fn loop_variable_written_in_the_body_keeps_while() {
        let mut types = TypeTable::default();
        let int_ty = types.add_resolved(TypeRef::int());
        let bool_ty = types.add_resolved(TypeRef::boolean());
        let i = LocalId::new(1, 0);
        let n = LocalId::new(0, 0);
        let root = Stmt::Seq(vec![
            Stmt::VarDecl {
                local: i,
                ty: int_ty,
                init: Some(Expr::new(ExprKind::Const(Constant::Int(0)), int_ty, 0)),
            },
            Stmt::While {
                cond: Expr::new(
                    ExprKind::BinOp {
                        op: BinOpKind::Lt,
                        lhs: Box::new(local_expr(i, int_ty)),
                        rhs: Box::new(local_expr(n, int_ty)),
                    },
                    bool_ty,
                    0,
                ),
                body: Box::new(Stmt::Seq(vec![inc(i, int_ty), inc(i, int_ty)])),
            },
        ]);
        let mut body = body(root, types);
        let stats = run(&mut body, &ctx());
        assert!(!stats.changed);
        match &body.root {
            Stmt::Seq(items) => assert!(matches!(items.get(1), Some(Stmt::While { .. }))),
            other => panic!("unexpected root: {other:?}"),
        }
    }

    #[test]
    fn unlabeled_continue_keeps_while() {
        let mut types = TypeTable::default();
        let int_ty = types.add_resolved(TypeRef::int());
        let bool_ty = types.add_resolved(TypeRef::boolean());
        let i = LocalId::new(1, 0);
        let n = LocalId::new(0, 0);
        let root = Stmt::Seq(vec![
            Stmt::VarDecl {
                local: i,
                ty: int_ty,
                init: Some(Expr::new(ExprKind::Const(Constant::Int(0)), int_ty, 0)),
            },
            Stmt::While {
                cond: Expr::new(
                    ExprKind::BinOp {
                        op: BinOpKind::Lt,
                        lhs: Box::new(local_expr(i, int_ty)),
                        rhs: Box::new(local_expr(n, int_ty)),
                    },
                    bool_ty,
                    0,
                ),
                body: Box::new(Stmt::Seq(vec![Stmt::Continue(None), inc(i, int_ty)])),
            },
        ]);
        let mut body = body(root, types);
        let stats = run(&mut body, &ctx());
        assert!(!stats.changed);
        match &body.root {
            Stmt::Seq(items) => assert!(matches!(items.get(1), Some(Stmt::While { .. }))),
            other => panic!("unexpected root: {other:?}"),
        }
    }

    /// The promoted declaration is out of scope after the loop, so a later
    /// *write* to it is a reference too: the loop has to stay a `while`.
    #[test]
    fn a_write_after_the_loop_keeps_while() {
        let mut types = TypeTable::default();
        let int_ty = types.add_resolved(TypeRef::int());
        let bool_ty = types.add_resolved(TypeRef::boolean());
        let i = LocalId::new(1, 0);
        let n = LocalId::new(0, 0);
        let root = Stmt::Seq(vec![
            Stmt::VarDecl {
                local: i,
                ty: int_ty,
                init: Some(Expr::new(ExprKind::Const(Constant::Int(0)), int_ty, 0)),
            },
            Stmt::While {
                cond: Expr::new(
                    ExprKind::BinOp {
                        op: BinOpKind::Lt,
                        lhs: Box::new(local_expr(i, int_ty)),
                        rhs: Box::new(local_expr(n, int_ty)),
                    },
                    bool_ty,
                    0,
                ),
                body: Box::new(Stmt::Seq(vec![inc(i, int_ty)])),
            },
            assign(i, Expr::new(ExprKind::Const(Constant::Int(5)), int_ty, 0)),
        ]);
        let mut body = body(root, types);
        let stats = run(&mut body, &ctx());
        assert!(!stats.changed);
        match &body.root {
            Stmt::Seq(items) => {
                assert!(matches!(items.first(), Some(Stmt::VarDecl { .. })));
                assert!(matches!(items.get(1), Some(Stmt::While { .. })));
            }
            other => panic!("unexpected root: {other:?}"),
        }
    }

    #[test]
    fn same_type_declarations_share_one_for_header() {
        let mut types = TypeTable::default();
        let int_ty = types.add_resolved(TypeRef::int());
        let bool_ty = types.add_resolved(TypeRef::boolean());
        let i = LocalId::new(1, 0);
        let j = LocalId::new(2, 0);
        let n = LocalId::new(0, 0);
        let root = Stmt::Seq(vec![
            Stmt::VarDecl {
                local: i,
                ty: int_ty,
                init: Some(Expr::new(ExprKind::Const(Constant::Int(0)), int_ty, 0)),
            },
            Stmt::VarDecl {
                local: j,
                ty: int_ty,
                init: Some(Expr::new(ExprKind::Const(Constant::Int(0)), int_ty, 0)),
            },
            Stmt::While {
                cond: Expr::new(
                    ExprKind::BinOp {
                        op: BinOpKind::Lt,
                        lhs: Box::new(local_expr(i, int_ty)),
                        rhs: Box::new(local_expr(n, int_ty)),
                    },
                    bool_ty,
                    0,
                ),
                body: Box::new(Stmt::Seq(vec![
                    assign(
                        j,
                        Expr::new(
                            ExprKind::BinOp {
                                op: BinOpKind::Add,
                                lhs: Box::new(local_expr(j, int_ty)),
                                rhs: Box::new(local_expr(i, int_ty)),
                            },
                            int_ty,
                            0,
                        ),
                    ),
                    inc(i, int_ty),
                ])),
            },
        ]);
        let mut body = body(root, types);
        let stats = run(&mut body, &ctx());
        assert!(stats.changed);
        match &body.root {
            Stmt::Seq(items) => {
                assert_eq!(items.len(), 1, "both declarations belong in the header");
                let Some(Stmt::For { init, .. }) = items.first() else {
                    panic!("expected a for, got {items:?}");
                };
                assert_eq!(init.len(), 2);
                assert!(init.iter().all(|stmt| matches!(stmt, Stmt::VarDecl { .. })));
            }
            other => panic!("unexpected root: {other:?}"),
        }
    }

    #[test]
    fn a_declaration_of_another_type_stays_before_the_loop() {
        use crate::model::Primitive;
        let mut types = TypeTable::default();
        let int_ty = types.add_resolved(TypeRef::int());
        let long_ty = types.add_resolved(TypeRef::Primitive(Primitive::Long));
        let bool_ty = types.add_resolved(TypeRef::boolean());
        let i = LocalId::new(1, 0);
        let k = LocalId::new(2, 0);
        let n = LocalId::new(0, 0);
        let root = Stmt::Seq(vec![
            Stmt::VarDecl {
                local: i,
                ty: int_ty,
                init: Some(Expr::new(ExprKind::Const(Constant::Int(0)), int_ty, 0)),
            },
            Stmt::VarDecl {
                local: k,
                ty: long_ty,
                init: Some(Expr::new(ExprKind::Const(Constant::Long(2)), long_ty, 0)),
            },
            Stmt::While {
                cond: Expr::new(
                    ExprKind::BinOp {
                        op: BinOpKind::Lt,
                        lhs: Box::new(local_expr(i, int_ty)),
                        rhs: Box::new(local_expr(n, int_ty)),
                    },
                    bool_ty,
                    0,
                ),
                body: Box::new(Stmt::Seq(vec![assign(
                    i,
                    Expr::new(
                        ExprKind::BinOp {
                            op: BinOpKind::Add,
                            lhs: Box::new(local_expr(i, int_ty)),
                            rhs: Box::new(Expr::new(
                                ExprKind::Cast {
                                    value: Box::new(local_expr(k, long_ty)),
                                    to: TypeRef::int(),
                                },
                                int_ty,
                                0,
                            )),
                        },
                        int_ty,
                        0,
                    ),
                )])),
            },
        ]);
        let mut body = body(root, types);
        let stats = run(&mut body, &ctx());
        assert!(stats.changed);
        match &body.root {
            Stmt::Seq(items) => {
                assert_eq!(items.len(), 2, "the prefix stays put: {items:?}");
                assert!(
                    matches!(items.first(), Some(Stmt::VarDecl { local, .. }) if *local == i),
                    "the int declaration stays before the loop: {items:?}"
                );
                let Some(Stmt::For { init, .. }) = items.get(1) else {
                    panic!("expected a for, got {items:?}");
                };
                assert_eq!(init.len(), 1, "only the homogeneous suffix is promoted");
                assert!(
                    matches!(init.first(), Some(Stmt::VarDecl { local, .. }) if *local == k),
                    "the long declaration is the promoted suffix: {init:?}"
                );
            }
            other => panic!("unexpected root: {other:?}"),
        }
    }

    #[test]
    fn canonical_array_shape_becomes_for_each() {
        use crate::model::Primitive;
        let mut types = TypeTable::default();
        let int_ty = types.add_resolved(TypeRef::int());
        let bool_ty = types.add_resolved(TypeRef::boolean());
        let array_ty = types.add_resolved(TypeRef::Array(
            Box::new(TypeRef::Primitive(Primitive::Int)),
            1,
        ));
        let sum = LocalId::new(1, 0);
        let array = LocalId::new(0, 0);
        let len = LocalId::new(2, 0);
        let index = LocalId::new(3, 0);
        let element = LocalId::new(4, 0);
        let root = Stmt::Seq(vec![
            Stmt::VarDecl {
                local: sum,
                ty: int_ty,
                init: Some(Expr::new(ExprKind::Const(Constant::Int(0)), int_ty, 0)),
            },
            Stmt::VarDecl {
                local: array,
                ty: array_ty,
                init: Some(Expr::new(ExprKind::Local(LocalId::new(0, 0)), array_ty, 0)),
            },
            Stmt::VarDecl {
                local: len,
                ty: int_ty,
                init: Some(Expr::new(
                    ExprKind::Length(Box::new(local_expr(array, array_ty))),
                    int_ty,
                    0,
                )),
            },
            Stmt::VarDecl {
                local: index,
                ty: int_ty,
                init: Some(Expr::new(ExprKind::Const(Constant::Int(0)), int_ty, 0)),
            },
            Stmt::While {
                cond: Expr::new(
                    ExprKind::UnOp {
                        op: UnOpKind::Not,
                        value: Box::new(Expr::new(
                            ExprKind::BinOp {
                                op: BinOpKind::Ge,
                                lhs: Box::new(local_expr(index, int_ty)),
                                rhs: Box::new(local_expr(len, int_ty)),
                            },
                            bool_ty,
                            0,
                        )),
                    },
                    bool_ty,
                    0,
                ),
                body: Box::new(Stmt::Seq(vec![
                    Stmt::VarDecl {
                        local: element,
                        ty: int_ty,
                        init: Some(Expr::new(
                            ExprKind::ArrayLoad {
                                array: Box::new(local_expr(array, array_ty)),
                                index: Box::new(local_expr(index, int_ty)),
                            },
                            int_ty,
                            0,
                        )),
                    },
                    assign(
                        sum,
                        Expr::new(
                            ExprKind::BinOp {
                                op: BinOpKind::Add,
                                lhs: Box::new(local_expr(sum, int_ty)),
                                rhs: Box::new(local_expr(element, int_ty)),
                            },
                            int_ty,
                            0,
                        ),
                    ),
                    inc(index, int_ty),
                ])),
            },
        ]);
        let mut body = body(root, types);
        let stats = run(&mut body, &ctx());
        assert!(stats.changed);
        match &body.root {
            Stmt::Seq(items) => assert!(items
                .iter()
                .any(|item| matches!(item, Stmt::ForEach { .. }))),
            other => panic!("unexpected root: {other:?}"),
        }
    }
}
