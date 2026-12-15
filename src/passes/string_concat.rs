//! Restore compiler-generated `StringBuilder` append chains back to `+`.
//!
//! The chain is accepted only when every builder value is a synthetic
//! temporary with exactly one read: `new StringBuilder(...)`, a series of
//! `append(...)` declarations, and one `toString()` consumer. A source-level
//! `StringBuilder` (LVT-backed), an aliasing use, or a non-linear chain keeps
//! the explicit builder (ADR 0002 §6).

use crate::diag::PassStats;
use crate::ir::body::{Body, Expr, ExprKind, LValue, Stmt};
use crate::ir::table::{TypeTable, TypeVarId, VarTable};
use crate::ir::value::LocalId;
use crate::model::{BinOpKind, ClassRef, Constant, Ctx, InvokeKind, TypeRef};

const STRING_BUILDER: &str = "java/lang/StringBuilder";

pub(crate) fn run(body: &mut Body, _ctx: &dyn Ctx) -> PassStats {
    let mut stats = PassStats::default();
    let Body { root, types, vars } = body;
    rewrite(root, types, vars, &mut stats);
    stats
}

fn rewrite(stmt: &mut Stmt, types: &TypeTable, vars: &VarTable, stats: &mut PassStats) {
    match stmt {
        Stmt::Seq(items) => {
            for item in items.iter_mut() {
                rewrite(item, types, vars, stats);
            }
            fold_seq(items, types, vars, stats);
        }
        Stmt::If { then_, else_, .. } => {
            rewrite(then_, types, vars, stats);
            if let Some(else_) = else_ {
                rewrite(else_, types, vars, stats);
            }
        }
        Stmt::Switch { cases, default, .. } => {
            for case in cases {
                for stmt in &mut case.body {
                    rewrite(stmt, types, vars, stats);
                }
            }
            if let Some(default) = default {
                rewrite(default, types, vars, stats);
            }
        }
        Stmt::While { body, .. }
        | Stmt::DoWhile { body, .. }
        | Stmt::Labeled { body, .. }
        | Stmt::Synchronized { body, .. } => rewrite(body, types, vars, stats),
        Stmt::For {
            init, update, body, ..
        } => {
            for stmt in init.iter_mut().chain(update.iter_mut()) {
                rewrite(stmt, types, vars, stats);
            }
            rewrite(body, types, vars, stats);
        }
        Stmt::ForEach { body, .. } => rewrite(body, types, vars, stats),
        _ => {}
    }
}

struct BuilderStart {
    local: LocalId,
    initial: Vec<Expr>,
}

fn builder_start(stmt: &Stmt, types: &TypeTable, vars: &VarTable) -> Option<BuilderStart> {
    let Stmt::VarDecl {
        local,
        init: Some(expr),
        ..
    } = stmt
    else {
        return None;
    };
    if !is_synthetic(*local, vars) {
        return None;
    }
    let initial = match &expr.kind {
        ExprKind::Invoke {
            kind: InvokeKind::Special,
            owner,
            name,
            args,
            ..
        } if &**name == "<init>" && is_builder(owner) => {
            let first = args.first()?;
            if !matches!(first.kind, ExprKind::New(ref class) if is_builder(class)) {
                return None;
            }
            args[1..].to_vec()
        }
        ExprKind::New(class) if is_builder(class) => Vec::new(),
        _ => return None,
    };
    if initial.len() > 1 {
        return None;
    }
    if let Some(arg) = initial.first() {
        if !string_source_ok(&types.resolved(arg.ty)) {
            return None;
        }
    }
    Some(BuilderStart {
        local: *local,
        initial,
    })
}

struct Append {
    local: LocalId,
    values: Vec<Expr>,
}

fn append_decl(stmt: &Stmt, current: LocalId, vars: &VarTable) -> Option<Append> {
    let Stmt::VarDecl {
        local,
        init: Some(init),
        ..
    } = stmt
    else {
        return None;
    };
    if !is_synthetic(*local, vars) {
        return None;
    }
    let mut values = Vec::new();
    if !flatten_builder(init, current, &mut values) || values.is_empty() {
        return None;
    }
    Some(Append {
        local: *local,
        values,
    })
}

