//! try-with-resources synthesis (ADR 0009).
//!
//! major 52 carries two javac idioms for `try (R r = init) { B }`:
//!
//! * **A** (javac 7/8): `r = init; primary = null; try { B; close(r) }
//!   catch (Throwable t) { primary = t; throw t; }` plus a catch-all close
//!   stub, with `if (r != null) { if (primary != null) try { close(r) }
//!   catch (Throwable s) { primary.addSuppressed(s); } else close(r) }`
//!   before every exit.
//! * **B** (JDK 9+ `--release 8`): no `primary` local; `r.close()` on the
//!   normal path and in the handler, suppression attached to the inbound
//!   exception, and the null check omitted when the initializer is provably
//!   non-null.
//!
//! Recognition needs all four criteria — one resource local assigned once at
//! the header, every `close` resolving to `close()V` on that resource, an
//! `addSuppressed(Throwable)` segment whose primary is a dedicated local (A)
//! or the inbound exception (B), and the whole shape accounted for. Before a
//! layer folds, the read-point closure requires that its resource/primary
//! locals have no reads outside the consumed segment anywhere in the method;
//! a shape that misses one criterion is left *entirely* desugared (never
//! half: the desugared form references `primary`, and a partial fold would
//! reference a variable that no longer exists). `PassStats.skipped` records
//! the miss whenever a candidate was recognized but incomplete.
//!
//! Adjacent resource layers (javac emits one try per resource) fold outer
//! first, then merge `Try { resources: [r1], body: Try { resources: rs,
//! catches: [], finally_: None } }` (through single-statement/empty sequence
//! wrappers) into one `try (r1; rs...)` header at a fixpoint (ADR 0009 v0.3
//! multi-resource invariants).
//!
//! Close stubs are matched by *paths*, not by one exact tree: javac's if
//! polarity depends on block order and either arm may carry the rethrow, so a
//! stub is valid when every leaf of its condition tree tests the resource or
//! the primary for null and every leaf action is `close`, `addSuppressed`,
//! or (inside the catch-all clause) a rethrow of the caught exception.
//!
//! `$closeResource` is not recognized: major 52 javac does not emit it (ADR
//! 0009), so a call to it simply stays a call.

use std::collections::{BTreeMap, BTreeSet};

use crate::diag::PassStats;
use crate::ir::body::{Body, Catch, Expr, ExprKind, LValue, Resource, Stmt};
use crate::ir::region::CatchKinds;
use crate::ir::table::{TypeVarId, VarTable};
use crate::ir::value::LocalId;
use crate::model::{ClassRef, Constant};

/// Recursion guard for the copy-removal and path walks.
const MAX_WALK: usize = 12;

#[derive(Default)]
struct FoldState {
    reads: BTreeMap<LocalId, i32>,
    writes: BTreeMap<LocalId, i32>,
}

pub(crate) fn run(body: &mut Body) -> PassStats {
    let Body { root, vars, .. } = body;
    if has_twr_shape(root) {
        cleanup_dead_phi_chains(root, vars);
    }
    let mut state = FoldState::default();
    adjust_stmt_uses(&mut state, root, 1);
    let mut stats = PassStats::default();
    fold_stmt(root, vars, &mut stats, &mut state, 0);
    // A javac TWR whose fold missed leaves two `Throwable` clauses, which Java
    // rejects ("exception already caught"). Merging them into one catch-all
    // keeps the desugared semantics: store `primary`, run the close stub,
    // rethrow. Run this only after every fold had a chance to fire.
    merge_unfused(root);
    stats
}

fn fold_stmt(
    stmt: &mut Stmt,
    vars: &VarTable,
    stats: &mut PassStats,
    state: &mut FoldState,
    depth: usize,
) {
    if depth > MAX_WALK {
        return;
    }
    match stmt {
        Stmt::Seq(stmts) => {
            fold_list(stmts, vars, stats, state);
            for stmt in stmts.iter_mut() {
                fold_stmt(stmt, vars, stats, state, depth + 1);
            }
        }
        Stmt::If { then_, else_, .. } => {
            fold_stmt(then_, vars, stats, state, depth + 1);
            if let Some(else_) = else_ {
                fold_stmt(else_, vars, stats, state, depth + 1);
            }
        }
        Stmt::Switch { cases, default, .. } => {
            for case in cases {
                fold_list(&mut case.body, vars, stats, state);
                for stmt in &mut case.body {
                    fold_stmt(stmt, vars, stats, state, depth + 1);
                }
            }
            if let Some(default) = default {
                fold_stmt(default, vars, stats, state, depth + 1);
            }
        }
        Stmt::While { body, .. }
        | Stmt::DoWhile { body, .. }
        | Stmt::ForEach { body, .. }
        | Stmt::Labeled { body, .. } => fold_stmt(body, vars, stats, state, depth + 1),
        Stmt::For {
            init, update, body, ..
        } => {
            for stmt in init.iter_mut().chain(update.iter_mut()) {
                fold_stmt(stmt, vars, stats, state, depth + 1);
            }
            fold_stmt(body, vars, stats, state, depth + 1);
        }
        Stmt::Try {
            resources,
            body,
            catches,
            finally_,
        } => {
            fold_stmt(body, vars, stats, state, depth + 1);
            for clause in catches.iter_mut() {
                fold_stmt(&mut clause.body, vars, stats, state, depth + 1);
            }
            if let Some(finally_) = finally_ {
                fold_stmt(finally_, vars, stats, state, depth + 1);
            }
            if !resources.is_empty() {
                merge_resources_from_body(resources, body);
            }
        }
        _ => {}
    }
}

/// Merge adjacent resource layers to a fixpoint: when the body of a folded
/// resource try is exactly another resource try with no catches/finally (or a
/// one-statement wrapper around it), extend the outer resource list and take
/// the inner body (ADR 0009 v0.3 multi-resource invariant 3).
fn sole_try(stmt: &Stmt) -> Option<&Stmt> {
    match stmt {
        Stmt::Try { .. } => Some(stmt),
        Stmt::Seq(items) => {
            let mut found = None;
            for item in items {
                match item {
                    Stmt::Empty => {}
                    other => {
                        let candidate = sole_try(other)?;
                        if found.is_some() {
                            return None;
                        }
                        found = Some(candidate);
                    }
                }
            }
            found
        }
        _ => None,
    }
}

fn take_sole_try(stmt: Stmt) -> Option<Stmt> {
    match stmt {
        Stmt::Try { .. } => Some(stmt),
        Stmt::Seq(items) => {
            let mut found = None;
            for item in items {
                match item {
                    Stmt::Empty => {}
                    other => {
                        if found.is_some() {
                            return None;
                        }
                        found = Some(take_sole_try(other)?);
                    }
                }
            }
            found
        }
        _ => None,
    }
}

fn merge_resources_from_body(resources: &mut Vec<Resource>, body: &mut Box<Stmt>) {
    loop {
        let mergeable = sole_try(body).is_some_and(|try_stmt| {
            matches!(
                try_stmt,
                Stmt::Try {
                    resources,
                    catches,
                    finally_,
                    ..
                } if !resources.is_empty() && catches.is_empty() && finally_.is_none()
            )
        });
        if !mergeable {
            break;
        }
        let replacement = std::mem::replace(&mut **body, Stmt::Empty);
        let Some(Stmt::Try {
            resources: mut inner_resources,
            body: inner_body,
            ..
        }) = take_sole_try(replacement)
        else {
            break;
        };
        resources.append(&mut inner_resources);
        *body = inner_body;
    }
}

fn has_twr_shape(stmt: &Stmt) -> bool {
    match stmt {
        Stmt::Seq(stmts) => {
            (0..stmts.len()).any(|index| match_at(stmts, index).is_some())
                || stmts.iter().any(has_twr_shape)
        }
        Stmt::If { then_, else_, .. } => {
            has_twr_shape(then_) || else_.as_ref().is_some_and(|else_| has_twr_shape(else_))
        }
        Stmt::Switch { cases, default, .. } => {
            cases.iter().any(|case| case.body.iter().any(has_twr_shape))
                || default
                    .as_ref()
                    .is_some_and(|default| has_twr_shape(default))
        }
        Stmt::While { body, .. }
        | Stmt::DoWhile { body, .. }
        | Stmt::ForEach { body, .. }
        | Stmt::Labeled { body, .. } => has_twr_shape(body),
        Stmt::For {
            init, update, body, ..
        } => {
            init.iter().any(has_twr_shape)
                || update.iter().any(has_twr_shape)
                || has_twr_shape(body)
        }
        Stmt::Try {
            body,
            catches,
            finally_,
            ..
        } => {
            has_twr_shape(body)
                || catches.iter().any(|clause| has_twr_shape(&clause.body))
                || finally_
                    .as_ref()
                    .is_some_and(|finally_| has_twr_shape(finally_))
        }
        Stmt::Synchronized { body, .. } => has_twr_shape(body),
        _ => false,
    }
}

