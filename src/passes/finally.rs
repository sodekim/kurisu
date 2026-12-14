//! `finally` recognition (ADR 0009).
//!
//! javac lowers `try { B } finally { F }` into `try { B; copies of F } catch
//! (Throwable t) { F; throw t; }`. The handler shape alone is indistinguishable
//! from a user-written `catch (Throwable t) { F; throw t; }`, so folding needs
//! all five conditions: exactly one catch-all clause, a handler body of the
//! form `F; throw t` with `t` used nowhere else, an `F` that completes
//! normally, a copy of `F` before every terminator of the try body (and none
//! left on its normal fall-through), and an `F` within the sugar budget.
//!
//! Anything else keeps the desugared form, which is already correct Java; the
//! only visible trace is `PassStats::skipped`. Abrupt finally bodies
//! (`try { return n; } finally { return -n; }`) never fold because their
//! handler does not end in `athrow`.
//!
//! Copy identity is structural: the copy is the same bytecode sequence, so it
//! compares equal except for the compiler-made temporaries every instance gets
//! (`VarInfo.synthetic`). Those are matched positionally; a source variable
//! (`LocalId` with an LVT range) must be literally the same local, which is
//! what `coalesce` guarantees before this pass runs.

use std::collections::BTreeMap;

use crate::diag::PassStats;
use crate::ir::body::{Body, Catch, Expr, ExprKind, LValue, Stmt};
use crate::ir::region::CatchKinds;
use crate::ir::table::VarTable;
use crate::ir::value::LocalId;

/// Upper bound on the `F` statement count. The constant belongs to the sugar
/// budget family (ADR 0005); a larger finally is left desugared.
const MAX_FINALLY_STMTS: usize = 64;

pub(crate) fn run(body: &mut Body) -> PassStats {
    let mut stats = PassStats::default();
    let vars = &body.vars;
    fold_stmt(&mut body.root, vars, &mut stats);
    stats
}

fn fold_stmt(stmt: &mut Stmt, vars: &VarTable, stats: &mut PassStats) {
    match stmt {
        Stmt::LocalClass(_) => {}
        Stmt::Seq(stmts) => {
            for stmt in stmts {
                fold_stmt(stmt, vars, stats);
            }
        }
        Stmt::If { then_, else_, .. } => {
            fold_stmt(then_, vars, stats);
            if let Some(else_) = else_ {
                fold_stmt(else_, vars, stats);
            }
        }
        Stmt::Switch { cases, default, .. } => {
            for case in cases {
                for stmt in &mut case.body {
                    fold_stmt(stmt, vars, stats);
                }
            }
            if let Some(default) = default {
                fold_stmt(default, vars, stats);
            }
        }
        Stmt::While { body, .. }
        | Stmt::DoWhile { body, .. }
        | Stmt::ForEach { body, .. }
        | Stmt::Labeled { body, .. } => fold_stmt(body, vars, stats),
        Stmt::For {
            init, update, body, ..
        } => {
            for stmt in init.iter_mut().chain(update.iter_mut()) {
                fold_stmt(stmt, vars, stats);
            }
            fold_stmt(body, vars, stats);
        }
        Stmt::Try {
            body,
            catches,
            finally_,
            ..
        } => {
            // Innermost first: a nested finally folds before the outer one so
            // the outer copy check sees the already-folded shape.
            fold_stmt(body, vars, stats);
            for clause in catches {
                fold_stmt(&mut clause.body, vars, stats);
            }
            if let Some(finally_) = finally_ {
                fold_stmt(finally_, vars, stats);
            }
            try_fold(stmt, vars, stats);
        }
        Stmt::VarDecl { .. }
        | Stmt::Assign { .. }
        | Stmt::CtorCall { .. }
        | Stmt::Expr(_)
        | Stmt::MonitorEnter(_)
        | Stmt::MonitorExit(_)
        | Stmt::Synchronized { .. }
        | Stmt::Break(_)
        | Stmt::Continue(_)
        | Stmt::Return(_)
        | Stmt::Throw(_)
        | Stmt::Assert { .. }
        | Stmt::Empty => {}
    }
}

