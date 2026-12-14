//! Restore `switch (String)` from javac 8's `hashCode()` / `equals` lowering
//! (ADR 0030 §2).
//!
//! Recognition is shape-only over IR-B and must run right after `coalesce`,
//! before `names` (the pass eats the synthetic `-1`, the alias chain and the
//! first-level switch). Any shape that misses a criterion keeps the complete
//! desugared form: no diagnostic, no degraded flag, no partial rewrite.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::diag::PassStats;
use crate::ir::body::{Body, Expr, ExprKind, LValue, Stmt, SwitchKey};
use crate::ir::table::{TypeTable, TypeVarId, VarTable};
use crate::ir::value::{InvokeKind, LocalId};
use crate::ir::walk::{expr_children, stmt_children, stmt_children_mut, stmt_exprs};
use crate::model::{Constant, TypeRef, UnOpKind};

/// Bound on the symbolic paths of one first-level case body. Javac emits one
/// `equals` test per string, so a deeply nested collision chain stays far
/// below this; pathological input falls back to desugaring.
const MAX_PATHS: usize = 4096;

pub(crate) fn run(body: &mut Body) -> PassStats {
    let mut stats = PassStats::default();
    let Body { root, types, vars } = body;
    let mut total_refs = BTreeMap::new();
    count_refs_stmt(root, &mut total_refs);
    let mut removed = BTreeSet::new();
    rewrite_stmt(root, types, vars, &total_refs, &mut removed, &mut stats);
    if !removed.is_empty() {
        cleanup(root, vars, &removed);
    }
    stats.changed = stats.rewritten > 0;
    stats
}

fn rewrite_stmt(
    stmt: &mut Stmt,
    types: &TypeTable,
    vars: &VarTable,
    total_refs: &BTreeMap<LocalId, u32>,
    removed: &mut BTreeSet<LocalId>,
    stats: &mut PassStats,
) {
    match stmt {
        Stmt::Seq(items) => rewrite_items(items, types, vars, total_refs, removed, stats),
        Stmt::Switch { cases, default, .. } => {
            for case in cases {
                rewrite_items(&mut case.body, types, vars, total_refs, removed, stats);
            }
            if let Some(default) = default {
                rewrite_stmt(default, types, vars, total_refs, removed, stats);
            }
        }
        _ => {
            for child in stmt_children_mut(stmt) {
                rewrite_stmt(child, types, vars, total_refs, removed, stats);
            }
        }
    }
}

fn rewrite_items(
    items: &mut Vec<Stmt>,
    types: &TypeTable,
    vars: &VarTable,
    total_refs: &BTreeMap<LocalId, u32>,
    removed: &mut BTreeSet<LocalId>,
    stats: &mut PassStats,
) {
    let mut index = 0;
    while index < items.len() {
        match recognize_at(items, index, types, vars, total_refs) {
            Outcome::NotCandidate => index += 1,
            Outcome::Skipped => {
                stats.skipped = stats.skipped.saturating_add(1);
                index += 1;
            }
            Outcome::Candidate(candidate) => {
                apply(items, *candidate, removed, stats);
                index += 1;
            }
        }
    }
    for item in items.iter_mut() {
        rewrite_stmt(item, types, vars, total_refs, removed, stats);
    }
}

enum Outcome {
    NotCandidate,
    Skipped,
    Candidate(Box<Candidate>),
}

struct Candidate {
    second_index: usize,
    delete: BTreeSet<usize>,
    removed_locals: BTreeSet<LocalId>,
    mapping: BTreeMap<i32, Vec<Arc<str>>>,
    selector: Expr,
}

