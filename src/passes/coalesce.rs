//! Variable coalescing: one `LocalId` per LVT record (ADR 0002 §12).
//!
//! Versions covered by the same `(slot, start_pc, length)` record become one
//! assignable variable with a single declaration and repeated assignments.
//! The group is merged only when the erased types agree, every read stays
//! inside the record's range, and no version is read before its definition.
//! Any failure leaves the versions independent and records `CoalesceFailed`;
//! `names` then produces `i`, `i_2`, `i_3`.

use std::collections::{BTreeMap, BTreeSet};

use crate::diag::{DiagCode, DiagError, PassStats, Stage};
use crate::ir::body::{Body, Expr, ExprKind, LValue, Stmt};
use crate::ir::table::VarInfo;
use crate::ir::value::LocalId;
use crate::model::TypeRef;

pub(crate) fn run(body: &mut Body) -> (PassStats, Vec<DiagError>) {
    let mut groups: BTreeMap<(u16, (u32, u32)), Vec<VarInfo>> = BTreeMap::new();
    for info in &body.vars.vars {
        if let Some(range) = info.range {
            groups
                .entry((info.local.slot, range))
                .or_default()
                .push(info.clone());
        }
    }

    let mut diags = Vec::new();
    let mut stats = PassStats::default();
    let mut merged = Vec::new();
    for ((_slot, range), versions) in groups {
        if versions.len() < 2 {
            continue;
        }
        let mut sorted = versions;
        sorted.sort_by_key(|info| (info.local.version, info.decl_bci.unwrap_or(u32::MAX)));
        let representative = sorted.first().cloned();
        let Some(representative) = representative else {
            continue;
        };
        let ty = body.types.resolved(representative.ty);
        if sorted.iter().any(|info| body.types.resolved(info.ty) != ty) {
            diags.push(failure(
                representative.local,
                range,
                "versions do not agree on one erased type",
            ));
            continue;
        }
        if let Some((local, bci)) = out_of_range_read(body, &sorted, range) {
            diags.push(failure(
                local,
                range,
                &format!("read at bci {bci} is outside the LVT range"),
            ));
            continue;
        }
        if let Some((local, bci)) = read_before_definition(body, &sorted) {
            diags.push(failure(
                local,
                range,
                &format!("read at bci {bci} precedes its definition"),
            ));
            continue;
        }

        let plan = decl_plan(body, representative.local);
        merge(body, &sorted, &representative, plan, ty);
        merged.push(representative.clone());
        stats.changed = true;
        stats.rewritten = stats
            .rewritten
            .saturating_add(u32::try_from(sorted.len()).unwrap_or(u32::MAX));
    }
    if !diags.is_empty() {
        stats.skipped = u32::try_from(diags.len()).unwrap_or(u32::MAX);
    }
    (stats, diags)
}

