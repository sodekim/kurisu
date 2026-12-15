//! One statement/expression walker for the whole IR-B, so a pass never
//! forgets an expression slot (the `for` header, a resource initializer, a
//! `switch` selector, an assignment target).
//!
//! Nested bodies are their own worlds and are never entered: a lambda body,
//! an inlined anonymous class and an inlined local class each carry their own
//! type and variable tables. An expression's *enclosing-space* parts are still
//! visited: `Lambda.captures` and `NewAnon.args` belong to the body that holds
//! them.

use crate::ir::body::{Body, Expr, ExprKind, LValue, Stmt};
use crate::ir::unit::ClassDecl;

/// Direct child statements, in source order. `LocalClass` carries a class
/// declaration, whose method bodies are prepared separately.
pub(crate) fn stmt_children(stmt: &Stmt) -> Vec<&Stmt> {
    let mut children = Vec::new();
    match stmt {
        Stmt::Seq(stmts) => children.extend(stmts.iter()),
        Stmt::If { then_, else_, .. } => {
            children.push(then_.as_ref());
            if let Some(else_) = else_ {
                children.push(else_.as_ref());
            }
        }
        Stmt::Switch { cases, default, .. } => {
            for case in cases {
                children.extend(case.body.iter());
            }
            if let Some(default) = default {
                children.push(default.as_ref());
            }
        }
        Stmt::While { body, .. }
        | Stmt::DoWhile { body, .. }
        | Stmt::ForEach { body, .. }
        | Stmt::Labeled { body, .. }
        | Stmt::Synchronized { body, .. } => children.push(body.as_ref()),
        Stmt::For {
            init, update, body, ..
        } => {
            children.extend(init.iter());
            children.extend(update.iter());
            children.push(body.as_ref());
        }
        Stmt::Try {
            body,
            catches,
            finally_,
            ..
        } => {
            children.push(body.as_ref());
            children.extend(catches.iter().map(|clause| clause.body.as_ref()));
            if let Some(finally_) = finally_ {
                children.push(finally_.as_ref());
            }
        }
        Stmt::VarDecl { .. }
        | Stmt::Assign { .. }
        | Stmt::CtorCall { .. }
        | Stmt::Expr(_)
        | Stmt::Break(_)
        | Stmt::Continue(_)
        | Stmt::MonitorEnter(_)
        | Stmt::MonitorExit(_)
        | Stmt::Return(_)
        | Stmt::Throw(_)
        | Stmt::Assert { .. }
        | Stmt::Empty
        | Stmt::LocalClass(_) => {}
    }
    children
}

/// Direct child statements, mutable.
pub(crate) fn stmt_children_mut(stmt: &mut Stmt) -> Vec<&mut Stmt> {
    let mut children = Vec::new();
    match stmt {
        Stmt::Seq(stmts) => children.extend(stmts.iter_mut()),
        Stmt::If { then_, else_, .. } => {
            children.push(then_.as_mut());
            if let Some(else_) = else_ {
                children.push(else_.as_mut());
            }
        }
        Stmt::Switch { cases, default, .. } => {
            for case in cases {
                children.extend(case.body.iter_mut());
            }
            if let Some(default) = default {
                children.push(default.as_mut());
            }
        }
        Stmt::While { body, .. }
        | Stmt::DoWhile { body, .. }
        | Stmt::ForEach { body, .. }
        | Stmt::Labeled { body, .. }
        | Stmt::Synchronized { body, .. } => children.push(body.as_mut()),
        Stmt::For {
            init, update, body, ..
        } => {
            children.extend(init.iter_mut());
            children.extend(update.iter_mut());
            children.push(body.as_mut());
        }
        Stmt::Try {
            body,
            catches,
            finally_,
            ..
        } => {
            children.push(body.as_mut());
            children.extend(catches.iter_mut().map(|clause| clause.body.as_mut()));
            if let Some(finally_) = finally_ {
                children.push(finally_.as_mut());
            }
        }
        Stmt::VarDecl { .. }
        | Stmt::Assign { .. }
        | Stmt::CtorCall { .. }
        | Stmt::Expr(_)
        | Stmt::Break(_)
        | Stmt::Continue(_)
        | Stmt::MonitorEnter(_)
        | Stmt::MonitorExit(_)
        | Stmt::Return(_)
        | Stmt::Throw(_)
        | Stmt::Assert { .. }
        | Stmt::Empty
        | Stmt::LocalClass(_) => {}
    }
    children
}

