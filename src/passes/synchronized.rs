//! `synchronized` recognition (ADR 0009).
//!
//! javac lowers a source `synchronized (lock) { B }` to
//!
//! ```text
//! saved = lock;               // dup; astore saved
//! monitorenter lock;          // the duplicate left on the stack
//! try {
//!     B                       // every normal exit is preceded by monitorexit saved
//! } catch (Throwable t) {
//!     monitorexit saved;
//!     throw t;
//! }
//! ```
//!
//! The catch-all handler is also exactly what `finally` looks like, so the
//! `finally` pass must leave it alone (machine-code handlers have priority).
//! This pass folds the pair only when the whole shape is present:
//!
//! * `saved` has one definition and every read of it is a monitor operand;
//! * the lock expression at `monitorenter` is the same value as `saved`'s
//!   initializer (javac enters the value left by `dup`, exits the saved copy);
//! * every `return` in the body is immediately preceded by
//!   `MonitorExit(saved)` and a body that falls through ends with one
//!   (`throw` is covered by the handler, as with `finally`);
//! * the catch body is exactly `MonitorExit(saved); throw t;`;
//! * the handler's lock is the same `LocalId` as the body exits.
//!
//! Anything else is left as raw monitors; `emit` turns that into a
//! method-level `SyncUnpaired` placeholder, never into fake paired source.

use crate::diag::PassStats;
use crate::ir::body::{Body, Expr, ExprKind, LValue, Stmt};
use crate::ir::region::CatchKinds;
use crate::ir::value::LocalId;

/// Recursion guard for the statement walks.
const MAX_WALK: usize = 12;

pub(crate) fn run(body: &mut Body) -> PassStats {
    let mut stats = PassStats::default();
    fold_stmt(&mut body.root, &mut stats, 0);
    stats
}

fn fold_stmt(stmt: &mut Stmt, stats: &mut PassStats, depth: usize) {
    if depth > MAX_WALK {
        return;
    }
    match stmt {
        Stmt::Seq(stmts) => {
            for stmt in stmts.iter_mut() {
                fold_stmt(stmt, stats, depth + 1);
            }
            fold_list(stmts, stats, depth + 1);
        }
        Stmt::If { then_, else_, .. } => {
            fold_stmt(then_, stats, depth + 1);
            if let Some(else_) = else_ {
                fold_stmt(else_, stats, depth + 1);
            }
        }
        Stmt::Switch { cases, default, .. } => {
            for case in cases {
                for stmt in &mut case.body {
                    fold_stmt(stmt, stats, depth + 1);
                }
                fold_list(&mut case.body, stats, depth + 1);
            }
            if let Some(default) = default {
                fold_stmt(default, stats, depth + 1);
            }
        }
        Stmt::While { body, .. }
        | Stmt::DoWhile { body, .. }
        | Stmt::ForEach { body, .. }
        | Stmt::Labeled { body, .. }
        | Stmt::Synchronized { body, .. } => fold_stmt(body, stats, depth + 1),
        Stmt::For {
            init, update, body, ..
        } => {
            for stmt in init.iter_mut().chain(update.iter_mut()) {
                fold_stmt(stmt, stats, depth + 1);
            }
            fold_stmt(body, stats, depth + 1);
        }
        Stmt::Try {
            body,
            catches,
            finally_,
            ..
        } => {
            // Innermost first: a nested synchronized folds before the outer
            // one, so the outer body check sees the already-folded block.
            fold_stmt(body, stats, depth + 1);
            for clause in catches {
                fold_stmt(&mut clause.body, stats, depth + 1);
            }
            if let Some(finally_) = finally_ {
                fold_stmt(finally_, stats, depth + 1);
            }
        }
        _ => {}
    }
}

