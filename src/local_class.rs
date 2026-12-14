//! Unit-level `local_class` pass: classify local/anonymous classes, resolve
//! their hosts, inline them into the host body or write them as same-package
//! standalone classes (spec §5.4, ADR 0015, ADR 0020).
//!
//! The pass runs after every class of an output unit has been through the
//! per-method pipeline and after `emit::prepare_unit` assembled the root and
//! member declarations. It consumes the prepared local/anonymous declarations
//! and the host metadata, mutates the unit in place, and returns the
//! standalone roots plus the per-class verdicts.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::diag::{DiagCode, DiagError, Stage};
use crate::ir::body::{Body, Expr, ExprKind, LValue, Stmt};
use crate::ir::table::{TypeTable, VarTable};
use crate::ir::unit::{CaptureBinding, ClassDecl, ClassKind, FieldDecl, MethodDecl, Unit};
use crate::ir::value::LocalId;
use crate::ir::walk::find_class_mut;
use crate::model::signature::{self, TypeArg, TypeSig};
use crate::model::{
    is_identifier, is_local_like, AccessFlags, ClassFile, ClassRef, FieldInfo, ImplMethod,
    MethodDescriptor, MethodInfo, TypeRef,
};

/// One local or anonymous class of the output unit, already prepared into a
/// `ClassDecl` by `emit::prepare_local_decl`.
pub(crate) struct LocalCandidate {
    pub(crate) class: ClassFile,
    pub(crate) decl: ClassDecl,
}

/// What the pass decided for one candidate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Placement {
    /// Folded into the host `.java` (inline or anonymous expression).
    Inline,
    /// Written as its own same-package top-level class.
    Standalone,
    /// No output; the class-level failure code.
    Failed(DiagCode),
}

