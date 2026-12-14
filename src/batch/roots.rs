//! Root selection: which classfile owns a `.java` file and which member
//! classes fold into it (spec §5.3, ADR 0015 §1, ADR 0022 §1).
//!
//! Top-level and member classes own a file; local and anonymous classes are
//! attached to the output unit of their top-level ancestor and decided by
//! `local_class` (inline or standalone). A local class whose host is absent is
//! a `LocalClassUnhosted` failure, not an empty unit.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::batch::write::order_key;
use crate::classfile;
use crate::classpool::shapes::is_switch_map_holder;
use crate::diag::{DiagCode, DiagError, Stage};
use crate::enum_body;
use crate::input::{sniff::invalid, CandidateState, InputDiag, InputUnit};
use crate::model::{
    self, AccessFlags, BootstrapArg, ClassFile, ClassRef, ImplMethod, Instr, InvokeKind, MethodInfo,
};

/// What a classfile's own shape makes of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Shape {
    /// `$SwitchMap$…` holder (ADR 0022 §1): indexed, never a candidate, never
    /// an output root, never counted in any summary column.
    Holder,
    /// Enum constant body: the `{ ... }` of one enum constant (ADR 0021 §4).
    /// Never a candidate of the local/anonymous ladder.
    EnumBody(ClassRef),
    /// Local or anonymous class; `local_class` decides inline vs standalone.
    Deferred,
    /// Member class; `chain` is outermost-first and ends with the class.
    Member(Vec<ClassRef>),
    TopLevel,
}

/// One `.java` file to produce.
pub(crate) struct PlannedUnit {
    pub(crate) root: ClassRef,
    /// Member classes folded into the root's `inner`, in fold order
    /// (internal-name byte order).
    pub(crate) members: Vec<ClassRef>,
    /// Enum constant bodies claimed by an enum of this unit (ADR 0021 §4);
    /// their source goes into the host's constant list.
    pub(crate) enum_bodies: Vec<ClassRef>,
    /// Local/anonymous classes owned by this output unit; `local_class`
    /// decides inline or standalone (ADR 0015 §1).
    pub(crate) locals: Vec<ClassRef>,
    /// Member classes whose immediate host is a local/anonymous class:
    /// `(class, local host)`.
    pub(crate) deferred_members: Vec<(ClassRef, ClassRef)>,
    /// Output file relative to the output root, `/` separated.
    pub(crate) file: String,
}

pub(crate) struct BatchPlan {
    /// Output units in processing and write order: output-root internal-name
    /// byte order (ADR 0024 §5).
    pub(crate) units: Vec<PlannedUnit>,
    /// Candidates whose host chain is not in the unit; the value is the first
    /// missing host.
    pub(crate) missing_host: BTreeMap<ClassRef, ClassRef>,
    /// Local/anonymous classes whose enclosing host is not in the unit.
    pub(crate) unhosted: BTreeMap<ClassRef, ClassRef>,
    /// Enum constant bodies whose host enum is not an output class of the unit
    /// (absent, `-cp`-only, skipped): `EnumConstantBodyUnhosted` (ADR 0021 §6).
    pub(crate) enum_body_unhosted: BTreeMap<ClassRef, ClassRef>,
    /// Enums whose `<clinit>` constructs a constant body the unit does not
    /// hold: `EnumConstantBodyUnsupported` (ADR 0021 §6).
    pub(crate) missing_bodies: BTreeMap<ClassRef, ClassRef>,
    /// Parsed metadata of every attemptable class of the unit, for
    /// `local_class` shape decisions. Method bodies are stripped here: the plan
    /// outlives every class body of the unit (ADR 0016 §7).
    pub(crate) meta: BTreeMap<ClassRef, ClassFile>,
    /// `implMethod` keys of every `invokedynamic` site in the unit, the
    /// lambda-host map of ADR 0020 §2. Kept instead of the bodies that carry
    /// them.
    pub(crate) lambda_hosts: BTreeSet<ImplMethod>,
    /// Classes deliberately not attempted: `$SwitchMap$` holders. They are not
    /// candidates, so they stay out of every count.
    pub(crate) skipped: BTreeSet<ClassRef>,
    /// Candidates whose classfile did not parse, with the reason.
    pub(crate) broken: BTreeMap<ClassRef, DiagError>,
    /// Unit location of every attemptable candidate.
    pub(crate) locations: BTreeMap<ClassRef, String>,
    /// Entry-scoped diagnostics (`MisplacedClass`) per attemptable candidate.
    pub(crate) entry_diags: BTreeMap<ClassRef, Vec<InputDiag>>,
    /// Candidates that enter the summary (ADR 0017 §3): every entry that
    /// survived enumeration except duplicates and holders.
    pub(crate) candidates: usize,
    /// The shared class -> output unit / holder / enum facts the passes,
    /// `prepare` and `local_class` read (spec §5.3, ADR 0022 §3).
    pub(crate) unit_plan: model::UnitPlan,
}