fn recognize_at(
    items: &[Stmt],
    s_index: usize,
    types: &TypeTable,
    vars: &VarTable,
    total_refs: &BTreeMap<LocalId, u32>,
) -> Outcome {
    let Some(Stmt::VarDecl {
        local: s_local,
        ty: s_ty,
        init: Some(_),
    }) = items.get(s_index)
    else {
        return Outcome::NotCandidate;
    };
    if !is_string_ty(types, *s_ty) {
        return Outcome::NotCandidate;
    }
    let s_local = *s_local;

    let mut prelude_values: BTreeMap<LocalId, i32> = BTreeMap::new();
    let mut prelude_locals: BTreeSet<LocalId> = BTreeSet::new();
    let mut saw_minus_one = false;
    let mut first_index = None;
    let mut receiver = None;
    let mut index = s_index + 1;
    while index < items.len() {
        match &items[index] {
            Stmt::VarDecl {
                local,
                ty,
                init: Some(expr),
            } => {
                if !is_int_ty(types, *ty) || prelude_locals.contains(local) {
                    return Outcome::NotCandidate;
                }
                let Some(value) = eval_prelude(expr, &prelude_values) else {
                    return Outcome::NotCandidate;
                };
                if value == -1 {
                    saw_minus_one = true;
                }
                prelude_values.insert(*local, value);
                prelude_locals.insert(*local);
                index += 1;
            }
            Stmt::Assign {
                target: LValue::Local(local),
                op: None,
                value,
            } => {
                if !local_is_int(types, vars, *local) || prelude_locals.contains(local) {
                    return Outcome::NotCandidate;
                }
                let Some(value) = eval_prelude(value, &prelude_values) else {
                    return Outcome::NotCandidate;
                };
                if value == -1 {
                    saw_minus_one = true;
                }
                prelude_values.insert(*local, value);
                prelude_locals.insert(*local);
                index += 1;
            }
            Stmt::Switch { selector, .. } => {
                let Some(recv) = hash_receiver(selector, s_local) else {
                    return Outcome::NotCandidate;
                };
                receiver = Some(recv);
                first_index = Some(index);
                break;
            }
            _ => return Outcome::NotCandidate,
        }
    }
    let (Some(first_index), Some(receiver)) = (first_index, receiver) else {
        return Outcome::NotCandidate;
    };
    if !saw_minus_one || prelude_locals.is_empty() {
        return Outcome::Skipped;
    }

    let Stmt::Switch {
        cases: first_cases,
        default: first_default,
        ..
    } = &items[first_index]
    else {
        return Outcome::Skipped;
    };
    if first_default.is_some() || first_cases.is_empty() {
        return Outcome::Skipped;
    }
    let mut hash_keys = BTreeSet::new();
    for case in first_cases {
        if case.keys.is_empty() || case.is_default || case.falls_through {
            return Outcome::Skipped;
        }
        for key in &case.keys {
            let SwitchKey::Int(hash) = key else {
                return Outcome::Skipped;
            };
            if !hash_keys.insert(*hash) {
                return Outcome::Skipped;
            }
        }
    }

    let mut case_targets = BTreeSet::new();
    for case in first_cases {
        for stmt in &case.body {
            collect_written(stmt, &mut case_targets);
        }
    }
    let candidates: Vec<LocalId> = prelude_locals
        .iter()
        .filter(|local| case_targets.contains(local))
        .copied()
        .collect();
    if candidates.len() != 1 {
        return Outcome::Skipped;
    }
    let intermed = candidates[0];
    if !local_is_int(types, vars, intermed) {
        return Outcome::Skipped;
    }

    let mut literal_to_k: BTreeMap<Arc<str>, i32> = BTreeMap::new();
    let mut k_to_literals: BTreeMap<i32, Vec<Arc<str>>> = BTreeMap::new();
    let mut case_locals = BTreeSet::new();
    for case in first_cases {
        let mut parser = CaseParser {
            types,
            vars,
            s_local,
            written: BTreeSet::new(),
        };
        let initial = State {
            values: prelude_values.clone(),
            constraints: BTreeMap::new(),
        };
        let Ok(states) = parser.stmts(&case.body, vec![initial]) else {
            return Outcome::Skipped;
        };
        if states.is_empty() {
            return Outcome::Skipped;
        }
        case_locals.extend(parser.written);
        let mut case_mapped = false;
        for state in states {
            let positives: Vec<Arc<str>> = state
                .constraints
                .iter()
                .filter(|(_, yes)| **yes)
                .map(|(literal, _)| literal.clone())
                .collect();
            let Some(&value) = state.values.get(&intermed) else {
                return Outcome::Skipped;
            };
            if value == -1 {
                if !positives.is_empty() {
                    return Outcome::Skipped;
                }
                continue;
            }
            if positives.len() != 1 {
                return Outcome::Skipped;
            }
            let literal = positives[0].clone();
            case_mapped = true;
            match literal_to_k.get(&literal) {
                Some(existing) if *existing != value => return Outcome::Skipped,
                Some(_) => {}
                None => {
                    literal_to_k.insert(literal.clone(), value);
                    k_to_literals.entry(value).or_default().push(literal);
                }
            }
        }
        if !case_mapped {
            return Outcome::Skipped;
        }
    }
    if k_to_literals.is_empty() {
        return Outcome::Skipped;
    }

    let mut defs: BTreeMap<LocalId, (usize, Option<LocalId>)> = BTreeMap::new();
    let mut second = None;
    let mut index = first_index + 1;
    while index < items.len() {
        match &items[index] {
            Stmt::Switch {
                selector, cases, ..
            } => {
                let ExprKind::Local(reload) = &selector.kind else {
                    return Outcome::Skipped;
                };
                if types.resolved(selector.ty) != TypeRef::int() {
                    return Outcome::Skipped;
                }
                let Some((link_indices, link_locals)) = resolve_chain(*reload, &defs, intermed)
                else {
                    return Outcome::Skipped;
                };
                let mut second_keys = BTreeSet::new();
                let mut had_mapped = false;
                for case in cases {
                    if case.keys.is_empty() && !case.is_default {
                        return Outcome::Skipped;
                    }
                    for key in &case.keys {
                        let SwitchKey::Int(number) = key else {
                            return Outcome::Skipped;
                        };
                        if !second_keys.insert(*number) {
                            return Outcome::Skipped;
                        }
                        if k_to_literals.contains_key(number) {
                            had_mapped = true;
                        } else if !case.is_default {
                            return Outcome::Skipped;
                        }
                    }
                }
                if !had_mapped || !k_to_literals.keys().all(|key| second_keys.contains(key)) {
                    return Outcome::Skipped;
                }
                second = Some((index, link_indices, link_locals));
                break;
            }
            Stmt::Empty => {
                index += 1;
            }
            other => {
                let Some((target, source)) = pure_glue(other) else {
                    return Outcome::Skipped;
                };
                if target == s_local
                    || prelude_locals.contains(&target)
                    || defs.contains_key(&target)
                {
                    return Outcome::Skipped;
                }
                defs.insert(target, (index, source));
                index += 1;
            }
        }
    }
    let Some((second_index, link_indices, link_locals)) = second else {
        return Outcome::Skipped;
    };

    let mut removed_locals = prelude_locals;
    removed_locals.extend(case_locals);
    removed_locals.extend(link_locals);

    let mut delete: BTreeSet<usize> = (s_index + 1..=first_index).collect();
    delete.extend(link_indices);

    let Stmt::Switch {
        selector: old_selector,
        ..
    } = &items[second_index]
    else {
        return Outcome::Skipped;
    };
    let mut accounted: BTreeMap<LocalId, u32> = BTreeMap::new();
    for &dead_index in &delete {
        if let Some(stmt) = items.get(dead_index) {
            count_refs_stmt(stmt, &mut accounted);
        }
    }
    count_refs_expr(old_selector, &mut accounted);
    for local in &removed_locals {
        if accounted.get(local).copied().unwrap_or(0) != total_refs.get(local).copied().unwrap_or(0)
        {
            return Outcome::Skipped;
        }
    }

    Outcome::Candidate(Box::new(Candidate {
        second_index,
        delete,
        removed_locals,
        mapping: k_to_literals,
        selector: receiver,
    }))
}