pub(crate) struct LocalOutcome {
    pub(crate) placements: BTreeMap<String, Placement>,
    /// Class-scoped diagnostics, each naming the local/anonymous class.
    pub(crate) diags: Vec<DiagError>,
    /// Standalone output roots, sorted by binary name.
    pub(crate) standalones: Vec<ClassDecl>,
    /// The host unit itself references a dropped self-containment class; the
    /// whole output unit fails with this diagnostic (ADR 0035 §2).
    pub(crate) root_failure: Option<DiagError>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FoldMode {
    Clean,
    Snapshot,
}

/// Statement slot a local/anonymous class is inlined into. `<clinit>` has no
/// `MethodDecl`; its prepared body is `ClassDecl.static_init` (ADR 0035 §3).
#[derive(Clone, Copy, PartialEq, Eq)]
enum HostSlot {
    Method(usize),
    StaticInit,
}

struct StandaloneLegality {
    illegal: BTreeSet<ClassRef>,
    not_self_contained: BTreeSet<ClassRef>,
}

/// Run the pass over one output unit.
pub(crate) fn apply(
    unit: &mut Unit,
    candidates: Vec<LocalCandidate>,
    host_meta: &BTreeMap<ClassRef, ClassFile>,
    lambda_hosts: &BTreeSet<ImplMethod>,
) -> LocalOutcome {
    let mut outcome = LocalOutcome {
        placements: BTreeMap::new(),
        diags: Vec::new(),
        standalones: Vec::new(),
        root_failure: None,
    };
    if candidates.is_empty() {
        return outcome;
    }
    let names: BTreeSet<String> = candidates
        .iter()
        .map(|candidate| candidate.decl.name.as_str().to_string())
        .collect();
    let mut host_of: BTreeMap<String, String> = BTreeMap::new();
    for candidate in &candidates {
        if let Some(enclosing) = &candidate.class.enclosing {
            host_of.insert(
                candidate.decl.name.as_str().to_string(),
                enclosing.class.as_str().to_string(),
            );
        }
    }
    let mut ordered: Vec<(usize, String, LocalCandidate)> = candidates
        .into_iter()
        .map(|candidate| {
            let name = candidate.decl.name.as_str().to_string();
            let depth = host_depth(&name, &host_of, &mut BTreeSet::new());
            (depth, name, candidate)
        })
        .collect();
    // Outermost first: a nested local class sees its host's final captures.
    ordered.sort_by(|left, right| (left.0, &left.1).cmp(&(right.0, &right.1)));

    // Classes that must be standalone (lambda hosts, and locals hosted by an
    // anonymous class the tree walker cannot reach) force every local type
    // they mention to be standalone too: a standalone top-level class cannot
    // see an inlined local name (ADR 0015 §7 transitive promotion).
    let anonymous_hosts: BTreeSet<String> = ordered
        .iter()
        .filter(|(_, _, candidate)| is_anonymous(&candidate.class))
        .map(|(_, name, _)| name.clone())
        .collect();
    let mut forced: BTreeMap<String, DiagCode> = BTreeMap::new();
    for (_, name, candidate) in &ordered {
        if let Some((method, desc)) = candidate.class.enclosing.as_ref().and_then(|enclosing| {
            enclosing
                .method
                .as_ref()
                .map(|(n, d)| (n.clone(), d.clone()))
        }) {
            let host = ClassRef::new(
                candidate
                    .class
                    .enclosing
                    .as_ref()
                    .map(|enclosing| enclosing.class.as_str())
                    .unwrap_or_default(),
            );
            if is_lambda_host(lambda_hosts, &host, &method, &desc) {
                forced.insert(name.clone(), DiagCode::LocalClassInLambda);
            }
        }
        if let Some(enclosing) = &candidate.class.enclosing {
            if anonymous_hosts.contains(enclosing.class.as_str()) {
                forced
                    .entry(name.clone())
                    .or_insert(DiagCode::AnonymousShapeDiverged);
            }
        }
        // ADR 0015 §7: a local/anonymous base class is written as its own
        // same-package top-level class, and the host source cannot name that
        // class as the supertype of an anonymous class. The whole chain is
        // promoted together (the loop below pulls the base in through
        // `decl_uses_class`).
        if is_anonymous(&candidate.class)
            && anonymous_base(&candidate.class).is_some_and(|base| is_local_like(&base))
        {
            forced
                .entry(name.clone())
                .or_insert(DiagCode::AnonymousShapeDiverged);
        }
    }
    loop {
        let mut changed = false;
        for (name, code) in forced.clone() {
            let Some(candidate) = ordered
                .iter()
                .find(|(_, candidate_name, _)| *candidate_name == name)
            else {
                continue;
            };
            for (_, other, target) in &ordered {
                if other == &name || forced.contains_key(other) {
                    continue;
                }
                if decl_uses_class(&candidate.2.decl, &target.decl.name) {
                    forced.insert(other.clone(), code);
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }

    let legality = illegal_standalone(&ordered, host_meta, &forced);
    let illegal = &legality.illegal;
    for (_, name, mut candidate) in ordered {
        let verdict = place_one(
            unit,
            &mut outcome,
            &mut candidate,
            &names,
            lambda_hosts,
            &forced,
            illegal,
        );
        match verdict {
            Placement::Inline => {
                outcome.placements.insert(name, Placement::Inline);
            }
            Placement::Standalone => {
                let mut decl = candidate.decl;
                decl.kind = if self_entry(&candidate.class)
                    .and_then(|entry| entry.inner_name.clone())
                    .is_some()
                {
                    ClassKind::Local
                } else {
                    ClassKind::Anonymous
                };
                decl.standalone = true;
                outcome.placements.insert(name, Placement::Standalone);
                outcome.standalones.push(decl);
            }
            Placement::Failed(code) => {
                outcome.placements.insert(name, Placement::Failed(code));
            }
        }
    }
    outcome
        .standalones
        .sort_by(|left, right| left.name.as_str().cmp(right.name.as_str()));
    apply_reference_closure(unit, &mut outcome, &legality.not_self_contained);
    outcome
}

/// ADR 0035 §2: when a class is dropped because its standalone form is not
/// self-contained, every declaration of the same output unit that still prints
/// its name fails with the same code. Standalone candidates are removed before
/// they can be written; a referencing host root fails the whole unit.
fn apply_reference_closure(
    unit: &mut Unit,
    outcome: &mut LocalOutcome,
    not_self_contained: &BTreeSet<ClassRef>,
) {
    let mut failed: BTreeSet<ClassRef> = outcome
        .placements
        .iter()
        .filter_map(|(name, placement)| {
            let class = ClassRef::new(name.as_str());
            (matches!(placement, Placement::Failed(DiagCode::StandaloneIllegal))
                && not_self_contained.contains(&class))
            .then_some(class)
        })
        .collect();
    if failed.is_empty() {
        return;
    }
    loop {
        let mut changed = false;
        let mut kept = Vec::with_capacity(outcome.standalones.len());
        for decl in std::mem::take(&mut outcome.standalones) {
            if failed.iter().any(|target| decl_uses_class(&decl, target)) {
                let name = decl.name.clone();
                outcome.diags.push(
                    DiagError::new(
                        Stage::Emit,
                        DiagCode::StandaloneIllegal,
                        format!(
                            "{} references a dropped standalone class of its output unit",
                            name.source_name()
                        ),
                    )
                    .with_subject(name.as_str()),
                );
                outcome.placements.insert(
                    name.as_str().to_string(),
                    Placement::Failed(DiagCode::StandaloneIllegal),
                );
                if failed.insert(name) {
                    changed = true;
                }
            } else {
                kept.push(decl);
            }
        }
        outcome.standalones = kept;
        if let Some(target) = failed
            .iter()
            .find(|target| decl_uses_class(&unit.root, target))
        {
            outcome.root_failure = Some(DiagError::new(
                Stage::Emit,
                DiagCode::StandaloneIllegal,
                format!(
                    "{} references {}, which has no self-contained standalone form",
                    unit.root.name.source_name(),
                    target.source_name()
                ),
            ));
            return;
        }
        if !changed {
            return;
        }
    }
}

fn host_depth(
    name: &str,
    host_of: &BTreeMap<String, String>,
    seen: &mut BTreeSet<String>,
) -> usize {
    if !seen.insert(name.to_string()) {
        return 0;
    }
    match host_of.get(name) {
        Some(host) => 1 + host_depth(host, host_of, seen),
        None => 0,
    }
}

fn place_one(
    unit: &mut Unit,
    outcome: &mut LocalOutcome,
    candidate: &mut LocalCandidate,
    names: &BTreeSet<String>,
    lambda_hosts: &BTreeSet<ImplMethod>,
    forced: &BTreeMap<String, DiagCode>,
    illegal: &BTreeSet<ClassRef>,
) -> Placement {
    let class = candidate.class.clone();
    let decl_name = candidate.decl.name.clone();
    let Some(enclosing) = class.enclosing.clone() else {
        return Placement::Failed(DiagCode::LocalClassUnhosted);
    };
    let host_name = enclosing.class.clone();
    if host_name.package() != decl_name.package() {
        return Placement::Failed(DiagCode::LocalClassUnhosted);
    }
    let Some(host_decl) = find_class(&unit.root, host_name.as_str())
        .or_else(|| {
            outcome
                .standalones
                .iter()
                .find(|decl| decl.name == host_name)
        })
        .cloned()
    else {
        if names.contains(&host_name.as_str().to_string()) {
            // The host is another local class that is already inline: a class
            // nested deeper than the tree walk can place stays standalone,
            // which is still a legal same-package top-level class.
            return standalone(
                candidate,
                outcome,
                DiagCode::AnonymousShapeDiverged,
                illegal,
            );
        }
        return Placement::Failed(DiagCode::LocalClassUnhosted);
    };

    if let Some(code) = forced.get(decl_name.as_str()) {
        return standalone(candidate, outcome, *code, illegal);
    }
    if class_level_escape(&unit.root, &decl_name) {
        return standalone(candidate, outcome, DiagCode::LocalAnonEscaped, illegal);
    }

    let host_slot = match &enclosing.method {
        Some((name, desc)) => {
            if is_lambda_host(lambda_hosts, &host_name, name, desc) {
                return standalone(candidate, outcome, DiagCode::LocalClassInLambda, illegal);
            }
            if &**name == "<clinit>" {
                host_decl
                    .static_init
                    .is_some()
                    .then_some(HostSlot::StaticInit)
            } else {
                host_decl
                    .methods
                    .iter()
                    .position(|method| {
                        method.info.name.as_ref() == name.as_ref() && &method.info.desc == desc
                    })
                    .map(HostSlot::Method)
            }
        }
        None => scan_host_slot(&host_decl, &decl_name),
    };
    let local_hint = self_entry(&class)
        .and_then(|entry| entry.inner_name.clone())
        .is_some();
    let host_slot = host_slot.or_else(|| {
        // A local class declared in an initializer block has `method_index == 0`
        // and, when unused, no reference to anchor it (ADR 0015 §4).
        if !local_hint {
            return None;
        }
        if host_decl.static_init.is_some() && capture_fields(&class).is_empty() {
            return Some(HostSlot::StaticInit);
        }
        host_decl
            .methods
            .iter()
            .position(|method| {
                &*method.info.name == "<init>" && method.body.is_some() && method.stub.is_none()
            })
            .map(HostSlot::Method)
    });
    let Some(host_slot) = host_slot else {
        // No use point: an anonymous class has no `new` expression slot, so it
        // keeps the tier-4 fallback when it is self-contained.
        return standalone(
            candidate,
            outcome,
            DiagCode::AnonymousShapeDiverged,
            illegal,
        );
    };
    let (body, host_is_static) = match host_slot {
        HostSlot::Method(index) => {
            let Some(method) = host_decl.methods.get(index) else {
                return standalone(
                    candidate,
                    outcome,
                    DiagCode::AnonymousShapeDiverged,
                    illegal,
                );
            };
            let Some(body) = method.body.clone() else {
                return standalone(candidate, outcome, DiagCode::LocalClassHostFailed, illegal);
            };
            if method.stub.is_some() {
                return standalone(candidate, outcome, DiagCode::LocalClassHostFailed, illegal);
            }
            (
                body,
                method
                    .info
                    .flags
                    .contains(crate::model::AccessFlags::STATIC),
            )
        }
        HostSlot::StaticInit => {
            let Some(body) = host_decl.static_init.clone() else {
                return standalone(candidate, outcome, DiagCode::LocalClassHostFailed, illegal);
            };
            (body, true)
        }
    };

    let kind = match self_entry(&class).and_then(|entry| entry.inner_name.clone()) {
        Some(name) => {
            if !is_identifier(&name) {
                return standalone(candidate, outcome, DiagCode::StandaloneIllegal, illegal);
            }
            ClassKind::Local
        }
        None => ClassKind::Anonymous,
    };
    let call_sites = if enclosing.method.is_some() {
        collect_call_sites(&body, &decl_name)
    } else {
        let mut sites = Vec::new();
        collect_call_sites_decl(&host_decl, &decl_name, &mut sites);
        sites
    };
    // ADR 0015 §8 (v0.3): a base that wants a foreign enclosing instance has no
    // source form, inline or standalone. Decide that before the inline shape
    // checks so a second use point cannot turn it into a tier-4 fallback.
    if kind == ClassKind::Anonymous
        && anonymous_foreign_outer(&class, &candidate.decl, &call_sites, host_is_static)
    {
        return standalone(candidate, outcome, DiagCode::StandaloneIllegal, illegal);
    }
    if kind == ClassKind::Local && !local_inline_legal(&class, &candidate.decl) {
        return standalone(candidate, outcome, DiagCode::StandaloneIllegal, illegal);
    }
    if kind == ClassKind::Anonymous && !anonymous_shape(&class, &decl_name, &call_sites) {
        return standalone(
            candidate,
            outcome,
            DiagCode::AnonymousShapeDiverged,
            illegal,
        );
    }
    // Java 8 local and anonymous class bodies may not declare static members
    // or a static initializer (except constant variables); such a class has no
    // inline source form, whichever kind it is (ADR 0015 §7).
    if has_static_members(&class) {
        return standalone(
            candidate,
            outcome,
            DiagCode::AnonymousShapeDiverged,
            illegal,
        );
    }

    let mode = if kind == ClassKind::Anonymous {
        candidate.decl.kind = ClassKind::Anonymous;
        candidate.decl.inner_name = None;
        candidate.decl.standalone = false;
        let Some(mode) = insert_anonymous(
            unit,
            outcome,
            candidate,
            &decl_name,
            &host_name,
            host_slot,
            &body,
            &call_sites,
            host_is_static,
        ) else {
            return standalone(
                candidate,
                outcome,
                DiagCode::AnonymousShapeDiverged,
                illegal,
            );
        };
        mode
    } else {
        let folded = fold_captures(
            &mut candidate.decl,
            &class,
            &body,
            &call_sites,
            &decl_name,
            host_is_static,
        );
        let (mode, bindings, capture_params) = match folded {
            Some(folded) => folded,
            // ADR 0035 §2: a class that must not fall back standalone can keep
            // its synthetic capture members (tier 1) instead of failing.
            None if illegal.contains(&decl_name) => (FoldMode::Snapshot, Vec::new(), Vec::new()),
            None => return standalone(candidate, outcome, DiagCode::CaptureDiverged, illegal),
        };
        candidate.decl.captures = bindings;
        candidate.decl.kind = ClassKind::Local;
        candidate.decl.inner_name = self_entry(&class).and_then(|entry| entry.inner_name.clone());
        candidate.decl.standalone = false;
        if !insert_local_class(
            unit,
            outcome,
            candidate,
            &decl_name,
            &host_name,
            host_slot,
            if mode == FoldMode::Clean {
                &capture_params
            } else {
                &[]
            },
        ) {
            return standalone(
                candidate,
                outcome,
                DiagCode::AnonymousShapeDiverged,
                illegal,
            );
        }
        mode
    };
    if mode == FoldMode::Snapshot {
        outcome.diags.push(
            DiagError::new(
                Stage::Emit,
                DiagCode::CaptureDiverged,
                format!(
                    "{} keeps a snapshot of a captured value: the source cannot be repeated safely",
                    decl_name.source_name()
                ),
            )
            .with_subject(decl_name.as_str()),
        );
    }
    Placement::Inline
}

/// ADR 0015 §8 (v0.3): an anonymous class whose base is a non-static member
/// class takes the caller's own enclosing instance as the invisible first base
/// constructor argument, so only `new Base(visible) { ... }` is expressible.
/// `other.new Inner(...) { ... }` passes a foreign instance: it cannot be
/// inlined and cannot be written as a standalone class either (the base
/// constructor still wants that instance and standalone `super(...)` cannot
/// name it), so it is tier 5 `StandaloneIllegal`.
fn anonymous_foreign_outer(
    class: &ClassFile,
    decl: &ClassDecl,
    sites: &[Vec<Expr>],
    host_is_static: bool,
) -> bool {
    let Some(base) = anonymous_base(class) else {
        return false;
    };
    if !crate::model::nest_plan(class).is_non_static_member(&base) {
        return false;
    }
    let Some(site) = sites.first() else {
        return false;
    };
    let Some(ctor) = decl
        .methods
        .iter()
        .find(|method| &*method.info.name == "<init>")
    else {
        return false;
    };
    let Some(body) = ctor.body.as_ref() else {
        return false;
    };
    let Some((_, super_args, _)) = anonymous_parts(class, body) else {
        return false;
    };
    let Some(first) = super_args.first() else {
        return false;
    };
    let mut slots = Vec::new();
    let mut slot = 1u16;
    for param in &ctor.info.desc.params {
        slots.push(slot);
        slot = slot.saturating_add(param.slot_width());
    }
    let arg = substitute_direct(first, &slots, site);
    let own = match &arg.kind {
        ExprKind::Local(local) => local.version == 0 && is_host_this(local, host_is_static),
        ExprKind::OuterThis { .. } => true,
        _ => false,
    };
    !own
}

/// ADR 0020 §2: the host method is a lambda body when `EnclosingMethod`
/// names the `implMethod` of some `invokedynamic` site in the host class. The
/// `lambda$` prefix is only the documented fallback for a rejected/absent
/// site, never the primary judge.
fn is_lambda_host(
    lambda_hosts: &BTreeSet<ImplMethod>,
    host: &ClassRef,
    name: &Arc<str>,
    desc: &MethodDescriptor,
) -> bool {
    if name.starts_with("lambda$") {
        return true;
    }
    lambda_hosts.contains(&ImplMethod {
        owner: host.clone(),
        name: name.clone(),
        desc: desc.to_string(),
    })
}

/// The class's `super(...)` head carried a trailing accessor marker
/// (`<top-level>$<digits>`, same top-level as the base): `nest` trimmed it,
/// which is only legal inside the nest. A standalone top-level class cannot
/// reach the base's private constructor, so the fallback is tier 5 (ADR 0012
/// §7 / ADR 0015 §8 v0.3).
fn accessor_head_trimmed(class: &ClassFile) -> bool {
    let Some(base) = class.super_class.as_ref() else {
        return false;
    };
    class
        .methods
        .iter()
        .filter(|method| &*method.name == "<init>")
        .filter_map(|method| method.code.as_ref())
        .any(|code| {
            code.instrs.iter().any(|instruction| {
                matches!(
                    &instruction.op,
                    crate::model::Instr::Invoke {
                        kind: crate::model::InvokeKind::Special,
                        owner,
                        name,
                        desc,
                    } if &**name == "<init>"
                        && owner == base
                        && desc
                            .params
                            .last()
                            .is_some_and(|param| crate::nest::accessor_marker(param, base))
                )
            })
        })
}

fn standalone(
    candidate: &mut LocalCandidate,
    outcome: &mut LocalOutcome,
    code: DiagCode,
    illegal: &BTreeSet<ClassRef>,
) -> Placement {
    // ADR 0015 §8 (v0.3): a class whose base constructor needed an accessor
    // marker cannot be written as a same-package top-level class — the private
    // constructor is not reachable from outside the nest, and the standalone
    // form cannot change the marker type to `Object` either. `nest` already
    // trimmed the marker for the inlined form, so the fallback is tier 5.
    let trimmed = accessor_head_trimmed(&candidate.class);
    let fatal =
        if trimmed || code == DiagCode::StandaloneIllegal || illegal.contains(&candidate.decl.name)
        {
            DiagCode::StandaloneIllegal
        } else {
            code
        };
    outcome.diags.push(
        DiagError::new(
            Stage::Emit,
            fatal,
            degraded_message(fatal, &candidate.decl.name),
        )
        .with_subject(candidate.decl.name.as_str()),
    );
    if fatal == DiagCode::StandaloneIllegal {
        Placement::Failed(fatal)
    } else {
        Placement::Standalone
    }
}

fn degraded_message(code: DiagCode, class: &ClassRef) -> String {
    match code {
        DiagCode::CaptureDiverged => format!(
            "{} keeps its synthetic capture fields/parameters: a captured value cannot be repeated safely",
            class.source_name()
        ),
        DiagCode::LocalClassInLambda => format!(
            "{} lives in a lambda body; v0.2 writes it as a same-package top-level class instead of inlining",
            class.source_name()
        ),
        DiagCode::LocalAnonEscaped => format!(
            "{} escapes its host unit and is promoted to a same-package top-level class",
            class.source_name()
        ),
        DiagCode::LocalClassHostFailed => format!(
            "{} host method failed; the class is written as a same-package top-level class",
            class.source_name()
        ),
        DiagCode::StandaloneIllegal => format!(
            "{} cannot be written as a same-package top-level class",
            class.source_name()
        ),
        _ => format!(
            "{} has no inline shape and is written as a same-package top-level class",
            class.source_name()
        ),
    }
}

/// ADR 0015 §7 transitive promotion: a standalone class may only name a local
/// or anonymous type that is promoted with it. A chain link that cannot be a
/// same-package top-level class fails the whole chain; a link that is only
/// illegal because of a rejected parent stays illegal.
fn illegal_standalone(
    ordered: &[(usize, String, LocalCandidate)],
    host_meta: &BTreeMap<ClassRef, ClassFile>,
    forced: &BTreeMap<String, DiagCode>,
) -> StandaloneLegality {
    let not_self_contained: BTreeSet<ClassRef> = ordered
        .iter()
        .filter(|(_, _, candidate)| !standalone_self_contained(&candidate.decl, host_meta))
        .map(|(_, _, candidate)| candidate.decl.name.clone())
        .collect();
    let mut illegal: BTreeSet<ClassRef> = BTreeSet::new();
    loop {
        let mut changed = false;
        for (_, _, candidate) in ordered {
            let name = &candidate.decl.name;
            if illegal.contains(name) {
                continue;
            }
            let bad_name = self_entry(&candidate.class)
                .and_then(|entry| entry.inner_name.as_ref())
                .is_some_and(|inner| !is_identifier(inner));
            let bad_super = candidate.decl.super_.as_ref().is_some_and(|super_| {
                if is_local_like(super_) {
                    !forced.contains_key(super_.as_str()) || illegal.contains(super_)
                } else {
                    host_meta.get(super_).is_some_and(|meta| {
                        meta.inner_classes.iter().any(|entry| {
                            &entry.inner == super_
                                && entry.outer.is_some()
                                && !entry.flags.contains(AccessFlags::STATIC)
                        })
                    })
                }
            });
            if bad_name || bad_super || not_self_contained.contains(name) {
                illegal.insert(name.clone());
                changed = true;
            }
        }
        if !changed {
            return StandaloneLegality {
                illegal,
                not_self_contained,
            };
        }
    }
}

fn decl_uses_class(decl: &ClassDecl, target: &ClassRef) -> bool {
    if class_level_uses(decl, target) {
        return true;
    }
    for field in &decl.fields {
        if let Some(init) = &field.init {
            if expr_uses_class(&init.expr, target) {
                return true;
            }
        }
    }
    for method in &decl.methods {
        if let Some(body) = &method.body {
            if stmt_uses_class(&body.root, target) {
                return true;
            }
        }
    }
    if let Some(initializer) = &decl.initializer {
        if stmt_uses_class(&initializer.root, target) {
            return true;
        }
    }
    if let Some(static_init) = &decl.static_init {
        if stmt_uses_class(&static_init.root, target) {
            return true;
        }
    }
    for constant in &decl.enum_constants {
        if constant.args.iter().any(|arg| expr_uses_class(arg, target))
            || constant
                .body
                .as_ref()
                .is_some_and(|body| decl_uses_class(body, target))
        {
            return true;
        }
    }
    for inner in &decl.inner {
        if decl_uses_class(inner, target) {
            return true;
        }
    }
    false
}

fn anonymous_shape(class: &ClassFile, name: &ClassRef, call_sites: &[Vec<Expr>]) -> bool {
    // A local/anonymous base is a same-package top-level class of its own, so
    // the host body can never spell `new Base(args) { ... }` with it: the
    // class keeps its single constructor (and its capture fields) instead
    // (ADR 0015 §7). This is the same tier as multiple use points.
    if anonymous_base(class).is_some_and(|base| is_local_like(&base)) {
        return false;
    }
    let ctors = class
        .methods
        .iter()
        .filter(|method| &*method.name == "<init>")
        .count();
    if ctors != 1 || call_sites.len() != 1 {
        return false;
    }
    let base_ok = if class.interfaces.is_empty() {
        class.super_class.is_some()
    } else if class.interfaces.len() == 1 {
        class
            .super_class
            .as_ref()
            .is_none_or(|super_| super_.as_str() == "java/lang/Object")
    } else {
        false
    };
    let _ = name;
    base_ok
}

fn has_static_members(class: &ClassFile) -> bool {
    class.methods.iter().any(|method| {
        &*method.name == "<clinit>"
            || (method.flags.contains(AccessFlags::STATIC) && &*method.name != "<clinit>")
    }) || class
        .fields
        .iter()
        .any(|field| field.flags.contains(AccessFlags::STATIC) && field.constant.is_none())
}

/// ADR 0015 §8 (#94): the escape scope is two layers — `unit.root` and the
/// member declarations folded into it (`root.inner`). A local class declared in
/// a method body is not a third layer: naming it there is legal whether it is
/// inlined or written as a same-package top-level class.
fn class_level_escape(root: &ClassDecl, target: &ClassRef) -> bool {
    class_level_uses(root, target)
        || root
            .inner
            .iter()
            .any(|inner| class_level_escape(inner, target))
}

/// The class-level print face of one declaration: header (`extends` /
/// `implements`), field types, method parameter/return/`throws` types — never
/// a method body, and never a parameter the renderer does not print (`elided`
/// leading outer-instance parameters and a kept accessor constructor's trailing
/// marker).
fn class_level_uses(decl: &ClassDecl, target: &ClassRef) -> bool {
    let class_params = class_sig_of(decl)
        .map(|sig| sig.type_params)
        .unwrap_or_default();
    if decl.fields.iter().any(|field| {
        type_ref_has_class(&field.info.desc, target)
            || field_sig_of(field, &class_params).is_some_and(|sig| sig_has_class(&sig, target))
    }) {
        return true;
    }
    if decl.interfaces.iter().any(|class| class == target) || decl.super_.as_ref() == Some(target) {
        return true;
    }
    if let Some(sig) = class_sig_of(decl) {
        if sig.type_params.iter().any(|param| {
            param
                .bounds
                .iter()
                .any(|bound| sig_has_class(bound, target))
        }) || sig_has_class(&sig.super_, target)
            || sig
                .interfaces
                .iter()
                .any(|iface| sig_has_class(iface, target))
        {
            return true;
        }
    }
    decl.methods
        .iter()
        .any(|method| method_class_level_uses(method, decl, &class_params, target))
}

fn method_class_level_uses(
    method: &MethodDecl,
    class: &ClassDecl,
    class_params: &[signature::TypeParam],
    target: &ClassRef,
) -> bool {
    let is_constructor = &*method.info.name == "<init>";
    let offset = signature_offset(method, class);
    let visible = usize::from(method.elided_params);
    let marker = method
        .accessor_marker
        .then(|| method.info.desc.params.len().saturating_sub(1));
    let sig = method_sig_of(method, class, class_params);
    if let Some(sig) = &sig {
        if sig.type_params.iter().any(|param| {
            param
                .bounds
                .iter()
                .any(|bound| sig_has_class(bound, target))
        }) {
            return true;
        }
        let ret_printed = !is_constructor
            || !matches!(&sig.ret, TypeSig::Primitive(crate::model::Primitive::Void));
        if ret_printed && sig_has_class(&sig.ret, target) {
            return true;
        }
        for (index, param) in method.info.desc.params.iter().enumerate() {
            if index < visible || Some(index) == marker {
                continue;
            }
            if index < offset {
                if type_ref_has_class(param, target) {
                    return true;
                }
            } else if let Some(ty) = sig.params.get(index - offset) {
                if sig_has_class(ty, target) {
                    return true;
                }
            } else if type_ref_has_class(param, target) {
                return true;
            }
        }
        if !sig.throws.is_empty() {
            return sig.throws.iter().any(|ty| sig_has_class(ty, target));
        }
    } else {
        if !is_constructor && type_ref_has_class(&method.info.desc.ret, target) {
            return true;
        }
        for (index, param) in method.info.desc.params.iter().enumerate() {
            if index < visible || Some(index) == marker {
                continue;
            }
            if type_ref_has_class(param, target) {
                return true;
            }
        }
    }
    method.info.exceptions.iter().any(|class| class == target)
}

fn class_sig_of(decl: &ClassDecl) -> Option<signature::ClassSig> {
    let raw = decl.signature.as_ref()?;
    let sig = signature::parse_class(raw.as_str()).ok()?;
    signature::validate_class(&sig, decl.super_.as_ref(), &decl.interfaces).then_some(sig)
}

fn field_sig_of(field: &FieldDecl, class_params: &[signature::TypeParam]) -> Option<TypeSig> {
    let raw = field.info.signature.as_ref()?;
    let sig = signature::parse_field(raw.as_str()).ok()?;
    signature::validate_field(&sig, &field.info.desc, class_params).then_some(sig)
}

fn signature_offset(method: &MethodDecl, class: &ClassDecl) -> usize {
    if class.flags.contains(AccessFlags::ENUM) && &*method.info.name == "<init>" {
        2
    } else {
        0
    }
}

fn visible_descriptor(desc: &MethodDescriptor, elided: usize) -> MethodDescriptor {
    MethodDescriptor {
        params: desc.params.iter().skip(elided).cloned().collect(),
        ret: desc.ret.clone(),
    }
}

fn method_sig_of(
    method: &MethodDecl,
    class: &ClassDecl,
    class_params: &[signature::TypeParam],
) -> Option<signature::MethodSig> {
    let raw = method.info.signature.as_ref()?;
    let sig = signature::parse_method(raw.as_str()).ok()?;
    let visible_desc = visible_descriptor(&method.info.desc, signature_offset(method, class));
    signature::validate_method(&sig, &visible_desc, class_params).then_some(sig)
}

fn type_ref_has_class(ty: &TypeRef, target: &ClassRef) -> bool {
    match ty {
        TypeRef::Class(class) => class == target,
        TypeRef::Array(element, _) => type_ref_has_class(element, target),
        TypeRef::Intersection(types) => types.iter().any(|ty| type_ref_has_class(ty, target)),
        TypeRef::Primitive(_) | TypeRef::Unknown => false,
    }
}

fn sig_class_binary(class: &signature::ClassSigType) -> ClassRef {
    let mut name = String::new();
    for (index, segment) in class.segments.iter().enumerate() {
        if index > 0 {
            name.push('$');
        }
        name.push_str(&segment.name);
    }
    ClassRef::new(name)
}

fn sig_has_class(ty: &TypeSig, target: &ClassRef) -> bool {
    match ty {
        TypeSig::Primitive(_) | TypeSig::Var(_) => false,
        TypeSig::Array(element) => sig_has_class(element, target),
        TypeSig::Class(class) => {
            let binary = sig_class_binary(class);
            if binary.as_str() != "" && &binary == target {
                return true;
            }
            class
                .args
                .iter()
                .chain(
                    class
                        .segments
                        .iter()
                        .flat_map(|segment| segment.args.iter()),
                )
                .any(|arg| type_arg_has_class(arg, target))
        }
    }
}

fn type_arg_has_class(arg: &TypeArg, target: &ClassRef) -> bool {
    match arg {
        TypeArg::Any => false,
        TypeArg::Exact(ty) | TypeArg::Extends(ty) | TypeArg::Super(ty) => sig_has_class(ty, target),
    }
}

/// ADR 0035 §1: an independent fallback class may only print names visible from
/// a same-package top-level class. A `private` member anywhere on a referenced
/// type's `InnerClasses` enclosing chain breaks that; missing metadata is
/// fail-open (an external type).
fn class_ref_blocked(class: &ClassRef, host_meta: &BTreeMap<ClassRef, ClassFile>) -> bool {
    let mut current = class.clone();
    let mut seen = BTreeSet::new();
    loop {
        if !seen.insert(current.clone()) {
            return false;
        }
        let entry = host_meta
            .get(&current)
            .and_then(|meta| {
                meta.inner_classes
                    .iter()
                    .find(|entry| entry.inner == current)
            })
            .or_else(|| {
                host_meta.values().find_map(|meta| {
                    meta.inner_classes
                        .iter()
                        .find(|entry| entry.inner == current)
                })
            });
        let Some(entry) = entry else {
            return false;
        };
        if entry.flags.contains(AccessFlags::PRIVATE) {
            return true;
        }
        let Some(outer) = &entry.outer else {
            return false;
        };
        current = outer.clone();
    }
}

fn type_ref_blocked(ty: &TypeRef, host_meta: &BTreeMap<ClassRef, ClassFile>) -> bool {
    match ty {
        TypeRef::Class(class) => class_ref_blocked(class, host_meta),
        TypeRef::Array(element, _) => type_ref_blocked(element, host_meta),
        TypeRef::Intersection(types) => types.iter().any(|ty| type_ref_blocked(ty, host_meta)),
        TypeRef::Primitive(_) | TypeRef::Unknown => false,
    }
}

fn sig_type_blocked(ty: &TypeSig, host_meta: &BTreeMap<ClassRef, ClassFile>) -> bool {
    match ty {
        TypeSig::Primitive(_) | TypeSig::Var(_) => false,
        TypeSig::Array(element) => sig_type_blocked(element, host_meta),
        TypeSig::Class(class) => {
            let binary = sig_class_binary(class);
            if binary.as_str() != "" && class_ref_blocked(&binary, host_meta) {
                return true;
            }
            class
                .args
                .iter()
                .chain(
                    class
                        .segments
                        .iter()
                        .flat_map(|segment| segment.args.iter()),
                )
                .any(|arg| match arg {
                    TypeArg::Any => false,
                    TypeArg::Exact(ty) | TypeArg::Extends(ty) | TypeArg::Super(ty) => {
                        sig_type_blocked(ty, host_meta)
                    }
                })
        }
    }
}

fn type_params_blocked(
    params: &[signature::TypeParam],
    host_meta: &BTreeMap<ClassRef, ClassFile>,
) -> bool {
    params.iter().any(|param| {
        param
            .bounds
            .iter()
            .any(|bound| sig_type_blocked(bound, host_meta))
    })
}

fn standalone_self_contained(decl: &ClassDecl, host_meta: &BTreeMap<ClassRef, ClassFile>) -> bool {
    let mut class_params = Vec::new();
    if let Some(raw) = &decl.signature {
        if let Ok(sig) = signature::parse_class(raw.as_str()) {
            if signature::validate_class(&sig, decl.super_.as_ref(), &decl.interfaces) {
                if !signature::class_sig_vars_in_scope(&sig) {
                    return false;
                }
                if type_params_blocked(&sig.type_params, host_meta)
                    || sig_type_blocked(&sig.super_, host_meta)
                    || sig
                        .interfaces
                        .iter()
                        .any(|iface| sig_type_blocked(iface, host_meta))
                {
                    return false;
                }
                class_params = sig.type_params;
            }
        }
    }
    if decl
        .super_
        .as_ref()
        .is_some_and(|class| class_ref_blocked(class, host_meta))
        || decl
            .interfaces
            .iter()
            .any(|class| class_ref_blocked(class, host_meta))
    {
        return false;
    }
    for field in &decl.fields {
        if type_ref_blocked(&field.info.desc, host_meta) {
            return false;
        }
        if let Some(sig) = field_sig_of(field, &class_params) {
            if !signature::field_sig_vars_in_scope(&sig, &class_params)
                || sig_type_blocked(&sig, host_meta)
            {
                return false;
            }
        }
        if let Some(init) = &field.init {
            if !expr_self_contained(
                &init.expr,
                &init.types,
                &decl.name,
                &decl.captures,
                host_meta,
            ) {
                return false;
            }
        }
    }
    for method in &decl.methods {
        if !method_self_contained(method, decl, &class_params, host_meta) {
            return false;
        }
        if method.stub.is_none() {
            if let Some(body) = &method.body {
                if !body_self_contained(body, &decl.name, &class_params, &decl.captures, host_meta)
                {
                    return false;
                }
            }
        }
    }
    if let Some(body) = &decl.initializer {
        if !body_self_contained(body, &decl.name, &class_params, &decl.captures, host_meta) {
            return false;
        }
    }
    if let Some(body) = &decl.static_init {
        if !body_self_contained(body, &decl.name, &class_params, &decl.captures, host_meta) {
            return false;
        }
    }
    for binding in &decl.captures {
        if !expr_self_contained(&binding.source, &binding.types, &decl.name, &[], host_meta) {
            return false;
        }
    }
    for inner in &decl.inner {
        if !standalone_self_contained(inner, host_meta) {
            return false;
        }
    }
    for constant in &decl.enum_constants {
        for arg in &constant.args {
            if !expr_self_contained(arg, &constant.types, &decl.name, &[], host_meta) {
                return false;
            }
        }
        if let Some(body) = &constant.body {
            if !standalone_self_contained(body, host_meta) {
                return false;
            }
        }
    }
    true
}

fn method_self_contained(
    method: &MethodDecl,
    class: &ClassDecl,
    class_params: &[signature::TypeParam],
    host_meta: &BTreeMap<ClassRef, ClassFile>,
) -> bool {
    let is_constructor = &*method.info.name == "<init>";
    let offset = signature_offset(method, class);
    let visible = usize::from(method.elided_params);
    let marker = method
        .accessor_marker
        .then(|| method.info.desc.params.len().saturating_sub(1));
    let sig = method_sig_of(method, class, class_params);
    if let Some(sig) = &sig {
        if visible == 0
            && marker.is_none()
            && !signature::method_sig_vars_in_scope(sig, class_params)
        {
            return false;
        }
        let mut params = sig.type_params.clone();
        params.extend_from_slice(class_params);
        if sig.type_params.iter().any(|param| {
            param.bounds.iter().any(|bound| {
                !signature::vars_in_scope(bound, &params) || sig_type_blocked(bound, host_meta)
            })
        }) {
            return false;
        }
        if type_params_blocked(class_params, host_meta) {
            return false;
        }
        let ret_printed = !is_constructor
            || !matches!(&sig.ret, TypeSig::Primitive(crate::model::Primitive::Void));
        if ret_printed
            && (!signature::vars_in_scope(&sig.ret, &params)
                || sig_type_blocked(&sig.ret, host_meta))
        {
            return false;
        }
        for (index, param) in method.info.desc.params.iter().enumerate() {
            if index < visible || Some(index) == marker {
                continue;
            }
            if index < offset {
                if type_ref_blocked(param, host_meta) {
                    return false;
                }
            } else if let Some(ty) = sig.params.get(index - offset) {
                if !signature::vars_in_scope(ty, &params) || sig_type_blocked(ty, host_meta) {
                    return false;
                }
            } else if type_ref_blocked(param, host_meta) {
                return false;
            }
        }
        if !sig.throws.is_empty() {
            if sig
                .throws
                .iter()
                .any(|ty| !signature::vars_in_scope(ty, &params) || sig_type_blocked(ty, host_meta))
            {
                return false;
            }
        } else if method
            .info
            .exceptions
            .iter()
            .any(|class| class_ref_blocked(class, host_meta))
        {
            return false;
        }
    } else {
        if !is_constructor && type_ref_blocked(&method.info.desc.ret, host_meta) {
            return false;
        }
        for (index, param) in method.info.desc.params.iter().enumerate() {
            if index < visible || Some(index) == marker {
                continue;
            }
            if type_ref_blocked(param, host_meta) {
                return false;
            }
        }
        if method
            .info
            .exceptions
            .iter()
            .any(|class| class_ref_blocked(class, host_meta))
        {
            return false;
        }
    }
    true
}

fn local_type_blocked(
    body: &Body,
    ty: crate::ir::table::TypeVarId,
    class_params: &[signature::TypeParam],
    host_meta: &BTreeMap<ClassRef, ClassFile>,
) -> bool {
    let resolved = body.types.resolved(ty);
    if type_ref_blocked(&resolved, host_meta) {
        return true;
    }
    if let Some(raw) = body.types.get(ty).and_then(|var| var.signature.as_ref()) {
        if let Ok(sig) = signature::parse_field(raw.as_str()) {
            if signature::validate_field(&sig, &resolved, class_params)
                && (!signature::field_sig_vars_in_scope(&sig, class_params)
                    || sig_type_blocked(&sig, host_meta))
            {
                return true;
            }
        }
    }
    false
}

fn body_self_contained(
    body: &Body,
    class_name: &ClassRef,
    class_params: &[signature::TypeParam],
    captures: &[CaptureBinding],
    host_meta: &BTreeMap<ClassRef, ClassFile>,
) -> bool {
    stmt_self_contained(
        &body.root,
        body,
        class_name,
        class_params,
        captures,
        host_meta,
    )
}

fn stmt_self_contained(
    stmt: &Stmt,
    body: &Body,
    class_name: &ClassRef,
    class_params: &[signature::TypeParam],
    captures: &[CaptureBinding],
    host_meta: &BTreeMap<ClassRef, ClassFile>,
) -> bool {
    let expr_ok =
        |expr: &Expr| expr_self_contained(expr, &body.types, class_name, captures, host_meta);
    match stmt {
        Stmt::Seq(stmts) => stmts.iter().all(|stmt| {
            stmt_self_contained(stmt, body, class_name, class_params, captures, host_meta)
        }),
        Stmt::VarDecl { ty, init, .. } => {
            !local_type_blocked(body, *ty, class_params, host_meta)
                && init.as_ref().is_none_or(expr_ok)
        }
        Stmt::Assign { target, value, .. } => {
            lvalue_self_contained(target, body, class_name, captures, host_meta) && expr_ok(value)
        }
        Stmt::CtorCall { args, .. } => args.iter().all(expr_ok),
        Stmt::Expr(expr) | Stmt::Return(Some(expr)) | Stmt::Throw(expr) => expr_ok(expr),
        Stmt::Assert { cond, detail } => expr_ok(cond) && detail.as_ref().is_none_or(expr_ok),
        Stmt::If { cond, then_, else_ } => {
            expr_ok(cond)
                && stmt_self_contained(then_, body, class_name, class_params, captures, host_meta)
                && else_.as_ref().is_none_or(|else_| {
                    stmt_self_contained(else_, body, class_name, class_params, captures, host_meta)
                })
        }
        Stmt::Switch {
            selector,
            cases,
            default,
        } => {
            expr_ok(selector)
                && cases.iter().all(|case| {
                    case.body.iter().all(|stmt| {
                        stmt_self_contained(
                            stmt,
                            body,
                            class_name,
                            class_params,
                            captures,
                            host_meta,
                        )
                    })
                })
                && default.as_deref().is_none_or(|default| {
                    stmt_self_contained(
                        default,
                        body,
                        class_name,
                        class_params,
                        captures,
                        host_meta,
                    )
                })
        }
        Stmt::While {
            cond,
            body: loop_body,
        } => {
            expr_ok(cond)
                && stmt_self_contained(
                    loop_body,
                    body,
                    class_name,
                    class_params,
                    captures,
                    host_meta,
                )
        }
        Stmt::DoWhile {
            body: loop_body,
            cond,
        } => {
            stmt_self_contained(
                loop_body,
                body,
                class_name,
                class_params,
                captures,
                host_meta,
            ) && expr_ok(cond)
        }
        Stmt::For {
            init,
            cond,
            update,
            body: loop_body,
        } => {
            init.iter().all(|stmt| {
                stmt_self_contained(stmt, body, class_name, class_params, captures, host_meta)
            }) && cond.as_ref().is_none_or(expr_ok)
                && update.iter().all(|stmt| {
                    stmt_self_contained(stmt, body, class_name, class_params, captures, host_meta)
                })
                && stmt_self_contained(
                    loop_body,
                    body,
                    class_name,
                    class_params,
                    captures,
                    host_meta,
                )
        }
        Stmt::ForEach {
            ty,
            iterable,
            body: loop_body,
            ..
        } => {
            !local_type_blocked(body, *ty, class_params, host_meta)
                && expr_ok(iterable)
                && stmt_self_contained(
                    loop_body,
                    body,
                    class_name,
                    class_params,
                    captures,
                    host_meta,
                )
        }
        Stmt::Try {
            resources,
            body: try_body,
            catches,
            finally_,
        } => {
            resources.iter().all(|resource| {
                !local_type_blocked(body, resource.ty, class_params, host_meta)
                    && expr_ok(&resource.init)
            }) && stmt_self_contained(
                try_body,
                body,
                class_name,
                class_params,
                captures,
                host_meta,
            ) && catches.iter().all(|clause| {
                let kinds_ok = match &clause.kinds {
                    crate::ir::region::CatchKinds::Any => true,
                    crate::ir::region::CatchKinds::Types(classes) => classes
                        .iter()
                        .all(|class| !class_ref_blocked(class, host_meta)),
                };
                kinds_ok
                    && stmt_self_contained(
                        &clause.body,
                        body,
                        class_name,
                        class_params,
                        captures,
                        host_meta,
                    )
            }) && finally_.as_deref().is_none_or(|finally_| {
                stmt_self_contained(
                    finally_,
                    body,
                    class_name,
                    class_params,
                    captures,
                    host_meta,
                )
            })
        }
        Stmt::Labeled { body: labeled, .. } => {
            stmt_self_contained(labeled, body, class_name, class_params, captures, host_meta)
        }
        Stmt::MonitorEnter(expr) | Stmt::MonitorExit(expr) => expr_ok(expr),
        Stmt::Synchronized {
            lock,
            body: sync_body,
        } => {
            expr_ok(lock)
                && stmt_self_contained(
                    sync_body,
                    body,
                    class_name,
                    class_params,
                    captures,
                    host_meta,
                )
        }
        Stmt::LocalClass(class) => standalone_self_contained(class, host_meta),
        Stmt::Break(_) | Stmt::Continue(_) | Stmt::Return(None) | Stmt::Empty => true,
    }
}

fn lvalue_self_contained(
    target: &LValue,
    body: &Body,
    class_name: &ClassRef,
    captures: &[CaptureBinding],
    host_meta: &BTreeMap<ClassRef, ClassFile>,
) -> bool {
    match target {
        LValue::Local(_) => true,
        LValue::Field {
            target,
            owner,
            is_static,
            ..
        } => {
            (!*is_static || !class_ref_blocked(owner, host_meta))
                && target.as_ref().is_none_or(|target| {
                    expr_self_contained(target, &body.types, class_name, captures, host_meta)
                })
        }
        LValue::Array { array, index } => {
            expr_self_contained(array, &body.types, class_name, captures, host_meta)
                && expr_self_contained(index, &body.types, class_name, captures, host_meta)
        }
    }
}

fn enclosing_class_ref(current: &ClassRef, level: u32) -> ClassRef {
    let name = current.as_str();
    let (package, simple) = match name.rfind('/') {
        Some(index) => (&name[..=index], &name[index + 1..]),
        None => ("", name),
    };
    let mut segments = simple.split('$');
    let mut out = String::from(package);
    if let Some(first) = segments.next() {
        out.push_str(first);
    }
    for _ in 0..level {
        match segments.next() {
            Some(segment) => {
                out.push('$');
                out.push_str(segment);
            }
            None => break,
        }
    }
    ClassRef::new(out)
}

#[allow(clippy::too_many_arguments)]
fn expr_self_contained(
    expr: &Expr,
    types: &TypeTable,
    class_name: &ClassRef,
    captures: &[CaptureBinding],
    host_meta: &BTreeMap<ClassRef, ClassFile>,
) -> bool {
    let child = |expr: &Expr| expr_self_contained(expr, types, class_name, captures, host_meta);
    match &expr.kind {
        ExprKind::Const(crate::model::Constant::Class(ty)) => !type_ref_blocked(ty, host_meta),
        ExprKind::Const(_) | ExprKind::Local(_) => true,
        ExprKind::Capture { index } => captures.get(*index as usize).is_none_or(|binding| {
            expr_self_contained(&binding.source, &binding.types, class_name, &[], host_meta)
        }),
        ExprKind::OuterThis { level } => {
            !class_ref_blocked(&enclosing_class_ref(class_name, *level), host_meta)
        }
        ExprKind::FieldGet {
            target,
            owner,
            is_static,
            ..
        } => {
            (!*is_static || !class_ref_blocked(owner, host_meta))
                && target.as_deref().is_none_or(child)
        }
        ExprKind::ArrayLoad { array, index } => child(array) && child(index),
        ExprKind::Invoke {
            kind,
            owner,
            name,
            args,
            ..
        } => {
            if matches!(kind, crate::model::InvokeKind::Dynamic { .. }) {
                return true;
            }
            if *kind == crate::model::InvokeKind::Static && class_ref_blocked(owner, host_meta) {
                return false;
            }
            let _ = name;
            args.iter().all(child)
        }
        ExprKind::New(class) => !class_ref_blocked(class, host_meta),
        ExprKind::NewArray { elem, dims } => {
            !type_ref_blocked(elem, host_meta) && dims.iter().all(child)
        }
        ExprKind::ArrayInit { elem, values } => {
            !type_ref_blocked(elem, host_meta) && values.iter().all(child)
        }
        ExprKind::Cast { value, to } => !type_ref_blocked(to, host_meta) && child(value),
        ExprKind::BinOp { lhs, rhs, .. } => child(lhs) && child(rhs),
        ExprKind::UnOp { value, .. } => child(value),
        ExprKind::InstanceOf { value, ty } => !type_ref_blocked(ty, host_meta) && child(value),
        ExprKind::Length(value) => child(value),
        ExprKind::Ternary { cond, then_, else_ } => child(cond) && child(then_) && child(else_),
        ExprKind::Lambda {
            params,
            body,
            captures: values,
            anon,
        } => {
            let target_ok = anon.as_ref().is_none_or(|sam| {
                !type_ref_blocked(&types.resolved(expr.ty), host_meta)
                    && !type_ref_blocked(&sam.desc.ret, host_meta)
                    && sam
                        .desc
                        .params
                        .iter()
                        .all(|param| !type_ref_blocked(param, host_meta))
                    && params.iter().all(|param| {
                        body.vars
                            .get(*param)
                            .is_some_and(|info| !local_type_blocked(body, info.ty, &[], host_meta))
                    })
            });
            target_ok
                && values.iter().all(child)
                && stmt_self_contained(&body.root, body, class_name, &[], &[], host_meta)
        }
        ExprKind::MethodRef {
            form,
            owner,
            receiver,
            ..
        } => match form {
            crate::ir::value::MethodRefForm::Type | crate::ir::value::MethodRefForm::Ctor => {
                !class_ref_blocked(owner, host_meta)
            }
            crate::ir::value::MethodRefForm::Bound => receiver.as_deref().is_none_or(child),
            crate::ir::value::MethodRefForm::Super => true,
        },
        ExprKind::NewAnon { base, args, class } => {
            !class_ref_blocked(base, host_meta)
                && args.iter().all(child)
                && standalone_self_contained(class, host_meta)
        }
    }
}

fn self_entry(class: &ClassFile) -> Option<&crate::model::InnerClassEntry> {
    class
        .inner_classes
        .iter()
        .find(|entry| entry.inner == class.this_class)
}

/// ADR 0015 §3: an anonymous class has a self entry whose `inner_name` is 0;
/// a local class keeps its source name there.
fn is_anonymous(class: &ClassFile) -> bool {
    self_entry(class).is_none_or(|entry| entry.inner_name.is_none())
}

/// The declaration a candidate's output unit holds, anywhere in the tree:
/// folded members (`inner`), enum constant bodies, local classes in any method
/// body, `initializer` and `static_init`, and anonymous classes held by
/// `NewAnon` expressions. `batch` reuses it to sync a late placeholder from
/// the declaration back into the candidate's report (spec §7.2).
pub(crate) fn find_class<'a>(root: &'a ClassDecl, name: &str) -> Option<&'a ClassDecl> {
    if root.name.as_str() == name {
        return Some(root);
    }
    if let Some(found) = root.inner.iter().find_map(|inner| find_class(inner, name)) {
        return Some(found);
    }
    // A host may be an enum constant body: its methods are the host methods of
    // locals declared there (ADR 0021 §7).
    for constant in &root.enum_constants {
        if let Some(body) = &constant.body {
            if let Some(found) = find_class(body, name) {
                return Some(found);
            }
        }
    }
    for method in &root.methods {
        if let Some(body) = &method.body {
            if let Some(found) = find_class_in_stmt(&body.root, name) {
                return Some(found);
            }
            for expr in stmt_exprs(&body.root) {
                if let Some(found) = find_class_in_expr(expr, name) {
                    return Some(found);
                }
            }
        }
    }
    if let Some(init) = &root.initializer {
        if let Some(found) = find_class_in_stmt(&init.root, name) {
            return Some(found);
        }
    }
    if let Some(init) = &root.static_init {
        if let Some(found) = find_class_in_stmt(&init.root, name) {
            return Some(found);
        }
    }
    None
}

fn find_class_in_expr<'a>(expr: &'a Expr, name: &str) -> Option<&'a ClassDecl> {
    if let ExprKind::NewAnon { class, .. } = &expr.kind {
        if class.name.as_str() == name {
            return Some(class);
        }
        if let Some(found) = find_class(class, name) {
            return Some(found);
        }
    }
    for child in expr_children(expr) {
        if let Some(found) = find_class_in_expr(child, name) {
            return Some(found);
        }
    }
    None
}