/// Classify every ready candidate, then resolve roots and host chains. The
/// plan is built before any class body is decompiled (spec §3.4).
pub(crate) fn plan(unit: &InputUnit) -> Result<BatchPlan, DiagError> {
    let mut shapes: BTreeMap<ClassRef, Shape> = BTreeMap::new();
    // Decided from the complete classfile: the plan's metadata is stripped of
    // method bodies before it is handed out (B5, ADR 0016 §7).
    let mut enum_printable: BTreeSet<ClassRef> = BTreeSet::new();
    let mut full: BTreeMap<ClassRef, ClassFile> = BTreeMap::new();
    let mut meta_classes: BTreeMap<ClassRef, ClassFile> = BTreeMap::new();
    let mut lambda_hosts: BTreeSet<ImplMethod> = BTreeSet::new();
    let mut locations: BTreeMap<ClassRef, String> = BTreeMap::new();
    let mut entry_diags: BTreeMap<ClassRef, Vec<InputDiag>> = BTreeMap::new();
    let mut broken: BTreeMap<ClassRef, DiagError> = BTreeMap::new();
    for candidate in unit.candidates() {
        if candidate.state != CandidateState::Ready {
            continue;
        }
        let Some(class) = candidate.class.clone() else {
            continue;
        };
        let Some(bytes) = unit.candidate_bytes(&candidate.location) else {
            broken.insert(
                class,
                DiagError::new(
                    Stage::Input,
                    DiagCode::EntryUnreadable,
                    format!("{} disappeared after enumeration", candidate.location),
                ),
            );
            continue;
        };
        match classfile::parse(&bytes) {
            Ok(parsed) => {
                locations.insert(class.clone(), candidate.location.clone());
                if !candidate.diags.is_empty() {
                    entry_diags.insert(class.clone(), candidate.diags.clone());
                }
                full.insert(class, parsed);
            }
            Err(error) => {
                broken.insert(class, error);
            }
        }
    }

    // Enum constant bodies are claimed before anything else claims a local or
    // anonymous class (ADR 0021 §4). The decision needs the host's `<clinit>`,
    // so it happens once every classfile is parsed.
    let mut body_host: BTreeMap<ClassRef, ClassRef> = BTreeMap::new();
    // A body whose host is not in the unit at all: absent, only reachable from
    // `-cp`, a duplicate entry, or a classfile that did not parse. The
    // structural predicate already says the class can only be a constant body,
    // so it must not fall through to the local/anonymous ladder and report
    // `LocalClassUnhosted` (ADR 0021 §6, ADR 0027 N19).
    let mut unhosted_body: BTreeMap<ClassRef, ClassRef> = BTreeMap::new();
    for (class, parsed) in &full {
        let Some(host) = enum_body::constant_body_host(parsed) else {
            continue;
        };
        match full.get(&host) {
            Some(host_class) => {
                if host_class.access.contains(AccessFlags::ENUM)
                    && enum_body::host_constructs(host_class, class)
                {
                    body_host.insert(class.clone(), host);
                }
                // Host present but not constructing this class: an ordinary
                // anonymous class that extends its enclosing class, not a body.
            }
            None => {
                unhosted_body.insert(class.clone(), host);
            }
        }
    }
    // Hosts of a classified body are promoted; the rest of the enum set stays
    // the metadata approximation `enum_switch` needs.
    let promoted: BTreeSet<ClassRef> = body_host.values().cloned().collect();
    // javac also emits an empty synthetic class solely as the marker type of a
    // synthetic accessor constructor: the enum's accessor shim (`Outer$1` for a
    // nested enum) and the kept accessor constructor of a member class whose
    // private constructor is called from a lambda (`AccessorCtor$1`). The shim
    // has no source form, so its marker type has none either: it is dropped
    // like a `$SwitchMap$` holder and must never reach the output tree.
    let marker_holders = marker_holders(&full);
    for (class, parsed) in &full {
        shapes.insert(
            class.clone(),
            if marker_holders.contains(class) {
                Shape::Holder
            } else {
                match body_host.get(class).or_else(|| unhosted_body.get(class)) {
                    Some(host) => Shape::EnumBody(host.clone()),
                    None => classify(parsed),
                }
            },
        );
        if prints_as_enum(parsed, &promoted) {
            enum_printable.insert(class.clone());
        }
        let (meta, hosts) = plan_metadata(parsed.clone());
        lambda_hosts.extend(hosts);
        meta_classes.insert(class.clone(), meta);
    }
    // An enum whose `<clinit>` creates a constant body that the unit does not
    // hold cannot be promoted, and the enum is a class-level failure (ADR 0021
    // §6 `EnumConstantBodyUnsupported`).
    let mut missing_bodies: BTreeMap<ClassRef, ClassRef> = BTreeMap::new();
    for (class, parsed) in &full {
        if !parsed.access.contains(AccessFlags::ENUM) {
            continue;
        }
        for body in enum_body::constructed_constant_bodies(parsed) {
            if !body_host.contains_key(&body) {
                missing_bodies.entry(class.clone()).or_insert(body);
            }
        }
    }

    let mut skipped = BTreeSet::new();
    let mut missing_host = BTreeMap::new();
    let mut unhosted = BTreeMap::new();
    let mut members: BTreeMap<ClassRef, Vec<ClassRef>> = BTreeMap::new();
    let mut locals: BTreeMap<ClassRef, Vec<ClassRef>> = BTreeMap::new();
    let mut deferred_members: BTreeMap<ClassRef, Vec<(ClassRef, ClassRef)>> = BTreeMap::new();
    let mut enum_bodies: BTreeMap<ClassRef, Vec<ClassRef>> = BTreeMap::new();
    let mut enum_body_unhosted: BTreeMap<ClassRef, ClassRef> = BTreeMap::new();

    // `shapes` iterates in internal-name byte order, so member lists and the
    // output unit list are both ordered without a second sort.
    for (class, shape) in &shapes {
        match shape {
            Shape::Holder => {
                skipped.insert(class.clone());
            }
            Shape::Deferred => {
                match local_root(class, &shapes, &meta_classes, &mut BTreeSet::new()) {
                    LocalHost::Present(root) => {
                        locals.entry(root).or_default().push(class.clone());
                    }
                    LocalHost::Missing(host) => {
                        unhosted.insert(class.clone(), host);
                    }
                }
            }
            Shape::EnumBody(host) => match output_root(host, &shapes, &meta_classes) {
                Some(root) => enum_bodies.entry(root).or_default().push(class.clone()),
                None => {
                    enum_body_unhosted.insert(class.clone(), host.clone());
                }
            },
            Shape::TopLevel => {}
            Shape::Member(chain) => match host_of(chain, &shapes, &meta_classes) {
                Host::Present(root) => {
                    members.entry(root).or_default().push(class.clone());
                }
                Host::ThroughLocal(root, parent) => {
                    deferred_members
                        .entry(root)
                        .or_default()
                        .push((class.clone(), parent));
                }
                Host::Missing(host) => {
                    missing_host.insert(class.clone(), host);
                }
            },
        }
    }

    let mut units = Vec::new();
    for (class, shape) in &shapes {
        if *shape != Shape::TopLevel {
            continue;
        }
        units.push(PlannedUnit {
            root: class.clone(),
            members: members.remove(class).unwrap_or_default(),
            locals: locals.remove(class).unwrap_or_default(),
            deferred_members: deferred_members.remove(class).unwrap_or_default(),
            enum_bodies: enum_bodies.remove(class).unwrap_or_default(),
            file: format!("{}.java", class.as_str()),
        });
    }
    // One ordering key for the write plan (ADR 0024 §5).
    units.sort_by(|left, right| order_key(&left.root).cmp(order_key(&right.root)));

    let mut candidates = 0;
    for candidate in unit.candidates() {
        match candidate.state {
            CandidateState::Duplicate => {}
            CandidateState::UnsupportedVersion | CandidateState::BrokenHeader => candidates += 1,
            CandidateState::Ready => {
                let Some(class) = candidate.class.as_ref() else {
                    candidates += 1;
                    continue;
                };
                if !skipped.contains(class) {
                    candidates += 1;
                }
            }
        }
    }
    if candidates == 0 {
        return Err(invalid(
            "input contains no classes that can become an output unit",
        ));
    }

    let unit_plan = build_unit_plan(&units, &skipped, &meta_classes, &enum_printable, &promoted);

    Ok(BatchPlan {
        units,
        missing_host,
        unhosted,
        enum_body_unhosted,
        missing_bodies,
        meta: meta_classes,
        lambda_hosts,
        skipped,
        broken,
        locations,
        entry_diags,
        candidates,
        unit_plan,
    })
}

