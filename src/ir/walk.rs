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
        | Stmt::Empty
        | Stmt::LocalClass(_) => {}
    }
    children
}

/// Visit every expression the statement holds directly (statement position,
/// value position, assignment target, header slot).
pub(crate) fn for_each_expr<'a>(stmt: &'a Stmt, f: &mut dyn FnMut(&'a Expr)) {
    match stmt {
        Stmt::VarDecl { init, .. } => {
            if let Some(init) = init {
                for_each_expr_deep(init, f);
            }
        }
        Stmt::Assign { target, value, .. } => {
            for_each_lvalue(target, f);
            for_each_expr_deep(value, f);
        }
        Stmt::CtorCall { args, .. } => {
            for arg in args {
                for_each_expr_deep(arg, f);
            }
        }
        Stmt::Expr(expr) => for_each_expr_deep(expr, f),
        Stmt::If { cond, .. } => for_each_expr_deep(cond, f),
        Stmt::Switch { selector, .. } => for_each_expr_deep(selector, f),
        Stmt::While { cond, .. } => for_each_expr_deep(cond, f),
        Stmt::DoWhile { cond, .. } => for_each_expr_deep(cond, f),
        Stmt::For { cond, .. } => {
            if let Some(cond) = cond {
                for_each_expr_deep(cond, f);
            }
        }
        Stmt::ForEach { iterable, .. } => for_each_expr_deep(iterable, f),
        Stmt::Try { resources, .. } => {
            for resource in resources {
                for_each_expr_deep(&resource.init, f);
            }
        }
        Stmt::MonitorEnter(expr) | Stmt::MonitorExit(expr) => for_each_expr_deep(expr, f),
        Stmt::Synchronized { lock, .. } => for_each_expr_deep(lock, f),
        Stmt::Return(Some(expr)) => for_each_expr_deep(expr, f),
        Stmt::Throw(expr) => for_each_expr_deep(expr, f),
        Stmt::Seq(_)
        | Stmt::Break(_)
        | Stmt::Continue(_)
        | Stmt::Return(None)
        | Stmt::Empty
        | Stmt::Labeled { .. }
        | Stmt::LocalClass(_) => {}
    }
}

/// Mutable twin of [`for_each_expr`].
pub(crate) fn for_each_expr_mut(stmt: &mut Stmt, f: &mut dyn FnMut(&mut Expr)) {
    match stmt {
        Stmt::VarDecl { init, .. } => {
            if let Some(init) = init {
                for_each_expr_deep_mut(init, f);
            }
        }
        Stmt::Assign { target, value, .. } => {
            for_each_lvalue_mut(target, f);
            for_each_expr_deep_mut(value, f);
        }
        Stmt::CtorCall { args, .. } => {
            for arg in args {
                for_each_expr_deep_mut(arg, f);
            }
        }
        Stmt::Expr(expr) => for_each_expr_deep_mut(expr, f),
        Stmt::If { cond, .. } => for_each_expr_deep_mut(cond, f),
        Stmt::Switch { selector, .. } => for_each_expr_deep_mut(selector, f),
        Stmt::While { cond, .. } => for_each_expr_deep_mut(cond, f),
        Stmt::DoWhile { cond, .. } => for_each_expr_deep_mut(cond, f),
        Stmt::For { cond, .. } => {
            if let Some(cond) = cond {
                for_each_expr_deep_mut(cond, f);
            }
        }
        Stmt::ForEach { iterable, .. } => for_each_expr_deep_mut(iterable, f),
        Stmt::Try { resources, .. } => {
            for resource in resources {
                for_each_expr_deep_mut(&mut resource.init, f);
            }
        }
        Stmt::MonitorEnter(expr) | Stmt::MonitorExit(expr) => for_each_expr_deep_mut(expr, f),
        Stmt::Synchronized { lock, .. } => for_each_expr_deep_mut(lock, f),
        Stmt::Return(Some(expr)) => for_each_expr_deep_mut(expr, f),
        Stmt::Throw(expr) => for_each_expr_deep_mut(expr, f),
        Stmt::Seq(_)
        | Stmt::Break(_)
        | Stmt::Continue(_)
        | Stmt::Return(None)
        | Stmt::Empty
        | Stmt::Labeled { .. }
        | Stmt::LocalClass(_) => {}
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

fn for_each_lvalue<'a>(target: &'a LValue, f: &mut dyn FnMut(&'a Expr)) {
    match target {
        LValue::Field { target, .. } => {
            if let Some(target) = target {
                for_each_expr_deep(target, f);
            }
        }
        LValue::Array { array, index } => {
            for_each_expr_deep(array, f);
            for_each_expr_deep(index, f);
        }
        LValue::Local(_) => {}
    }
}

fn for_each_lvalue_mut(target: &mut LValue, f: &mut dyn FnMut(&mut Expr)) {
    match target {
        LValue::Field { target, .. } => {
            if let Some(target) = target {
                for_each_expr_deep_mut(target, f);
            }
        }
        LValue::Array { array, index } => {
            for_each_expr_deep_mut(array, f);
            for_each_expr_deep_mut(index, f);
        }
        LValue::Local(_) => {}
    }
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
}
