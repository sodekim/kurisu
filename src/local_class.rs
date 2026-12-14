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
use crate::ir::unit::{CaptureBinding, ClassDecl, ClassKind, Unit};
use crate::ir::value::LocalId;
use crate::ir::walk::find_class_mut;
use crate::model::{
    is_local_like, AccessFlags, ClassFile, ClassRef, FieldInfo, ImplMethod, MethodDescriptor,
    MethodInfo, TypeRef,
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
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FoldMode {
    Clean,
    Snapshot,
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

    let illegal = illegal_standalone(&ordered, host_meta, &forced);
    for (_, name, mut candidate) in ordered {
        let verdict = place_one(
            unit,
            &mut outcome,
            &mut candidate,
            &names,
            lambda_hosts,
            &forced,
            &illegal,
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
    outcome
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

    let method_index = match &enclosing.method {
        Some((name, desc)) => {
            if is_lambda_host(lambda_hosts, &host_name, name, desc) {
                return standalone(candidate, outcome, DiagCode::LocalClassInLambda, illegal);
            }
            host_decl.methods.iter().position(|method| {
                method.info.name.as_ref() == name.as_ref() && &method.info.desc == desc
            })
        }
        None => scan_host_methods(&host_decl, &decl_name),
    };
    let Some(method_index) = method_index else {
        // No use point: the class is dead code, but a same-package top-level
        // class is still writable (ADR 0015 §8 tier 4).
        return standalone(
            candidate,
            outcome,
            DiagCode::AnonymousShapeDiverged,
            illegal,
        );
    };
    let Some(method) = host_decl.methods.get(method_index) else {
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

    let kind = match self_entry(&class).and_then(|entry| entry.inner_name.clone()) {
        Some(name) => {
            if !is_identifier(&name) {
                return standalone(candidate, outcome, DiagCode::StandaloneIllegal, illegal);
            }
            ClassKind::Local
        }
        None => ClassKind::Anonymous,
    };
    let call_sites = collect_call_sites(&body, &decl_name);
    let host_is_static = method
        .info
        .flags
        .contains(crate::model::AccessFlags::STATIC);
    // ADR 0015 §8 (v0.3): a base that wants a foreign enclosing instance has no
    // source form, inline or standalone. Decide that before the inline shape
    // checks so a second use point cannot turn it into a tier-4 fallback.
    if kind == ClassKind::Anonymous
        && anonymous_foreign_outer(&class, &candidate.decl, &call_sites, host_is_static)
    {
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
    if kind == ClassKind::Local && call_sites.is_empty() {
        return standalone(
            candidate,
            outcome,
            DiagCode::AnonymousShapeDiverged,
            illegal,
        );
    }
    if kind == ClassKind::Local && has_static_members(&class) {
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
            method_index,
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
        let Some((mode, bindings)) = fold_captures(
            &mut candidate.decl,
            &class,
            &body,
            &call_sites,
            &decl_name,
            host_is_static,
        ) else {
            return standalone(candidate, outcome, DiagCode::CaptureDiverged, illegal);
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
            method_index,
            if mode == FoldMode::Clean {
                capture_fields(&class).len()
            } else {
                0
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
) -> BTreeSet<ClassRef> {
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
            if bad_name || bad_super {
                illegal.insert(name.clone());
                changed = true;
            }
        }
        if !changed {
            return illegal;
        }
    }
}

fn decl_uses_class(decl: &ClassDecl, target: &ClassRef) -> bool {
    if class_level_uses(decl, target) {
        return true;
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
    class
        .methods
        .iter()
        .any(|method| method.flags.contains(AccessFlags::STATIC) && &*method.name != "<clinit>")
        || class
            .fields
            .iter()
            .any(|field| field.flags.contains(AccessFlags::STATIC) && field.constant.is_none())
}

fn class_level_escape(root: &ClassDecl, target: &ClassRef) -> bool {
    if class_level_uses(root, target) {
        return true;
    }
    for inner in &root.inner {
        if class_level_escape(inner, target) {
            return true;
        }
    }
    for method in &root.methods {
        if let Some(body) = &method.body {
            if let Some(class) = class_in_stmt(&body.root) {
                if class.name == *target || class_level_uses(class, target) {
                    return true;
                }
            }
        }
    }
    false
}

fn class_in_stmt(stmt: &Stmt) -> Option<&ClassDecl> {
    match stmt {
        Stmt::LocalClass(class) => Some(class),
        Stmt::Seq(stmts) => stmts.iter().find_map(class_in_stmt),
        Stmt::If { then_, else_, .. } => {
            class_in_stmt(then_).or_else(|| else_.as_ref().and_then(|else_| class_in_stmt(else_)))
        }
        _ => None,
    }
}

fn class_level_uses(decl: &ClassDecl, target: &ClassRef) -> bool {
    if decl
        .fields
        .iter()
        .any(|field| matches!(&field.info.desc, TypeRef::Class(class) if class == target))
    {
        return true;
    }
    if decl.interfaces.iter().any(|class| class == target) || decl.super_.as_ref() == Some(target) {
        return true;
    }
    decl.methods.iter().any(|method| {
        method
            .info
            .desc
            .params
            .iter()
            .chain(std::iter::once(&method.info.desc.ret))
            .any(|ty| matches!(ty, TypeRef::Class(class) if class == target))
    })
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

fn is_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first == '_' || first == '$' || first.is_alphabetic())
        && chars.all(|ch| ch == '_' || ch == '$' || ch.is_alphanumeric())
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
fn scan_host_methods(decl: &ClassDecl, target: &ClassRef) -> Option<usize> {
    decl.methods.iter().position(|method| {
        method
            .body
            .as_ref()
            .is_some_and(|body| stmt_uses_class(&body.root, target))
    })
}

fn stmt_uses_class(stmt: &Stmt, target: &ClassRef) -> bool {
    stmt_exprs(stmt)
        .iter()
        .any(|expr| expr_uses_class(expr, target))
        || stmt_children(stmt)
            .iter()
            .any(|child| stmt_uses_class(child, target))
        || matches!(stmt, Stmt::LocalClass(class) if class.name == *target)
}

fn expr_uses_class(expr: &Expr, target: &ClassRef) -> bool {
    let mut found = match &expr.kind {
        ExprKind::New(class) => class == target,
        _ => false,
    };
    for_each_expr_child(expr, &mut |child| {
        if expr_uses_class(child, target) {
            found = true;
        }
    });
    found
}

fn fold_captures(
    decl: &mut ClassDecl,
    class: &ClassFile,
    host_body: &Body,
    call_sites: &[Vec<Expr>],
    target: &ClassRef,
    host_is_static: bool,
) -> Option<(FoldMode, Vec<CaptureBinding>)> {
    let captures = capture_fields(class);
    if captures.is_empty() {
        return Some((FoldMode::Clean, Vec::new()));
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
    if param_map.len() != captures.len() || call_sites.is_empty() {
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
    let bindings: Vec<CaptureBinding> = if safe {
        let mut bindings = Vec::with_capacity(captures.len());
        for source in sources.iter().flatten() {
            bindings.push(CaptureBinding {
                source: rewrite_capture_source(source.clone(), target, host_is_static),
                types: Arc::new(host_body.types.clone()),
                vars: Arc::new(host_body.vars.clone()),
            });
        }
        bindings
    } else {
        let mut expanded = Vec::with_capacity(captures.len());
        for (index, field) in captures.iter().enumerate() {
            let source = sources[index].clone()?;
            expanded.push(CaptureBinding {
                source: rewrite_capture_source(source, target, host_is_static),
                types: Arc::new(host_body.types.clone()),
                vars: Arc::new(host_body.vars.clone()),
            });
            let _ = field;
        }
        expanded
    };

    // For a local class the snapshot form still inlines: synthetic fields,
    // parameters and constructor assignments stay.
    if !safe {
        return Some((FoldMode::Snapshot, Vec::new()));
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
    let capture_count = captures.len();
    for method in &mut decl.methods {
        if &*method.info.name != "<init>" {
            continue;
        }
        let mut desc = method.info.desc.clone();
        if desc.params.len() < capture_count {
            return None;
        }
        desc.params.drain(0..capture_count);
        method.info = Arc::new(MethodInfo {
            flags: method.info.flags,
            name: method.info.name.clone(),
            desc,
            signature: None,
            exceptions: method.info.exceptions.clone(),
            code: None,
        });
        method.elided_params = 0;
    }
    Some((FoldMode::Clean, bindings))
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

fn capture_param_map(
    body: &Body,
    captures: &[Arc<FieldInfo>],
    desc: &MethodDescriptor,
) -> BTreeMap<String, usize> {
    let mut slots = Vec::new();
    let mut slot = 1u16;
    for param in &desc.params {
        slots.push(slot);
        slot = slot.saturating_add(param.slot_width());
    }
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
    for expr in stmt_exprs(stmt) {
        let mut found = Vec::new();
        collect_call_sites_expr(expr, target, &mut found);
        sites.extend(found);
    }
    for child in stmt_children(stmt) {
        collect_call_sites_stmt(child, target, sites);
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
    method_index: usize,
    drop_args: usize,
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
    let Some(method) = host_decl.methods.get_mut(method_index) else {
        return false;
    };
    let Some(body) = method.body.as_mut() else {
        return false;
    };
    if drop_args > 0 {
        prune_capture_args(&mut body.root, target, drop_args);
    }
    insert_local_in_body(body, target, decl) > 0
}

fn prune_capture_args(stmt: &mut Stmt, target: &ClassRef, drop_args: usize) {
    for expr in stmt_exprs_mut(stmt) {
        prune_capture_args_expr(expr, target, drop_args);
    }
    for child in stmt_children_mut(stmt) {
        prune_capture_args(child, target, drop_args);
    }
}

fn prune_capture_args_expr(expr: &mut Expr, target: &ClassRef, drop_args: usize) {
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
            let end = (1 + drop_args).min(args.len());
            args.drain(1..end);
        }
    }
    for_each_expr_child_mut(expr, &mut |child| {
        prune_capture_args_expr(child, target, drop_args)
    });
}

fn insert_local_in_body(body: &mut Body, target: &ClassRef, decl: ClassDecl) -> usize {
    if count_refs_stmt(&body.root, target) == 0 {
        return 0;
    }
    let name = decl.name.clone();
    let mut stmt = Stmt::LocalClass(Box::new(decl));
    if insert_at_lca(&mut body.root, &name, &mut stmt) {
        1
    } else {
        0
    }
}

#[allow(clippy::too_many_arguments)]
fn insert_anonymous(
    unit: &mut Unit,
    outcome: &mut LocalOutcome,
    candidate: &mut LocalCandidate,
    target: &ClassRef,
    host: &ClassRef,
    method_index: usize,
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
    let method = host_decl.methods.get_mut(method_index)?;
    let body = method.body.as_mut()?;

    let mut mode = FoldMode::Clean;
    let mut bindings: Vec<CaptureBinding> = Vec::new();
    let mut field_binding: BTreeMap<String, usize> = BTreeMap::new();
    for field in &captures {
        let param = *param_map.get(&field.name.to_string())?;
        let arg = site.get(param + 1)?;
        let safe = source_is_safe(arg, &body.vars, &writes, target, host_is_static);
        let source = if safe {
            rewrite_capture_source(arg.clone(), target, host_is_static)
        } else {
            mode = FoldMode::Snapshot;
            let ty = body.types.add_resolved(body.types.resolved(arg.ty));
            let local = allocate_slot(body);
            let name = unique_local_name(body, local.slot);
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
        };
        let index = bindings.len();
        field_binding.insert(field.name.to_string(), index);
        bindings.push(CaptureBinding {
            source,
            types: Arc::new(body.types.clone()),
            vars: Arc::new(body.vars.clone()),
        });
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

fn unique_local_name(body: &Body, slot: u16) -> String {
    let mut name = format!("cap${slot}");
    let mut suffix = 0;
    while body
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
    for expr in stmt_exprs_mut(stmt) {
        count += replace_new_anon_expr(expr, target, base, args, class);
    }
    for child in stmt_children_mut(stmt) {
        count += replace_new_anon_stmt(child, target, base, args, class);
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
    for child in stmt_children(stmt) {
        count += count_refs_stmt(child, target);
    }
    count
}

fn count_refs_expr(expr: &Expr, target: &ClassRef) -> usize {
    let mut count = match &expr.kind {
        ExprKind::New(class) if class == target => 1,
        _ => 0,
    };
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