fn apply(
    items: &mut Vec<Stmt>,
    candidate: Candidate,
    removed: &mut BTreeSet<LocalId>,
    stats: &mut PassStats,
) {
    let Candidate {
        second_index,
        delete,
        removed_locals,
        mapping,
        selector,
    } = candidate;
    if let Some(Stmt::Switch {
        selector: target_selector,
        cases,
        default,
    }) = items.get_mut(second_index)
    {
        *target_selector = selector;
        for case in cases.iter_mut() {
            let is_default = case.is_default;
            let old_keys = std::mem::take(&mut case.keys);
            let mut new_keys = Vec::new();
            for key in old_keys {
                if let SwitchKey::Int(number) = key {
                    if let Some(strings) = mapping.get(&number) {
                        for literal in strings {
                            new_keys.push(SwitchKey::Str(literal.clone()));
                        }
                    } else if !is_default {
                        // Validated during recognition.
                    }
                }
            }
            case.keys = new_keys;
        }
        let move_default = default.is_none()
            && cases
                .last()
                .is_some_and(|case| case.is_default && case.keys.is_empty());
        if move_default {
            if let Some(last) = cases.pop() {
                *default = Some(Box::new(Stmt::Seq(last.body)));
            }
        }
    }
    let mut index = 0;
    items.retain(|_| {
        let keep = !delete.contains(&index);
        index += 1;
        keep
    });
    removed.extend(removed_locals);
    stats.changed = true;
    stats.rewritten = stats.rewritten.saturating_add(1);
}

#[derive(Clone)]
struct State {
    values: BTreeMap<LocalId, i32>,
    constraints: BTreeMap<Arc<str>, bool>,
}

impl State {
    fn with_constraint(&self, literal: Arc<str>, value: bool) -> Option<Self> {
        match self.constraints.get(&literal) {
            Some(existing) if *existing != value => None,
            Some(_) => Some(self.clone()),
            None => {
                let mut next = self.clone();
                next.constraints.insert(literal, value);
                Some(next)
            }
        }
    }
}

struct CaseParser<'a> {
    types: &'a TypeTable,
    vars: &'a VarTable,
    s_local: LocalId,
    written: BTreeSet<LocalId>,
}