/// The class -> output unit facts the passes and `prepare` share (spec §5.3).
/// A root or a folded member has a fixed file; a local/anonymous class (and a
/// member of one) is `Deferred` until `local_class` decides.
fn build_unit_plan(
    units: &[PlannedUnit],
    skipped: &BTreeSet<ClassRef>,
    meta: &BTreeMap<ClassRef, ClassFile>,
    enum_printable: &BTreeSet<ClassRef>,
    promoted: &BTreeSet<ClassRef>,
) -> model::UnitPlan {
    let mut plan = model::UnitPlan::new();
    for unit in units {
        plan.add_fixed(&unit.root, &unit.root);
        for member in &unit.members {
            plan.add_fixed(member, &unit.root);
        }
        // A constant body is folded into its enum's file, so its members see
        // the same private members the enum does (ADR 0021 §5/§7).
        for body in &unit.enum_bodies {
            plan.add_fixed(body, &unit.root);
        }
        for local in &unit.locals {
            plan.add_deferred(local, &unit.root);
        }
        for (member, _) in &unit.deferred_members {
            plan.add_deferred(member, &unit.root);
        }
    }
    for holder in skipped {
        plan.holders.insert(holder.clone());
    }
    for class in meta.values() {
        for method in &class.methods {
            plan.add_method(&class.this_class, &method.name, &method.desc.to_string());
        }
    }
    for class in enum_printable {
        if plan.is_real(class) {
            plan.simple_enums.insert(class.clone());
        }
    }
    for class in promoted {
        if plan.is_real(class) {
            plan.promoted_enums.insert(class.clone());
        }
    }
    plan
}