/// A local class can sit in any statement slot (`if`, loop, `switch`, `try`,
/// a labeled block), so this walks every child statement, not just `Seq`/`If`.
fn find_class_in_stmt<'a>(stmt: &'a Stmt, name: &str) -> Option<&'a ClassDecl> {
    if let Stmt::LocalClass(class) = stmt {
        if class.name.as_str() == name {
            return Some(class);
        }
        if let Some(found) = find_class(class, name) {
            return Some(found);
        }
    }
    for expr in stmt_exprs(stmt) {
        if let Some(found) = find_class_in_expr(expr, name) {
            return Some(found);
        }
    }
    stmt_children(stmt)
        .into_iter()
        .find_map(|child| find_class_in_stmt(child, name))
}

/// A host class can be declared in any statement slot too (`if`, loop,
/// `switch`, `try`); walk every child, as [`find_class_in_stmt`] does.
fn scan_host_slot(decl: &ClassDecl, target: &ClassRef) -> Option<HostSlot> {
    if let Some(index) = decl.methods.iter().position(|method| {
        method
            .body
            .as_ref()
            .is_some_and(|body| stmt_uses_class(&body.root, target))
    }) {
        return Some(HostSlot::Method(index));
    }
    decl.static_init
        .as_ref()
        .is_some_and(|body| stmt_uses_class(&body.root, target))
        .then_some(HostSlot::StaticInit)
}