fn fold_list(stmts: &mut Vec<Stmt>, stats: &mut PassStats, depth: usize) {
    for _ in 0..MAX_WALK {
        let mut index = 1;
        let mut folded = false;
        while index + 1 < stmts.len() {
            if let Some((lock, saved, body, try_index)) = match_at(stmts, index) {
                let prefix = stmts[index + 1..try_index].to_vec();
                let mut body = body.clone();
                // convert can leave pure copies of the saved slot after the
                // normal `monitorexit` (a try/follow merge). They ran after
                // the lock was released, so keep them after the synthesized
                // block instead of holding the monitor longer.
                let tail = split_trailing_after_exit(&mut body, saved);
                if !terminators_paired(&body, Some(saved))
                    || !normal_exit_paired(&body, Some(saved))
                {
                    index += 1;
                    continue;
                }
                if !strip_exits(&mut body, Some(saved)) {
                    index += 1;
                    continue;
                }
                // ADR 0009: when the saved temporary has reads beyond the
                // monitors (a try/catch merge can preserve the slot), keep its
                // declaration and enter on the saved local. Otherwise the
                // initializer becomes the header expression and the saved
                // declaration disappears.
                let monitor_only = reads_are_monitor_only(stmts, saved);
                let (start, lock) = if monitor_only {
                    (index - 1, lock.clone())
                } else {
                    (index, Expr::new(ExprKind::Local(saved), lock.ty, lock.bci))
                };
                let mut replacement = prefix;
                replacement.push(Stmt::Synchronized {
                    lock,
                    body: Box::new(body),
                });
                replacement.extend(tail);
                stmts.splice(start..=try_index, replacement);
                stats.changed = true;
                stats.rewritten = stats.rewritten.saturating_add(1);
                folded = true;
                let _ = depth;
                break;
            }
            index += 1;
        }
        if !folded {
            break;
        }
    }
}

/// `stmts[index - 1] = saved = lock`, `stmts[index] = monitorenter lock`,
/// then optional initializer-less declarations (a source local first stored
/// inside the block), and `try { body } catch (Throwable t) { monitorexit
/// saved; throw t; }`. The declarations are hoisted before the synthesized
/// block; without an initializer they have no runtime effect.
fn match_at(stmts: &[Stmt], index: usize) -> Option<(&Expr, LocalId, &Stmt, usize)> {
    let Stmt::VarDecl {
        local: saved,
        init: Some(init),
        ..
    } = stmts.get(index.checked_sub(1)?)?
    else {
        return None;
    };
    let Stmt::MonitorEnter(enter) = stmts.get(index)? else {
        return None;
    };
    let mut try_index = index + 1;
    while matches!(stmts.get(try_index), Some(Stmt::VarDecl { init: None, .. })) {
        try_index += 1;
    }
    let Stmt::Try {
        resources,
        body,
        catches,
        finally_,
    } = stmts.get(try_index)?
    else {
        return None;
    };
    if !resources.is_empty() || finally_.is_some() || catches.len() != 1 {
        return None;
    }
    if !expr_same(init, enter) && !expr_is_local(enter, *saved) {
        return None;
    }
    let clause = &catches[0];
    if clause.kinds != CatchKinds::Any {
        return None;
    }
    let Stmt::Seq(items) = clause.body.as_ref() else {
        return None;
    };
    let [Stmt::MonitorExit(exit), Stmt::Throw(thrown)] = items.as_slice() else {
        return None;
    };
    if !expr_is_local(exit, *saved) || !expr_is_local(thrown, clause.param) {
        return None;
    }
    if !single_definition(stmts, *saved) {
        return None;
    }
    Some((init, *saved, body, try_index))
}

fn expr_same(left: &Expr, right: &Expr) -> bool {
    left.kind == right.kind && left.ty == right.ty
}

fn expr_is_local(expr: &Expr, local: LocalId) -> bool {
    matches!(&expr.kind, ExprKind::Local(used) if *used == local)
}

fn single_definition(stmts: &[Stmt], local: LocalId) -> bool {
    stmts
        .iter()
        .map(|stmt| definition_count(stmt, local))
        .sum::<u32>()
        == 1
}

fn definition_count(stmt: &Stmt, local: LocalId) -> u32 {
    match stmt {
        Stmt::Seq(stmts) => stmts.iter().map(|stmt| definition_count(stmt, local)).sum(),
        Stmt::VarDecl { local: defined, .. } => u32::from(*defined == local),
        Stmt::Assign { target, .. } => match target {
            LValue::Local(defined) => u32::from(*defined == local),
            LValue::Field { .. } | LValue::Array { .. } => 0,
        },
        Stmt::ForEach { local: defined, .. } => u32::from(*defined == local),
        Stmt::Try {
            resources,
            body,
            catches,
            finally_,
        } => {
            resources
                .iter()
                .map(|resource| u32::from(resource.local == local))
                .sum::<u32>()
                + definition_count(body, local)
                + catches
                    .iter()
                    .map(|clause| {
                        u32::from(clause.param == local) + definition_count(&clause.body, local)
                    })
                    .sum::<u32>()
                + finally_
                    .as_ref()
                    .map_or(0, |stmt| definition_count(stmt, local))
        }
        Stmt::If { then_, else_, .. } => {
            definition_count(then_, local)
                + else_
                    .as_ref()
                    .map_or(0, |stmt| definition_count(stmt, local))
        }
        Stmt::Switch { cases, default, .. } => {
            cases
                .iter()
                .flat_map(|case| case.body.iter())
                .map(|stmt| definition_count(stmt, local))
                .sum::<u32>()
                + default
                    .as_ref()
                    .map_or(0, |stmt| definition_count(stmt, local))
        }
        Stmt::While { body, .. }
        | Stmt::DoWhile { body, .. }
        | Stmt::Labeled { body, .. }
        | Stmt::Synchronized { body, .. } => definition_count(body, local),
        Stmt::For {
            init, update, body, ..
        } => {
            init.iter()
                .chain(update.iter())
                .map(|stmt| definition_count(stmt, local))
                .sum::<u32>()
                + definition_count(body, local)
        }
        _ => 0,
    }
}