/// A metadata-only pre-check for "this enum can print as `enum` syntax", used
/// only to let `enum_switch` write `case CONST:` (ADR 0022 §5 condition 6).
///
/// Two shapes qualify. An enum with a classified constant body is **promoted**
/// by `enum_body` regardless of abstractness, constructor arguments or user
/// static initialization (ADR 0021 §1/§3), so it always prints as `enum`. The
/// rest keeps the v0.1 approximation of `emit::is_simple_enum`: an enum, not
/// abstract, with `java/lang/Enum` as its superclass, whose `<clinit>` does
/// nothing but assemble the constants and `$VALUES`. That approximation must
/// stay conservative in one direction: any instruction that `emit` would turn
/// into a third statement (a user static initializer, a second constructed
/// type, a branch, an exception handler) makes the class print as a degraded
/// `final class`, where `case CONST:` does not compile at all (ADR 0021 §10).
/// The final fact is always the declaration: `emit::refuse_degraded_enum_switches`
/// re-checks every restored label after `local_class`.
fn prints_as_enum(class: &ClassFile, promoted: &BTreeSet<ClassRef>) -> bool {
    if !class.access.contains(AccessFlags::ENUM) {
        return false;
    }
    if promoted.contains(&class.this_class) {
        return true;
    }
    if class.access.contains(AccessFlags::ABSTRACT) {
        return false;
    }
    if class.super_class.as_ref().map(ClassRef::as_str) != Some("java/lang/Enum") {
        return false;
    }
    let enum_fields: BTreeSet<&str> = class
        .fields
        .iter()
        .filter(|field| field.flags.contains(AccessFlags::ENUM))
        .map(|field| field.name.as_ref())
        .collect();
    if enum_fields.is_empty() {
        return false;
    }
    let Some(clinit) = class
        .methods
        .iter()
        .find(|method| &*method.name == "<clinit>")
    else {
        return false;
    };
    let Some(code) = &clinit.code else {
        return false;
    };
    if !code.handlers.is_empty() {
        return false;
    }
    code.instrs.iter().all(|instruction| match &instruction.op {
        // The constants themselves: `new E`, `dup`, the `(String, int)` header
        // constants, then the constructor call.
        Instr::New(target) => target == &class.this_class,
        Instr::Dup | Instr::Iconst(_) | Instr::Ldc(_) | Instr::ArrayStore | Instr::Return => true,
        Instr::NewArray { .. } => true,
        Instr::Invoke {
            kind: InvokeKind::Special,
            owner,
            name,
            desc,
        } => owner == &class.this_class && &**name == "<init>" && desc.params.len() == 2,
        // Reading a constant back for `$VALUES` is the only field read javac
        // emits here.
        Instr::FieldGet {
            owner,
            name,
            is_static: true,
            ..
        } => owner == &class.this_class && enum_fields.contains(&**name),
        // Writing a constant, or `$VALUES` itself. A write to any other static
        // field is a user static initializer: `emit` keeps it and the class is
        // degraded, so `case CONST:` would not compile.
        Instr::FieldPut {
            owner,
            name,
            is_static: true,
            ..
        } => owner == &class.this_class && (&**name == "$VALUES" || enum_fields.contains(&**name)),
        _ => false,
    })
}