fn try_fold(stmt: &mut Stmt, vars: &VarTable, stats: &mut PassStats) {
    let Stmt::Try {
        resources,
        body,
        catches,
        finally_,
    } = stmt
    else {
        return;
    };
    if !resources.is_empty() || finally_.is_some() {
        return;
    }
    // Exactly one catch-all clause, and it must be the last one: javac puts
    // the compiler-generated finally handler after the user catches, and user
    // code cannot write a clause after a catch-all.
    let any_positions: Vec<usize> = catches
        .iter()
        .enumerate()
        .filter(|(_, clause)| clause.kinds == CatchKinds::Any)
        .map(|(index, _)| index)
        .collect();
    let [any_position] = any_positions.as_slice() else {
        stats.skipped = stats.skipped.saturating_add(1);
        return;
    };
    if *any_position + 1 != catches.len() {
        stats.skipped = stats.skipped.saturating_add(1);
        return;
    }
    let clause = &catches[*any_position];
    // The synchronized exit handler has exactly this shape
    // (`monitorexit saved; throw t;`). Machine-code handlers have priority
    // over user constructs (ADR 0009), so leave it for the synchronized pass.
    if is_monitor_handler(clause) {
        return;
    }
    let Some(finally) = handler_finally(clause) else {
        stats.skipped = stats.skipped.saturating_add(1);
        return;
    };
    if finally.is_empty() || finally.len() > MAX_FINALLY_STMTS || !completes_normally(&finally) {
        stats.skipped = stats.skipped.saturating_add(1);
        return;
    }
    // javac prefixes a copy of `F` to every return/break/continue. When the
    // copy writes a local that the terminator path observes (for example a
    // loop-exit phi materialized before `break`), stripping the copy would
    // make that observation read the pre-finally value. Keep the desugared
    // form instead: it is already valid Java and preserves the order.
    if has_abrupt(body) && writes_any_local(&finally) {
        stats.skipped = stats.skipped.saturating_add(1);
        return;
    }
    let mut trimmed_body = body.as_ref().clone();
    if !terminators_covered(&trimmed_body, &finally, vars)
        || !strip_copies(&mut trimmed_body, &finally, vars, true)
    {
        stats.skipped = stats.skipped.saturating_add(1);
        return;
    }
    let mut remaining = Vec::with_capacity(catches.len().saturating_sub(1));
    for (index, clause) in catches.iter().enumerate() {
        if index == *any_position {
            continue;
        }
        let mut clause_body = clause.body.as_ref().clone();
        if !terminators_covered(&clause_body, &finally, vars)
            || !strip_copies(&mut clause_body, &finally, vars, true)
        {
            stats.skipped = stats.skipped.saturating_add(1);
            return;
        }
        remaining.push(Catch {
            kinds: clause.kinds.clone(),
            param: clause.param,
            body: Box::new(clause_body),
        });
    }
    *stmt = Stmt::Try {
        resources: Vec::new(),
        body: Box::new(trimmed_body),
        catches: remaining,
        finally_: Some(Box::new(Stmt::Seq(finally))),
    };
    stats.changed = true;
    stats.rewritten = stats.rewritten.saturating_add(1);
}

fn is_monitor_handler(clause: &Catch) -> bool {
    let Stmt::Seq(items) = clause.body.as_ref() else {
        return false;
    };
    matches!(
        items.as_slice(),
        [Stmt::MonitorExit(Expr {
            kind: ExprKind::Local(_),
            ..
        }), Stmt::Throw(Expr {
            kind: ExprKind::Local(thrown),
            ..
        })] if *thrown == clause.param
    )
}

fn handler_finally(clause: &Catch) -> Option<Vec<Stmt>> {
    let Stmt::Seq(items) = clause.body.as_ref() else {
        return None;
    };
    let (last, rest) = items.split_last()?;
    if !is_throw_of(last, clause.param) {
        return None;
    }
    let mut reads_param = false;
    for stmt in rest {
        visit_reads(stmt, &mut |local| {
            if local == clause.param {
                reads_param = true;
            }
        });
    }
    if reads_param {
        return None;
    }
    Some(rest.to_vec())
}

fn is_throw_of(stmt: &Stmt, local: LocalId) -> bool {
    matches!(
        stmt,
        Stmt::Throw(Expr {
            kind: ExprKind::Local(used),
            ..
        }) if *used == local
    )
}

/// `true` when every path of the list completes normally (no `return`/`throw`/
/// `break`/`continue` at any depth).
fn completes_normally(stmts: &[Stmt]) -> bool {
    !stmts.iter().any(has_abrupt)
}

fn has_abrupt(stmt: &Stmt) -> bool {
    match stmt {
        Stmt::Seq(stmts) => stmts.iter().any(has_abrupt),
        Stmt::If { then_, else_, .. } => {
            has_abrupt(then_) || else_.as_ref().is_some_and(|else_| has_abrupt(else_))
        }
        Stmt::Switch { cases, default, .. } => {
            cases.iter().any(|case| case.body.iter().any(has_abrupt))
                || default.as_ref().is_some_and(|default| has_abrupt(default))
        }
        Stmt::While { body, .. }
        | Stmt::DoWhile { body, .. }
        | Stmt::ForEach { body, .. }
        | Stmt::Labeled { body, .. } => has_abrupt(body),
        Stmt::For {
            init, update, body, ..
        } => init.iter().any(has_abrupt) || update.iter().any(has_abrupt) || has_abrupt(body),
        Stmt::Try {
            body,
            catches,
            finally_,
            ..
        } => {
            has_abrupt(body)
                || catches.iter().any(|clause| has_abrupt(&clause.body))
                || finally_
                    .as_ref()
                    .is_some_and(|finally_| has_abrupt(finally_))
        }
        Stmt::Return(_) | Stmt::Throw(_) | Stmt::Break(_) | Stmt::Continue(_) => true,
        _ => false,
    }
}

fn writes_any_local(stmts: &[Stmt]) -> bool {
    stmts.iter().any(writes_local)
}