fn reads_are_monitor_only(stmts: &[Stmt], local: LocalId) -> bool {
    let mut reads = 0u32;
    let mut monitor_reads = 0u32;
    for stmt in stmts {
        visit_reads(stmt, &mut |expr| {
            if expr_is_local(expr, local) {
                reads = reads.saturating_add(1);
            }
        });
        visit_monitors(stmt, &mut |expr| {
            if expr_is_local(expr, local) {
                monitor_reads = monitor_reads.saturating_add(1);
            }
        });
    }
    reads == monitor_reads
}

fn visit_monitors(stmt: &Stmt, visit: &mut impl FnMut(&Expr)) {
    match stmt {
        Stmt::MonitorEnter(expr) | Stmt::MonitorExit(expr) => visit(expr),
        Stmt::Seq(stmts) => {
            for stmt in stmts {
                visit_monitors(stmt, visit);
            }
        }
        Stmt::If { then_, else_, .. } => {
            visit_monitors(then_, visit);
            if let Some(else_) = else_ {
                visit_monitors(else_, visit);
            }
        }
        Stmt::Switch { cases, default, .. } => {
            for case in cases {
                for stmt in &case.body {
                    visit_monitors(stmt, visit);
                }
            }
            if let Some(default) = default {
                visit_monitors(default, visit);
            }
        }
        Stmt::While { body, .. }
        | Stmt::DoWhile { body, .. }
        | Stmt::ForEach { body, .. }
        | Stmt::Labeled { body, .. }
        | Stmt::Synchronized { body, .. } => visit_monitors(body, visit),
        Stmt::For {
            init, update, body, ..
        } => {
            for stmt in init.iter().chain(update.iter()) {
                visit_monitors(stmt, visit);
            }
            visit_monitors(body, visit);
        }
        Stmt::Try {
            body,
            catches,
            finally_,
            ..
        } => {
            visit_monitors(body, visit);
            for clause in catches {
                visit_monitors(&clause.body, visit);
            }
            if let Some(finally_) = finally_ {
                visit_monitors(finally_, visit);
            }
        }
        _ => {}
    }
}

fn visit_reads(stmt: &Stmt, visit: &mut impl FnMut(&Expr)) {
    match stmt {
        Stmt::LocalClass(_) => {}
        Stmt::Seq(stmts) => {
            for stmt in stmts {
                visit_reads(stmt, visit);
            }
        }
        Stmt::VarDecl { init, .. } => {
            if let Some(init) = init {
                visit_expr_reads(init, visit);
            }
        }
        Stmt::Assign { target, value, .. } => {
            visit_lvalue_reads(target, visit);
            visit_expr_reads(value, visit);
        }
        Stmt::CtorCall { args, .. } => {
            for arg in args {
                visit_expr_reads(arg, visit);
            }
        }
        Stmt::Expr(expr) | Stmt::Return(Some(expr)) | Stmt::Throw(expr) => {
            visit_expr_reads(expr, visit)
        }
        Stmt::Assert { cond, detail } => {
            visit_expr_reads(cond, visit);
            if let Some(detail) = detail {
                visit_expr_reads(detail, visit);
            }
        }
        Stmt::MonitorEnter(expr) | Stmt::MonitorExit(expr) => visit_expr_reads(expr, visit),
        Stmt::Synchronized { lock, body } => {
            visit_expr_reads(lock, visit);
            visit_reads(body, visit);
        }
        Stmt::If { cond, then_, else_ } => {
            visit_expr_reads(cond, visit);
            visit_reads(then_, visit);
            if let Some(else_) = else_ {
                visit_reads(else_, visit);
            }
        }
        Stmt::Switch {
            selector,
            cases,
            default,
        } => {
            visit_expr_reads(selector, visit);
            for case in cases {
                for stmt in &case.body {
                    visit_reads(stmt, visit);
                }
            }
            if let Some(default) = default {
                visit_reads(default, visit);
            }
        }
        Stmt::While { cond, body } => {
            visit_expr_reads(cond, visit);
            visit_reads(body, visit);
        }
        Stmt::DoWhile { body, cond } => {
            visit_reads(body, visit);
            visit_expr_reads(cond, visit);
        }
        Stmt::For {
            init,
            cond,
            update,
            body,
        } => {
            for stmt in init.iter().chain(update.iter()) {
                visit_reads(stmt, visit);
            }
            if let Some(cond) = cond {
                visit_expr_reads(cond, visit);
            }
            visit_reads(body, visit);
        }
        Stmt::ForEach { iterable, body, .. } => {
            visit_expr_reads(iterable, visit);
            visit_reads(body, visit);
        }
        Stmt::Try {
            resources,
            body,
            catches,
            finally_,
        } => {
            for resource in resources {
                visit_expr_reads(&resource.init, visit);
            }
            visit_reads(body, visit);
            for clause in catches {
                visit_reads(&clause.body, visit);
            }
            if let Some(finally_) = finally_ {
                visit_reads(finally_, visit);
            }
        }
        Stmt::Labeled { body, .. } => visit_reads(body, visit),
        Stmt::Break(_) | Stmt::Continue(_) | Stmt::Return(None) | Stmt::Empty => {}
    }
}

