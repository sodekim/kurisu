//! Class-level initialization folding: constructor heads, recovered instance
//! field initializers, `final` coverage and enum headers (ADR 0012).
//!
//! `inits` runs once per `Unit`, after `emit::prepare` selected the output
//! members and before `emit` prints them. It never rebuilds instance
//! initializer blocks: only the leading param-free `this.field = expr` prefix
//! shared by every directly-super-calling constructor is promoted to
//! `FieldDecl.init`; every other statement stays where javac copied it. An
//! interface has no static initializer block, so its leading top-level field
//! stores fold back into the declarations; when the prefix stops, the rest is
//! dropped and the untouched fields get the JVM default (ADR 0029 §4).

use std::sync::Arc;

use crate::diag::{DiagCode, DiagError, Stage};
use crate::ir::body::{Expr, ExprKind, LValue, Stmt};
use crate::ir::table::TypeTable;
use crate::ir::unit::{ClassDecl, ClassKind, FieldInit, MethodDecl, Unit};
use crate::ir::value::{CtorTarget, LocalId};
use crate::model::{zero_value, AccessFlags, ClassRef, Constant, TypeRef};

pub(crate) fn fold(unit: &mut Unit) -> Result<(), DiagError> {
    fold_class(&mut unit.root, &mut unit.diags)
}

fn fold_class(class: &mut ClassDecl, diags: &mut Vec<DiagError>) -> Result<(), DiagError> {
    // `inits` walks the whole declaration tree; every diagnostic and every
    // class-level refusal names the declaration it came from so the batch
    // layer can route it to that candidate (spec §7.2).
    let start = diags.len();
    let result = fold_class_inner(class, diags);
    for diag in &mut diags[start..] {
        diag.set_owner(class.name.clone());
    }
    result.map_err(|error| error.for_class(class.name.clone()))
}

fn fold_class_inner(class: &mut ClassDecl, diags: &mut Vec<DiagError>) -> Result<(), DiagError> {
    for inner in &mut class.inner {
        fold_class(inner, diags)?;
    }

    if class.flags.contains(AccessFlags::INTERFACE)
        && !class.flags.contains(AccessFlags::ANNOTATION)
    {
        promote_interface_static_init(class, diags);
    }

    // A constant body's classfile carries `ACC_ENUM`, but it is not an enum
    // declaration: it is the `{ ... }` of one constant and inherits `Enum` from
    // its host (ADR 0021 §2).
    let enum_class =
        class.flags.contains(AccessFlags::ENUM) && class.kind != ClassKind::EnumConstantBody;
    // The declaration decides, exactly as `emit::render` prints it and
    // `enum_guard` checks it: a promoted constant list or an elided
    // `(String, int)` header (ADR 0021 §7). `enum_body` normalizes a promoted
    // enum's constructors to `enum_header`, so the header treatment below is
    // the simple-enum one.
    let simple_enum = enum_class && class.prints_as_enum();
    let complex_enum = enum_class && !simple_enum;

    // ADR 0012 §6: a constructor of a class with a superclass must carry its
    // head; simple enums drop theirs and `java/lang/Object` has none.
    if class.super_.is_some() && !simple_enum {
        for method in &class.methods {
            if !is_ctor(method) || method.stub.is_some() {
                continue;
            }
            let Some(body) = &method.body else {
                continue;
            };
            if !has_ctor_call(&body.root) {
                return Err(DiagError::new(
                    Stage::Inits,
                    DiagCode::CtorUnrepresentable,
                    format!(
                        "constructor {} could not recover its super/this head",
                        class.name.source_name()
                    ),
                )
                .for_method(usize::from(method.id.0)));
            }
        }
    }

    hoist_constructor_dispatchers(class);
    recover_instance_inits(class);
    if class.kind == ClassKind::EnumConstantBody {
        // ADR 0021 §2: a constant body prints no constructor. After the leading
        // field stores are hoisted, the residual `<init>` statements become the
        // body's instance initializer block.
        demote_constant_body_ctor(class)?;
    }
    repair_final_fields(class, diags);
    if simple_enum {
        strip_simple_enum_heads(class);
    } else if complex_enum {
        clear_complex_enum_heads(class);
        stub_enum_api_calls(class, diags);
    }
    fold_local_classes(class, diags)?;
    Ok(())
}

/// Local class declarations and inline anonymous classes carry their own
/// constructors/fields; fold them after their host (ADR 0015 §11).
fn fold_local_classes(class: &mut ClassDecl, diags: &mut Vec<DiagError>) -> Result<(), DiagError> {
    for constant in &mut class.enum_constants {
        if let Some(body) = &mut constant.body {
            fold_class(body, diags)?;
        }
    }
    for method in &mut class.methods {
        if let Some(body) = &mut method.body {
            fold_stmt_local_classes(&mut body.root, diags)?;
        }
    }
    if let Some(initializer) = &mut class.initializer {
        fold_stmt_local_classes(&mut initializer.root, diags)?;
    }
    if let Some(static_init) = &mut class.static_init {
        fold_stmt_local_classes(&mut static_init.root, diags)?;
    }
    Ok(())
}

fn fold_stmt_local_classes(stmt: &mut Stmt, diags: &mut Vec<DiagError>) -> Result<(), DiagError> {
    if let Stmt::LocalClass(inner) = stmt {
        fold_class(inner, diags)?;
    }
    for expr in stmt_exprs_mut(stmt) {
        fold_expr_local_classes(expr, diags)?;
    }
    for child in stmt_children_mut(stmt) {
        fold_stmt_local_classes(child, diags)?;
    }
    Ok(())
}

fn fold_expr_local_classes(expr: &mut Expr, diags: &mut Vec<DiagError>) -> Result<(), DiagError> {
    if let ExprKind::NewAnon { class, .. } = &mut expr.kind {
        fold_class(class, diags)?;
    }
    for child in expr_children_mut(expr) {
        fold_expr_local_classes(child, diags)?;
    }
    Ok(())
}

/// Interface field stores cannot stay in a `static {}` block (JLS 9.3.1: an
/// interface body has no initializer). Fold the **leading run** of top-level
/// direct stores back to their declarations; when the run stops, drop the rest
/// and give every field without an initializer the JVM default (ADR 0029 §4).
/// An interface static initializer never fails the class: after this function
/// `static_init` is always `None`.
fn promote_interface_static_init(class: &mut ClassDecl, diags: &mut Vec<DiagError>) {
    let Some(body) = class.static_init.take() else {
        return;
    };
    let types = Arc::new(body.types.clone());
    let stmts = match body.root {
        Stmt::Seq(stmts) => stmts,
        Stmt::Return(None) | Stmt::Empty => Vec::new(),
        other => vec![other],
    };
    // The terminal `return` and empty statements neither fold nor count as
    // dropped work; a `<clinit>` always ends with one of them.
    let stmts: Vec<Stmt> = stmts
        .into_iter()
        .filter(|stmt| !matches!(stmt, Stmt::Return(None) | Stmt::Empty))
        .collect();
    let total = stmts.len();
    let mut stop: Option<String> = None;
    let mut dropped = 0;
    for (index, stmt) in stmts.into_iter().enumerate() {
        match stmt {
            Stmt::Assign {
                target:
                    LValue::Field {
                        target: None,
                        owner,
                        name,
                        desc,
                        is_static: true,
                    },
                op: None,
                value,
            } if owner == class.name => {
                let Some(field) = class
                    .fields
                    .iter_mut()
                    .find(|field| field.info.name == name && field.info.desc == desc)
                else {
                    stop = Some(format!("field {name} is not declared"));
                    dropped = total - index;
                    break;
                };
                if field.init.is_some() {
                    // A hand-written `ConstantValue` plus a store stops the
                    // fold: the constant stays, the store is dropped.
                    stop = Some(format!("field {name} already has an initializer"));
                    dropped = total - index;
                    break;
                }
                field.init = Some(FieldInit {
                    expr: value,
                    types: types.clone(),
                });
            }
            _ => {
                stop = Some("statement is not a direct field store".to_string());
                dropped = total - index;
                break;
            }
        }
    }
    let Some(reason) = stop else {
        return;
    };
    let mut defaulted = 0;
    for field in &mut class.fields {
        // An interface body only has static fields, and a blank one is not
        // legal Java: every field left without an initializer gets the default.
        if field.info.flags.contains(AccessFlags::STATIC) && field.init.is_none() {
            let mut types = TypeTable::default();
            let ty = types.add_resolved(field.info.desc.clone());
            field.init = Some(FieldInit {
                expr: Expr::new(ExprKind::Const(zero_value(&field.info.desc)), ty, 0),
                types: Arc::new(types),
            });
            defaulted += 1;
        }
    }
    diags.push(
        DiagError::new(
            Stage::Inits,
            DiagCode::StaticInitDropped,
            format!(
                "interface {} static initializer could not be folded completely ({reason}); dropped {dropped} statement(s) and default-initialized {defaulted} field(s)",
                class.name.source_name()
            ),
        )
        .for_class(class.name.clone()),
    );
}