/// Classes that only exist as the trailing marker parameter of a synthetic
/// accessor constructor (enum accessor shim or kept accessor ctor): anonymous,
/// `ACC_SYNTHETIC`, empty, extending `Object`. They are compiler artifacts with
/// no source form.
fn marker_holders(full: &BTreeMap<ClassRef, ClassFile>) -> BTreeSet<ClassRef> {
    let mut holders = BTreeSet::new();
    for parsed in full.values() {
        for method in &parsed.methods {
            if &*method.name != "<init>" || !method.flags.contains(AccessFlags::SYNTHETIC) {
                continue;
            }
            let Some(crate::model::TypeRef::Class(marker)) = method.desc.params.last() else {
                continue;
            };
            let Some(candidate) = full.get(marker) else {
                continue;
            };
            let anonymous = candidate
                .inner_classes
                .iter()
                .find(|entry| entry.inner == candidate.this_class)
                .is_some_and(|entry| entry.inner_name.is_none());
            let class_level_enclosing = candidate
                .enclosing
                .as_ref()
                .is_some_and(|enclosing| enclosing.method.is_none());
            if candidate.access.contains(AccessFlags::SYNTHETIC)
                && candidate.fields.is_empty()
                && candidate.methods.is_empty()
                && candidate.super_class.as_ref().map(ClassRef::as_str) == Some("java/lang/Object")
                && anonymous
                && class_level_enclosing
            {
                holders.insert(marker.clone());
            }
        }
    }
    holders
}

enum Host {
    Present(ClassRef),
    /// The chain passes through a local/anonymous host: the output root and the
    /// immediate local parent.
    ThroughLocal(ClassRef, ClassRef),
    Missing(ClassRef),
}

enum LocalHost {
    Present(ClassRef),
    Missing(ClassRef),
}