/// Multi-resource javac output is a chain of nested try layers. Its join
/// points can carry materialized local-phi copies of a resource slot (and a
/// cast between the resource and a reused catch-parameter slot). Those copies
/// are dead in Java (`VarInfo` has neither LVT range nor name) and would both
/// look like reads outside the folded segment and stop the output compiling
/// when a layer stays desugared. Remove the dead pure-copy chains before the
/// closure check; preserve stores of catch parameters (the A-form primary
/// store is recognized through its slot by `match_primary_catch`).
fn cleanup_dead_phi_chains(root: &mut Stmt, vars: &VarTable) {
    let mut protected = BTreeSet::new();
    collect_catch_param_writes(root, &mut protected);
    for _ in 0..MAX_WALK {
        let mut reads = BTreeMap::new();
        let mut writes = BTreeMap::new();
        for_each_local_use(
            root,
            &mut |local| bump(&mut reads, local, 1),
            &mut |local| bump(&mut writes, local, 1),
        );
        if !remove_dead_copies(root, &reads, &writes, &protected, vars) {
            break;
        }
    }
}

fn collect_catch_param_writes(stmt: &Stmt, protected: &mut BTreeSet<LocalId>) {
    match stmt {
        Stmt::Try {
            body,
            catches,
            finally_,
            ..
        } => {
            for clause in catches {
                collect_writes_from_param(&clause.body, clause.param, protected);
                collect_catch_param_writes(&clause.body, protected);
            }
            collect_catch_param_writes(body, protected);
            if let Some(finally_) = finally_ {
                collect_catch_param_writes(finally_, protected);
            }
        }
        Stmt::Seq(stmts) => {
            for stmt in stmts {
                collect_catch_param_writes(stmt, protected);
            }
        }
        Stmt::If { then_, else_, .. } => {
            collect_catch_param_writes(then_, protected);
            if let Some(else_) = else_ {
                collect_catch_param_writes(else_, protected);
            }
        }
        Stmt::Switch { cases, default, .. } => {
            for case in cases {
                for stmt in &case.body {
                    collect_catch_param_writes(stmt, protected);
                }
            }
            if let Some(default) = default {
                collect_catch_param_writes(default, protected);
            }
        }
        Stmt::While { body, .. }
        | Stmt::DoWhile { body, .. }
        | Stmt::ForEach { body, .. }
        | Stmt::Labeled { body, .. }
        | Stmt::Synchronized { body, .. } => collect_catch_param_writes(body, protected),
        Stmt::For {
            init, update, body, ..
        } => {
            for stmt in init.iter().chain(update.iter()) {
                collect_catch_param_writes(stmt, protected);
            }
            collect_catch_param_writes(body, protected);
        }
        _ => {}
    }
}

fn collect_writes_from_param(stmt: &Stmt, param: LocalId, protected: &mut BTreeSet<LocalId>) {
    match stmt {
        Stmt::Seq(stmts) => {
            for stmt in stmts {
                collect_writes_from_param(stmt, param, protected);
            }
        }
        Stmt::VarDecl {
            local,
            init: Some(init),
            ..
        } => {
            if as_local(init) == Some(param) {
                protected.insert(*local);
            }
        }
        Stmt::Assign {
            target: LValue::Local(local),
            value,
            ..
        } => {
            if as_local(value) == Some(param) {
                protected.insert(*local);
            }
        }
        Stmt::If { then_, else_, .. } => {
            collect_writes_from_param(then_, param, protected);
            if let Some(else_) = else_ {
                collect_writes_from_param(else_, param, protected);
            }
        }
        Stmt::Try {
            body,
            catches,
            finally_,
            ..
        } => {
            collect_writes_from_param(body, param, protected);
            for clause in catches {
                collect_writes_from_param(&clause.body, param, protected);
            }
            if let Some(finally_) = finally_ {
                collect_writes_from_param(finally_, param, protected);
            }
        }
        _ => {}
    }
}

fn removable_dead_copy(
    stmt: &Stmt,
    reads: &BTreeMap<LocalId, i32>,
    protected: &BTreeSet<LocalId>,
    vars: &VarTable,
) -> bool {
    let (target, _) = match stmt {
        Stmt::VarDecl {
            local,
            init: Some(init),
            ..
        } => {
            if !is_local_copy_expr(init) {
                return false;
            }
            (*local, false)
        }
        Stmt::VarDecl { init: None, .. } => return false,
        Stmt::Assign {
            target: LValue::Local(local),
            op: None,
            value,
        } if is_local_copy_expr(value) => (*local, false),
        _ => return false,
    };
    if protected.contains(&target) || reads.get(&target).copied().unwrap_or(0) > 0 {
        return false;
    }
    let internal = vars
        .get(target)
        .is_none_or(|info| info.range.is_none() && info.name.is_none());
    internal
}

fn remove_dead_copies(
    stmt: &mut Stmt,
    reads: &BTreeMap<LocalId, i32>,
    writes: &BTreeMap<LocalId, i32>,
    protected: &BTreeSet<LocalId>,
    vars: &VarTable,
) -> bool {
    let mut changed = false;
    match stmt {
        Stmt::Seq(stmts) => {
            let mut index = 0;
            while index < stmts.len() {
                if remove_dead_copies(&mut stmts[index], reads, writes, protected, vars) {
                    changed = true;
                }
                let bare_dead = matches!(&stmts[index], Stmt::VarDecl { local, init: None, .. }
                    if vars.get(*local).is_some_and(|info| info.synthetic)
                        && !protected.contains(local)
                        && reads.get(local).copied().unwrap_or(0) == 0
                        && writes.get(local).copied().unwrap_or(0) <= 1);
                if bare_dead || removable_dead_copy(&stmts[index], reads, protected, vars) {
                    stmts.remove(index);
                    changed = true;
                } else {
                    index += 1;
                }
            }
        }
        Stmt::If { then_, else_, .. } => {
            changed |= remove_dead_copies(then_, reads, writes, protected, vars);
            if let Some(else_) = else_ {
                changed |= remove_dead_copies(else_, reads, writes, protected, vars);
            }
        }
        Stmt::Switch { cases, default, .. } => {
            for case in cases {
                let mut index = 0;
                while index < case.body.len() {
                    if remove_dead_copies(&mut case.body[index], reads, writes, protected, vars) {
                        changed = true;
                    }
                    let bare_dead = matches!(&case.body[index], Stmt::VarDecl { local, init: None, .. }
                        if vars.get(*local).is_some_and(|info| info.synthetic)
                            && !protected.contains(local)
                            && reads.get(local).copied().unwrap_or(0) == 0
                            && writes.get(local).copied().unwrap_or(0) <= 1);
                    if bare_dead || removable_dead_copy(&case.body[index], reads, protected, vars) {
                        case.body.remove(index);
                        changed = true;
                    } else {
                        index += 1;
                    }
                }
            }
            if let Some(default) = default {
                changed |= remove_dead_copies(default, reads, writes, protected, vars);
            }
        }
        Stmt::While { body, .. }
        | Stmt::DoWhile { body, .. }
        | Stmt::ForEach { body, .. }
        | Stmt::Labeled { body, .. }
        | Stmt::Synchronized { body, .. } => {
            changed |= remove_dead_copies(body, reads, writes, protected, vars);
        }
        Stmt::For {
            init, update, body, ..
        } => {
            for stmt in init.iter_mut().chain(update.iter_mut()) {
                changed |= remove_dead_copies(stmt, reads, writes, protected, vars);
            }
            changed |= remove_dead_copies(body, reads, writes, protected, vars);
        }
        Stmt::Try {
            body,
            catches,
            finally_,
            ..
        } => {
            changed |= remove_dead_copies(body, reads, writes, protected, vars);
            for clause in catches {
                changed |= remove_dead_copies(&mut clause.body, reads, writes, protected, vars);
            }
            if let Some(finally_) = finally_ {
                changed |= remove_dead_copies(finally_, reads, writes, protected, vars);
            }
        }
        _ => {}
    }
    changed
}

fn bump(map: &mut BTreeMap<LocalId, i32>, local: LocalId, delta: i32) {
    let entry = map.entry(local).or_insert(0);
    *entry += delta;
}

fn adjust_stmt_uses(state: &mut FoldState, stmt: &Stmt, delta: i32) {
    let mut reads = Vec::new();
    let mut writes = Vec::new();
    for_each_local_use(stmt, &mut |local| reads.push(local), &mut |local| {
        writes.push(local)
    });
    for local in reads {
        bump(&mut state.reads, local, delta);
    }
    for local in writes {
        bump(&mut state.writes, local, delta);
    }
}