fn stmt_uses_class(stmt: &Stmt, target: &ClassRef) -> bool {
    if let Stmt::LocalClass(class) = stmt {
        if class.name == *target || decl_uses_class(class, target) {
            return true;
        }
    }
    stmt_exprs(stmt)
        .iter()
        .any(|expr| expr_uses_class(expr, target))
        || stmt_children(stmt)
            .iter()
            .any(|child| stmt_uses_class(child, target))
}

fn expr_uses_class(expr: &Expr, target: &ClassRef) -> bool {
    let mut found = match &expr.kind {
        ExprKind::New(class) => class == target,
        ExprKind::NewAnon { base, class, .. } => base == target || decl_uses_class(class, target),
        _ => false,
    };
    for_each_expr_child(expr, &mut |child| {
        if expr_uses_class(child, target) {
            found = true;
        }
    });
    found
}

/// Local classes can be inlined whenever the class body is legal Java 8 local
/// syntax; a non-static member base or a trimmed accessor head has no local
/// declaration form either (ADR 0015 §8 v0.3, N20).
fn local_inline_legal(class: &ClassFile, decl: &ClassDecl) -> bool {
    if accessor_head_trimmed(class) {
        return false;
    }
    let Some(super_) = decl.super_.as_ref() else {
        return true;
    };
    if is_local_like(super_) {
        return true;
    }
    !crate::model::nest_plan(class).is_non_static_member(super_)
}

/// Names bound inside a class declaration subtree: every `VarTable.name` and
/// every declared field name (ADR 0015 §5 #95). Inherited members are not
/// visited; that is the registered blind spot.
fn collect_decl_names(decl: &ClassDecl) -> (BTreeSet<String>, BTreeSet<String>) {
    let mut vars = BTreeSet::new();
    let mut fields = BTreeSet::new();
    collect_decl_names_into(decl, &mut vars, &mut fields);
    (vars, fields)
}

fn collect_decl_names_into(
    decl: &ClassDecl,
    vars: &mut BTreeSet<String>,
    fields: &mut BTreeSet<String>,
) {
    for field in &decl.fields {
        fields.insert(field.info.name.to_string());
        if let Some(init) = &field.init {
            collect_expr_class_names(&init.expr, vars, fields);
        }
    }
    for method in &decl.methods {
        if let Some(body) = &method.body {
            collect_body_class_names(body, vars, fields);
        }
    }
    if let Some(body) = &decl.initializer {
        collect_body_class_names(body, vars, fields);
    }
    if let Some(body) = &decl.static_init {
        collect_body_class_names(body, vars, fields);
    }
    for inner in &decl.inner {
        collect_decl_names_into(inner, vars, fields);
    }
    for constant in &decl.enum_constants {
        for arg in &constant.args {
            collect_expr_class_names(arg, vars, fields);
        }
        if let Some(body) = &constant.body {
            collect_decl_names_into(body, vars, fields);
        }
    }
}

fn collect_body_class_names(
    body: &Body,
    vars: &mut BTreeSet<String>,
    fields: &mut BTreeSet<String>,
) {
    for var in &body.vars.vars {
        if let Some(name) = &var.name {
            vars.insert(name.to_string());
        }
    }
    collect_stmt_class_names(&body.root, vars, fields);
}

fn collect_stmt_class_names(
    stmt: &Stmt,
    vars: &mut BTreeSet<String>,
    fields: &mut BTreeSet<String>,
) {
    if let Stmt::LocalClass(class) = stmt {
        collect_decl_names_into(class, vars, fields);
    }
    for expr in stmt_exprs(stmt) {
        collect_expr_class_names(expr, vars, fields);
    }
    for child in stmt_children(stmt) {
        collect_stmt_class_names(child, vars, fields);
    }
}

fn collect_expr_class_names(
    expr: &Expr,
    vars: &mut BTreeSet<String>,
    fields: &mut BTreeSet<String>,
) {
    if let ExprKind::NewAnon { class, .. } = &expr.kind {
        collect_decl_names_into(class, vars, fields);
    }
    for_each_expr_child(expr, &mut |child| {
        collect_expr_class_names(child, vars, fields)
    });
}

fn bare_local_name(expr: &Expr, vars: &VarTable) -> Option<String> {
    let ExprKind::Local(local) = &expr.kind else {
        return None;
    };
    let info = vars.get(*local)?;
    if info.is_this {
        return None;
    }
    info.name.as_ref().map(|name| name.to_string())
}

fn rename_decl_vars(
    decl: &mut ClassDecl,
    conflicting: &BTreeSet<String>,
    used: &mut BTreeSet<String>,
) {
    for field in &mut decl.fields {
        if let Some(init) = &mut field.init {
            rename_expr_nested(&mut init.expr, conflicting, used);
        }
    }
    for method in &mut decl.methods {
        if let Some(body) = &mut method.body {
            rename_body_vars(body, conflicting, used);
            rename_stmt_nested(&mut body.root, conflicting, used);
        }
    }
    if let Some(body) = &mut decl.initializer {
        rename_body_vars(body, conflicting, used);
        rename_stmt_nested(&mut body.root, conflicting, used);
    }
    if let Some(body) = &mut decl.static_init {
        rename_body_vars(body, conflicting, used);
        rename_stmt_nested(&mut body.root, conflicting, used);
    }
    for inner in &mut decl.inner {
        rename_decl_vars(inner, conflicting, used);
    }
    for constant in &mut decl.enum_constants {
        for arg in &mut constant.args {
            rename_expr_nested(arg, conflicting, used);
        }
        if let Some(body) = &mut constant.body {
            rename_decl_vars(body, conflicting, used);
        }
    }
}

fn rename_body_vars(body: &mut Body, conflicting: &BTreeSet<String>, used: &mut BTreeSet<String>) {
    let mut indices: Vec<usize> = body
        .vars
        .vars
        .iter()
        .enumerate()
        .filter(|(_, info)| {
            !info.is_this
                && info
                    .name
                    .as_deref()
                    .is_some_and(|name| conflicting.contains(name))
        })
        .map(|(index, _)| index)
        .collect();
    indices.sort_by_key(|index| {
        let info = &body.vars.vars[*index];
        (info.local.slot, info.local.version)
    });
    for index in indices {
        let Some(base) = body.vars.vars[index]
            .name
            .as_ref()
            .map(|name| name.to_string())
        else {
            continue;
        };
        let mut suffix = 2u32;
        let mut candidate = format!("{base}_{suffix}");
        while used.contains(&candidate) || !is_identifier(&candidate) {
            suffix = suffix.saturating_add(1);
            candidate = format!("{base}_{suffix}");
            if suffix > 10_000 {
                break;
            }
        }
        used.insert(candidate.clone());
        body.vars.vars[index].name = Some(Arc::from(candidate));
    }
}

fn rename_stmt_nested(
    stmt: &mut Stmt,
    conflicting: &BTreeSet<String>,
    used: &mut BTreeSet<String>,
) {
    if let Stmt::LocalClass(class) = stmt {
        rename_decl_vars(class, conflicting, used);
    }
    for expr in stmt_exprs_mut(stmt) {
        rename_expr_nested(expr, conflicting, used);
    }
    for child in stmt_children_mut(stmt) {
        rename_stmt_nested(child, conflicting, used);
    }
}

fn rename_expr_nested(
    expr: &mut Expr,
    conflicting: &BTreeSet<String>,
    used: &mut BTreeSet<String>,
) {
    if let ExprKind::NewAnon { class, .. } = &mut expr.kind {
        rename_decl_vars(class, conflicting, used);
    }
    for_each_expr_child_mut(expr, &mut |child| {
        rename_expr_nested(child, conflicting, used)
    });
}

