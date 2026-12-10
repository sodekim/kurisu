//! The only pass that writes `VarTable.name` (ADR 0006).

use std::collections::BTreeMap;
use std::collections::BTreeSet;

use crate::diag::PassStats;
use crate::ir::body::{Body, Expr, ExprKind, LValue, Stmt};
use crate::ir::table::VarInfo;
use crate::ir::value::LocalId;
use crate::model::{ClassRef, Ctx, TypeRef};

pub(crate) fn run(body: &mut Body, _ctx: &dyn Ctx) -> PassStats {
    let type_names = collect_type_names(body);
    let order = var_order(&body.vars.vars);
    let param_index = param_indices(&body.vars.vars);

    let mut candidate: BTreeMap<LocalId, (String, bool)> = BTreeMap::new();
    let mut synthetic_index = 0u32;
    let mut local_index = 0u32;
    for (position, info) in order.iter().enumerate() {
        let (base, is_real) = if info.is_this {
            ("this".to_string(), true)
        } else if let Some(name) = &info.name {
            if valid_name(name) {
                (name.to_string(), true)
            } else {
                fallback(info, &param_index, &mut local_index, &mut synthetic_index)
            }
        } else {
            fallback(info, &param_index, &mut local_index, &mut synthetic_index)
        };
        candidate.insert(info.local, (base, is_real));
        let _ = position;
    }

    // Real names reserve their spelling first; later holders get `_2`, `_3`.
    let mut owner: BTreeMap<String, LocalId> = BTreeMap::new();
    for info in &order {
        if let Some((base, true)) = candidate.get(&info.local) {
            owner.entry(base.clone()).or_insert(info.local);
        }
    }

    let mut used: BTreeSet<String> = owner.keys().cloned().collect();
    for info in &order {
        let (base, is_real) = candidate
            .get(&info.local)
            .cloned()
            .unwrap_or_else(|| ("v0".to_string(), false));
        let keep = is_real && owner.get(&base) == Some(&info.local) && !type_names.contains(&base);
        let name = if keep {
            base
        } else {
            unique_name(&base, &used, &type_names)
        };
        used.insert(name.clone());
        if let Some(target) = body.vars.get_mut(info.local) {
            target.name = Some(name.into());
        }
    }

    let changed = body
        .vars
        .vars
        .iter()
        .any(|info| info.name.as_deref().is_some_and(|name| !name.is_empty()));
    PassStats {
        changed,
        rewritten: body.vars.vars.len() as u32,
        ..PassStats::default()
    }
}

fn fallback(
    info: &VarInfo,
    param_index: &BTreeMap<u16, usize>,
    local_index: &mut u32,
    synthetic_index: &mut u32,
) -> (String, bool) {
    if info.is_param {
        let index = param_index.get(&info.local.slot).copied().unwrap_or(0);
        return (format!("p{index}"), false);
    }
    if info.synthetic {
        let index = *synthetic_index;
        *synthetic_index = synthetic_index.saturating_add(1);
        return (format!("t{index}"), false);
    }
    let index = *local_index;
    *local_index = local_index.saturating_add(1);
    (format!("v{index}"), false)
}

fn unique_name(base: &str, used: &BTreeSet<String>, type_names: &BTreeSet<String>) -> String {
    let mut candidate = base.to_string();
    let mut suffix = 2u32;
    while used.contains(&candidate) || type_names.contains(&candidate) {
        candidate = format!("{base}_{suffix}");
        suffix = suffix.saturating_add(1);
        if suffix > 10_000 {
            break;
        }
    }
    if valid_name(&candidate) {
        candidate
    } else {
        format!("v{suffix}")
    }
}

fn var_order(vars: &[VarInfo]) -> Vec<VarInfo> {
    let mut order: Vec<VarInfo> = vars.to_vec();
    order.sort_by_key(|info| {
        (
            info.range
                .map(|range| range.0)
                .or(info.decl_bci)
                .unwrap_or(0),
            info.local.slot,
            info.local.version,
        )
    });
    order
}

fn param_indices(vars: &[VarInfo]) -> BTreeMap<u16, usize> {
    let mut params: Vec<VarInfo> = vars.iter().filter(|info| info.is_param).cloned().collect();
    params.sort_by_key(|info| info.local.slot);
    params
        .into_iter()
        .enumerate()
        .map(|(index, info)| (info.local.slot, index))
        .collect()
}

fn collect_type_names(body: &Body) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for var in &body.types.vars {
        for ty in [&var.lower, &var.upper] {
            add_type_names(ty, &mut names);
        }
        if let Some(resolved) = &var.resolved {
            add_type_names(resolved, &mut names);
        }
    }
    walk_stmt(&body.root, &mut names);
    names
}

fn add_type_names(ty: &TypeRef, names: &mut BTreeSet<String>) {
    match ty {
        TypeRef::Class(class) => add_class_names(class, names),
        TypeRef::Array(element, _) => add_type_names(element, names),
        TypeRef::Primitive(_) | TypeRef::Unknown => {}
    }
}

fn add_class_names(class: &ClassRef, names: &mut BTreeSet<String>) {
    let source = class.source_name();
    for segment in source.split('.') {
        if !segment.is_empty() {
            names.insert(segment.to_string());
        }
    }
}