fn visit_lvalue_reads(target: &LValue, visit: &mut impl FnMut(&Expr)) {
    match target {
        LValue::Local(_) => {}
        LValue::Field { target, .. } => {
            if let Some(target) = target {
                visit_expr_reads(target, visit);
            }
        }
        LValue::Array { array, index } => {
            visit_expr_reads(array, visit);
            visit_expr_reads(index, visit);
        }
    }
}

fn visit_expr_reads(expr: &Expr, visit: &mut impl FnMut(&Expr)) {
    visit(expr);
    match &expr.kind {
        ExprKind::NewAnon { .. } | ExprKind::Capture { .. } => {}
        ExprKind::FieldGet { target, .. } => {
            if let Some(target) = target {
                visit_expr_reads(target, visit);
            }
        }
        ExprKind::ArrayLoad { array, index } => {
            visit_expr_reads(array, visit);
            visit_expr_reads(index, visit);
        }
        ExprKind::Invoke { args, .. } => {
            for arg in args {
                visit_expr_reads(arg, visit);
            }
        }
        ExprKind::NewArray { dims, .. } => {
            for dim in dims {
                visit_expr_reads(dim, visit);
            }
        }
        ExprKind::ArrayInit { values, .. } => {
            for value in values {
                visit_expr_reads(value, visit);
            }
        }
        ExprKind::Cast { value, .. } | ExprKind::UnOp { value, .. } => {
            visit_expr_reads(value, visit);
        }
        ExprKind::BinOp { lhs, rhs, .. } => {
            visit_expr_reads(lhs, visit);
            visit_expr_reads(rhs, visit);
        }
        ExprKind::InstanceOf { value, .. } | ExprKind::Length(value) => {
            visit_expr_reads(value, visit);
        }
        ExprKind::Lambda { captures, .. } => {
            for capture in captures {
                visit_expr_reads(capture, visit);
            }
        }
        ExprKind::MethodRef { receiver, .. } => {
            if let Some(receiver) = receiver {
                visit_expr_reads(receiver, visit);
            }
        }
        ExprKind::Ternary { cond, then_, else_ } => {
            visit_expr_reads(cond, visit);
            visit_expr_reads(then_, visit);
            visit_expr_reads(else_, visit);
        }
        ExprKind::Const(_) | ExprKind::Local(_) | ExprKind::OuterThis { .. } | ExprKind::New(_) => {
        }
    }
}

