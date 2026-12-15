//! Output-unit assembly and the only syntax emission point.

mod enum_guard;
pub(crate) mod name_table;
mod render;

pub(crate) use enum_guard::{refuse_degraded_enum_switches, RefusedSwitch};

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::diag::{DiagCode, DiagError, Stage};
use crate::ir::body::{Body, Expr, ExprKind, LValue, Stmt};
use crate::ir::table::{TypeTable, VarTable};
use crate::ir::unit::{ClassDecl, ClassKind, FieldDecl, FieldInit, MethodDecl, MethodId, Unit};
use crate::ir::value::{CtorTarget, LocalId};
use crate::ir::walk::find_class_mut;
use crate::model::{
    zero_value, AccessFlags, ClassFile, ClassRef, Constant, Ctx, FieldInfo, Instr, InvokeKind,
    MethodDecision, MethodDescriptor, MethodInfo, NestLevel, NestPlan, Primitive, SyntheticPlan,
    TypeRef, UnitPlan,
};

#[derive(Clone, Debug, Default)]
pub(crate) struct EmitOutput {
    pub source: String,
    pub diags: Vec<DiagError>,
}

/// `prepare`'s product: the unit plus the methods the reference closure had to
/// reject, so the driver can count them as placeholders (ADR 0022 §7.3).
pub(crate) struct PreparedUnit {
    pub(crate) unit: Unit,
    /// Per class, the `(classfile method index, reason)` of every body the
    /// reference closure replaced with a placeholder.
    pub(crate) rejected: BTreeMap<ClassRef, Vec<(usize, DiagError)>>,
}

/// The single-class entry (v0.1 semantics): a top-level input is its own root,
/// a member input is flattened into a host shell.
pub(crate) fn prepare(
    class: &ClassFile,
    nest: &NestPlan,
    synth: &SyntheticPlan,
    bodies: &[Option<Body>],
    overrides: &BTreeMap<MethodId, bool>,
) -> Result<PreparedUnit, DiagError> {
    let mut diags = Vec::new();
    let mut rejected = BTreeMap::new();
    let mut input = prepare_root(class, nest, synth, bodies, overrides, false, &mut diags)?;
    let mut refused = normalize_enum_values(class, bodies, false, &mut input)?;
    refused.extend(close_references(class, &mut input, &mut diags)?);
    if !refused.is_empty() {
        rejected.insert(class.this_class.clone(), refused);
    }
    let mut root = if nest.is_member() {
        prepare_host_shell(nest, input)?
    } else {
        input
    };
    let real = BTreeSet::from([class.this_class.clone()]);
    wire_unit_refs(&mut root, class, nest, bodies, &real, synth)?;
    Ok(PreparedUnit {
        unit: Unit {
            package: class.package().map(Arc::from),
            root,
            diags,
        },
        rejected,
    })
}

/// ADR 0022 §7.3: every member reference a retained body makes to its own
/// class must hit a declaration the plan kept (`vals` are the kept kinds that
/// the compiler will regenerate, such as an enum's `values()`).
///
/// A dangling reference replaces that method's body with a placeholder; the
/// `static {}` initializer has no placeholder form, so it is a class-level
/// `EmitFailed` instead.
///
/// The walk covers every method body and `decl.static_init`. It does **not**
/// walk `decl.initializer` a second time: those statements are the demoted
/// `<init>` body (or an anonymous class's post-`super(...)` statements), and
/// this closure already walked them while they were a method body; demotion
/// moves statements and introduces no new reference (emit contract §6, M4c).
/// Local/anonymous declarations held inside a body are separate classfiles,
/// each with its own `close_references`; `local_class` only decides where they
/// hang, so there is no unit-level gap to guard.
pub(crate) fn close_references(
    class: &ClassFile,
    decl: &mut ClassDecl,
    diags: &mut Vec<DiagError>,
) -> Result<Vec<(usize, DiagError)>, DiagError> {
    // A reference is only dangling when the *classfile* declares the member
    // and the plan dropped it: an inherited member is spelled with the
    // subclass as its owner by javac and compiles either way.
    let mut declared_fields: BTreeSet<(String, String)> = BTreeSet::new();
    for field in &class.fields {
        declared_fields.insert((field.name.to_string(), field.desc.to_descriptor()));
    }
    let mut declared_methods: BTreeSet<(String, String)> = BTreeSet::new();
    for method in &class.methods {
        declared_methods.insert((method.name.to_string(), method.desc.to_string()));
    }
    let mut compiler_made_fields: BTreeSet<(String, String)> = BTreeSet::new();
    let mut compiler_made_methods: BTreeSet<(String, String)> = BTreeSet::new();
    if class.access.contains(AccessFlags::ENUM) {
        // javac regenerates `$VALUES` and the `values()`/`valueOf()` pair from
        // the `enum` keyword, so their absence from the plan is not dangling.
        for field in &class.fields {
            if &*field.name == "$VALUES" {
                compiler_made_fields.insert((field.name.to_string(), field.desc.to_descriptor()));
            }
        }
        for method in &class.methods {
            if is_generated_enum_method(method, class) {
                compiler_made_methods.insert((method.name.to_string(), method.desc.to_string()));
            }
        }
    }

    let mut fields: BTreeSet<(String, String)> = BTreeSet::new();
    for field in &decl.fields {
        fields.insert((field.info.name.to_string(), field.info.desc.to_descriptor()));
    }
    fields.extend(compiler_made_fields);
    let mut methods: BTreeSet<(String, String)> = BTreeSet::new();
    for method in &decl.methods {
        methods.insert((method.info.name.to_string(), method.info.desc.to_string()));
    }
    methods.extend(compiler_made_methods);
    if let Some(body) = &decl.static_init {
        if let Some(what) = dangling_reference(
            body,
            &class.this_class,
            (&declared_fields, &declared_methods),
            (&fields, &methods),
        ) {
            // ADR 0029 §3: a static initializer that cannot be printed is
            // dropped, never made a class-level failure. The fields it wrote
            // are defaulted so the declaration stays legal.
            decl.static_init = None;
            let defaulted = default_blank_static_finals(&mut decl.fields);
            diags.push(
                DiagError::new(
                    Stage::Prepare,
                    DiagCode::StaticInitDropped,
                    format!(
                        "the static initializer of {} references {what}, which the plan does not declare; dropped the block and default-initialized {defaulted} blank final field(s)",
                        class.this_class.source_name()
                    ),
                )
                .for_class(class.this_class.clone()),
            );
        }
    }
    let mut rejected = Vec::new();
    let name = decl.name.clone();
    let has_superclass = decl.super_.is_some();
    for method in &mut decl.methods {
        let Some(body) = &method.body else {
            continue;
        };
        if let Some(what) = dangling_reference(
            body,
            &class.this_class,
            (&declared_fields, &declared_methods),
            (&fields, &methods),
        ) {
            let index = usize::from(method.id.0);
            refuse_body(&name, has_superclass, method, DiagCode::Unrepresentable)?;
            rejected.push((
                index,
                DiagError::new(
                    Stage::Emit,
                    DiagCode::Unrepresentable,
                    format!(
                        "{} references {what}, which the plan does not declare",
                        method.info.name
                    ),
                )
                .for_method(index),
            ));
        }
    }
    Ok(rejected)
}

/// ADR 0012 §6: a method-level refusal replaces the body with a placeholder.
///
/// A constructor keeps its `CtorCall`, so `render` prints the head before the
/// fixed throw: a base class without a no-arg constructor leaves nothing to
/// fall back on, and a headless placeholder would not compile (#65). A
/// constructor that has no head cannot be written at all — there is no legal
/// constructor invocation to invent — except for `java/lang/Object`, which has
/// no superclass.
fn refuse_body(
    class: &ClassRef,
    has_superclass: bool,
    method: &mut MethodDecl,
    code: DiagCode,
) -> Result<(), DiagError> {
    if &*method.info.name != "<init>" {
        method.body = None;
        method.stub = Some(code);
        return Ok(());
    }
    let head = method
        .body
        .as_ref()
        .and_then(|body| match &body.root {
            Stmt::Seq(stmts) => stmts.first(),
            stmt => Some(stmt),
        })
        .and_then(|stmt| match stmt {
            Stmt::CtorCall { target, args } => Some((*target, args.clone())),
            _ => None,
        });
    let Some((target, args)) = head else {
        if has_superclass {
            return Err(DiagError::new(
                Stage::Inits,
                DiagCode::CtorUnrepresentable,
                format!(
                    "constructor of {} was refused without a super/this head",
                    class.source_name()
                ),
            ));
        }
        method.body = None;
        method.stub = Some(code);
        return Ok(());
    };
    // The placeholder is the head alone: `render` prints it and the fixed
    // throw, and `inits` still normalizes enum heads (simple enums drop the
    // `super(Enum)` call, complex enums reduce it to `super()`, ADR 0012 §8).
    if let Some(body) = &mut method.body {
        body.root = Stmt::Seq(vec![Stmt::CtorCall { target, args }]);
    }
    method.stub = Some(code);
    Ok(())
}

/// The first member reference `body` makes to `class` that no declaration
/// covers.
/// A `(name, descriptor)` signature set.
type Signatures = BTreeSet<(String, String)>;

fn dangling_reference(
    body: &Body,
    class: &ClassRef,
    declared: (&Signatures, &Signatures),
    kept: (&Signatures, &Signatures),
) -> Option<String> {
    let (declared_fields, declared_methods) = declared;
    let (fields, methods) = kept;
    let mut found = None;
    let check_field = |found: &mut Option<String>, owner: &ClassRef, name: &str, desc: &str| {
        let signature = (name.to_string(), desc.to_string());
        if found.is_none()
            && owner == class
            && declared_fields.contains(&signature)
            && !fields.contains(&signature)
        {
            *found = Some(format!("field {name}"));
        }
    };
    let check_method = |found: &mut Option<String>, owner: &ClassRef, name: &str, desc: &str| {
        let signature = (name.to_string(), desc.to_string());
        if found.is_none()
            && owner == class
            && declared_methods.contains(&signature)
            && !methods.contains(&signature)
        {
            *found = Some(format!("method {name}"));
        }
    };
    crate::ir::walk::for_each_body_stmt(body, &mut |stmt| {
        if found.is_some() {
            return;
        }
        if let Stmt::Assign {
            target: LValue::Field {
                owner, name, desc, ..
            },
            ..
        } = stmt
        {
            check_field(&mut found, owner, name, &desc.to_descriptor());
        }
        crate::ir::walk::for_each_expr(stmt, &mut |expr| {
            if found.is_some() {
                return;
            }
            match &expr.kind {
                ExprKind::FieldGet {
                    owner, name, desc, ..
                } => check_field(&mut found, owner, name, &desc.to_descriptor()),
                ExprKind::Invoke {
                    owner,
                    name,
                    desc,
                    kind,
                    ..
                } => {
                    if !matches!(kind, crate::model::InvokeKind::Dynamic { .. }) {
                        check_method(&mut found, owner, name, &desc.to_string());
                    }
                }
                ExprKind::MethodRef {
                    owner, name, desc, ..
                } => check_method(&mut found, owner, name, &desc.to_string()),
                _ => {}
            }
        });
    });
    found
}

/// One member class folded into an output unit (spec §5.3, ADR 0015 §1).
pub(crate) struct MemberDecl<'a> {
    pub(crate) class: &'a ClassFile,
    pub(crate) nest: &'a NestPlan,
    pub(crate) bodies: &'a [Option<Body>],
    pub(crate) stubs: &'a [Option<DiagCode>],
    pub(crate) overrides: &'a BTreeMap<MethodId, bool>,
}