impl CaseParser<'_> {
    fn stmts(&mut self, stmts: &[Stmt], states: Vec<State>) -> Result<Vec<State>, ()> {
        let mut current = states;
        for stmt in stmts {
            current = self.stmt(stmt, current)?;
        }
        Ok(current)
    }

    fn stmt(&mut self, stmt: &Stmt, states: Vec<State>) -> Result<Vec<State>, ()> {
        match stmt {
            Stmt::Seq(items) => self.stmts(items, states),
            Stmt::Empty => Ok(states),
            Stmt::VarDecl {
                local,
                ty,
                init: Some(expr),
            } => {
                if self.types.resolved(*ty) != TypeRef::int() {
                    return Err(());
                }
                let source = simple_expr(expr)?;
                let mut next = Vec::with_capacity(states.len());
                for mut state in states {
                    let value = resolve_simple(source, &state)?;
                    state.values.insert(*local, value);
                    next.push(state);
                }
                self.written.insert(*local);
                Ok(next)
            }
            Stmt::Assign {
                target: LValue::Local(local),
                op: None,
                value,
            } => {
                if !local_is_int(self.types, self.vars, *local) {
                    return Err(());
                }
                let source = simple_expr(value)?;
                let mut next = Vec::with_capacity(states.len());
                for mut state in states {
                    let value = resolve_simple(source, &state)?;
                    state.values.insert(*local, value);
                    next.push(state);
                }
                self.written.insert(*local);
                Ok(next)
            }
            Stmt::If { cond, then_, else_ } => {
                let test = analyze_equals(cond, self.s_local).ok_or(())?;
                let mut true_states = Vec::new();
                let mut false_states = Vec::new();
                for state in states {
                    if let Some(next) =
                        state.with_constraint(test.literal.clone(), test.true_means_equals)
                    {
                        true_states.push(next);
                    }
                    if let Some(next) =
                        state.with_constraint(test.literal.clone(), !test.true_means_equals)
                    {
                        false_states.push(next);
                    }
                }
                if true_states.len() + false_states.len() > MAX_PATHS {
                    return Err(());
                }
                let mut exits = self.stmt(then_, true_states)?;
                if let Some(else_) = else_ {
                    exits.extend(self.stmt(else_, false_states)?);
                } else {
                    exits.extend(false_states);
                }
                if exits.len() > MAX_PATHS {
                    return Err(());
                }
                Ok(exits)
            }
            _ => Err(()),
        }
    }
}

#[derive(Clone, Copy)]
enum SimpleValue {
    Int(i32),
    Local(LocalId),
}

fn simple_expr(expr: &Expr) -> Result<SimpleValue, ()> {
    match &expr.kind {
        ExprKind::Const(Constant::Int(value)) => Ok(SimpleValue::Int(*value)),
        ExprKind::Local(local) => Ok(SimpleValue::Local(*local)),
        _ => Err(()),
    }
}

fn resolve_simple(value: SimpleValue, state: &State) -> Result<i32, ()> {
    match value {
        SimpleValue::Int(value) => Ok(value),
        SimpleValue::Local(local) => state.values.get(&local).copied().ok_or(()),
    }
}

struct EqualsTest {
    literal: Arc<str>,
    true_means_equals: bool,
}

fn analyze_equals(cond: &Expr, s_local: LocalId) -> Option<EqualsTest> {
    let mut expr = cond;
    let mut negated = false;
    while let ExprKind::UnOp {
        op: UnOpKind::Not,
        value,
    } = &expr.kind
    {
        negated = !negated;
        expr = value;
    }
    let ExprKind::Invoke {
        kind: InvokeKind::Virtual,
        owner,
        name,
        desc,
        args,
    } = &expr.kind
    else {
        return None;
    };
    if owner.as_str() != "java/lang/String" || &**name != "equals" {
        return None;
    }
    if desc.params.len() != 1
        || desc.params[0] != TypeRef::object()
        || desc.ret != TypeRef::boolean()
    {
        return None;
    }
    let [receiver, literal] = args.as_slice() else {
        return None;
    };
    let ExprKind::Local(local) = &receiver.kind else {
        return None;
    };
    if *local != s_local {
        return None;
    }
    let ExprKind::Const(Constant::String(literal)) = &literal.kind else {
        return None;
    };
    Some(EqualsTest {
        literal: literal.clone(),
        true_means_equals: !negated,
    })
}

fn hash_receiver(selector: &Expr, s_local: LocalId) -> Option<Expr> {
    let ExprKind::Invoke {
        kind: InvokeKind::Virtual,
        owner,
        name,
        desc,
        args,
    } = &selector.kind
    else {
        return None;
    };
    if owner.as_str() != "java/lang/String"
        || &**name != "hashCode"
        || !desc.params.is_empty()
        || desc.ret != TypeRef::int()
    {
        return None;
    }
    let [receiver] = args.as_slice() else {
        return None;
    };
    let ExprKind::Local(local) = &receiver.kind else {
        return None;
    };
    if *local != s_local {
        return None;
    }
    Some(receiver.clone())
}

fn eval_prelude(expr: &Expr, values: &BTreeMap<LocalId, i32>) -> Option<i32> {
    match &expr.kind {
        ExprKind::Const(Constant::Int(-1)) => Some(-1),
        ExprKind::Local(local) => values.get(local).copied(),
        _ => None,
    }
}