/// Flatten the receiver spine of a builder expression rooted at `base`:
/// `base.append(a).append(b)` adds `a` and `b` in evaluation order.
fn flatten_builder(expr: &Expr, base: LocalId, values: &mut Vec<Expr>) -> bool {
    match &expr.kind {
        ExprKind::Local(local) if *local == base => true,
        ExprKind::Invoke {
            kind: InvokeKind::Virtual,
            owner,
            name,
            desc,
            args,
        } if &**name == "append"
            && is_builder(owner)
            && args.len() == 2
            && desc.params.len() == 1
            && append_param_ok(&desc.params[0]) =>
        {
            if !flatten_builder(&args[0], base, values) {
                return false;
            }
            values.push(args[1].clone());
            true
        }
        _ => false,
    }
}

fn fold_seq(items: &mut Vec<Stmt>, types: &TypeTable, vars: &VarTable, stats: &mut PassStats) {
    let mut index = 0;
    while index < items.len() {
        let Some(start) = builder_start(&items[index], types, vars) else {
            index += 1;
            continue;
        };
        if local_uses_items(items, start.local) != 1 {
            index += 1;
            continue;
        }
        let mut current = start.local;
        let mut parts = start.initial;
        let mut next = index + 1;
        while let Some(append) = items
            .get(next)
            .and_then(|stmt| append_decl(stmt, current, vars))
        {
            if local_uses_items(items, append.local) != 1 {
                break;
            }
            parts.extend(append.values);
            current = append.local;
            next += 1;
        }
        if local_uses_items(items, current) != 1 {
            index += 1;
            continue;
        }
        let Some(consumer) = items.get(next) else {
            index += 1;
            continue;
        };
        let Some((string_ty, extra)) = find_tostring(consumer, current) else {
            index += 1;
            continue;
        };
        parts.extend(extra);
        let concat = build_concat(parts, types, string_ty);
        if !replace_tostring(&mut items[next], current, &concat) {
            index += 1;
            continue;
        }
        items.drain(index..next);
        stats.changed = true;
        stats.rewritten = stats.rewritten.saturating_add(1);
        index += 1;
    }
}

fn is_synthetic(local: LocalId, vars: &VarTable) -> bool {
    vars.get(local)
        .is_some_and(|info| info.synthetic && info.range.is_none())
}

fn is_builder(class: &ClassRef) -> bool {
    class.as_str() == STRING_BUILDER
}

fn is_string(ty: &TypeRef) -> bool {
    matches!(ty, TypeRef::Class(class) if class.as_str() == "java/lang/String")
}

fn string_source_ok(ty: &TypeRef) -> bool {
    is_string(ty)
}

fn append_param_ok(ty: &TypeRef) -> bool {
    match ty {
        TypeRef::Primitive(primitive) => matches!(
            primitive,
            crate::model::Primitive::Int
                | crate::model::Primitive::Long
                | crate::model::Primitive::Float
                | crate::model::Primitive::Double
                | crate::model::Primitive::Boolean
                | crate::model::Primitive::Char
        ),
        TypeRef::Class(class) => {
            class.as_str() == "java/lang/String" || class.as_str() == "java/lang/Object"
        }
        _ => false,
    }
}

fn build_concat(parts: Vec<Expr>, types: &TypeTable, string_ty: TypeVarId) -> Expr {
    if parts.is_empty() {
        return Expr::new(ExprKind::Const(Constant::String("".into())), string_ty, 0);
    }
    let first_is_string = is_string(&types.resolved(parts[0].ty));
    let second_is_string = parts
        .get(1)
        .is_some_and(|second| is_string(&types.resolved(second.ty)));
    let seed = !(first_is_string || second_is_string);
    let bci = parts.iter().map(|part| part.bci).min().unwrap_or(0);
    let mut iter = parts.into_iter();
    let mut result = if seed {
        Expr::new(ExprKind::Const(Constant::String("".into())), string_ty, bci)
    } else {
        iter.next().unwrap_or_else(|| {
            Expr::new(ExprKind::Const(Constant::String("".into())), string_ty, bci)
        })
    };
    for part in iter {
        let bci = result.bci.min(part.bci);
        result = Expr::new(
            ExprKind::BinOp {
                op: BinOpKind::Add,
                lhs: Box::new(result),
                rhs: Box::new(part),
            },
            string_ty,
            bci,
        );
    }
    result
}