/// Batch assembly: one top-level root plus every member class of the input
/// unit folded into its `inner`. Never synthesises a host shell (ADR 0015 §1);
/// a member whose host is absent never reaches this function.
#[allow(clippy::too_many_arguments)]
pub(crate) fn prepare_unit(
    class: &ClassFile,
    nest: &NestPlan,
    synth: &SyntheticPlan,
    bodies: &[Option<Body>],
    stubs: &[Option<DiagCode>],
    overrides: &BTreeMap<MethodId, bool>,
    members: &[MemberDecl<'_>],
    plan: &UnitPlan,
) -> Result<PreparedUnit, DiagError> {
    let mut diags = Vec::new();
    let mut rejected = BTreeMap::new();
    let promoted = plan.is_promoted_enum(&class.this_class);
    let mut root = prepare_root(class, nest, synth, bodies, overrides, promoted, &mut diags)?;
    let mut refused = normalize_enum_values(class, bodies, false, &mut root)?;
    refused.extend(close_references(class, &mut root, &mut diags)?);
    if !refused.is_empty() {
        rejected.insert(class.this_class.clone(), refused);
    }
    apply_stubs_to(&mut root, stubs);
    let mut sources = vec![RefSource {
        nest,
        refs: collect_unit_refs(class, bodies, synth),
    }];
    for member in members {
        if member.nest.local_or_anonymous {
            return Err(DiagError::new(
                Stage::Emit,
                DiagCode::EmitFailed,
                format!(
                    "{} is a local or anonymous class; it must go through local_class",
                    member.class.this_class.source_name()
                ),
            ));
        }
        check_class_signature(member.class, synth)?;
        let static_writes = collect_static_writes(member.class);
        let promoted = plan.is_promoted_enum(&member.class.this_class);
        let enum_mode = enum_mode(member.class, member.bodies, promoted);
        let referenced = collect_field_references(member.class, member.bodies);
        let mut decl = prepare_input_class(
            member.class,
            member.nest,
            member.bodies,
            synth,
            enum_mode,
            &static_writes,
            &referenced,
            member.overrides,
            &mut diags,
        )?;
        apply_stubs_to(&mut decl, member.stubs);
        let mut refused = normalize_enum_values(member.class, member.bodies, promoted, &mut decl)?;
        refused.extend(close_references(member.class, &mut decl, &mut diags)?);
        if !refused.is_empty() {
            rejected.insert(member.class.this_class.clone(), refused);
        }
        insert_member(&mut root, decl, member.nest)?;
        sources.push(RefSource {
            nest: member.nest,
            refs: collect_unit_refs(member.class, member.bodies, synth),
        });
    }
    for source in &sources {
        let names: Vec<String> = source.refs.types.iter().cloned().collect();
        for name in names {
            ensure_member_stub(&mut root, &ClassRef::new(name.as_str()), source.nest)?;
        }
    }
    let mut real: BTreeSet<ClassRef> = BTreeSet::from([class.this_class.clone()]);
    for member in members {
        real.insert(member.class.this_class.clone());
    }
    for source in &sources {
        apply_unit_refs(&mut root, source.nest, &source.refs, &real)?;
    }
    Ok(PreparedUnit {
        unit: Unit {
            package: class.package().map(Arc::from),
            root,
            diags,
        },
        rejected,
    })
}

/// A local/anonymous class declaration for the unit-level `local_class` pass.
/// The classfile signature is intentionally not `check_class_signature`-ed:
/// local types are legal in a local class signature and are handled by the
/// inline/standalone decision instead.
pub(crate) fn prepare_local_decl(
    class: &ClassFile,
    nest: &NestPlan,
    synth: &SyntheticPlan,
    bodies: &[Option<Body>],
    stubs: &[Option<DiagCode>],
    overrides: &BTreeMap<MethodId, bool>,
) -> Result<(ClassDecl, Vec<(usize, DiagError)>), DiagError> {
    let mut diags = Vec::new();
    let static_writes = collect_static_writes(class);
    let enum_mode = enum_mode(class, bodies, false);
    let referenced = collect_field_references(class, bodies);
    let mut decl = prepare_input_class(
        class,
        nest,
        bodies,
        synth,
        enum_mode,
        &static_writes,
        &referenced,
        overrides,
        &mut diags,
    )?;
    apply_stubs_to(&mut decl, stubs);
    let mut rejected = normalize_enum_values(class, bodies, false, &mut decl)?;
    rejected.extend(close_references(class, &mut decl, &mut diags)?);
    // javac's constructor Signature omits the synthetic capture parameters;
    // leaving it in would make the printed header disagree with the
    // descriptor, so local/anonymous constructors fall back to the descriptor.
    for method in &mut decl.methods {
        if &*method.info.name == "<init>" && method.info.signature.is_some() {
            method.info = Arc::new(MethodInfo {
                flags: method.info.flags,
                name: method.info.name.clone(),
                desc: method.info.desc.clone(),
                signature: None,
                exceptions: method.info.exceptions.clone(),
                code: None,
            });
        }
    }
    let inner_name = class
        .inner_classes
        .iter()
        .find(|entry| entry.inner == class.this_class)
        .and_then(|entry| entry.inner_name.clone());
    decl.kind = if inner_name.is_some() {
        ClassKind::Local
    } else {
        ClassKind::Anonymous
    };
    decl.inner_name = inner_name;
    decl.standalone = false;
    Ok((decl, rejected))
}

/// The guards and member selection shared by both entries; the host-shell and
/// unit-reference wiring stay outside because they differ per entry.
fn prepare_root(
    class: &ClassFile,
    nest: &NestPlan,
    synth: &SyntheticPlan,
    bodies: &[Option<Body>],
    overrides: &BTreeMap<MethodId, bool>,
    promoted: bool,
    diags: &mut Vec<DiagError>,
) -> Result<ClassDecl, DiagError> {
    if nest.local_or_anonymous {
        return Err(DiagError::new(
            Stage::Emit,
            DiagCode::EmitFailed,
            "local and anonymous class inputs are not supported",
        ));
    }
    check_class_signature(class, synth)?;
    let static_writes = collect_static_writes(class);
    let enum_mode = enum_mode(class, bodies, promoted);
    let referenced = collect_field_references(class, bodies);
    prepare_input_class(
        class,
        nest,
        bodies,
        synth,
        enum_mode,
        &static_writes,
        &referenced,
        overrides,
        diags,
    )
}

/// Attach one member declaration at its host, replacing a stub of the same
/// name so a member is never declared twice.
fn insert_member(root: &mut ClassDecl, decl: ClassDecl, nest: &NestPlan) -> Result<(), DiagError> {
    let Some(level) = nest.outer_index() else {
        return Err(DiagError::new(
            Stage::Emit,
            DiagCode::EmitFailed,
            "member class without a host chain",
        ));
    };
    let parent_name = nest.chain[level as usize].class.clone();
    let Some(parent) = find_class_mut(root, parent_name.as_str()) else {
        return Err(DiagError::new(
            Stage::Emit,
            DiagCode::EmitFailed,
            format!(
                "host {} is not part of the output unit",
                parent_name.as_str()
            ),
        ));
    };
    match parent
        .inner
        .iter()
        .position(|inner| inner.name == decl.name)
    {
        Some(index) => parent.inner[index] = decl,
        None => parent.inner.push(decl),
    }
    Ok(())
}

struct RefSource<'a> {
    nest: &'a NestPlan,
    refs: UnitRefs,
}