fn for_each_local_use(
    stmt: &Stmt,
    on_read: &mut impl FnMut(LocalId),
    on_write: &mut impl FnMut(LocalId),
) {
    match stmt {
        Stmt::LocalClass(_) => {}
        Stmt::Seq(stmts) => {
            for stmt in stmts {
                for_each_local_use(stmt, on_read, on_write);
            }
        }
        Stmt::VarDecl { local, init, .. } => {
            on_write(*local);
            if let Some(init) = init {
                for_each_expr_use(init, on_read);
            }
        }
        Stmt::Assign { target, op, value } => {
            for_each_lvalue_use(target, *op, on_read, on_write);
            for_each_expr_use(value, on_read);
        }
        Stmt::CtorCall { args, .. } => {
            for arg in args {
                for_each_expr_use(arg, on_read);
            }
        }
        Stmt::Expr(expr) | Stmt::Return(Some(expr)) | Stmt::Throw(expr) => {
            for_each_expr_use(expr, on_read)
        }
        Stmt::Assert { cond, detail } => {
            for_each_expr_use(cond, on_read);
            if let Some(detail) = detail {
                for_each_expr_use(detail, on_read);
            }
        }
        Stmt::MonitorEnter(expr) | Stmt::MonitorExit(expr) => for_each_expr_use(expr, on_read),
        Stmt::Synchronized { lock, body } => {
            for_each_expr_use(lock, on_read);
            for_each_local_use(body, on_read, on_write);
        }
        Stmt::If { cond, then_, else_ } => {
            for_each_expr_use(cond, on_read);
            for_each_local_use(then_, on_read, on_write);
            if let Some(else_) = else_ {
                for_each_local_use(else_, on_read, on_write);
            }
        }
        Stmt::Switch {
            selector,
            cases,
            default,
        } => {
            for_each_expr_use(selector, on_read);
            for case in cases {
                for stmt in &case.body {
                    for_each_local_use(stmt, on_read, on_write);
                }
            }
            if let Some(default) = default {
                for_each_local_use(default, on_read, on_write);
            }
        }
        Stmt::While { cond, body } => {
            for_each_expr_use(cond, on_read);
            for_each_local_use(body, on_read, on_write);
        }
        Stmt::DoWhile { body, cond } => {
            for_each_local_use(body, on_read, on_write);
            for_each_expr_use(cond, on_read);
        }
        Stmt::For {
            init,
            cond,
            update,
            body,
        } => {
            for stmt in init.iter().chain(update.iter()) {
                for_each_local_use(stmt, on_read, on_write);
            }
            if let Some(cond) = cond {
                for_each_expr_use(cond, on_read);
            }
            for_each_local_use(body, on_read, on_write);
        }
        Stmt::ForEach {
            local,
            iterable,
            body,
            ..
        } => {
            on_write(*local);
            for_each_expr_use(iterable, on_read);
            for_each_local_use(body, on_read, on_write);
        }
        Stmt::Try {
            resources,
            body,
            catches,
            finally_,
        } => {
            for resource in resources {
                on_write(resource.local);
                for_each_expr_use(&resource.init, on_read);
            }
            for_each_local_use(body, on_read, on_write);
            for clause in catches {
                on_write(clause.param);
                for_each_local_use(&clause.body, on_read, on_write);
            }
            if let Some(finally_) = finally_ {
                for_each_local_use(finally_, on_read, on_write);
            }
        }
        Stmt::Labeled { body, .. } => for_each_local_use(body, on_read, on_write),
        Stmt::Break(_) | Stmt::Continue(_) | Stmt::Return(None) | Stmt::Empty => {}
    }
}

fn for_each_lvalue_use(
    target: &LValue,
    op: Option<crate::model::BinOpKind>,
    on_read: &mut impl FnMut(LocalId),
    on_write: &mut impl FnMut(LocalId),
) {
    match target {
        LValue::Local(local) => {
            if op.is_some() {
                on_read(*local);
            }
            on_write(*local);
        }
        LValue::Field { target, .. } => {
            if let Some(target) = target {
                for_each_expr_use(target, on_read);
            }
        }
        LValue::Array { array, index } => {
            for_each_expr_use(array, on_read);
            for_each_expr_use(index, on_read);
        }
    }
}

fn for_each_expr_use(expr: &Expr, on_read: &mut impl FnMut(LocalId)) {
    match &expr.kind {
        ExprKind::Local(local) => on_read(*local),
        ExprKind::Const(_)
        | ExprKind::New(_)
        | ExprKind::OuterThis { .. }
        | ExprKind::Capture { .. } => {}
        ExprKind::FieldGet { target, .. } => {
            if let Some(target) = target {
                for_each_expr_use(target, on_read);
            }
        }
        ExprKind::ArrayLoad { array, index } => {
            for_each_expr_use(array, on_read);
            for_each_expr_use(index, on_read);
        }
        ExprKind::Invoke { args, .. } => {
            for arg in args {
                for_each_expr_use(arg, on_read);
            }
        }
        ExprKind::NewArray { dims, .. } => {
            for dim in dims {
                for_each_expr_use(dim, on_read);
            }
        }
        ExprKind::ArrayInit { values, .. } => {
            for value in values {
                for_each_expr_use(value, on_read);
            }
        }
        ExprKind::Lambda { captures, .. } => {
            for capture in captures {
                for_each_expr_use(capture, on_read);
            }
        }
        ExprKind::MethodRef { receiver, .. } => {
            if let Some(receiver) = receiver {
                for_each_expr_use(receiver, on_read);
            }
        }
        ExprKind::Cast { value, .. }
        | ExprKind::UnOp { value, .. }
        | ExprKind::InstanceOf { value, .. }
        | ExprKind::Length(value) => for_each_expr_use(value, on_read),
        ExprKind::BinOp { lhs, rhs, .. } => {
            for_each_expr_use(lhs, on_read);
            for_each_expr_use(rhs, on_read);
        }
        ExprKind::Ternary { cond, then_, else_ } => {
            for_each_expr_use(cond, on_read);
            for_each_expr_use(then_, on_read);
            for_each_expr_use(else_, on_read);
        }
        ExprKind::NewAnon { args, .. } => {
            for arg in args {
                for_each_expr_use(arg, on_read);
            }
        }
    }
}

fn count_stmt_reads(stmt: &Stmt, local: LocalId) -> i32 {
    let mut count = 0;
    for_each_local_use(
        stmt,
        &mut |used| {
            if used == local {
                count += 1;
            }
        },
        &mut |_| {},
    );
    count
}

fn count_stmt_writes(stmt: &Stmt, local: LocalId) -> i32 {
    let mut count = 0;
    for_each_local_use(stmt, &mut |_| {}, &mut |used| {
        if used == local {
            count += 1;
        }
    });
    count
}

fn count_reads_in_range(list: &[Stmt], start: usize, end: usize, local: LocalId) -> i32 {
    list[start..end]
        .iter()
        .map(|stmt| count_stmt_reads(stmt, local))
        .sum()
}

fn count_writes_in_range(list: &[Stmt], start: usize, end: usize, local: LocalId) -> i32 {
    list[start..end]
        .iter()
        .map(|stmt| count_stmt_writes(stmt, local))
        .sum()
}

fn stmt_reads_local(stmt: &Stmt, local: LocalId) -> bool {
    count_stmt_reads(stmt, local) > 0
}

fn expr_uses_local(expr: &Expr, local: LocalId) -> bool {
    let mut found = false;
    for_each_expr_use(expr, &mut |used| {
        if used == local {
            found = true;
        }
    });
    found
}

fn shape_reads_closed(shape: &Shape, list: &[Stmt], index: usize, state: &FoldState) -> bool {
    let end = index + shape.consumed;
    let resource = shape.resource;
    let reads_total = *state.reads.get(&resource).unwrap_or(&0);
    let reads_inside = count_reads_in_range(list, index, end, resource);
    let writes_total = *state.writes.get(&resource).unwrap_or(&0);
    let writes_inside = count_writes_in_range(list, index, end, resource);
    if reads_total != reads_inside || writes_total != writes_inside {
        return false;
    }
    if count_stmt_writes(&shape.body, resource) > 0 || expr_uses_local(&shape.init, resource) {
        return false;
    }
    if shape
        .prefix
        .iter()
        .any(|stmt| count_stmt_reads(stmt, resource) > 0 || count_stmt_writes(stmt, resource) > 0)
    {
        return false;
    }
    if let Some(primary) = shape.primary {
        let reads_total = *state.reads.get(&primary).unwrap_or(&0);
        let reads_inside = count_reads_in_range(list, index, end, primary);
        let writes_total = *state.writes.get(&primary).unwrap_or(&0);
        let writes_inside = count_writes_in_range(list, index, end, primary);
        if reads_total != reads_inside || writes_total != writes_inside {
            return false;
        }
        if stmt_reads_local(&shape.body, primary)
            || count_stmt_writes(&shape.body, primary) > 0
            || expr_uses_local(&shape.init, primary)
        {
            return false;
        }
        if shape
            .prefix
            .iter()
            .any(|stmt| count_stmt_reads(stmt, primary) > 0 || count_stmt_writes(stmt, primary) > 0)
        {
            return false;
        }
    }
    true
}