fn local_uses_items(items: &[Stmt], local: LocalId) -> u32 {
    items.iter().map(|item| local_uses(item, local)).sum()
}

fn local_uses(stmt: &Stmt, local: LocalId) -> u32 {
    match stmt {
        Stmt::LocalClass(_) => 0,
        Stmt::Seq(items) => local_uses_items(items, local),
        Stmt::VarDecl { init, .. } => init.as_ref().map_or(0, |expr| expr_uses(expr, local)),
        Stmt::Assign {
            target,
            op: _,
            value,
        } => lvalue_uses(target, local) + expr_uses(value, local),
        Stmt::CtorCall { args, .. } => args.iter().map(|arg| expr_uses(arg, local)).sum(),
        Stmt::Expr(expr) | Stmt::Return(Some(expr)) | Stmt::Throw(expr) => expr_uses(expr, local),
        Stmt::Assert { cond, detail } => {
            expr_uses(cond, local) + detail.as_ref().map_or(0, |detail| expr_uses(detail, local))
        }
        Stmt::MonitorEnter(expr) | Stmt::MonitorExit(expr) => expr_uses(expr, local),
        Stmt::Synchronized { lock, body } => expr_uses(lock, local) + local_uses(body, local),
        Stmt::If { cond, then_, else_ } => {
            expr_uses(cond, local)
                + local_uses(then_, local)
                + else_.as_ref().map_or(0, |else_| local_uses(else_, local))
        }
        Stmt::Switch {
            selector,
            cases,
            default,
        } => {
            expr_uses(selector, local)
                + cases
                    .iter()
                    .map(|case| {
                        case.body
                            .iter()
                            .map(|stmt| local_uses(stmt, local))
                            .sum::<u32>()
                    })
                    .sum::<u32>()
                + default
                    .as_ref()
                    .map_or(0, |default| local_uses(default, local))
        }
        Stmt::While { cond, body } => expr_uses(cond, local) + local_uses(body, local),
        Stmt::DoWhile { body, cond } => local_uses(body, local) + expr_uses(cond, local),
        Stmt::For {
            init,
            cond,
            update,
            body,
        } => {
            init.iter().map(|stmt| local_uses(stmt, local)).sum::<u32>()
                + cond.as_ref().map_or(0, |cond| expr_uses(cond, local))
                + update
                    .iter()
                    .map(|stmt| local_uses(stmt, local))
                    .sum::<u32>()
                + local_uses(body, local)
        }
        Stmt::ForEach {
            local: declared,
            iterable,
            body,
            ..
        } => u32::from(*declared == local) + expr_uses(iterable, local) + local_uses(body, local),
        Stmt::Try {
            resources,
            body,
            catches,
            finally_,
        } => {
            resources
                .iter()
                .map(|resource| expr_uses(&resource.init, local))
                .sum::<u32>()
                + local_uses(body, local)
                + catches
                    .iter()
                    .map(|clause| local_uses(&clause.body, local))
                    .sum::<u32>()
                + finally_
                    .as_ref()
                    .map_or(0, |finally_| local_uses(finally_, local))
        }
        Stmt::Labeled { body, .. } => local_uses(body, local),
        Stmt::Break(_) | Stmt::Continue(_) | Stmt::Return(None) | Stmt::Empty => 0,
    }
}

fn lvalue_uses(target: &LValue, local: LocalId) -> u32 {
    match target {
        LValue::Local(used) => u32::from(*used == local),
        LValue::Field { target, .. } => {
            target.as_ref().map_or(0, |target| expr_uses(target, local))
        }
        LValue::Array { array, index } => expr_uses(array, local) + expr_uses(index, local),
    }
}