/// The expressions a statement holds directly (statement position, value
/// position, assignment target, header slot). Nested statements are not
/// included; [`stmt_children`] owns those.
pub(crate) fn stmt_exprs(stmt: &Stmt) -> Vec<&Expr> {
    let mut exprs: Vec<&Expr> = Vec::new();
    match stmt {
        Stmt::VarDecl { init, .. } => exprs.extend(init.as_ref()),
        Stmt::Assign { target, value, .. } => {
            lvalue_exprs(target, &mut exprs);
            exprs.push(value);
        }
        Stmt::CtorCall { args, .. } => exprs.extend(args.iter()),
        Stmt::Expr(expr) | Stmt::Return(Some(expr)) | Stmt::Throw(expr) => exprs.push(expr),
        Stmt::Assert { cond, detail } => {
            exprs.push(cond);
            if let Some(detail) = detail {
                exprs.push(detail);
            }
        }
        Stmt::If { cond, .. } => exprs.push(cond),
        Stmt::Switch { selector, .. } => exprs.push(selector),
        Stmt::While { cond, .. } => exprs.push(cond),
        Stmt::DoWhile { cond, .. } => exprs.push(cond),
        Stmt::For { cond, .. } => exprs.extend(cond.as_ref()),
        Stmt::ForEach { iterable, .. } => exprs.push(iterable),
        Stmt::Synchronized { lock, .. } => exprs.push(lock),
        Stmt::MonitorEnter(expr) | Stmt::MonitorExit(expr) => exprs.push(expr),
        Stmt::Try { resources, .. } => {
            exprs.extend(resources.iter().map(|resource| &resource.init));
        }
        Stmt::Seq(_)
        | Stmt::Break(_)
        | Stmt::Continue(_)
        | Stmt::Return(None)
        | Stmt::Empty
        | Stmt::Labeled { .. }
        | Stmt::LocalClass(_) => {}
    }
    exprs
}

/// Mutable twin of [`stmt_exprs`].
pub(crate) fn stmt_exprs_mut(stmt: &mut Stmt) -> Vec<&mut Expr> {
    let mut exprs: Vec<&mut Expr> = Vec::new();
    match stmt {
        Stmt::VarDecl { init, .. } => exprs.extend(init.as_mut()),
        Stmt::Assign { target, value, .. } => {
            lvalue_exprs_mut(target, &mut exprs);
            exprs.push(value);
        }
        Stmt::CtorCall { args, .. } => exprs.extend(args.iter_mut()),
        Stmt::Expr(expr) | Stmt::Return(Some(expr)) | Stmt::Throw(expr) => exprs.push(expr),
        Stmt::Assert { cond, detail } => {
            exprs.push(cond);
            if let Some(detail) = detail {
                exprs.push(detail);
            }
        }
        Stmt::If { cond, .. } => exprs.push(cond),
        Stmt::Switch { selector, .. } => exprs.push(selector),
        Stmt::While { cond, .. } => exprs.push(cond),
        Stmt::DoWhile { cond, .. } => exprs.push(cond),
        Stmt::For { cond, .. } => exprs.extend(cond.as_mut()),
        Stmt::ForEach { iterable, .. } => exprs.push(iterable),
        Stmt::Synchronized { lock, .. } => exprs.push(lock),
        Stmt::MonitorEnter(expr) | Stmt::MonitorExit(expr) => exprs.push(expr),
        Stmt::Try { resources, .. } => {
            exprs.extend(resources.iter_mut().map(|resource| &mut resource.init));
        }
        Stmt::Seq(_)
        | Stmt::Break(_)
        | Stmt::Continue(_)
        | Stmt::Return(None)
        | Stmt::Empty
        | Stmt::Labeled { .. }
        | Stmt::LocalClass(_) => {}
    }
    exprs
}