fn is_ctor(method: &MethodDecl) -> bool {
    &*method.info.name == "<init>"
}

fn has_ctor_call(root: &Stmt) -> bool {
    match root {
        Stmt::Seq(stmts) => matches!(stmts.first(), Some(Stmt::CtorCall { .. })),
        Stmt::CtorCall { .. } => true,
        _ => false,
    }
}

/// A whole-method dispatcher in a constructor hides the entry block's field
/// stores inside `switch (state)`. When the entry state is never re-entered,
/// those leading stores execute exactly once, so lift them in front of the
/// state machine where `recover_instance_inits`/`repair_final_fields` can see
/// them. This only affects forced fallbacks (`--struct-limit`), never normal
/// constructor output.
fn hoist_constructor_dispatchers(class: &mut ClassDecl) {
    for method in &mut class.methods {
        if !is_ctor(method) || method.stub.is_some() {
            continue;
        }
        let Some(body) = method.body.as_mut() else {
            continue;
        };
        hoist_constructor_dispatcher(body);
    }
}

fn hoist_constructor_dispatcher(body: &mut crate::ir::body::Body) {
    let vars = body.vars.clone();
    let Stmt::Seq(stmts) = &mut body.root else {
        return;
    };
    let Some(while_index) = stmts.iter().position(|stmt| {
        matches!(
            stmt,
            Stmt::While { body, .. } if matches!(&**body, Stmt::Switch { .. })
        )
    }) else {
        return;
    };
    let state = {
        let Stmt::While { body, .. } = &stmts[while_index] else {
            return;
        };
        let Stmt::Switch {
            selector:
                Expr {
                    kind: ExprKind::Local(state),
                    ..
                },
            ..
        } = &**body
        else {
            return;
        };
        *state
    };
    if !vars.get(state).is_some_and(|info| info.synthetic) {
        return;
    }
    let Some(initial) = stmts[..while_index].iter().find_map(|stmt| match stmt {
        Stmt::VarDecl {
            local,
            init:
                Some(Expr {
                    kind: ExprKind::Const(Constant::Int(value)),
                    ..
                }),
            ..
        } if *local == state => Some(*value),
        _ => None,
    }) else {
        return;
    };
    let hoisted = {
        let Stmt::While { body, .. } = &mut stmts[while_index] else {
            return;
        };
        let Stmt::Switch { cases, .. } = &mut **body else {
            return;
        };
        if cases.iter().any(|case| {
            case.body
                .iter()
                .any(|stmt| assigns_state(stmt, state, initial))
        }) {
            return;
        }
        let Some(case) = cases
            .iter_mut()
            .find(|case| case.keys.contains(&crate::ir::SwitchKey::Int(initial)))
        else {
            return;
        };
        let split = case
            .body
            .iter()
            .enumerate()
            .position(|(index, _)| dispatch_terminator(&case.body[index..], state))
            .unwrap_or(case.body.len());
        case.body.drain(..split).collect::<Vec<_>>()
    };
    if !hoisted.is_empty() {
        stmts.splice(while_index..while_index, hoisted);
    }
}

/// The trailing part of an entry case is its state transition or terminator;
/// everything before it is the original entry block's ordinary work.
fn dispatch_terminator(body: &[Stmt], state: LocalId) -> bool {
    match body.first() {
        Some(Stmt::If { .. } | Stmt::Switch { .. } | Stmt::Return(_) | Stmt::Throw(_)) => true,
        Some(Stmt::Assign {
            target: LValue::Local(local),
            ..
        }) => *local == state && matches!(body.get(1), Some(Stmt::Continue(_))),
        Some(Stmt::Continue(_)) => true,
        _ => false,
    }
}

fn assigns_state(stmt: &Stmt, state: LocalId, initial: i32) -> bool {
    match stmt {
        Stmt::Assign {
            target: LValue::Local(local),
            value:
                Expr {
                    kind: ExprKind::Const(Constant::Int(value)),
                    ..
                },
            ..
        } => *local == state && *value == initial,
        Stmt::Seq(stmts) => stmts.iter().any(|stmt| assigns_state(stmt, state, initial)),
        Stmt::If { then_, else_, .. } => {
            assigns_state(then_, state, initial)
                || else_
                    .as_ref()
                    .is_some_and(|else_| assigns_state(else_, state, initial))
        }
        Stmt::Switch { cases, default, .. } => {
            cases.iter().any(|case| {
                case.body
                    .iter()
                    .any(|stmt| assigns_state(stmt, state, initial))
            }) || default
                .as_ref()
                .is_some_and(|default| assigns_state(default, state, initial))
        }
        Stmt::While { body, .. }
        | Stmt::DoWhile { body, .. }
        | Stmt::ForEach { body, .. }
        | Stmt::Labeled { body, .. } => assigns_state(body, state, initial),
        Stmt::For {
            init, update, body, ..
        } => {
            init.iter()
                .chain(update.iter())
                .any(|stmt| assigns_state(stmt, state, initial))
                || assigns_state(body, state, initial)
        }
        Stmt::Try {
            body,
            catches,
            finally_,
            ..
        } => {
            assigns_state(body, state, initial)
                || catches
                    .iter()
                    .any(|clause| assigns_state(&clause.body, state, initial))
                || finally_
                    .as_ref()
                    .is_some_and(|finally_| assigns_state(finally_, state, initial))
        }
        _ => false,
    }
}

/// ADR 0021 §2: drop the constant body's constructor. The `super(...)` head is
/// not printed (the enum's constant list owns construction) and the rest of the
/// body becomes `initializer`.
///
/// `initializer` is filled only here; `enum_body` attaches the declaration and
/// `local_class` skips a claimed body, so an existing `initializer` means the
/// residual statements would be dropped silently. Fail loudly instead.
fn demote_constant_body_ctor(class: &mut ClassDecl) -> Result<(), DiagError> {
    let Some(index) = class
        .methods
        .iter()
        .position(|method| &*method.info.name == "<init>")
    else {
        return Ok(());
    };
    let method = class.methods.remove(index);
    let Some(mut body) = method.body else {
        return Ok(());
    };
    let Stmt::Seq(mut stmts) = body.root else {
        return Ok(());
    };
    if matches!(stmts.first(), Some(Stmt::CtorCall { .. })) {
        stmts.remove(0);
    }
    stmts.retain(|stmt| !matches!(stmt, Stmt::Return(None) | Stmt::Empty));
    if stmts.is_empty() {
        return Ok(());
    }
    body.root = Stmt::Seq(stmts);
    if class.initializer.is_some() {
        return Err(DiagError::new(
            Stage::Inits,
            DiagCode::EmitFailed,
            format!(
                "the instance initializer of enum constant body {} was already set before `inits`",
                class.name.source_name()
            ),
        ));
    }
    class.initializer = Some(body);
    Ok(())
}