/// Fold one statement list, outer resource first: after each fold the list is
/// rescanned so a nested prelude can line up with its own resource try.
fn fold_list(stmts: &mut Vec<Stmt>, vars: &VarTable, stats: &mut PassStats, state: &mut FoldState) {
    for _ in 0..MAX_WALK {
        let mut index = 0;
        let mut folded = false;
        while index < stmts.len() {
            let Some(shape) = match_at(stmts, index) else {
                if is_twr_candidate(stmts, index) {
                    stats.skipped = stats.skipped.saturating_add(1);
                }
                index += 1;
                continue;
            };
            if !shape_reads_closed(&shape, stmts, index, state) {
                stats.skipped = stats.skipped.saturating_add(1);
                index += 1;
                continue;
            }
            let consumed = shape.consumed;
            let had_trailing = shape.trailing;
            let removed: Vec<Stmt> = stmts.drain(index..index + consumed).collect();
            for stmt in &removed {
                adjust_stmt_uses(state, stmt, -1);
            }
            let replacement = shape.into_try();
            adjust_stmt_uses(state, &replacement, 1);
            stmts.insert(index, replacement);
            if had_trailing {
                cleanup_trailing(stmts, index, vars, state);
            }
            stats.changed = true;
            stats.rewritten = stats.rewritten.saturating_add(1);
            folded = true;
            break;
        }
        if !folded {
            break;
        }
    }
}

fn is_local_copy_expr(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Local(_) | ExprKind::Const(_) => true,
        ExprKind::Cast { value, .. } => is_local_copy_expr(value),
        _ => false,
    }
}

fn is_glue_statement(stmt: &Stmt) -> bool {
    match stmt {
        Stmt::VarDecl {
            init: Some(init), ..
        } => is_local_copy_expr(init),
        Stmt::Assign {
            target: LValue::Local(_),
            op: None,
            value,
        } => is_local_copy_expr(value),
        _ => false,
    }
}

fn pure_local_write_target(stmt: &Stmt) -> Option<LocalId> {
    match stmt {
        Stmt::VarDecl {
            local,
            init: Some(init),
            ..
        } if is_local_copy_expr(init) => Some(*local),
        Stmt::Assign {
            target: LValue::Local(local),
            op: None,
            value,
        } if is_local_copy_expr(value) => Some(*local),
        _ => None,
    }
}

/// Drop the dead phi-carry statements and hoisted synthetic declarations
/// around a folded trailing close stub. They only fed the removed close stub
/// and would otherwise reference the gone resource local or a removed temp.
fn cleanup_trailing(stmts: &mut Vec<Stmt>, index: usize, vars: &VarTable, state: &mut FoldState) {
    let mut end = index + 1;
    while end < stmts.len() && pure_local_write_target(&stmts[end]).is_some() {
        end += 1;
    }
    loop {
        let mut removed_any = false;
        let mut pos = index + 1;
        while pos < end {
            let Some(target) = pure_local_write_target(&stmts[pos]) else {
                pos += 1;
                continue;
            };
            let internal = vars
                .get(target)
                .is_none_or(|info| info.range.is_none() && info.name.is_none());
            if !internal || state.reads.get(&target).copied().unwrap_or(0) > 0 {
                pos += 1;
                continue;
            }
            let removed = stmts.remove(pos);
            adjust_stmt_uses(state, &removed, -1);
            end -= 1;
            removed_any = true;
        }
        if !removed_any {
            break;
        }
    }
    let mut pos = 0;
    while pos < stmts.len() {
        let dead_synthetic = match &stmts[pos] {
            Stmt::VarDecl {
                local, init: None, ..
            } => {
                vars.get(*local).is_some_and(|info| info.synthetic)
                    && state.reads.get(local).copied().unwrap_or(0) == 0
                    && state.writes.get(local).copied().unwrap_or(0) <= 1
            }
            _ => false,
        };
        if dead_synthetic {
            let removed = stmts.remove(pos);
            adjust_stmt_uses(state, &removed, -1);
        } else {
            pos += 1;
        }
    }
}

fn merge_unfused(stmt: &mut Stmt) {
    match stmt {
        Stmt::Seq(stmts) => {
            for stmt in stmts.iter_mut() {
                merge_unfused(stmt);
            }
        }
        Stmt::If { then_, else_, .. } => {
            merge_unfused(then_);
            if let Some(else_) = else_ {
                merge_unfused(else_);
            }
        }
        Stmt::Switch { cases, default, .. } => {
            for case in cases {
                for stmt in &mut case.body {
                    merge_unfused(stmt);
                }
            }
            if let Some(default) = default {
                merge_unfused(default);
            }
        }
        Stmt::While { body, .. }
        | Stmt::DoWhile { body, .. }
        | Stmt::ForEach { body, .. }
        | Stmt::Labeled { body, .. } => merge_unfused(body),
        Stmt::For {
            init, update, body, ..
        } => {
            for item in init.iter_mut().chain(update.iter_mut()) {
                merge_unfused(item);
            }
            merge_unfused(body);
        }
        Stmt::Try {
            body,
            catches,
            finally_,
            ..
        } => {
            merge_unfused(body);
            for clause in catches.iter_mut() {
                merge_unfused(&mut clause.body);
            }
            if let Some(finally_) = finally_ {
                merge_unfused(finally_);
            }
            merge_clause_pair(catches);
        }
        _ => {}
    }
}

/// Merge the trailing compiler-generated catch clauses into one catch-all.
///
/// A javac TWR that could not be folded leaves several `Throwable` / catch-all
/// clauses on one `try`, which Java rejects ("exception already caught"). They
/// are javac's handler chain, not user code: each one stores `primary` and/or
/// runs a close stub and then rethrows, so their bodies concatenate in order
/// with only the final rethrow kept.
fn merge_clause_pair(catches: &mut Vec<Catch>) {
    let generated = |clause: &Catch| {
        clause.kinds == CatchKinds::Any
            || matches!(&clause.kinds, CatchKinds::Types(types) if is_throwable(types))
    };
    let start = catches
        .iter()
        .rposition(|clause| !generated(clause))
        .map_or(0, |index| index + 1);
    let trailing = &catches[start..];
    // User code cannot write two catch-alls, so two or more trailing
    // compiler-generated clauses are exactly javac's TWR chain.
    if trailing.len() < 2
        || !trailing
            .iter()
            .any(|clause| clause.kinds == CatchKinds::Any)
    {
        return;
    }
    if trailing
        .iter()
        .any(|clause| !every_path_throws(&clause.body, clause.param))
    {
        return;
    }
    let Some(param) = catches.get(start).map(|clause| clause.param) else {
        return;
    };
    let mut merged: Vec<Stmt> = Vec::new();
    {
        let Stmt::Seq(primary_body) = trailing[0].body.as_ref() else {
            return;
        };
        for stmt in primary_body {
            merged.push(stmt.clone());
        }
    }
    for clause in &trailing[1..] {
        let mut body = clause.body.as_ref().clone();
        strip_throws(&mut body, clause.param);
        rename_local(&mut body, clause.param, param);
        merged.push(body);
    }
    strip_throws(&mut Stmt::Seq(merged.clone()), param);
    let mut body = Stmt::Seq(Vec::new());
    for stmt in merged {
        append_stmt(&mut body, stmt);
    }
    strip_throws(&mut body, param);
    let Stmt::Seq(mut items) = body else {
        return;
    };
    items.push(Stmt::Throw(Expr::new(
        ExprKind::Local(param),
        crate::ir::table::TypeVarId(0),
        0,
    )));
    catches.truncate(start);
    catches.push(Catch {
        kinds: CatchKinds::Any,
        param,
        body: Box::new(Stmt::Seq(items)),
    });
}

fn append_stmt(target: &mut Stmt, stmt: Stmt) {
    let Stmt::Seq(items) = target else {
        return;
    };
    match stmt {
        Stmt::Seq(nested) => items.extend(nested),
        other => items.push(other),
    }
}

/// Remove every `throw param` statement from `stmt`. The merged catch-all
/// keeps exactly one rethrow at the end.
fn strip_throws(stmt: &mut Stmt, param: LocalId) {
    match stmt {
        Stmt::Seq(stmts) => {
            stmts.retain(|stmt| !is_throw_of(stmt, param));
            for stmt in stmts.iter_mut() {
                strip_throws(stmt, param);
            }
        }
        Stmt::If { then_, else_, .. } => {
            strip_throws(then_, param);
            if let Some(else_) = else_ {
                strip_throws(else_, param);
            }
        }
        Stmt::Switch { cases, default, .. } => {
            for case in cases {
                for stmt in &mut case.body {
                    strip_throws(stmt, param);
                }
            }
            if let Some(default) = default {
                strip_throws(default, param);
            }
        }
        Stmt::While { body, .. }
        | Stmt::DoWhile { body, .. }
        | Stmt::ForEach { body, .. }
        | Stmt::Labeled { body, .. } => strip_throws(body, param),
        Stmt::For {
            init, update, body, ..
        } => {
            for item in init.iter_mut().chain(update.iter_mut()) {
                strip_throws(item, param);
            }
            strip_throws(body, param);
        }
        Stmt::Try {
            body,
            catches,
            finally_,
            ..
        } => {
            strip_throws(body, param);
            for clause in catches.iter_mut() {
                strip_throws(&mut clause.body, param);
            }
            if let Some(finally_) = finally_ {
                strip_throws(finally_, param);
            }
        }
        _ => {}
    }
}