fn fold_captures(
    decl: &mut ClassDecl,
    class: &ClassFile,
    host_body: &Body,
    call_sites: &[Vec<Expr>],
    target: &ClassRef,
    host_is_static: bool,
) -> Option<(FoldMode, Vec<CaptureBinding>, Vec<usize>)> {
    let captures = capture_fields(class);
    if captures.is_empty() {
        return Some((FoldMode::Clean, Vec::new(), Vec::new()));
    }
    // ADR 0035 §2: a local class with no use point still inlines at the start
    // of the host body; its captures stay as synthetic fields/parameters.
    if call_sites.is_empty() {
        return Some((FoldMode::Snapshot, Vec::new(), Vec::new()));
    }
    let ctor = decl
        .methods
        .iter()
        .position(|method| &*method.info.name == "<init>")?;
    if decl
        .methods
        .iter()
        .filter(|method| &*method.info.name == "<init>")
        .count()
        != 1
    {
        return None;
    }
    let body = decl.methods.get(ctor)?.body.clone()?;
    let desc = decl.methods.get(ctor)?.info.desc.clone();
    let param_map = capture_param_map(&body, &captures, &desc);
    let mut capture_params: Vec<usize> = param_map.values().copied().collect();
    capture_params.sort_unstable();
    capture_params.dedup();
    if param_map.len() != captures.len()
        || capture_params.len() != captures.len()
        || capture_params
            .iter()
            .any(|index| *index >= desc.params.len())
        || call_sites.is_empty()
    {
        return None;
    }
    let mut sources: Vec<Option<Expr>> = vec![None; captures.len()];
    for site in call_sites {
        for (index, field) in captures.iter().enumerate() {
            let param = *param_map.get(&field.name.to_string())?;
            let arg = site.get(param + 1)?;
            match &sources[index] {
                Some(existing) if !same_source(existing, arg) => return None,
                Some(_) => {}
                None => sources[index] = Some(arg.clone()),
            }
        }
    }
    let writes = local_writes(&host_body.root);
    let safe = sources.iter().all(|source| {
        source.as_ref().is_some_and(|source| {
            source_is_safe(source, &host_body.vars, &writes, target, host_is_static)
        })
    });
    if !safe {
        return Some((FoldMode::Snapshot, Vec::new(), Vec::new()));
    }
    let bindings: Vec<CaptureBinding> = sources
        .iter()
        .flatten()
        .map(|source| CaptureBinding {
            source: rewrite_capture_source(source.clone(), target, host_is_static),
            types: Arc::new(host_body.types.clone()),
            vars: Arc::new(host_body.vars.clone()),
        })
        .collect();

    // ADR 0015 §5 (#95): folding prints a bare host local name into the class
    // body. Check that name against the class subtree first. A field cannot be
    // renamed (it is a binary contract), so the whole class keeps its synthetic
    // capture members; a variable is renamed with the ADR 0006 §4 suffix.
    let (var_names, field_names) = collect_decl_names(decl);
    let mut conflicting = BTreeSet::new();
    for binding in &bindings {
        let Some(name) = bare_local_name(&binding.source, &host_body.vars) else {
            continue;
        };
        if field_names.contains(&name) {
            return Some((FoldMode::Snapshot, Vec::new(), Vec::new()));
        }
        if var_names.contains(&name) {
            conflicting.insert(name);
        }
    }
    if !conflicting.is_empty() {
        let mut used = var_names;
        used.extend(field_names);
        rename_decl_vars(decl, &conflicting, &mut used);
    }

    let capture_names: BTreeSet<String> = captures
        .iter()
        .map(|field| field.name.to_string())
        .collect();
    decl.fields
        .retain(|field| !capture_names.contains(&*field.info.name));
    for method in &mut decl.methods {
        let Some(mut body) = method.body.take() else {
            continue;
        };
        remove_capture_assignments(&mut body.root, &capture_names);
        replace_capture_reads(
            &mut body.root,
            &mut body.types,
            target,
            &captures,
            &bindings,
        );
        method.body = Some(body);
    }
    // javac appends the captured values after the declared parameters, so
    // captures are not a leading run: remove exactly the parameters
    // `capture_param_map` identified and keep each remaining parameter's
    // original JVM slot. The body still references those slots.
    let slots = ctor_param_slots(&desc);
    let mut params = Vec::with_capacity(desc.params.len() - capture_params.len());
    let mut param_slots = Vec::with_capacity(params.capacity());
    for (index, param) in desc.params.iter().enumerate() {
        if capture_params.binary_search(&index).is_ok() {
            continue;
        }
        params.push(param.clone());
        param_slots.push(slots[index]);
    }
    let mut desc = desc;
    desc.params = params;
    for method in &mut decl.methods {
        if &*method.info.name != "<init>" {
            continue;
        }
        method.info = Arc::new(MethodInfo {
            flags: method.info.flags,
            name: method.info.name.clone(),
            desc: desc.clone(),
            signature: None,
            exceptions: method.info.exceptions.clone(),
            code: None,
        });
        method.elided_params = 0;
        method.param_slots = Some(param_slots.clone());
    }
    // Calls inside the local class's own methods (e.g. a `createSplit`
    // factory calling its own constructor) carry the same capture arguments
    // as the host body and must drop the same descriptor positions.
    prune_capture_args_decl(decl, target, &capture_params);
    Some((FoldMode::Clean, bindings, capture_params))
}

/// Captured arguments from different call sites are the same source when
/// they denote the same local/constant/field, regardless of source offsets.
fn same_source(left: &Expr, right: &Expr) -> bool {
    match (&left.kind, &right.kind) {
        (ExprKind::Local(a), ExprKind::Local(b)) => a == b,
        (ExprKind::Const(a), ExprKind::Const(b)) => a == b,
        (ExprKind::OuterThis { level: a }, ExprKind::OuterThis { level: b }) => a == b,
        (
            ExprKind::FieldGet {
                owner: a_owner,
                name: a_name,
                is_static: a_static,
                ..
            },
            ExprKind::FieldGet {
                owner: b_owner,
                name: b_name,
                is_static: b_static,
                ..
            },
        ) => a_owner == b_owner && a_name == b_name && a_static == b_static,
        _ => false,
    }
}

fn rewrite_capture_source(mut source: Expr, using: &ClassRef, host_is_static: bool) -> Expr {
    rewrite_host_this(&mut source, using, host_is_static);
    if let ExprKind::FieldGet {
        target: Some(target),
        owner,
        ..
    } = &mut source.kind
    {
        if matches!(target.kind, ExprKind::Local(local) if is_host_this(&local, host_is_static)) {
            if let Some(level) = outer_level(using, owner) {
                let ty = target.ty;
                let bci = target.bci;
                **target = Expr::new(ExprKind::OuterThis { level }, ty, bci);
            }
        }
    }
    source
}

/// `this` is slot 0 of a non-static host method. In a `static` host that slot is
/// an ordinary parameter, so it stays a plain capture (B1).
fn is_host_this(local: &LocalId, host_is_static: bool) -> bool {
    !host_is_static && local.slot == 0
}

fn rewrite_host_this(source: &mut Expr, using: &ClassRef, host_is_static: bool) {
    if let ExprKind::Local(local) = &source.kind {
        if local.version == 0 && is_host_this(local, host_is_static) {
            let host = host_of(using);
            if let Some(host) = host {
                if let Some(level) = outer_level(using, &host) {
                    source.kind = ExprKind::OuterThis { level };
                }
            }
        }
        return;
    }
    for_each_expr_child_mut(source, &mut |child| {
        rewrite_host_this(child, using, host_is_static)
    });
}

/// The immediate enclosing class encoded in a local/anonymous binary name.
fn host_of(class: &ClassRef) -> Option<ClassRef> {
    let name = class.as_str();
    let index = name.rfind('$')?;
    Some(ClassRef::new(&name[..index]))
}

fn outer_level(using: &ClassRef, target: &ClassRef) -> Option<u32> {
    let name = using.as_str();
    let (package, simple) = match name.rfind('/') {
        Some(index) => (&name[..=index], &name[index + 1..]),
        None => ("", name),
    };
    let mut level = 0u32;
    let mut prefix = String::from(package);
    let mut segments = simple.split('$');
    if let Some(first) = segments.next() {
        prefix.push_str(first);
    }
    loop {
        if prefix == target.as_str() {
            return Some(level);
        }
        let segment = segments.next()?;
        prefix.push('$');
        prefix.push_str(segment);
        level = level.checked_add(1)?;
    }
}

fn source_is_safe(
    source: &Expr,
    host_vars: &VarTable,
    host_writes: &BTreeSet<LocalId>,
    target: &ClassRef,
    host_is_static: bool,
) -> bool {
    match &source.kind {
        ExprKind::Const(_) | ExprKind::OuterThis { .. } => true,
        ExprKind::Local(local) => {
            if is_host_this(local, host_is_static) {
                return true;
            }
            let Some(info) = host_vars.get(*local) else {
                return false;
            };
            info.is_this || !host_writes.contains(local)
        }
        ExprKind::FieldGet {
            target: Some(receiver),
            owner,
            ..
        } => {
            matches!(receiver.kind, ExprKind::Local(local) if is_host_this(&local, host_is_static))
                && owner == &host_of(target).unwrap_or_else(|| ClassRef::new(""))
        }
        _ => false,
    }
}

fn capture_fields(class: &ClassFile) -> Vec<Arc<FieldInfo>> {
    class
        .fields
        .iter()
        .filter(|field| {
            field.flags.contains(AccessFlags::SYNTHETIC)
                && field.flags.contains(AccessFlags::FINAL)
                && (is_synthetic_this(&field.name) || field.name.starts_with("val$"))
        })
        .cloned()
        .collect()
}

fn is_synthetic_this(name: &str) -> bool {
    name.strip_prefix("this$").is_some_and(|digits| {
        !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
    })
}

/// JVM slots of a constructor descriptor's parameters: `this` occupies slot 0,
/// so the first descriptor parameter starts at slot 1.
fn ctor_param_slots(desc: &MethodDescriptor) -> Vec<u16> {
    let mut slots = Vec::with_capacity(desc.params.len());
    let mut slot = 1u16;
    for param in &desc.params {
        slots.push(slot);
        slot = slot.saturating_add(param.slot_width());
    }
    slots
}

fn capture_param_map(
    body: &Body,
    captures: &[Arc<FieldInfo>],
    desc: &MethodDescriptor,
) -> BTreeMap<String, usize> {
    let slots = ctor_param_slots(desc);
    let mut map = BTreeMap::new();
    let names: BTreeSet<&str> = captures.iter().map(|field| &*field.name).collect();
    let Stmt::Seq(stmts) = &body.root else {
        return map;
    };
    for stmt in stmts {
        let Stmt::Assign {
            target:
                LValue::Field {
                    target: Some(receiver),
                    name,
                    ..
                },
            value,
            ..
        } = stmt
        else {
            continue;
        };
        if !names.contains(&**name)
            || !matches!(receiver.kind, ExprKind::Local(local) if local.slot == 0)
        {
            continue;
        }
        let ExprKind::Local(local) = value.kind else {
            continue;
        };
        if let Some(index) = slots.iter().position(|slot| *slot == local.slot) {
            map.entry(name.to_string()).or_insert(index);
        }
    }
    map
}

fn collect_call_sites(body: &Body, target: &ClassRef) -> Vec<Vec<Expr>> {
    let mut sites = Vec::new();
    collect_call_sites_stmt(&body.root, target, &mut sites);
    sites
}

fn collect_call_sites_stmt(stmt: &Stmt, target: &ClassRef, sites: &mut Vec<Vec<Expr>>) {
    // A use point can sit inside a class that was already inlined into this
    // body (ADR 0035 §3): descend the local declaration and the anonymous body.
    if let Stmt::LocalClass(class) = stmt {
        collect_call_sites_decl(class, target, sites);
    }
    for expr in stmt_exprs(stmt) {
        collect_call_sites_expr(expr, target, sites);
    }
    for child in stmt_children(stmt) {
        collect_call_sites_stmt(child, target, sites);
    }
}

fn collect_call_sites_decl(decl: &ClassDecl, target: &ClassRef, sites: &mut Vec<Vec<Expr>>) {
    for field in &decl.fields {
        if let Some(init) = &field.init {
            collect_call_sites_expr(&init.expr, target, sites);
        }
    }
    for method in &decl.methods {
        if let Some(body) = &method.body {
            collect_call_sites_stmt(&body.root, target, sites);
        }
    }
    if let Some(body) = &decl.initializer {
        collect_call_sites_stmt(&body.root, target, sites);
    }
    if let Some(body) = &decl.static_init {
        collect_call_sites_stmt(&body.root, target, sites);
    }
    for inner in &decl.inner {
        collect_call_sites_decl(inner, target, sites);
    }
    for constant in &decl.enum_constants {
        for arg in &constant.args {
            collect_call_sites_expr(arg, target, sites);
        }
        if let Some(body) = &constant.body {
            collect_call_sites_decl(body, target, sites);
        }
    }
}

fn collect_call_sites_expr(expr: &Expr, target: &ClassRef, sites: &mut Vec<Vec<Expr>>) {
    if let ExprKind::Invoke {
        kind: crate::model::InvokeKind::Special,
        name,
        args,
        ..
    } = &expr.kind
    {
        if &**name == "<init>"
            && matches!(args.first().map(|arg| &arg.kind), Some(ExprKind::New(class)) if class == target)
        {
            sites.push(args.clone());
        }
    }
    if let ExprKind::NewAnon { class, .. } = &expr.kind {
        collect_call_sites_decl(class, target, sites);
    }
    for_each_expr_child(expr, &mut |child| {
        collect_call_sites_expr(child, target, sites)
    });
}

fn local_writes(stmt: &Stmt) -> BTreeSet<LocalId> {
    let mut writes = BTreeSet::new();
    collect_local_writes(stmt, &mut writes);
    writes
}

fn collect_local_writes(stmt: &Stmt, writes: &mut BTreeSet<LocalId>) {
    if let Stmt::Assign {
        target: LValue::Local(local),
        ..
    } = stmt
    {
        writes.insert(*local);
    }
    for child in stmt_children(stmt) {
        collect_local_writes(child, writes);
    }
}

fn remove_capture_assignments(stmt: &mut Stmt, names: &BTreeSet<String>) {
    if let Stmt::Seq(stmts) = stmt {
        stmts.retain(|stmt| {
            !matches!(
                stmt,
                Stmt::Assign {
                    target: LValue::Field { name, .. },
                    ..
                } if names.contains(&**name)
            )
        });
    }
    for child in stmt_children_mut(stmt) {
        remove_capture_assignments(child, names);
    }
}

fn replace_capture_reads(
    stmt: &mut Stmt,
    types: &mut TypeTable,
    class: &ClassRef,
    captures: &[Arc<FieldInfo>],
    bindings: &[CaptureBinding],
) {
    let mut replace = |expr: &mut Expr| {
        let ExprKind::FieldGet {
            target: Some(receiver),
            owner,
            name,
            desc,
            is_static,
        } = &expr.kind
        else {
            return;
        };
        if *is_static || owner != class {
            return;
        }
        if !matches!(receiver.kind, ExprKind::Local(local) if local.slot == 0) {
            return;
        }
        let Some(index) = captures
            .iter()
            .position(|field| field.name.as_ref() == name.as_ref())
        else {
            return;
        };
        let ty = types.add_resolved(desc.clone());
        let _ = ty;
        expr.kind = ExprKind::Capture {
            index: u32::try_from(index).unwrap_or(u32::MAX),
        };
        let _ = bindings;
    };
    for_each_expr_mut(stmt, &mut replace);
}

fn insert_local_class(
    unit: &mut Unit,
    outcome: &mut LocalOutcome,
    candidate: &mut LocalCandidate,
    target: &ClassRef,
    host: &ClassRef,
    slot: HostSlot,
    drop_params: &[usize],
) -> bool {
    let decl = candidate.decl.clone();
    let host_decl = if let Some(decl) = find_class_mut(&mut unit.root, host.as_str()) {
        decl
    } else {
        let Some(decl) = outcome
            .standalones
            .iter_mut()
            .find(|decl| decl.name == *host)
        else {
            return false;
        };
        decl
    };
    let Some(body) = host_body_mut(host_decl, slot) else {
        return false;
    };
    if !drop_params.is_empty() {
        prune_capture_args(&mut body.root, target, drop_params);
    }
    insert_local_in_body(body, target, decl) > 0
}

fn host_body_mut(decl: &mut ClassDecl, slot: HostSlot) -> Option<&mut Body> {
    match slot {
        HostSlot::Method(index) => decl.methods.get_mut(index)?.body.as_mut(),
        HostSlot::StaticInit => decl.static_init.as_mut(),
    }
}

fn prune_capture_args(stmt: &mut Stmt, target: &ClassRef, drop_params: &[usize]) {
    if let Stmt::LocalClass(class) = stmt {
        prune_capture_args_decl(class, target, drop_params);
    }
    for expr in stmt_exprs_mut(stmt) {
        prune_capture_args_expr(expr, target, drop_params);
    }
    for child in stmt_children_mut(stmt) {
        prune_capture_args(child, target, drop_params);
    }
}

fn prune_capture_args_decl(decl: &mut ClassDecl, target: &ClassRef, drop_params: &[usize]) {
    for field in &mut decl.fields {
        if let Some(init) = &mut field.init {
            prune_capture_args_expr(&mut init.expr, target, drop_params);
        }
    }
    for method in &mut decl.methods {
        if let Some(body) = &mut method.body {
            prune_capture_args(&mut body.root, target, drop_params);
        }
    }
    if let Some(body) = &mut decl.initializer {
        prune_capture_args(&mut body.root, target, drop_params);
    }
    if let Some(body) = &mut decl.static_init {
        prune_capture_args(&mut body.root, target, drop_params);
    }
    for inner in &mut decl.inner {
        prune_capture_args_decl(inner, target, drop_params);
    }
    for constant in &mut decl.enum_constants {
        for arg in &mut constant.args {
            prune_capture_args_expr(arg, target, drop_params);
        }
        if let Some(body) = &mut constant.body {
            prune_capture_args_decl(body, target, drop_params);
        }
    }
}