/// Longest leading `this.field = expr` prefix per directly-super-calling
/// constructor, promoted only where all such constructors agree.
fn recover_instance_inits(class: &mut ClassDecl) {
    let fields: Vec<(Arc<str>, TypeRef)> = class
        .fields
        .iter()
        .filter(|field| !field.info.flags.contains(AccessFlags::STATIC))
        .map(|field| (field.info.name.clone(), field.info.desc.clone()))
        .collect();
    if fields.is_empty() {
        return;
    }

    let mut prefixes: Vec<(usize, Vec<Stmt>)> = Vec::new();
    for (index, method) in class.methods.iter().enumerate() {
        if !is_ctor(method) || method.stub.is_some() {
            continue;
        }
        let Some(body) = &method.body else {
            continue;
        };
        let Stmt::Seq(stmts) = &body.root else {
            continue;
        };
        if !matches!(
            stmts.first(),
            Some(Stmt::CtorCall {
                target: CtorTarget::Super,
                ..
            })
        ) {
            continue;
        }
        let mut last = None;
        let mut prefix = Vec::new();
        for stmt in stmts.iter().skip(1) {
            let Some((name, desc, value)) = this_field_store(stmt, class) else {
                break;
            };
            if !param_free(value) {
                break;
            }
            let Some(position) = fields
                .iter()
                .position(|(field_name, field_desc)| field_name == &name && field_desc == &desc)
            else {
                break;
            };
            if last.is_some_and(|last| position <= last) {
                break;
            }
            last = Some(position);
            prefix.push(stmt.clone());
        }
        prefixes.push((index, prefix));
    }
    if prefixes.is_empty() {
        return;
    }

    let mut shared = prefixes.iter().map(|(_, p)| p.len()).min().unwrap_or(0);
    for position in 0..shared {
        let base = &prefixes[0].1[position];
        if prefixes[1..]
            .iter()
            .any(|(_, prefix)| !stmt_equivalent(base, &prefix[position]))
        {
            shared = position;
            break;
        }
    }
    if shared == 0 {
        return;
    }

    let Some(first_types) = class
        .methods
        .get(prefixes[0].0)
        .and_then(|method| method.body.as_ref())
        .map(|body| Arc::new(body.types.clone()))
    else {
        return;
    };
    for statement in prefixes[0].1.iter().take(shared) {
        let Some((name, desc, value)) = this_field_store(statement, class) else {
            break;
        };
        if let Some(field) = class
            .fields
            .iter_mut()
            .find(|field| field.info.name == name && field.info.desc == desc)
        {
            if field.init.is_none() {
                field.init = Some(FieldInit {
                    expr: value.clone(),
                    types: first_types.clone(),
                });
            }
        }
    }

    for (index, prefix) in prefixes {
        if prefix.len() < shared {
            continue;
        }
        let Some(body) = class.methods[index].body.as_mut() else {
            continue;
        };
        if let Stmt::Seq(stmts) = &mut body.root {
            stmts.drain(1..1 + shared);
        }
    }
}

/// ADR 0012 §5: final instance fields are assigned exactly once at the top
/// level of every directly-super-calling constructor, unless the declaration
/// already carries the recovered initializer.
fn repair_final_fields(class: &mut ClassDecl, diags: &mut Vec<DiagError>) {
    let finals: Vec<(Arc<str>, TypeRef, bool)> = class
        .fields
        .iter()
        .filter(|field| {
            field.info.flags.contains(AccessFlags::FINAL)
                && !field.info.flags.contains(AccessFlags::STATIC)
        })
        .map(|field| {
            (
                field.info.name.clone(),
                field.info.desc.clone(),
                field.init.is_some(),
            )
        })
        .collect();

    let owner = class.name.clone();
    for (name, desc, declared) in finals {
        let mut placeholders: Vec<(usize, String)> = Vec::new();
        for (index, method) in class.methods.iter_mut().enumerate() {
            if !is_ctor(method) || method.stub.is_some() {
                continue;
            }
            let Some(body) = &mut method.body else {
                continue;
            };
            let Stmt::Seq(stmts) = &mut body.root else {
                continue;
            };
            let direct_super = matches!(
                stmts.first(),
                Some(Stmt::CtorCall {
                    target: CtorTarget::Super,
                    ..
                })
            );
            let total = stmts
                .iter()
                .map(|stmt| count_field_writes(stmt, &owner, &name, &desc))
                .sum::<usize>();
            let top = stmts
                .iter()
                .skip(1)
                .filter(|stmt| is_field_store(stmt, &owner, &name, &desc))
                .count();
            if declared {
                if total > 0 {
                    placeholders.push((
                        index,
                        format!("final field {name} has an initializer but is assigned again"),
                    ));
                }
            } else if direct_super {
                if top != total || top > 1 {
                    placeholders.push((
                        index,
                        format!("final field {name} is not assigned exactly once at the top level"),
                    ));
                } else if top == 0 {
                    let zero = zero_assignment(&owner, &mut body.types, &name, &desc);
                    stmts.insert(1, zero);
                }
            }
        }
        for (index, message) in placeholders {
            if let Some(method) = class.methods.get_mut(index) {
                to_placeholder(method, index, diags, message);
            }
        }
    }
}

fn zero_assignment(
    owner: &ClassRef,
    types: &mut TypeTable,
    name: &Arc<str>,
    desc: &TypeRef,
) -> Stmt {
    let owner_ty = types.add_resolved(TypeRef::Class(owner.clone()));
    let value_ty = types.add_resolved(desc.clone());
    Stmt::Assign {
        op: None,
        target: LValue::Field {
            target: Some(Expr::new(ExprKind::Local(LocalId::new(0, 0)), owner_ty, 0)),
            owner: owner.clone(),
            name: name.clone(),
            desc: desc.clone(),
            is_static: false,
        },
        value: Expr::new(ExprKind::Const(zero_value(desc)), value_ty, 0),
    }
}

fn to_placeholder(
    method: &mut MethodDecl,
    _index: usize,
    diags: &mut Vec<DiagError>,
    message: String,
) {
    // Keep the body: emit prints its `CtorCall` before the placeholder throw.
    method.stub = Some(DiagCode::Unrepresentable);
    diags.push(
        DiagError::new(Stage::Inits, DiagCode::Unrepresentable, message)
            .for_method(usize::from(method.id.0)),
    );
}

/// Simple enum: drop `super(Enum)` and the `(String, int)` header arguments of
/// `this(...)` delegations (ADR 0012 §8).
fn strip_simple_enum_heads(class: &mut ClassDecl) {
    for method in &mut class.methods {
        if !is_ctor(method) {
            continue;
        }
        let Some(body) = &mut method.body else {
            continue;
        };
        let Stmt::Seq(stmts) = &mut body.root else {
            continue;
        };
        match stmts.first_mut() {
            Some(Stmt::CtorCall {
                target: CtorTarget::Super,
                ..
            }) => {
                stmts.remove(0);
            }
            Some(Stmt::CtorCall {
                target: CtorTarget::This,
                args,
            }) if args.len() >= 2 => {
                args.drain(..2);
            }
            _ => {}
        }
    }
}

/// Complex enum (downgraded to `final class`): `super(Enum)` becomes
/// `super()`; the `(String, int, ...)` parameters stay.
fn clear_complex_enum_heads(class: &mut ClassDecl) {
    for method in &mut class.methods {
        if !is_ctor(method) {
            continue;
        }
        let Some(body) = &mut method.body else {
            continue;
        };
        let Some(Stmt::Seq(stmts)) = Some(&mut body.root) else {
            continue;
        };
        if let Some(Stmt::CtorCall {
            target: CtorTarget::Super,
            args,
        }) = stmts.first_mut()
        {
            args.clear();
        }
    }
}

/// Complex enums no longer extend `java.lang.Enum`; any method that reaches
/// for the enum-only API becomes a placeholder.
fn stub_enum_api_calls(class: &mut ClassDecl, diags: &mut Vec<DiagError>) {
    let mut placeholders = Vec::new();
    for (index, method) in class.methods.iter().enumerate() {
        if method.stub.is_some() {
            continue;
        }
        let Some(body) = &method.body else {
            continue;
        };
        if body_calls_enum_api(&body.root, &class.name) {
            placeholders.push((
                index,
                format!(
                    "complex enum method {} calls an enum-only API",
                    method.info.name
                ),
            ));
        }
    }
    for (index, message) in placeholders {
        if let Some(method) = class.methods.get_mut(index) {
            to_placeholder(method, index, diags, message);
        }
    }
}