fn writes_local(stmt: &Stmt) -> bool {
    match stmt {
        Stmt::LocalClass(_) => false,
        Stmt::Seq(stmts) => stmts.iter().any(writes_local),
        Stmt::VarDecl { init, .. } => init.as_ref().is_some_and(writes_local_expr),
        Stmt::Assign { target, value, .. } => {
            matches!(target, LValue::Local(_))
                || writes_local_lvalue(target)
                || writes_local_expr(value)
        }
        Stmt::CtorCall { args, .. } => args.iter().any(writes_local_expr),
        Stmt::Expr(expr) | Stmt::Return(Some(expr)) | Stmt::Throw(expr) => writes_local_expr(expr),
        Stmt::Assert { cond, detail } => {
            writes_local_expr(cond) || detail.as_ref().is_some_and(writes_local_expr)
        }
        Stmt::MonitorEnter(expr) | Stmt::MonitorExit(expr) => writes_local_expr(expr),
        Stmt::Synchronized { lock, body } => writes_local_expr(lock) || writes_local(body),
        Stmt::If { cond, then_, else_ } => {
            writes_local_expr(cond)
                || writes_local(then_)
                || else_.as_ref().is_some_and(|else_| writes_local(else_))
        }
        Stmt::Switch {
            selector,
            cases,
            default,
        } => {
            writes_local_expr(selector)
                || cases.iter().any(|case| case.body.iter().any(writes_local))
                || default
                    .as_ref()
                    .is_some_and(|default| writes_local(default))
        }
        Stmt::While { cond, body } => writes_local_expr(cond) || writes_local(body),
        Stmt::DoWhile { body, cond } => writes_local(body) || writes_local_expr(cond),
        Stmt::For {
            init,
            cond,
            update,
            body,
        } => {
            init.iter().chain(update.iter()).any(writes_local)
                || cond.as_ref().is_some_and(writes_local_expr)
                || writes_local(body)
        }
        Stmt::ForEach { iterable, body, .. } => writes_local_expr(iterable) || writes_local(body),
        Stmt::Try {
            resources,
            body,
            catches,
            finally_,
        } => {
            resources.iter().any(|r| writes_local_expr(&r.init))
                || writes_local(body)
                || catches.iter().any(|c| writes_local(&c.body))
                || finally_.as_ref().is_some_and(|f| writes_local(f))
        }
        Stmt::Labeled { body, .. } => writes_local(body),
        Stmt::Break(_) | Stmt::Continue(_) | Stmt::Return(None) | Stmt::Empty => false,
    }
}

fn writes_local_lvalue(target: &LValue) -> bool {
    match target {
        LValue::Local(_) => true,
        LValue::Field { target, .. } => target.as_ref().is_some_and(writes_local_expr),
        LValue::Array { array, index } => writes_local_expr(array) || writes_local_expr(index),
    }
}

fn writes_local_expr(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::NewAnon { args, .. } => args.iter().any(writes_local_expr),
        ExprKind::Capture { .. } => false,
        ExprKind::FieldGet { target, .. } => target.as_deref().is_some_and(writes_local_expr),
        ExprKind::ArrayLoad { array, index } => {
            writes_local_expr(array) || writes_local_expr(index)
        }
        ExprKind::Invoke { args, .. } => args.iter().any(writes_local_expr),
        ExprKind::NewArray { dims, .. } => dims.iter().any(writes_local_expr),
        ExprKind::ArrayInit { values, .. } => values.iter().any(writes_local_expr),
        ExprKind::Cast { value, .. } | ExprKind::UnOp { value, .. } => writes_local_expr(value),
        ExprKind::BinOp { lhs, rhs, .. } => writes_local_expr(lhs) || writes_local_expr(rhs),
        ExprKind::InstanceOf { value, .. } | ExprKind::Length(value) => writes_local_expr(value),
        ExprKind::Ternary { cond, then_, else_ } => {
            writes_local_expr(cond) || writes_local_expr(then_) || writes_local_expr(else_)
        }
        ExprKind::Lambda { captures, .. } => captures.iter().any(writes_local_expr),
        ExprKind::MethodRef { receiver, .. } => {
            receiver.as_ref().is_some_and(|r| writes_local_expr(r))
        }
        ExprKind::Const(_) | ExprKind::Local(_) | ExprKind::New(_) | ExprKind::OuterThis { .. } => {
            false
        }
    }
}

/// Every visible terminator of the try body must be preceded by a copy of `F`.
/// A `Throw` is exempt: javac does not inline a copy on the throw path because
/// the catch-all handler runs `F` itself, and after folding the `finally`
/// mechanism covers exactly that path.
fn terminators_covered(stmt: &Stmt, finally: &[Stmt], vars: &VarTable) -> bool {
    match stmt {
        Stmt::Seq(stmts) => {
            for (index, item) in stmts.iter().enumerate() {
                if is_copy_terminator(item) && copy_before(stmts, index, finally, vars).is_none() {
                    return false;
                }
                if !terminators_covered(item, finally, vars) {
                    return false;
                }
            }
            true
        }
        Stmt::If { then_, else_, .. } => {
            terminators_covered(then_, finally, vars)
                && else_
                    .as_ref()
                    .is_none_or(|else_| terminators_covered(else_, finally, vars))
        }
        Stmt::Switch { cases, default, .. } => {
            cases.iter().all(|case| {
                case.body
                    .iter()
                    .all(|stmt| terminators_covered(stmt, finally, vars))
            }) && default
                .as_ref()
                .is_none_or(|default| terminators_covered(default, finally, vars))
        }
        Stmt::While { body, .. }
        | Stmt::DoWhile { body, .. }
        | Stmt::ForEach { body, .. }
        | Stmt::Labeled { body, .. } => terminators_covered(body, finally, vars),
        Stmt::For {
            init, update, body, ..
        } => {
            init.iter()
                .all(|stmt| terminators_covered(stmt, finally, vars))
                && update
                    .iter()
                    .all(|stmt| terminators_covered(stmt, finally, vars))
                && terminators_covered(body, finally, vars)
        }
        Stmt::Try {
            body,
            catches,
            finally_,
            ..
        } => {
            terminators_covered(body, finally, vars)
                && catches
                    .iter()
                    .all(|clause| terminators_covered(&clause.body, finally, vars))
                && finally_
                    .as_ref()
                    .is_none_or(|finally_| terminators_covered(finally_, finally, vars))
        }
        _ => true,
    }
}