fn lvalue_exprs<'a>(target: &'a LValue, exprs: &mut Vec<&'a Expr>) {
    match target {
        LValue::Field {
            target: Some(target),
            ..
        } => exprs.push(target),
        LValue::Field { target: None, .. } => {}
        LValue::Array { array, index } => {
            exprs.push(array);
            exprs.push(index);
        }
        LValue::Local(_) => {}
    }
}

fn lvalue_exprs_mut<'a>(target: &'a mut LValue, exprs: &mut Vec<&'a mut Expr>) {
    match target {
        LValue::Field {
            target: Some(target),
            ..
        } => exprs.push(target),
        LValue::Field { target: None, .. } => {}
        LValue::Array { array, index } => {
            exprs.push(array);
            exprs.push(index);
        }
        LValue::Local(_) => {}
    }
}

/// Visit every expression the statement holds directly (statement position,
/// value position, assignment target, header slot).
pub(crate) fn for_each_expr<'a>(stmt: &'a Stmt, f: &mut dyn FnMut(&'a Expr)) {
    for expr in stmt_exprs(stmt) {
        for_each_expr_deep(expr, f);
    }
}

/// Mutable twin of [`for_each_expr`].
pub(crate) fn for_each_expr_mut(stmt: &mut Stmt, f: &mut dyn FnMut(&mut Expr)) {
    for expr in stmt_exprs_mut(stmt) {
        for_each_expr_deep_mut(expr, f);
    }
}

/// The declaration `name` anywhere in the class tree: folded members, enum
/// constant bodies, a local class in any method body, `initializer`,
/// `static_init`, and anonymous classes held by `NewAnon` expressions.
///
/// This is the single deep walker for class declarations; the emit, enum_body
/// and local_class passes must not grow their own partial copies (the previous
/// copies missed `NewAnon` and enum constant bodies).
pub(crate) fn find_class_mut<'a>(root: &'a mut ClassDecl, name: &str) -> Option<&'a mut ClassDecl> {
    if root.name.as_str() == name {
        return Some(root);
    }
    for inner in &mut root.inner {
        if let Some(found) = find_class_mut(inner, name) {
            return Some(found);
        }
    }
    for constant in &mut root.enum_constants {
        if let Some(body) = &mut constant.body {
            if let Some(found) = find_class_mut(body, name) {
                return Some(found);
            }
        }
    }
    for method in &mut root.methods {
        if let Some(body) = &mut method.body {
            if let Some(found) = find_class_in_stmt_mut(&mut body.root, name) {
                return Some(found);
            }
        }
    }
    if let Some(init) = &mut root.initializer {
        if let Some(found) = find_class_in_stmt_mut(&mut init.root, name) {
            return Some(found);
        }
    }
    if let Some(init) = &mut root.static_init {
        if let Some(found) = find_class_in_stmt_mut(&mut init.root, name) {
            return Some(found);
        }
    }
    None
}