/// Every path through `stmt` ends in `throw param`.
fn every_path_throws(stmt: &Stmt, param: LocalId) -> bool {
    match stmt {
        Stmt::Throw(expr) => as_local(expr) == Some(param),
        Stmt::Seq(items) => items
            .last()
            .is_some_and(|last| every_path_throws(last, param)),
        Stmt::Empty => false,
        Stmt::If { then_, else_, .. } => else_.as_ref().is_some_and(|else_| {
            every_path_throws(then_, param) && every_path_throws(else_, param)
        }),
        Stmt::Try {
            body,
            catches,
            finally_,
            ..
        } => {
            every_path_throws(body, param)
                && catches
                    .iter()
                    .all(|clause| every_path_throws(&clause.body, param))
                && finally_
                    .as_ref()
                    .is_none_or(|finally_| every_path_throws(finally_, param))
        }
        _ => false,
    }
}

fn rename_local(stmt: &mut Stmt, from: LocalId, to: LocalId) {
    match stmt {
        Stmt::LocalClass(_) => {}
        Stmt::Seq(stmts) => {
            for stmt in stmts {
                rename_local(stmt, from, to);
            }
        }
        Stmt::VarDecl { init, .. } => {
            if let Some(init) = init {
                rename_local_expr(init, from, to);
            }
        }
        Stmt::Assign { target, value, .. } => {
            match target {
                LValue::Local(_) => {}
                LValue::Field { target, .. } => {
                    if let Some(target) = target {
                        rename_local_expr(target, from, to);
                    }
                }
                LValue::Array { array, index } => {
                    rename_local_expr(array, from, to);
                    rename_local_expr(index, from, to);
                }
            }
            rename_local_expr(value, from, to);
        }
        Stmt::CtorCall { args, .. } => {
            for arg in args {
                rename_local_expr(arg, from, to);
            }
        }
        Stmt::Expr(expr) | Stmt::Return(Some(expr)) | Stmt::Throw(expr) => {
            rename_local_expr(expr, from, to)
        }
        Stmt::Assert { cond, detail } => {
            rename_local_expr(cond, from, to);
            if let Some(detail) = detail {
                rename_local_expr(detail, from, to);
            }
        }
        Stmt::MonitorEnter(expr) | Stmt::MonitorExit(expr) => rename_local_expr(expr, from, to),
        Stmt::Synchronized { lock, body } => {
            rename_local_expr(lock, from, to);
            rename_local(body, from, to);
        }
        Stmt::If { cond, then_, else_ } => {
            rename_local_expr(cond, from, to);
            rename_local(then_, from, to);
            if let Some(else_) = else_ {
                rename_local(else_, from, to);
            }
        }
        Stmt::Switch {
            selector,
            cases,
            default,
        } => {
            rename_local_expr(selector, from, to);
            for case in cases {
                for stmt in &mut case.body {
                    rename_local(stmt, from, to);
                }
            }
            if let Some(default) = default {
                rename_local(default, from, to);
            }
        }
        Stmt::While { cond, body } => {
            rename_local_expr(cond, from, to);
            rename_local(body, from, to);
        }
        Stmt::DoWhile { body, cond } => {
            rename_local(body, from, to);
            rename_local_expr(cond, from, to);
        }
        Stmt::For {
            init,
            cond,
            update,
            body,
        } => {
            for item in init.iter_mut().chain(update.iter_mut()) {
                rename_local(item, from, to);
            }
            if let Some(cond) = cond {
                rename_local_expr(cond, from, to);
            }
            rename_local(body, from, to);
        }
        Stmt::ForEach { iterable, body, .. } => {
            rename_local_expr(iterable, from, to);
            rename_local(body, from, to);
        }
        Stmt::Try {
            resources,
            body,
            catches,
            finally_,
        } => {
            for resource in resources {
                rename_local_expr(&mut resource.init, from, to);
            }
            rename_local(body, from, to);
            for clause in catches {
                rename_local(&mut clause.body, from, to);
            }
            if let Some(finally_) = finally_ {
                rename_local(finally_, from, to);
            }
        }
        Stmt::Labeled { body, .. } => rename_local(body, from, to),
        Stmt::Break(_) | Stmt::Continue(_) | Stmt::Return(None) | Stmt::Empty => {}
    }
}

fn rename_local_expr(expr: &mut Expr, from: LocalId, to: LocalId) {
    match &mut expr.kind {
        ExprKind::NewAnon { .. } | ExprKind::Capture { .. } => {}
        ExprKind::Const(_) | ExprKind::New(_) | ExprKind::OuterThis { .. } => {}
        ExprKind::Local(local) => {
            if *local == from {
                *local = to;
            }
        }
        ExprKind::FieldGet { target, .. } => {
            if let Some(target) = target {
                rename_local_expr(target, from, to);
            }
        }
        ExprKind::ArrayLoad { array, index } => {
            rename_local_expr(array, from, to);
            rename_local_expr(index, from, to);
        }
        ExprKind::Invoke { args, .. } => {
            for arg in args {
                rename_local_expr(arg, from, to);
            }
        }
        ExprKind::NewArray { dims, .. } => {
            for dim in dims {
                rename_local_expr(dim, from, to);
            }
        }
        ExprKind::ArrayInit { values, .. } => {
            for value in values {
                rename_local_expr(value, from, to);
            }
        }
        ExprKind::Lambda { captures, .. } => {
            for capture in captures {
                rename_local_expr(capture, from, to);
            }
        }
        ExprKind::MethodRef { receiver, .. } => {
            if let Some(receiver) = receiver {
                rename_local_expr(receiver, from, to);
            }
        }
        ExprKind::Cast { value, .. }
        | ExprKind::UnOp { value, .. }
        | ExprKind::InstanceOf { value, .. }
        | ExprKind::Length(value) => rename_local_expr(value, from, to),
        ExprKind::BinOp { lhs, rhs, .. } => {
            rename_local_expr(lhs, from, to);
            rename_local_expr(rhs, from, to);
        }
        ExprKind::Ternary { cond, then_, else_ } => {
            rename_local_expr(cond, from, to);
            rename_local_expr(then_, from, to);
            rename_local_expr(else_, from, to);
        }
    }
}

/// The shape starts like a resource header but did not satisfy all four
/// criteria: `r = init` followed by an A `primary = null` or a resource try.
/// Recorded through `PassStats.skipped`; the input is left completely
/// desugared.
fn is_twr_candidate(list: &[Stmt], index: usize) -> bool {
    let Some(first) = list.get(index) else {
        return false;
    };
    if resource_decl(first).is_none() {
        return false;
    }
    match list.get(index + 1) {
        Some(second) => {
            primary_decl(second).is_some()
                || matches!(
                    second,
                    Stmt::Try { catches, .. }
                        if catches.iter().any(|clause| {
                            clause.kinds == CatchKinds::Any
                                || matches!(&clause.kinds, CatchKinds::Types(t) if is_throwable(t))
                        })
                )
        }
        None => false,
    }
}

struct Shape {
    resource: LocalId,
    primary: Option<LocalId>,
    ty: TypeVarId,
    init: Expr,
    body: Stmt,
    consumed: usize,
    /// Effect-free statements between the resource header and the protected
    /// try (bare declarations and `empty`). They must stay before the folded
    /// try, so they ride along in the replacement sequence.
    prefix: Vec<Stmt>,
    /// A trailing close stub after the try was consumed (multi-resource
    /// outer layers put the normal-path close after their try).
    trailing: bool,
}

impl Shape {
    fn into_try(self) -> Stmt {
        let mut stmts = self.prefix;
        stmts.push(Stmt::Try {
            resources: vec![Resource {
                local: self.resource,
                ty: self.ty,
                init: self.init,
            }],
            body: Box::new(self.body),
            catches: Vec::new(),
            finally_: None,
        });
        if stmts.len() == 1 {
            stmts.pop().unwrap_or(Stmt::Empty)
        } else {
            Stmt::Seq(stmts)
        }
    }
}

fn match_at(list: &[Stmt], index: usize) -> Option<Shape> {
    match_form_a(list, index).or_else(|| match_form_b(list, index))
}