fn body_calls_enum_api(stmt: &Stmt, class: &ClassRef) -> bool {
    match stmt {
        Stmt::LocalClass(_) => false,
        Stmt::Seq(stmts) => stmts.iter().any(|stmt| body_calls_enum_api(stmt, class)),
        Stmt::VarDecl { init, .. } => init
            .as_ref()
            .is_some_and(|expr| expr_calls_enum_api(expr, class)),
        Stmt::Assign { target, value, .. } => {
            lvalue_calls_enum_api(target, class) || expr_calls_enum_api(value, class)
        }
        Stmt::CtorCall { args, .. } => args.iter().any(|arg| expr_calls_enum_api(arg, class)),
        Stmt::Expr(expr) => expr_calls_enum_api(expr, class),
        Stmt::If { cond, then_, else_ } => {
            expr_calls_enum_api(cond, class)
                || body_calls_enum_api(then_, class)
                || else_
                    .as_ref()
                    .is_some_and(|stmt| body_calls_enum_api(stmt, class))
        }
        Stmt::Switch {
            selector,
            cases,
            default,
        } => {
            expr_calls_enum_api(selector, class)
                || cases.iter().any(|case| {
                    case.body
                        .iter()
                        .any(|stmt| body_calls_enum_api(stmt, class))
                })
                || default
                    .as_ref()
                    .is_some_and(|stmt| body_calls_enum_api(stmt, class))
        }
        Stmt::While { cond, body } => {
            expr_calls_enum_api(cond, class) || body_calls_enum_api(body, class)
        }
        Stmt::DoWhile { body, cond } => {
            body_calls_enum_api(body, class) || expr_calls_enum_api(cond, class)
        }
        Stmt::For {
            init,
            cond,
            update,
            body,
        } => {
            init.iter().any(|stmt| body_calls_enum_api(stmt, class))
                || cond
                    .as_ref()
                    .is_some_and(|expr| expr_calls_enum_api(expr, class))
                || update.iter().any(|stmt| body_calls_enum_api(stmt, class))
                || body_calls_enum_api(body, class)
        }
        Stmt::ForEach { iterable, body, .. } => {
            expr_calls_enum_api(iterable, class) || body_calls_enum_api(body, class)
        }
        Stmt::Try {
            resources,
            body,
            catches,
            finally_,
        } => {
            resources
                .iter()
                .any(|resource| expr_calls_enum_api(&resource.init, class))
                || body_calls_enum_api(body, class)
                || catches
                    .iter()
                    .any(|clause| body_calls_enum_api(&clause.body, class))
                || finally_
                    .as_ref()
                    .is_some_and(|stmt| body_calls_enum_api(stmt, class))
        }
        Stmt::Labeled { body, .. } => body_calls_enum_api(body, class),
        Stmt::Break(_) | Stmt::Continue(_) => false,
        Stmt::MonitorEnter(expr) | Stmt::MonitorExit(expr) => expr_calls_enum_api(expr, class),
        Stmt::Synchronized { lock, body } => {
            expr_calls_enum_api(lock, class) || body_calls_enum_api(body, class)
        }
        Stmt::Return(Some(expr)) => expr_calls_enum_api(expr, class),
        Stmt::Throw(expr) => expr_calls_enum_api(expr, class),
        Stmt::Assert { cond, detail } => {
            expr_calls_enum_api(cond, class)
                || detail
                    .as_ref()
                    .is_some_and(|expr| expr_calls_enum_api(expr, class))
        }
        Stmt::Return(None) | Stmt::Empty => false,
    }
}

fn lvalue_calls_enum_api(target: &LValue, class: &ClassRef) -> bool {
    match target {
        LValue::Local(_) => false,
        LValue::Field { target, .. } => target
            .as_ref()
            .is_some_and(|expr| expr_calls_enum_api(expr, class)),
        LValue::Array { array, index } => {
            expr_calls_enum_api(array, class) || expr_calls_enum_api(index, class)
        }
    }
}

fn expr_calls_enum_api(expr: &Expr, class: &ClassRef) -> bool {
    if let ExprKind::Invoke { owner, name, .. } = &expr.kind {
        let enum_api = matches!(
            &**name,
            "name" | "ordinal" | "compareTo" | "getDeclaringClass" | "values" | "valueOf"
        );
        if enum_api && (owner == class || owner.as_str() == "java/lang/Enum") {
            return true;
        }
    }
    match &expr.kind {
        ExprKind::NewAnon { args, .. } => args.iter().any(|arg| expr_calls_enum_api(arg, class)),
        ExprKind::Capture { .. } => false,
        ExprKind::FieldGet { target, .. } => target
            .as_ref()
            .is_some_and(|expr| expr_calls_enum_api(expr, class)),
        ExprKind::ArrayLoad { array, index } => {
            expr_calls_enum_api(array, class) || expr_calls_enum_api(index, class)
        }
        ExprKind::Invoke { args, .. } => args.iter().any(|arg| expr_calls_enum_api(arg, class)),
        ExprKind::NewArray { dims, .. } => dims.iter().any(|dim| expr_calls_enum_api(dim, class)),
        ExprKind::ArrayInit { values, .. } => {
            values.iter().any(|value| expr_calls_enum_api(value, class))
        }
        ExprKind::Cast { value, .. } => expr_calls_enum_api(value, class),
        ExprKind::BinOp { lhs, rhs, .. } => {
            expr_calls_enum_api(lhs, class) || expr_calls_enum_api(rhs, class)
        }
        ExprKind::UnOp { value, .. } => expr_calls_enum_api(value, class),
        ExprKind::InstanceOf { value, .. } => expr_calls_enum_api(value, class),
        ExprKind::Length(value) => expr_calls_enum_api(value, class),
        ExprKind::Ternary { cond, then_, else_ } => {
            expr_calls_enum_api(cond, class)
                || expr_calls_enum_api(then_, class)
                || expr_calls_enum_api(else_, class)
        }
        ExprKind::Lambda { captures, .. } => captures
            .iter()
            .any(|capture| expr_calls_enum_api(capture, class)),
        ExprKind::MethodRef { receiver, .. } => receiver
            .as_ref()
            .is_some_and(|receiver| expr_calls_enum_api(receiver, class)),
        ExprKind::Const(_) | ExprKind::Local(_) | ExprKind::New(_) | ExprKind::OuterThis { .. } => {
            false
        }
    }
}

fn count_field_writes(stmt: &Stmt, owner: &ClassRef, name: &Arc<str>, desc: &TypeRef) -> usize {
    if is_field_store(stmt, owner, name, desc) {
        return 1;
    }
    match stmt {
        Stmt::Seq(stmts) => stmts
            .iter()
            .map(|stmt| count_field_writes(stmt, owner, name, desc))
            .sum(),
        Stmt::If { then_, else_, .. } => {
            count_field_writes(then_, owner, name, desc)
                + else_
                    .as_ref()
                    .map_or(0, |stmt| count_field_writes(stmt, owner, name, desc))
        }
        Stmt::Switch { cases, default, .. } => {
            cases
                .iter()
                .map(|case| {
                    case.body
                        .iter()
                        .map(|stmt| count_field_writes(stmt, owner, name, desc))
                        .sum::<usize>()
                })
                .sum::<usize>()
                + default
                    .as_ref()
                    .map_or(0, |stmt| count_field_writes(stmt, owner, name, desc))
        }
        Stmt::While { body, .. } | Stmt::DoWhile { body, .. } | Stmt::Labeled { body, .. } => {
            count_field_writes(body, owner, name, desc)
        }
        Stmt::For {
            init, update, body, ..
        } => {
            init.iter()
                .map(|stmt| count_field_writes(stmt, owner, name, desc))
                .sum::<usize>()
                + update
                    .iter()
                    .map(|stmt| count_field_writes(stmt, owner, name, desc))
                    .sum::<usize>()
                + count_field_writes(body, owner, name, desc)
        }
        Stmt::ForEach { body, .. } => count_field_writes(body, owner, name, desc),
        Stmt::Break(_) | Stmt::Continue(_) => 0,
        _ => 0,
    }
}

fn is_field_store(stmt: &Stmt, owner: &ClassRef, name: &Arc<str>, desc: &TypeRef) -> bool {
    matches!(
        stmt,
        Stmt::Assign {
            target: LValue::Field { target: Some(_), owner: target_owner, name: target_name, desc: target_desc, is_static: false },
            ..
        } if target_owner == owner && target_name == name && target_desc == desc
    )
}

fn this_field_store<'a>(
    stmt: &'a Stmt,
    class: &ClassDecl,
) -> Option<(Arc<str>, TypeRef, &'a Expr)> {
    let Stmt::Assign {
        op: None,
        target:
            LValue::Field {
                target: Some(receiver),
                owner,
                name,
                desc,
                is_static: false,
            },
        value,
    } = stmt
    else {
        return None;
    };
    if owner != &class.name || !is_this(receiver) {
        return None;
    }
    Some((name.clone(), desc.clone(), value))
}