fn pure_glue(stmt: &Stmt) -> Option<(LocalId, Option<LocalId>)> {
    let (target, value) = match stmt {
        Stmt::VarDecl { local, init, .. } => (*local, init.as_ref()?),
        Stmt::Assign {
            target: LValue::Local(local),
            op: None,
            value,
        } => (*local, value),
        _ => return None,
    };
    match &value.kind {
        ExprKind::Local(source) => Some((target, Some(*source))),
        ExprKind::Const(_) => Some((target, None)),
        _ => None,
    }
}

fn resolve_chain(
    mut current: LocalId,
    defs: &BTreeMap<LocalId, (usize, Option<LocalId>)>,
    intermed: LocalId,
) -> Option<(Vec<usize>, Vec<LocalId>)> {
    let mut indices = Vec::new();
    let mut locals = Vec::new();
    let mut seen = BTreeSet::new();
    loop {
        if current == intermed {
            return Some((indices, locals));
        }
        if !seen.insert(current) {
            return None;
        }
        let (index, source) = *defs.get(&current)?;
        indices.push(index);
        locals.push(current);
        current = source?;
        if indices.len() > 64 {
            return None;
        }
    }
}

fn collect_written(stmt: &Stmt, out: &mut BTreeSet<LocalId>) {
    match stmt {
        Stmt::VarDecl { local, .. } => {
            out.insert(*local);
        }
        Stmt::Assign {
            target: LValue::Local(local),
            ..
        } => {
            out.insert(*local);
        }
        _ => {}
    }
    for child in stmt_children(stmt) {
        collect_written(child, out);
    }
}

fn count_refs_stmt(stmt: &Stmt, counts: &mut BTreeMap<LocalId, u32>) {
    for expr in stmt_exprs(stmt) {
        count_refs_expr(expr, counts);
    }
    if let Stmt::Assign {
        target: LValue::Local(local),
        ..
    } = stmt
    {
        bump(counts, *local);
    }
    for child in stmt_children(stmt) {
        count_refs_stmt(child, counts);
    }
}

fn count_refs_expr(expr: &Expr, counts: &mut BTreeMap<LocalId, u32>) {
    if let ExprKind::Local(local) = &expr.kind {
        bump(counts, *local);
    }
    for child in expr_children(expr) {
        count_refs_expr(child, counts);
    }
}

fn bump(counts: &mut BTreeMap<LocalId, u32>, local: LocalId) {
    let slot = counts.entry(local).or_insert(0);
    *slot = slot.saturating_add(1);
}

fn cleanup(root: &mut Stmt, vars: &mut VarTable, removed: &BTreeSet<LocalId>) {
    let mut remaining_declared = BTreeSet::new();
    strip_decls(root, removed, &mut remaining_declared);
    let mut prune = removed.clone();
    prune.retain(|local| !remaining_declared.contains(local));
    vars.vars.retain(|info| !prune.contains(&info.local));
}

fn strip_decls(
    stmt: &mut Stmt,
    removed: &BTreeSet<LocalId>,
    remaining_declared: &mut BTreeSet<LocalId>,
) {
    if let Stmt::Seq(items) = stmt {
        items.retain(|item| match item {
            Stmt::VarDecl {
                local, init: None, ..
            } if removed.contains(local) => false,
            Stmt::VarDecl {
                local,
                init: Some(_),
                ..
            } if removed.contains(local) => {
                remaining_declared.insert(*local);
                true
            }
            _ => true,
        });
        for item in items.iter_mut() {
            strip_decls(item, removed, remaining_declared);
        }
        return;
    }
    if let Stmt::VarDecl { local, .. } = stmt {
        if removed.contains(local) {
            remaining_declared.insert(*local);
        }
    }
    for child in stmt_children_mut(stmt) {
        strip_decls(child, removed, remaining_declared);
    }
}

fn is_string_ty(types: &TypeTable, ty: TypeVarId) -> bool {
    matches!(
        types.resolved(ty),
        TypeRef::Class(class) if class.as_str() == "java/lang/String"
    )
}

fn is_int_ty(types: &TypeTable, ty: TypeVarId) -> bool {
    types.resolved(ty) == TypeRef::int()
}