/// `r = init; primary = null; (try | close-stub)`.
fn match_form_a(list: &[Stmt], index: usize) -> Option<Shape> {
    let (resource, ty, init) = resource_decl(list.get(index)?)?;
    let primary = list.get(index + 1).and_then(primary_decl)?;
    let mut third_index = index + 2;
    let mut prefix = Vec::new();
    while let Some(stmt) = list.get(third_index) {
        match stmt {
            Stmt::Empty => prefix.push(stmt.clone()),
            Stmt::VarDecl { init: None, .. } => prefix.push(stmt.clone()),
            _ => break,
        }
        third_index += 1;
    }
    let third = list.get(third_index)?;
    let consumed = third_index - index + 1;
    match third {
        Stmt::Try {
            body,
            catches,
            finally_,
            resources,
        } if resources.is_empty() && finally_.is_none() => {
            if catches.len() != 2 || !match_primary_catch(catches, primary) {
                return None;
            }
            let any = catches
                .iter()
                .find(|clause| clause.kinds == CatchKinds::Any)?;
            let catch_stub = stub(&any.body, resource, primary, Some(any.param))?;
            let mut clean = body.as_ref().clone();
            let mut stripped = Stub::default();
            strip_stubs(&mut clean, resource, primary, &mut stripped, 0);
            // Multi-resource layers put the normal-path close stub after the
            // try in the enclosing Seq, possibly behind phi-carry copies.
            let mut trailing = Stub::default();
            let mut trailing_index = None;
            let mut scan = third_index + 1;
            while list.get(scan).is_some_and(is_glue_statement) {
                scan += 1;
            }
            if let Some(candidate) = list.get(scan) {
                if let Some(candidate_stub) = stub(candidate, resource, primary, None) {
                    if candidate_stub.close {
                        trailing = candidate_stub;
                        trailing_index = Some(scan);
                    }
                }
            }
            if !(stripped.close || catch_stub.close || trailing.close)
                || !(stripped.suppress || catch_stub.suppress || trailing.suppress)
            {
                return None;
            }
            if !no_other_close(&clean, resource) {
                return None;
            }
            let consumed = match trailing_index {
                Some(end) => end - index + 1,
                None => consumed,
            };
            Some(Shape {
                resource,
                primary: Some(primary),
                ty,
                init,
                body: clean,
                consumed,
                prefix,
                trailing: trailing_index.is_some(),
            })
        }
        // Empty body: javac emits no protected try at all, only the close.
        close => {
            let stub = stub(close, resource, primary, None)?;
            if !stub.close || !stub.suppress {
                return None;
            }
            Some(Shape {
                resource,
                primary: Some(primary),
                ty,
                init,
                body: Stmt::Seq(Vec::new()),
                consumed,
                prefix,
                trailing: false,
            })
        }
    }
}

/// `r = init; (try { B; close(r) } catch (Throwable t) { close(r); throw t; } | close-stub)`.
///
/// Form B has no `primary` local: suppression rides on the inbound exception,
/// and the normal `close` sits on the path that leaves the protected range
/// (inside the body when the body returns, or as the only statement when the
/// body is empty). IR-B cannot see the suppression handler when it protects a
/// range that starts later than the group's first entry (structure opens one
/// `Try` per handler group), so criterion 3 is established by the B handler
/// shape: close-then-rethrow in one catch-all.
fn match_form_b(list: &[Stmt], index: usize) -> Option<Shape> {
    let (resource, ty, init) = resource_decl(list.get(index)?)?;
    let mut second_index = index + 1;
    let mut prefix = Vec::new();
    while let Some(stmt) = list.get(second_index) {
        match stmt {
            Stmt::Empty => prefix.push(stmt.clone()),
            Stmt::VarDecl { init: None, .. } => prefix.push(stmt.clone()),
            _ => break,
        }
        second_index += 1;
    }
    let second = list.get(second_index)?;
    let consumed = second_index - index + 1;
    if let Stmt::Try {
        body,
        catches,
        finally_,
        resources,
    } = second
    {
        if !resources.is_empty() || finally_.is_some() {
            return None;
        }
        let [clause] = catches.as_slice() else {
            return None;
        };
        // javac types this handler `Throwable`; a catch_all means the same.
        let throwable = matches!(&clause.kinds, CatchKinds::Types(types) if is_throwable(types));
        if clause.kinds != CatchKinds::Any && !throwable {
            return None;
        }
        let catch_stub = stub(&clause.body, resource, clause.param, Some(clause.param))?;
        if !catch_stub.close || !every_path_throws(&clause.body, clause.param) {
            return None;
        }
        let mut clean = body.as_ref().clone();
        let mut stripped = Stub::default();
        strip_stubs(&mut clean, resource, clause.param, &mut stripped, 0);
        if !stripped.close || !no_other_close(&clean, resource) {
            return None;
        }
        return Some(Shape {
            resource,
            primary: None,
            ty,
            init,
            body: clean,
            consumed,
            prefix,
            trailing: false,
        });
    }
    // Empty body: only the close stub follows the assignment.
    let stub = stub(second, resource, resource, None)?;
    if !stub.close {
        return None;
    }
    Some(Shape {
        resource,
        primary: None,
        ty,
        init,
        body: Stmt::Seq(Vec::new()),
        consumed,
        prefix,
        trailing: false,
    })
}

/// What a close stub does on the paths through it.
#[derive(Clone, Copy, Default)]
struct Stub {
    close: bool,
    suppress: bool,
}

impl Stub {
    fn merge(self, other: Stub) -> Stub {
        Stub {
            close: self.close || other.close,
            suppress: self.suppress || other.suppress,
        }
    }
}

/// Every leaf of `stmt` must be a null test on the resource/primary and one of
/// the allowed actions; the returned flags say which actions the stub can take.
fn stub(
    stmt: &Stmt,
    resource: LocalId,
    primary: LocalId,
    throw_param: Option<LocalId>,
) -> Option<Stub> {
    match stmt {
        Stmt::Seq(items) => {
            let mut total = Stub::default();
            for item in items {
                total = total.merge(stub(item, resource, primary, throw_param)?);
            }
            Some(total)
        }
        Stmt::Empty => Some(Stub::default()),
        Stmt::Expr(expr) if is_close_expr(expr, resource) => Some(Stub {
            close: true,
            suppress: false,
        }),
        Stmt::Expr(expr) if is_add_suppressed(expr, primary) => Some(Stub {
            close: false,
            suppress: true,
        }),
        Stmt::Throw(Expr {
            kind: ExprKind::Local(used),
            ..
        }) if Some(*used) == throw_param => Some(Stub::default()),
        Stmt::VarDecl {
            init: Some(init), ..
        } if is_local_copy_expr(init) => Some(Stub::default()),
        Stmt::Assign {
            target: LValue::Local(_),
            op: None,
            value,
        } if is_local_copy_expr(value) => Some(Stub::default()),
        Stmt::If { cond, then_, else_ } => {
            if !(is_null_test(cond, resource) || is_null_test(cond, primary)) {
                return None;
            }
            let then_stub = stub(then_, resource, primary, throw_param)?;
            let else_stub = match else_ {
                Some(else_) => stub(else_, resource, primary, throw_param)?,
                None => Stub::default(),
            };
            Some(then_stub.merge(else_stub))
        }
        // `try { close(r) } catch (Throwable s) { primary.addSuppressed(s) }`
        Stmt::Try {
            body,
            catches,
            finally_: None,
            resources,
        } if resources.is_empty() => {
            let [clause] = catches.as_slice() else {
                return None;
            };
            // The suppression handler is a typed `Throwable` entry, not a
            // catch-all (javac's addSuppressed segment).
            let throwable =
                matches!(&clause.kinds, CatchKinds::Types(types) if is_throwable(types));
            if clause.kinds != CatchKinds::Any && !throwable {
                return None;
            }
            let body_stub = stub(body, resource, primary, None)?;
            if !body_stub.close {
                return None;
            }
            let clause_stub = stub(&clause.body, resource, primary, None)?;
            if !clause_stub.suppress {
                return None;
            }
            Some(body_stub.merge(clause_stub))
        }
        _ => None,
    }
}

/// Remove every close stub of `resource` from the body, accumulating what the
/// removed copies did.
fn strip_stubs(
    stmt: &mut Stmt,
    resource: LocalId,
    primary: LocalId,
    stripped: &mut Stub,
    depth: usize,
) {
    if depth > MAX_WALK {
        return;
    }
    match stmt {
        Stmt::Seq(stmts) => {
            let mut index = 0;
            while index < stmts.len() {
                if is_close_stub(&stmts[index], resource, primary) {
                    if let Some(stub) = stub(&stmts[index], resource, primary, None) {
                        *stripped = stripped.merge(stub);
                    }
                    stmts.remove(index);
                    continue;
                }
                strip_stubs(&mut stmts[index], resource, primary, stripped, depth + 1);
                index += 1;
            }
        }
        Stmt::If { then_, else_, .. } => {
            strip_stubs(then_, resource, primary, stripped, depth + 1);
            if let Some(else_) = else_ {
                strip_stubs(else_, resource, primary, stripped, depth + 1);
            }
        }
        Stmt::Switch { cases, default, .. } => {
            for case in cases {
                for stmt in &mut case.body {
                    strip_stubs(stmt, resource, primary, stripped, depth + 1);
                }
            }
            if let Some(default) = default {
                strip_stubs(default, resource, primary, stripped, depth + 1);
            }
        }
        Stmt::While { body, .. }
        | Stmt::DoWhile { body, .. }
        | Stmt::ForEach { body, .. }
        | Stmt::Labeled { body, .. } => strip_stubs(body, resource, primary, stripped, depth + 1),
        Stmt::For {
            init, update, body, ..
        } => {
            for item in init.iter_mut().chain(update.iter_mut()) {
                strip_stubs(item, resource, primary, stripped, depth + 1);
            }
            strip_stubs(body, resource, primary, stripped, depth + 1);
        }
        Stmt::Try {
            body,
            catches,
            finally_,
            ..
        } => {
            strip_stubs(body, resource, primary, stripped, depth + 1);
            for clause in catches.iter_mut() {
                strip_stubs(&mut clause.body, resource, primary, stripped, depth + 1);
            }
            if let Some(finally_) = finally_ {
                strip_stubs(finally_, resource, primary, stripped, depth + 1);
            }
        }
        _ => {}
    }
}