fn prune_capture_args_expr(expr: &mut Expr, target: &ClassRef, drop_params: &[usize]) {
    if let ExprKind::Invoke {
        kind: crate::model::InvokeKind::Special,
        name,
        args,
        ..
    } = &mut expr.kind
    {
        if &**name == "<init>"
            && matches!(args.first().map(|arg| &arg.kind), Some(ExprKind::New(class)) if class == target)
        {
            // `args[0]` is the `new` receiver; `args[1 + i]` is the value of
            // descriptor parameter `i`. Captures are not a leading run, so
            // drop exactly the recorded parameter positions.
            let old = std::mem::take(args);
            *args = old
                .into_iter()
                .enumerate()
                .filter(|(index, _)| *index == 0 || !drop_params.contains(&(index - 1)))
                .map(|(_, arg)| arg)
                .collect();
        }
    }
    if let ExprKind::NewAnon { class, .. } = &mut expr.kind {
        prune_capture_args_decl(class, target, drop_params);
    }
    for_each_expr_child_mut(expr, &mut |child| {
        prune_capture_args_expr(child, target, drop_params)
    });
}

fn insert_local_in_body(body: &mut Body, target: &ClassRef, decl: ClassDecl) -> usize {
    let name = decl.name.clone();
    let mut stmt = Stmt::LocalClass(Box::new(decl));
    if count_refs_stmt(&body.root, target) > 0 {
        return usize::from(insert_at_lca(&mut body.root, &name, &mut stmt));
    }
    // ADR 0015 §4: a class with no reference goes to the start of the method
    // body, after the constructor head when there is one; a `static {}` body
    // has no head, so the declaration is its first statement.
    match &mut body.root {
        Stmt::Seq(stmts) => {
            let mut index = usize::from(matches!(stmts.first(), Some(Stmt::CtorCall { .. })));
            // Keep the candidate order of several unused local declarations:
            // an earlier declaration stays in front of a later one.
            while matches!(stmts.get(index), Some(Stmt::LocalClass(_))) {
                index += 1;
            }
            stmts.insert(index, stmt);
            1
        }
        root => {
            let old = std::mem::replace(root, Stmt::Empty);
            let index = usize::from(matches!(&old, Stmt::CtorCall { .. }));
            let mut stmts = vec![old];
            stmts.insert(index, stmt);
            *root = Stmt::Seq(stmts);
            1
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn insert_anonymous(
    unit: &mut Unit,
    outcome: &mut LocalOutcome,
    candidate: &mut LocalCandidate,
    target: &ClassRef,
    host: &ClassRef,
    host_slot: HostSlot,
    host_body: &Body,
    call_sites: &[Vec<Expr>],
    host_is_static: bool,
) -> Option<FoldMode> {
    let class = candidate.class.clone();
    let ctor = candidate
        .decl
        .methods
        .iter()
        .position(|method| &*method.info.name == "<init>")?;
    let ctor_body = candidate.decl.methods[ctor].body.clone()?;
    let (base, mut super_args, residual) = anonymous_parts(&class, &ctor_body)?;
    // A non-static member base class takes its enclosing instance as the first
    // constructor argument; `new Inner(args) { ... }` writes it implicitly, so
    // the bytecode argument is dropped (ADR 0015 §7 tier 0).
    if !super_args.is_empty() && crate::model::nest_plan(&class).is_non_static_member(&base) {
        super_args.remove(0);
    }
    let site = call_sites.first()?.clone();
    let desc = candidate.decl.methods[ctor].info.desc.clone();
    let mut slots = Vec::new();
    let mut slot = 1u16;
    for param in &desc.params {
        slots.push(slot);
        slot = slot.saturating_add(param.slot_width());
    }
    let captures = capture_fields(&class);
    let param_map = capture_param_map(&ctor_body, &captures, &desc);
    let writes = local_writes(&host_body.root);
    let _ = host_body;

    let host_decl = if let Some(decl) = find_class_mut(&mut unit.root, host.as_str()) {
        decl
    } else {
        let decl = outcome
            .standalones
            .iter_mut()
            .find(|decl| decl.name == *host)?;
        decl
    };
    let body = host_body_mut(host_decl, host_slot)?;

    let (decl_vars, decl_fields) = collect_decl_names(&candidate.decl);
    let forbidden: BTreeSet<String> = decl_vars
        .iter()
        .chain(decl_fields.iter())
        .cloned()
        .collect();
    let mut used = forbidden.clone();
    let mut conflicting = BTreeSet::new();
    let mut mode = FoldMode::Clean;
    let mut bindings: Vec<CaptureBinding> = Vec::new();
    let mut field_binding: BTreeMap<String, usize> = BTreeMap::new();
    for field in &captures {
        let param = *param_map.get(&field.name.to_string())?;
        let arg = site.get(param + 1)?;
        let safe = source_is_safe(arg, &body.vars, &writes, target, host_is_static);
        let mut source = safe.then(|| rewrite_capture_source(arg.clone(), target, host_is_static));
        if let Some(candidate_source) = &source {
            if let Some(name) = bare_local_name(candidate_source, &body.vars) {
                if decl_fields.contains(&name) {
                    source = None;
                } else if decl_vars.contains(&name) {
                    conflicting.insert(name);
                }
            }
        }
        let source = match source {
            Some(source) => source,
            None => {
                mode = FoldMode::Snapshot;
                let ty = body.types.add_resolved(body.types.resolved(arg.ty));
                let local = allocate_slot(body);
                let name = unique_local_name(body, local.slot, &forbidden);
                body.vars.insert(crate::ir::table::VarInfo {
                    local,
                    name: Some(Arc::from(name)),
                    ty,
                    decl_bci: None,
                    range: None,
                    is_param: false,
                    is_this: false,
                    synthetic: true,
                });
                let decl = Stmt::VarDecl {
                    local,
                    ty,
                    init: Some(arg.clone()),
                };
                if !insert_prelude_stmt(&mut body.root, target, decl) {
                    return None;
                }
                Expr::new(ExprKind::Local(local), ty, 0)
            }
        };
        let index = bindings.len();
        field_binding.insert(field.name.to_string(), index);
        bindings.push(CaptureBinding {
            source,
            types: Arc::new(body.types.clone()),
            vars: Arc::new(body.vars.clone()),
        });
    }
    if !conflicting.is_empty() {
        rename_decl_vars(&mut candidate.decl, &conflicting, &mut used);
    }
    // One binding per constructor parameter, used by the residual initializer.
    let mut param_binding: Vec<usize> = Vec::with_capacity(desc.params.len());
    for param in 0..desc.params.len() {
        if let Some(field) = captures
            .iter()
            .find(|field| param_map.get(&field.name.to_string()).copied() == Some(param))
        {
            param_binding.push(field_binding[&field.name.to_string()]);
        } else {
            let arg = site.get(param + 1)?.clone();
            let index = bindings.len();
            bindings.push(CaptureBinding {
                source: rewrite_capture_source(arg, target, host_is_static),
                types: Arc::new(body.types.clone()),
                vars: Arc::new(body.vars.clone()),
            });
            param_binding.push(index);
        }
    }

    let mut args = Vec::with_capacity(super_args.len());
    for arg in &super_args {
        args.push(substitute_direct(arg, &slots, &site));
    }
    let mut initializer = residual;
    if let Some(initializer) = &mut initializer {
        substitute_residual(initializer, &slots, &param_binding);
        replace_anonymous_capture_reads(&mut initializer.root, &class.this_class, &field_binding);
    }
    candidate.decl.fields.retain(|field| {
        !captures
            .iter()
            .any(|capture| capture.name == field.info.name)
    });
    let capture_names: BTreeSet<String> = captures
        .iter()
        .map(|field| field.name.to_string())
        .collect();
    for method in &mut candidate.decl.methods {
        if let Some(mut body) = method.body.take() {
            let mut replace = |expr: &mut Expr| {
                let ExprKind::FieldGet {
                    target: Some(receiver),
                    owner,
                    name,
                    desc,
                    is_static,
                } = &expr.kind
                else {
                    return;
                };
                if *is_static || owner.as_str() != class.this_class.as_str() {
                    return;
                }
                if !matches!(receiver.kind, ExprKind::Local(local) if local.slot == 0) {
                    return;
                }
                if !capture_names.contains(&**name) {
                    return;
                }
                let index = field_binding[&**name];
                let ty = body.types.add_resolved(desc.clone());
                let _ = ty;
                expr.kind = ExprKind::Capture {
                    index: u32::try_from(index).unwrap_or(u32::MAX),
                };
            };
            for_each_expr_mut(&mut body.root, &mut replace);
            method.body = Some(body);
        }
    }
    candidate.decl.initializer = initializer;
    candidate.decl.methods.remove(ctor);
    candidate.decl.captures = bindings;
    candidate.decl.kind = ClassKind::Anonymous;
    candidate.decl.inner_name = None;
    candidate.decl.standalone = false;
    let decl = candidate.decl.clone();
    let replaced = replace_new_anon_stmt(&mut body.root, target, &base, &args, &decl);
    if replaced == 0 {
        return None;
    }
    Some(mode)
}

fn allocate_slot(body: &Body) -> LocalId {
    let mut slot = 0x8000u16;
    for var in &body.vars.vars {
        slot = slot.max(var.local.slot.saturating_add(1));
    }
    LocalId { slot, version: 0 }
}

fn unique_local_name(body: &Body, slot: u16, forbidden: &BTreeSet<String>) -> String {
    let mut name = format!("cap${slot}");
    let mut suffix = 0;
    while forbidden.contains(&name)
        || body
            .vars
            .vars
            .iter()
            .any(|var| var.name.as_deref() == Some(name.as_str()))
    {
        suffix += 1;
        name = format!("cap${slot}_{suffix}");
    }
    name
}

fn substitute_direct(expr: &Expr, slots: &[u16], site: &[Expr]) -> Expr {
    let mut expr = expr.clone();
    substitute_direct_inner(&mut expr, slots, site);
    expr
}

fn substitute_direct_inner(expr: &mut Expr, slots: &[u16], site: &[Expr]) {
    if let ExprKind::Local(local) = &expr.kind {
        if let Some(index) = slots.iter().position(|slot| *slot == local.slot) {
            if let Some(arg) = site.get(index + 1) {
                *expr = arg.clone();
                return;
            }
        }
    }
    for_each_expr_child_mut(expr, &mut |child| {
        substitute_direct_inner(child, slots, site)
    });
}

fn substitute_residual(body: &mut Body, slots: &[u16], param_binding: &[usize]) {
    let mut replace = |expr: &mut Expr| {
        let ExprKind::Local(local) = &expr.kind else {
            return;
        };
        let Some(index) = slots.iter().position(|slot| *slot == local.slot) else {
            return;
        };
        let Some(binding) = param_binding.get(index) else {
            return;
        };
        expr.kind = ExprKind::Capture {
            index: u32::try_from(*binding).unwrap_or(u32::MAX),
        };
    };
    for_each_expr_mut(&mut body.root, &mut replace);
}

fn replace_anonymous_capture_reads(
    stmt: &mut Stmt,
    class: &ClassRef,
    field_binding: &BTreeMap<String, usize>,
) {
    let mut replace = |expr: &mut Expr| {
        let ExprKind::FieldGet {
            target: Some(receiver),
            owner,
            name,
            desc,
            is_static,
        } = &expr.kind
        else {
            return;
        };
        if *is_static || owner != class {
            return;
        }
        if !matches!(receiver.kind, ExprKind::Local(local) if local.slot == 0) {
            return;
        }
        let Some(index) = field_binding.get(&**name) else {
            return;
        };
        let _ = desc;
        expr.kind = ExprKind::Capture {
            index: u32::try_from(*index).unwrap_or(u32::MAX),
        };
    };
    for_each_expr_mut(stmt, &mut replace);
}

fn insert_prelude_stmt(stmt: &mut Stmt, target: &ClassRef, mut prelude: Stmt) -> bool {
    insert_at_lca(stmt, target, &mut prelude)
}

/// ADR 0015 §6: the base type is the unique direct superclass or the unique
/// implemented interface. More than one interface, or a superclass plus an
/// interface, is a base-class ambiguity and has no anonymous source shape.
fn anonymous_base(class: &ClassFile) -> Option<ClassRef> {
    if class.interfaces.len() == 1
        && class
            .super_class
            .as_ref()
            .is_none_or(|super_| super_.as_str() == "java/lang/Object")
    {
        Some(class.interfaces[0].clone())
    } else if class.interfaces.is_empty() {
        class.super_class.clone()
    } else {
        None
    }
}

fn anonymous_parts(class: &ClassFile, body: &Body) -> Option<(ClassRef, Vec<Expr>, Option<Body>)> {
    let base = anonymous_base(class)?;
    let Stmt::Seq(stmts) = &body.root else {
        return None;
    };
    let (head, rest) = stmts.split_first()?;
    let Stmt::CtorCall {
        target: crate::ir::value::CtorTarget::Super,
        args,
    } = head
    else {
        return None;
    };
    let capture_names: BTreeSet<String> = class
        .fields
        .iter()
        .filter(|field| {
            field.flags.contains(AccessFlags::SYNTHETIC)
                && field.flags.contains(AccessFlags::FINAL)
                && (is_synthetic_this(&field.name) || field.name.starts_with("val$"))
        })
        .map(|field| field.name.to_string())
        .collect();
    let mut residual = Vec::new();
    for stmt in rest {
        if matches!(
            stmt,
            Stmt::Assign {
                target: LValue::Field { name, .. },
                ..
            } if capture_names.contains(&**name)
        ) {
            continue;
        }
        if matches!(stmt, Stmt::Return(None) | Stmt::Empty) {
            continue;
        }
        residual.push(stmt.clone());
    }
    let initializer = if residual.is_empty() {
        None
    } else {
        let mut init = body.clone();
        init.root = Stmt::Seq(residual);
        Some(init)
    };
    Some((base, args.clone(), initializer))
}

fn replace_new_anon_stmt(
    stmt: &mut Stmt,
    target: &ClassRef,
    base: &ClassRef,
    args: &[Expr],
    class: &ClassDecl,
) -> usize {
    let mut count = 0;
    if let Stmt::LocalClass(inner) = stmt {
        count += replace_new_anon_decl(inner, target, base, args, class);
    }
    for expr in stmt_exprs_mut(stmt) {
        count += replace_new_anon_expr(expr, target, base, args, class);
    }
    for child in stmt_children_mut(stmt) {
        count += replace_new_anon_stmt(child, target, base, args, class);
    }
    count
}

fn replace_new_anon_decl(
    decl: &mut ClassDecl,
    target: &ClassRef,
    base: &ClassRef,
    args: &[Expr],
    class: &ClassDecl,
) -> usize {
    let mut count = 0;
    for field in &mut decl.fields {
        if let Some(init) = &mut field.init {
            count += replace_new_anon_expr(&mut init.expr, target, base, args, class);
        }
    }
    for method in &mut decl.methods {
        if let Some(body) = &mut method.body {
            count += replace_new_anon_stmt(&mut body.root, target, base, args, class);
        }
    }
    if let Some(body) = &mut decl.initializer {
        count += replace_new_anon_stmt(&mut body.root, target, base, args, class);
    }
    if let Some(body) = &mut decl.static_init {
        count += replace_new_anon_stmt(&mut body.root, target, base, args, class);
    }
    for inner in &mut decl.inner {
        count += replace_new_anon_decl(inner, target, base, args, class);
    }
    for constant in &mut decl.enum_constants {
        for arg in &mut constant.args {
            count += replace_new_anon_expr(arg, target, base, args, class);
        }
        if let Some(body) = &mut constant.body {
            count += replace_new_anon_decl(body, target, base, args, class);
        }
    }
    count
}

fn replace_new_anon_expr(
    expr: &mut Expr,
    target: &ClassRef,
    base: &ClassRef,
    args: &[Expr],
    class: &ClassDecl,
) -> usize {
    if let ExprKind::Invoke {
        kind: crate::model::InvokeKind::Special,
        name,
        args: invoke_args,
        ..
    } = &mut expr.kind
    {
        if &**name == "<init>"
            && matches!(invoke_args.first().map(|arg| &arg.kind), Some(ExprKind::New(owner)) if owner == target)
        {
            expr.kind = ExprKind::NewAnon {
                base: base.clone(),
                args: args.to_vec(),
                class: Box::new(class.clone()),
            };
            return 1;
        }
    }
    let mut count = 0;
    if let ExprKind::NewAnon { class: inner, .. } = &mut expr.kind {
        count += replace_new_anon_decl(inner, target, base, args, class);
    }
    for_each_expr_child_mut(expr, &mut |child| {
        count += replace_new_anon_expr(child, target, base, args, class)
    });
    count
}

fn insert_at_lca(root: &mut Stmt, target: &ClassRef, decl: &mut Stmt) -> bool {
    if count_refs_stmt(root, target) == 0 {
        return false;
    }
    let Some(block) = lowest_common_block(root, target) else {
        return false;
    };
    insert_at_lca_list(block, target, decl)
}

fn insert_at_lca_list(stmts: &mut Vec<Stmt>, target: &ClassRef, decl: &mut Stmt) -> bool {
    let hits: Vec<usize> = stmts
        .iter()
        .enumerate()
        .filter(|(_, stmt)| count_refs_stmt(stmt, target) > 0)
        .map(|(index, _)| index)
        .collect();
    let Some(first) = hits.first().copied() else {
        return false;
    };
    if hits.len() == 1 {
        if let Some(block) = lowest_common_block(&mut stmts[first], target) {
            if insert_at_lca_list(block, target, decl) {
                return true;
            }
        }
    }
    stmts.insert(first, decl.clone());
    true
}

/// ADR 0015 §4: the block a declaration for every reference inside `stmt` can
/// live in. `Some` only when all references sit in one body region and none is
/// in the node's own expressions; two sibling regions (`switch` cases, `try`
/// body plus a `catch`, both `if` arms) belong to the block above, so they
/// return `None` and the caller inserts before this statement.
fn lowest_common_block<'a>(stmt: &'a mut Stmt, target: &ClassRef) -> Option<&'a mut Vec<Stmt>> {
    match stmt {
        Stmt::Seq(stmts) => Some(stmts),
        Stmt::If { cond, then_, else_ } => {
            if count_refs_expr(cond, target) > 0 {
                return None;
            }
            let then_hits = count_refs_stmt(then_, target) > 0;
            let else_hits = else_
                .as_ref()
                .is_some_and(|else_| count_refs_stmt(else_, target) > 0);
            match (then_hits, else_hits) {
                (true, false) => lowest_common_block(then_, target),
                (false, true) => lowest_common_block(else_.as_mut()?, target),
                _ => None,
            }
        }
        Stmt::Switch {
            selector,
            cases,
            default,
        } => {
            if count_refs_expr(selector, target) > 0 {
                return None;
            }
            let regions = cases
                .iter()
                .filter(|case| {
                    case.body
                        .iter()
                        .any(|stmt| count_refs_stmt(stmt, target) > 0)
                })
                .count()
                + usize::from(
                    default
                        .as_deref()
                        .is_some_and(|default| count_refs_stmt(default, target) > 0),
                );
            if regions != 1 {
                return None;
            }
            if let Some(case) = cases.iter_mut().find(|case| {
                case.body
                    .iter()
                    .any(|stmt| count_refs_stmt(stmt, target) > 0)
            }) {
                return Some(&mut case.body);
            }
            lowest_common_block(default.as_mut()?, target)
        }
        Stmt::Try {
            resources,
            body,
            catches,
            finally_,
        } => {
            // ADR 0015 §4: a resource initializer runs before the try body, so a
            // declaration inside the body does not cover it; the caller places
            // the declaration before the whole `try`.
            if resources
                .iter()
                .any(|resource| count_refs_expr(&resource.init, target) > 0)
            {
                return None;
            }
            let regions = usize::from(count_refs_stmt(body, target) > 0)
                + catches
                    .iter()
                    .filter(|clause| count_refs_stmt(&clause.body, target) > 0)
                    .count()
                + usize::from(
                    finally_
                        .as_deref()
                        .is_some_and(|finally_| count_refs_stmt(finally_, target) > 0),
                );
            if regions != 1 {
                return None;
            }
            if count_refs_stmt(body, target) > 0 {
                return lowest_common_block(body, target);
            }
            if let Some(clause) = catches
                .iter_mut()
                .find(|clause| count_refs_stmt(&clause.body, target) > 0)
            {
                return lowest_common_block(&mut clause.body, target);
            }
            lowest_common_block(finally_.as_mut()?, target)
        }
        Stmt::While { cond, body } => {
            if count_refs_expr(cond, target) > 0 {
                return None;
            }
            lowest_common_block(body, target)
        }
        Stmt::DoWhile { body, cond } => {
            if count_refs_expr(cond, target) > 0 {
                return None;
            }
            lowest_common_block(body, target)
        }
        Stmt::For {
            init,
            cond,
            update,
            body,
        } => {
            // ADR 0015 §4: the initializer and the updater are expression slots
            // of the header, evaluated before the body's first statement (and,
            // for the updater, between body passes). A declaration inside the
            // body cannot dominate them, so the caller inserts before the `for`.
            if init
                .iter()
                .chain(update.iter())
                .any(|stmt| count_refs_stmt(stmt, target) > 0)
            {
                return None;
            }
            if cond
                .as_ref()
                .is_some_and(|cond| count_refs_expr(cond, target) > 0)
            {
                return None;
            }
            lowest_common_block(body, target)
        }
        Stmt::ForEach { iterable, body, .. } => {
            if count_refs_expr(iterable, target) > 0 {
                return None;
            }
            lowest_common_block(body, target)
        }
        Stmt::Synchronized { lock, body } => {
            if count_refs_expr(lock, target) > 0 {
                return None;
            }
            lowest_common_block(body, target)
        }
        Stmt::Labeled { body, .. } => lowest_common_block(body, target),
        _ => None,
    }
}

fn count_refs_stmt(stmt: &Stmt, target: &ClassRef) -> usize {
    let mut count: usize = stmt_exprs(stmt)
        .iter()
        .map(|expr| count_refs_expr(expr, target))
        .sum();
    if let Stmt::LocalClass(class) = stmt {
        count += count_refs_decl(class, target);
    }
    for child in stmt_children(stmt) {
        count += count_refs_stmt(child, target);
    }
    count
}

fn count_refs_decl(decl: &ClassDecl, target: &ClassRef) -> usize {
    let mut count = 0;
    for field in &decl.fields {
        if let Some(init) = &field.init {
            count += count_refs_expr(&init.expr, target);
        }
    }
    for method in &decl.methods {
        if let Some(body) = &method.body {
            count += count_refs_stmt(&body.root, target);
        }
    }
    if let Some(body) = &decl.initializer {
        count += count_refs_stmt(&body.root, target);
    }
    if let Some(body) = &decl.static_init {
        count += count_refs_stmt(&body.root, target);
    }
    for inner in &decl.inner {
        count += count_refs_decl(inner, target);
    }
    for constant in &decl.enum_constants {
        for arg in &constant.args {
            count += count_refs_expr(arg, target);
        }
        if let Some(body) = &constant.body {
            count += count_refs_decl(body, target);
        }
    }
    count
}

fn count_refs_expr(expr: &Expr, target: &ClassRef) -> usize {
    let mut count = match &expr.kind {
        ExprKind::New(class) if class == target => 1,
        ExprKind::NewAnon { base, .. } if base == target => 1,
        _ => 0,
    };
    if let ExprKind::NewAnon { class, .. } = &expr.kind {
        count += count_refs_decl(class, target);
    }
    for_each_expr_child(expr, &mut |child| count += count_refs_expr(child, target));
    count
}

fn stmt_exprs(stmt: &Stmt) -> Vec<&Expr> {
    let mut exprs = Vec::new();
    match stmt {
        Stmt::VarDecl { init, .. } => exprs.extend(init.as_ref()),
        Stmt::Assign { value, .. } => exprs.push(value),
        Stmt::CtorCall { args, .. } => exprs.extend(args.iter()),
        Stmt::Expr(expr) | Stmt::Return(Some(expr)) | Stmt::Throw(expr) => exprs.push(expr),
        Stmt::If { cond, .. } => exprs.push(cond),
        Stmt::Switch { selector, .. } => exprs.push(selector),
        Stmt::While { cond, .. } => exprs.push(cond),
        Stmt::DoWhile { cond, .. } => exprs.push(cond),
        Stmt::For { cond, .. } => exprs.extend(cond.as_ref()),
        Stmt::ForEach { iterable, .. } => exprs.push(iterable),
        Stmt::Synchronized { lock, .. } => exprs.push(lock),
        Stmt::MonitorEnter(expr) | Stmt::MonitorExit(expr) => exprs.push(expr),
        Stmt::Try { resources, .. } => {
            exprs.extend(resources.iter().map(|resource| &resource.init))
        }
        _ => {}
    }
    exprs
}

fn stmt_exprs_mut(stmt: &mut Stmt) -> Vec<&mut Expr> {
    let mut exprs = Vec::new();
    match stmt {
        Stmt::VarDecl { init, .. } => exprs.extend(init.as_mut()),
        Stmt::Assign { value, .. } => exprs.push(value),
        Stmt::CtorCall { args, .. } => exprs.extend(args.iter_mut()),
        Stmt::Expr(expr) | Stmt::Return(Some(expr)) | Stmt::Throw(expr) => exprs.push(expr),
        Stmt::If { cond, .. } => exprs.push(cond),
        Stmt::Switch { selector, .. } => exprs.push(selector),
        Stmt::While { cond, .. } => exprs.push(cond),
        Stmt::DoWhile { cond, .. } => exprs.push(cond),
        Stmt::For { cond, .. } => exprs.extend(cond.as_mut()),
        Stmt::ForEach { iterable, .. } => exprs.push(iterable),
        Stmt::Synchronized { lock, .. } => exprs.push(lock),
        Stmt::MonitorEnter(expr) | Stmt::MonitorExit(expr) => exprs.push(expr),
        Stmt::Try { resources, .. } => {
            exprs.extend(resources.iter_mut().map(|resource| &mut resource.init))
        }
        _ => {}
    }
    exprs
}

fn stmt_children(stmt: &Stmt) -> Vec<&Stmt> {
    let mut children = Vec::new();
    match stmt {
        Stmt::Seq(stmts) => children.extend(stmts.iter()),
        Stmt::If { then_, else_, .. } => {
            children.push(then_.as_ref());
            if let Some(else_) = else_ {
                children.push(else_);
            }
        }
        Stmt::Switch { cases, default, .. } => {
            for case in cases {
                children.extend(case.body.iter());
            }
            if let Some(default) = default {
                children.push(default);
            }
        }
        Stmt::While { body, .. }
        | Stmt::DoWhile { body, .. }
        | Stmt::ForEach { body, .. }
        | Stmt::Labeled { body, .. }
        | Stmt::Synchronized { body, .. } => children.push(body),
        // ADR 0015 §4: `init`/`update` are statements of the header. They are
        // children (they carry their own expressions), and a walk that skips
        // them misses a local class used only there.
        Stmt::For {
            init, update, body, ..
        } => {
            children.extend(init.iter());
            children.extend(update.iter());
            children.push(body);
        }
        Stmt::Try {
            body,
            catches,
            finally_,
            ..
        } => {
            children.push(body);
            children.extend(catches.iter().map(|clause| clause.body.as_ref()));
            if let Some(finally_) = finally_ {
                children.push(finally_);
            }
        }
        _ => {}
    }
    children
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
        _ => {}
    }
    children
}