fn walk_stmt(stmt: &Stmt, names: &mut BTreeSet<String>) {
    match stmt {
        Stmt::Seq(stmts) => {
            for stmt in stmts {
                walk_stmt(stmt, names);
            }
        }
        Stmt::VarDecl { init, .. } => {
            if let Some(init) = init {
                walk_expr(init, names);
            }
        }
        Stmt::Assign { target, value } => {
            walk_lvalue(target, names);
            walk_expr(value, names);
        }
        Stmt::CtorCall { args, .. } => {
            for arg in args {
                walk_expr(arg, names);
            }
        }
        Stmt::Expr(expr) | Stmt::Return(Some(expr)) | Stmt::Throw(expr) => walk_expr(expr, names),
        Stmt::If { cond, then_, else_ } => {
            walk_expr(cond, names);
            walk_stmt(then_, names);
            if let Some(else_) = else_ {
                walk_stmt(else_, names);
            }
        }
        Stmt::While {
            cond,
            body: loop_body,
        } => {
            walk_expr(cond, names);
            walk_stmt(loop_body, names);
        }
        Stmt::DoWhile {
            body: loop_body,
            cond,
        } => {
            walk_stmt(loop_body, names);
            walk_expr(cond, names);
        }
        Stmt::For {
            init,
            cond,
            update,
            body: loop_body,
        } => {
            for stmt in init.iter().chain(update.iter()) {
                walk_stmt(stmt, names);
            }
            if let Some(cond) = cond {
                walk_expr(cond, names);
            }
            walk_stmt(loop_body, names);
        }
        Stmt::ForEach {
            iterable,
            body: loop_body,
            ..
        } => {
            walk_expr(iterable, names);
            walk_stmt(loop_body, names);
        }
        Stmt::Labeled { body: labeled, .. } => walk_stmt(labeled, names),
        Stmt::Break(_) | Stmt::Continue(_) => {}
        Stmt::MonitorEnter(expr) | Stmt::MonitorExit(expr) => walk_expr(expr, names),
        Stmt::Return(None) | Stmt::Empty => {}
    }
}

fn walk_lvalue(target: &LValue, names: &mut BTreeSet<String>) {
    match target {
        LValue::Local(_) => {}
        LValue::Field { target, owner, .. } => {
            add_class_names(owner, names);
            if let Some(target) = target {
                walk_expr(target, names);
            }
        }
        LValue::Array { array, index } => {
            walk_expr(array, names);
            walk_expr(index, names);
        }
    }
}

fn walk_expr(expr: &Expr, names: &mut BTreeSet<String>) {
    match &expr.kind {
        ExprKind::Const(_) | ExprKind::Local(_) => {}
        ExprKind::FieldGet { target, owner, .. } => {
            add_class_names(owner, names);
            if let Some(target) = target {
                walk_expr(target, names);
            }
        }
        ExprKind::ArrayLoad { array, index } => {
            walk_expr(array, names);
            walk_expr(index, names);
        }
        ExprKind::Invoke { owner, args, .. } => {
            add_class_names(owner, names);
            for arg in args {
                walk_expr(arg, names);
            }
        }
        ExprKind::New(class) => add_class_names(class, names),
        ExprKind::NewArray { elem, dims } => {
            add_type_names(elem, names);
            for dim in dims {
                walk_expr(dim, names);
            }
        }
        ExprKind::Cast { value, to } => {
            add_type_names(to, names);
            walk_expr(value, names);
        }
        ExprKind::BinOp { lhs, rhs, .. } => {
            walk_expr(lhs, names);
            walk_expr(rhs, names);
        }
        ExprKind::UnOp { value, .. } => walk_expr(value, names),
        ExprKind::InstanceOf { value, ty } => {
            add_type_names(ty, names);
            walk_expr(value, names);
        }
        ExprKind::Length(value) => walk_expr(value, names),
        ExprKind::Ternary { cond, then_, else_ } => {
            walk_expr(cond, names);
            walk_expr(then_, names);
            walk_expr(else_, names);
        }
    }
}

fn valid_name(name: &str) -> bool {
    if name.is_empty() || name == "_" || is_keyword(name) {
        return false;
    }
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_alphabetic() || first == '_' || first == '$') {
        return false;
    }
    chars.all(|ch| ch.is_alphanumeric() || ch == '_' || ch == '$')
}

fn is_keyword(name: &str) -> bool {
    matches!(
        name,
        "abstract"
            | "assert"
            | "boolean"
            | "break"
            | "byte"
            | "case"
            | "catch"
            | "char"
            | "class"
            | "const"
            | "continue"
            | "default"
            | "do"
            | "double"
            | "else"
            | "enum"
            | "extends"
            | "final"
            | "finally"
            | "float"
            | "for"
            | "goto"
            | "if"
            | "implements"
            | "import"
            | "instanceof"
            | "int"
            | "interface"
            | "long"
            | "native"
            | "new"
            | "package"
            | "private"
            | "protected"
            | "public"
            | "return"
            | "short"
            | "static"
            | "strictfp"
            | "super"
            | "switch"
            | "synchronized"
            | "this"
            | "throw"
            | "throws"
            | "transient"
            | "try"
            | "void"
            | "volatile"
            | "while"
            | "true"
            | "false"
            | "null"
    )
}