fn expr_uses(expr: &Expr, local: LocalId) -> u32 {
    let own = u32::from(matches!(expr.kind, ExprKind::Local(used) if used == local));
    let children = match &expr.kind {
        ExprKind::NewAnon { args, .. } => args.iter().map(|arg| expr_uses(arg, local)).sum(),
        ExprKind::Capture { .. } => 0,
        ExprKind::Const(_) | ExprKind::Local(_) | ExprKind::New(_) | ExprKind::OuterThis { .. } => {
            0
        }
        ExprKind::FieldGet { target, .. } => {
            target.as_ref().map_or(0, |target| expr_uses(target, local))
        }
        ExprKind::ArrayLoad { array, index } => expr_uses(array, local) + expr_uses(index, local),
        ExprKind::Invoke { args, .. } => args.iter().map(|arg| expr_uses(arg, local)).sum(),
        ExprKind::NewArray { dims, .. } => dims.iter().map(|dim| expr_uses(dim, local)).sum(),
        ExprKind::ArrayInit { values, .. } => {
            values.iter().map(|value| expr_uses(value, local)).sum()
        }
        ExprKind::Cast { value, .. }
        | ExprKind::UnOp { value, .. }
        | ExprKind::InstanceOf { value, .. }
        | ExprKind::Length(value) => expr_uses(value, local),
        ExprKind::BinOp { lhs, rhs, .. } => expr_uses(lhs, local) + expr_uses(rhs, local),
        ExprKind::Ternary { cond, then_, else_ } => {
            expr_uses(cond, local) + expr_uses(then_, local) + expr_uses(else_, local)
        }
        ExprKind::Lambda { captures, .. } => captures
            .iter()
            .map(|capture| expr_uses(capture, local))
            .sum(),
        ExprKind::MethodRef { receiver, .. } => receiver
            .as_ref()
            .map_or(0, |receiver| expr_uses(receiver, local)),
    };
    own + children
}

fn find_tostring(stmt: &Stmt, current: LocalId) -> Option<(TypeVarId, Vec<Expr>)> {
    let mut found = None;
    visit_stmt_exprs(stmt, &mut |expr| {
        if found.is_some() {
            return;
        }
        if let ExprKind::Invoke {
            kind: InvokeKind::Virtual,
            owner,
            name,
            args,
            ..
        } = &expr.kind
        {
            if &**name == "toString" && is_builder(owner) && args.len() == 1 {
                let mut values = Vec::new();
                if flatten_builder(&args[0], current, &mut values) {
                    found = Some((expr.ty, values));
                }
            }
        }
    });
    found
}

fn visit_stmt_exprs(stmt: &Stmt, visit: &mut impl FnMut(&Expr)) {
    match stmt {
        Stmt::LocalClass(_) => {}
        Stmt::Seq(items) => {
            for item in items {
                visit_stmt_exprs(item, visit);
            }
        }
        Stmt::VarDecl { init, .. } => {
            if let Some(init) = init {
                visit_exprs(init, visit);
            }
        }
        Stmt::Assign { target, value, .. } => {
            visit_lvalue_exprs(target, visit);
            visit_exprs(value, visit);
        }
        Stmt::CtorCall { args, .. } => {
            for arg in args {
                visit_exprs(arg, visit);
            }
        }
        Stmt::Expr(expr) | Stmt::Return(Some(expr)) | Stmt::Throw(expr) => visit_exprs(expr, visit),
        Stmt::Assert { cond, detail } => {
            visit_exprs(cond, visit);
            if let Some(detail) = detail {
                visit_exprs(detail, visit);
            }
        }
        Stmt::MonitorEnter(expr) | Stmt::MonitorExit(expr) => visit_exprs(expr, visit),
        Stmt::Synchronized { lock, body } => {
            visit_exprs(lock, visit);
            visit_stmt_exprs(body, visit);
        }
        Stmt::If { cond, then_, else_ } => {
            visit_exprs(cond, visit);
            visit_stmt_exprs(then_, visit);
            if let Some(else_) = else_ {
                visit_stmt_exprs(else_, visit);
            }
        }
        Stmt::Switch {
            selector,
            cases,
            default,
        } => {
            visit_exprs(selector, visit);
            for case in cases {
                for stmt in &case.body {
                    visit_stmt_exprs(stmt, visit);
                }
            }
            if let Some(default) = default {
                visit_stmt_exprs(default, visit);
            }
        }
        Stmt::While { cond, body } => {
            visit_exprs(cond, visit);
            visit_stmt_exprs(body, visit);
        }
        Stmt::DoWhile { body, cond } => {
            visit_stmt_exprs(body, visit);
            visit_exprs(cond, visit);
        }
        Stmt::For {
            init,
            cond,
            update,
            body,
        } => {
            for stmt in init.iter().chain(update.iter()) {
                visit_stmt_exprs(stmt, visit);
            }
            if let Some(cond) = cond {
                visit_exprs(cond, visit);
            }
            visit_stmt_exprs(body, visit);
        }
        Stmt::ForEach { iterable, body, .. } => {
            visit_exprs(iterable, visit);
            visit_stmt_exprs(body, visit);
        }
        Stmt::Try {
            resources,
            body,
            catches,
            finally_,
        } => {
            for resource in resources {
                visit_exprs(&resource.init, visit);
            }
            visit_stmt_exprs(body, visit);
            for clause in catches {
                visit_stmt_exprs(&clause.body, visit);
            }
            if let Some(finally_) = finally_ {
                visit_stmt_exprs(finally_, visit);
            }
        }
        Stmt::Labeled { body, .. } => visit_stmt_exprs(body, visit),
        Stmt::Break(_) | Stmt::Continue(_) | Stmt::Return(None) | Stmt::Empty => {}
    }
}