fn expr_children(expr: &Expr) -> Vec<&Expr> {
    let mut children = Vec::new();
    match &expr.kind {
        ExprKind::Const(_)
        | ExprKind::Local(_)
        | ExprKind::OuterThis { .. }
        | ExprKind::New(_)
        | ExprKind::Capture { .. } => {}
        ExprKind::FieldGet { target, .. } => {
            if let Some(target) = target {
                children.push(target.as_ref());
            }
        }
        ExprKind::ArrayLoad { array, index } => {
            children.push(array.as_ref());
            children.push(index.as_ref());
        }
        ExprKind::Invoke { args, .. } => children.extend(args.iter()),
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
        ExprKind::NewAnon { args, .. } => children.extend(args.iter()),
    }
    children
}

fn for_each_expr_child<'a>(expr: &'a Expr, f: &mut impl FnMut(&'a Expr)) {
    match &expr.kind {
        ExprKind::Const(_)
        | ExprKind::Local(_)
        | ExprKind::OuterThis { .. }
        | ExprKind::New(_)
        | ExprKind::Capture { .. } => {}
        ExprKind::FieldGet { target, .. } => {
            if let Some(target) = target {
                f(target);
            }
        }
        ExprKind::ArrayLoad { array, index } => {
            f(array);
            f(index);
        }
        ExprKind::Invoke { args, .. } => {
            for arg in args {
                f(arg);
            }
        }
        ExprKind::NewArray { dims, .. } => {
            for dim in dims {
                f(dim);
            }
        }
        ExprKind::ArrayInit { values, .. } => {
            for value in values {
                f(value);
            }
        }
        ExprKind::Cast { value, .. }
        | ExprKind::UnOp { value, .. }
        | ExprKind::InstanceOf { value, .. }
        | ExprKind::Length(value) => f(value),
        ExprKind::BinOp { lhs, rhs, .. } => {
            f(lhs);
            f(rhs);
        }
        ExprKind::Ternary { cond, then_, else_ } => {
            f(cond);
            f(then_);
            f(else_);
        }
        ExprKind::Lambda { captures, .. } => {
            for capture in captures {
                f(capture);
            }
        }
        ExprKind::MethodRef { receiver, .. } => {
            if let Some(receiver) = receiver {
                f(receiver);
            }
        }
        ExprKind::NewAnon { args, .. } => {
            for arg in args {
                f(arg);
            }
        }
    }
}

fn for_each_expr_child_mut(expr: &mut Expr, f: &mut impl FnMut(&mut Expr)) {
    match &mut expr.kind {
        ExprKind::Const(_)
        | ExprKind::Local(_)
        | ExprKind::OuterThis { .. }
        | ExprKind::New(_)
        | ExprKind::Capture { .. } => {}
        ExprKind::FieldGet { target, .. } => {
            if let Some(target) = target {
                f(target);
            }
        }
        ExprKind::ArrayLoad { array, index } => {
            f(array);
            f(index);
        }
        ExprKind::Invoke { args, .. } => args.iter_mut().for_each(f),
        ExprKind::NewArray { dims, .. } => dims.iter_mut().for_each(f),
        ExprKind::ArrayInit { values, .. } => values.iter_mut().for_each(f),
        ExprKind::Cast { value, .. }
        | ExprKind::UnOp { value, .. }
        | ExprKind::InstanceOf { value, .. }
        | ExprKind::Length(value) => f(value),
        ExprKind::BinOp { lhs, rhs, .. } => {
            f(lhs);
            f(rhs);
        }
        ExprKind::Ternary { cond, then_, else_ } => {
            f(cond);
            f(then_);
            f(else_);
        }
        ExprKind::Lambda { captures, .. } => captures.iter_mut().for_each(f),
        ExprKind::MethodRef { receiver, .. } => {
            if let Some(receiver) = receiver {
                f(receiver);
            }
        }
        ExprKind::NewAnon { args, .. } => args.iter_mut().for_each(f),
    }
}

fn for_each_expr_mut(stmt: &mut Stmt, f: &mut impl FnMut(&mut Expr)) {
    for expr in stmt_exprs_mut(stmt) {
        visit_expr_mut(expr, f);
    }
    for child in stmt_children_mut(stmt) {
        for_each_expr_mut(child, f);
    }
}