fn is_close_stub(stmt: &Stmt, resource: LocalId, primary: LocalId) -> bool {
    match stmt {
        Stmt::If { .. } | Stmt::Try { .. } | Stmt::Expr(_) => {
            stub(stmt, resource, primary, None).is_some_and(|stub| stub.close || stub.suppress)
        }
        _ => false,
    }
}

fn resource_decl(stmt: &Stmt) -> Option<(LocalId, TypeVarId, Expr)> {
    let Stmt::VarDecl { local, ty, init } = stmt else {
        return None;
    };
    let init = init.as_ref()?;
    if is_null_constant(init) {
        return None;
    }
    Some((*local, *ty, init.clone()))
}

fn primary_decl(stmt: &Stmt) -> Option<LocalId> {
    let Stmt::VarDecl { local, init, .. } = stmt else {
        return None;
    };
    let init = init.as_ref()?;
    if !is_null_constant(init) {
        return None;
    }
    Some(*local)
}

/// Form A's compiler-generated catch: `primary = t; throw t;`.
fn match_primary_catch(catches: &[Catch], primary: LocalId) -> bool {
    let [clause, _] = catches else {
        return false;
    };
    if !matches!(&clause.kinds, CatchKinds::Types(types) if is_throwable(types)) {
        return false;
    }
    let Stmt::Seq(body) = clause.body.as_ref() else {
        return false;
    };
    let [store, throw] = body.as_slice() else {
        return false;
    };
    let assigned = match store {
        Stmt::VarDecl { local, init, .. } => Some((*local, init.as_ref().and_then(as_local))),
        Stmt::Assign {
            target: LValue::Local(local),
            op: None,
            value,
        } => Some((*local, as_local(value))),
        _ => None,
    };
    let Some((assigned, value)) = assigned else {
        return false;
    };
    value == Some(clause.param) && assigned.slot == primary.slot && is_throw_of(throw, clause.param)
}

fn is_throwable(types: &[ClassRef]) -> bool {
    types.len() == 1 && types[0].source_name() == "java.lang.Throwable"
}

fn is_close_expr(expr: &Expr, resource: LocalId) -> bool {
    let ExprKind::Invoke {
        name, desc, args, ..
    } = &expr.kind
    else {
        return false;
    };
    &**name == "close"
        && desc.params.is_empty()
        && args.len() == 1
        && as_local(&args[0]) == Some(resource)
}

fn is_add_suppressed(expr: &Expr, primary: LocalId) -> bool {
    let ExprKind::Invoke {
        owner, name, args, ..
    } = &expr.kind
    else {
        return false;
    };
    &**name == "addSuppressed"
        && owner.source_name() == "java.lang.Throwable"
        && args.len() == 2
        && suppressed_local(&args[0]) == Some(primary)
}

fn suppressed_local(expr: &Expr) -> Option<LocalId> {
    match &expr.kind {
        ExprKind::Local(local) => Some(*local),
        ExprKind::Cast { value, .. } => suppressed_local(value),
        _ => None,
    }
}

fn as_local(expr: &Expr) -> Option<LocalId> {
    match &expr.kind {
        ExprKind::Local(local) => Some(*local),
        _ => None,
    }
}

fn is_null_constant(expr: &Expr) -> bool {
    matches!(&expr.kind, ExprKind::Const(Constant::Null))
}

/// `!(local == null)` — the source-level `local != null`.
fn is_not_null(cond: &Expr, local: LocalId) -> bool {
    let ExprKind::UnOp {
        op: crate::model::UnOpKind::Not,
        value,
    } = &cond.kind
    else {
        return false;
    };
    is_null_eq(value, local)
}

fn is_null_test(cond: &Expr, local: LocalId) -> bool {
    is_null_eq(cond, local) || is_not_null(cond, local)
}