fn visit_lvalue_exprs(target: &LValue, visit: &mut impl FnMut(&Expr)) {
    match target {
        LValue::Local(_) => {}
        LValue::Field { target, .. } => {
            if let Some(target) = target {
                visit_exprs(target, visit);
            }
        }
        LValue::Array { array, index } => {
            visit_exprs(array, visit);
            visit_exprs(index, visit);
        }
    }
}

fn visit_exprs(expr: &Expr, visit: &mut impl FnMut(&Expr)) {
    visit(expr);
    match &expr.kind {
        ExprKind::NewAnon { .. } | ExprKind::Capture { .. } => {}
        ExprKind::Const(_) | ExprKind::Local(_) | ExprKind::New(_) | ExprKind::OuterThis { .. } => {
        }
        ExprKind::FieldGet { target, .. } => {
            if let Some(target) = target {
                visit_exprs(target, visit);
            }
        }
        ExprKind::ArrayLoad { array, index } => {
            visit_exprs(array, visit);
            visit_exprs(index, visit);
        }
        ExprKind::Invoke { args, .. } => {
            for arg in args {
                visit_exprs(arg, visit);
            }
        }
        ExprKind::NewArray { dims, .. } => {
            for dim in dims {
                visit_exprs(dim, visit);
            }
        }
        ExprKind::ArrayInit { values, .. } => {
            for value in values {
                visit_exprs(value, visit);
            }
        }
        ExprKind::Cast { value, .. }
        | ExprKind::UnOp { value, .. }
        | ExprKind::InstanceOf { value, .. }
        | ExprKind::Length(value) => visit_exprs(value, visit),
        ExprKind::BinOp { lhs, rhs, .. } => {
            visit_exprs(lhs, visit);
            visit_exprs(rhs, visit);
        }
        ExprKind::Ternary { cond, then_, else_ } => {
            visit_exprs(cond, visit);
            visit_exprs(then_, visit);
            visit_exprs(else_, visit);
        }
        ExprKind::Lambda { captures, .. } => {
            for capture in captures {
                visit_exprs(capture, visit);
            }
        }
        ExprKind::MethodRef { receiver, .. } => {
            if let Some(receiver) = receiver {
                visit_exprs(receiver, visit);
            }
        }
    }
}