/// Every visible `return` must be directly preceded by `MonitorExit(saved)`.
/// `throw` is deliberately exempt: the catch-all handler performs the exit,
/// exactly like the `finally` copy rule. `break`/`continue` stay inside the
/// try body in javac's canonical shape.
fn terminators_paired(stmt: &Stmt, saved: Option<LocalId>) -> bool {
    match stmt {
        Stmt::Seq(stmts) => {
            for (index, item) in stmts.iter().enumerate() {
                if matches!(item, Stmt::Return(_))
                    && !index
                        .checked_sub(1)
                        .and_then(|previous| stmts.get(previous))
                        .is_some_and(|previous| is_exit_of(previous, saved))
                {
                    return false;
                }
                if matches!(item, Stmt::Return(_)) {
                    continue;
                }
                if !terminators_paired(item, saved) {
                    return false;
                }
            }
            true
        }
        Stmt::If { then_, else_, .. } => {
            terminators_paired(then_, saved)
                && else_
                    .as_ref()
                    .is_none_or(|else_| terminators_paired(else_, saved))
        }
        Stmt::Switch { cases, default, .. } => {
            cases
                .iter()
                .all(|case| case.body.iter().all(|stmt| terminators_paired(stmt, saved)))
                && default
                    .as_ref()
                    .is_none_or(|default| terminators_paired(default, saved))
        }
        Stmt::While { body, .. }
        | Stmt::DoWhile { body, .. }
        | Stmt::ForEach { body, .. }
        | Stmt::Labeled { body, .. }
        | Stmt::Synchronized { body, .. } => terminators_paired(body, saved),
        Stmt::For {
            init, update, body, ..
        } => {
            init.iter()
                .chain(update.iter())
                .all(|stmt| terminators_paired(stmt, saved))
                && terminators_paired(body, saved)
        }
        Stmt::Try {
            body,
            catches,
            finally_,
            ..
        } => {
            terminators_paired(body, saved)
                && catches
                    .iter()
                    .all(|clause| terminators_paired(&clause.body, saved))
                && finally_
                    .as_ref()
                    .is_none_or(|finally_| terminators_paired(finally_, saved))
        }
        Stmt::Return(_) => false,
        _ => true,
    }
}

/// Split a top-level sequence after its last `MonitorExit(saved)`. The
/// statements after it execute after the lock release; hoisting them out of
/// the synthesized block preserves that order.
fn split_trailing_after_exit(body: &mut Stmt, saved: LocalId) -> Vec<Stmt> {
    let Stmt::Seq(items) = body else {
        return Vec::new();
    };
    let Some(position) = items.iter().rposition(|stmt| is_exit_of(stmt, Some(saved))) else {
        return Vec::new();
    };
    if position + 1 >= items.len() {
        return Vec::new();
    }
    items.split_off(position + 1)
}

/// Every path that completes the try body normally must have executed the
/// matching `MonitorExit` last. Sequences ending in a non-completing statement
/// have no normal path; a final `if` needs both arms to end in an exit.
fn normal_exit_paired(body: &Stmt, saved: Option<LocalId>) -> bool {
    match body {
        Stmt::Seq(stmts) => match stmts.last() {
            Some(last) => normal_exit_paired(last, saved),
            None => false,
        },
        Stmt::MonitorExit(_) => is_exit_of(body, saved),
        Stmt::If { then_, else_, .. } => {
            normal_exit_paired(then_, saved)
                && else_
                    .as_ref()
                    .is_some_and(|else_| normal_exit_paired(else_, saved))
        }
        Stmt::Return(_) | Stmt::Throw(_) | Stmt::Break(_) | Stmt::Continue(_) => true,
        _ => false,
    }
}

fn is_exit_of(stmt: &Stmt, saved: Option<LocalId>) -> bool {
    matches!(stmt, Stmt::MonitorExit(expr) if saved.is_some_and(|local| expr_is_local(expr, local)))
}

fn strip_exits(stmt: &mut Stmt, saved: Option<LocalId>) -> bool {
    match stmt {
        Stmt::Seq(stmts) => {
            for stmt in stmts.iter_mut() {
                let _ = strip_exits(stmt, saved);
            }
            stmts.retain(|stmt| !is_exit_of(stmt, saved));
        }
        Stmt::If { then_, else_, .. } => {
            let _ = strip_exits(then_, saved);
            if let Some(else_) = else_ {
                let _ = strip_exits(else_, saved);
            }
        }
        Stmt::Switch { cases, default, .. } => {
            for case in cases {
                for stmt in &mut case.body {
                    let _ = strip_exits(stmt, saved);
                }
                case.body.retain(|stmt| !is_exit_of(stmt, saved));
            }
            if let Some(default) = default {
                let _ = strip_exits(default, saved);
            }
        }
        Stmt::While { body, .. }
        | Stmt::DoWhile { body, .. }
        | Stmt::ForEach { body, .. }
        | Stmt::Labeled { body, .. }
        | Stmt::Synchronized { body, .. } => {
            let _ = strip_exits(body, saved);
        }
        Stmt::For {
            init, update, body, ..
        } => {
            for stmt in init.iter_mut().chain(update.iter_mut()) {
                let _ = strip_exits(stmt, saved);
            }
            let _ = strip_exits(body, saved);
        }
        Stmt::Try {
            body,
            catches,
            finally_,
            ..
        } => {
            let _ = strip_exits(body, saved);
            for clause in catches {
                let _ = strip_exits(&mut clause.body, saved);
            }
            if let Some(finally_) = finally_ {
                let _ = strip_exits(finally_, saved);
            }
        }
        _ => {}
    }
    true
}