fn find_class_in_stmt_mut<'a>(stmt: &'a mut Stmt, name: &str) -> Option<&'a mut ClassDecl> {
    match stmt {
        Stmt::LocalClass(class) => {
            if class.name.as_str() == name {
                return Some(class);
            }
            find_class_mut(class, name)
        }
        Stmt::Seq(items) => items
            .iter_mut()
            .find_map(|item| find_class_in_stmt_mut(item, name)),
        Stmt::VarDecl { init, .. } => init
            .as_mut()
            .and_then(|init| find_class_in_expr_mut(init, name)),
        Stmt::Assign { target, value, .. } => {
            find_class_in_lvalue_mut(target, name).or_else(|| find_class_in_expr_mut(value, name))
        }
        Stmt::CtorCall { args, .. } => args
            .iter_mut()
            .find_map(|arg| find_class_in_expr_mut(arg, name)),
        Stmt::Expr(expr) | Stmt::Return(Some(expr)) | Stmt::Throw(expr) => {
            find_class_in_expr_mut(expr, name)
        }
        Stmt::Assert { cond, detail } => find_class_in_expr_mut(cond, name).or_else(|| {
            detail
                .as_mut()
                .and_then(|detail| find_class_in_expr_mut(detail, name))
        }),
        Stmt::If { cond, then_, else_ } => find_class_in_expr_mut(cond, name)
            .or_else(|| find_class_in_stmt_mut(then_, name))
            .or_else(|| {
                else_
                    .as_mut()
                    .and_then(|else_| find_class_in_stmt_mut(else_, name))
            }),
        Stmt::Switch {
            selector,
            cases,
            default,
        } => {
            if let Some(found) = find_class_in_expr_mut(selector, name) {
                return Some(found);
            }
            for case in cases {
                if let Some(found) = case
                    .body
                    .iter_mut()
                    .find_map(|stmt| find_class_in_stmt_mut(stmt, name))
                {
                    return Some(found);
                }
            }
            default
                .as_mut()
                .and_then(|default| find_class_in_stmt_mut(default, name))
        }
        Stmt::While { cond, body } => {
            find_class_in_expr_mut(cond, name).or_else(|| find_class_in_stmt_mut(body, name))
        }
        Stmt::DoWhile { body, cond } => {
            find_class_in_stmt_mut(body, name).or_else(|| find_class_in_expr_mut(cond, name))
        }
        Stmt::For {
            init,
            cond,
            update,
            body,
        } => {
            if let Some(found) = init
                .iter_mut()
                .find_map(|stmt| find_class_in_stmt_mut(stmt, name))
            {
                return Some(found);
            }
            if let Some(found) = cond
                .as_mut()
                .and_then(|cond| find_class_in_expr_mut(cond, name))
            {
                return Some(found);
            }
            if let Some(found) = update
                .iter_mut()
                .find_map(|stmt| find_class_in_stmt_mut(stmt, name))
            {
                return Some(found);
            }
            find_class_in_stmt_mut(body, name)
        }
        Stmt::ForEach { iterable, body, .. } => {
            find_class_in_expr_mut(iterable, name).or_else(|| find_class_in_stmt_mut(body, name))
        }
        Stmt::Try {
            resources,
            body,
            catches,
            finally_,
        } => {
            for resource in resources {
                if let Some(found) = find_class_in_expr_mut(&mut resource.init, name) {
                    return Some(found);
                }
            }
            if let Some(found) = find_class_in_stmt_mut(body, name) {
                return Some(found);
            }
            for catch in catches {
                if let Some(found) = find_class_in_stmt_mut(&mut catch.body, name) {
                    return Some(found);
                }
            }
            finally_
                .as_mut()
                .and_then(|finally_| find_class_in_stmt_mut(finally_, name))
        }
        Stmt::Labeled { body, .. } => find_class_in_stmt_mut(body, name),
        Stmt::MonitorEnter(expr) | Stmt::MonitorExit(expr) => find_class_in_expr_mut(expr, name),
        Stmt::Synchronized { lock, body } => {
            find_class_in_expr_mut(lock, name).or_else(|| find_class_in_stmt_mut(body, name))
        }
        Stmt::Break(_) | Stmt::Continue(_) | Stmt::Return(None) | Stmt::Empty => None,
    }
}

