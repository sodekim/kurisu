//! The only pass that writes `VarTable.name` (ADR 0006).
//!
//! Priority: `this` > LVT/LVTT name > `p<i>` > `v<seq>` > `t<k>`. Names are
//! unique per method, real names are reserved before positional ones, a clash
//! gets `_2`, `_3`, ..., synthetic names skip their numbering instead of
//! taking a suffix, invalid names degrade to position names, and no variable
//! may shadow a type simple name printed in this method.

use std::collections::BTreeMap;
use std::collections::BTreeSet;

use crate::diag::PassStats;
use crate::ir::body::{Body, Expr, ExprKind, LValue, Stmt};
use crate::ir::value::LocalId;
use crate::model::{ClassRef, Ctx, TypeRef};

pub(crate) fn run(body: &mut Body, _ctx: &dyn Ctx) -> PassStats {
    let (type_names, nested_names) = collect_names(body);
    let order = source_order(&body.vars.vars);
    let param_index = param_indices(&body.vars.vars);

    // A base is "real" when the LVT spelling is a legal Java identifier that
    // is not a type name. Shadowing names still reserve their spelling so a
    // real `String_2` keeps its name and the shadowed one lands on `String_3`.
    let mut real_base: BTreeMap<LocalId, String> = BTreeMap::new();
    let mut owner: BTreeMap<String, LocalId> = BTreeMap::new();
    for info in &order {
        if info.is_this {
            real_base.insert(info.local, "this".to_string());
            continue;
        }
        let Some(name) = info.name.as_deref() else {
            continue;
        };
        if valid_name(name) {
            real_base.insert(info.local, name.to_string());
            owner.entry(name.to_string()).or_insert(info.local);
        }
    }

    let mut used: BTreeSet<String> = owner.keys().cloned().collect();
    used.insert("this".to_string());

    // Positional numbering is independent of the loop order above.
    let mut param_cursor: BTreeMap<LocalId, usize> = BTreeMap::new();
    for info in &order {
        if info.is_param {
            let index = param_index.get(&info.local.slot).copied().unwrap_or(0);
            param_cursor.insert(info.local, index);
        }
    }
    let mut synthetic_cursor = 0u32;
    let v_index = value_indices(&body.vars.vars);

    for info in &order {
        let name = if info.is_this {
            "this".to_string()
        } else if let Some(base) = real_base.get(&info.local) {
            let keep = owner.get(base) == Some(&info.local) && !type_names.contains(base);
            if keep {
                base.clone()
            } else {
                unique(base, &used, &type_names)
            }
        } else if info.is_param {
            let base = format!("p{}", param_cursor.get(&info.local).copied().unwrap_or(0));
            positional(&base, &used, &type_names, &mut None)
        } else if info.synthetic {
            let mut reserved = used.clone();
            reserved.extend(nested_names.iter().cloned());
            positional(
                "t",
                &reserved,
                &type_names,
                &mut Some(&mut synthetic_cursor),
            )
        } else {
            let base = format!("v{}", v_index.get(&info.local).copied().unwrap_or(0));
            positional(&base, &used, &type_names, &mut None)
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

/// Assign a positional name. `t` uses `cursor` to skip taken numbers without
/// a suffix; the other prefixes keep their exact spelling and are renamed with
/// a suffix only if a real name already took it.
fn positional(
    base: &str,
    used: &BTreeSet<String>,
    type_names: &BTreeSet<String>,
    cursor: &mut Option<&mut u32>,
) -> String {
    match cursor {
        Some(cursor) => loop {
            let candidate = format!("{base}{}", **cursor);
            let next = (**cursor).saturating_add(1);
            **cursor = next;
            if !used.contains(&candidate)
                && !type_names.contains(&candidate)
                && valid_name(&candidate)
            {
                return candidate;
            }
        },
        None => unique(base, used, type_names),
    }
}

fn unique(base: &str, used: &BTreeSet<String>, type_names: &BTreeSet<String>) -> String {
    let mut candidate = base.to_string();
    let mut suffix = 2u32;
    while used.contains(&candidate) || type_names.contains(&candidate) || !valid_name(&candidate) {
        candidate = format!("{base}_{suffix}");
        suffix = suffix.saturating_add(1);
        if suffix > 10_000 {
            break;
        }
    }
    if valid_name(&candidate) {
        candidate
    } else {
        let mut index = 0u32;
        loop {
            let fallback = format!("v{index}");
            if !used.contains(&fallback) && !type_names.contains(&fallback) {
                return fallback;
            }
            index = index.saturating_add(1);
        }
    }
}

/// Real names keep source order: `(start_pc | decl_bci, slot, version)`.
fn source_order(vars: &[crate::ir::table::VarInfo]) -> Vec<crate::ir::table::VarInfo> {
    let mut order: Vec<crate::ir::table::VarInfo> = vars.to_vec();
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

/// `v<seq>` numbering: non-parameter, non-synthetic locals, ordered by
/// `(slot, version)` and numbered from 0.
fn value_indices(vars: &[crate::ir::table::VarInfo]) -> BTreeMap<LocalId, u32> {
    let mut locals: Vec<&crate::ir::table::VarInfo> = vars
        .iter()
        .filter(|info| !info.is_param && !info.is_this && !info.synthetic)
        .collect();
    locals.sort_by_key(|info| (info.local.slot, info.local.version));
    locals
        .into_iter()
        .enumerate()
        .map(|(index, info)| (info.local, u32::try_from(index).unwrap_or(u32::MAX)))
        .collect()
}

fn param_indices(vars: &[crate::ir::table::VarInfo]) -> BTreeMap<u16, usize> {
    let mut params: Vec<&crate::ir::table::VarInfo> =
        vars.iter().filter(|info| info.is_param).collect();
    params.sort_by_key(|info| info.local.slot);
    params
        .into_iter()
        .enumerate()
        .map(|(index, info)| (info.local.slot, index))
        .collect()
}

fn collect_names(body: &Body) -> (BTreeSet<String>, BTreeSet<String>) {
    let mut names = BTreeSet::new();
    let mut nested = BTreeSet::new();
    for var in &body.types.vars {
        for ty in [&var.lower, &var.upper] {
            add_type_names(ty, &mut names);
        }
        if let Some(resolved) = &var.resolved {
            add_type_names(resolved, &mut names);
        }
        if let Some(raw) = &var.signature {
            if let Ok(sig) = crate::model::signature::parse_field(raw.as_str()) {
                add_signature_names(&sig, &mut names);
            }
        }
    }
    walk_stmt(&body.root, &mut names, &mut nested);
    (names, nested)
}

fn add_type_names(ty: &TypeRef, names: &mut BTreeSet<String>) {
    match ty {
        TypeRef::Class(class) => add_class_names(class, names),
        TypeRef::Array(element, _) => add_type_names(element, names),
        TypeRef::Intersection(parts) => {
            for part in parts {
                add_type_names(part, names);
            }
        }
        TypeRef::Primitive(_) | TypeRef::Unknown => {}
    }
}

fn add_signature_names(ty: &crate::model::signature::TypeSig, names: &mut BTreeSet<String>) {
    use crate::model::signature::{ClassSigType, TypeArg, TypeSig};
    match ty {
        TypeSig::Class(class) => {
            add_signature_class(class, names);
        }
        TypeSig::Array(elem) => add_signature_names(elem, names),
        TypeSig::Primitive(_) | TypeSig::Var(_) => {}
    }

    fn add_signature_class(class: &ClassSigType, names: &mut BTreeSet<String>) {
        let source = class.binary_for_names();
        for segment in source.split('.') {
            if !segment.is_empty() {
                names.insert(segment.to_string());
            }
        }
        for arg in &class.args {
            match arg {
                TypeArg::Exact(ty) | TypeArg::Extends(ty) | TypeArg::Super(ty) => {
                    add_signature_names(ty, names);
                }
                TypeArg::Any => {}
            }
        }
        for segment in &class.segments {
            for arg in &segment.args {
                match arg {
                    TypeArg::Exact(ty) | TypeArg::Extends(ty) | TypeArg::Super(ty) => {
                        add_signature_names(ty, names);
                    }
                    TypeArg::Any => {}
                }
            }
        }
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

fn walk_stmt(stmt: &Stmt, names: &mut BTreeSet<String>, nested: &mut BTreeSet<String>) {
    match stmt {
        Stmt::LocalClass(_) => {}
        Stmt::Seq(stmts) => {
            for stmt in stmts {
                walk_stmt(stmt, names, nested);
            }
        }
        Stmt::VarDecl { init, .. } => {
            if let Some(init) = init {
                walk_expr(init, names, nested);
            }
        }
        Stmt::Assign {
            target,
            op: _,
            value,
        } => {
            walk_lvalue(target, names, nested);
            walk_expr(value, names, nested);
        }
        Stmt::CtorCall { args, .. } => {
            for arg in args {
                walk_expr(arg, names, nested);
            }
        }
        Stmt::Expr(expr) | Stmt::Return(Some(expr)) | Stmt::Throw(expr) => {
            walk_expr(expr, names, nested)
        }
        Stmt::Assert { cond, detail } => {
            walk_expr(cond, names, nested);
            if let Some(detail) = detail {
                walk_expr(detail, names, nested);
            }
        }
        Stmt::If { cond, then_, else_ } => {
            walk_expr(cond, names, nested);
            walk_stmt(then_, names, nested);
            if let Some(else_) = else_ {
                walk_stmt(else_, names, nested);
            }
        }
        Stmt::Switch {
            selector,
            cases,
            default,
        } => {
            walk_expr(selector, names, nested);
            for case in cases {
                for stmt in &case.body {
                    walk_stmt(stmt, names, nested);
                }
            }
            if let Some(default) = default {
                walk_stmt(default, names, nested);
            }
        }
        Stmt::While {
            cond,
            body: loop_body,
        } => {
            walk_expr(cond, names, nested);
            walk_stmt(loop_body, names, nested);
        }
        Stmt::DoWhile {
            body: loop_body,
            cond,
        } => {
            walk_stmt(loop_body, names, nested);
            walk_expr(cond, names, nested);
        }
        Stmt::For {
            init,
            cond,
            update,
            body: loop_body,
        } => {
            for stmt in init.iter().chain(update.iter()) {
                walk_stmt(stmt, names, nested);
            }
            if let Some(cond) = cond {
                walk_expr(cond, names, nested);
            }
            walk_stmt(loop_body, names, nested);
        }
        Stmt::ForEach {
            iterable,
            body: loop_body,
            ..
        } => {
            walk_expr(iterable, names, nested);
            walk_stmt(loop_body, names, nested);
        }
        Stmt::Try {
            resources,
            body,
            catches,
            finally_,
        } => {
            for resource in resources {
                walk_expr(&resource.init, names, nested);
            }
            walk_stmt(body, names, nested);
            for clause in catches {
                walk_stmt(&clause.body, names, nested);
            }
            if let Some(finally_) = finally_ {
                walk_stmt(finally_, names, nested);
            }
        }
        Stmt::Labeled { body: labeled, .. } => walk_stmt(labeled, names, nested),
        Stmt::Break(_) | Stmt::Continue(_) => {}
        Stmt::MonitorEnter(expr) | Stmt::MonitorExit(expr) => walk_expr(expr, names, nested),
        Stmt::Synchronized { lock, body } => {
            walk_expr(lock, names, nested);
            walk_stmt(body, names, nested);
        }
        Stmt::Return(None) | Stmt::Empty => {}
    }
}

fn walk_lvalue(target: &LValue, names: &mut BTreeSet<String>, nested: &mut BTreeSet<String>) {
    match target {
        LValue::Local(_) => {}
        LValue::Field {
            target,
            owner,
            desc,
            ..
        } => {
            add_class_names(owner, names);
            add_type_names(desc, names);
            if let Some(target) = target {
                walk_expr(target, names, nested);
            }
        }
        LValue::Array { array, index } => {
            walk_expr(array, names, nested);
            walk_expr(index, names, nested);
        }
    }
}

fn walk_expr(expr: &Expr, names: &mut BTreeSet<String>, nested: &mut BTreeSet<String>) {
    match &expr.kind {
        ExprKind::NewAnon { .. } | ExprKind::Capture { .. } => {}
        ExprKind::Const(_) | ExprKind::Local(_) | ExprKind::OuterThis { .. } => {}
        ExprKind::FieldGet {
            target,
            owner,
            desc,
            ..
        } => {
            add_class_names(owner, names);
            add_type_names(desc, names);
            if let Some(target) = target {
                walk_expr(target, names, nested);
            }
        }
        ExprKind::ArrayLoad { array, index } => {
            walk_expr(array, names, nested);
            walk_expr(index, names, nested);
        }
        ExprKind::Invoke { owner, args, .. } => {
            add_class_names(owner, names);
            for arg in args {
                walk_expr(arg, names, nested);
            }
        }
        ExprKind::New(class) => add_class_names(class, names),
        ExprKind::NewArray { elem, dims } => {
            add_type_names(elem, names);
            for dim in dims {
                walk_expr(dim, names, nested);
            }
        }
        ExprKind::ArrayInit { elem, values } => {
            add_type_names(elem, names);
            for value in values {
                walk_expr(value, names, nested);
            }
        }
        ExprKind::Cast { value, to } => {
            add_type_names(to, names);
            walk_expr(value, names, nested);
        }
        ExprKind::BinOp { lhs, rhs, .. } => {
            walk_expr(lhs, names, nested);
            walk_expr(rhs, names, nested);
        }
        ExprKind::UnOp { value, .. } => walk_expr(value, names, nested),
        ExprKind::InstanceOf { value, ty } => {
            add_type_names(ty, names);
            walk_expr(value, names, nested);
        }
        ExprKind::Length(value) => walk_expr(value, names, nested),
        ExprKind::Ternary { cond, then_, else_ } => {
            walk_expr(cond, names, nested);
            walk_expr(then_, names, nested);
            walk_expr(else_, names, nested);
        }
        ExprKind::Lambda { body, captures, .. } => {
            for capture in captures {
                walk_expr(capture, names, nested);
            }
            // A lambda body is a nested Java block scope: an outer synthetic
            // temporary may not shadow one of its locals. Collect those names
            // for synthetic naming only (the outer passes never rewrite the
            // nested body itself).
            for info in &body.vars.vars {
                if let Some(name) = info.name.as_deref() {
                    nested.insert(name.to_string());
                }
            }
            walk_stmt(&body.root, names, nested);
        }
        ExprKind::MethodRef {
            owner,
            name: _,
            desc,
            receiver,
            ..
        } => {
            add_class_names(owner, names);
            for param in &desc.params {
                add_type_names(param, names);
            }
            add_type_names(&desc.ret, names);
            if let Some(receiver) = receiver {
                walk_expr(receiver, names, nested);
            }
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

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::ir::table::{TypeTable, VarInfo, VarTable};
    use crate::ir::value::LocalId;
    use crate::model::{AccessFlags, ClassFile};

    fn class() -> ClassFile {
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

    fn this_info() -> VarInfo {
        let mut info = info(0, 0, Some("this"), false, false);
        info.is_this = true;
        info
    }

    fn body_with_vars(vars: Vec<VarInfo>) -> Body {
        let mut types = TypeTable::default();
        let mut table = VarTable::default();
        for mut info in vars {
            let id = types.add_resolved(TypeRef::int());
            info.ty = id;
            table.insert(info);
        }
        Body {
            root: Stmt::Seq(Vec::new()),
            types,
            vars: table,
        }
    }

    fn info(slot: u16, version: u16, name: Option<&str>, param: bool, synthetic: bool) -> VarInfo {
        VarInfo {
            local: LocalId::new(slot, version),
            name: name.map(Arc::from),
            ty: crate::ir::TypeVarId(0),
            decl_bci: Some(u32::from(slot)),
            range: if param || !synthetic {
                Some((0, 100))
            } else {
                None
            },
            is_param: param,
            is_this: false,
            synthetic,
        }
    }

    fn names_of(body: &Body) -> Vec<(u16, u16, String)> {
        body.vars
            .vars
            .iter()
            .map(|info| {
                (
                    info.local.slot,
                    info.local.version,
                    info.name
                        .as_ref()
                        .map(|name| name.to_string())
                        .unwrap_or_default(),
                )
            })
            .collect()
    }

    #[test]
    fn priority_and_suffixes_are_stable() {
        let body = body_with_vars(vec![
            this_info(),
            info(1, 0, Some("n"), true, false),
            info(2, 0, None, true, false),
            info(3, 0, Some("n"), false, false),
            info(4, 0, None, false, true),
            info(5, 0, None, false, true),
        ]);
        let mut body = body;
        let first = run(&mut body, &class());
        assert!(first.changed);
        let names = names_of(&body);
        assert_eq!(names[0].2, "this");
        assert_eq!(names[2].2, "p1");
        // The second real `n` keeps a suffix; synthetic names skip numbers.
        assert_eq!(names[3].2, "n_2");
        assert_eq!(names[4].2, "t0");
        assert_eq!(names[5].2, "t1");
    }

    #[test]
    fn invalid_names_degrade_to_position_names() {
        let mut body = body_with_vars(vec![
            info(1, 0, Some("class"), false, false),
            info(2, 0, Some("bad-name"), false, false),
        ]);
        run(&mut body, &class());
        let names = names_of(&body);
        assert_eq!(names[0].2, "v0");
        assert_eq!(names[1].2, "v1");
    }

    #[test]
    fn variables_avoid_type_simple_names() {
        let mut body = body_with_vars(vec![info(1, 0, Some("String"), false, false)]);
        let string = body
            .types
            .add_resolved(TypeRef::Class(ClassRef::new("java/lang/String")));
        body.root = Stmt::Seq(vec![Stmt::VarDecl {
            local: LocalId::new(1, 0),
            ty: string,
            init: None,
        }]);
        run(&mut body, &class());
        let names = names_of(&body);
        assert_eq!(names[0].2, "String_2");
    }

    #[test]
    fn synthetic_names_skip_real_names_and_do_not_take_suffixes() {
        let mut body = body_with_vars(vec![
            info(1, 0, Some("t0"), false, false),
            info(2, 0, None, false, true),
        ]);
        run(&mut body, &class());
        let names = names_of(&body);
        assert_eq!(names[0].2, "t0");
        assert_eq!(names[1].2, "t1");
    }

    #[test]
    fn running_twice_is_byte_identical() {
        let build = || {
            body_with_vars(vec![
                this_info(),
                info(1, 0, Some("n"), true, false),
                info(2, 0, Some("x"), false, false),
                info(3, 0, None, false, true),
            ])
        };
        let mut first = build();
        let mut second = build();
        run(&mut first, &class());
        run(&mut second, &class());
        run(&mut second, &class());
        assert_eq!(names_of(&first), names_of(&second));
    }

    #[test]
    fn naming_does_not_depend_on_source_file() {
        let mut first = body_with_vars(vec![
            this_info(),
            info(1, 0, Some("n"), true, false),
            info(2, 0, None, false, true),
        ]);
        let mut second = first.clone();
        let mut first_class = class();
        first_class.source_file = Some(Arc::from("First.java"));
        let mut second_class = class();
        second_class.source_file = Some(Arc::from("Second.java"));
        run(&mut first, &first_class);
        run(&mut second, &second_class);
        assert_eq!(names_of(&first), names_of(&second));
    }

    #[test]
    fn javac_synthetic_names_are_copied() {
        let mut body = body_with_vars(vec![
            info(0, 0, Some("this$0"), false, false),
            info(1, 0, Some("val$x"), false, false),
        ]);
        run(&mut body, &class());
        let names = names_of(&body);
        assert_eq!(names[0].2, "this$0");
        assert_eq!(names[1].2, "val$x");
    }

    #[test]
    fn underscore_and_keywords_are_invalid() {
        assert!(!valid_name("_"));
        assert!(!valid_name("int"));
        assert!(valid_name("_x"));
        assert!(valid_name("this$0"));
        assert!(!valid_name(""));
    }
}