fn replace_tostring(stmt: &mut Stmt, current: LocalId, replacement: &Expr) -> bool {
    match stmt {
        Stmt::LocalClass(_) => false,
        Stmt::Seq(items) => items
            .iter_mut()
            .any(|item| replace_tostring(item, current, replacement)),
        Stmt::VarDecl { init, .. } => init
            .as_mut()
            .is_some_and(|init| replace_tostring_expr(init, current, replacement)),
        Stmt::Assign { target, value, .. } => {
            replace_lvalue_tostring(target, current, replacement)
                || replace_tostring_expr(value, current, replacement)
        }
        Stmt::CtorCall { args, .. } => args
            .iter_mut()
            .any(|arg| replace_tostring_expr(arg, current, replacement)),
        Stmt::Expr(expr) | Stmt::Return(Some(expr)) | Stmt::Throw(expr) => {
            replace_tostring_expr(expr, current, replacement)
        }
        Stmt::Assert { cond, detail } => {
            replace_tostring_expr(cond, current, replacement)
                || detail
                    .as_mut()
                    .is_some_and(|detail| replace_tostring_expr(detail, current, replacement))
        }
        Stmt::MonitorEnter(expr) | Stmt::MonitorExit(expr) => {
            replace_tostring_expr(expr, current, replacement)
        }
        Stmt::Synchronized { lock, body } => {
            replace_tostring_expr(lock, current, replacement)
                || replace_tostring(body, current, replacement)
        }
        Stmt::If { cond, then_, else_ } => {
            replace_tostring_expr(cond, current, replacement)
                || replace_tostring(then_, current, replacement)
                || else_
                    .as_mut()
                    .is_some_and(|else_| replace_tostring(else_, current, replacement))
        }
        Stmt::Switch {
            selector,
            cases,
            default,
        } => {
            replace_tostring_expr(selector, current, replacement)
                || cases.iter_mut().any(|case| {
                    case.body
                        .iter_mut()
                        .any(|stmt| replace_tostring(stmt, current, replacement))
                })
                || default
                    .as_mut()
                    .is_some_and(|default| replace_tostring(default, current, replacement))
        }
        Stmt::While { cond, body } => {
            replace_tostring_expr(cond, current, replacement)
                || replace_tostring(body, current, replacement)
        }
        Stmt::DoWhile { body, cond } => {
            replace_tostring(body, current, replacement)
                || replace_tostring_expr(cond, current, replacement)
        }
        Stmt::For {
            init,
            cond,
            update,
            body,
        } => {
            init.iter_mut()
                .chain(update.iter_mut())
                .any(|stmt| replace_tostring(stmt, current, replacement))
                || cond
                    .as_mut()
                    .is_some_and(|cond| replace_tostring_expr(cond, current, replacement))
                || replace_tostring(body, current, replacement)
        }
        Stmt::ForEach { iterable, body, .. } => {
            replace_tostring_expr(iterable, current, replacement)
                || replace_tostring(body, current, replacement)
        }
        Stmt::Try {
            resources,
            body,
            catches,
            finally_,
        } => {
            let mut changed = false;
            for resource in resources.iter_mut() {
                changed |= replace_tostring_expr(&mut resource.init, current, replacement);
            }
            changed |= replace_tostring(body, current, replacement);
            for clause in catches.iter_mut() {
                changed |= replace_tostring(&mut clause.body, current, replacement);
            }
            if let Some(finally_) = finally_ {
                changed |= replace_tostring(finally_, current, replacement);
            }
            changed
        }
        Stmt::Labeled { body, .. } => replace_tostring(body, current, replacement),
        Stmt::Break(_) | Stmt::Continue(_) | Stmt::Return(None) | Stmt::Empty => false,
    }
}

fn replace_lvalue_tostring(target: &mut LValue, current: LocalId, replacement: &Expr) -> bool {
    match target {
        LValue::Local(_) => false,
        LValue::Field { target, .. } => target
            .as_mut()
            .is_some_and(|target| replace_tostring_expr(target, current, replacement)),
        LValue::Array { array, index } => {
            replace_tostring_expr(array, current, replacement)
                || replace_tostring_expr(index, current, replacement)
        }
    }
}

