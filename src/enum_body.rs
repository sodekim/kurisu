//! `enum_body`: unit-level promotion of enum constant bodies (spec §5.6,
//! ADR 0021).
//!
//! javac puts every `NAME(args) { ... }` of an `enum` into its own anonymous
//! classfile (`E$1`, `E$2`, …) whose superclass is the enum. The classfile
//! cannot be written as a Java class — the enum's constructors are private and
//! the constant body has no source constructor — so the only legal source form
//! is the constant list itself.
//!
//! Body classification is part of root planning (`batch::roots`), so a body is
//! claimed *before* `local_class`: it never enters the local/anonymous shape
//! ladder (ADR 0021 §4). The pass itself runs once per output unit after
//! `prepare` and before `local_class`: it removes the enum machinery from the
//! host's `<clinit>`, re-attaches the constant arguments, normalizes the host's
//! constructors, and records the promotion in `ClassDecl.enum_constants`. The
//! body's `<init>` residual becomes its `initializer` later, in `inits`
//! (`demote_constant_body_ctor`), not here — this pass only attaches the
//! declaration.
//!
//! Classification is structural, never by `$<n>`: bodies, `$SwitchMap$`
//! holders and anonymous classes of static field initializers share the
//! numbering (ADR 0021 §4).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::diag::{DiagCode, DiagError, Stage};
use crate::ir::body::{Body, Expr, ExprKind, LValue, Stmt};
use crate::ir::unit::{ClassDecl, EnumConstantDecl, Unit};
use crate::ir::value::LocalId;
use crate::ir::walk::{expr_children_mut, for_each_expr, for_each_stmt};
use crate::model::{
    is_local_like, AccessFlags, ClassFile, ClassRef, Constant, FieldInfo, Instr, InvokeKind,
    MethodDescriptor, TypeRef,
};

/// One classified constant body, already prepared into a `ClassDecl`.
pub(crate) struct BodyInput {
    pub(crate) class: ClassFile,
    pub(crate) decl: ClassDecl,
}

/// The enum whose constant list this classfile belongs to, if the classfile
/// looks like a body at all (ADR 0021 §4 conditions 1–3 plus the marker
/// constructor).
///
/// The check is deliberately host-independent: a single-class input of
/// `E$1.class` has no `E` to ask, and `EnumConstantBodyUnhosted` is exactly that
/// case (ADR 0021 §6). Conditions 4–5 need the host and are checked by the
/// planner.
pub(crate) fn constant_body_host(class: &ClassFile) -> Option<ClassRef> {
    let enclosing = class.enclosing.as_ref()?;
    // `method_index == 0`: declared in a field initializer or `<clinit>`, not
    // in a method body.
    if enclosing.method.is_some() {
        return None;
    }
    // The body's own `InnerClasses` entry is anonymous.
    let entry = class
        .inner_classes
        .iter()
        .find(|entry| entry.inner == class.this_class)?;
    if entry.inner_name.is_some() {
        return None;
    }
    let host = enclosing.class.clone();
    if class.super_class.as_ref() != Some(&host) {
        return None;
    }
    // `E$<digits>…`: a child of the host with a local-like suffix.
    if !is_local_like(&class.this_class) || parent_of(&class.this_class) != Some(host.clone()) {
        return None;
    }
    // javac forwards every body constructor to the host's synthetic marker shim
    // `<host>.<init>:(String, int, …, L<local-like>)`. That trailing marker
    // parameter is what distinguishes a constant body from any other anonymous
    // class extending its own enclosing class.
    let ctor = body_constructor(class)?;
    let params = &ctor.desc.params;
    if params.len() < 2
        || params[0] != TypeRef::Class(ClassRef::new("java/lang/String"))
        || params[1] != TypeRef::int()
    {
        return None;
    }
    if !ctor_forwards_to_marker(class, &host) {
        return None;
    }
    Some(host)
}

/// The body constructor's `super(...)` call carries the host's marker shim
/// descriptor, whose last parameter is the first body class of the enum.
fn ctor_forwards_to_marker(class: &ClassFile, host: &ClassRef) -> bool {
    class.methods.iter().any(|method| {
        if &*method.name != "<init>" || crate::model::synthetic::body_unused(method) {
            return false;
        }
        let Some(code) = &method.code else {
            return false;
        };
        code.instrs.iter().any(|instruction| {
            matches!(
                &instruction.op,
                Instr::Invoke {
                    kind: InvokeKind::Special,
                    owner,
                    name,
                    desc,
                } if owner == host
                    && &**name == "<init>"
                    && desc.params.len() >= 3
                    && desc.params[0] == TypeRef::Class(ClassRef::new("java/lang/String"))
                    && desc.params[1] == TypeRef::int()
                    && matches!(desc.params.last(), Some(TypeRef::Class(marker)) if is_local_like(marker))
            )
        })
    })
}