fn is_this(expr: &Expr) -> bool {
    matches!(
        expr.kind,
        ExprKind::Local(LocalId {
            slot: 0,
            version: 0
        })
    )
}

/// The recovered initializer must be evaluable at the declaration site, so it
/// may not read constructor parameters or locals (only `this`).
fn param_free(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::NewAnon { args, .. } => args.iter().all(param_free),
        ExprKind::Capture { .. } => false,
        ExprKind::Local(local) => local.slot == 0,
        ExprKind::FieldGet { target, .. } => target.as_ref().is_none_or(|expr| param_free(expr)),
        ExprKind::ArrayLoad { array, index } => param_free(array) && param_free(index),
        ExprKind::Invoke { args, .. } => args.iter().all(param_free),
        ExprKind::NewArray { dims, .. } => dims.iter().all(param_free),
        ExprKind::ArrayInit { values, .. } => values.iter().all(param_free),
        ExprKind::Cast { value, .. } => param_free(value),
        ExprKind::BinOp { lhs, rhs, .. } => param_free(lhs) && param_free(rhs),
        ExprKind::UnOp { value, .. } => param_free(value),
        ExprKind::InstanceOf { value, .. } => param_free(value),
        ExprKind::Length(value) => param_free(value),
        ExprKind::Ternary { cond, then_, else_ } => {
            param_free(cond) && param_free(then_) && param_free(else_)
        }
        ExprKind::Lambda { captures, .. } => captures.iter().all(param_free),
        ExprKind::MethodRef { receiver, .. } => receiver.as_ref().is_none_or(|r| param_free(r)),
        ExprKind::Const(_) | ExprKind::New(_) | ExprKind::OuterThis { .. } => true,
    }
}

fn stmt_equivalent(left: &Stmt, right: &Stmt) -> bool {
    match (left, right) {
        (
            Stmt::Assign {
                target: left_target,
                op: None,
                value: left_value,
            },
            Stmt::Assign {
                target: right_target,
                op: None,
                value: right_value,
            },
        ) => {
            lvalue_equivalent(left_target, right_target) && expr_equivalent(left_value, right_value)
        }
        _ => false,
    }
}

fn lvalue_equivalent(left: &LValue, right: &LValue) -> bool {
    match (left, right) {
        (LValue::Local(left), LValue::Local(right)) => left == right,
        (
            LValue::Field {
                target: left_target,
                owner: left_owner,
                name: left_name,
                desc: left_desc,
                is_static: left_static,
            },
            LValue::Field {
                target: right_target,
                owner: right_owner,
                name: right_name,
                desc: right_desc,
                is_static: right_static,
            },
        ) => {
            left_owner == right_owner
                && left_name == right_name
                && left_desc == right_desc
                && left_static == right_static
                && option_expr_equivalent(left_target.as_ref(), right_target.as_ref())
        }
        (
            LValue::Array {
                array: left_array,
                index: left_index,
            },
            LValue::Array {
                array: right_array,
                index: right_index,
            },
        ) => expr_equivalent(left_array, right_array) && expr_equivalent(left_index, right_index),
        _ => false,
    }
}

fn option_expr_equivalent(left: Option<&Expr>, right: Option<&Expr>) -> bool {
    match (left, right) {
        (Some(left), Some(right)) => expr_equivalent(left, right),
        (None, None) => true,
        _ => false,
    }
}

/// Structural expression equality with `LocalId` diagonal consistency; the
/// two constructors' `TypeTable`s are independent, so `ty`/`bci` are ignored.
fn expr_equivalent(left: &Expr, right: &Expr) -> bool {
    match (&left.kind, &right.kind) {
        (ExprKind::Const(left), ExprKind::Const(right)) => constant_equivalent(left, right),
        (ExprKind::Local(left), ExprKind::Local(right)) => left == right,
        (
            ExprKind::FieldGet {
                target: left_target,
                owner: left_owner,
                name: left_name,
                desc: left_desc,
                is_static: left_static,
            },
            ExprKind::FieldGet {
                target: right_target,
                owner: right_owner,
                name: right_name,
                desc: right_desc,
                is_static: right_static,
            },
        ) => {
            left_owner == right_owner
                && left_name == right_name
                && left_desc == right_desc
                && left_static == right_static
                && option_expr_equivalent(
                    left_target.as_ref().map(|target| &**target),
                    right_target.as_ref().map(|target| &**target),
                )
        }
        (
            ExprKind::ArrayLoad {
                array: left_array,
                index: left_index,
            },
            ExprKind::ArrayLoad {
                array: right_array,
                index: right_index,
            },
        ) => expr_equivalent(left_array, right_array) && expr_equivalent(left_index, right_index),
        (
            ExprKind::Invoke {
                kind: left_kind,
                owner: left_owner,
                name: left_name,
                desc: left_desc,
                args: left_args,
            },
            ExprKind::Invoke {
                kind: right_kind,
                owner: right_owner,
                name: right_name,
                desc: right_desc,
                args: right_args,
            },
        ) => {
            left_kind == right_kind
                && left_owner == right_owner
                && left_name == right_name
                && left_desc == right_desc
                && expr_list_equivalent(left_args, right_args)
        }
        (ExprKind::New(left), ExprKind::New(right)) => left == right,
        (
            ExprKind::NewArray {
                elem: left_elem,
                dims: left_dims,
            },
            ExprKind::NewArray {
                elem: right_elem,
                dims: right_dims,
            },
        ) => left_elem == right_elem && expr_list_equivalent(left_dims, right_dims),
        (
            ExprKind::Cast {
                value: left_value,
                to: left_to,
            },
            ExprKind::Cast {
                value: right_value,
                to: right_to,
            },
        ) => left_to == right_to && expr_equivalent(left_value, right_value),
        (
            ExprKind::BinOp {
                op: left_op,
                lhs: left_lhs,
                rhs: left_rhs,
            },
            ExprKind::BinOp {
                op: right_op,
                lhs: right_lhs,
                rhs: right_rhs,
            },
        ) => {
            left_op == right_op
                && expr_equivalent(left_lhs, right_lhs)
                && expr_equivalent(left_rhs, right_rhs)
        }
        (
            ExprKind::UnOp {
                op: left_op,
                value: left_value,
            },
            ExprKind::UnOp {
                op: right_op,
                value: right_value,
            },
        ) => left_op == right_op && expr_equivalent(left_value, right_value),
        (
            ExprKind::InstanceOf {
                value: left_value,
                ty: left_ty,
            },
            ExprKind::InstanceOf {
                value: right_value,
                ty: right_ty,
            },
        ) => left_ty == right_ty && expr_equivalent(left_value, right_value),
        (ExprKind::Length(left), ExprKind::Length(right)) => expr_equivalent(left, right),
        (
            ExprKind::Ternary {
                cond: left_cond,
                then_: left_then,
                else_: left_else,
            },
            ExprKind::Ternary {
                cond: right_cond,
                then_: right_then,
                else_: right_else,
            },
        ) => {
            expr_equivalent(left_cond, right_cond)
                && expr_equivalent(left_then, right_then)
                && expr_equivalent(left_else, right_else)
        }
        _ => false,
    }
}

fn expr_list_equivalent(left: &[Expr], right: &[Expr]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .all(|(left, right)| expr_equivalent(left, right))
}

fn constant_equivalent(left: &Constant, right: &Constant) -> bool {
    match (left, right) {
        (Constant::Float(left), Constant::Float(right)) => left.to_bits() == right.to_bits(),
        (Constant::Double(left), Constant::Double(right)) => left.to_bits() == right.to_bits(),
        _ => left == right,
    }
}

fn stmt_exprs_mut(stmt: &mut Stmt) -> Vec<&mut Expr> {
    let mut exprs = Vec::new();
    match stmt {
        Stmt::VarDecl { init, .. } => exprs.extend(init.as_mut()),
        Stmt::Assign { value, .. } => exprs.push(value),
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
        Stmt::Try { resources, .. } => exprs.extend(resources.iter_mut().map(|r| &mut r.init)),
        _ => {}
    }
    exprs
}