/// ADR 0011 §7/§8 extension: a local/anonymous type in a signature or field
/// type cannot be declared without the sibling classfile, so the whole unit
/// fails. Body references stay method-level (`NestUnresolved`).
fn check_class_signature(class: &ClassFile, synth: &SyntheticPlan) -> Result<(), DiagError> {
    let fail = |what: &str| {
        Err(DiagError::new(
            Stage::Emit,
            DiagCode::EmitFailed,
            format!("{what} references a local or anonymous class outside the input unit"),
        ))
    };
    if class
        .super_class
        .as_ref()
        .is_some_and(crate::model::is_local_like)
    {
        return fail("the superclass");
    }
    if class.interfaces.iter().any(crate::model::is_local_like) {
        return fail("an implemented interface");
    }
    for field in &class.fields {
        if crate::model::type_has_local_like(&field.desc) {
            return fail("a field type");
        }
    }
    for method in class
        .methods
        .iter()
        .filter(|method| !crate::model::synthetic::body_unused(method))
    {
        // A kept accessor constructor prints its marker parameter as `Object`,
        // so the local-like marker type never reaches the source.
        let printed = match synth.decision(&class.this_class, method) {
            MethodDecision::AccessorCtor => method.desc.params.len().saturating_sub(1),
            _ => method.desc.params.len(),
        };
        if method
            .desc
            .params
            .iter()
            .take(printed)
            .any(crate::model::type_has_local_like)
            || crate::model::type_has_local_like(&method.desc.ret)
        {
            return fail("a method descriptor");
        }
        if printed != method.desc.params.len() {
            continue;
        }
        if method.exceptions.iter().any(crate::model::is_local_like) {
            return fail("a throws clause");
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn prepare_input_class(
    class: &ClassFile,
    nest: &NestPlan,
    bodies: &[Option<Body>],
    synth: &SyntheticPlan,
    enum_mode: EnumMode,
    static_writes: &BTreeSet<(String, String)>,
    referenced: &BTreeSet<(String, String)>,
    overrides: &BTreeMap<MethodId, bool>,
    diags: &mut Vec<DiagError>,
) -> Result<ClassDecl, DiagError> {
    // Every diagnostic `prepare` records for this class belongs to it, and so
    // does a class-level refusal: the batch layer routes both by owner
    // (spec §7.2).
    let start = diags.len();
    let result = prepare_input_class_inner(
        class,
        nest,
        bodies,
        synth,
        enum_mode,
        static_writes,
        referenced,
        overrides,
        diags,
    );
    for diag in &mut diags[start..] {
        diag.set_owner(class.this_class.clone());
    }
    result.map_err(|error| error.for_class(class.this_class.clone()))
}

#[allow(clippy::too_many_arguments)]
fn prepare_input_class_inner(
    class: &ClassFile,
    nest: &NestPlan,
    bodies: &[Option<Body>],
    synth: &SyntheticPlan,
    enum_mode: EnumMode,
    static_writes: &BTreeSet<(String, String)>,
    referenced: &BTreeSet<(String, String)>,
    overrides: &BTreeMap<MethodId, bool>,
    diags: &mut Vec<DiagError>,
) -> Result<ClassDecl, DiagError> {
    // ADR 0033 §1: a binary simple name that is not a Java identifier has no
    // source spelling at all. The class fails instead of the emitter inventing
    // a name; the declaration name and the file name are the same binary
    // simple name (§2), so the whole class has nowhere to go.
    if !crate::model::is_identifier(class.this_class.binary_simple_name()) {
        return Err(DiagError::new(
            Stage::Emit,
            DiagCode::EmitFailed,
            format!(
                "{} has no legal Java spelling: its binary simple name is not an identifier",
                class.this_class.as_str()
            ),
        ));
    }
    let outer_field = nest.outer_field_name().cloned();
    // ADR 0029 §3: a `<clinit>` the pipeline could not lift has no method-level
    // placeholder, and dropping it silently would change class initialization.
    // The printable, compilable answer is to drop the block and give every
    // blank `static final` the JVM default. The decision is made before the
    // field loop because the field initializers depend on it.
    let drop_block = enum_mode != EnumMode::Simple
        && class.methods.iter().enumerate().any(|(index, method)| {
            &*method.name == "<clinit>"
                && method.code.is_some()
                && bodies.get(index).and_then(Option::as_ref).is_none()
        });
    let mut fields = Vec::new();
    for field in &class.fields {
        // A simple enum regenerates the whole `$VALUES`; a promoted one gets
        // the constants from `enum_constants` and regenerates it as well.
        if enum_mode.is_printed_enum() && &*field.name == "$VALUES" {
            continue;
        }
        if outer_field
            .as_deref()
            .is_some_and(|name| &*field.name == name)
        {
            // `nest` folded every read; the field has no source form left.
            continue;
        }
        if field.flags.contains(AccessFlags::SYNTHETIC)
            && !referenced.contains(&(field.name.to_string(), field.desc.to_descriptor()))
            && !synth.keeps_switch_map(&crate::model::MemberKey::of_field(&class.this_class, field))
        {
            continue;
        }
        fields.push(FieldDecl {
            info: field.clone(),
            init: static_init_expr(field, class, static_writes, drop_block, diags)?,
        });
    }
    if drop_block {
        let defaulted = default_blank_static_finals(&mut fields);
        diags.push(
            DiagError::new(
                Stage::Prepare,
                DiagCode::StaticInitDropped,
                format!(
                    "the static initializer of {} could not be decompiled; dropped the block and default-initialized {defaulted} blank final field(s)",
                    class.this_class.source_name()
                ),
            )
            .for_class(class.this_class.clone()),
        );
    }

    let mut methods = Vec::new();
    let mut static_init = None;
    for (index, method) in class.methods.iter().enumerate() {
        if &*method.name == "<clinit>" {
            if enum_mode == EnumMode::Simple {
                // The whole `<clinit>` is the constant array assembly that the
                // `enum` keyword re-creates.
                continue;
            }
            if let Some(body) = bodies.get(index).and_then(Option::as_ref) {
                static_init = Some(body.clone());
            }
            // A missing body was already turned into a dropped block above; a
            // static initializer never fails the class (ADR 0029 §3).
            continue;
        }
        if enum_mode != EnumMode::NotEnum && is_generated_enum_method(method, class) {
            continue;
        }
        if enum_mode == EnumMode::Promoted
            && &*method.name == "<init>"
            && method.flags.contains(AccessFlags::SYNTHETIC)
        {
            // The marker shim has no source form: the constant list carries the
            // arguments and `enum_body` removes the machinery that calls it.
            continue;
        }
        let header_ctor = enum_mode.is_printed_enum() && &*method.name == "<init>";
        let external_ctor = nest.restored && &*method.name == "<init>";
        let elided_params = if header_ctor {
            2
        } else if external_ctor {
            1
        } else {
            0
        };
        let override_annotation = overrides
            .get(&MethodId(index as u16))
            .copied()
            .unwrap_or(false);
        match synth.decision(&class.this_class, method) {
            MethodDecision::Declare => methods.push(MethodDecl {
                id: MethodId(index as u16),
                info: method.clone(),
                body: bodies.get(index).cloned().flatten(),
                elided_params,
                enum_header: header_ctor,
                accessor_marker: false,
                override_annotation,
                stub: None,
                param_slots: None,
            }),
            MethodDecision::Drop => {
                // javac regenerates `$deserializeLambda$` from the source's
                // serializable lambdas; declaring it is a hard conflict
                // (ADR 0022 §8). The cost is the old serialization stream, so
                // the drop stays visible.
                if crate::model::synthetic::family(method)
                    == Some(crate::model::SyntheticFamily::DeserializeLambda)
                {
                    diags.push(
                        DiagError::new(
                            Stage::Pass,
                            DiagCode::SugarDiverged,
                            "serialization support method $deserializeLambda$ is dropped",
                        )
                        .for_method(index),
                    );
                }
            }
            MethodDecision::AccessorCtor => {
                // The marker parameter prints as `Object`; the constructor
                // delegates to the real one (ADR 0015 §7).
                methods.push(MethodDecl {
                    id: MethodId(index as u16),
                    info: method.clone(),
                    body: Some(accessor_ctor_body(&method.desc, elided_params)),
                    elided_params,
                    enum_header: header_ctor,
                    accessor_marker: true,
                    override_annotation,
                    stub: None,
                    param_slots: None,
                });
            }
            MethodDecision::Helper => {
                let Some((helper, shape)) = synth.helper(&class.this_class, method) else {
                    continue;
                };
                let info = Arc::new(MethodInfo {
                    flags: method.flags,
                    name: helper.clone(),
                    desc: method.desc.clone(),
                    signature: None,
                    exceptions: method.exceptions.clone(),
                    code: None,
                });
                methods.push(MethodDecl {
                    id: MethodId(index as u16),
                    info,
                    body: Some(accessor_helper_body(shape, &method.desc)),
                    elided_params: 0,
                    enum_header: false,
                    accessor_marker: false,
                    override_annotation,
                    stub: None,
                    param_slots: None,
                });
            }
        }
    }

    Ok(ClassDecl {
        name: class.this_class.clone(),
        kind: if nest.local_or_anonymous {
            ClassKind::Local
        } else if nest.is_member() {
            ClassKind::Member
        } else {
            ClassKind::TopLevel
        },
        inner_name: nest.input().and_then(|level| level.inner_name.clone()),
        standalone: false,
        captures: Vec::new(),
        initializer: None,
        flags: if nest.is_member() {
            nest.input()
                .map(|level| level.flags)
                .unwrap_or(class.access)
        } else {
            class.access
        },
        super_: class.super_class.clone(),
        interfaces: class.interfaces.clone(),
        signature: class.signature.clone(),
        fields,
        methods,
        static_init,
        inner: Vec::new(),
        enum_constants: Vec::new(),
    })
}

/// ADR 0011 §1: a member-class input is flattened into a host shell. The shell
/// is a partial view: only members the input actually reaches are declared,
/// and every body is a placeholder.
fn prepare_host_shell(nest: &NestPlan, input: ClassDecl) -> Result<ClassDecl, DiagError> {
    let depth = nest.input_depth();
    let mut shells: Vec<ClassDecl> = nest
        .chain
        .iter()
        .take(depth)
        .enumerate()
        .map(|(index, level)| shell_class(level, index == 0))
        .collect();
    if shells.is_empty() {
        return Ok(input);
    }
    let mut root = shells
        .pop()
        .ok_or_else(|| DiagError::new(Stage::Emit, DiagCode::EmitFailed, "empty host chain"))?;
    root.inner.push(input);
    while let Some(mut outer) = shells.pop() {
        outer.inner.push(root);
        root = outer;
    }

    Ok(root)
}

/// Placeholder reasons travel beside the bodies: `prepare` picks `MethodDecl`s by
/// classfile index, so the stub code has to be copied in afterwards.
pub(crate) fn apply_stubs(unit: &mut Unit, class: &ClassFile, stubs: &[Option<DiagCode>]) {
    if let Some(decl) = find_class_mut(&mut unit.root, class.this_class.as_str()) {
        apply_stubs_to(decl, stubs);
    }
}

pub(crate) fn apply_stubs_to(decl: &mut ClassDecl, stubs: &[Option<DiagCode>]) {
    for method in &mut decl.methods {
        // The reference closure runs first and already recorded its own
        // reason; a driven stub never replaces it (ADR 0022 §7.3).
        if method.stub.is_none() {
            method.stub = stubs.get(usize::from(method.id.0)).copied().flatten();
        }
    }
}

fn wire_unit_refs(
    root: &mut ClassDecl,
    class: &ClassFile,
    nest: &NestPlan,
    bodies: &[Option<Body>],
    real: &BTreeSet<ClassRef>,
    synth: &SyntheticPlan,
) -> Result<(), DiagError> {
    let refs = collect_unit_refs(class, bodies, synth);
    let type_refs: Vec<String> = refs.types.iter().cloned().collect();
    for name in type_refs {
        ensure_member_stub(root, &ClassRef::new(name.as_str()), nest)?;
    }
    apply_unit_refs(root, nest, &refs, real)
}

fn shell_class(level: &NestLevel, outermost: bool) -> ClassDecl {
    ClassDecl {
        name: level.class.clone(),
        kind: ClassKind::Member,
        inner_name: level.inner_name.clone(),
        standalone: false,
        captures: Vec::new(),
        initializer: None,
        // The top host's own class header is unknowable; only its nesting
        // entry (if any) would be, and `outermost` here is a top-level shell.
        flags: if outermost {
            AccessFlags::empty()
        } else {
            level.flags
        },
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

#[derive(Default)]
struct UnitRefs {
    fields: BTreeMap<(String, String, String, bool), TypeRef>,
    methods: BTreeMap<(String, String, String, bool), MethodDescriptor>,
    ctors: BTreeMap<(String, String), CtorRef>,
    types: BTreeSet<String>,
    super_class: Option<ClassRef>,
}

struct CtorRef {
    desc: MethodDescriptor,
    /// The descriptor is already the source-visible one (a `super(...)` call
    /// carries no target descriptor, so its argument types stand in).
    visible: bool,
}

fn collect_unit_refs(
    class: &ClassFile,
    bodies: &[Option<Body>],
    synth: &SyntheticPlan,
) -> UnitRefs {
    let mut refs = UnitRefs {
        super_class: class.super_class.clone(),
        ..UnitRefs::default()
    };
    collect_type_ref(&TypeRef::Class(class.this_class.clone()), &mut refs);
    if let Some(super_) = &class.super_class {
        collect_type_ref(&TypeRef::Class(super_.clone()), &mut refs);
    }
    for interface in &class.interfaces {
        collect_type_ref(&TypeRef::Class(interface.clone()), &mut refs);
    }
    for field in &class.fields {
        collect_type_ref(&field.desc, &mut refs);
    }
    for method in &class.methods {
        // A kept accessor constructor prints its marker parameter as `Object`,
        // so the marker type is never a unit reference.
        let printed = match synth.decision(&class.this_class, method) {
            MethodDecision::AccessorCtor => method.desc.params.len().saturating_sub(1),
            _ => method.desc.params.len(),
        };
        for param in method.desc.params.iter().take(printed) {
            collect_type_ref(param, &mut refs);
        }
        collect_type_ref(&method.desc.ret, &mut refs);
        for exception in &method.exceptions {
            collect_type_ref(&TypeRef::Class(exception.clone()), &mut refs);
        }
    }
    for body in bodies.iter().flatten() {
        collect_stmt_refs(&body.root, &body.types, &mut refs);
    }
    refs
}

fn collect_type_ref(ty: &TypeRef, refs: &mut UnitRefs) {
    match ty {
        TypeRef::Class(class) => {
            refs.types.insert(class.as_str().to_string());
        }
        TypeRef::Array(element, _) => collect_type_ref(element, refs),
        TypeRef::Intersection(types) => {
            for ty in types {
                collect_type_ref(ty, refs);
            }
        }
        TypeRef::Primitive(_) | TypeRef::Unknown => {}
    }
}

fn collect_stmt_refs(stmt: &Stmt, types: &TypeTable, refs: &mut UnitRefs) {
    match stmt {
        Stmt::LocalClass(_) => {}
        Stmt::Seq(stmts) => {
            for stmt in stmts {
                collect_stmt_refs(stmt, types, refs);
            }
        }
        Stmt::VarDecl { init, .. } => {
            if let Some(init) = init {
                collect_expr_refs(init, refs);
            }
        }
        Stmt::Assign { target, value, .. } => {
            collect_lvalue_refs(target, refs);
            collect_expr_refs(value, refs);
        }
        Stmt::CtorCall { target, args } => {
            if *target == CtorTarget::Super {
                if let Some(super_) = refs.super_class.clone() {
                    let desc = MethodDescriptor {
                        params: args
                            .iter()
                            .map(|arg| expr_static_type(arg, types))
                            .collect(),
                        ret: TypeRef::void(),
                    };
                    refs.ctors
                        .entry((super_.as_str().to_string(), desc.to_string()))
                        .or_insert(CtorRef {
                            desc,
                            visible: true,
                        });
                    refs.types.insert(super_.as_str().to_string());
                }
            }
            for arg in args {
                collect_expr_refs(arg, refs);
            }
        }
        Stmt::Expr(expr) => collect_expr_refs(expr, refs),
        Stmt::If { cond, then_, else_ } => {
            collect_expr_refs(cond, refs);
            collect_stmt_refs(then_, types, refs);
            if let Some(else_) = else_ {
                collect_stmt_refs(else_, types, refs);
            }
        }
        Stmt::Switch {
            selector,
            cases,
            default,
        } => {
            collect_expr_refs(selector, refs);
            for case in cases {
                for stmt in &case.body {
                    collect_stmt_refs(stmt, types, refs);
                }
            }
            if let Some(default) = default {
                collect_stmt_refs(default, types, refs);
            }
        }
        Stmt::While { cond, body } => {
            collect_expr_refs(cond, refs);
            collect_stmt_refs(body, types, refs);
        }
        Stmt::DoWhile { body, cond } => {
            collect_stmt_refs(body, types, refs);
            collect_expr_refs(cond, refs);
        }
        Stmt::For {
            init,
            cond,
            update,
            body,
        } => {
            for stmt in init {
                collect_stmt_refs(stmt, types, refs);
            }
            if let Some(cond) = cond {
                collect_expr_refs(cond, refs);
            }
            for stmt in update {
                collect_stmt_refs(stmt, types, refs);
            }
            collect_stmt_refs(body, types, refs);
        }
        Stmt::ForEach { iterable, body, .. } => {
            collect_expr_refs(iterable, refs);
            collect_stmt_refs(body, types, refs);
        }
        Stmt::Try {
            resources,
            body,
            catches,
            finally_,
        } => {
            // A resource header and a catch clause both spell a type, so the
            // referenced-type set must carry them like any other type use.
            for resource in resources {
                let ty = types.resolved(resource.ty);
                collect_type_ref(&ty, refs);
                collect_expr_refs(&resource.init, refs);
            }
            collect_stmt_refs(body, types, refs);
            for clause in catches {
                if let crate::ir::region::CatchKinds::Types(kinds) = &clause.kinds {
                    for class in kinds {
                        refs.types.insert(class.as_str().to_string());
                    }
                }
                collect_stmt_refs(&clause.body, types, refs);
            }
            if let Some(finally_) = finally_ {
                collect_stmt_refs(finally_, types, refs);
            }
        }
        Stmt::Labeled { body, .. } => collect_stmt_refs(body, types, refs),
        Stmt::Break(_) | Stmt::Continue(_) | Stmt::Empty | Stmt::Return(None) => {}
        Stmt::MonitorEnter(expr) | Stmt::MonitorExit(expr) => collect_expr_refs(expr, refs),
        Stmt::Synchronized { lock, body } => {
            collect_expr_refs(lock, refs);
            collect_stmt_refs(body, types, refs);
        }
        Stmt::Return(Some(expr)) => collect_expr_refs(expr, refs),
        Stmt::Throw(expr) => collect_expr_refs(expr, refs),
        Stmt::Assert { cond, detail } => {
            collect_expr_refs(cond, refs);
            if let Some(detail) = detail {
                collect_expr_refs(detail, refs);
            }
        }
    }
}

fn collect_lvalue_refs(target: &LValue, refs: &mut UnitRefs) {
    match target {
        LValue::Local(_) => {}
        LValue::Field {
            target,
            owner,
            name,
            desc,
            is_static,
        } => {
            refs.types.insert(owner.as_str().to_string());
            refs.fields.insert(
                (
                    owner.as_str().to_string(),
                    name.to_string(),
                    desc.to_descriptor(),
                    *is_static,
                ),
                desc.clone(),
            );
            if let Some(target) = target {
                collect_expr_refs(target, refs);
            }
        }
        LValue::Array { array, index } => {
            collect_expr_refs(array, refs);
            collect_expr_refs(index, refs);
        }
    }
}

fn collect_expr_refs(expr: &Expr, refs: &mut UnitRefs) {
    match &expr.kind {
        ExprKind::NewAnon { .. } | ExprKind::Capture { .. } => {}
        ExprKind::Const(_) | ExprKind::Local(_) | ExprKind::OuterThis { .. } | ExprKind::New(_) => {
        }
        ExprKind::FieldGet {
            target,
            owner,
            name,
            desc,
            is_static,
        } => {
            refs.types.insert(owner.as_str().to_string());
            refs.fields.insert(
                (
                    owner.as_str().to_string(),
                    name.to_string(),
                    desc.to_descriptor(),
                    *is_static,
                ),
                desc.clone(),
            );
            if let Some(target) = target {
                collect_expr_refs(target, refs);
            }
        }
        ExprKind::ArrayLoad { array, index } => {
            collect_expr_refs(array, refs);
            collect_expr_refs(index, refs);
        }
        ExprKind::Invoke {
            kind,
            owner,
            name,
            desc,
            args,
        } => {
            // An array `ClassRef` is an identity, not a member owner: it must
            // never reach `refs.types` (ADR 0031 decision one).
            if !owner.as_str().starts_with('[') {
                refs.types.insert(owner.as_str().to_string());
            }
            for param in &desc.params {
                collect_type_ref(param, refs);
            }
            collect_type_ref(&desc.ret, refs);
            if *kind == InvokeKind::Special && &**name == "<init>" {
                refs.ctors.insert(
                    (owner.as_str().to_string(), desc.to_string()),
                    CtorRef {
                        desc: desc.clone(),
                        visible: false,
                    },
                );
            } else {
                refs.methods.insert(
                    (
                        owner.as_str().to_string(),
                        name.to_string(),
                        desc.to_string(),
                        *kind == InvokeKind::Static,
                    ),
                    desc.clone(),
                );
            }
            for arg in args {
                collect_expr_refs(arg, refs);
            }
        }
        ExprKind::NewArray { elem, dims } => {
            collect_type_ref(elem, refs);
            for dim in dims {
                collect_expr_refs(dim, refs);
            }
        }
        ExprKind::Cast { value, to } | ExprKind::InstanceOf { value, ty: to } => {
            collect_type_ref(to, refs);
            collect_expr_refs(value, refs);
        }
        ExprKind::BinOp { lhs, rhs, .. } => {
            collect_expr_refs(lhs, refs);
            collect_expr_refs(rhs, refs);
        }
        ExprKind::UnOp { value, .. } | ExprKind::Length(value) => {
            collect_expr_refs(value, refs);
        }
        ExprKind::Ternary { cond, then_, else_ } => {
            collect_expr_refs(cond, refs);
            collect_expr_refs(then_, refs);
            collect_expr_refs(else_, refs);
        }
        ExprKind::ArrayInit { elem, values } => {
            collect_type_ref(elem, refs);
            for value in values {
                collect_expr_refs(value, refs);
            }
        }
        ExprKind::Lambda { captures, .. } => {
            for capture in captures {
                collect_expr_refs(capture, refs);
            }
        }
        ExprKind::MethodRef { receiver, .. } => {
            if let Some(receiver) = receiver {
                collect_expr_refs(receiver, refs);
            }
        }
    }
}

/// Best-effort argument type for a synthesized `super(...)` stub descriptor.
/// Bodies carry their own `TypeTable`, which this collector does not need for
/// member shapes; unknown arguments are declared as `Object`.
fn expr_static_type(expr: &Expr, types: &TypeTable) -> TypeRef {
    let resolved = types.resolved(expr.ty);
    if !resolved.is_unknown() {
        return resolved;
    }
    match &expr.kind {
        ExprKind::NewAnon { base, .. } => TypeRef::Class(base.clone()),
        ExprKind::Capture { .. } => TypeRef::object(),
        ExprKind::Const(_) | ExprKind::Local(_) | ExprKind::OuterThis { .. } => TypeRef::object(),
        ExprKind::New(class) => TypeRef::Class(class.clone()),
        ExprKind::Invoke { desc, .. } => desc.ret.clone(),
        ExprKind::FieldGet { desc, .. } => desc.clone(),
        ExprKind::NewArray { elem, .. } | ExprKind::ArrayInit { elem, .. } => elem.clone(),
        ExprKind::Cast { to, .. } => to.clone(),
        ExprKind::InstanceOf { .. } => TypeRef::boolean(),
        ExprKind::ArrayLoad { .. } => TypeRef::object(),
        ExprKind::Lambda { .. } | ExprKind::MethodRef { .. } => TypeRef::object(),
        ExprKind::BinOp { .. } | ExprKind::UnOp { .. } | ExprKind::Length(_) => TypeRef::int(),
        ExprKind::Ternary { then_, .. } => expr_static_type(then_, types),
    }
}

fn ensure_member_stub(
    root: &mut ClassDecl,
    class: &ClassRef,
    nest: &NestPlan,
) -> Result<(), DiagError> {
    if find_class(root, class.as_str()).is_some() {
        return Ok(());
    }
    let Some(level) = nest.level(class) else {
        return Ok(());
    };
    let Some(outer) = level.outer.clone() else {
        return Ok(());
    };
    if find_class(root, outer.as_str()).is_none() {
        return Ok(());
    }
    ensure_member_stub(root, &outer, nest)?;
    let Some(parent) = find_class_mut(root, outer.as_str()) else {
        return Ok(());
    };
    if parent
        .inner
        .iter()
        .any(|inner| inner.name.as_str() == class.as_str())
    {
        return Ok(());
    }
    let mut stub = ClassDecl {
        name: class.clone(),
        kind: ClassKind::Member,
        inner_name: level.inner_name.clone(),
        standalone: false,
        captures: Vec::new(),
        initializer: None,
        flags: level.flags,
        super_: None,
        interfaces: Vec::new(),
        signature: None,
        fields: Vec::new(),
        methods: Vec::new(),
        static_init: None,
        inner: Vec::new(),
        enum_constants: Vec::new(),
    };
    if level.flags.contains(AccessFlags::INTERFACE) {
        stub.inner.clear();
    }
    parent.inner.push(stub);
    Ok(())
}

/// Declare the shapes a body reaches but the unit does not own. `real` are the
/// classes this unit declares with their own classfile: their members come from
/// the classfile, never from a stub (ADR 0015 §1).
fn apply_unit_refs(
    root: &mut ClassDecl,
    nest: &NestPlan,
    refs: &UnitRefs,
    real: &BTreeSet<ClassRef>,
) -> Result<(), DiagError> {
    for ((owner, name, desc, is_static), desc_ty) in &refs.fields {
        let Some(decl) = find_class_mut(root, owner) else {
            continue;
        };
        if real.contains(&decl.name) {
            continue;
        }
        if decl.flags.contains(AccessFlags::INTERFACE) {
            continue;
        }
        if decl
            .fields
            .iter()
            .any(|field| &*field.info.name == name && field.info.desc.to_descriptor() == *desc)
        {
            continue;
        }
        let mut flags = AccessFlags::PRIVATE;
        if *is_static {
            flags |= AccessFlags::STATIC;
        }
        decl.fields.push(FieldDecl {
            info: Arc::new(FieldInfo {
                flags,
                name: Arc::from(name.as_str()),
                desc: desc_ty.clone(),
                signature: None,
                constant: None,
            }),
            init: None,
        });
    }
    for ((owner, name, desc, is_static), method_desc) in &refs.methods {
        let Some(decl) = find_class_mut(root, owner) else {
            continue;
        };
        if real.contains(&decl.name) || decl.flags.contains(AccessFlags::INTERFACE) {
            continue;
        }
        if decl
            .methods
            .iter()
            .any(|method| &*method.info.name == name && method.info.desc.to_string() == *desc)
        {
            continue;
        }
        let mut flags = AccessFlags::PRIVATE;
        if *is_static {
            flags |= AccessFlags::STATIC;
        }
        decl.methods.push(MethodDecl {
            id: MethodId(0),
            info: Arc::new(MethodInfo {
                flags,
                name: Arc::from(name.as_str()),
                desc: method_desc.clone(),
                signature: None,
                exceptions: Vec::new(),
                code: None,
            }),
            body: None,
            elided_params: 0,
            enum_header: false,
            accessor_marker: false,
            override_annotation: false,
            stub: Some(DiagCode::Unrepresentable),
            param_slots: None,
        });
    }
    for ((owner, _), ctor) in &refs.ctors {
        let Some(decl) = find_class_mut(root, owner) else {
            continue;
        };
        if real.contains(&decl.name) || decl.flags.contains(AccessFlags::INTERFACE) {
            continue;
        }
        let visible_owner = ClassRef::new(owner.as_str());
        let (desc, elided) = if ctor.visible {
            let mut desc = ctor.desc.clone();
            let mut elided = 0;
            if nest.is_non_static_member(&visible_owner) && !desc.params.is_empty() {
                desc.params.remove(0);
                elided = 1;
            }
            (desc, elided)
        } else {
            visible_ctor_desc(ctor.desc.clone(), &visible_owner, nest)
        };
        if decl
            .methods
            .iter()
            .any(|method| &*method.info.name == "<init>" && method.info.desc == desc)
        {
            continue;
        }
        decl.methods.push(MethodDecl {
            id: MethodId(0),
            info: Arc::new(MethodInfo {
                flags: AccessFlags::PRIVATE,
                name: Arc::from("<init>"),
                desc,
                signature: None,
                exceptions: Vec::new(),
                code: None,
            }),
            body: None,
            elided_params: elided,
            enum_header: false,
            accessor_marker: false,
            override_annotation: false,
            stub: Some(DiagCode::Unrepresentable),
            param_slots: None,
        });
    }
    Ok(())
}

fn visible_ctor_desc(
    mut desc: MethodDescriptor,
    owner: &ClassRef,
    nest: &NestPlan,
) -> (MethodDescriptor, u8) {
    let mut elided = 0;
    if nest.is_non_static_member(owner) && !desc.params.is_empty() {
        desc.params.remove(0);
        elided = 1;
    }
    if desc.params.last().is_some_and(|last| {
        let TypeRef::Class(marker) = last else {
            return false;
        };
        let expected = format!("{}$", owner.as_str());
        marker
            .as_str()
            .strip_prefix(&expected)
            .is_some_and(|digits| {
                !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
            })
    }) {
        desc.params.pop();
    }
    (desc, elided)
}

fn find_class<'a>(root: &'a ClassDecl, name: &str) -> Option<&'a ClassDecl> {
    if root.name.as_str() == name {
        return Some(root);
    }
    root.inner.iter().find_map(|inner| find_class(inner, name))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EnumMode {
    NotEnum,
    /// Constants without arguments; the whole `<clinit>` is machinery.
    Simple,
    /// At least one constant body is in the unit, so `enum_body` writes the
    /// constant list (ADR 0021 §1). The enum prints as `enum` syntax whatever
    /// its abstractness, constructor arguments or user static initialization.
    Promoted,
    /// A complex enum without constant bodies: v0.1's `final class` form, with
    /// ADR 0025's `$values()` normalization.
    Complex,
}

impl EnumMode {
    /// Whether `emit::render` writes this enum with `enum` syntax: simple enums
    /// (no constant bodies) and promoted enums (constant list) do; complex ones
    /// stay a degraded `final class`.
    fn is_printed_enum(self) -> bool {
        matches!(self, Self::Simple | Self::Promoted)
    }
}

fn enum_mode(class: &ClassFile, bodies: &[Option<Body>], promoted: bool) -> EnumMode {
    if !class.access.contains(AccessFlags::ENUM) {
        return EnumMode::NotEnum;
    }
    if promoted {
        return EnumMode::Promoted;
    }
    if is_simple_enum(class, bodies) {
        EnumMode::Simple
    } else {
        EnumMode::Complex
    }
}

/// ADR 0012 §8 / emit contract §5.4: constants without arguments, a `<clinit>`
/// that only assembles them plus `$VALUES`, and `(String, int)` constructor
/// headers that are referenced nowhere else.
fn is_simple_enum(class: &ClassFile, bodies: &[Option<Body>]) -> bool {
    if class.access.contains(AccessFlags::ABSTRACT) {
        return false;
    }
    if !class
        .super_class
        .as_ref()
        .is_some_and(|super_| super_.as_str() == "java/lang/Enum")
    {
        return false;
    }
    if class.methods.iter().any(|method| {
        method.flags.contains(AccessFlags::ABSTRACT)
            && !crate::model::synthetic::body_unused(method)
    }) {
        return false;
    }
    let Some(clinit) = class
        .methods
        .iter()
        .position(|method| &*method.name == "<clinit>")
    else {
        return false;
    };
    let Some(Some(body)) = bodies.get(clinit) else {
        return false;
    };
    let Stmt::Seq(stmts) = &body.root else {
        return false;
    };
    let constants: Vec<&Arc<FieldInfo>> = class
        .fields
        .iter()
        .filter(|field| field.flags.contains(AccessFlags::ENUM))
        .collect();
    let mut seen = vec![false; constants.len()];
    for stmt in stmts {
        match stmt {
            Stmt::Return(None) | Stmt::Empty | Stmt::VarDecl { .. } => {}
            Stmt::Assign {
                target: LValue::Array { .. },
                ..
            } => {}
            Stmt::Assign {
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
            } => {
                if owner != &class.this_class {
                    return false;
                }
                if &**name == "$VALUES" {
                    continue;
                }
                let Some(position) = constants
                    .iter()
                    .position(|field| field.name == *name && field.desc == *desc)
                else {
                    return false;
                };
                if seen[position] {
                    return false;
                }
                seen[position] = true;
                if !enum_constant_init(value, class, constants[position], position) {
                    return false;
                }
            }
            _ => return false,
        }
    }
    if seen.iter().any(|seen| !seen) {
        return false;
    }
    for (index, method) in class.methods.iter().enumerate() {
        if &*method.name != "<init>" || crate::model::synthetic::body_unused(method) {
            continue;
        }
        if method.desc.params.len() < 2
            || method.desc.params[0] != TypeRef::Class(ClassRef::new("java/lang/String"))
            || method.desc.params[1] != TypeRef::int()
        {
            return false;
        }
        // A rejected constructor body has no value graph left; the stub body
        // is a bare `super()`/`this()` (or no body at all), so the header
        // reference check has nothing to inspect. The `<clinit>` shape and the
        // descriptor still identify the enum.
        let Some(Some(body)) = bodies.get(index) else {
            continue;
        };
        let Stmt::Seq(stmts) = &body.root else {
            return false;
        };
        let stub_body =
            stmts.len() == 1 && matches!(&stmts[0], Stmt::CtorCall { args, .. } if args.is_empty());
        let head_ok = stub_body
            || match stmts.first() {
                Some(Stmt::CtorCall {
                    target: CtorTarget::Super,
                    args,
                }) => args.len() == 2 && is_header_param(args, 2),
                Some(Stmt::CtorCall {
                    target: CtorTarget::This,
                    args,
                }) => args.len() >= 2 && is_header_param(args, 2),
                _ => false,
            };
        if !head_ok {
            return false;
        }
        if !stub_body
            && stmts
                .iter()
                .skip(1)
                .any(|stmt| stmt_uses_slot(stmt, 1) || stmt_uses_slot(stmt, 2))
        {
            return false;
        }
    }
    true
}

fn is_header_param(args: &[Expr], count: usize) -> bool {
    (0..count).all(|offset| {
        matches!(
            args.get(offset).map(|arg| &arg.kind),
            Some(ExprKind::Local(LocalId { slot, version: 0 })) if *slot == offset as u16 + 1
        )
    })
}

fn enum_constant_init(value: &Expr, class: &ClassFile, field: &FieldInfo, position: usize) -> bool {
    let ExprKind::Invoke {
        kind,
        owner,
        name,
        desc,
        args,
    } = &value.kind
    else {
        return false;
    };
    if *kind != InvokeKind::Special
        || owner != &class.this_class
        || &**name != "<init>"
        || desc.params.len() != 2
        || args.len() != 3
    {
        return false;
    }
    matches!(&args[0].kind, ExprKind::New(owner) if owner == &class.this_class)
        && matches!(&args[1].kind, ExprKind::Const(Constant::String(text)) if **text == *field.name)
        && matches!(&args[2].kind, ExprKind::Const(Constant::Int(ordinal)) if *ordinal == position as i32)
}

fn stmt_uses_slot(stmt: &Stmt, slot: u16) -> bool {
    match stmt {
        Stmt::LocalClass(_) => false,
        Stmt::Seq(stmts) => stmts.iter().any(|stmt| stmt_uses_slot(stmt, slot)),
        Stmt::VarDecl { init, .. } => init.as_ref().is_some_and(|expr| expr_uses_slot(expr, slot)),
        Stmt::Assign { target, value, .. } => {
            lvalue_uses_slot(target, slot) || expr_uses_slot(value, slot)
        }
        Stmt::CtorCall { args, .. } => args.iter().any(|arg| expr_uses_slot(arg, slot)),
        Stmt::Expr(expr) => expr_uses_slot(expr, slot),
        Stmt::If { cond, then_, else_ } => {
            expr_uses_slot(cond, slot)
                || stmt_uses_slot(then_, slot)
                || else_
                    .as_ref()
                    .is_some_and(|stmt| stmt_uses_slot(stmt, slot))
        }
        Stmt::Switch {
            selector,
            cases,
            default,
        } => {
            expr_uses_slot(selector, slot)
                || cases
                    .iter()
                    .any(|case| case.body.iter().any(|stmt| stmt_uses_slot(stmt, slot)))
                || default
                    .as_ref()
                    .is_some_and(|stmt| stmt_uses_slot(stmt, slot))
        }
        Stmt::While { cond, body } => expr_uses_slot(cond, slot) || stmt_uses_slot(body, slot),
        Stmt::DoWhile { body, cond } => stmt_uses_slot(body, slot) || expr_uses_slot(cond, slot),
        Stmt::For {
            init,
            cond,
            update,
            body,
        } => {
            init.iter().any(|stmt| stmt_uses_slot(stmt, slot))
                || cond.as_ref().is_some_and(|expr| expr_uses_slot(expr, slot))
                || update.iter().any(|stmt| stmt_uses_slot(stmt, slot))
                || stmt_uses_slot(body, slot)
        }
        Stmt::ForEach { iterable, body, .. } => {
            expr_uses_slot(iterable, slot) || stmt_uses_slot(body, slot)
        }
        Stmt::Try {
            resources,
            body,
            catches,
            finally_,
        } => {
            resources
                .iter()
                .any(|resource| expr_uses_slot(&resource.init, slot))
                || stmt_uses_slot(body, slot)
                || catches
                    .iter()
                    .any(|clause| stmt_uses_slot(&clause.body, slot))
                || finally_
                    .as_ref()
                    .is_some_and(|stmt| stmt_uses_slot(stmt, slot))
        }
        Stmt::Labeled { body, .. } => stmt_uses_slot(body, slot),
        Stmt::Break(_) | Stmt::Continue(_) => false,
        Stmt::MonitorEnter(expr) | Stmt::MonitorExit(expr) => expr_uses_slot(expr, slot),
        Stmt::Synchronized { lock, body } => {
            expr_uses_slot(lock, slot) || stmt_uses_slot(body, slot)
        }
        Stmt::Return(Some(expr)) => expr_uses_slot(expr, slot),
        Stmt::Throw(expr) => expr_uses_slot(expr, slot),
        Stmt::Assert { cond, detail } => {
            expr_uses_slot(cond, slot)
                || detail
                    .as_ref()
                    .is_some_and(|expr| expr_uses_slot(expr, slot))
        }
        Stmt::Return(None) | Stmt::Empty => false,
    }
}

fn lvalue_uses_slot(target: &LValue, slot: u16) -> bool {
    match target {
        LValue::Local(local) => local.slot == slot,
        LValue::Field { target, .. } => target
            .as_ref()
            .is_some_and(|expr| expr_uses_slot(expr, slot)),
        LValue::Array { array, index } => {
            expr_uses_slot(array, slot) || expr_uses_slot(index, slot)
        }
    }
}

fn expr_uses_slot(expr: &Expr, slot: u16) -> bool {
    match &expr.kind {
        ExprKind::NewAnon { args, .. } => args.iter().any(|arg| expr_uses_slot(arg, slot)),
        ExprKind::Capture { .. } => false,
        ExprKind::Local(local) => local.slot == slot,
        ExprKind::FieldGet { target, .. } => target
            .as_ref()
            .is_some_and(|expr| expr_uses_slot(expr, slot)),
        ExprKind::ArrayLoad { array, index } => {
            expr_uses_slot(array, slot) || expr_uses_slot(index, slot)
        }
        ExprKind::Invoke { args, .. } => args.iter().any(|arg| expr_uses_slot(arg, slot)),
        ExprKind::NewArray { dims, .. } => dims.iter().any(|dim| expr_uses_slot(dim, slot)),
        ExprKind::ArrayInit { values, .. } => {
            values.iter().any(|value| expr_uses_slot(value, slot))
        }
        ExprKind::Cast { value, .. } => expr_uses_slot(value, slot),
        ExprKind::BinOp { lhs, rhs, .. } => expr_uses_slot(lhs, slot) || expr_uses_slot(rhs, slot),
        ExprKind::UnOp { value, .. } => expr_uses_slot(value, slot),
        ExprKind::InstanceOf { value, .. } => expr_uses_slot(value, slot),
        ExprKind::Length(value) => expr_uses_slot(value, slot),
        ExprKind::Ternary { cond, then_, else_ } => {
            expr_uses_slot(cond, slot) || expr_uses_slot(then_, slot) || expr_uses_slot(else_, slot)
        }
        ExprKind::Lambda { captures, .. } => {
            captures.iter().any(|capture| expr_uses_slot(capture, slot))
        }
        ExprKind::MethodRef { receiver, .. } => receiver
            .as_ref()
            .is_some_and(|receiver| expr_uses_slot(receiver, slot)),
        ExprKind::Const(_) | ExprKind::New(_) | ExprKind::OuterThis { .. } => false,
    }
}

/// `values()` / `valueOf()` are recreated by the `enum` keyword; they are
/// never printed from the classfile copy.
fn is_generated_enum_method(method: &MethodInfo, class: &ClassFile) -> bool {
    if !method.flags.contains(AccessFlags::STATIC) {
        return false;
    }
    let array = TypeRef::Array(Box::new(TypeRef::Class(class.this_class.clone())), 1);
    match &*method.name {
        "values" => method.desc.params.is_empty() && method.desc.ret == array,
        "valueOf" => {
            method.desc.params.len() == 1
                && method.desc.params[0] == TypeRef::Class(ClassRef::new("java/lang/String"))
                && method.desc.ret == TypeRef::Class(class.this_class.clone())
        }
        // JDK 9+ `--release 8`: the private static synthetic `$values()` helper
        // that fills `$VALUES` (ADR 0025). Never a source member.
        "$values" => {
            method.flags.contains(AccessFlags::SYNTHETIC)
                && method.desc.params.is_empty()
                && method.desc.ret == array
        }
        _ => false,
    }
}

/// A local/anonymous/constant-body declaration for the unit-level passes. A
/// constant body keeps its constructor for now: `enum_body` claims the
/// declaration, and `inits` (`demote_constant_body_ctor`) turns the residual
/// `<init>` statements into the body's `initializer` (ADR 0021 §2).
pub(crate) fn prepare_enum_body_decl(
    class: &ClassFile,
    nest: &NestPlan,
    synth: &SyntheticPlan,
    bodies: &[Option<Body>],
    stubs: &[Option<DiagCode>],
    overrides: &BTreeMap<MethodId, bool>,
) -> Result<(ClassDecl, Vec<(usize, DiagError)>), DiagError> {
    if class
        .methods
        .iter()
        .any(|method| &*method.name == "<clinit>" && method.code.is_some())
    {
        return Err(DiagError::new(
            Stage::Emit,
            DiagCode::EnumConstantBodyUnsupported,
            format!(
                "{} has a static initializer, which an enum constant body cannot carry",
                class.this_class.source_name()
            ),
        ));
    }
    let mut diags = Vec::new();
    let static_writes = collect_static_writes(class);
    let referenced = collect_field_references(class, bodies);
    let mut decl = prepare_input_class(
        class,
        nest,
        bodies,
        synth,
        EnumMode::NotEnum,
        &static_writes,
        &referenced,
        overrides,
        &mut diags,
    )?;
    decl.kind = ClassKind::EnumConstantBody;
    decl.inner_name = None;
    decl.standalone = false;
    decl.super_ = None;
    decl.interfaces.clear();
    apply_stubs_to(&mut decl, stubs);
    let rejected = close_references(class, &mut decl, &mut diags)?;
    Ok((decl, rejected))
}

/// ADR 0025: a degraded (`EnumMode::Complex`) enum written by JDK 9+
/// `--release 8` stores `$values()` into `$VALUES`. Rewrite that one store to
/// the array literal javac 8 writes, keep the field and the store, and refuse
/// any other `$values` reference explicitly (method-level for a method body,
/// class-level for the static initializer).
fn normalize_enum_values(
    class: &ClassFile,
    bodies: &[Option<Body>],
    promoted: bool,
    decl: &mut ClassDecl,
) -> Result<Vec<(usize, DiagError)>, DiagError> {
    if enum_mode(class, bodies, promoted) != EnumMode::Complex {
        return Ok(Vec::new());
    }
    let enum_fields: Vec<(Arc<str>, TypeRef)> = decl
        .fields
        .iter()
        .filter(|field| field.info.flags.contains(AccessFlags::ENUM))
        .map(|field| (field.info.name.clone(), field.info.desc.clone()))
        .collect();
    if let Some(static_init) = decl.static_init.as_mut() {
        rewrite_values_store(class, &enum_fields, static_init);
        if statements_call_values(&static_init.root, &class.this_class) {
            return Err(DiagError::new(
                Stage::Emit,
                DiagCode::EmitFailed,
                format!(
                    "the static initializer of {} calls $values() outside the $VALUES store",
                    class.this_class.source_name()
                ),
            ));
        }
    }
    let mut rejected = Vec::new();
    for method in &mut decl.methods {
        let Some(body) = method.body.as_ref() else {
            continue;
        };
        if !statements_call_values(&body.root, &class.this_class) {
            continue;
        }
        let index = usize::from(method.id.0);
        method.body = None;
        method.stub = Some(DiagCode::Unrepresentable);
        rejected.push((
            index,
            DiagError::new(
                Stage::Emit,
                DiagCode::Unrepresentable,
                format!(
                    "{} calls the dropped $values() helper of a degraded enum",
                    method.info.name
                ),
            )
            .for_method(index),
        ));
    }
    Ok(rejected)
}

/// Replace `$VALUES = E.$values()` with `$VALUES = new E[] { A, B, … }`.
fn rewrite_values_store(class: &ClassFile, elements: &[(Arc<str>, TypeRef)], body: &mut Body) {
    let Stmt::Seq(stmts) = &mut body.root else {
        return;
    };
    let array = TypeRef::Array(Box::new(TypeRef::Class(class.this_class.clone())), 1);
    for stmt in stmts {
        let Stmt::Assign {
            target:
                LValue::Field {
                    target: None,
                    owner,
                    name,
                    is_static: true,
                    ..
                },
            value,
            ..
        } = stmt
        else {
            continue;
        };
        if owner != &class.this_class
            || &**name != "$VALUES"
            || !is_values_helper_call(value, class)
        {
            continue;
        }
        let ty = body.types.add_resolved(array.clone());
        let values = elements
            .iter()
            .map(|(name, desc)| {
                let element = body
                    .types
                    .add_resolved(TypeRef::Class(class.this_class.clone()));
                Expr::new(
                    ExprKind::FieldGet {
                        target: None,
                        owner: class.this_class.clone(),
                        name: name.clone(),
                        desc: desc.clone(),
                        is_static: true,
                    },
                    element,
                    0,
                )
            })
            .collect();
        value.kind = ExprKind::ArrayInit {
            elem: array.clone(),
            values,
        };
        value.ty = ty;
    }
}

fn is_values_helper_call(expr: &Expr, class: &ClassFile) -> bool {
    matches!(
        &expr.kind,
        ExprKind::Invoke {
            kind: InvokeKind::Static,
            owner,
            name,
            desc,
            args,
        } if owner == &class.this_class
            && &**name == "$values"
            && desc.params.is_empty()
            && args.is_empty()
    )
}

/// Whether any statement (nested bodies included) still calls `owner.$values()`.
fn statements_call_values(stmt: &Stmt, owner: &ClassRef) -> bool {
    let mut found = false;
    crate::ir::walk::for_each_stmt(stmt, &mut |stmt| {
        if found {
            return;
        }
        crate::ir::walk::for_each_expr(stmt, &mut |expr| {
            if matches!(
                &expr.kind,
                ExprKind::Invoke { owner: target, name, kind, .. }
                    if target == owner
                        && &**name == "$values"
                        && !matches!(kind, InvokeKind::Dynamic { .. })
            ) {
                found = true;
            }
        });
    });
    found
}

fn collect_field_references(
    class: &ClassFile,
    bodies: &[Option<Body>],
) -> BTreeSet<(String, String)> {
    let mut refs = BTreeSet::new();
    for body in bodies.iter().flatten() {
        collect_field_refs_in(&body.root, class, &mut refs);
    }
    refs
}

fn collect_field_refs_in(stmt: &Stmt, class: &ClassFile, refs: &mut BTreeSet<(String, String)>) {
    match stmt {
        Stmt::LocalClass(_) => {}
        Stmt::Seq(stmts) => {
            for stmt in stmts {
                collect_field_refs_in(stmt, class, refs);
            }
        }
        Stmt::VarDecl { init, .. } => {
            if let Some(init) = init {
                collect_expr_field_refs(init, class, refs);
            }
        }
        Stmt::Assign { target, value, .. } => {
            if let LValue::Field {
                owner, name, desc, ..
            } = target
            {
                if owner == &class.this_class {
                    refs.insert((name.to_string(), desc.to_descriptor()));
                }
            }
            if let LValue::Array { array, index } = target {
                collect_expr_field_refs(array, class, refs);
                collect_expr_field_refs(index, class, refs);
            }
            collect_expr_field_refs(value, class, refs);
        }
        Stmt::CtorCall { args, .. } => {
            for arg in args {
                collect_expr_field_refs(arg, class, refs);
            }
        }
        Stmt::Expr(expr) => collect_expr_field_refs(expr, class, refs),
        Stmt::If { cond, then_, else_ } => {
            collect_expr_field_refs(cond, class, refs);
            collect_field_refs_in(then_, class, refs);
            if let Some(else_) = else_ {
                collect_field_refs_in(else_, class, refs);
            }
        }
        Stmt::Switch {
            selector,
            cases,
            default,
        } => {
            collect_expr_field_refs(selector, class, refs);
            for case in cases {
                for stmt in &case.body {
                    collect_field_refs_in(stmt, class, refs);
                }
            }
            if let Some(default) = default {
                collect_field_refs_in(default, class, refs);
            }
        }
        Stmt::While { cond, body } => {
            collect_expr_field_refs(cond, class, refs);
            collect_field_refs_in(body, class, refs);
        }
        Stmt::DoWhile { body, cond } => {
            collect_field_refs_in(body, class, refs);
            collect_expr_field_refs(cond, class, refs);
        }
        Stmt::For {
            init,
            cond,
            update,
            body,
        } => {
            for stmt in init {
                collect_field_refs_in(stmt, class, refs);
            }
            if let Some(cond) = cond {
                collect_expr_field_refs(cond, class, refs);
            }
            for stmt in update {
                collect_field_refs_in(stmt, class, refs);
            }
            collect_field_refs_in(body, class, refs);
        }
        Stmt::ForEach { iterable, body, .. } => {
            collect_expr_field_refs(iterable, class, refs);
            collect_field_refs_in(body, class, refs);
        }
        Stmt::Try {
            resources,
            body,
            catches,
            finally_,
        } => {
            for resource in resources {
                collect_expr_field_refs(&resource.init, class, refs);
            }
            collect_field_refs_in(body, class, refs);
            for clause in catches {
                collect_field_refs_in(&clause.body, class, refs);
            }
            if let Some(finally_) = finally_ {
                collect_field_refs_in(finally_, class, refs);
            }
        }
        Stmt::Labeled { body, .. } => collect_field_refs_in(body, class, refs),
        Stmt::Break(_) | Stmt::Continue(_) => {}
        Stmt::MonitorEnter(expr) | Stmt::MonitorExit(expr) => {
            collect_expr_field_refs(expr, class, refs);
        }
        Stmt::Synchronized { lock, body } => {
            collect_expr_field_refs(lock, class, refs);
            collect_field_refs_in(body, class, refs);
        }
        Stmt::Return(Some(expr)) => collect_expr_field_refs(expr, class, refs),
        Stmt::Throw(expr) => collect_expr_field_refs(expr, class, refs),
        Stmt::Assert { cond, detail } => {
            collect_expr_field_refs(cond, class, refs);
            if let Some(detail) = detail {
                collect_expr_field_refs(detail, class, refs);
            }
        }
        Stmt::Return(None) | Stmt::Empty => {}
    }
}

fn collect_expr_field_refs(expr: &Expr, class: &ClassFile, refs: &mut BTreeSet<(String, String)>) {
    match &expr.kind {
        ExprKind::NewAnon { .. } | ExprKind::Capture { .. } => {}
        ExprKind::FieldGet {
            target,
            owner,
            name,
            desc,
            ..
        } => {
            if owner == &class.this_class {
                refs.insert((name.to_string(), desc.to_descriptor()));
            }
            if let Some(target) = target {
                collect_expr_field_refs(target, class, refs);
            }
        }
        ExprKind::ArrayLoad { array, index } => {
            collect_expr_field_refs(array, class, refs);
            collect_expr_field_refs(index, class, refs);
        }
        ExprKind::Invoke { args, .. } => {
            for arg in args {
                collect_expr_field_refs(arg, class, refs);
            }
        }
        ExprKind::NewArray { dims, .. } => {
            for dim in dims {
                collect_expr_field_refs(dim, class, refs);
            }
        }
        ExprKind::ArrayInit { values, .. } => {
            for value in values {
                collect_expr_field_refs(value, class, refs);
            }
        }
        ExprKind::Cast { value, .. } => collect_expr_field_refs(value, class, refs),
        ExprKind::BinOp { lhs, rhs, .. } => {
            collect_expr_field_refs(lhs, class, refs);
            collect_expr_field_refs(rhs, class, refs);
        }
        ExprKind::UnOp { value, .. } => collect_expr_field_refs(value, class, refs),
        ExprKind::InstanceOf { value, .. } => collect_expr_field_refs(value, class, refs),
        ExprKind::Length(value) => collect_expr_field_refs(value, class, refs),
        ExprKind::Ternary { cond, then_, else_ } => {
            collect_expr_field_refs(cond, class, refs);
            collect_expr_field_refs(then_, class, refs);
            collect_expr_field_refs(else_, class, refs);
        }
        ExprKind::Lambda { captures, .. } => {
            for capture in captures {
                collect_expr_field_refs(capture, class, refs);
            }
        }
        ExprKind::MethodRef { receiver, .. } => {
            if let Some(receiver) = receiver {
                collect_expr_field_refs(receiver, class, refs);
            }
        }
        ExprKind::Const(_) | ExprKind::Local(_) | ExprKind::New(_) | ExprKind::OuterThis { .. } => {
        }
    }
}

fn static_init_expr(
    field: &FieldInfo,
    class: &ClassFile,
    writes: &BTreeSet<(String, String)>,
    drop_block: bool,
    diags: &mut Vec<DiagError>,
) -> Result<Option<FieldInit>, DiagError> {
    if !field.flags.contains(AccessFlags::STATIC) {
        // Instance `ConstantValue` has no JVM meaning; instance initializers
        // are recovered by `inits` from constructor stores (ADR 0012).
        return Ok(None);
    }
    let written = writes.contains(&field_key(class, &field.name, &field.desc));
    if let Some(constant) = &field.constant {
        // A dropped block keeps the `ConstantValue`: the store it would have
        // diverged from is gone, so nothing is left to diverge from.
        if written && !drop_block {
            // Hand-written class files only: javac never emits both.
            diags.push(DiagError::new(
                Stage::Emit,
                DiagCode::SugarDiverged,
                format!(
                    "static field {} has both ConstantValue and a <clinit> assignment; keeping the assignment",
                    field.name
                ),
            ));
            return Ok(None);
        }
        let mut types = TypeTable::default();
        let ty = types.add_resolved(field.desc.clone());
        let constant = coerce_field_constant(&field.desc, constant);
        let expr = if constant.java_literal().is_some() {
            Expr::new(ExprKind::Const(constant), ty, 0)
        } else {
            diags.push(DiagError::new(
                Stage::Emit,
                DiagCode::Unrepresentable,
                format!("field {} has an unrepresentable constant", field.name),
            ));
            Expr::new(ExprKind::Const(Constant::Null), ty, 0)
        };
        return Ok(Some(FieldInit {
            expr,
            types: Arc::new(types),
        }));
    }
    if drop_block {
        // The drop pass defaults every blank final once the field table exists
        // (`default_blank_static_finals`), so nothing is written and no
        // per-field diagnostic is raised here: one root cause, one code.
        return Ok(None);
    }
    if field.flags.contains(AccessFlags::FINAL) && !written {
        // A static final with neither ConstantValue nor a <clinit> store is
        // not legal source on its own; the JVM default keeps it compilable.
        diags.push(DiagError::new(
            Stage::Emit,
            DiagCode::Unrepresentable,
            format!(
                "static final field {} has no ConstantValue and no static initializer assignment",
                field.name
            ),
        ));
        return Ok(Some(zero_init(&field.desc)));
    }
    Ok(None)
}

/// A declaration initializer holding the JVM default of `desc`.
fn zero_init(desc: &TypeRef) -> FieldInit {
    let mut types = TypeTable::default();
    let ty = types.add_resolved(desc.clone());
    FieldInit {
        expr: Expr::new(ExprKind::Const(zero_value(desc)), ty, 0),
        types: Arc::new(types),
    }
}

/// ADR 0029 §3: give every blank `static final` the JVM default. Used after a
/// static initializer is dropped, so no assignment point is left. Returns how
/// many declarations changed (message only; the code is the contract).
fn default_blank_static_finals(fields: &mut [FieldDecl]) -> usize {
    let mut defaulted = 0;
    for field in fields {
        if field
            .info
            .flags
            .contains(AccessFlags::STATIC | AccessFlags::FINAL)
            && field.init.is_none()
        {
            field.init = Some(zero_init(&field.info.desc));
            defaulted += 1;
        }
    }
    defaulted
}

/// Class-file `ConstantValue` attributes store booleans as integers. Render
/// them as Java booleans so the field initializer is assignable.
fn coerce_field_constant(desc: &TypeRef, constant: &Constant) -> Constant {
    match (desc, constant) {
        (TypeRef::Primitive(Primitive::Boolean), Constant::Int(value)) => {
            Constant::Boolean(*value != 0)
        }
        _ => constant.clone(),
    }
}

fn field_key(class: &ClassFile, name: &str, desc: &TypeRef) -> (String, String) {
    (
        format!("{}::{name}", class.this_class.as_str()),
        desc.to_descriptor(),
    )
}

/// Static field stores in `<clinit>`, keyed like `field_key`.
///
/// The fact lives in the bytecode: every `putstatic` whose owner is this class
/// marks its field as written, no matter how deep the store sits in a `try`, a
/// loop, a `switch` or a conditional. An IR-B walker was a second, incomplete
/// model of the same fact, and was blind exactly when the body was a placeholder
/// — the case that must still keep a blank `final` blank (ADR 0029 §2).
fn collect_static_writes(class: &ClassFile) -> BTreeSet<(String, String)> {
    let mut writes = BTreeSet::new();
    for method in &class.methods {
        if &*method.name != "<clinit>" {
            continue;
        }
        let Some(code) = &method.code else {
            continue;
        };
        for instruction in &code.instrs {
            let Instr::FieldPut {
                owner,
                name,
                desc,
                is_static: true,
            } = &instruction.op
            else {
                continue;
            };
            if owner == &class.this_class {
                writes.insert(field_key(class, name, desc));
            }
        }
    }
    writes
}

/// A kept accessor constructor's body: it delegates to the real constructor,
/// skipping the omitted enclosing-instance parameter and the marker
/// (ADR 0015 §7).
fn accessor_ctor_body(desc: &MethodDescriptor, elided_params: u8) -> Body {
    let mut types = TypeTable::default();
    let mut vars = VarTable::default();
    // A constructor is an instance method: slot 0 is `this`.
    let mut slot = 1u16;
    let mut params = Vec::new();
    for (index, param) in desc.params.iter().enumerate() {
        let ty = types.add_resolved(param.clone());
        let local = LocalId { slot, version: 0 };
        vars.insert(crate::ir::table::VarInfo {
            local,
            name: Some(Arc::from(format!("p{index}").as_str())),
            ty,
            decl_bci: None,
            range: None,
            is_param: true,
            is_this: false,
            synthetic: false,
        });
        params.push((local, ty));
        slot = slot.saturating_add(param.slot_width());
    }
    let skip = usize::from(elided_params);
    let args = params
        .iter()
        .skip(skip)
        .take(params.len().saturating_sub(skip + 1))
        .map(|(local, ty)| Expr::new(ExprKind::Local(*local), *ty, 0))
        .collect();
    Body {
        root: Stmt::Seq(vec![
            Stmt::CtorCall {
                target: CtorTarget::This,
                args,
            },
            Stmt::Return(None),
        ]),
        types,
        vars,
    }
}

/// One synthetic accessor's `$access$NNN` body, written straight from its
/// shape (ADR 0022 §4): a single member access plus the value it returns.
fn accessor_helper_body(shape: &crate::model::AccessorShape, desc: &MethodDescriptor) -> Body {
    let mut types = TypeTable::default();
    let mut vars = VarTable::default();
    let mut slot = 0u16;
    let mut slots = Vec::new();
    for (index, param) in desc.params.iter().enumerate() {
        let ty = types.add_resolved(param.clone());
        vars.insert(crate::ir::table::VarInfo {
            local: LocalId { slot, version: 0 },
            name: Some(Arc::from(format!("p{index}").as_str())),
            ty,
            decl_bci: None,
            range: None,
            is_param: true,
            is_this: false,
            synthetic: false,
        });
        slots.push(crate::ir::value::LocalId { slot, version: 0 });
        slot = slot.saturating_add(param.slot_width());
    }
    let param_types: Vec<crate::ir::table::TypeVarId> = slots
        .iter()
        .map(|id| {
            vars.get(*id)
                .map(|info| info.ty)
                .unwrap_or(crate::ir::table::TypeVarId(0))
        })
        .collect();
    let local = |index: u16| -> Expr {
        let position = usize::from(index);
        let id = slots.get(position).copied().unwrap_or(slots[0]);
        let ty = param_types
            .get(position)
            .copied()
            .unwrap_or(crate::ir::table::TypeVarId(0));
        Expr::new(ExprKind::Local(id), ty, 0)
    };
    let ret_ty = types.add_resolved(desc.ret.clone());
    let value_ty = types.add_resolved(desc.ret.clone());
    let root = match shape {
        crate::model::AccessorShape::FieldGet {
            owner,
            name,
            desc: field,
            is_static,
            args,
        } => Stmt::Return(Some(Expr::new(
            ExprKind::FieldGet {
                target: (!*is_static).then(|| Box::new(local(args[0]))),
                owner: owner.clone(),
                name: name.clone(),
                desc: field.clone(),
                is_static: *is_static,
            },
            value_ty,
            0,
        ))),
        crate::model::AccessorShape::FieldPut {
            owner,
            name,
            desc: field,
            is_static,
            args,
        } => {
            let (receiver, value) = if *is_static {
                (None, local(args[0]))
            } else {
                (Some(local(args[0])), local(args[1]))
            };
            Stmt::Seq(vec![
                Stmt::Assign {
                    target: LValue::Field {
                        target: receiver,
                        owner: owner.clone(),
                        name: name.clone(),
                        desc: field.clone(),
                        is_static: *is_static,
                    },
                    op: None,
                    value: value.clone(),
                },
                Stmt::Return(Some(value)),
            ])
        }
        crate::model::AccessorShape::Invoke {
            kind,
            owner,
            name,
            desc: invoked,
            args,
        } => {
            let call = Expr::new(
                ExprKind::Invoke {
                    kind: kind.clone(),
                    owner: owner.clone(),
                    name: name.clone(),
                    desc: invoked.clone(),
                    args: args.iter().copied().map(local).collect(),
                },
                ret_ty,
                0,
            );
            if invoked.ret.is_void() {
                Stmt::Seq(vec![Stmt::Expr(call), Stmt::Return(None)])
            } else {
                Stmt::Return(Some(call))
            }
        }
    };
    Body { root, types, vars }
}

/// ADR 0033 §2: the file name is the root's binary simple name, the same name
/// the root declares itself under. Truncating at the first `$` would rename the
/// class and could collide with a real `Outer` output path (ADR 0019 §6).
pub(crate) fn file_name(unit: &Unit) -> String {
    format!("{}.java", unit.root.name.binary_simple_name())
}

pub(crate) fn emit(unit: &Unit, ctx: &dyn Ctx) -> Result<EmitOutput, DiagError> {
    render::render(unit, ctx)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::ir::body::{Body, Expr, ExprKind, LValue, Stmt};
    use crate::ir::table::{TypeTable, VarInfo, VarTable};
    use crate::ir::unit::FieldInit;
    use crate::model::{
        ClassRef, CodeView, Constant, FieldInfo, Instruction, MethodDescriptor, NestPlan,
        SignatureRef, TypeRef,
    };

    fn int_field(flags: AccessFlags, name: &str, constant: Option<Constant>) -> Arc<FieldInfo> {
        Arc::new(FieldInfo {
            flags,
            name: Arc::from(name),
            desc: TypeRef::int(),
            signature: None,
            constant,
        })
    }

    fn method(name: &str, desc: &str, flags: AccessFlags) -> Arc<MethodInfo> {
        Arc::new(MethodInfo {
            flags,
            name: Arc::from(name),
            desc: MethodDescriptor::parse(desc).expect("test descriptor"),
            signature: None,
            exceptions: Vec::new(),
            code: None,
        })
    }

    fn sample_class(fields: Vec<Arc<FieldInfo>>, methods: Vec<Arc<MethodInfo>>) -> ClassFile {
        ClassFile {
            major: 52,
            access: AccessFlags::PUBLIC,
            signature: None,
            this_class: ClassRef::new("demo/T"),
            super_class: Some(ClassRef::new("java/lang/Object")),
            interfaces: Vec::new(),
            fields,
            methods,
            inner_classes: Vec::new(),
            enclosing: None,
            source_file: None,
        }
    }

    fn putstatic_body(name: &str, value: i32) -> Body {
        let mut types = TypeTable::default();
        let int = types.add_resolved(TypeRef::int());
        Body {
            root: Stmt::Seq(vec![
                Stmt::Assign {
                    op: None,
                    target: LValue::Field {
                        target: None,
                        owner: ClassRef::new("demo/T"),
                        name: Arc::from(name),
                        desc: TypeRef::int(),
                        is_static: true,
                    },
                    value: Expr::new(ExprKind::Const(Constant::Int(value)), int, 0),
                },
                Stmt::Return(None),
            ]),
            types,
            vars: VarTable::default(),
        }
    }

    /// A `<clinit>` whose bytecode carries one `putstatic` per `(name, desc)`.
    /// The write test is an address test on the classfile, so the unit tests
    /// must express the store the way javac does (ADR 0029 §2).
    fn clinit_with_writes(writes: &[(&str, TypeRef)]) -> Arc<MethodInfo> {
        clinit_with_writes_to("demo/T", writes)
    }

    fn clinit_with_writes_to(owner: &str, writes: &[(&str, TypeRef)]) -> Arc<MethodInfo> {
        let instrs = writes
            .iter()
            .enumerate()
            .map(|(index, (name, desc))| Instruction {
                pc: u32::try_from(index).expect("test pc"),
                len: 3,
                op: Instr::FieldPut {
                    owner: ClassRef::new(owner),
                    name: Arc::from(*name),
                    desc: desc.clone(),
                    is_static: true,
                },
            })
            .collect();
        Arc::new(MethodInfo {
            flags: AccessFlags::STATIC,
            name: Arc::from("<clinit>"),
            desc: MethodDescriptor::parse("()V").expect("test descriptor"),
            signature: None,
            exceptions: Vec::new(),
            code: Some(CodeView {
                max_stack: 1,
                max_locals: 0,
                code_len: 3,
                instrs,
                handlers: Vec::new(),
                lvt: Vec::new(),
                lvtt: Vec::new(),
                frames: Vec::new(),
            }),
        })
    }

    /// The same store as [`putstatic_body`], but nested in a `try`: the IR-B
    /// walker that `prepare` used to run never entered `Stmt::Try`, so a field
    /// written here looked unwritten (ADR 0029 §2).
    fn try_putstatic_body(name: &str, value: i32) -> Body {
        let mut types = TypeTable::default();
        let int = types.add_resolved(TypeRef::int());
        let assign = Stmt::Assign {
            op: None,
            target: LValue::Field {
                target: None,
                owner: ClassRef::new("demo/T"),
                name: Arc::from(name),
                desc: TypeRef::int(),
                is_static: true,
            },
            value: Expr::new(ExprKind::Const(Constant::Int(value)), int, 0),
        };
        Body {
            root: Stmt::Seq(vec![
                Stmt::Try {
                    resources: Vec::new(),
                    body: Box::new(assign),
                    catches: Vec::new(),
                    finally_: Some(Box::new(Stmt::Empty)),
                },
                Stmt::Return(None),
            ]),
            types,
            vars: VarTable::default(),
        }
    }

    fn constant_int(init: &Option<FieldInit>) -> Option<i32> {
        match init {
            Some(FieldInit { expr, .. }) => match &expr.kind {
                ExprKind::Const(Constant::Int(value)) => Some(*value),
                _ => None,
            },
            None => None,
        }
    }

    /// ADR 0033 §1: only the whole binary simple name being an illegal Java
    /// identifier is a rejection. A `$` name is legal (and so is `A$B`); a `-`
    /// name is not, and the class fails rather than getting an invented name.
    #[test]
    fn only_an_unspellable_binary_simple_name_fails_the_class() {
        let mut class = sample_class(Vec::new(), Vec::new());
        class.this_class = ClassRef::new("demo/Foo-Bar");
        let error = match prepare(
            &class,
            &NestPlan::default(),
            &SyntheticPlan::new(),
            &[],
            &BTreeMap::new(),
        ) {
            Err(error) => error,
            Ok(_) => panic!("no source spelling exists, so the class must fail"),
        };
        assert_eq!(error.code, DiagCode::EmitFailed);

        let mut spellable = sample_class(Vec::new(), Vec::new());
        spellable.this_class = ClassRef::new("demo/A$B");
        let prepared = prepare(
            &spellable,
            &NestPlan::default(),
            &SyntheticPlan::new(),
            &[],
            &BTreeMap::new(),
        )
        .expect("A$B is a legal identifier");
        assert_eq!(prepared.unit.root.name.as_str(), "demo/A$B");
    }

    /// ADR 0022 §7.3: a retained body that still references a member the plan
    /// dropped becomes a method-level `Unrepresentable`, never a dangling call.
    /// The reference closure is the only place that decides this.
    #[test]
    fn a_body_referencing_a_dropped_accessor_is_a_placeholder() {
        let class = sample_class(
            Vec::new(),
            vec![
                method("call", "()I", AccessFlags::PUBLIC),
                method(
                    "access$000",
                    "()I",
                    AccessFlags::STATIC | AccessFlags::SYNTHETIC,
                ),
            ],
        );
        let mut types = TypeTable::default();
        let int = types.add_resolved(TypeRef::int());
        let body = Body {
            root: Stmt::Seq(vec![Stmt::Return(Some(Expr::new(
                ExprKind::Invoke {
                    kind: InvokeKind::Static,
                    owner: ClassRef::new("demo/T"),
                    name: Arc::from("access$000"),
                    desc: MethodDescriptor::parse("()I").expect("descriptor"),
                    args: Vec::new(),
                },
                int,
                0,
            )))]),
            types,
            vars: VarTable::default(),
        };
        let bodies = vec![Some(body), None];
        let prepared = prepare(
            &class,
            &NestPlan::default(),
            &SyntheticPlan::new(),
            &bodies,
            &BTreeMap::new(),
        )
        .expect("prepare");
        let refused = prepared
            .rejected
            .get(&class.this_class)
            .expect("the refusal is attributed to the class");
        assert_eq!(refused.len(), 1, "one method is refused");
        assert_eq!(refused[0].0, 0);
        assert_eq!(refused[0].1.code, DiagCode::Unrepresentable);
        let call = prepared
            .unit
            .root
            .methods
            .iter()
            .find(|method| &*method.info.name == "call")
            .expect("call is declared");
        assert_eq!(call.stub, Some(DiagCode::Unrepresentable));
        assert!(call.body.is_none(), "the dangling body is gone");
        assert!(
            !prepared
                .unit
                .root
                .methods
                .iter()
                .any(|method| &*method.info.name == "access$000"),
            "the dropped accessor is never declared"
        );
    }

    /// A constructor body with `super(1)` first and a call to the dropped
    /// accessor after it. The single parameter is named so the signature
    /// renders.
    fn constructor_body_calling_dropped_accessor(head: bool) -> Body {
        let mut types = TypeTable::default();
        let int = types.add_resolved(TypeRef::int());
        let mut vars = VarTable::default();
        vars.insert(VarInfo {
            local: LocalId {
                slot: 1,
                version: 0,
            },
            name: Some(Arc::from("x")),
            ty: int,
            decl_bci: None,
            range: None,
            is_param: true,
            is_this: false,
            synthetic: false,
        });
        let mut stmts = Vec::new();
        if head {
            stmts.push(Stmt::CtorCall {
                target: CtorTarget::Super,
                args: vec![Expr::new(ExprKind::Const(Constant::Int(1)), int, 0)],
            });
        }
        stmts.push(Stmt::Expr(Expr::new(
            ExprKind::Invoke {
                kind: InvokeKind::Static,
                owner: ClassRef::new("demo/T"),
                name: Arc::from("access$000"),
                desc: MethodDescriptor::parse("()I").expect("descriptor"),
                args: Vec::new(),
            },
            int,
            0,
        )));
        stmts.push(Stmt::Return(None));
        Body {
            root: Stmt::Seq(stmts),
            types,
            vars,
        }
    }

    fn class_with_super(super_: Option<&str>) -> ClassFile {
        let mut class = sample_class(
            Vec::new(),
            vec![
                method("<init>", "(I)V", AccessFlags::PUBLIC),
                method(
                    "access$000",
                    "()I",
                    AccessFlags::STATIC | AccessFlags::SYNTHETIC,
                ),
            ],
        );
        class.super_class = super_.map(ClassRef::new);
        class
    }

    /// ADR 0012 §6: a constructor refused by the reference closure keeps its
    /// `CtorCall`, so the placeholder still invokes the base constructor. A
    /// headless placeholder cannot be applied to a base without a no-arg
    /// constructor (#65).
    #[test]
    fn a_refused_constructor_keeps_its_head() {
        let class = class_with_super(Some("demo/Base"));
        let bodies = vec![Some(constructor_body_calling_dropped_accessor(true)), None];
        let prepared = prepare(
            &class,
            &NestPlan::default(),
            &SyntheticPlan::new(),
            &bodies,
            &BTreeMap::new(),
        )
        .expect("prepare");
        let refused = prepared
            .rejected
            .get(&class.this_class)
            .expect("the refusal is attributed to the class");
        assert_eq!(refused.len(), 1, "one method is refused");
        assert_eq!(refused[0].0, 0);
        assert_eq!(refused[0].1.code, DiagCode::Unrepresentable);

        let ctor = &prepared.unit.root.methods[0];
        assert_eq!(ctor.stub, Some(DiagCode::Unrepresentable));
        let body = ctor
            .body
            .as_ref()
            .expect("the placeholder body keeps the head");
        let Stmt::Seq(stmts) = &body.root else {
            panic!("the placeholder body is a statement sequence");
        };
        assert_eq!(stmts.len(), 1, "only the head survives: {stmts:?}");
        assert!(
            matches!(
                &stmts[0],
                Stmt::CtorCall { target: CtorTarget::Super, args } if args.len() == 1
            ),
            "the head is `super(1)`: {stmts:?}"
        );

        let output = emit(&prepared.unit, &class).expect("emit");
        assert!(
            output.source.contains("super(1);"),
            "the placeholder calls the base constructor:\n{}",
            output.source
        );
        assert!(
            output
                .source
                .contains("throw new UnsupportedOperationException(\"kurisu: Unrepresentable\");"),
            "the placeholder throws:\n{}",
            output.source
        );
        assert!(
            !output.source.contains("access$000"),
            "the dropped accessor is gone:\n{}",
            output.source
        );
    }

    /// A constructor with no head cannot become a method-level placeholder: the
    /// class has no constructor invocation to print (ADR 0012 §6).
    #[test]
    fn a_refused_constructor_without_a_head_fails_the_class() {
        let class = class_with_super(Some("demo/Base"));
        let bodies = vec![Some(constructor_body_calling_dropped_accessor(false)), None];
        let error = match prepare(
            &class,
            &NestPlan::default(),
            &SyntheticPlan::new(),
            &bodies,
            &BTreeMap::new(),
        ) {
            Ok(_) => panic!("a constructor without a head cannot be written"),
            Err(error) => error,
        };
        assert_eq!(error.code, DiagCode::CtorUnrepresentable);
    }

    /// `java/lang/Object` has no superclass, so its constructor may have no
    /// head: the refused body becomes the bare-`throw` placeholder.
    #[test]
    fn a_refused_object_constructor_needs_no_head() {
        let class = class_with_super(None);
        let bodies = vec![Some(constructor_body_calling_dropped_accessor(false)), None];
        let prepared = prepare(
            &class,
            &NestPlan::default(),
            &SyntheticPlan::new(),
            &bodies,
            &BTreeMap::new(),
        )
        .expect("prepare");
        let ctor = &prepared.unit.root.methods[0];
        assert_eq!(ctor.stub, Some(DiagCode::Unrepresentable));
        assert!(ctor.body.is_none(), "the headless body is replaced");
    }

    /// ADR 0012 §6: a constructor head that cannot be printed is a class-level
    /// `CtorUnrepresentable`, never a bare `throw` where `super(...)` was.
    #[test]
    fn an_unprintable_constructor_head_fails_the_class() {
        let class = class_with_super(Some("demo/Base"));
        let bodies = vec![Some(constructor_body_calling_dropped_accessor(true)), None];
        // `prepare` refuses the body and keeps the head; corrupt that head into
        // a local the body never names, so render cannot print it.
        let mut unit = prepare(
            &class,
            &NestPlan::default(),
            &SyntheticPlan::new(),
            &bodies,
            &BTreeMap::new(),
        )
        .expect("prepare")
        .unit;
        let ctor = &mut unit.root.methods[0];
        assert_eq!(ctor.stub, Some(DiagCode::Unrepresentable));
        if let Some(body) = ctor.body.as_mut() {
            let ty = body.types.add_resolved(TypeRef::int());
            body.root = Stmt::Seq(vec![Stmt::CtorCall {
                target: CtorTarget::Super,
                args: vec![Expr::new(
                    ExprKind::Local(LocalId {
                        slot: 9,
                        version: 0,
                    }),
                    ty,
                    0,
                )],
            }]);
        }
        let error = match emit(&unit, &class) {
            Ok(_) => panic!("an unprintable head cannot become a placeholder"),
            Err(error) => error,
        };
        assert_eq!(error.code, DiagCode::CtorUnrepresentable);
    }

    /// B4 + ADR 0029 §3: the reference closure also walks the lifted
    /// `<clinit>`. A dangling reference there can no longer fail the class:
    /// the block is dropped, the blank finals get the JVM default and one
    /// degraded diagnostic names the reason.
    #[test]
    fn a_static_initializer_referencing_a_dropped_accessor_is_dropped() {
        let class = sample_class(
            Vec::new(),
            vec![
                method("<clinit>", "()V", AccessFlags::STATIC),
                method(
                    "access$000",
                    "()I",
                    AccessFlags::STATIC | AccessFlags::SYNTHETIC,
                ),
            ],
        );
        let mut types = TypeTable::default();
        let int = types.add_resolved(TypeRef::int());
        let static_init = Body {
            root: Stmt::Seq(vec![Stmt::Expr(Expr::new(
                ExprKind::Invoke {
                    kind: InvokeKind::Static,
                    owner: ClassRef::new("demo/T"),
                    name: Arc::from("access$000"),
                    desc: MethodDescriptor::parse("()I").expect("descriptor"),
                    args: Vec::new(),
                },
                int,
                0,
            ))]),
            types,
            vars: VarTable::default(),
        };
        let bodies = vec![Some(static_init), None];
        let unit = prepare(
            &class,
            &NestPlan::default(),
            &SyntheticPlan::new(),
            &bodies,
            &BTreeMap::new(),
        )
        .expect("a dangling static initializer is degraded, not fatal")
        .unit;
        assert!(unit.root.static_init.is_none(), "the block is dropped");
        let dropped: Vec<&DiagError> = unit
            .diags
            .iter()
            .filter(|diag| diag.code == DiagCode::StaticInitDropped)
            .collect();
        assert_eq!(dropped.len(), 1, "one root cause, one diagnostic");
        assert_eq!(dropped[0].stage, Stage::Prepare);
        assert!(
            dropped[0].message.contains("static initializer"),
            "the message names the initializer: {}",
            dropped[0].message
        );
    }

    /// ADR 0029 §3: `<clinit>` with code but no printable body drops the block
    /// instead of failing the class. Every blank `static final` gets the JVM
    /// default on the declaration, a non-final static keeps no initializer, a
    /// `ConstantValue` is left alone, and one `StaticInitDropped` explains it.
    #[test]
    fn a_placeholder_static_initializer_drops_the_block_not_the_class() {
        let class = sample_class(
            vec![
                int_field(AccessFlags::STATIC | AccessFlags::FINAL, "COMPUTED", None),
                int_field(AccessFlags::STATIC, "flow", None),
                int_field(
                    AccessFlags::STATIC | AccessFlags::FINAL,
                    "MAX",
                    Some(Constant::Int(7)),
                ),
            ],
            vec![clinit_with_writes(&[
                ("COMPUTED", TypeRef::int()),
                ("MAX", TypeRef::int()),
            ])],
        );
        let bodies = vec![None];
        let unit = prepare(
            &class,
            &NestPlan::default(),
            &SyntheticPlan::new(),
            &bodies,
            &BTreeMap::new(),
        )
        .expect("a placeholder static initializer is degraded, not fatal")
        .unit;
        assert!(unit.root.static_init.is_none());
        assert_eq!(constant_int(&unit.root.fields[0].init), Some(0));
        assert!(unit.root.fields[1].init.is_none());
        assert_eq!(constant_int(&unit.root.fields[2].init), Some(7));
        let dropped: Vec<&DiagError> = unit
            .diags
            .iter()
            .filter(|diag| diag.code == DiagCode::StaticInitDropped)
            .collect();
        assert_eq!(dropped.len(), 1, "one root cause, one diagnostic");
        assert_eq!(dropped[0].stage, Stage::Prepare);
        assert_eq!(dropped[0].owner(), Some(&class.this_class));
        assert!(
            dropped[0].message.contains("default-initialized 1"),
            "the message counts the defaulted fields: {}",
            dropped[0].message
        );
        assert!(
            !unit
                .diags
                .iter()
                .any(|diag| diag.code == DiagCode::Unrepresentable),
            "the drop replaces the per-field fallback diagnostics"
        );
        assert!(
            !unit
                .diags
                .iter()
                .any(|diag| diag.code == DiagCode::SugarDiverged),
            "a dropped block cannot diverge from a ConstantValue"
        );
    }

    #[test]
    fn synthetic_accessor_constructor_is_dropped() {
        let class = sample_class(
            Vec::new(),
            vec![
                method("<init>", "()V", AccessFlags::PUBLIC),
                method("<init>", "(ILdemo/T$1;)V", AccessFlags::SYNTHETIC),
            ],
        );
        let unit = prepare(
            &class,
            &NestPlan::default(),
            &SyntheticPlan::new(),
            &[],
            &BTreeMap::new(),
        )
        .expect("prepare")
        .unit;
        let ctors: Vec<_> = unit
            .root
            .methods
            .iter()
            .filter(|method| &*method.info.name == "<init>")
            .collect();
        assert_eq!(ctors.len(), 1, "only the real constructor is kept");
        assert_eq!(ctors[0].info.desc.params.len(), 0);
    }

    #[test]
    fn static_constant_value_becomes_a_field_initializer() {
        let class = sample_class(
            vec![
                int_field(
                    AccessFlags::STATIC | AccessFlags::FINAL,
                    "MAX",
                    Some(Constant::Int(7)),
                ),
                int_field(AccessFlags::STATIC, "counter", None),
            ],
            Vec::new(),
        );
        let unit = prepare(
            &class,
            &NestPlan::default(),
            &SyntheticPlan::new(),
            &[],
            &BTreeMap::new(),
        )
        .expect("prepare")
        .unit;
        assert_eq!(constant_int(&unit.root.fields[0].init), Some(7));
        assert!(unit.root.fields[1].init.is_none());
        assert!(unit.diags.is_empty());
    }

    #[test]
    fn incompatible_signatures_fall_back_to_the_descriptor() {
        let field = Arc::new(FieldInfo {
            flags: AccessFlags::STATIC,
            name: Arc::from("BAD"),
            desc: TypeRef::int(),
            signature: Some(SignatureRef::new("Ljava/lang/String;")),
            constant: None,
        });
        let method = Arc::new(MethodInfo {
            flags: AccessFlags::PUBLIC | AccessFlags::ABSTRACT,
            name: Arc::from("m"),
            desc: MethodDescriptor::parse("()V").expect("descriptor"),
            signature: Some(SignatureRef::new("(Ljava/lang/String;)V")),
            exceptions: Vec::new(),
            code: None,
        });
        let class = sample_class(vec![field], vec![method]);
        let unit = prepare(
            &class,
            &NestPlan::default(),
            &SyntheticPlan::new(),
            &[],
            &BTreeMap::new(),
        )
        .expect("prepare")
        .unit;
        let output = emit(&unit, &class).expect("emit");
        assert!(output.source.contains("static int BAD;"));
        assert!(output.source.contains("public abstract void m();"));
        assert!(output
            .diags
            .iter()
            .any(|diag| diag.code == DiagCode::Unrepresentable && diag.stage == Stage::Emit));
    }

    #[test]
    fn unrepresentable_static_constant_falls_back_to_null() {
        let field = Arc::new(FieldInfo {
            flags: AccessFlags::STATIC | AccessFlags::FINAL,
            name: Arc::from("BAD"),
            desc: TypeRef::Class(ClassRef::new("java/lang/String")),
            signature: None,
            constant: Some(Constant::StringRaw(Arc::from(
                vec![0x80u8].into_boxed_slice(),
            ))),
        });
        let class = sample_class(vec![field], Vec::new());
        let unit = prepare(
            &class,
            &NestPlan::default(),
            &SyntheticPlan::new(),
            &[],
            &BTreeMap::new(),
        )
        .expect("prepare")
        .unit;
        match &unit.root.fields[0].init {
            Some(FieldInit { expr, .. }) => {
                assert!(matches!(expr.kind, ExprKind::Const(Constant::Null)))
            }
            None => panic!("expected a null fallback initializer"),
        }
        assert!(unit
            .diags
            .iter()
            .any(|diag| diag.code == DiagCode::Unrepresentable));
    }

    #[test]
    fn instance_constant_value_is_ignored() {
        let class = sample_class(
            vec![int_field(
                AccessFlags::PRIVATE | AccessFlags::FINAL,
                "value",
                Some(Constant::Int(5)),
            )],
            Vec::new(),
        );
        let unit = prepare(
            &class,
            &NestPlan::default(),
            &SyntheticPlan::new(),
            &[],
            &BTreeMap::new(),
        )
        .expect("prepare")
        .unit;
        assert!(unit.root.fields[0].init.is_none());
    }

    #[test]
    fn clinit_becomes_static_init_and_keeps_assignments() {
        let class = sample_class(
            vec![
                int_field(
                    AccessFlags::STATIC | AccessFlags::FINAL,
                    "MAX",
                    Some(Constant::Int(7)),
                ),
                int_field(AccessFlags::STATIC, "flow", None),
            ],
            vec![
                method("<clinit>", "()V", AccessFlags::STATIC),
                method("main", "()V", AccessFlags::PUBLIC | AccessFlags::STATIC),
            ],
        );
        let bodies = vec![Some(putstatic_body("flow", 3)), None];
        let unit = prepare(
            &class,
            &NestPlan::default(),
            &SyntheticPlan::new(),
            &bodies,
            &BTreeMap::new(),
        )
        .expect("prepare")
        .unit;
        assert!(unit.root.static_init.is_some());
        assert!(unit
            .root
            .methods
            .iter()
            .all(|method| &*method.info.name != "<clinit>"));
        assert_eq!(constant_int(&unit.root.fields[0].init), Some(7));
        assert!(unit.root.fields[1].init.is_none());
    }

    #[test]
    fn static_final_without_constant_or_assignment_is_zero_filled() {
        let class = sample_class(
            vec![int_field(
                AccessFlags::STATIC | AccessFlags::FINAL,
                "MISSING",
                None,
            )],
            Vec::new(),
        );
        // The IR body still claims the store; only the classfile decides.
        let bodies = vec![Some(putstatic_body("MISSING", 3))];
        let unit = prepare(
            &class,
            &NestPlan::default(),
            &SyntheticPlan::new(),
            &bodies,
            &BTreeMap::new(),
        )
        .expect("prepare")
        .unit;
        assert_eq!(constant_int(&unit.root.fields[0].init), Some(0));
        assert!(unit
            .diags
            .iter()
            .any(|diag| diag.code == DiagCode::Unrepresentable));
    }

    #[test]
    fn static_boolean_constant_value_renders_as_a_boolean() {
        let field = Arc::new(FieldInfo {
            flags: AccessFlags::STATIC | AccessFlags::FINAL,
            name: Arc::from("ENABLED"),
            desc: TypeRef::boolean(),
            signature: None,
            constant: Some(Constant::Int(1)),
        });
        let class = sample_class(vec![field], Vec::new());
        let unit = prepare(
            &class,
            &NestPlan::default(),
            &SyntheticPlan::new(),
            &[],
            &BTreeMap::new(),
        )
        .expect("prepare")
        .unit;
        match &unit.root.fields[0].init {
            Some(FieldInit { expr, .. }) => {
                assert!(matches!(
                    expr.kind,
                    ExprKind::Const(Constant::Boolean(true))
                ))
            }
            None => panic!("expected a boolean initializer"),
        }
    }

    #[test]
    fn static_final_assigned_in_clinit_keeps_the_static_block() {
        let class = sample_class(
            vec![int_field(
                AccessFlags::STATIC | AccessFlags::FINAL,
                "COMPUTED",
                None,
            )],
            vec![clinit_with_writes(&[("COMPUTED", TypeRef::int())])],
        );
        let bodies = vec![Some(putstatic_body("COMPUTED", 3))];
        let unit = prepare(
            &class,
            &NestPlan::default(),
            &SyntheticPlan::new(),
            &bodies,
            &BTreeMap::new(),
        )
        .expect("prepare")
        .unit;
        assert!(unit.root.fields[0].init.is_none());
        assert!(unit.root.static_init.is_some());
        assert!(unit.diags.is_empty());
    }

    #[test]
    fn static_constant_value_plus_clinit_write_records_sugar_diverged() {
        let class = sample_class(
            vec![int_field(
                AccessFlags::STATIC | AccessFlags::FINAL,
                "X",
                Some(Constant::Int(7)),
            )],
            vec![clinit_with_writes(&[("X", TypeRef::int())])],
        );
        let bodies = vec![Some(putstatic_body("X", 3))];
        let unit = prepare(
            &class,
            &NestPlan::default(),
            &SyntheticPlan::new(),
            &bodies,
            &BTreeMap::new(),
        )
        .expect("prepare")
        .unit;
        assert!(unit.root.fields[0].init.is_none());
        assert!(unit.root.static_init.is_some());
        assert!(unit
            .diags
            .iter()
            .any(|diag| diag.code == DiagCode::SugarDiverged));
    }

    /// ADR 0029 §2: the write test reads `<clinit>`'s bytecode, not the IR-B
    /// body. A store the old walker could not see still keeps the declaration
    /// blank and the assignment in `static {}`.
    #[test]
    fn a_store_inside_a_try_still_blanks_the_declaration() {
        let class = sample_class(
            vec![int_field(
                AccessFlags::STATIC | AccessFlags::FINAL,
                "COMPUTED",
                None,
            )],
            vec![clinit_with_writes(&[("COMPUTED", TypeRef::int())])],
        );
        let bodies = vec![Some(try_putstatic_body("COMPUTED", 3))];
        let unit = prepare(
            &class,
            &NestPlan::default(),
            &SyntheticPlan::new(),
            &bodies,
            &BTreeMap::new(),
        )
        .expect("prepare")
        .unit;
        assert!(unit.root.fields[0].init.is_none());
        assert!(unit.root.static_init.is_some());
        assert!(unit.diags.is_empty());
    }

    /// The address part of the predicate: a `putstatic` whose owner is another
    /// class says nothing about this class's field, so the truly unwritten
    /// blank final keeps its zero-value fallback and its diagnostic.
    #[test]
    fn a_store_to_another_class_does_not_blank_the_declaration() {
        let class = sample_class(
            vec![int_field(
                AccessFlags::STATIC | AccessFlags::FINAL,
                "MISSING",
                None,
            )],
            vec![clinit_with_writes_to(
                "demo/Other",
                &[("MISSING", TypeRef::int())],
            )],
        );
        // The IR body still claims the store; only the classfile decides.
        let bodies = vec![Some(putstatic_body("MISSING", 3))];
        let unit = prepare(
            &class,
            &NestPlan::default(),
            &SyntheticPlan::new(),
            &bodies,
            &BTreeMap::new(),
        )
        .expect("prepare")
        .unit;
        assert_eq!(constant_int(&unit.root.fields[0].init), Some(0));
        assert!(unit
            .diags
            .iter()
            .any(|diag| diag.code == DiagCode::Unrepresentable));
    }
}