fn is_null_eq(expr: &Expr, local: LocalId) -> bool {
    let ExprKind::BinOp { op, lhs, rhs } = &expr.kind else {
        return false;
    };
    if *op != crate::model::BinOpKind::Eq {
        return false;
    }
    (as_local(lhs) == Some(local) && is_null_constant(rhs))
        || (as_local(rhs) == Some(local) && is_null_constant(lhs))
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

/// A body that closes the *resource* outside the recognized stubs is not the
/// canonical shape (the resource would be closed twice). Closing other objects
/// is ordinary user code and stays as it is.
fn no_other_close(stmt: &Stmt, resource: LocalId) -> bool {
    let mut ok = true;
    walk_calls(stmt, &mut |expr| {
        if let ExprKind::Invoke { name, args, .. } = &expr.kind {
            if &**name == "close" && args.len() == 1 && as_local(&args[0]) == Some(resource) {
                ok = false;
            }
        }
    });
    ok
}

fn walk_calls(stmt: &Stmt, visit: &mut impl FnMut(&Expr)) {
    match stmt {
        Stmt::LocalClass(_) => {}
        Stmt::Seq(stmts) => {
            for stmt in stmts {
                walk_calls(stmt, visit);
            }
        }
        Stmt::VarDecl { init, .. } => {
            if let Some(init) = init {
                walk_expr_calls(init, visit);
            }
        }
        Stmt::Assign { target, value, .. } => {
            walk_lvalue_calls(target, visit);
            walk_expr_calls(value, visit);
        }
        Stmt::CtorCall { args, .. } => {
            for arg in args {
                walk_expr_calls(arg, visit);
            }
        }
        Stmt::Expr(expr) | Stmt::Return(Some(expr)) | Stmt::Throw(expr) => {
            walk_expr_calls(expr, visit)
        }
        Stmt::Assert { cond, detail } => {
            walk_expr_calls(cond, visit);
            if let Some(detail) = detail {
                walk_expr_calls(detail, visit);
            }
        }
        Stmt::MonitorEnter(expr) | Stmt::MonitorExit(expr) => walk_expr_calls(expr, visit),
        Stmt::Synchronized { lock, body } => {
            walk_expr_calls(lock, visit);
            walk_calls(body, visit);
        }
        Stmt::If { cond, then_, else_ } => {
            walk_expr_calls(cond, visit);
            walk_calls(then_, visit);
            if let Some(else_) = else_ {
                walk_calls(else_, visit);
            }
        }
        Stmt::Switch {
            selector,
            cases,
            default,
        } => {
            walk_expr_calls(selector, visit);
            for case in cases {
                for stmt in &case.body {
                    walk_calls(stmt, visit);
                }
            }
            if let Some(default) = default {
                walk_calls(default, visit);
            }
        }
        Stmt::While { cond, body } => {
            walk_expr_calls(cond, visit);
            walk_calls(body, visit);
        }
        Stmt::DoWhile { body, cond } => {
            walk_calls(body, visit);
            walk_expr_calls(cond, visit);
        }
        Stmt::For {
            init,
            cond,
            update,
            body,
        } => {
            for stmt in init.iter().chain(update.iter()) {
                walk_calls(stmt, visit);
            }
            if let Some(cond) = cond {
                walk_expr_calls(cond, visit);
            }
            walk_calls(body, visit);
        }
        Stmt::ForEach { iterable, body, .. } => {
            walk_expr_calls(iterable, visit);
            walk_calls(body, visit);
        }
        Stmt::Try {
            resources,
            body,
            catches,
            finally_,
        } => {
            for resource in resources {
                walk_expr_calls(&resource.init, visit);
            }
            walk_calls(body, visit);
            for clause in catches {
                walk_calls(&clause.body, visit);
            }
            if let Some(finally_) = finally_ {
                walk_calls(finally_, visit);
            }
        }
        Stmt::Labeled { body, .. } => walk_calls(body, visit),
        Stmt::Break(_) | Stmt::Continue(_) | Stmt::Return(None) | Stmt::Empty => {}
    }
}

fn walk_lvalue_calls(target: &LValue, visit: &mut impl FnMut(&Expr)) {
    match target {
        LValue::Local(_) => {}
        LValue::Field { target, .. } => {
            if let Some(target) = target {
                walk_expr_calls(target, visit);
            }
        }
        LValue::Array { array, index } => {
            walk_expr_calls(array, visit);
            walk_expr_calls(index, visit);
        }
    }
}

fn walk_expr_calls(expr: &Expr, visit: &mut impl FnMut(&Expr)) {
    visit(expr);
    match &expr.kind {
        ExprKind::NewAnon { .. } | ExprKind::Capture { .. } => {}
        ExprKind::Const(_) | ExprKind::Local(_) | ExprKind::New(_) | ExprKind::OuterThis { .. } => {
        }
        ExprKind::FieldGet { target, .. } => {
            if let Some(target) = target {
                walk_expr_calls(target, visit);
            }
        }
        ExprKind::ArrayLoad { array, index } => {
            walk_expr_calls(array, visit);
            walk_expr_calls(index, visit);
        }
        ExprKind::Invoke { args, .. } => {
            for arg in args {
                walk_expr_calls(arg, visit);
            }
        }
        ExprKind::NewArray { dims, .. } => {
            for dim in dims {
                walk_expr_calls(dim, visit);
            }
        }
        ExprKind::ArrayInit { values, .. } => {
            for value in values {
                walk_expr_calls(value, visit);
            }
        }
        ExprKind::Lambda { captures, .. } => {
            for capture in captures {
                walk_expr_calls(capture, visit);
            }
        }
        ExprKind::MethodRef { receiver, .. } => {
            if let Some(receiver) = receiver {
                walk_expr_calls(receiver, visit);
            }
        }
        ExprKind::Cast { value, .. }
        | ExprKind::UnOp { value, .. }
        | ExprKind::InstanceOf { value, .. }
        | ExprKind::Length(value) => walk_expr_calls(value, visit),
        ExprKind::BinOp { lhs, rhs, .. } => {
            walk_expr_calls(lhs, visit);
            walk_expr_calls(rhs, visit);
        }
        ExprKind::Ternary { cond, then_, else_ } => {
            walk_expr_calls(cond, visit);
            walk_expr_calls(then_, visit);
            walk_expr_calls(else_, visit);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::body::{Catch, ExprKind};
    use crate::ir::table::{TypeTable, TypeVarId, VarTable};
    use crate::model::{ClassRef, Constant};

    fn expr(kind: ExprKind) -> Expr {
        Expr::new(kind, TypeVarId(0), 0)
    }

    fn null() -> Expr {
        expr(ExprKind::Const(Constant::Null))
    }

    fn call(owner: &str, name: &str, args: Vec<Expr>) -> Expr {
        expr(ExprKind::Invoke {
            kind: crate::model::InvokeKind::Virtual,
            owner: ClassRef::new(owner),
            name: name.into(),
            desc: crate::model::MethodDescriptor::parse(if name == "close" {
                "()V"
            } else {
                "(Ljava/lang/Throwable;)V"
            })
            .expect("descriptor"),
            args,
        })
    }

    fn null_test(local: LocalId) -> Expr {
        expr(ExprKind::BinOp {
            op: crate::model::BinOpKind::Eq,
            lhs: Box::new(expr(ExprKind::Local(local))),
            rhs: Box::new(null()),
        })
    }

    fn close_stub(resource: LocalId, primary: LocalId) -> Stmt {
        Stmt::If {
            cond: expr(ExprKind::UnOp {
                op: crate::model::UnOpKind::Not,
                value: Box::new(null_test(resource)),
            }),
            then_: Box::new(Stmt::Seq(vec![Stmt::If {
                cond: null_test(primary),
                then_: Box::new(Stmt::Seq(vec![Stmt::Expr(call(
                    "java/io/InputStream",
                    "close",
                    vec![expr(ExprKind::Local(resource))],
                ))])),
                else_: Some(Box::new(Stmt::Seq(vec![Stmt::Try {
                    resources: Vec::new(),
                    body: Box::new(Stmt::Seq(vec![Stmt::Expr(call(
                        "java/io/InputStream",
                        "close",
                        vec![expr(ExprKind::Local(resource))],
                    ))])),
                    catches: vec![Catch {
                        kinds: CatchKinds::Types(vec![ClassRef::new("java/lang/Throwable")]),
                        param: LocalId::new(4, 0),
                        body: Box::new(Stmt::Seq(vec![Stmt::Expr(call(
                            "java/lang/Throwable",
                            "addSuppressed",
                            vec![
                                expr(ExprKind::Local(primary)),
                                expr(ExprKind::Local(LocalId::new(4, 0))),
                            ],
                        ))])),
                    }],
                    finally_: None,
                }]))),
            }])),
            else_: None,
        }
    }

    fn form_a_body(with_suppression: bool) -> Body {
        let resource = LocalId::new(1, 0);
        let primary = LocalId::new(2, 0);
        let caught = LocalId::new(3, 0);
        let any = LocalId::new(5, 0);
        let stub = if with_suppression {
            close_stub(resource, primary)
        } else {
            // A close that never records suppression: criterion 3 is missing.
            Stmt::If {
                cond: expr(ExprKind::UnOp {
                    op: crate::model::UnOpKind::Not,
                    value: Box::new(null_test(resource)),
                }),
                then_: Box::new(Stmt::Seq(vec![Stmt::Expr(call(
                    "java/io/InputStream",
                    "close",
                    vec![expr(ExprKind::Local(resource))],
                ))])),
                else_: None,
            }
        };
        let try_body = Stmt::Seq(vec![
            Stmt::VarDecl {
                local: LocalId::new(3, 1),
                ty: TypeVarId(0),
                init: Some(expr(ExprKind::Const(Constant::Int(7)))),
            },
            stub.clone(),
            Stmt::Return(Some(expr(ExprKind::Local(LocalId::new(3, 1))))),
        ]);
        let root = Stmt::Seq(vec![
            Stmt::VarDecl {
                local: resource,
                ty: TypeVarId(0),
                init: Some(call("java/io/ByteArrayInputStream", "init", Vec::new())),
            },
            Stmt::VarDecl {
                local: primary,
                ty: TypeVarId(0),
                init: Some(null()),
            },
            Stmt::Try {
                resources: Vec::new(),
                body: Box::new(try_body),
                catches: vec![
                    Catch {
                        kinds: CatchKinds::Types(vec![ClassRef::new("java/lang/Throwable")]),
                        param: caught,
                        body: Box::new(Stmt::Seq(vec![
                            Stmt::VarDecl {
                                local: LocalId::new(2, 1),
                                ty: TypeVarId(0),
                                init: Some(expr(ExprKind::Local(caught))),
                            },
                            Stmt::Throw(expr(ExprKind::Local(caught))),
                        ])),
                    },
                    Catch {
                        kinds: CatchKinds::Any,
                        param: any,
                        body: Box::new(Stmt::Seq(vec![
                            stub,
                            Stmt::Throw(expr(ExprKind::Local(any))),
                        ])),
                    },
                ],
                finally_: None,
            },
        ]);
        Body {
            root,
            types: TypeTable::default(),
            vars: VarTable::default(),
        }
    }

    #[test]
    fn a_complete_form_a_synthesizes_try_with_resources() {
        let mut body = form_a_body(true);
        let stats = run(&mut body);
        assert!(stats.changed, "form A must fold");
        assert_eq!(stats.rewritten, 1);
        let Stmt::Seq(items) = &body.root else {
            panic!("root is not a seq");
        };
        let Some(Stmt::Try {
            resources, catches, ..
        }) = items.last()
        else {
            panic!("no try");
        };
        assert_eq!(resources.len(), 1);
        assert!(catches.is_empty());
        assert_eq!(
            items.len(),
            1,
            "the resource and primary declarations are folded: {items:?}"
        );
    }

    #[test]
    fn a_missing_suppression_segment_desugars_and_is_recorded() {
        let mut body = form_a_body(false);
        let stats = run(&mut body);
        assert!(!stats.changed, "incomplete shapes are never half-folded");
        assert_eq!(stats.rewritten, 0);
        assert_eq!(stats.skipped, 1, "desugaring is recorded");
        let Stmt::Seq(items) = &body.root else {
            panic!("root is not a seq");
        };
        assert!(
            items
                .iter()
                .any(|stmt| matches!(stmt, Stmt::VarDecl { .. })),
            "the primary declaration stays: {items:?}"
        );
    }

    #[test]
    fn a_read_outside_the_folded_segment_prevents_folding() {
        let mut body = form_a_body(true);
        let resource = LocalId::new(1, 0);
        let Stmt::Seq(items) = &mut body.root else {
            panic!("root is not a seq");
        };
        items.push(Stmt::Expr(expr(ExprKind::Local(resource))));
        let stats = run(&mut body);
        assert!(!stats.changed, "a read outside the segment blocks folding");
        assert_eq!(stats.rewritten, 0);
        assert_eq!(stats.skipped, 1);
        let Stmt::Seq(items) = &body.root else {
            panic!("root is not a seq");
        };
        assert!(
            items
                .iter()
                .any(|stmt| matches!(stmt, Stmt::VarDecl { local, .. } if *local == resource)),
            "the resource declaration stays: {items:?}"
        );
        assert!(
            items.iter().all(|stmt| !matches!(
                stmt,
                Stmt::Try { resources, .. } if !resources.is_empty()
            )),
            "no resource try may be synthesized: {items:?}"
        );
    }

    #[test]
    fn adjacent_resource_layers_merge_to_a_fixpoint() {
        let resource = |slot: u16, init: LocalId| Resource {
            local: LocalId::new(slot, 0),
            ty: TypeVarId(0),
            init: expr(ExprKind::Local(init)),
        };
        let outer = resource(1, LocalId::new(0, 0));
        let middle = resource(2, LocalId::new(0, 0));
        let inner = resource(3, LocalId::new(0, 0));
        let mut resources = vec![outer];
        let mut body = Box::new(Stmt::Try {
            resources: vec![middle],
            body: Box::new(Stmt::Seq(vec![Stmt::Try {
                resources: vec![inner],
                body: Box::new(Stmt::Empty),
                catches: Vec::new(),
                finally_: None,
            }])),
            catches: Vec::new(),
            finally_: None,
        });
        merge_resources_from_body(&mut resources, &mut body);
        assert_eq!(
            resources
                .iter()
                .map(|resource| resource.local.slot)
                .collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
        assert!(matches!(*body, Stmt::Empty));
    }
}