/// The class a local-like binary name is a direct child of (`p/E$1` -> `p/E`).
fn parent_of(class: &ClassRef) -> Option<ClassRef> {
    let (head, suffix) = class.as_str().rsplit_once('$')?;
    if suffix.is_empty() {
        return None;
    }
    Some(ClassRef::new(head))
}

/// The body's own constructor: javac emits exactly one, and it is not a
/// synthetic accessor constructor.
fn body_constructor(class: &ClassFile) -> Option<&crate::model::MethodInfo> {
    class.methods.iter().find_map(|method| {
        if &*method.name != "<init>"
            || method.code.is_none()
            || crate::model::synthetic::body_unused(method)
        {
            return None;
        }
        Some(&**method)
    })
}

/// Whether `host`'s `<clinit>` constructs `body` (ADR 0021 §4 condition 4).
/// The exact `new` → `<init>` → `putstatic` pairing is re-checked on the lifted
/// IR by `apply`; this only decides whether the classfile is a body at all.
pub(crate) fn host_constructs(host: &ClassFile, body: &ClassRef) -> bool {
    let Some(clinit) = host
        .methods
        .iter()
        .find(|method| &*method.name == "<clinit>")
    else {
        return false;
    };
    let Some(code) = &clinit.code else {
        return false;
    };
    let constants: BTreeSet<&str> = host
        .fields
        .iter()
        .filter(|field| field.flags.contains(AccessFlags::ENUM))
        .map(|field| field.name.as_ref())
        .collect();
    let constructs = code
        .instrs
        .iter()
        .any(|instruction| matches!(&instruction.op, Instr::New(target) if target == body));
    let stores = code.instrs.iter().any(|instruction| {
        matches!(
            &instruction.op,
            Instr::FieldPut { owner, name, is_static: true, .. }
                if owner == &host.this_class && constants.contains(&**name)
        )
    });
    constructs && stores
}

/// Every constant body class this enum's `<clinit>` constructs, recognised by
/// `new E$k` followed by an `E$k.<init>(String, int, …)` call. A body classfile
/// that is missing from the unit leaves its name here: promotion is then
/// impossible (ADR 0021 §6 `EnumConstantBodyUnsupported`).
pub(crate) fn constructed_constant_bodies(host: &ClassFile) -> Vec<ClassRef> {
    let Some(clinit) = host
        .methods
        .iter()
        .find(|method| &*method.name == "<clinit>")
    else {
        return Vec::new();
    };
    let Some(code) = &clinit.code else {
        return Vec::new();
    };
    let mut bodies = BTreeSet::new();
    for (index, instruction) in code.instrs.iter().enumerate() {
        let Instr::New(target) = &instruction.op else {
            continue;
        };
        if target == &host.this_class || !is_local_like(target) {
            continue;
        }
        if parent_of(target) != Some(host.this_class.clone()) {
            continue;
        }
        let created = code.instrs[index + 1..].iter().any(|instruction| {
            matches!(
                &instruction.op,
                Instr::Invoke {
                    kind: InvokeKind::Special,
                    owner,
                    name,
                    desc,
                } if owner == target && &**name == "<init>" && is_enum_constructor(desc)
            )
        });
        if created {
            bodies.insert(target.clone());
        }
    }
    bodies.into_iter().collect()
}