fn find_class_in_lvalue_mut<'a>(target: &'a mut LValue, name: &str) -> Option<&'a mut ClassDecl> {
    match target {
        LValue::Field {
            target: Some(target),
            ..
        } => find_class_in_expr_mut(target, name),
        LValue::Field { target: None, .. } | LValue::Local(_) => None,
        LValue::Array { array, index } => {
            find_class_in_expr_mut(array, name).or_else(|| find_class_in_expr_mut(index, name))
        }
    }
}

fn find_class_in_expr_mut<'a>(expr: &'a mut Expr, name: &str) -> Option<&'a mut ClassDecl> {
    match &mut expr.kind {
        ExprKind::NewAnon { class, args, .. } => {
            if class.name.as_str() == name {
                return Some(class);
            }
            if let Some(found) = find_class_mut(class, name) {
                return Some(found);
            }
            args.iter_mut()
                .find_map(|arg| find_class_in_expr_mut(arg, name))
        }
        ExprKind::FieldGet { target, .. } => target
            .as_mut()
            .and_then(|target| find_class_in_expr_mut(target, name)),
        ExprKind::ArrayLoad { array, index } => {
            find_class_in_expr_mut(array, name).or_else(|| find_class_in_expr_mut(index, name))
        }
        ExprKind::Invoke { args, .. } => args
            .iter_mut()
            .find_map(|arg| find_class_in_expr_mut(arg, name)),
        ExprKind::NewArray { dims, .. } => dims
            .iter_mut()
            .find_map(|dim| find_class_in_expr_mut(dim, name)),
        ExprKind::ArrayInit { values, .. } => values
            .iter_mut()
            .find_map(|value| find_class_in_expr_mut(value, name)),
        ExprKind::Cast { value, .. }
        | ExprKind::UnOp { value, .. }
        | ExprKind::InstanceOf { value, .. }
        | ExprKind::Length(value) => find_class_in_expr_mut(value, name),
        ExprKind::BinOp { lhs, rhs, .. } => {
            find_class_in_expr_mut(lhs, name).or_else(|| find_class_in_expr_mut(rhs, name))
        }
        ExprKind::Ternary { cond, then_, else_ } => find_class_in_expr_mut(cond, name)
            .or_else(|| find_class_in_expr_mut(then_, name))
            .or_else(|| find_class_in_expr_mut(else_, name)),
        // `Lambda.body` is a nested body with its own declarations; the old
        // partial walkers never entered it, and v0.2 keeps that boundary.
        ExprKind::Lambda { captures, .. } => captures
            .iter_mut()
            .find_map(|capture| find_class_in_expr_mut(capture, name)),
        ExprKind::MethodRef { receiver, .. } => receiver
            .as_mut()
            .and_then(|receiver| find_class_in_expr_mut(receiver, name)),
        ExprKind::Const(_)
        | ExprKind::Local(_)
        | ExprKind::OuterThis { .. }
        | ExprKind::New(_)
        | ExprKind::Capture { .. } => None,
    }
}

/// Visit `expr`, its operands, and the enclosing-space parts of a lambda or an
/// anonymous class; never the nested bodies themselves.
pub(crate) fn for_each_expr_deep<'a>(expr: &'a Expr, f: &mut dyn FnMut(&'a Expr)) {
    f(expr);
    for child in expr_children(expr) {
        for_each_expr_deep(child, f);
    }
}

pub(crate) fn for_each_expr_deep_mut(expr: &mut Expr, f: &mut dyn FnMut(&mut Expr)) {
    f(expr);
    for child in expr_children_mut(expr) {
        for_each_expr_deep_mut(child, f);
    }
}