fn local_is_int(types: &TypeTable, vars: &VarTable, local: LocalId) -> bool {
    vars.get(local)
        .is_some_and(|info| types.resolved(info.ty) == TypeRef::int())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::body::{Expr, ExprKind, LValue, Stmt, SwitchCase, SwitchKey, UnOpKind};
    use crate::ir::table::{TypeTable, TypeVarId, VarInfo, VarTable};
    use crate::ir::value::{InvokeKind, LocalId};
    use crate::model::{ClassRef, Constant, MethodDescriptor, TypeRef};

    struct Env {
        types: TypeTable,
        vars: VarTable,
        string_ty: TypeVarId,
        int_ty: TypeVarId,
        bool_ty: TypeVarId,
    }

    impl Env {
        fn new() -> Self {
            let mut types = TypeTable::default();
            let string_ty = types.add_resolved(TypeRef::Class(ClassRef::new("java/lang/String")));
            let int_ty = types.add_resolved(TypeRef::int());
            let bool_ty = types.add_resolved(TypeRef::boolean());
            Self {
                types,
                vars: VarTable::default(),
                string_ty,
                int_ty,
                bool_ty,
            }
        }

        fn var(&mut self, slot: u16, version: u16, ty: TypeVarId, synthetic: bool) -> LocalId {
            let local = LocalId::new(slot, version);
            self.vars.insert(VarInfo {
                local,
                name: None,
                ty,
                decl_bci: Some(0),
                range: None,
                is_param: slot == 0,
                is_this: false,
                synthetic,
            });
            local
        }

        fn int(&self, value: i32) -> Expr {
            Expr::new(ExprKind::Const(Constant::Int(value)), self.int_ty, 0)
        }

        fn string(&self, value: &str) -> Expr {
            Expr::new(
                ExprKind::Const(Constant::String(std::sync::Arc::from(value))),
                self.string_ty,
                0,
            )
        }

        fn local(&self, local: LocalId, ty: TypeVarId) -> Expr {
            Expr::new(ExprKind::Local(local), ty, 0)
        }

        fn equals(&self, receiver: LocalId, literal: &str, negations: usize) -> Expr {
            let desc = MethodDescriptor {
                params: vec![TypeRef::object()],
                ret: TypeRef::boolean(),
            };
            let mut expr = Expr::new(
                ExprKind::Invoke {
                    kind: InvokeKind::Virtual,
                    owner: ClassRef::new("java/lang/String"),
                    name: std::sync::Arc::from("equals"),
                    desc,
                    args: vec![self.local(receiver, self.string_ty), self.string(literal)],
                },
                self.bool_ty,
                0,
            );
            for _ in 0..negations {
                expr = Expr::new(
                    ExprKind::UnOp {
                        op: UnOpKind::Not,
                        value: Box::new(expr),
                    },
                    self.bool_ty,
                    0,
                );
            }
            expr
        }

        fn hash_code(&self, receiver: LocalId) -> Expr {
            let desc = MethodDescriptor {
                params: Vec::new(),
                ret: TypeRef::int(),
            };
            Expr::new(
                ExprKind::Invoke {
                    kind: InvokeKind::Virtual,
                    owner: ClassRef::new("java/lang/String"),
                    name: std::sync::Arc::from("hashCode"),
                    desc,
                    args: vec![self.local(receiver, self.string_ty)],
                },
                self.int_ty,
                0,
            )
        }

        fn assign(&self, target: LocalId, value: Expr) -> Stmt {
            Stmt::Assign {
                target: LValue::Local(target),
                op: None,
                value,
            }
        }
    }

    fn case(keys: Vec<SwitchKey>, body: Vec<Stmt>, is_default: bool) -> SwitchCase {
        SwitchCase {
            keys,
            body,
            falls_through: false,
            is_default,
        }
    }

    struct Fixture {
        env: Env,
        param: LocalId,
        selector: LocalId,
        sentinel: LocalId,
        intermed: LocalId,
        reload: LocalId,
        hash: LocalId,
    }

    impl Fixture {
        fn new() -> Self {
            let mut env = Env::new();
            let param = env.var(0, 0, env.string_ty, false);
            let selector = env.var(1, 0, env.string_ty, false);
            let sentinel = env.var(2, 0, env.int_ty, false);
            let intermed = env.var(3, 0, env.int_ty, true);
            let reload = env.var(2, 1, env.int_ty, true);
            let hash = env.var(4, 0, env.int_ty, true);
            Self {
                env,
                param,
                selector,
                sentinel,
                intermed,
                reload,
                hash,
            }
        }

        fn int(&self, value: i32) -> Expr {
            self.env.int(value)
        }

        fn local(&self, local: LocalId, ty: TypeVarId) -> Expr {
            self.env.local(local, ty)
        }

        fn assign(&self, target: LocalId, value: Expr) -> Stmt {
            self.env.assign(target, value)
        }

        fn equals(&self, literal: &str, negations: usize) -> Expr {
            self.env.equals(self.selector, literal, negations)
        }

        fn prefix(&self, first_cases: Vec<SwitchCase>) -> Vec<Stmt> {
            vec![
                Stmt::VarDecl {
                    local: self.intermed,
                    ty: self.env.int_ty,
                    init: None,
                },
                Stmt::VarDecl {
                    local: self.selector,
                    ty: self.env.string_ty,
                    init: Some(self.local(self.param, self.env.string_ty)),
                },
                Stmt::VarDecl {
                    local: self.sentinel,
                    ty: self.env.int_ty,
                    init: Some(self.int(-1)),
                },
                self.assign(self.intermed, self.local(self.sentinel, self.env.int_ty)),
                Stmt::Switch {
                    selector: self.env.hash_code(self.selector),
                    cases: first_cases,
                    default: None,
                },
            ]
        }

        fn body_with(
            &self,
            first_cases: Vec<SwitchCase>,
            second_selector: Expr,
            second_cases: Vec<SwitchCase>,
            second_default: Option<Box<Stmt>>,
        ) -> Body {
            let mut root = self.prefix(first_cases);
            root.push(Stmt::VarDecl {
                local: self.reload,
                ty: self.env.int_ty,
                init: Some(self.local(self.intermed, self.env.int_ty)),
            });
            root.push(Stmt::Switch {
                selector: second_selector,
                cases: second_cases,
                default: second_default,
            });
            Body {
                root: Stmt::Seq(root),
                types: self.env.types.clone(),
                vars: self.env.vars.clone(),
            }
        }

        fn basic(&self) -> Body {
            self.body_with(
                vec![self.simple_first_case(97, "a", 0)],
                self.local(self.reload, self.env.int_ty),
                vec![case(
                    vec![SwitchKey::Int(0)],
                    vec![Stmt::Return(Some(self.int(1)))],
                    false,
                )],
                Some(Box::new(Stmt::Seq(vec![Stmt::Return(Some(self.int(0)))]))),
            )
        }

        fn simple_first_case(&self, hash: i32, literal: &str, value: i32) -> SwitchCase {
            case(
                vec![SwitchKey::Int(hash)],
                vec![
                    self.assign(self.intermed, self.local(self.sentinel, self.env.int_ty)),
                    Stmt::If {
                        cond: self.equals(literal, 2),
                        then_: Box::new(Stmt::Seq(vec![
                            self.assign(self.intermed, self.int(value))
                        ])),
                        else_: None,
                    },
                ],
                false,
            )
        }
    }

    #[test]
    fn restores_a_basic_string_switch() {
        let fixture = Fixture::new();
        let mut body = fixture.basic();
        let stats = run(&mut body);
        assert!(stats.changed, "the hash switch must be restored");
        assert_eq!(stats.rewritten, 1);
        assert_eq!(stats.skipped, 0);

        let Stmt::Seq(items) = &body.root else {
            unreachable!("test body root is a sequence");
        };
        assert_eq!(
            items.len(),
            2,
            "only selector decl and restored switch stay"
        );
        let Stmt::VarDecl {
            local: selector, ..
        } = &items[0]
        else {
            unreachable!("selector declaration must stay first");
        };
        let Stmt::Switch {
            selector: restored,
            cases,
            default,
        } = &items[1]
        else {
            unreachable!("second switch must stay second");
        };
        assert!(matches!(
            &restored.kind,
            ExprKind::Local(local) if local == selector
        ));
        assert_eq!(cases.len(), 1);
        assert_eq!(
            cases[0].keys,
            vec![SwitchKey::Str(std::sync::Arc::from("a"))]
        );
        assert!(default.is_some());
        assert!(!body
            .vars
            .vars
            .iter()
            .any(|info| info.local.slot == 2 || info.local.slot == 3));
    }

    #[test]
    fn restores_a_collision_chain_and_keeps_key_order() {
        let fixture = Fixture::new();
        let first = case(
            vec![SwitchKey::Int(2112)],
            vec![Stmt::If {
                cond: fixture.equals("BB", 1),
                then_: Box::new(Stmt::Seq(vec![
                    fixture.assign(
                        fixture.intermed,
                        fixture.local(fixture.sentinel, fixture.env.int_ty),
                    ),
                    Stmt::If {
                        cond: fixture.equals("Aa", 2),
                        then_: Box::new(Stmt::Seq(vec![
                            fixture.assign(fixture.intermed, fixture.int(0))
                        ])),
                        else_: None,
                    },
                ])),
                else_: Some(Box::new(Stmt::Seq(vec![
                    fixture.assign(fixture.intermed, fixture.int(1))
                ]))),
            }],
            false,
        );
        let mut body = fixture.body_with(
            vec![first],
            fixture.local(fixture.reload, fixture.env.int_ty),
            vec![case(
                vec![SwitchKey::Int(0), SwitchKey::Int(1)],
                vec![Stmt::Return(Some(fixture.int(1)))],
                false,
            )],
            None,
        );
        let stats = run(&mut body);
        assert!(stats.changed);
        let Stmt::Seq(items) = &body.root else {
            unreachable!();
        };
        let Stmt::Switch { cases, .. } = &items[1] else {
            unreachable!();
        };
        assert_eq!(
            cases[0].keys,
            vec![
                SwitchKey::Str(std::sync::Arc::from("Aa")),
                SwitchKey::Str(std::sync::Arc::from("BB")),
            ]
        );
    }

    #[test]
    fn preserves_source_order_instead_of_sorting_strings() {
        let fixture = Fixture::new();
        let first_cases = vec![
            fixture.simple_first_case(97, "a", 1),
            fixture.simple_first_case(122, "z", 0),
        ];
        let mut body = fixture.body_with(
            first_cases,
            fixture.local(fixture.reload, fixture.env.int_ty),
            vec![case(
                vec![SwitchKey::Int(0), SwitchKey::Int(1)],
                vec![Stmt::Return(Some(fixture.int(1)))],
                false,
            )],
            None,
        );
        let stats = run(&mut body);
        assert!(stats.changed);
        let Stmt::Seq(items) = &body.root else {
            unreachable!();
        };
        let Stmt::Switch { cases, .. } = &items[1] else {
            unreachable!();
        };
        assert_eq!(
            cases[0].keys,
            vec![
                SwitchKey::Str(std::sync::Arc::from("z")),
                SwitchKey::Str(std::sync::Arc::from("a")),
            ]
        );
    }

    #[test]
    fn drops_tableswitch_fill_keys_that_target_default() {
        let fixture = Fixture::new();
        let mut body = fixture.body_with(
            vec![fixture.simple_first_case(97, "a", 0)],
            fixture.local(fixture.reload, fixture.env.int_ty),
            vec![
                case(
                    vec![SwitchKey::Int(0)],
                    vec![Stmt::Return(Some(fixture.int(1)))],
                    false,
                ),
                case(
                    vec![SwitchKey::Int(9)],
                    vec![Stmt::Return(Some(fixture.int(0)))],
                    true,
                ),
            ],
            None,
        );
        let stats = run(&mut body);
        assert!(stats.changed);
        let Stmt::Seq(items) = &body.root else {
            unreachable!();
        };
        let Stmt::Switch { cases, default, .. } = &items[1] else {
            unreachable!();
        };
        assert_eq!(cases.len(), 1);
        assert_eq!(
            cases[0].keys,
            vec![SwitchKey::Str(std::sync::Arc::from("a"))]
        );
        assert!(
            default.is_some(),
            "the default group becomes the default field"
        );
    }

    #[test]
    fn a_missing_mapping_keeps_the_whole_shape_desugared() {
        let fixture = Fixture::new();
        let mut body = fixture.body_with(
            vec![fixture.simple_first_case(97, "a", 0)],
            fixture.local(fixture.reload, fixture.env.int_ty),
            vec![
                case(
                    vec![SwitchKey::Int(0)],
                    vec![Stmt::Return(Some(fixture.int(1)))],
                    false,
                ),
                case(
                    vec![SwitchKey::Int(1)],
                    vec![Stmt::Return(Some(fixture.int(2)))],
                    false,
                ),
            ],
            None,
        );
        let before = body.clone();
        let stats = run(&mut body);
        assert!(!stats.changed);
        assert_eq!(stats.rewritten, 0);
        assert_eq!(stats.skipped, 1);
        assert_eq!(body, before);
    }

    #[test]
    fn a_non_local_second_selector_is_left_desugared() {
        let fixture = Fixture::new();
        let mut body = fixture.body_with(
            vec![fixture.simple_first_case(97, "a", 0)],
            fixture.int(0),
            vec![case(
                vec![SwitchKey::Int(0)],
                vec![Stmt::Return(Some(fixture.int(1)))],
                false,
            )],
            None,
        );
        let before = body.clone();
        let stats = run(&mut body);
        assert!(!stats.changed);
        assert_eq!(stats.skipped, 1);
        assert_eq!(body, before);
    }

    #[test]
    fn default_only_stays_desugared_without_a_diagnostic() {
        let fixture = Fixture::new();
        let body = Body {
            root: Stmt::Seq(vec![
                Stmt::VarDecl {
                    local: fixture.selector,
                    ty: fixture.env.string_ty,
                    init: Some(fixture.local(fixture.param, fixture.env.string_ty)),
                },
                Stmt::VarDecl {
                    local: fixture.sentinel,
                    ty: fixture.env.int_ty,
                    init: Some(fixture.int(-1)),
                },
                Stmt::VarDecl {
                    local: fixture.hash,
                    ty: fixture.env.int_ty,
                    init: Some(fixture.env.hash_code(fixture.selector)),
                },
                Stmt::Switch {
                    selector: fixture.local(fixture.sentinel, fixture.env.int_ty),
                    cases: Vec::new(),
                    default: None,
                },
                Stmt::Return(Some(fixture.int(7))),
            ]),
            types: fixture.env.types.clone(),
            vars: fixture.env.vars.clone(),
        };
        let mut body = body;
        let before = body.clone();
        let stats = run(&mut body);
        assert!(!stats.changed);
        assert_eq!(stats.rewritten, 0);
        assert_eq!(stats.skipped, 0);
        assert_eq!(body, before);
    }

    #[test]
    fn running_twice_is_a_no_op() {
        let fixture = Fixture::new();
        let mut body = fixture.basic();
        let first = run(&mut body);
        assert!(first.changed);
        let once = body.clone();
        let second = run(&mut body);
        assert!(!second.changed);
        assert_eq!(second.rewritten, 0);
        assert_eq!(second.skipped, 0);
        assert_eq!(body, once);
    }
}