/// Run the pass over one output unit. Every host with a classified body is
/// promoted, or the unit fails with `EnumConstantBodyUnsupported`.
pub(crate) fn apply(unit: &mut Unit, bodies: Vec<BodyInput>) -> Result<(), (ClassRef, DiagError)> {
    if bodies.is_empty() {
        return Ok(());
    }
    let mut by_host: BTreeMap<ClassRef, Vec<BodyInput>> = BTreeMap::new();
    for input in bodies {
        let Some(enclosing) = input.class.enclosing.as_ref() else {
            let body = input.class.this_class.clone();
            return Err((
                body.clone(),
                DiagError::new(
                    Stage::Emit,
                    DiagCode::EnumConstantBodyUnsupported,
                    format!("{} is not enclosed by an enum", body.source_name()),
                ),
            ));
        };
        by_host
            .entry(enclosing.class.clone())
            .or_default()
            .push(input);
    }
    for (host, inputs) in by_host {
        let Some(decl) = find_class_mut(&mut unit.root, host.as_str()) else {
            return Err((
                host.clone(),
                DiagError::new(
                    Stage::Emit,
                    DiagCode::EnumConstantBodyUnhosted,
                    format!(
                        "{} hosts enum constant bodies but is not part of this output unit",
                        host.source_name()
                    ),
                ),
            ));
        };
        if let Err(error) = promote(decl, inputs) {
            return Err((host, error));
        }
    }
    Ok(())
}

/// Turn one enum declaration into the promoted form (ADR 0021 §2/§3/§7).
fn promote(host: &mut ClassDecl, inputs: Vec<BodyInput>) -> Result<(), DiagError> {
    let name = host.name.clone();
    if !host.flags.contains(AccessFlags::ENUM) {
        return Err(unsupported(&name, "it is not an enum"));
    }
    let Some(static_init) = host.static_init.take() else {
        return Err(unsupported(&name, "it has no static initializer to read"));
    };
    let mut body_decls: BTreeMap<ClassRef, ClassDecl> = inputs
        .into_iter()
        .map(|input| (input.class.this_class.clone(), input.decl))
        .collect();
    for (body, decl) in &body_decls {
        if decl
            .methods
            .iter()
            .any(|method| &*method.info.name == "<init>" && method.stub.is_some())
        {
            return Err(unsupported(
                &name,
                &format!(
                    "the constructor of constant body {} could not be decompiled",
                    body.as_str()
                ),
            ));
        }
    }

    let constants: Vec<Arc<FieldInfo>> = host
        .fields
        .iter()
        .filter(|field| field.info.flags.contains(AccessFlags::ENUM))
        .map(|field| field.info.clone())
        .collect();
    if constants.is_empty() {
        return Err(unsupported(&name, "it declares no enum constants"));
    }

    let constants = build_constants(&name, &static_init, constants, &mut body_decls)?;
    let strip = strip_init_body(host, &static_init, &constants)?;
    let constants = resolve_constant_args(&name, constants, &strip.inlinable)?;
    let rest = strip.kept;

    for constant in &constants {
        let Some(body) = &constant.body else {
            continue;
        };
        if body_decls.remove(&body.name).is_none() {
            return Err(unsupported(
                &name,
                "a constant body was used twice or is missing",
            ));
        }
    }
    if !body_decls.is_empty() {
        return Err(unsupported(
            &name,
            "a constant body is constructed by no constant",
        ));
    }

    normalize_constructors(host)?;
    host.fields
        .retain(|field| !field.info.flags.contains(AccessFlags::ENUM));
    host.enum_constants = constants;
    host.static_init = rest;
    Ok(())
}

fn unsupported(host: &ClassRef, why: &str) -> DiagError {
    DiagError::new(
        Stage::Emit,
        DiagCode::EnumConstantBodyUnsupported,
        format!(
            "{} cannot be written as an enum constant list: {why}",
            host.source_name()
        ),
    )
}