fn replace_tostring_expr(expr: &mut Expr, current: LocalId, replacement: &Expr) -> bool {
    if let ExprKind::Invoke {
        kind: InvokeKind::Virtual,
        owner,
        name,
        args,
        ..
    } = &expr.kind
    {
        if &**name == "toString" && is_builder(owner) && args.len() == 1 {
            let mut values = Vec::new();
            if flatten_builder(&args[0], current, &mut values) {
                *expr = replacement.clone();
                return true;
            }
        }
    }
    match &mut expr.kind {
        ExprKind::NewAnon { args, .. } => args
            .iter_mut()
            .any(|arg| replace_tostring_expr(arg, current, replacement)),
        ExprKind::Capture { .. } => false,
        ExprKind::Const(_) | ExprKind::Local(_) | ExprKind::New(_) | ExprKind::OuterThis { .. } => {
            false
        }
        ExprKind::FieldGet { target, .. } => target
            .as_mut()
            .is_some_and(|target| replace_tostring_expr(target, current, replacement)),
        ExprKind::ArrayLoad { array, index } => {
            replace_tostring_expr(array, current, replacement)
                || replace_tostring_expr(index, current, replacement)
        }
        ExprKind::Invoke { args, .. } => args
            .iter_mut()
            .any(|arg| replace_tostring_expr(arg, current, replacement)),
        ExprKind::NewArray { dims, .. } => dims
            .iter_mut()
            .any(|dim| replace_tostring_expr(dim, current, replacement)),
        ExprKind::ArrayInit { values, .. } => values
            .iter_mut()
            .any(|value| replace_tostring_expr(value, current, replacement)),
        ExprKind::Cast { value, .. }
        | ExprKind::UnOp { value, .. }
        | ExprKind::InstanceOf { value, .. }
        | ExprKind::Length(value) => replace_tostring_expr(value, current, replacement),
        ExprKind::BinOp { lhs, rhs, .. } => {
            replace_tostring_expr(lhs, current, replacement)
                || replace_tostring_expr(rhs, current, replacement)
        }
        ExprKind::Ternary { cond, then_, else_ } => {
            replace_tostring_expr(cond, current, replacement)
                || replace_tostring_expr(then_, current, replacement)
                || replace_tostring_expr(else_, current, replacement)
        }
        ExprKind::Lambda { captures, .. } => captures
            .iter_mut()
            .any(|capture| replace_tostring_expr(capture, current, replacement)),
        ExprKind::MethodRef { receiver, .. } => receiver
            .as_mut()
            .is_some_and(|receiver| replace_tostring_expr(receiver, current, replacement)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::table::{VarInfo, VarTable};
    use crate::model::{AccessFlags, ClassFile, MethodDescriptor};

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
        Expr::new(ExprKind::Local(id), ty, 1)
    }

    fn synthetic(body: &mut Body, id: LocalId, ty: TypeVarId) {
        body.vars.insert(VarInfo {
            local: id,
            name: None,
            ty,
            decl_bci: Some(0),
            range: None,
            is_param: false,
            is_this: false,
            synthetic: true,
        });
    }

    fn invoke(
        kind: InvokeKind,
        owner: &str,
        name: &str,
        params: Vec<TypeRef>,
        ret: TypeRef,
        args: Vec<Expr>,
        ty: TypeVarId,
    ) -> Expr {
        Expr::new(
            ExprKind::Invoke {
                kind,
                owner: ClassRef::new(owner),
                name: name.into(),
                desc: MethodDescriptor { params, ret },
                args,
            },
            ty,
            0,
        )
    }

    fn starter(ty: TypeVarId) -> Expr {
        let builder = ClassRef::new(STRING_BUILDER);
        invoke(
            InvokeKind::Special,
            STRING_BUILDER,
            "<init>",
            Vec::new(),
            TypeRef::void(),
            vec![Expr::new(ExprKind::New(builder), ty, 0)],
            ty,
        )
    }

    #[test]
    fn chain_becomes_string_addition() {
        let mut types = TypeTable::default();
        let int = types.add_resolved(TypeRef::int());
        let string = types.add_resolved(TypeRef::Class(ClassRef::new("java/lang/String")));
        let builder = types.add_resolved(TypeRef::Class(ClassRef::new(STRING_BUILDER)));
        let mut body = Body {
            root: Stmt::Seq(Vec::new()),
            types,
            vars: VarTable::default(),
        };
        let root = LocalId::new(1, 0);
        let first = LocalId::new(2, 0);
        let second = LocalId::new(3, 0);
        synthetic(&mut body, root, builder);
        synthetic(&mut body, first, builder);
        synthetic(&mut body, second, builder);
        let a = Expr::new(ExprKind::Const(Constant::Int(1)), int, 2);
        let b = Expr::new(ExprKind::Const(Constant::String("x".into())), string, 3);
        let root_decl = Stmt::VarDecl {
            local: root,
            ty: builder,
            init: Some(starter(builder)),
        };
        let append1 = Stmt::VarDecl {
            local: first,
            ty: builder,
            init: Some(invoke(
                InvokeKind::Virtual,
                STRING_BUILDER,
                "append",
                vec![TypeRef::int()],
                TypeRef::Class(ClassRef::new(STRING_BUILDER)),
                vec![local(root, builder), a],
                builder,
            )),
        };
        let append2 = Stmt::VarDecl {
            local: second,
            ty: builder,
            init: Some(invoke(
                InvokeKind::Virtual,
                STRING_BUILDER,
                "append",
                vec![TypeRef::Class(ClassRef::new("java/lang/String"))],
                TypeRef::Class(ClassRef::new(STRING_BUILDER)),
                vec![local(first, builder), b],
                builder,
            )),
        };
        let ret = Stmt::Return(Some(invoke(
            InvokeKind::Virtual,
            STRING_BUILDER,
            "toString",
            Vec::new(),
            TypeRef::Class(ClassRef::new("java/lang/String")),
            vec![local(second, builder)],
            string,
        )));
        body.root = Stmt::Seq(vec![root_decl, append1, append2, ret]);
        let stats = run(&mut body, &ctx());
        assert!(stats.changed);
        let Stmt::Seq(items) = &body.root else {
            panic!("expected seq");
        };
        assert_eq!(items.len(), 1);
        let Stmt::Return(Some(expr)) = &items[0] else {
            panic!("expected return");
        };
        assert!(matches!(
            expr.kind,
            ExprKind::BinOp {
                op: BinOpKind::Add,
                ..
            }
        ));
    }

    #[test]
    fn aliased_builder_is_kept() {
        let mut types = TypeTable::default();
        let string = types.add_resolved(TypeRef::Class(ClassRef::new("java/lang/String")));
        let builder = types.add_resolved(TypeRef::Class(ClassRef::new(STRING_BUILDER)));
        let mut body = Body {
            root: Stmt::Seq(Vec::new()),
            types,
            vars: VarTable::default(),
        };
        let root = LocalId::new(1, 0);
        synthetic(&mut body, root, builder);
        let decl = Stmt::VarDecl {
            local: root,
            ty: builder,
            init: Some(starter(builder)),
        };
        let escape = Stmt::Expr(Expr::new(ExprKind::Local(root), builder, 1));
        let ret = Stmt::Return(Some(invoke(
            InvokeKind::Virtual,
            STRING_BUILDER,
            "toString",
            Vec::new(),
            TypeRef::Class(ClassRef::new("java/lang/String")),
            vec![local(root, builder)],
            string,
        )));
        body.root = Stmt::Seq(vec![decl, escape, ret]);
        let original = body.root.clone();
        let stats = run(&mut body, &ctx());
        assert!(!stats.changed);
        assert_eq!(body.root, original);
    }

    #[test]
    fn source_builder_is_kept() {
        let mut types = TypeTable::default();
        let string = types.add_resolved(TypeRef::Class(ClassRef::new("java/lang/String")));
        let builder = types.add_resolved(TypeRef::Class(ClassRef::new(STRING_BUILDER)));
        let mut body = Body {
            root: Stmt::Seq(Vec::new()),
            types,
            vars: VarTable::default(),
        };
        let root = LocalId::new(1, 0);
        body.vars.insert(VarInfo {
            local: root,
            name: Some("builder".into()),
            ty: builder,
            decl_bci: Some(0),
            range: Some((0, 10)),
            is_param: false,
            is_this: false,
            synthetic: false,
        });
        let decl = Stmt::VarDecl {
            local: root,
            ty: builder,
            init: Some(starter(builder)),
        };
        let ret = Stmt::Return(Some(invoke(
            InvokeKind::Virtual,
            STRING_BUILDER,
            "toString",
            Vec::new(),
            TypeRef::Class(ClassRef::new("java/lang/String")),
            vec![local(root, builder)],
            string,
        )));
        body.root = Stmt::Seq(vec![decl, ret]);
        let original = body.root.clone();
        let stats = run(&mut body, &ctx());
        assert!(!stats.changed);
        assert_eq!(body.root, original);
    }
}