fn visit_expr_mut(expr: &mut Expr, f: &mut impl FnMut(&mut Expr)) {
    f(expr);
    for_each_expr_child_mut(expr, &mut |child| visit_expr_mut(child, f));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifier_rules_accept_dollar_names() {
        assert!(is_identifier("Outer$1Local"));
        assert!(is_identifier("Local"));
        assert!(!is_identifier("1Local"));
        assert!(!is_identifier(""));
    }

    fn class_with_super_head(super_head: &str) -> ClassFile {
        let method = MethodInfo {
            flags: AccessFlags::empty(),
            name: Arc::from("<init>"),
            desc: MethodDescriptor::parse("()V").expect("descriptor"),
            signature: None,
            exceptions: Vec::new(),
            code: Some(crate::model::CodeView {
                max_stack: 1,
                max_locals: 1,
                code_len: 3,
                instrs: vec![crate::model::Instruction {
                    pc: 0,
                    len: 3,
                    op: crate::model::Instr::Invoke {
                        kind: crate::model::InvokeKind::Special,
                        owner: ClassRef::new("demo/H$Base"),
                        name: Arc::from("<init>"),
                        desc: MethodDescriptor::parse(super_head).expect("descriptor"),
                    },
                }],
                handlers: Vec::new(),
                lvt: Vec::new(),
                lvtt: Vec::new(),
                frames: Vec::new(),
            }),
        };
        ClassFile {
            major: 52,
            access: AccessFlags::empty(),
            signature: None,
            this_class: ClassRef::new("demo/H$1Local"),
            super_class: Some(ClassRef::new("demo/H$Base")),
            interfaces: Vec::new(),
            fields: Vec::new(),
            methods: vec![Arc::new(method)],
            inner_classes: Vec::new(),
            enclosing: None,
            source_file: None,
        }
    }

    #[test]
    fn an_accessor_marker_on_the_super_head_is_detected_from_bytecode() {
        // `super(...)` targets a private base constructor: the source form lost
        // the marker, so the class cannot be written as a top-level class.
        assert!(accessor_head_trimmed(&class_with_super_head(
            "(ILdemo/H$1;)V"
        )));
        assert!(!accessor_head_trimmed(&class_with_super_head("(I)V")));
        // A marker from another top-level nest is not this nest's accessor.
        assert!(!accessor_head_trimmed(&class_with_super_head(
            "(ILdemo/P$1;)V"
        )));
    }

    fn decl(name: &str) -> ClassDecl {
        ClassDecl {
            name: ClassRef::new(name),
            kind: ClassKind::Local,
            inner_name: None,
            standalone: false,
            captures: Vec::new(),
            initializer: None,
            flags: AccessFlags::empty(),
            super_: Some(ClassRef::new("java/lang/Object")),
            interfaces: Vec::new(),
            signature: None,
            fields: Vec::new(),
            methods: Vec::new(),
            static_init: None,
            inner: Vec::new(),
            enum_constants: Vec::new(),
        }
    }

    fn method_info(name: &str, desc: &str, signature: Option<&str>) -> MethodInfo {
        MethodInfo {
            flags: AccessFlags::empty(),
            name: Arc::from(name),
            desc: MethodDescriptor::parse(desc).expect("descriptor"),
            signature: signature.map(crate::model::SignatureRef::new),
            exceptions: Vec::new(),
            code: None,
        }
    }

    fn method_decl(info: MethodInfo) -> MethodDecl {
        MethodDecl {
            id: crate::ir::unit::MethodId(0),
            info: Arc::new(info),
            body: None,
            elided_params: 0,
            enum_header: false,
            accessor_marker: false,
            override_annotation: false,
            stub: None,
            param_slots: None,
        }
    }

    #[test]
    fn private_nested_types_on_the_enclosing_chain_block_standalone_form() {
        let host = ClassFile {
            major: 52,
            access: AccessFlags::empty(),
            signature: None,
            this_class: ClassRef::new("demo/Host"),
            super_class: Some(ClassRef::new("java/lang/Object")),
            interfaces: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            inner_classes: vec![
                crate::model::InnerClassEntry {
                    inner: ClassRef::new("demo/Host$Priv"),
                    outer: Some(ClassRef::new("demo/Host")),
                    inner_name: Some(Arc::from("Priv")),
                    flags: AccessFlags::PRIVATE | AccessFlags::STATIC,
                },
                crate::model::InnerClassEntry {
                    inner: ClassRef::new("demo/Host$Open"),
                    outer: Some(ClassRef::new("demo/Host")),
                    inner_name: Some(Arc::from("Open")),
                    flags: AccessFlags::STATIC,
                },
                crate::model::InnerClassEntry {
                    inner: ClassRef::new("demo/Host$Priv$Deep"),
                    outer: Some(ClassRef::new("demo/Host$Priv")),
                    inner_name: Some(Arc::from("Deep")),
                    flags: AccessFlags::STATIC,
                },
            ],
            enclosing: None,
            source_file: None,
        };
        let mut host_meta = BTreeMap::new();
        host_meta.insert(ClassRef::new("demo/Host"), host);

        let mut decl = decl("demo/Host$1Local");
        decl.fields.push(FieldDecl {
            info: Arc::new(FieldInfo {
                flags: AccessFlags::empty(),
                name: Arc::from("p"),
                desc: TypeRef::Class(ClassRef::new("demo/Host$Priv")),
                signature: None,
                constant: None,
            }),
            init: None,
        });
        assert!(!standalone_self_contained(&decl, &host_meta));
        decl.fields[0].info = Arc::new(FieldInfo {
            flags: AccessFlags::empty(),
            name: Arc::from("p"),
            desc: TypeRef::Class(ClassRef::new("demo/Host$Priv$Deep")),
            signature: None,
            constant: None,
        });
        assert!(!standalone_self_contained(&decl, &host_meta));
        decl.fields[0].info = Arc::new(FieldInfo {
            flags: AccessFlags::empty(),
            name: Arc::from("p"),
            desc: TypeRef::Class(ClassRef::new("demo/Host$Open")),
            signature: None,
            constant: None,
        });
        assert!(standalone_self_contained(&decl, &host_meta));
        // Missing metadata is fail-open (an external type).
        decl.fields[0].info = Arc::new(FieldInfo {
            flags: AccessFlags::empty(),
            name: Arc::from("p"),
            desc: TypeRef::Class(ClassRef::new("ext/Missing")),
            signature: None,
            constant: None,
        });
        assert!(standalone_self_contained(&decl, &host_meta));
    }

    #[test]
    fn an_undeclared_type_variable_fails_closed() {
        let host_meta = BTreeMap::new();
        let mut decl = decl("demo/Host$1Local");
        decl.methods.push(method_decl(method_info(
            "f",
            "(Ljava/lang/Object;)V",
            Some("(TT;)V"),
        )));
        assert!(!standalone_self_contained(&decl, &host_meta));

        decl.signature = Some(crate::model::SignatureRef::new(
            "<T:Ljava/lang/Object;>Ljava/lang/Object;",
        ));
        assert!(standalone_self_contained(&decl, &host_meta));
    }

    #[test]
    fn escape_is_class_level_only_and_skips_unprinted_parameters() {
        let target = ClassRef::new("demo/H$1Local");
        let mut root = decl("demo/H");
        root.kind = ClassKind::TopLevel;
        let method = method_decl(method_info("f", "(Ldemo/H$1Local;)V", None));
        root.methods.push(method.clone());
        assert!(class_level_uses(&root, &target));
        root.methods[0].elided_params = 1;
        assert!(!class_level_uses(&root, &target));
        root.methods[0].elided_params = 0;
        root.methods[0].accessor_marker = true;
        assert!(!class_level_uses(&root, &target));

        // A body reference is not escape after #94 (the two-layer scope).
        let mut method = method_decl(method_info("f", "()V", None));
        let mut body_types = TypeTable::default();
        let ty = body_types.add_resolved(TypeRef::Class(target.clone()));
        method.body = Some(Body {
            root: Stmt::Seq(vec![Stmt::Expr(Expr::new(
                ExprKind::New(target.clone()),
                ty,
                0,
            ))]),
            types: body_types,
            vars: VarTable::default(),
        });
        root.methods[0] = method;
        assert!(!class_level_escape(&root, &target));
    }

    #[test]
    fn capture_renaming_reserves_every_real_name_first() {
        let mut decl = decl("demo/H$1Local");
        let mut body = Body {
            root: Stmt::Seq(Vec::new()),
            types: TypeTable::default(),
            vars: VarTable::default(),
        };
        for (slot, name) in [(1u16, "x"), (2u16, "x_2")] {
            body.vars.insert(crate::ir::table::VarInfo {
                local: LocalId::new(slot, 0),
                name: Some(Arc::from(name)),
                ty: crate::ir::table::TypeVarId(0),
                decl_bci: None,
                range: None,
                is_param: false,
                is_this: false,
                synthetic: false,
            });
        }
        decl.methods.push(MethodDecl {
            id: crate::ir::unit::MethodId(0),
            info: Arc::new(method_info("f", "()V", None)),
            body: Some(body),
            elided_params: 0,
            enum_header: false,
            accessor_marker: false,
            override_annotation: false,
            stub: None,
            param_slots: None,
        });
        let (mut used, fields) = collect_decl_names(&decl);
        used.extend(fields);
        let conflicting = BTreeSet::from(["x".to_string()]);
        rename_decl_vars(&mut decl, &conflicting, &mut used);
        let names: Vec<String> = decl.methods[0]
            .body
            .as_ref()
            .unwrap()
            .vars
            .vars
            .iter()
            .map(|info| info.name.as_ref().unwrap().to_string())
            .collect();
        assert_eq!(names, vec!["x_3".to_string(), "x_2".to_string()]);
    }

    #[test]
    fn snapshot_local_name_avoids_declared_class_names() {
        let mut body = Body {
            root: Stmt::Seq(Vec::new()),
            types: TypeTable::default(),
            vars: VarTable::default(),
        };
        body.vars.insert(crate::ir::table::VarInfo {
            local: LocalId::new(1, 0),
            name: Some(Arc::from("cap$32768")),
            ty: crate::ir::table::TypeVarId(0),
            decl_bci: None,
            range: None,
            is_param: false,
            is_this: false,
            synthetic: false,
        });
        let forbidden = BTreeSet::from(["cap$32768_1".to_string()]);
        assert_eq!(unique_local_name(&body, 0x8000, &forbidden), "cap$32768_2");
    }

    #[test]
    fn static_members_and_a_static_initializer_disqualify_inline_shape() {
        let plain = class_with_super_head("()V");
        assert!(!has_static_members(&plain));

        let mut with_field = class_with_super_head("()V");
        with_field.fields.push(Arc::new(FieldInfo {
            flags: AccessFlags::STATIC | AccessFlags::FINAL | AccessFlags::SYNTHETIC,
            name: Arc::from("$assertionsDisabled"),
            desc: TypeRef::boolean(),
            signature: None,
            constant: None,
        }));
        assert!(has_static_members(&with_field));

        let mut with_clinit = class_with_super_head("()V");
        with_clinit.methods.push(Arc::new(MethodInfo {
            flags: AccessFlags::STATIC,
            name: Arc::from("<clinit>"),
            desc: MethodDescriptor::parse("()V").expect("descriptor"),
            signature: None,
            exceptions: Vec::new(),
            code: None,
        }));
        assert!(has_static_members(&with_clinit));
    }

    #[test]
    fn fold_captures_keeps_declared_parameters_and_their_slots() {
        // javac orders a local class constructor as `(outer this?, declared
        // parameters..., captured values...)`: captures are not a leading run.
        // This descriptor is `(H, String value, int seed)` with `value`
        // declared and `seed` captured.
        let host = ClassRef::new("demo/H");
        let target = ClassRef::new("demo/H$1Local");
        let string = TypeRef::Class(ClassRef::new("java/lang/String"));
        let class = ClassFile {
            major: 52,
            access: AccessFlags::empty(),
            signature: None,
            this_class: target.clone(),
            super_class: Some(ClassRef::new("java/lang/Object")),
            interfaces: Vec::new(),
            fields: vec![
                Arc::new(FieldInfo {
                    flags: AccessFlags::FINAL,
                    name: Arc::from("value"),
                    desc: string.clone(),
                    signature: None,
                    constant: None,
                }),
                Arc::new(FieldInfo {
                    flags: AccessFlags::FINAL | AccessFlags::SYNTHETIC,
                    name: Arc::from("this$0"),
                    desc: TypeRef::Class(host.clone()),
                    signature: None,
                    constant: None,
                }),
                Arc::new(FieldInfo {
                    flags: AccessFlags::FINAL | AccessFlags::SYNTHETIC,
                    name: Arc::from("val$seed"),
                    desc: TypeRef::int(),
                    signature: None,
                    constant: None,
                }),
            ],
            methods: Vec::new(),
            inner_classes: Vec::new(),
            enclosing: None,
            source_file: None,
        };

        let mut ctor_types = TypeTable::default();
        let this_ty = ctor_types.add_resolved(TypeRef::Class(target.clone()));
        let string_ty = ctor_types.add_resolved(string.clone());
        let int_ty = ctor_types.add_resolved(TypeRef::int());
        let local0 = LocalId::new(0, 0);
        let local1 = LocalId::new(1, 0);
        let local2 = LocalId::new(2, 0);
        let local3 = LocalId::new(3, 0);
        let field_assign = |name: &str, desc: TypeRef, slot: LocalId, slot_ty| Stmt::Assign {
            target: LValue::Field {
                target: Some(Expr::new(ExprKind::Local(local0), this_ty, 0)),
                owner: target.clone(),
                name: Arc::from(name),
                desc,
                is_static: false,
            },
            op: None,
            value: Expr::new(ExprKind::Local(slot), slot_ty, 0),
        };
        let ctor_body = Body {
            root: Stmt::Seq(vec![
                field_assign("this$0", TypeRef::Class(host.clone()), local1, this_ty),
                field_assign("value", string.clone(), local2, string_ty),
                field_assign("val$seed", TypeRef::int(), local3, int_ty),
            ]),
            types: ctor_types,
            vars: VarTable::default(),
        };
        let mut decl = decl("demo/H$1Local");
        let mut ctor = method_decl(method_info(
            "<init>",
            "(Ldemo/H;Ljava/lang/String;I)V",
            None,
        ));
        ctor.body = Some(ctor_body);
        decl.methods.push(ctor);
        // A method of the local class itself also constructs `new Local(...)`
        // with the capture arguments in the original descriptor positions.
        let mut make = method_decl(method_info("make", "()V", None));
        let zero = crate::ir::table::TypeVarId(0);
        make.body = Some(Body {
            root: Stmt::Seq(vec![Stmt::Expr(Expr::new(
                ExprKind::Invoke {
                    kind: crate::model::InvokeKind::Special,
                    owner: target.clone(),
                    name: Arc::from("<init>"),
                    desc: MethodDescriptor::parse("(Ldemo/H;Ljava/lang/String;I)V")
                        .expect("descriptor"),
                    args: vec![
                        Expr::new(ExprKind::New(target.clone()), zero, 0),
                        Expr::new(ExprKind::Local(local1), zero, 0),
                        Expr::new(ExprKind::Const(crate::model::Constant::Int(7)), zero, 0),
                        Expr::new(ExprKind::Local(local3), zero, 0),
                    ],
                },
                zero,
                0,
            ))]),
            types: TypeTable::default(),
            vars: VarTable::default(),
        });
        decl.methods.push(make);

        let mut host_types = TypeTable::default();
        let host_int = host_types.add_resolved(TypeRef::int());
        let mut host_vars = VarTable::default();
        host_vars.insert(crate::ir::table::VarInfo {
            local: local1,
            name: Some(Arc::from("seed")),
            ty: host_int,
            decl_bci: None,
            range: None,
            is_param: true,
            is_this: false,
            synthetic: false,
        });
        let host_body = Body {
            root: Stmt::Seq(Vec::new()),
            types: host_types,
            vars: host_vars,
        };
        let call_sites = vec![vec![
            Expr::new(ExprKind::New(target.clone()), host_int, 0),
            Expr::new(ExprKind::Local(local0), host_int, 0),
            Expr::new(ExprKind::Const(crate::model::Constant::Int(1)), host_int, 0),
            Expr::new(ExprKind::Local(local1), host_int, 0),
        ]];

        let folded = fold_captures(&mut decl, &class, &host_body, &call_sites, &target, false)
            .expect("captures fold");
        assert!(matches!(folded.0, FoldMode::Clean));
        assert_eq!(folded.1.len(), 2);
        let ctor = &decl.methods[0];
        assert_eq!(ctor.info.desc.to_string(), "(Ljava/lang/String;)V");
        assert_eq!(ctor.param_slots, Some(vec![2]));
        assert_eq!(folded.2, vec![0, 2]);
        let make = decl
            .methods
            .iter()
            .find(|method| &*method.info.name == "make")
            .expect("make method");
        let Stmt::Seq(stmts) = &make.body.as_ref().expect("body").root else {
            panic!("expected a seq");
        };
        let Stmt::Expr(Expr {
            kind: ExprKind::Invoke { args, .. },
            ..
        }) = &stmts[0]
        else {
            panic!("expected a constructor invoke");
        };
        assert_eq!(args.len(), 2, "New plus the declared argument");
        assert!(matches!(
            args[1].kind,
            ExprKind::Const(crate::model::Constant::Int(7))
        ));
    }

    #[test]
    fn prune_capture_args_drops_the_captured_parameter_positions() {
        let target = ClassRef::new("demo/H$1Local");
        let mut types = TypeTable::default();
        let int = types.add_resolved(TypeRef::int());
        let arg =
            |value: i32| Expr::new(ExprKind::Const(crate::model::Constant::Int(value)), int, 0);
        let mut expr = Expr::new(
            ExprKind::Invoke {
                kind: crate::model::InvokeKind::Special,
                owner: target.clone(),
                name: Arc::from("<init>"),
                desc: MethodDescriptor::parse("(Ldemo/H;Ljava/lang/String;I)V")
                    .expect("descriptor"),
                args: vec![
                    Expr::new(ExprKind::New(target.clone()), int, 0),
                    arg(1), // this$0
                    arg(2), // declared `value`
                    arg(3), // captured seed
                ],
            },
            int,
            0,
        );
        prune_capture_args_expr(&mut expr, &target, &[0, 2]);
        let ExprKind::Invoke { args, .. } = &expr.kind else {
            panic!("expected an invoke");
        };
        assert_eq!(args.len(), 2, "New plus the declared argument");
        assert!(matches!(
            args[1].kind,
            ExprKind::Const(crate::model::Constant::Int(2))
        ));
    }

    #[test]
    fn outer_level_walks_binary_name_segments() {
        let using = ClassRef::new("p/Outer$1Local$1Inner");
        assert_eq!(
            outer_level(&using, &ClassRef::new("p/Outer$1Local")),
            Some(1)
        );
        assert_eq!(outer_level(&using, &ClassRef::new("p/Outer")), Some(0));
        assert_eq!(outer_level(&using, &ClassRef::new("p/Other")), None);
    }
}