/// The declaration of the enum, once: its `<clinit>` and its `<init>` table.
fn build_constants(
    host: &ClassRef,
    static_init: &Body,
    fields: Vec<Arc<FieldInfo>>,
    bodies: &mut BTreeMap<ClassRef, ClassDecl>,
) -> Result<Vec<EnumConstantDecl>, DiagError> {
    let Stmt::Seq(stmts) = &static_init.root else {
        return Err(unsupported(
            host,
            "the static initializer is not a statement list",
        ));
    };
    let mut created: BTreeMap<usize, (ClassRef, Vec<Expr>)> = BTreeMap::new();
    let mut values_store: Option<&Expr> = None;
    for stmt in stmts {
        let Stmt::Assign {
            target:
                LValue::Field {
                    target: None,
                    owner,
                    name,
                    desc,
                    is_static: true,
                },
            value,
            ..
        } = stmt
        else {
            continue;
        };
        if owner != host {
            continue;
        }
        if &**name == "$VALUES" {
            values_store = Some(value);
            continue;
        }
        let Some(position) = fields
            .iter()
            .position(|field| field.name == *name && field.desc == *desc)
        else {
            continue;
        };
        if created.contains_key(&position) {
            return Err(unsupported(host, "an enum constant is created twice"));
        }
        let value = strip_host_cast(value, host);
        let (owner, args) = constant_call(host, value, bodies)?;
        let Some(name_arg) = args.first() else {
            return Err(unsupported(host, "a constant has no name argument"));
        };
        match &name_arg.kind {
            ExprKind::Const(Constant::String(text)) if **text == *fields[position].name => {}
            _ => {
                return Err(unsupported(
                    host,
                    "a constant's name argument does not match its field",
                ));
            }
        }
        match args.get(1).map(|arg| &arg.kind) {
            Some(ExprKind::Const(Constant::Int(ordinal))) if *ordinal == position as i32 => {}
            _ => {
                return Err(unsupported(
                    host,
                    "a constant's ordinal argument does not match its position",
                ));
            }
        }
        created.insert(position, (owner, args[2..].to_vec()));
    }
    if values_store.is_none() {
        return Err(unsupported(
            host,
            "the static initializer builds no $VALUES",
        ));
    }
    let mut constants = Vec::with_capacity(fields.len());
    for (position, field) in fields.into_iter().enumerate() {
        let Some((owner, args)) = created.remove(&position) else {
            return Err(unsupported(host, "an enum constant is never created"));
        };
        let body = if owner == *host {
            None
        } else {
            match bodies.get(&owner) {
                Some(decl) => Some(decl.clone()),
                None => {
                    return Err(unsupported(
                        host,
                        "a constant body class is not part of this unit",
                    ));
                }
            }
        };
        constants.push(EnumConstantDecl {
            field,
            args,
            types: Arc::new(static_init.types.clone()),
            body,
        });
    }
    Ok(constants)
}

/// javac writes the constant as `checkcast E` around the constructor call: the
/// body instance is stored into a field of the host's type.
fn strip_host_cast<'a>(value: &'a Expr, host: &ClassRef) -> &'a Expr {
    let mut value = value;
    while let ExprKind::Cast { value: inner, to } = &value.kind {
        if to != &TypeRef::Class(host.clone()) {
            break;
        }
        value = inner;
    }
    value
}

/// One constant creation: `Invoke(Special "<init>")` whose receiver is a
/// `new E(...)`/`new E$k(...)`; returns the constructed class and the arguments
/// without the receiver.
fn constant_call(
    host: &ClassRef,
    value: &Expr,
    bodies: &BTreeMap<ClassRef, ClassDecl>,
) -> Result<(ClassRef, Vec<Expr>), DiagError> {
    let ExprKind::Invoke {
        kind,
        owner,
        name,
        desc,
        args,
    } = &value.kind
    else {
        return Err(unsupported(host, "a constant is not a constructor call"));
    };
    if *kind != InvokeKind::Special || &**name != "<init>" || args.len() != desc.params.len() + 1 {
        return Err(unsupported(host, "a constant is not a constructor call"));
    }
    let ExprKind::New(constructed) = &args[0].kind else {
        return Err(unsupported(host, "a constant is not a fresh instance"));
    };
    if owner != constructed {
        return Err(unsupported(
            host,
            "a constant call does not match its instance",
        ));
    }
    if *owner != *host && !bodies.contains_key(owner) {
        return Err(unsupported(host, "a constant constructs an unknown class"));
    }
    if !is_enum_constructor(desc) {
        return Err(unsupported(
            host,
            "a constant is not created through an enum constructor",
        ));
    }
    Ok((owner.clone(), args[1..].to_vec()))
}

fn is_enum_constructor(desc: &MethodDescriptor) -> bool {
    desc.params.len() >= 2
        && desc.params[0] == TypeRef::Class(ClassRef::new("java/lang/String"))
        && desc.params[1] == TypeRef::int()
}

/// Remove the enum machinery from the lifted `<clinit>` and return what is
/// left as the promoted enum's `static {}` (ADR 0021 §3 rules 2–6).
///
/// The wide predicate removes constant creation, `$VALUES` and the temporaries
/// that only serve them; any surviving read of a removed temporary or of
/// `$VALUES`/`$values` means the removal is unsafe and promotion fails.
/// The lifted `<clinit>` after machinery removal, plus the removed temporaries
/// whose initializer can be inlined into a constant argument.
struct InitStrip {
    kept: Option<Body>,
    inlinable: BTreeMap<LocalId, Expr>,
}