fn failure(local: LocalId, range: (u32, u32), message: &str) -> DiagError {
    DiagError::new(
        Stage::Pass,
        DiagCode::CoalesceFailed,
        format!(
            "cannot coalesce x{}.{} across LVT [{}, {}): {message}",
            local.slot, local.version, range.0, range.1
        ),
    )
    .at_bci(range.0)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DeclPlan {
    /// Keep the first declaration where it is; every later one is an assign.
    KeepFirst,
    /// Move a bare declaration to the start of the method body.
    Hoist,
}

fn decl_plan(body: &Body, local: LocalId) -> DeclPlan {
    let Stmt::Seq(stmts) = &body.root else {
        return DeclPlan::Hoist;
    };
    if stmts
        .iter()
        .any(|stmt| matches!(stmt, Stmt::VarDecl { local: declared, .. } if *declared == local))
    {
        DeclPlan::KeepFirst
    } else {
        DeclPlan::Hoist
    }
}

fn merge(
    body: &mut Body,
    versions: &[VarInfo],
    representative: &VarInfo,
    plan: DeclPlan,
    ty: TypeRef,
) {
    let keep = representative.local;
    for info in versions {
        if info.local != keep {
            body.vars
                .vars
                .retain(|candidate| candidate.local != info.local);
        }
    }
    if let Some(info) = body.vars.get_mut(keep) {
        info.range = representative.range;
        // `names` is the only writer of `VarInfo.name` (ADR 0006); coalescing
        // moves identities and ranges, never names.
        let id = info.ty;
        if let Some(var) = body.types.vars.get_mut(id.0 as usize) {
            var.resolved = Some(ty);
        }
    }
    let members: BTreeSet<LocalId> = versions.iter().map(|info| info.local).collect();
    rename_stmt(&mut body.root, keep, &members);
    let mut seen = false;
    fold_decls(&mut body.root, keep, plan, &mut seen);
    let already_declared = body
        .vars
        .get(keep)
        .is_some_and(|info| info.is_param || info.is_this);
    if plan == DeclPlan::Hoist && !already_declared {
        let id = body
            .vars
            .get(keep)
            .map(|info| info.ty)
            .unwrap_or(representative.ty);
        let decl = Stmt::VarDecl {
            local: keep,
            ty: id,
            init: None,
        };
        match &mut body.root {
            Stmt::Seq(stmts) => stmts.insert(0, decl),
            other => {
                let old = std::mem::replace(other, Stmt::Empty);
                *other = Stmt::Seq(vec![decl, old]);
            }
        }
    }
}

fn rename_stmt(stmt: &mut Stmt, keep: LocalId, members: &BTreeSet<LocalId>) {
    match stmt {
        Stmt::LocalClass(_) => {}
        Stmt::Seq(stmts) => {
            for stmt in stmts {
                rename_stmt(stmt, keep, members);
            }
        }
        Stmt::VarDecl { local, init, .. } => {
            if members.contains(local) {
                *local = keep;
            }
            if let Some(init) = init {
                rename_expr(init, keep, members);
            }
        }
        Stmt::Assign {
            target,
            op: _,
            value,
        } => {
            rename_lvalue(target, keep, members);
            rename_expr(value, keep, members);
        }
        Stmt::CtorCall { args, .. } => {
            for arg in args {
                rename_expr(arg, keep, members);
            }
        }
        Stmt::Expr(expr) | Stmt::Return(Some(expr)) | Stmt::Throw(expr) => {
            rename_expr(expr, keep, members)
        }
        Stmt::Assert { cond, detail } => {
            rename_expr(cond, keep, members);
            if let Some(detail) = detail {
                rename_expr(detail, keep, members);
            }
        }
        Stmt::If { cond, then_, else_ } => {
            rename_expr(cond, keep, members);
            rename_stmt(then_, keep, members);
            if let Some(else_) = else_ {
                rename_stmt(else_, keep, members);
            }
        }
        Stmt::Switch {
            selector,
            cases,
            default,
        } => {
            rename_expr(selector, keep, members);
            for case in cases {
                for stmt in &mut case.body {
                    rename_stmt(stmt, keep, members);
                }
            }
            if let Some(default) = default {
                rename_stmt(default, keep, members);
            }
        }
        Stmt::While { cond, body } => {
            rename_expr(cond, keep, members);
            rename_stmt(body, keep, members);
        }
        Stmt::DoWhile { body, cond } => {
            rename_stmt(body, keep, members);
            rename_expr(cond, keep, members);
        }
        Stmt::For {
            init,
            cond,
            update,
            body,
        } => {
            for stmt in init.iter_mut().chain(update.iter_mut()) {
                rename_stmt(stmt, keep, members);
            }
            if let Some(cond) = cond {
                rename_expr(cond, keep, members);
            }
            rename_stmt(body, keep, members);
        }
        Stmt::ForEach {
            local,
            iterable,
            body,
            ..
        } => {
            if members.contains(local) {
                *local = keep;
            }
            rename_expr(iterable, keep, members);
            rename_stmt(body, keep, members);
        }
        Stmt::Try {
            resources,
            body,
            catches,
            finally_,
        } => {
            for resource in resources {
                if members.contains(&resource.local) {
                    resource.local = keep;
                }
                rename_expr(&mut resource.init, keep, members);
            }
            rename_stmt(body, keep, members);
            for clause in catches {
                if members.contains(&clause.param) {
                    clause.param = keep;
                }
                rename_stmt(&mut clause.body, keep, members);
            }
            if let Some(finally_) = finally_ {
                rename_stmt(finally_, keep, members);
            }
        }
        Stmt::Labeled { body, .. } => rename_stmt(body, keep, members),
        Stmt::Break(_) | Stmt::Continue(_) => {}
        Stmt::MonitorEnter(expr) | Stmt::MonitorExit(expr) => rename_expr(expr, keep, members),
        Stmt::Synchronized { lock, body } => {
            rename_expr(lock, keep, members);
            rename_stmt(body, keep, members);
        }
        Stmt::Return(None) | Stmt::Empty => {}
    }
}

/// Keep the first declaration for `KeepFirst`; every other declaration of
/// the same local becomes an assignment (`Hoist` turns all of them into
/// assignments and the caller adds one bare declaration at the method root).
fn fold_decls(stmt: &mut Stmt, keep: LocalId, plan: DeclPlan, seen: &mut bool) {
    match stmt {
        Stmt::LocalClass(_) => {}
        Stmt::Seq(stmts) => {
            for stmt in stmts {
                fold_decls(stmt, keep, plan, seen);
            }
        }
        Stmt::VarDecl { local, init, .. } if *local == keep => {
            if plan == DeclPlan::KeepFirst && !*seen {
                *seen = true;
                return;
            }
            *seen = true;
            match init.take() {
                Some(value) => {
                    *stmt = Stmt::Assign {
                        target: LValue::Local(keep),
                        op: None,
                        value,
                    };
                }
                None => *stmt = Stmt::Empty,
            }
        }
        Stmt::VarDecl { .. }
        | Stmt::Assign { .. }
        | Stmt::CtorCall { .. }
        | Stmt::Expr(_)
        | Stmt::Return(_)
        | Stmt::Throw(_)
        | Stmt::Assert { .. }
        | Stmt::MonitorEnter(_)
        | Stmt::MonitorExit(_)
        | Stmt::Empty => {}
        Stmt::Synchronized { body, .. } => fold_decls(body, keep, plan, seen),
        Stmt::If { then_, else_, .. } => {
            fold_decls(then_, keep, plan, seen);
            if let Some(else_) = else_ {
                fold_decls(else_, keep, plan, seen);
            }
        }
        Stmt::Switch { cases, default, .. } => {
            for case in cases {
                for stmt in &mut case.body {
                    fold_decls(stmt, keep, plan, seen);
                }
            }
            if let Some(default) = default {
                fold_decls(default, keep, plan, seen);
            }
        }
        Stmt::While { body, .. } | Stmt::DoWhile { body, .. } | Stmt::Labeled { body, .. } => {
            fold_decls(body, keep, plan, seen)
        }
        Stmt::For {
            init, update, body, ..
        } => {
            for stmt in init.iter_mut().chain(update.iter_mut()) {
                fold_decls(stmt, keep, plan, seen);
            }
            fold_decls(body, keep, plan, seen);
        }
        Stmt::ForEach { body, .. } => fold_decls(body, keep, plan, seen),
        Stmt::Try {
            body,
            catches,
            finally_,
            ..
        } => {
            fold_decls(body, keep, plan, seen);
            for clause in catches {
                fold_decls(&mut clause.body, keep, plan, seen);
            }
            if let Some(finally_) = finally_ {
                fold_decls(finally_, keep, plan, seen);
            }
        }
        Stmt::Break(_) | Stmt::Continue(_) => {}
    }
}

fn rename_lvalue(target: &mut LValue, keep: LocalId, members: &BTreeSet<LocalId>) {
    match target {
        LValue::Local(local) => {
            if members.contains(local) {
                *local = keep;
            }
        }
        LValue::Field { target, .. } => {
            if let Some(target) = target {
                rename_expr(target, keep, members);
            }
        }
        LValue::Array { array, index } => {
            rename_expr(array, keep, members);
            rename_expr(index, keep, members);
        }
    }
}

fn rename_expr(expr: &mut Expr, keep: LocalId, members: &BTreeSet<LocalId>) {
    match &mut expr.kind {
        ExprKind::NewAnon { .. } | ExprKind::Capture { .. } => {}
        ExprKind::Const(_) | ExprKind::OuterThis { .. } => {}
        ExprKind::Local(local) => {
            if members.contains(local) {
                *local = keep;
            }
        }
        ExprKind::FieldGet { target, .. } => {
            if let Some(target) = target {
                rename_expr(target, keep, members);
            }
        }
        ExprKind::ArrayLoad { array, index } => {
            rename_expr(array, keep, members);
            rename_expr(index, keep, members);
        }
        ExprKind::Invoke { args, .. } => {
            for arg in args {
                rename_expr(arg, keep, members);
            }
        }
        ExprKind::New(_) => {}
        ExprKind::NewArray { dims, .. } | ExprKind::ArrayInit { values: dims, .. } => {
            for dim in dims {
                rename_expr(dim, keep, members);
            }
        }
        ExprKind::Cast { value, .. } => rename_expr(value, keep, members),
        ExprKind::BinOp { lhs, rhs, .. } => {
            rename_expr(lhs, keep, members);
            rename_expr(rhs, keep, members);
        }
        ExprKind::UnOp { value, .. } => rename_expr(value, keep, members),
        ExprKind::InstanceOf { value, .. } => rename_expr(value, keep, members),
        ExprKind::Length(value) => rename_expr(value, keep, members),
        ExprKind::Ternary { cond, then_, else_ } => {
            rename_expr(cond, keep, members);
            rename_expr(then_, keep, members);
            rename_expr(else_, keep, members);
        }
        // Captures live in this body's space and are renamed with it; the
        // nested lambda body is finished IR-B and is never revisited.
        ExprKind::Lambda { captures, .. } => {
            for capture in captures {
                rename_expr(capture, keep, members);
            }
        }
        ExprKind::MethodRef { receiver, .. } => {
            if let Some(receiver) = receiver {
                rename_expr(receiver, keep, members);
            }
        }
    }
}

fn out_of_range_read(
    body: &Body,
    versions: &[VarInfo],
    range: (u32, u32),
) -> Option<(LocalId, u32)> {
    let members: Vec<LocalId> = versions.iter().map(|info| info.local).collect();
    let mut found = None;
    visit_reads(&body.root, &mut |local, bci| {
        if found.is_none() && members.contains(&local) && (bci < range.0 || bci >= range.1) {
            found = Some((local, bci));
        }
    });
    found
}

fn read_before_definition(body: &Body, versions: &[VarInfo]) -> Option<(LocalId, u32)> {
    let defs: BTreeMap<LocalId, u32> = versions
        .iter()
        .filter_map(|info| info.decl_bci.map(|bci| (info.local, bci)))
        .collect();
    let mut found = None;
    visit_reads(&body.root, &mut |local, bci| {
        if found.is_some() {
            return;
        }
        if let Some(def) = defs.get(&local) {
            if bci < *def {
                found = Some((local, bci));
            }
        }
    });
    found
}

fn visit_reads(stmt: &Stmt, visit: &mut impl FnMut(LocalId, u32)) {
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
        Stmt::Assign {
            target,
            op: _,
            value,
        } => {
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

fn visit_lvalue_reads(target: &LValue, visit: &mut impl FnMut(LocalId, u32)) {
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

fn visit_expr_reads(expr: &Expr, visit: &mut impl FnMut(LocalId, u32)) {
    match &expr.kind {
        ExprKind::NewAnon { .. } | ExprKind::Capture { .. } => {}
        ExprKind::Const(_) | ExprKind::OuterThis { .. } => {}
        ExprKind::Local(local) => visit(*local, expr.bci),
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
        ExprKind::New(_) => {}
        ExprKind::NewArray { dims, .. } | ExprKind::ArrayInit { values: dims, .. } => {
            for dim in dims {
                visit_expr_reads(dim, visit);
            }
        }
        ExprKind::Cast { value, .. } => visit_expr_reads(value, visit),
        ExprKind::BinOp { lhs, rhs, .. } => {
            visit_expr_reads(lhs, visit);
            visit_expr_reads(rhs, visit);
        }
        ExprKind::UnOp { value, .. } => visit_expr_reads(value, visit),
        ExprKind::InstanceOf { value, .. } => visit_expr_reads(value, visit),
        ExprKind::Length(value) => visit_expr_reads(value, visit),
        ExprKind::Ternary { cond, then_, else_ } => {
            visit_expr_reads(cond, visit);
            visit_expr_reads(then_, visit);
            visit_expr_reads(else_, visit);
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
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::ir::body::Expr;
    use crate::ir::table::{TypeTable, TypeVarId, VarTable};
    use crate::model::{ClassRef, Constant};

    fn int() -> TypeRef {
        TypeRef::int()
    }

    fn var(version: u16, name: &str, range: Option<(u32, u32)>, decl: u32) -> VarInfo {
        VarInfo {
            local: LocalId::new(1, version),
            name: Some(Arc::from(name)),
            ty: TypeVarId(0),
            decl_bci: Some(decl),
            range,
            is_param: false,
            is_this: false,
            synthetic: false,
        }
    }

    fn body(versions: &[VarInfo], init_second: Expr, tail: Option<Stmt>) -> Body {
        let mut types = TypeTable::default();
        let mut vars = VarTable::default();
        for version in versions {
            let id = types.add_resolved(int());
            let mut info = version.clone();
            info.ty = id;
            vars.insert(info);
        }
        let first_ty = vars
            .vars
            .first()
            .map(|info| info.ty)
            .unwrap_or(TypeVarId(0));
        let second_ty = vars.vars.get(1).map(|info| info.ty).unwrap_or(first_ty);
        let mut stmts = vec![
            Stmt::VarDecl {
                local: LocalId::new(1, 0),
                ty: first_ty,
                init: Some(Expr::new(ExprKind::Const(Constant::Int(1)), first_ty, 1)),
            },
            Stmt::VarDecl {
                local: LocalId::new(1, 1),
                ty: second_ty,
                init: Some(init_second),
            },
            Stmt::Return(Some(Expr::new(
                ExprKind::Local(LocalId::new(1, 1)),
                second_ty,
                3,
            ))),
        ];
        if let Some(tail) = tail {
            stmts.push(tail);
        }
        Body {
            root: Stmt::Seq(stmts),
            types,
            vars,
        }
    }

    #[test]
    fn one_lvt_record_becomes_one_declaration_and_assignments() {
        let versions = vec![var(0, "r", Some((0, 10)), 1), var(1, "r", Some((0, 10)), 2)];
        let second_ty = versions[1].ty;
        let mut body = body(
            &versions,
            Expr::new(ExprKind::Const(Constant::Int(2)), second_ty, 2),
            None,
        );
        let (stats, diags) = run(&mut body);
        assert!(diags.is_empty());
        assert!(stats.changed);
        assert_eq!(body.vars.vars.len(), 1);
        match &body.root {
            Stmt::Seq(stmts) => {
                assert!(matches!(
                    stmts.first(),
                    Some(Stmt::VarDecl { local, .. }) if *local == LocalId::new(1, 0)
                ));
                assert!(stmts
                    .iter()
                    .any(|stmt| matches!(stmt, Stmt::Assign { target: LValue::Local(local), .. } if *local == LocalId::new(1, 0))));
            }
            other => panic!("unexpected root {other:?}"),
        }
    }

    #[test]
    fn a_read_outside_the_lvt_range_keeps_versions_separate() {
        let versions = vec![var(0, "r", Some((0, 10)), 1), var(1, "r", Some((0, 10)), 2)];
        let second_ty = versions[1].ty;
        let late = Stmt::Expr(Expr::new(
            ExprKind::Local(LocalId::new(1, 0)),
            second_ty,
            20,
        ));
        let mut body = body(
            &versions,
            Expr::new(ExprKind::Const(Constant::Int(2)), second_ty, 2),
            Some(late),
        );
        let (_, diags) = run(&mut body);
        assert_eq!(body.vars.vars.len(), 2);
        assert!(diags
            .iter()
            .any(|diag| diag.code == DiagCode::CoalesceFailed));
    }

    #[test]
    fn versions_with_different_types_are_not_merged() {
        let mut versions = vec![var(0, "r", Some((0, 10)), 1), var(1, "r", Some((0, 10)), 2)];
        let mut body = body(
            &versions,
            Expr::new(ExprKind::Const(Constant::Int(2)), versions[1].ty, 2),
            None,
        );
        if let Some(info) = body.vars.vars.get_mut(1) {
            let id = body
                .types
                .add_resolved(TypeRef::Class(ClassRef::new("java/lang/String")));
            info.ty = id;
        }
        versions.clear();
        let (_, diags) = run(&mut body);
        assert_eq!(body.vars.vars.len(), 2);
        assert!(diags
            .iter()
            .any(|diag| diag.code == DiagCode::CoalesceFailed));
    }
}