/// The terminator kinds javac prefixes with an inline copy. `Throw` is
/// deliberately absent (see `terminators_covered`).
fn is_copy_terminator(stmt: &Stmt) -> bool {
    matches!(stmt, Stmt::Return(_) | Stmt::Break(_) | Stmt::Continue(_))
}

/// Remove every copy of `F` from the try body: one before each terminator and
/// one on the normal fall-through (`top`, or the trailing position of a
/// statement list that ends the try body's normal path).
fn strip_copies(stmt: &mut Stmt, finally: &[Stmt], vars: &VarTable, top: bool) -> bool {
    match stmt {
        Stmt::Seq(stmts) => {
            if !strip_list(stmts, finally, vars) {
                return false;
            }
            if top {
                strip_trailing(stmt, finally, vars);
            }
            true
        }
        Stmt::If { then_, else_, .. } => {
            strip_copies(then_, finally, vars, false)
                && else_
                    .as_mut()
                    .is_none_or(|else_| strip_copies(else_, finally, vars, false))
        }
        Stmt::Switch { cases, default, .. } => {
            for case in cases {
                if !strip_list(&mut case.body, finally, vars) {
                    return false;
                }
            }
            match default {
                Some(default) => strip_copies(default, finally, vars, false),
                None => true,
            }
        }
        Stmt::While { body, .. }
        | Stmt::DoWhile { body, .. }
        | Stmt::ForEach { body, .. }
        | Stmt::Labeled { body, .. } => strip_copies(body, finally, vars, false),
        Stmt::For {
            init, update, body, ..
        } => {
            for item in init.iter_mut().chain(update.iter_mut()) {
                if !strip_copies(item, finally, vars, false) {
                    return false;
                }
            }
            strip_copies(body, finally, vars, false)
        }
        Stmt::Try {
            body,
            catches,
            finally_,
            ..
        } => {
            strip_copies(body, finally, vars, false)
                && catches
                    .iter_mut()
                    .all(|clause| strip_copies(&mut clause.body, finally, vars, false))
                && match finally_ {
                    Some(finally_) => strip_copies(finally_, finally, vars, false),
                    None => true,
                }
        }
        _ => true,
    }
}

fn strip_list(stmts: &mut Vec<Stmt>, finally: &[Stmt], vars: &VarTable) -> bool {
    let mut index = 0;
    while index < stmts.len() {
        if is_copy_terminator(&stmts[index]) {
            let Some(start) = copy_before(stmts, index, finally, vars) else {
                return false;
            };
            stmts.drain(start..start + finally.len());
            // The terminator shifted left by the removed window; skip it.
            index = index - finally.len() + 1;
            continue;
        }
        if !strip_copies(&mut stmts[index], finally, vars, false) {
            return false;
        }
        index += 1;
    }
    true
}

/// Remove the copy that precedes a normal fall-through out of the try body. It
/// sits at the trailing end of the try body's list, or of a trailing `if` arm
/// that reaches that end (javac keeps the copy inside the arm when the other
/// arm throws).
fn strip_trailing(stmt: &mut Stmt, finally: &[Stmt], vars: &VarTable) {
    match stmt {
        Stmt::Seq(stmts) => {
            if let Some(start) = copy_before_end(stmts, finally, vars) {
                stmts.drain(start..start + finally.len());
            }
            if let Some(last) = stmts.last_mut() {
                strip_trailing(last, finally, vars);
            }
        }
        Stmt::If { then_, else_, .. } => {
            strip_trailing(then_, finally, vars);
            if let Some(else_) = else_ {
                strip_trailing(else_, finally, vars);
            }
        }
        _ => {}
    }
}

/// How many synthetic-temporary statements may sit between a copy of `F` and
/// the terminator it guards. `convert` materializes a return value into a
/// fresh temporary when the same slot is stored again elsewhere, and `coalesce`
/// keeps that temporary distinct because it has no LVT range.
const GLUE_LIMIT: usize = 4;

/// Start index of the copy of `F` that guards the terminator at `term_index`,
/// skipping a short run of compiler-made temporary statements in between.
fn copy_before(
    stmts: &[Stmt],
    term_index: usize,
    finally: &[Stmt],
    vars: &VarTable,
) -> Option<usize> {
    let mut end = term_index;
    for _ in 0..=GLUE_LIMIT {
        if end >= finally.len() && window_matches(&stmts[end - finally.len()..end], finally, vars) {
            return Some(end - finally.len());
        }
        if end == 0 || !is_glue(&stmts[end - 1], vars) {
            return None;
        }
        end -= 1;
    }
    None
}