fn strip_init_body(
    host: &ClassDecl,
    static_init: &Body,
    constants: &[EnumConstantDecl],
) -> Result<InitStrip, DiagError> {
    let Stmt::Seq(stmts) = &static_init.root else {
        return Err(unsupported(
            &host.name,
            "the static initializer is not a statement list",
        ));
    };
    let enum_fields: BTreeSet<String> = constants
        .iter()
        .map(|constant| constant.field.name.to_string())
        .collect();
    let mut removed: BTreeSet<usize> = BTreeSet::new();
    let mut assigned: BTreeSet<String> = BTreeSet::new();
    for (index, stmt) in stmts.iter().enumerate() {
        let Stmt::Assign {
            target:
                LValue::Field {
                    target: None,
                    owner,
                    name,
                    is_static: true,
                    ..
                },
            ..
        } = stmt
        else {
            continue;
        };
        if owner != &host.name {
            continue;
        }
        if &**name == "$VALUES" || enum_fields.contains(&**name) {
            removed.insert(index);
            assigned.insert(name.to_string());
        }
    }
    if enum_fields
        .iter()
        .any(|field| !assigned.contains(field.as_str()))
    {
        return Err(unsupported(&host.name, "the constant list is incomplete"));
    }

    // Any temporary that only removed machinery reads goes with it (rule 12 of
    // the ADR's machinery definition: "只被上述机器码使用的临时变量声明").
    let declarations: BTreeMap<(u16, u16), usize> = stmts
        .iter()
        .enumerate()
        .filter_map(|(index, stmt)| match stmt {
            Stmt::VarDecl { local, .. } => Some(((local.slot, local.version), index)),
            _ => None,
        })
        .collect();
    loop {
        let mut changed = false;
        for ((slot, version), index) in &declarations {
            if removed.contains(index) {
                continue;
            }
            let mut only_removed = true;
            let mut used = false;
            for (other, stmt) in stmts.iter().enumerate() {
                if !stmt_reads_local(stmt, *slot, *version) {
                    continue;
                }
                used = true;
                if !removed.contains(&other) {
                    only_removed = false;
                    break;
                }
            }
            if used && only_removed {
                removed.insert(*index);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    // A constant argument may read one of the removed temporaries (javac lifts
    // an array literal into a local first). A temporary read exactly once can
    // be inlined into the argument it served, which is the same evaluation
    // point; anything else makes the removal unsafe (ADR 0021 §3 rule 5).
    let mut inlinable = BTreeMap::new();
    for ((slot, version), index) in &declarations {
        if !removed.contains(index) {
            continue;
        }
        let uses: usize = stmts
            .iter()
            .map(|stmt| count_local_uses(stmt, *slot, *version))
            .sum();
        if uses != 1 {
            continue;
        }
        let Stmt::VarDecl {
            local,
            init: Some(init),
            ..
        } = &stmts[*index]
        else {
            continue;
        };
        inlinable.insert(*local, init.clone());
    }

    let mut kept: Vec<Stmt> = Vec::new();
    for (index, stmt) in stmts.iter().enumerate() {
        if removed.contains(&index) {
            continue;
        }
        if let Some(reason) = surviving_machinery(host, stmt, &removed, &declarations) {
            return Err(unsupported(&host.name, reason));
        }
        if matches!(stmt, Stmt::Return(None) | Stmt::Empty) {
            continue;
        }
        kept.push(stmt.clone());
    }
    if kept.is_empty() {
        return Ok(InitStrip {
            kept: None,
            inlinable,
        });
    }
    Ok(InitStrip {
        kept: Some(Body {
            root: Stmt::Seq(kept),
            types: static_init.types.clone(),
            vars: static_init.vars.clone(),
        }),
        inlinable,
    })
}

/// Inline the removed temporaries a constant argument reads, then require the
/// arguments to be local-free: a constant list is printed before the `static`
/// block, so it cannot name a local declared there.
fn resolve_constant_args(
    host: &ClassRef,
    constants: Vec<EnumConstantDecl>,
    inlinable: &BTreeMap<LocalId, Expr>,
) -> Result<Vec<EnumConstantDecl>, DiagError> {
    let mut resolved = Vec::with_capacity(constants.len());
    for mut constant in constants {
        for arg in &mut constant.args {
            inline_locals(arg, inlinable, 0);
            if contains_local(arg) {
                return Err(unsupported(
                    host,
                    "a constant argument names a local the constant list cannot see",
                ));
            }
        }
        resolved.push(constant);
    }
    Ok(resolved)
}

fn inline_locals(expr: &mut Expr, inlinable: &BTreeMap<LocalId, Expr>, depth: u32) {
    if depth > 16 {
        return;
    }
    let replacement = match &expr.kind {
        ExprKind::Local(local) => inlinable.get(local).cloned(),
        _ => None,
    };
    if let Some(replacement) = replacement {
        *expr = replacement;
    }
    for child in expr_children_mut(expr) {
        inline_locals(child, inlinable, depth + 1);
    }
}

fn contains_local(expr: &Expr) -> bool {
    let mut found = false;
    crate::ir::walk::for_each_expr_deep(expr, &mut |expr| {
        if matches!(expr.kind, ExprKind::Local(_)) {
            found = true;
        }
    });
    found
}

/// Every expression of `stmt` and of the statements nested inside it. A read
/// inside an `if`/loop/`switch` body is still a dependency of the statement:
/// looking only at the statement's own slots would miss it and remove a
/// temporary the kept code still names (ADR 0021 §3 rule 5).
fn for_each_stmt_expr<'a>(stmt: &'a Stmt, f: &mut dyn FnMut(&'a Expr)) {
    for_each_stmt(stmt, &mut |nested| for_each_expr(nested, f));
}

fn count_local_uses(stmt: &Stmt, slot: u16, version: u16) -> usize {
    let mut count = 0;
    for_each_stmt_expr(stmt, &mut |expr| {
        if matches!(expr.kind, ExprKind::Local(local) if local.slot == slot && local.version == version)
        {
            count += 1;
        }
    });
    count
}

/// A kept statement that still reads a removed temporary (or the removed
/// `$VALUES`/`$values` machinery) makes the removal unsafe (ADR 0021 §3 rule 5).
fn surviving_machinery(
    host: &ClassDecl,
    stmt: &Stmt,
    removed: &BTreeSet<usize>,
    declarations: &BTreeMap<(u16, u16), usize>,
) -> Option<&'static str> {
    let mut reason = None;
    for_each_stmt_expr(stmt, &mut |expr| {
        if reason.is_some() {
            return;
        }
        match &expr.kind {
            ExprKind::Local(local) => {
                if let Some(index) = declarations.get(&(local.slot, local.version)) {
                    if removed.contains(index) {
                        reason = Some("a remaining statement reads a removed temporary");
                    }
                }
            }
            ExprKind::FieldGet {
                owner,
                name,
                is_static: true,
                ..
            } if owner == &host.name && (&**name == "$VALUES" || &**name == "$values") => {
                reason = Some("a remaining statement reads the enum machinery");
            }
            ExprKind::Invoke {
                owner, name, kind, ..
            } if owner == &host.name
                && &**name == "$values"
                && !matches!(kind, InvokeKind::Dynamic { .. }) =>
            {
                reason = Some("a remaining statement calls $values()");
            }
            _ => {}
        }
    });
    reason
}

fn stmt_reads_local(stmt: &Stmt, slot: u16, version: u16) -> bool {
    let mut found = false;
    for_each_stmt_expr(stmt, &mut |expr| {
        if matches!(expr.kind, ExprKind::Local(local) if local.slot == slot && local.version == version)
        {
            found = true;
        }
    });
    found
}

/// ADR 0021 §3 constructor normalization: drop the synthetic marker shim, strip
/// the `(String, int)` header from every source constructor. `inits` then
/// removes the `super(Enum)` head and the `this(...)` header arguments exactly
/// as it does for a simple enum.
fn normalize_constructors(host: &mut ClassDecl) -> Result<(), DiagError> {
    let name = host.name.clone();
    host.methods.retain(|method| {
        !(&*method.info.name == "<init>" && method.info.flags.contains(AccessFlags::SYNTHETIC))
    });
    for method in &mut host.methods {
        if &*method.info.name != "<init>" {
            continue;
        }
        let desc = &method.info.desc;
        if desc.params.len() < 2
            || desc.params[0] != TypeRef::Class(ClassRef::new("java/lang/String"))
            || desc.params[1] != TypeRef::int()
        {
            return Err(unsupported(
                &name,
                "a constructor has no (String, int) header",
            ));
        }
        method.elided_params = 2;
        method.enum_header = true;
    }
    Ok(())
}

fn find_class_mut<'a>(root: &'a mut ClassDecl, name: &str) -> Option<&'a mut ClassDecl> {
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
    None
}