/// Operands of an expression, in evaluation order.
pub(crate) fn expr_children(expr: &Expr) -> Vec<&Expr> {
    let mut children: Vec<&Expr> = Vec::new();
    match &expr.kind {
        ExprKind::FieldGet { target, .. } => children.extend(target.as_deref()),
        ExprKind::ArrayLoad { array, index } => {
            children.push(array.as_ref());
            children.push(index.as_ref());
        }
        ExprKind::Invoke { args, .. } | ExprKind::NewAnon { args, .. } => {
            children.extend(args.iter());
        }
        ExprKind::NewArray { dims, .. } => children.extend(dims.iter()),
        ExprKind::ArrayInit { values, .. } => children.extend(values.iter()),
        ExprKind::Cast { value, .. }
        | ExprKind::UnOp { value, .. }
        | ExprKind::InstanceOf { value, .. }
        | ExprKind::Length(value) => children.push(value.as_ref()),
        ExprKind::BinOp { lhs, rhs, .. } => {
            children.push(lhs.as_ref());
            children.push(rhs.as_ref());
        }
        ExprKind::Ternary { cond, then_, else_ } => {
            children.push(cond.as_ref());
            children.push(then_.as_ref());
            children.push(else_.as_ref());
        }
        ExprKind::Lambda { captures, .. } => children.extend(captures.iter()),
        ExprKind::MethodRef { receiver, .. } => {
            if let Some(receiver) = receiver {
                children.push(receiver.as_ref());
            }
        }
        ExprKind::Const(_)
        | ExprKind::Local(_)
        | ExprKind::OuterThis { .. }
        | ExprKind::New(_)
        | ExprKind::Capture { .. } => {}
    }
    children
}

pub(crate) fn expr_children_mut(expr: &mut Expr) -> Vec<&mut Expr> {
    let mut children: Vec<&mut Expr> = Vec::new();
    match &mut expr.kind {
        ExprKind::FieldGet { target, .. } => {
            if let Some(target) = target {
                children.push(target.as_mut());
            }
        }
        ExprKind::ArrayLoad { array, index } => {
            children.push(array.as_mut());
            children.push(index.as_mut());
        }
        ExprKind::Invoke { args, .. } | ExprKind::NewAnon { args, .. } => {
            children.extend(args.iter_mut());
        }
        ExprKind::NewArray { dims, .. } => children.extend(dims.iter_mut()),
        ExprKind::ArrayInit { values, .. } => children.extend(values.iter_mut()),
        ExprKind::Cast { value, .. }
        | ExprKind::UnOp { value, .. }
        | ExprKind::InstanceOf { value, .. }
        | ExprKind::Length(value) => children.push(value.as_mut()),
        ExprKind::BinOp { lhs, rhs, .. } => {
            children.push(lhs.as_mut());
            children.push(rhs.as_mut());
        }
        ExprKind::Ternary { cond, then_, else_ } => {
            children.push(cond.as_mut());
            children.push(then_.as_mut());
            children.push(else_.as_mut());
        }
        ExprKind::Lambda { captures, .. } => children.extend(captures.iter_mut()),
        ExprKind::MethodRef { receiver, .. } => {
            if let Some(receiver) = receiver {
                children.push(receiver.as_mut());
            }
        }
        ExprKind::Const(_)
        | ExprKind::Local(_)
        | ExprKind::OuterThis { .. }
        | ExprKind::New(_)
        | ExprKind::Capture { .. } => {}
    }
    children
}

/// Every statement of a body, pre-order, including the nested statements of a
/// `try`, a `for` header and a `switch` case.
pub(crate) fn for_each_stmt<'a>(stmt: &'a Stmt, f: &mut dyn FnMut(&'a Stmt)) {
    f(stmt);
    for child in stmt_children(stmt) {
        for_each_stmt(child, f);
    }
}

pub(crate) fn for_each_stmt_mut(stmt: &mut Stmt, f: &mut dyn FnMut(&mut Stmt)) {
    f(stmt);
    for child in stmt_children_mut(stmt) {
        for_each_stmt_mut(child, f);
    }
}