/// Same as `copy_before`, for the copy that precedes the normal fall-through
/// at the end of a statement list.
fn copy_before_end(stmts: &[Stmt], finally: &[Stmt], vars: &VarTable) -> Option<usize> {
    let mut end = stmts.len();
    for _ in 0..=GLUE_LIMIT {
        if end >= finally.len() && window_matches(&stmts[end - finally.len()..end], finally, vars) {
            return Some(end - finally.len());
        }
        if end == 0 || !is_glue(&stmts[end - 1], vars) {
            return None;
        }
        end -= 1;
    }
    None
}

/// A statement that only shuttles a value into a compiler-made temporary.
fn is_glue(stmt: &Stmt, vars: &VarTable) -> bool {
    let trivial = |expr: &Expr| matches!(expr.kind, ExprKind::Local(_) | ExprKind::Const(_));
    match stmt {
        Stmt::VarDecl { local, init, .. } => {
            vars.get(*local).is_some_and(|info| info.synthetic) && init.as_ref().is_none_or(trivial)
        }
        Stmt::Assign {
            target: LValue::Local(local),
            op: None,
            value,
        } => vars.get(*local).is_some_and(|info| info.synthetic) && trivial(value),
        _ => false,
    }
}

/// `candidate` is a copy of `finally` when the statements match structurally
/// with synthetic temporaries matched positionally.
fn window_matches(candidate: &[Stmt], finally: &[Stmt], vars: &VarTable) -> bool {
    if candidate.len() != finally.len() {
        return false;
    }
    let mut matcher = Matcher {
        vars,
        synthetic: BTreeMap::new(),
    };
    candidate
        .iter()
        .zip(finally)
        .all(|(candidate, finally)| matcher.stmt(candidate, finally))
}

struct Matcher<'a> {
    vars: &'a VarTable,
    synthetic: BTreeMap<LocalId, LocalId>,
}