/// Resolve the output root of a local/anonymous class by walking its
/// `EnclosingMethod.class` outward. Every link must be in the unit.
fn local_root(
    class: &ClassRef,
    shapes: &BTreeMap<ClassRef, Shape>,
    meta: &BTreeMap<ClassRef, ClassFile>,
    seen: &mut BTreeSet<ClassRef>,
) -> LocalHost {
    if !seen.insert(class.clone()) {
        return LocalHost::Missing(class.clone());
    }
    let Some(shape) = shapes.get(class) else {
        return LocalHost::Missing(class.clone());
    };
    match shape {
        Shape::TopLevel => LocalHost::Present(class.clone()),
        Shape::Member(chain) => match chain.split_first() {
            Some((root, _)) if shapes.get(root) == Some(&Shape::TopLevel) => {
                LocalHost::Present(root.clone())
            }
            Some((root, _)) => local_root(root, shapes, meta, seen),
            None => LocalHost::Missing(class.clone()),
        },
        Shape::Deferred => {
            let Some(host) = meta
                .get(class)
                .and_then(|class| class.enclosing.as_ref())
                .map(|enclosing| enclosing.class.clone())
            else {
                return LocalHost::Missing(class.clone());
            };
            if !shapes.contains_key(&host) {
                return LocalHost::Missing(host);
            }
            local_root(&host, shapes, meta, seen)
        }
        // A local class declared in a constant body's method belongs to the
        // enum's output unit (ADR 0021 §5).
        Shape::EnumBody(host) => local_root(host, shapes, meta, seen),
        Shape::Holder => LocalHost::Missing(class.clone()),
    }
}

/// The output unit of a class that must own a file (a body's host enum), or
/// `None` when any link is outside the unit.
fn output_root(
    class: &ClassRef,
    shapes: &BTreeMap<ClassRef, Shape>,
    meta: &BTreeMap<ClassRef, ClassFile>,
) -> Option<ClassRef> {
    match shapes.get(class)? {
        Shape::TopLevel => Some(class.clone()),
        Shape::Member(chain) => match host_of(chain, shapes, meta) {
            Host::Present(root) => Some(root),
            _ => None,
        },
        Shape::Deferred | Shape::EnumBody(_) | Shape::Holder => None,
    }
}

/// Walk the host chain outward-in. Every link but the class itself must be in
/// the unit: the top link as a top-level class, the rest as members or local
/// classes.
fn host_of(
    chain: &[ClassRef],
    shapes: &BTreeMap<ClassRef, Shape>,
    meta: &BTreeMap<ClassRef, ClassFile>,
) -> Host {
    let Some((root, links)) = chain.split_first() else {
        return Host::Missing(ClassRef::new(""));
    };
    if links.is_empty() {
        return Host::Missing(root.clone());
    }
    for link in &chain[..chain.len() - 1] {
        match shapes.get(link) {
            Some(Shape::TopLevel | Shape::Member(_)) => {}
            Some(Shape::Deferred | Shape::EnumBody(_)) => {
                let parent = chain[chain.len() - 2].clone();
                return match local_root(link, shapes, meta, &mut BTreeSet::new()) {
                    LocalHost::Present(root) => Host::ThroughLocal(root, parent),
                    LocalHost::Missing(host) => Host::Missing(host),
                };
            }
            Some(Shape::Holder) | None => return Host::Missing(link.clone()),
        }
    }
    match shapes.get(root) {
        Some(Shape::TopLevel) => Host::Present(root.clone()),
        _ => Host::Missing(root.clone()),
    }
}

/// The shape decisions of the plan need `InnerClasses`, `EnclosingMethod` and
/// the lambda-host keys, never a method body: a unit's `CodeView`s would
/// otherwise stay alive for the whole batch (B5, ADR 0016 §7).
fn plan_metadata(mut class: ClassFile) -> (ClassFile, BTreeSet<ImplMethod>) {
    let mut lambda_hosts = BTreeSet::new();
    for method in &class.methods {
        collect_impl_methods(method, &mut lambda_hosts);
    }
    for method in &mut class.methods {
        Arc::make_mut(method).code = None;
    }
    (class, lambda_hosts)
}