/// Visit every statement of every method body of a unit, nested lambda bodies
/// included. `LocalClass` declarations are the unit pass's job, not this one.
pub(crate) fn for_each_body_stmt<'a>(body: &'a Body, f: &mut dyn FnMut(&'a Stmt)) {
    let mut nested: Vec<&Body> = Vec::new();
    for_each_stmt(&body.root, &mut |stmt| {
        f(stmt);
        for_each_expr(stmt, &mut |expr| {
            if let ExprKind::Lambda { body, .. } = &expr.kind {
                nested.push(body);
            }
        });
    });
    for body in nested {
        for_each_body_stmt(body, f);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::body::{Resource, SwitchCase};
    use crate::ir::table::TypeTable;
    use crate::ir::value::LocalId;
    use crate::model::{ClassRef, Constant, TypeRef};

    fn int_const(types: &mut TypeTable, value: i32) -> Expr {
        let ty = types.add_resolved(TypeRef::int());
        Expr::new(ExprKind::Const(Constant::Int(value)), ty, 0)
    }

    /// The `for` header and a resource initializer are expression slots too;
    /// a walker that only follows statement bodies misses them (B7).
    #[test]
    fn the_for_header_and_resource_initializer_are_visited() {
        let mut types = TypeTable::default();
        let name = |types: &mut TypeTable| {
            let ty = types.add_resolved(TypeRef::Class(ClassRef::new("demo/O")));
            Expr::new(
                ExprKind::Local(LocalId {
                    slot: 0,
                    version: 0,
                }),
                ty,
                0,
            )
        };
        let for_stmt = Stmt::For {
            init: vec![Stmt::Expr(name(&mut types))],
            cond: Some(int_const(&mut types, 1)),
            update: vec![Stmt::Expr(name(&mut types))],
            body: Box::new(Stmt::Empty),
        };
        let mut seen = 0;
        for_each_expr(&for_stmt, &mut |_| seen += 1);
        let mut nested = 0;
        for_each_stmt(&for_stmt, &mut |stmt| {
            for_each_expr(stmt, &mut |_| nested += 1);
        });
        assert_eq!(seen, 1, "the statement's own slots");
        assert_eq!(nested, 3, "the init, the condition and the update");

        let resource = Stmt::Try {
            resources: vec![Resource {
                local: LocalId {
                    slot: 1,
                    version: 0,
                },
                ty: types.add_resolved(TypeRef::Class(ClassRef::new("demo/O"))),
                init: name(&mut types),
            }],
            body: Box::new(Stmt::Empty),
            catches: Vec::new(),
            finally_: None,
        };
        let mut resource_uses = 0;
        for_each_expr(&resource, &mut |_| resource_uses += 1);
        assert_eq!(resource_uses, 1);
    }

    #[test]
    fn a_switch_selector_and_case_bodies_are_visited() {
        let mut types = TypeTable::default();
        let selector = int_const(&mut types, 0);
        let case_value = int_const(&mut types, 1);
        let switch = Stmt::Switch {
            selector,
            cases: vec![SwitchCase {
                keys: vec![crate::ir::SwitchKey::Int(1)],
                body: vec![Stmt::Expr(case_value)],
                falls_through: false,
                is_default: false,
            }],
            default: None,
        };
        assert_eq!(for_each_stmt_count(&switch), 2);
        let mut exprs = 0;
        for_each_stmt(&switch, &mut |stmt| {
            for_each_expr(stmt, &mut |_| exprs += 1);
        });
        assert_eq!(exprs, 2);
    }

    fn for_each_stmt_count(stmt: &Stmt) -> usize {
        let mut count = 0;
        for_each_stmt(stmt, &mut |_| count += 1);
        count
    }

    #[test]
    fn a_lambda_body_is_not_entered_but_its_captures_are() {
        let mut types = TypeTable::default();
        let capture = int_const(&mut types, 2);
        let inner = Body {
            root: Stmt::Return(None),
            types: TypeTable::default(),
            vars: crate::ir::table::VarTable::default(),
        };
        let lambda = Expr::new(
            ExprKind::Lambda {
                params: Vec::new(),
                body: Box::new(inner),
                captures: vec![capture],
                anon: None,
            },
            types.add_resolved(TypeRef::Class(ClassRef::new("demo/Fn"))),
            0,
        );
        let stmt = Stmt::Expr(lambda);
        let mut bodies = 0;
        for_each_expr(&stmt, &mut |expr| {
            if matches!(expr.kind, ExprKind::Lambda { .. }) {
                bodies += 1;
            }
        });
        assert_eq!(bodies, 1);
        let mut n = 0;
        for_each_stmt(&stmt, &mut |_| n += 1);
        assert_eq!(n, 1, "the nested body is not a child statement");
    }

    fn empty_decl(name: &str) -> ClassDecl {
        ClassDecl {
            name: ClassRef::new(name),
            kind: crate::ir::unit::ClassKind::Local,
            inner_name: None,
            standalone: false,
            captures: Vec::new(),
            initializer: None,
            flags: crate::model::AccessFlags::empty(),
            super_: None,
            interfaces: Vec::new(),
            signature: None,
            fields: Vec::new(),
            methods: Vec::new(),
            static_init: None,
            inner: Vec::new(),
            enum_constants: Vec::new(),
        }
    }

    fn body(root: Stmt) -> Body {
        Body {
            root,
            types: TypeTable::default(),
            vars: crate::ir::table::VarTable::default(),
        }
    }

    fn int_expr() -> Expr {
        Expr::new(
            ExprKind::Const(Constant::Int(0)),
            crate::ir::table::TypeVarId(0),
            0,
        )
    }

    fn anon(name: &str, inner: Option<ClassDecl>) -> Expr {
        let mut class = empty_decl(name);
        class.inner.extend(inner);
        Expr::new(
            ExprKind::NewAnon {
                base: ClassRef::new("demo/Base"),
                args: Vec::new(),
                class: Box::new(class),
            },
            crate::ir::table::TypeVarId(0),
            0,
        )
    }

    /// The three partial copies missed layers the review named: an enum
    /// constant body, a local class in an arbitrary statement slot, a
    /// declaration's `initializer`, and an anonymous class in an expression.
    #[test]
    fn a_class_in_every_nesting_layer_is_found() {
        let mut root = empty_decl("demo/Root");
        root.inner.push(empty_decl("demo/Inner"));

        let mut constant_body = empty_decl("demo/Constant");
        constant_body.inner.push(empty_decl("demo/ConstantInner"));
        root.enum_constants.push(crate::ir::unit::EnumConstantDecl {
            field: std::sync::Arc::new(crate::model::FieldInfo {
                flags: crate::model::AccessFlags::empty(),
                name: std::sync::Arc::from("A"),
                desc: TypeRef::int(),
                signature: None,
                constant: None,
            }),
            args: Vec::new(),
            types: std::sync::Arc::new(TypeTable::default()),
            body: Some(constant_body),
        });

        let mut local = empty_decl("demo/Local");
        local.initializer = Some(body(Stmt::Seq(vec![Stmt::Expr(anon(
            "demo/LocalAnon",
            Some(empty_decl("demo/LocalAnonInner")),
        ))])));
        root.static_init = Some(body(Stmt::If {
            cond: int_expr(),
            then_: Box::new(Stmt::LocalClass(Box::new(local))),
            else_: None,
        }));
        root.initializer = Some(body(Stmt::Expr(anon("demo/RootAnon", None))));

        for name in [
            "demo/Root",
            "demo/Inner",
            "demo/Constant",
            "demo/ConstantInner",
            "demo/Local",
            "demo/LocalAnon",
            "demo/LocalAnonInner",
            "demo/RootAnon",
        ] {
            let found = find_class_mut(&mut root, name)
                .unwrap_or_else(|| panic!("{name} must be reachable"));
            assert_eq!(found.name.as_str(), name);
        }
        assert!(
            find_class_mut(&mut root, "demo/Missing").is_none(),
            "a missing name stays missing"
        );
    }
}