impl Matcher<'_> {
    fn local(&mut self, candidate: LocalId, finally: LocalId) -> bool {
        let candidate_synthetic = self.vars.get(candidate).is_some_and(|info| info.synthetic);
        let finally_synthetic = self.vars.get(finally).is_some_and(|info| info.synthetic);
        match (candidate_synthetic, finally_synthetic) {
            (true, true) => match self.synthetic.get(&finally) {
                Some(mapped) => *mapped == candidate,
                None => {
                    self.synthetic.insert(finally, candidate);
                    true
                }
            },
            (false, false) => candidate == finally,
            _ => false,
        }
    }

    fn stmt(&mut self, candidate: &Stmt, finally: &Stmt) -> bool {
        match (candidate, finally) {
            (Stmt::Seq(candidate), Stmt::Seq(finally)) => self.stmts(candidate, finally),
            (
                Stmt::VarDecl {
                    local: candidate_local,
                    init: candidate_init,
                    ..
                },
                Stmt::VarDecl {
                    local: finally_local,
                    init: finally_init,
                    ..
                },
            ) => {
                self.local(*candidate_local, *finally_local)
                    && match (candidate_init, finally_init) {
                        (None, None) => true,
                        (Some(candidate), Some(finally)) => self.expr(candidate, finally),
                        _ => false,
                    }
            }
            (
                Stmt::Assign {
                    target: candidate_target,
                    op: candidate_op,
                    value: candidate_value,
                },
                Stmt::Assign {
                    target: finally_target,
                    op: finally_op,
                    value: finally_value,
                },
            ) => {
                candidate_op == finally_op
                    && self.lvalue(candidate_target, finally_target)
                    && self.expr(candidate_value, finally_value)
            }
            (
                Stmt::CtorCall {
                    target: candidate_target,
                    args: candidate_args,
                },
                Stmt::CtorCall {
                    target: finally_target,
                    args: finally_args,
                },
            ) => candidate_target == finally_target && self.args(candidate_args, finally_args),
            (Stmt::Expr(candidate), Stmt::Expr(finally)) => self.expr(candidate, finally),
            (Stmt::MonitorEnter(candidate), Stmt::MonitorEnter(finally)) => {
                self.expr(candidate, finally)
            }
            (Stmt::MonitorExit(candidate), Stmt::MonitorExit(finally)) => {
                self.expr(candidate, finally)
            }
            (
                Stmt::If {
                    cond: candidate_cond,
                    then_: candidate_then,
                    else_: candidate_else,
                },
                Stmt::If {
                    cond: finally_cond,
                    then_: finally_then,
                    else_: finally_else,
                },
            ) => {
                self.expr(candidate_cond, finally_cond)
                    && self.stmt(candidate_then, finally_then)
                    && match (candidate_else, finally_else) {
                        (None, None) => true,
                        (Some(candidate), Some(finally)) => self.stmt(candidate, finally),
                        _ => false,
                    }
            }
            (
                Stmt::Switch {
                    selector: candidate_selector,
                    cases: candidate_cases,
                    default: candidate_default,
                },
                Stmt::Switch {
                    selector: finally_selector,
                    cases: finally_cases,
                    default: finally_default,
                },
            ) => {
                self.expr(candidate_selector, finally_selector)
                    && candidate_cases.len() == finally_cases.len()
                    && candidate_cases.iter().zip(finally_cases).all(|(c, f)| {
                        c.keys == f.keys
                            && c.falls_through == f.falls_through
                            && c.is_default == f.is_default
                            && self.stmts(&c.body, &f.body)
                    })
                    && match (candidate_default, finally_default) {
                        (None, None) => true,
                        (Some(candidate), Some(finally)) => self.stmt(candidate, finally),
                        _ => false,
                    }
            }
            (
                Stmt::While {
                    cond: candidate_cond,
                    body: candidate_body,
                },
                Stmt::While {
                    cond: finally_cond,
                    body: finally_body,
                },
            ) => self.expr(candidate_cond, finally_cond) && self.stmt(candidate_body, finally_body),
            (
                Stmt::DoWhile {
                    body: candidate_body,
                    cond: candidate_cond,
                },
                Stmt::DoWhile {
                    body: finally_body,
                    cond: finally_cond,
                },
            ) => self.stmt(candidate_body, finally_body) && self.expr(candidate_cond, finally_cond),
            (
                Stmt::For {
                    init: candidate_init,
                    cond: candidate_cond,
                    update: candidate_update,
                    body: candidate_body,
                },
                Stmt::For {
                    init: finally_init,
                    cond: finally_cond,
                    update: finally_update,
                    body: finally_body,
                },
            ) => {
                self.stmts(candidate_init, finally_init)
                    && match (candidate_cond, finally_cond) {
                        (None, None) => true,
                        (Some(candidate), Some(finally)) => self.expr(candidate, finally),
                        _ => false,
                    }
                    && self.stmts(candidate_update, finally_update)
                    && self.stmt(candidate_body, finally_body)
            }
            (
                Stmt::ForEach {
                    local: candidate_local,
                    iterable: candidate_iterable,
                    body: candidate_body,
                    ..
                },
                Stmt::ForEach {
                    local: finally_local,
                    iterable: finally_iterable,
                    body: finally_body,
                    ..
                },
            ) => {
                self.local(*candidate_local, *finally_local)
                    && self.expr(candidate_iterable, finally_iterable)
                    && self.stmt(candidate_body, finally_body)
            }
            (
                Stmt::Try {
                    resources: candidate_resources,
                    body: candidate_body,
                    catches: candidate_catches,
                    finally_: candidate_finally,
                },
                Stmt::Try {
                    resources: finally_resources,
                    body: finally_body,
                    catches: finally_catches,
                    finally_: finally_finally,
                },
            ) => {
                candidate_resources.len() == finally_resources.len()
                    && candidate_resources
                        .iter()
                        .zip(finally_resources)
                        .all(|(c, f)| self.local(c.local, f.local) && self.expr(&c.init, &f.init))
                    && self.stmt(candidate_body, finally_body)
                    && candidate_catches.len() == finally_catches.len()
                    && candidate_catches.iter().zip(finally_catches).all(|(c, f)| {
                        c.kinds == f.kinds
                            && self.local(c.param, f.param)
                            && self.stmt(&c.body, &f.body)
                    })
                    && match (candidate_finally, finally_finally) {
                        (None, None) => true,
                        (Some(candidate), Some(finally)) => self.stmt(candidate, finally),
                        _ => false,
                    }
            }
            (
                Stmt::Labeled {
                    label: candidate_label,
                    body: candidate_body,
                },
                Stmt::Labeled {
                    label: finally_label,
                    body: finally_body,
                },
            ) => candidate_label == finally_label && self.stmt(candidate_body, finally_body),
            (Stmt::Break(candidate), Stmt::Break(finally)) => candidate == finally,
            (Stmt::Continue(candidate), Stmt::Continue(finally)) => candidate == finally,
            (Stmt::Return(None), Stmt::Return(None)) => true,
            (Stmt::Return(Some(candidate)), Stmt::Return(Some(finally))) => {
                self.expr(candidate, finally)
            }
            (Stmt::Throw(candidate), Stmt::Throw(finally)) => self.expr(candidate, finally),
            (Stmt::Empty, Stmt::Empty) => true,
            _ => false,
        }
    }

    fn stmts(&mut self, candidate: &[Stmt], finally: &[Stmt]) -> bool {
        candidate.len() == finally.len()
            && candidate
                .iter()
                .zip(finally)
                .all(|(candidate, finally)| self.stmt(candidate, finally))
    }

    fn args(&mut self, candidate: &[Expr], finally: &[Expr]) -> bool {
        candidate.len() == finally.len()
            && candidate
                .iter()
                .zip(finally)
                .all(|(candidate, finally)| self.expr(candidate, finally))
    }

    fn lvalue(&mut self, candidate: &LValue, finally: &LValue) -> bool {
        match (candidate, finally) {
            (LValue::Local(candidate), LValue::Local(finally)) => self.local(*candidate, *finally),
            (
                LValue::Field {
                    target: candidate_target,
                    name: candidate_name,
                    is_static: candidate_static,
                    ..
                },
                LValue::Field {
                    target: finally_target,
                    name: finally_name,
                    is_static: finally_static,
                    ..
                },
            ) => {
                candidate_name == finally_name
                    && candidate_static == finally_static
                    && match (candidate_target, finally_target) {
                        (None, None) => true,
                        (Some(candidate), Some(finally)) => self.expr(candidate, finally),
                        _ => false,
                    }
            }
            (
                LValue::Array {
                    array: candidate_array,
                    index: candidate_index,
                },
                LValue::Array {
                    array: finally_array,
                    index: finally_index,
                },
            ) => {
                self.expr(candidate_array, finally_array)
                    && self.expr(candidate_index, finally_index)
            }
            _ => false,
        }
    }

    fn expr(&mut self, candidate: &Expr, finally: &Expr) -> bool {
        match (&candidate.kind, &finally.kind) {
            (ExprKind::Const(candidate), ExprKind::Const(finally)) => candidate == finally,
            (ExprKind::Local(candidate), ExprKind::Local(finally)) => {
                self.local(*candidate, *finally)
            }
            (
                ExprKind::FieldGet {
                    target: candidate_target,
                    name: candidate_name,
                    is_static: candidate_static,
                    ..
                },
                ExprKind::FieldGet {
                    target: finally_target,
                    name: finally_name,
                    is_static: finally_static,
                    ..
                },
            ) => {
                candidate_name == finally_name
                    && candidate_static == finally_static
                    && match (candidate_target, finally_target) {
                        (None, None) => true,
                        (Some(candidate), Some(finally)) => self.expr(candidate, finally),
                        _ => false,
                    }
            }
            (
                ExprKind::ArrayLoad {
                    array: candidate_array,
                    index: candidate_index,
                },
                ExprKind::ArrayLoad {
                    array: finally_array,
                    index: finally_index,
                },
            ) => {
                self.expr(candidate_array, finally_array)
                    && self.expr(candidate_index, finally_index)
            }
            (
                ExprKind::Invoke {
                    kind: candidate_kind,
                    owner: candidate_owner,
                    name: candidate_name,
                    args: candidate_args,
                    ..
                },
                ExprKind::Invoke {
                    kind: finally_kind,
                    owner: finally_owner,
                    name: finally_name,
                    args: finally_args,
                    ..
                },
            ) => {
                candidate_kind == finally_kind
                    && candidate_owner == finally_owner
                    && candidate_name == finally_name
                    && self.args(candidate_args, finally_args)
            }
            (ExprKind::New(candidate), ExprKind::New(finally)) => candidate == finally,
            (
                ExprKind::NewArray {
                    dims: candidate_dims,
                    ..
                },
                ExprKind::NewArray {
                    dims: finally_dims, ..
                },
            ) => self.args(candidate_dims, finally_dims),
            (
                ExprKind::Cast {
                    value: candidate_value,
                    ..
                },
                ExprKind::Cast {
                    value: finally_value,
                    ..
                },
            ) => self.expr(candidate_value, finally_value),
            (
                ExprKind::BinOp {
                    op: candidate_op,
                    lhs: candidate_lhs,
                    rhs: candidate_rhs,
                },
                ExprKind::BinOp {
                    op: finally_op,
                    lhs: finally_lhs,
                    rhs: finally_rhs,
                },
            ) => {
                candidate_op == finally_op
                    && self.expr(candidate_lhs, finally_lhs)
                    && self.expr(candidate_rhs, finally_rhs)
            }
            (
                ExprKind::UnOp {
                    op: candidate_op,
                    value: candidate_value,
                },
                ExprKind::UnOp {
                    op: finally_op,
                    value: finally_value,
                },
            ) => candidate_op == finally_op && self.expr(candidate_value, finally_value),
            (
                ExprKind::InstanceOf {
                    value: candidate_value,
                    ..
                },
                ExprKind::InstanceOf {
                    value: finally_value,
                    ..
                },
            ) => self.expr(candidate_value, finally_value),
            (ExprKind::Length(candidate), ExprKind::Length(finally)) => {
                self.expr(candidate, finally)
            }
            (
                ExprKind::Ternary {
                    cond: candidate_cond,
                    then_: candidate_then,
                    else_: candidate_else,
                },
                ExprKind::Ternary {
                    cond: finally_cond,
                    then_: finally_then,
                    else_: finally_else,
                },
            ) => {
                self.expr(candidate_cond, finally_cond)
                    && self.expr(candidate_then, finally_then)
                    && self.expr(candidate_else, finally_else)
            }
            _ => false,
        }
    }
}