/// Every `implMethod` a lambda call site names (ADR 0020 §2). The key ignores
/// the handle kind: `EnclosingMethod` has no room for it.
fn collect_impl_methods(method: &MethodInfo, keys: &mut BTreeSet<ImplMethod>) {
    let Some(code) = &method.code else {
        return;
    };
    for instruction in &code.instrs {
        let Instr::InvokeDynamic { bootstrap, .. } = &instruction.op else {
            continue;
        };
        for arg in &bootstrap.args {
            let BootstrapArg::MethodHandle(handle) = arg else {
                continue;
            };
            keys.insert(ImplMethod {
                owner: handle.owner.clone(),
                name: handle.name.clone(),
                desc: handle.desc.to_string(),
            });
        }
    }
}

fn classify(class: &ClassFile) -> Shape {
    if is_switch_map_holder(class) {
        return Shape::Holder;
    }
    let nest = model::nest_plan(class);
    if nest.local_or_anonymous {
        return Shape::Deferred;
    }
    if nest.is_member() {
        return Shape::Member(nest.chain.iter().map(|level| level.class.clone()).collect());
    }
    Shape::TopLevel
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{FieldInfo, MethodDescriptor, MethodInfo, TypeRef};
    use std::sync::Arc;

    fn method(name: &str) -> Arc<MethodInfo> {
        Arc::new(MethodInfo {
            flags: AccessFlags::STATIC,
            name: Arc::from(name),
            desc: MethodDescriptor::parse("()V").expect("test descriptor"),
            signature: None,
            exceptions: Vec::new(),
            code: None,
        })
    }

    fn holder(fields: Vec<Arc<FieldInfo>>, methods: Vec<Arc<MethodInfo>>) -> ClassFile {
        ClassFile {
            major: 52,
            access: AccessFlags::SYNTHETIC,
            this_class: ClassRef::new("demo/Outer$1"),
            super_class: Some(ClassRef::new("java/lang/Object")),
            interfaces: Vec::new(),
            signature: None,
            fields,
            methods,
            inner_classes: Vec::new(),
            enclosing: None,
            source_file: None,
        }
    }

    fn switch_map_field(name: &str, desc: TypeRef) -> Arc<FieldInfo> {
        Arc::new(FieldInfo {
            flags: AccessFlags::SYNTHETIC | AccessFlags::STATIC,
            name: Arc::from(name),
            desc,
            signature: None,
            constant: None,
        })
    }

    #[test]
    fn switch_map_holder_needs_every_condition() {
        let int_array = TypeRef::Array(Box::new(TypeRef::int()), 1);
        let real = holder(
            vec![switch_map_field("$SwitchMap$demo$E", int_array.clone())],
            vec![method("<clinit>")],
        );
        assert!(is_switch_map_holder(&real));

        // A non-synthetic look-alike is an ordinary class.
        let mut plain = real.clone();
        plain.access = AccessFlags::empty();
        assert!(!is_switch_map_holder(&plain));

        // An `<init>` means the class has source form.
        let with_init = holder(
            vec![switch_map_field("$SwitchMap$demo$E", int_array.clone())],
            vec![method("<clinit>"), method("<init>")],
        );
        assert!(!is_switch_map_holder(&with_init));

        // A field outside the `$SwitchMap$` set disqualifies it.
        let mixed = holder(
            vec![
                switch_map_field("$SwitchMap$demo$E", int_array.clone()),
                switch_map_field("other", int_array),
            ],
            vec![method("<clinit>")],
        );
        assert!(!is_switch_map_holder(&mixed));
    }

    #[test]
    fn host_chain_requires_the_whole_chain_in_the_unit() {
        let outer = ClassRef::new("p/Outer");
        let inner = ClassRef::new("p/Outer$Inner");
        let deep = ClassRef::new("p/Outer$Inner$Deep");
        let mut shapes = BTreeMap::new();
        shapes.insert(outer.clone(), Shape::TopLevel);
        shapes.insert(
            inner.clone(),
            Shape::Member(vec![outer.clone(), inner.clone()]),
        );

        // A member of a member resolves through the whole chain.
        let chain = vec![outer.clone(), inner.clone(), deep];
        match host_of(&chain, &shapes, &BTreeMap::new()) {
            Host::Present(root) => assert_eq!(root, outer),
            _ => panic!("the complete chain must resolve"),
        }

        // The immediate host is in the unit but the top-level one is not.
        let mut without_outer = BTreeMap::new();
        without_outer.insert(
            inner.clone(),
            Shape::Member(vec![outer.clone(), inner.clone()]),
        );
        match host_of(
            &[outer.clone(), inner.clone()],
            &without_outer,
            &BTreeMap::new(),
        ) {
            Host::Missing(host) => assert_eq!(host, outer),
            _ => panic!("a missing top-level host must be reported"),
        }

        // A member of a local class resolves through the local host to the
        // top-level output unit.
        let mut local_root = BTreeMap::new();
        local_root.insert(outer.clone(), Shape::Deferred);
        local_root.insert(ClassRef::new("p/Host"), Shape::TopLevel);
        let mut meta = BTreeMap::new();
        meta.insert(
            outer.clone(),
            ClassFile {
                major: 52,
                access: AccessFlags::empty(),
                this_class: outer.clone(),
                super_class: Some(ClassRef::new("java/lang/Object")),
                interfaces: Vec::new(),
                signature: None,
                fields: Vec::new(),
                methods: Vec::new(),
                inner_classes: Vec::new(),
                enclosing: Some(crate::model::EnclosingMethod {
                    class: ClassRef::new("p/Host"),
                    method: None,
                }),
                source_file: None,
            },
        );
        match host_of(&[outer, inner], &local_root, &meta) {
            Host::ThroughLocal(root, parent) => {
                assert_eq!(root, ClassRef::new("p/Host"));
                assert_eq!(parent, ClassRef::new("p/Outer"));
            }
            _ => panic!("a member of a local class resolves through the local host"),
        }
    }

    #[test]
    fn unit_file_follows_the_package_path() {
        let class = ClassRef::new("demo/Outer");
        assert_eq!(format!("{}.java", class.as_str()), "demo/Outer.java");
    }

    /// B5: the plan keeps `InnerClasses`/`EnclosingMethod` metadata and the
    /// `implMethod` keys a lambda host is recognised by (ADR 0020 §2), never a
    /// method body: a whole unit's `CodeView`s must not stay alive in the plan.
    #[test]
    fn plan_metadata_keeps_the_lambda_keys_but_no_method_bodies() {
        let handle = model::MethodHandleRef {
            kind: model::RefKind::InvokeStatic,
            owner: ClassRef::new("demo/Host"),
            name: Arc::from("lambda$run$0"),
            desc: MethodDescriptor::parse("(I)I").expect("test descriptor"),
        };
        let bootstrapped = Arc::new(MethodInfo {
            flags: AccessFlags::STATIC | AccessFlags::SYNTHETIC,
            name: Arc::from("lambda$run$0"),
            desc: MethodDescriptor::parse("(I)I").expect("test descriptor"),
            signature: None,
            exceptions: Vec::new(),
            code: Some(model::CodeView {
                max_stack: 1,
                max_locals: 1,
                code_len: 1,
                instrs: vec![model::Instruction {
                    pc: 0,
                    len: 1,
                    op: model::Instr::InvokeDynamic {
                        name: Arc::from("run"),
                        desc: MethodDescriptor::parse("()Ldemo/Fn;").expect("test descriptor"),
                        bootstrap: model::BootstrapRef {
                            owner: ClassRef::new("java/lang/invoke/LambdaMetafactory"),
                            name: Arc::from("metafactory"),
                            desc: MethodDescriptor::parse("()V").expect("test descriptor"),
                            args: vec![model::BootstrapArg::MethodHandle(handle.clone())],
                        },
                    },
                }],
                handlers: Vec::new(),
                lvt: Vec::new(),
                lvtt: Vec::new(),
                frames: Vec::new(),
            }),
        });
        let (meta, lambda_hosts) = plan_metadata(holder(Vec::new(), vec![bootstrapped]));
        assert!(
            meta.methods.iter().all(|method| method.code.is_none()),
            "the plan must not retain method bodies"
        );
        assert!(
            lambda_hosts.contains(&ImplMethod {
                owner: ClassRef::new("demo/Host"),
                name: Arc::from("lambda$run$0"),
                desc: "(I)I".to_string(),
            }),
            "the implMethod key must survive the strip"
        );
    }
}