fn stmt_children_mut(stmt: &mut Stmt) -> Vec<&mut Stmt> {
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
        | Stmt::For { body, .. }
        | Stmt::ForEach { body, .. }
        | Stmt::Labeled { body, .. }
        | Stmt::Synchronized { body, .. } => children.push(body.as_mut()),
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
        _ => {}
    }
    children
}

fn expr_children_mut(expr: &mut Expr) -> Vec<&mut Expr> {
    let mut children = Vec::new();
    match &mut expr.kind {
        ExprKind::Const(_)
        | ExprKind::Local(_)
        | ExprKind::OuterThis { .. }
        | ExprKind::New(_)
        | ExprKind::Capture { .. } => {}
        ExprKind::FieldGet { target, .. } => {
            if let Some(target) = target {
                children.push(target.as_mut());
            }
        }
        ExprKind::ArrayLoad { array, index } => {
            children.push(array.as_mut());
            children.push(index.as_mut());
        }
        ExprKind::Invoke { args, .. } => children.extend(args.iter_mut()),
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
        ExprKind::NewAnon { args, .. } => children.extend(args.iter_mut()),
    }
    children
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::body::Body;
    use crate::ir::table::{TypeTable, VarTable};
    use crate::ir::unit::FieldDecl;
    use crate::model::{FieldInfo, MethodDescriptor, MethodInfo};

    fn class_ref(name: &str) -> ClassRef {
        ClassRef::new(name)
    }

    fn field(name: &str, flags: AccessFlags) -> FieldDecl {
        FieldDecl {
            info: Arc::new(FieldInfo {
                flags,
                name: Arc::from(name),
                desc: TypeRef::int(),
                signature: None,
                constant: None,
            }),
            init: None,
        }
    }

    fn ctor(name: &str, desc: &str, body: Body, stub: Option<DiagCode>) -> MethodDecl {
        MethodDecl {
            id: crate::ir::unit::MethodId(0),
            info: Arc::new(MethodInfo {
                flags: AccessFlags::PUBLIC,
                name: Arc::from(name),
                desc: MethodDescriptor::parse(desc).expect("descriptor"),
                signature: None,
                exceptions: Vec::new(),
                code: None,
            }),
            body: Some(body),
            elided_params: 0,
            enum_header: false,
            accessor_marker: false,
            override_annotation: false,
            stub,
            param_slots: None,
        }
    }

    fn class(fields: Vec<FieldDecl>, methods: Vec<MethodDecl>) -> ClassDecl {
        ClassDecl {
            name: class_ref("demo/T"),
            kind: crate::ir::unit::ClassKind::TopLevel,
            inner_name: None,
            standalone: false,
            captures: Vec::new(),
            initializer: None,
            flags: AccessFlags::PUBLIC,
            super_: Some(class_ref("demo/Base")),
            interfaces: Vec::new(),
            signature: None,
            fields,
            methods,
            static_init: None,
            inner: Vec::new(),
            enum_constants: Vec::new(),
        }
    }

    fn unit(class: ClassDecl) -> Unit {
        Unit {
            package: Some(Arc::from("demo")),
            root: class,
            diags: Vec::new(),
        }
    }

    fn body(stmts: Vec<Stmt>) -> Body {
        Body {
            root: Stmt::Seq(stmts),
            types: TypeTable::default(),
            vars: VarTable::default(),
        }
    }

    fn local(slot: u16) -> Expr {
        Expr::new(
            ExprKind::Local(LocalId::new(slot, 0)),
            crate::ir::table::TypeVarId(0),
            0,
        )
    }

    fn int_const(value: i32) -> Expr {
        Expr::new(
            ExprKind::Const(Constant::Int(value)),
            crate::ir::table::TypeVarId(0),
            0,
        )
    }

    fn static_store(name: &str, value: Expr) -> Stmt {
        Stmt::Assign {
            op: None,
            target: LValue::Field {
                target: None,
                owner: class_ref("demo/T"),
                name: Arc::from(name),
                desc: TypeRef::int(),
                is_static: true,
            },
            value,
        }
    }

    fn interface(fields: Vec<FieldDecl>, static_init: Option<Body>) -> ClassDecl {
        let mut decl = class(fields, Vec::new());
        decl.flags = AccessFlags::PUBLIC | AccessFlags::INTERFACE;
        decl.super_ = None;
        decl.static_init = static_init;
        decl
    }

    fn int_init(field: &FieldDecl) -> Option<i32> {
        match field.init.as_ref().map(|init| &init.expr.kind) {
            Some(ExprKind::Const(Constant::Int(value))) => Some(*value),
            _ => None,
        }
    }

    fn this_store(name: &str, value: Expr) -> Stmt {
        Stmt::Assign {
            op: None,
            target: LValue::Field {
                target: Some(local(0)),
                owner: class_ref("demo/T"),
                name: Arc::from(name),
                desc: TypeRef::int(),
                is_static: false,
            },
            value,
        }
    }

    fn super_call(args: Vec<Expr>) -> Stmt {
        Stmt::CtorCall {
            target: CtorTarget::Super,
            args,
        }
    }

    fn this_call(args: Vec<Expr>) -> Stmt {
        Stmt::CtorCall {
            target: CtorTarget::This,
            args,
        }
    }

    fn method_of(id: u16, name: &str, desc: &str, body: Body) -> MethodDecl {
        let mut method = ctor(name, desc, body, None);
        method.id = crate::ir::unit::MethodId(id);
        method
    }

    fn ret() -> Stmt {
        Stmt::Return(None)
    }

    fn field_of(name: &str, flags: AccessFlags) -> FieldDecl {
        field(name, flags)
    }

    /// The complete fold: every statement is a top-level store to this
    /// interface's own field, so each value moves back to its declaration and
    /// the block disappears without a diagnostic (spec §6.1).
    #[test]
    fn interface_stores_fold_back_to_their_declarations() {
        let mut decl = interface(
            vec![
                field_of("A", AccessFlags::STATIC | AccessFlags::FINAL),
                field_of("B", AccessFlags::STATIC | AccessFlags::FINAL),
            ],
            Some(body(vec![
                static_store("A", int_const(1)),
                static_store("B", int_const(2)),
                ret(),
            ])),
        );
        let mut diags = Vec::new();
        promote_interface_static_init(&mut decl, &mut diags);
        assert!(decl.static_init.is_none(), "the block never survives");
        assert_eq!(int_init(&decl.fields[0]), Some(1));
        assert_eq!(int_init(&decl.fields[1]), Some(2));
        assert!(diags.is_empty(), "a complete fold is not a degradation");
    }

    /// Prefix folding stops at the first statement it cannot fold. Statements
    /// before it keep their real values; the dropped rest leaves the untouched
    /// finals on the JVM default, and exactly one degraded code says why
    /// (ADR 0029 §4).
    #[test]
    fn a_prefix_fold_stops_at_the_first_unfoldable_statement() {
        let mut decl = interface(
            vec![
                field_of("A", AccessFlags::STATIC | AccessFlags::FINAL),
                field_of("B", AccessFlags::STATIC | AccessFlags::FINAL),
                field_of("C", AccessFlags::STATIC | AccessFlags::FINAL),
            ],
            Some(body(vec![
                static_store("A", int_const(1)),
                Stmt::If {
                    cond: int_const(1),
                    then_: Box::new(static_store("B", int_const(2))),
                    else_: None,
                },
                static_store("C", int_const(3)),
                ret(),
            ])),
        );
        let mut diags = Vec::new();
        promote_interface_static_init(&mut decl, &mut diags);
        assert!(decl.static_init.is_none(), "the block never survives");
        assert_eq!(
            int_init(&decl.fields[0]),
            Some(1),
            "the folded prefix holds"
        );
        assert_eq!(
            int_init(&decl.fields[1]),
            Some(0),
            "the dropped store's target defaults"
        );
        assert_eq!(
            int_init(&decl.fields[2]),
            Some(0),
            "later stores are dropped too"
        );
        assert_eq!(diags.len(), 1, "one root cause, one diagnostic");
        assert_eq!(diags[0].code, DiagCode::StaticInitDropped);
        assert_eq!(diags[0].stage, Stage::Inits);
        assert_eq!(diags[0].owner(), Some(&class_ref("demo/T")));
        assert!(
            diags[0].message.contains("2"),
            "the message counts the defaulted fields: {}",
            diags[0].message
        );
    }

    /// A store to another class is not a prefix fold target. The fold stops at
    /// that statement, so the interface's own field keeps its default.
    #[test]
    fn a_store_to_another_class_stops_the_fold() {
        let mut other = static_store("A", int_const(1));
        if let Stmt::Assign {
            target: LValue::Field { owner, .. },
            ..
        } = &mut other
        {
            *owner = class_ref("demo/Other");
        }
        let mut decl = interface(
            vec![field_of("A", AccessFlags::STATIC | AccessFlags::FINAL)],
            Some(body(vec![other, ret()])),
        );
        let mut diags = Vec::new();
        promote_interface_static_init(&mut decl, &mut diags);
        assert_eq!(int_init(&decl.fields[0]), Some(0));
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].code, DiagCode::StaticInitDropped);
    }

    /// A field that already has an initializer (hand-written `ConstantValue`
    /// plus store) stops the fold: the constant stays, the remaining statements
    /// are dropped (ADR 0029 §4).
    #[test]
    fn a_field_with_an_initializer_stops_the_fold() {
        let mut decl = interface(
            vec![field_of("A", AccessFlags::STATIC | AccessFlags::FINAL)],
            Some(body(vec![static_store("A", int_const(1))])),
        );
        decl.fields[0].init = Some(FieldInit {
            expr: int_const(9),
            types: Arc::new(TypeTable::default()),
        });
        let mut diags = Vec::new();
        promote_interface_static_init(&mut decl, &mut diags);
        assert_eq!(int_init(&decl.fields[0]), Some(9), "the constant is kept");
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].code, DiagCode::StaticInitDropped);
    }

    /// A body that is not a store sequence folds nothing: everything defaults
    /// and the same single degraded code is recorded. `inits` never returns a
    /// class-level failure for an interface static initializer.
    #[test]
    fn a_non_sequence_interface_body_drops_the_whole_block() {
        let mut decl = interface(
            vec![field_of("A", AccessFlags::STATIC | AccessFlags::FINAL)],
            Some(body(vec![Stmt::If {
                cond: int_const(1),
                then_: Box::new(Stmt::Empty),
                else_: None,
            }])),
        );
        let mut diags = Vec::new();
        promote_interface_static_init(&mut decl, &mut diags);
        assert_eq!(int_init(&decl.fields[0]), Some(0));
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].code, DiagCode::StaticInitDropped);
        assert_eq!(diags[0].stage, Stage::Inits);
    }

    /// A constant body prints no constructor: its residual `<init>` becomes the
    /// instance initializer block. The declaration has exactly one initializer
    /// slot, so a second one is an internal error, not a silent overwrite
    /// (ADR 0021 §2).
    #[test]
    fn a_constant_body_that_already_has_an_initializer_fails() {
        let residual = || {
            body(vec![
                super_call(Vec::new()),
                Stmt::Expr(int_const(7)),
                ret(),
            ])
        };
        let mut decl = class(vec![], vec![method_of(0, "<init>", "()V", residual())]);
        decl.kind = crate::ir::unit::ClassKind::EnumConstantBody;
        decl.initializer = Some(body(vec![Stmt::Expr(int_const(0))]));
        let error = demote_constant_body_ctor(&mut decl).expect_err("two initializers");
        assert_eq!(error.code, DiagCode::EmitFailed);
        assert!(
            error.message.contains("was already set"),
            "{}",
            error.message
        );

        // The healthy shape: the residual statements replace the empty slot.
        let mut decl = class(vec![], vec![method_of(0, "<init>", "()V", residual())]);
        decl.kind = crate::ir::unit::ClassKind::EnumConstantBody;
        demote_constant_body_ctor(&mut decl).expect("demote");
        assert!(decl.methods.is_empty(), "a constant body prints no ctor");
        assert!(
            decl.initializer.is_some(),
            "the residual becomes the initializer"
        );
    }

    #[test]
    fn shared_prefix_is_promoted_and_the_rest_stays() {
        let first = body(vec![
            super_call(Vec::new()),
            this_store("a", int_const(1)),
            this_store("b", int_const(2)),
            ret(),
        ]);
        let second = body(vec![
            super_call(Vec::new()),
            this_store("a", int_const(1)),
            this_store("b", int_const(3)),
            ret(),
        ]);
        let mut unit = unit(class(
            vec![
                field_of("a", AccessFlags::empty()),
                field_of("b", AccessFlags::empty()),
            ],
            vec![
                method_of(1, "<init>", "()V", first),
                method_of(2, "<init>", "(I)V", second),
            ],
        ));
        fold(&mut unit).expect("fold");

        assert!(unit.root.fields[0].init.is_some(), "shared a is promoted");
        assert!(unit.root.fields[1].init.is_none(), "b differs");
        let Stmt::Seq(stmts) = &unit.root.methods[0].body.as_ref().expect("body").root else {
            panic!("seq")
        };
        assert_eq!(stmts.len(), 3, "only the shared a=1 prefix is removed");
        assert!(matches!(stmts[1], Stmt::Assign { .. }), "b=2 stays");
        let Stmt::Seq(stmts) = &unit.root.methods[1].body.as_ref().expect("body").root else {
            panic!("seq")
        };
        assert!(matches!(stmts[1], Stmt::Assign { .. }), "b=3 stays");
    }

    #[test]
    fn parameter_dependent_store_stops_the_prefix() {
        let mut first = body(vec![
            super_call(Vec::new()),
            this_store("a", local(1)),
            this_store("b", int_const(2)),
            ret(),
        ]);
        // The final field repair must not be involved; use plain fields.
        let _ = &mut first;
        let mut unit = unit(class(
            vec![
                field_of("a", AccessFlags::empty()),
                field_of("b", AccessFlags::empty()),
            ],
            vec![method_of(0, "<init>", "(I)V", first)],
        ));
        fold(&mut unit).expect("fold");
        assert!(unit.root.fields[0].init.is_none());
        assert!(
            unit.root.fields[1].init.is_none(),
            "only a leading param-free run"
        );
    }

    #[test]
    fn initializer_with_a_parameter_is_not_promoted() {
        let stmts = vec![super_call(Vec::new()), this_store("a", local(1)), ret()];
        let mut unit = unit(class(
            vec![field_of("a", AccessFlags::empty())],
            vec![method_of(0, "<init>", "(I)V", body(stmts))],
        ));
        fold(&mut unit).expect("fold");
        assert!(unit.root.fields[0].init.is_none());
    }

    #[test]
    fn missing_blank_final_is_zero_filled_after_the_head() {
        let stmts = vec![super_call(Vec::new()), ret()];
        let mut unit = unit(class(
            vec![field_of("f", AccessFlags::FINAL)],
            vec![method_of(0, "<init>", "()V", body(stmts))],
        ));
        fold(&mut unit).expect("fold");
        let Stmt::Seq(stmts) = &unit.root.methods[0].body.as_ref().expect("body").root else {
            panic!("seq")
        };
        assert!(matches!(stmts[0], Stmt::CtorCall { .. }));
        match &stmts[1] {
            Stmt::Assign { value, .. } => {
                assert!(matches!(value.kind, ExprKind::Const(Constant::Int(0))))
            }
            other => panic!("expected zero fill, got {other:?}"),
        }
    }

    #[test]
    fn blank_final_assigned_twice_makes_a_placeholder() {
        let stmts = vec![
            super_call(Vec::new()),
            this_store("f", int_const(1)),
            this_store("f", int_const(2)),
            ret(),
        ];
        let mut unit = unit(class(
            vec![field_of("f", AccessFlags::FINAL)],
            vec![method_of(0, "<init>", "()V", body(stmts))],
        ));
        fold(&mut unit).expect("fold");
        assert_eq!(unit.root.methods[0].stub, Some(DiagCode::Unrepresentable));
        assert!(unit
            .diags
            .iter()
            .any(|diag| diag.code == DiagCode::Unrepresentable && diag.stage == Stage::Inits));
    }

    #[test]
    fn blank_final_assigned_below_the_top_level_makes_a_placeholder() {
        let nested = Stmt::If {
            cond: Expr::new(
                ExprKind::Const(Constant::Boolean(true)),
                crate::ir::table::TypeVarId(0),
                0,
            ),
            then_: Box::new(this_store("f", int_const(1))),
            else_: None,
        };
        let stmts = vec![super_call(Vec::new()), nested, ret()];
        let mut unit = unit(class(
            vec![field_of("f", AccessFlags::FINAL)],
            vec![method_of(0, "<init>", "()V", body(stmts))],
        ));
        fold(&mut unit).expect("fold");
        assert_eq!(unit.root.methods[0].stub, Some(DiagCode::Unrepresentable));
    }

    #[test]
    fn initialized_final_must_not_be_reassigned() {
        let stmts = vec![
            super_call(Vec::new()),
            this_store("f", int_const(1)),
            this_store("f", int_const(2)),
            ret(),
        ];
        let mut decl = field_of("f", AccessFlags::FINAL);
        decl.init = Some(FieldInit {
            expr: int_const(7),
            types: Arc::new(TypeTable::default()),
        });
        let mut unit = unit(class(
            vec![decl],
            vec![method_of(0, "<init>", "()V", body(stmts))],
        ));
        fold(&mut unit).expect("fold");
        assert_eq!(unit.root.methods[0].stub, Some(DiagCode::Unrepresentable));
    }

    #[test]
    fn delegated_constructor_is_exempt_from_blank_final_coverage() {
        let delegated = body(vec![this_call(Vec::new()), ret()]);
        let target = body(vec![super_call(Vec::new()), ret()]);
        let mut unit = unit(class(
            vec![field_of("f", AccessFlags::FINAL)],
            vec![
                method_of(0, "<init>", "()V", delegated),
                method_of(1, "<init>", "(I)V", target),
            ],
        ));
        fold(&mut unit).expect("fold");
        let Stmt::Seq(stmts) = &unit.root.methods[0].body.as_ref().expect("body").root else {
            panic!("seq")
        };
        assert!(matches!(
            stmts[0],
            Stmt::CtorCall {
                target: CtorTarget::This,
                ..
            }
        ));
        assert_eq!(stmts.len(), 2, "no fill in the delegated constructor");
    }

    #[test]
    fn simple_enum_drops_the_head() {
        let mut target = method_of(
            0,
            "<init>",
            "(Ljava/lang/String;I)V",
            body(vec![super_call(vec![local(1), local(2)]), ret()]),
        );
        target.enum_header = true;
        target.elided_params = 2;
        let mut delegated = method_of(
            1,
            "<init>",
            "(Ljava/lang/String;II)V",
            body(vec![this_call(vec![local(1), local(2), local(3)]), ret()]),
        );
        delegated.enum_header = true;
        delegated.elided_params = 2;
        let mut decl = class(vec![], vec![target, delegated]);
        decl.flags = AccessFlags::PUBLIC | AccessFlags::FINAL | AccessFlags::ENUM;
        decl.super_ = Some(class_ref("java/lang/Enum"));
        let mut unit = unit(decl);
        fold(&mut unit).expect("fold");
        let Stmt::Seq(stmts) = &unit.root.methods[0].body.as_ref().expect("body").root else {
            panic!("seq")
        };
        assert!(matches!(stmts[0], Stmt::Return(None)), "super head removed");
        let Stmt::Seq(stmts) = &unit.root.methods[1].body.as_ref().expect("body").root else {
            panic!("seq")
        };
        match &stmts[0] {
            Stmt::CtorCall { args, .. } => {
                assert_eq!(args.len(), 1, "only the source argument stays");
            }
            other => panic!("expected this(...), got {other:?}"),
        }
    }

    #[test]
    fn complex_enum_replaces_super_arguments_with_empty_super() {
        let mut decl = class(
            vec![],
            vec![method_of(
                0,
                "<init>",
                "(Ljava/lang/String;II)V",
                body(vec![super_call(vec![local(1), local(2)]), ret()]),
            )],
        );
        decl.flags = AccessFlags::PUBLIC | AccessFlags::FINAL | AccessFlags::ENUM;
        decl.super_ = Some(class_ref("java/lang/Enum"));
        let mut unit = unit(decl);
        fold(&mut unit).expect("fold");
        let Stmt::Seq(stmts) = &unit.root.methods[0].body.as_ref().expect("body").root else {
            panic!("seq")
        };
        match &stmts[0] {
            Stmt::CtorCall {
                target: CtorTarget::Super,
                args,
            } => assert!(args.is_empty()),
            other => panic!("expected super(), got {other:?}"),
        }
    }

    #[test]
    fn complex_enum_enum_api_call_becomes_a_placeholder() {
        let ordinal = Expr::new(
            ExprKind::Invoke {
                kind: crate::ir::InvokeKind::Virtual,
                owner: class_ref("demo/T"),
                name: Arc::from("ordinal"),
                desc: MethodDescriptor::parse("()I").expect("descriptor"),
                args: vec![local(0)],
            },
            crate::ir::table::TypeVarId(0),
            0,
        );
        let mut decl = class(
            vec![],
            vec![
                method_of(
                    0,
                    "<init>",
                    "(Ljava/lang/String;II)V",
                    body(vec![super_call(vec![local(1), local(2)]), ret()]),
                ),
                method_of(1, "rank", "()I", body(vec![Stmt::Return(Some(ordinal))])),
            ],
        );
        decl.flags = AccessFlags::PUBLIC | AccessFlags::FINAL | AccessFlags::ENUM;
        decl.super_ = Some(class_ref("java/lang/Enum"));
        let mut unit = unit(decl);
        fold(&mut unit).expect("fold");
        assert_eq!(unit.root.methods[1].stub, Some(DiagCode::Unrepresentable));
    }

    #[test]
    fn missing_constructor_head_is_class_level() {
        let mut unit = unit(class(
            vec![],
            vec![method_of(0, "<init>", "()V", body(vec![ret()]))],
        ));
        let error = fold(&mut unit).expect_err("missing head");
        assert_eq!(error.code, DiagCode::CtorUnrepresentable);
    }

    #[test]
    fn object_constructor_may_omit_the_head() {
        let mut decl = class(
            vec![],
            vec![method_of(0, "<init>", "()V", body(vec![ret()]))],
        );
        decl.super_ = None;
        let mut unit = unit(decl);
        fold(&mut unit).expect("Object has no head");
    }

    /// ADR 0012 §8 with §6: a refused enum constructor keeps its head as the
    /// placeholder body, and `inits` still normalizes it. A degraded enum
    /// reduces `super(Enum)` to `super()`; a simple enum drops it.
    #[test]
    fn a_refused_enum_constructor_still_normalizes_its_head() {
        let mut degraded = class(
            vec![],
            vec![ctor(
                "<init>",
                "(Ljava/lang/String;II)V",
                body(vec![super_call(vec![local(1), local(2)])]),
                Some(DiagCode::Unrepresentable),
            )],
        );
        degraded.flags = AccessFlags::PUBLIC | AccessFlags::FINAL | AccessFlags::ENUM;
        degraded.super_ = Some(class_ref("java/lang/Enum"));
        let mut degraded_unit = unit(degraded);
        fold(&mut degraded_unit).expect("fold");
        let Stmt::Seq(stmts) = &degraded_unit.root.methods[0]
            .body
            .as_ref()
            .expect("body")
            .root
        else {
            panic!("seq")
        };
        assert!(
            matches!(&stmts[0], Stmt::CtorCall { target: CtorTarget::Super, args } if args.is_empty()),
            "the degraded enum prints `super()`: {stmts:?}"
        );

        let mut simple = ctor(
            "<init>",
            "(Ljava/lang/String;II)V",
            body(vec![super_call(vec![local(1), local(2)])]),
            Some(DiagCode::Unrepresentable),
        );
        simple.enum_header = true;
        let mut simple_decl = class(vec![], vec![simple]);
        simple_decl.flags = AccessFlags::PUBLIC | AccessFlags::ENUM;
        simple_decl.super_ = Some(class_ref("java/lang/Enum"));
        let mut simple_unit = unit(simple_decl);
        fold(&mut simple_unit).expect("fold");
        let Stmt::Seq(stmts) = &simple_unit.root.methods[0]
            .body
            .as_ref()
            .expect("body")
            .root
        else {
            panic!("seq")
        };
        assert!(
            stmts.is_empty(),
            "a simple enum has no explicit head: {stmts:?}"
        );
    }
}