fn visit_reads(stmt: &Stmt, visit: &mut impl FnMut(LocalId)) {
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
        Stmt::Break(_) | Stmt::Continue(_) => {}
        Stmt::MonitorEnter(expr) | Stmt::MonitorExit(expr) => visit_expr_reads(expr, visit),
        Stmt::Synchronized { lock, body } => {
            visit_expr_reads(lock, visit);
            visit_reads(body, visit);
        }
        Stmt::Return(None) | Stmt::Empty => {}
    }
}

fn visit_lvalue_reads(target: &LValue, visit: &mut impl FnMut(LocalId)) {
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

fn visit_expr_reads(expr: &Expr, visit: &mut impl FnMut(LocalId)) {
    match &expr.kind {
        ExprKind::NewAnon { .. } | ExprKind::Capture { .. } => {}
        ExprKind::Const(_) | ExprKind::New(_) | ExprKind::OuterThis { .. } => {}
        ExprKind::Local(local) => visit(*local),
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
        // A lambda body is a finished IR-B of its own; the outer pass only
        // reads the captures. Same rule as the other passes.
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
        ExprKind::Cast { value, .. }
        | ExprKind::UnOp { value, .. }
        | ExprKind::InstanceOf { value, .. }
        | ExprKind::Length(value) => visit_expr_reads(value, visit),
        ExprKind::BinOp { lhs, rhs, .. } => {
            visit_expr_reads(lhs, visit);
            visit_expr_reads(rhs, visit);
        }
        ExprKind::Ternary { cond, then_, else_ } => {
            visit_expr_reads(cond, visit);
            visit_expr_reads(then_, visit);
            visit_expr_reads(else_, visit);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::body::{Catch, ExprKind};
    use crate::ir::table::TypeTable;
    use crate::ir::value::{LocalId, ValueId};
    use crate::model::{Constant, TypeRef};

    fn expr(kind: ExprKind) -> Expr {
        Expr::new(kind, crate::ir::table::TypeVarId(0), 0)
    }

    fn body_with_finally() -> (Body, LocalId, LocalId) {
        let param = LocalId::new(2, 0);
        let value = LocalId::new(1, 0);
        let copy = Stmt::VarDecl {
            local: value,
            ty: crate::ir::table::TypeVarId(0),
            init: Some(expr(ExprKind::Const(Constant::Int(1)))),
        };
        let handler = Stmt::Seq(vec![
            copy.clone(),
            Stmt::Throw(expr(ExprKind::Local(param))),
        ]);
        let try_body = Stmt::Seq(vec![
            Stmt::VarDecl {
                local: LocalId::new(0, 0),
                ty: crate::ir::table::TypeVarId(0),
                init: Some(expr(ExprKind::Const(Constant::Int(0)))),
            },
            copy,
            Stmt::Return(Some(expr(ExprKind::Local(value)))),
        ]);
        let root = Stmt::Seq(vec![Stmt::Try {
            resources: Vec::new(),
            body: Box::new(try_body),
            catches: vec![Catch {
                kinds: CatchKinds::Any,
                param,
                body: Box::new(handler),
            }],
            finally_: None,
        }]);
        (
            Body {
                root,
                types: TypeTable::default(),
                vars: VarTable::default(),
            },
            param,
            value,
        )
    }

    #[test]
    fn a_canonical_finally_folds() {
        let (mut body, _, _) = body_with_finally();
        let stats = run(&mut body);
        assert!(stats.changed);
        assert_eq!(stats.rewritten, 1);
        assert_eq!(stats.skipped, 0);
        let Stmt::Seq(items) = &body.root else {
            panic!("root is not a seq");
        };
        let Some(Stmt::Try {
            catches, finally_, ..
        }) = items.first()
        else {
            panic!("no try");
        };
        assert!(catches.is_empty(), "the catch-all clause was folded");
        assert!(finally_.is_some(), "the handler body became the finally");
    }

    #[test]
    fn an_abrupt_finally_stays_desugared() {
        let (mut body, param, _) = body_with_finally();
        // `finally { return ... }`: the handler does not end in `athrow`.
        let Stmt::Seq(items) = &mut body.root else {
            panic!("root is not a seq");
        };
        let Some(Stmt::Try { catches, .. }) = items.first_mut() else {
            panic!("no try");
        };
        let clause = &mut catches[0];
        *clause.body = Stmt::Seq(vec![
            Stmt::VarDecl {
                local: LocalId::new(1, 0),
                ty: crate::ir::table::TypeVarId(0),
                init: Some(expr(ExprKind::Const(Constant::Int(1)))),
            },
            Stmt::Return(Some(expr(ExprKind::Const(Constant::Int(0))))),
        ]);
        let _ = param;
        let stats = run(&mut body);
        assert!(!stats.changed);
        assert_eq!(stats.rewritten, 0);
        assert_eq!(stats.skipped, 1);
        let Stmt::Seq(items) = &body.root else {
            panic!("root is not a seq");
        };
        let Some(Stmt::Try {
            catches, finally_, ..
        }) = items.first()
        else {
            panic!("no try");
        };
        assert_eq!(catches.len(), 1, "the catch-all clause is kept");
        assert!(finally_.is_none());
    }

    #[test]
    fn the_finally_body_is_dropped_from_every_copy() {
        let (mut body, _, _) = body_with_finally();
        let stats = run(&mut body);
        assert_eq!(stats.rewritten, 1);
        let Stmt::Seq(items) = &body.root else {
            panic!("root is not a seq");
        };
        let Some(Stmt::Try { body, .. }) = items.first() else {
            panic!("no try");
        };
        let Stmt::Seq(try_stmts) = body.as_ref() else {
            panic!("no try body");
        };
        assert_eq!(
            try_stmts.len(),
            2,
            "the copy before the return must be gone: {try_stmts:?}"
        );
        let _ = ValueId(0);
        let _ = TypeRef::int();
    }
}
