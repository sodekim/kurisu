//! The batch layer: per-candidate driving, output units, the write plan, the
//! summary line and exit-code aggregation (spec §7.2, ADR 0015 §1,
//! ADR 0017 §1–§6).
//!
//! One run processes one input unit. Every output unit is decompiled on its
//! own (a panic in one class never aborts the batch), the files are written in
//! output-root byte order through [`write::Writer`], and the result is
//! aggregated as `7 > 6 > 4 > 0`.
//!
//! A member folds into its host's `inner`; local and anonymous classes are
//! driven per output unit and handed to `local_class`, which either inlines
//! them into the host body or writes them as same-package top-level classes
//! (ADR 0015 §1/§8).

pub(crate) mod roots;
pub(crate) mod write;

use std::collections::BTreeMap;
use std::panic::{self, AssertUnwindSafe};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use crate::classfile;
use crate::classpool::{ClassPool, PoolView};
use crate::diag::{DiagCode, DiagError, PassReport, PassStats, Stage, StructureStats};
use crate::drive::{self, Artifact, MethodOutcome, Options, PassId, Report};
use crate::emit;
use crate::enum_body;
use crate::hierarchy::{AncestorCache, TypeHierarchy};
use crate::inits;
use crate::input::{self, sniff, CandidateState, InputUnit};
use crate::ir::unit::{ClassDecl, Unit};
use crate::local_class::{self, LocalCandidate};
use crate::model::{ClassFile, ClassRef, NestPlan, SyntheticPlan};
use crate::nest;

/// What happened to one candidate class (spec §3.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnitVerdict {
    /// The class owns a `.java` file.
    Output,
    /// The class is a member class folded into its host's file.
    Folded,
    /// The class has no output at all.
    Failed,
}

/// One candidate class of the unit (spec §3.3).
#[derive(Clone, Debug)]
pub struct CandidateReport {
    /// Internal name (`/` separated); the entry location when the header was
    /// too damaged to name the class.
    pub class: String,
    pub verdict: UnitVerdict,
    /// Output file relative to the output root, for `Output`/`Folded`.
    pub file: Option<String>,
    /// Root cause when the verdict is `Failed`.
    pub failure: Option<DiagCode>,
    /// Degraded-form warnings that hit this class, de-duplicated and sorted by
    /// code string: standalone fallback, capture snapshots, kept accessors and
    /// kept switch maps (ADR 0015 §9, ADR 0022 §10).
    pub degraded: Vec<DiagCode>,
    /// Per-method report; `None` when the class produced no output.
    pub report: Option<Report>,
    /// This class's dump when `Options.dump` asks for one (spec §3.3): the same
    /// `Artifact::Dump` a single class input would return, computed from the
    /// class's own IR by the shared pipeline (ADR 0024 §4). `None` when no dump
    /// was requested, or when the class produced no output at all.
    pub dump: Option<Artifact>,
}

/// The batch summary and the single source of the `kurisu: summary:` line
/// (spec §7.4, ADR 0017 §3).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    /// Candidate classes attempted (version mismatch, damaged entries,
    /// `MissingHost` and cascaded classes included).
    pub candidates: u32,
    /// `.java` files actually written.
    pub files: u32,
    /// Candidates with no output file at all, write failures included.
    pub failed: u32,
    /// Entries deliberately not attempted: `module-info`, `package-info` and
    /// duplicate entries (multi-release entries never reach this count).
    pub skipped: u32,
    /// Placeholder method bodies in the written source.
    pub placeholders: u32,
    /// Written classes that came out in a degraded form, de-duplicated by
    /// class.
    pub degraded: u32,
}

impl std::fmt::Display for Summary {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "candidates={} files={} failed={} skipped={} placeholders={} degraded={}",
            self.candidates,
            self.files,
            self.failed,
            self.skipped,
            self.placeholders,
            self.degraded
        )
    }
}

/// Result of one batch run (spec §3.3).
#[derive(Clone, Debug)]
pub struct BatchOutput {
    /// Candidate reports in internal-name byte order.
    pub candidates: Vec<CandidateReport>,
    /// Successfully written files, relative to the output root, `/` separated,
    /// in write-plan order.
    pub writes: Vec<String>,
    pub summary: Summary,
}

impl BatchOutput {
    /// Batch exit code (ADR 0017 §1): `7 > 6 > 4 > 0`.
    pub fn exit_code(&self) -> u8 {
        if self
            .candidates
            .iter()
            .any(|candidate| candidate.failure == Some(DiagCode::WriteFailed))
        {
            return 7;
        }
        if self.summary.failed > 0 {
            return 6;
        }
        if self.summary.placeholders > 0 {
            return 4;
        }
        0
    }
}

/// One batch run: the public result plus the diagnostics the CLI prints.
pub(crate) struct BatchRun {
    pub(crate) output: BatchOutput,
    /// Diagnostic lines in contract order: unit-level first, then per
    /// candidate in internal-name byte order (spec §7.4).
    pub(crate) diags: Vec<String>,
}

/// Decompile one input unit to an output tree (spec §3.3).
///
/// `Err` is reserved for unit-level failures, output-root preflight failures
/// and caller mistakes (a missing [`Options::out`]); a class that cannot be
/// written out is a [`CandidateReport`] with [`UnitVerdict::Failed`].
pub fn decompile_unit(input: &Path, opts: &Options) -> Result<BatchOutput, DiagError> {
    run(input, opts).map(|run| run.output)
}

pub(crate) fn run(input: &Path, opts: &Options) -> Result<BatchRun, DiagError> {
    let Some(out) = opts.out.clone() else {
        return Err(unit_error("decompile_unit needs Options.out"));
    };
    let kind = sniff::detect(input)?;
    let mut unit = InputUnit::build(input, kind)?;
    let plan = roots::plan(&unit)?;
    // Every unit-level check that can fail comes before the output root is
    // touched: a `-cp` entry or an input problem never leaves a tree behind
    // (ADR 0017 §1).
    let source: Rc<dyn input::ClassSource> = Rc::new(unit.source());
    let pool = drive::open_pool(opts, Some(source))?;
    write::preflight(&out)?;

    let mut diags: Vec<String> = unit
        .unit_diagnostics()
        .iter()
        .map(|diag| diag.render())
        .collect();
    let mut writer = write::Writer::new(out);
    let mut outcomes: Vec<CandidateOutcome> = Vec::new();

    for planned in &plan.units {
        let mut unit_outcomes =
            drive_output_unit(&mut unit, planned, &plan, opts, &pool, &mut writer);
        outcomes.append(&mut unit_outcomes);
    }

    // Everything that never became part of an output unit: version
    // mismatches, damaged entries, candidates whose own classfile did not
    // parse, and members whose host is not in the unit.
    for candidate in unit.candidates() {
        match candidate.state {
            CandidateState::Duplicate => {}
            CandidateState::UnsupportedVersion | CandidateState::BrokenHeader => {
                let class = candidate
                    .class
                    .as_ref()
                    .map(|class| class.as_str().to_string())
                    .unwrap_or_else(|| candidate.location.clone());
                let failure = candidate
                    .diags
                    .first()
                    .map(|diag| diag.code)
                    .unwrap_or(DiagCode::InvalidClassfile);
                outcomes.push(CandidateOutcome::failed(
                    class,
                    failure,
                    entry_diags(&candidate.diags),
                ));
            }
            CandidateState::Ready => {
                let Some(class) = candidate.class.as_ref() else {
                    continue;
                };
                if plan.skipped.contains(class) {
                    continue;
                }
                if let Some(error) = plan.broken.get(class) {
                    let mut lines = entry_diags(&candidate.diags);
                    lines.push(error.render_line(class.as_str()));
                    outcomes.push(CandidateOutcome::failed(
                        class.as_str().to_string(),
                        error.code,
                        lines,
                    ));
                    continue;
                }
                if let Some(host) = plan.missing_host.get(class) {
                    let error = DiagError::new(
                        Stage::Input,
                        DiagCode::MissingHost,
                        format!(
                            "host {} is not in the input unit, so {} has no place to live",
                            host.as_str(),
                            class.as_str()
                        ),
                    );
                    let mut lines = entry_diags(&candidate.diags);
                    lines.push(error.render_line(class.as_str()));
                    outcomes.push(CandidateOutcome::failed(
                        class.as_str().to_string(),
                        DiagCode::MissingHost,
                        lines,
                    ));
                }
                if let Some(host) = plan.enum_body_unhosted.get(class) {
                    // Two shapes land here (ADR 0021 §6). The host is *in* the
                    // unit but cannot be written — its own host chain is
                    // missing, so the enum itself fails `MissingHost` — or the
                    // host is absent entirely (not an entry, `-cp`-only, or its
                    // classfile did not parse). The message must say which.
                    let message = if plan.meta.contains_key(host) {
                        let because = match plan.missing_host.get(host) {
                            Some(missing) => format!(
                                "its own host {} is not in the input unit",
                                missing.as_str()
                            ),
                            None => "it has no writable place in this unit".to_string(),
                        };
                        format!(
                            "host enum {} is in the input unit but cannot be written ({because}), so constant body {} has no place to live",
                            host.as_str(),
                            class.as_str()
                        )
                    } else {
                        // Absent, `-cp`-only, or a classfile that did not even
                        // survive enumeration: all of them leave the body with
                        // no host to write into.
                        format!(
                            "host enum {} is not a usable class of the input unit, so constant body {} has no place to live",
                            host.as_str(),
                            class.as_str()
                        )
                    };
                    let error =
                        DiagError::new(Stage::Emit, DiagCode::EnumConstantBodyUnhosted, message);
                    let mut lines = entry_diags(&candidate.diags);
                    lines.push(error.render_line(class.as_str()));
                    outcomes.push(CandidateOutcome::failed(
                        class.as_str().to_string(),
                        DiagCode::EnumConstantBodyUnhosted,
                        lines,
                    ));
                    continue;
                }
                if let Some(host) = plan.unhosted.get(class) {
                    let error = DiagError::new(
                        Stage::Emit,
                        DiagCode::LocalClassUnhosted,
                        format!(
                            "host {} is not in the input unit, so local class {} cannot be placed",
                            host.as_str(),
                            class.as_str()
                        ),
                    );
                    let mut lines = entry_diags(&candidate.diags);
                    lines.push(error.render_line(class.as_str()));
                    outcomes.push(CandidateOutcome::failed(
                        class.as_str().to_string(),
                        DiagCode::LocalClassUnhosted,
                        lines,
                    ));
                }
                // Roots and folded members were reported while their unit ran.
            }
        }
    }

    outcomes.sort_by(|left, right| {
        left.report
            .class
            .as_bytes()
            .cmp(right.report.class.as_bytes())
    });
    for outcome in &outcomes {
        diags.extend(outcome.diags.iter().cloned());
    }
    let output = summarize(outcomes, plan.candidates, unit.skipped_entries(), &writer);
    Ok(BatchRun { output, diags })
}

/// Drive one output unit: root plus folded members, the local/anonymous
/// classes (`local_class`), and one write per output root.
fn drive_output_unit(
    unit: &mut InputUnit,
    planned: &roots::PlannedUnit,
    plan: &roots::BatchPlan,
    opts: &Options,
    pool: &ClassPool,
    writer: &mut write::Writer,
) -> Vec<CandidateOutcome> {
    let mut outcomes = Vec::new();

    if writer.depends_on_failed_root(&planned.root) {
        for member in &planned.members {
            outcomes.push(CandidateOutcome::cascaded(
                member.as_str().to_string(),
                DiagCode::WriteFailed,
            ));
        }
        for body in &planned.enum_bodies {
            outcomes.push(CandidateOutcome::cascaded(
                body.as_str().to_string(),
                DiagCode::WriteFailed,
            ));
        }
        for local in &planned.locals {
            outcomes.push(CandidateOutcome::cascaded(
                local.as_str().to_string(),
                DiagCode::WriteFailed,
            ));
        }
        outcomes.push(CandidateOutcome::cascaded(
            planned.root.as_str().to_string(),
            DiagCode::WriteFailed,
        ));
        return outcomes;
    }

    // An enum whose constant body classfile is not in the unit cannot be
    // promoted: the enum is the failure, the whole unit follows (ADR 0021 §5/§6).
    for candidate in std::iter::once(&planned.root).chain(planned.members.iter()) {
        if let Some(body) = plan.missing_bodies.get(candidate) {
            let error = enum_body::unsupported_constructed_body(candidate.as_str(), body.as_str());
            unit_failure(&mut outcomes, planned, candidate, &error);
            writer.fail_root(&planned.root);
            return outcomes;
        }
    }

    let cursor = std::rc::Rc::new(std::cell::RefCell::new(crate::diag::PoolCursor::new(
        &opts.budget,
    )));
    let pool_report = std::rc::Rc::new(crate::classpool::PoolReport::default());
    // One ancestor cache per output unit: root, members and locals share it
    // (ADR 0023 §7). Eviction only changes re-read cost.
    let hierarchy_cache = AncestorCache::default();

    let unit_plan = &plan.unit_plan;
    // One synthetic plan per output unit: a `$access$NNN` helper or a kept
    // `$SwitchMap$` field is a fact about the whole `.java`, not about the
    // class that happened to need it first (ADR 0022 §7).
    let mut synth = SyntheticPlan::new();

    let root_class = match load_class(unit, plan, &planned.root) {
        Ok(class) => class,
        Err(error) => {
            unit_failure(&mut outcomes, planned, &planned.root.clone(), &error);
            writer.fail_root(&planned.root);
            return outcomes;
        }
    };
    let root_view = PoolView::shared(&root_class, pool, cursor.clone(), pool_report.clone());
    let root_hierarchy = TypeHierarchy::new(
        &root_view,
        root_view.report(),
        &hierarchy_cache,
        opts.budget.max_hierarchy_nodes,
    );
    let mut root_nest = nest::plan(&root_class);
    root_nest.hosts_in_emit_unit = true;
    let root_outcome = match isolate(|| {
        drive::decompile_methods(
            &root_class,
            opts,
            &root_view,
            &root_hierarchy,
            &root_nest,
            true,
            unit_plan,
            &mut synth,
        )
    }) {
        Ok(Ok(outcome)) => outcome,
        Ok(Err(error)) => {
            unit_failure(&mut outcomes, planned, &planned.root.clone(), &error);
            writer.fail_root(&planned.root);
            return outcomes;
        }
        Err(_) => {
            let error = internal_panic(&planned.root);
            unit_failure(&mut outcomes, planned, &planned.root.clone(), &error);
            writer.fail_root(&planned.root);
            return outcomes;
        }
    };

    let mut members: Vec<ClassIr> = Vec::new();
    for member in &planned.members {
        let member_class = match load_class(unit, plan, member) {
            Ok(class) => class,
            Err(error) => {
                unit_failure(&mut outcomes, planned, member, &error);
                writer.fail_root(&planned.root);
                return outcomes;
            }
        };
        let view = PoolView::shared(&member_class, pool, cursor.clone(), pool_report.clone());
        let hierarchy = TypeHierarchy::new(
            &view,
            view.report(),
            &hierarchy_cache,
            opts.budget.max_hierarchy_nodes,
        );
        let mut member_nest = nest::plan(&member_class);
        member_nest.hosts_in_emit_unit = true;
        let driven = isolate(|| {
            drive::decompile_methods(
                &member_class,
                opts,
                &view,
                &hierarchy,
                &member_nest,
                true,
                unit_plan,
                &mut synth,
            )
        });
        match driven {
            Ok(Ok(outcome)) => members.push(ClassIr {
                class: member_class,
                nest: member_nest,
                outcome,
            }),
            Ok(Err(error)) => {
                unit_failure(&mut outcomes, planned, member, &error);
                writer.fail_root(&planned.root);
                return outcomes;
            }
            Err(_) => {
                let error = internal_panic(member);
                unit_failure(&mut outcomes, planned, member, &error);
                writer.fail_root(&planned.root);
                return outcomes;
            }
        }
    }

    // Every body of the unit is driven before anything is assembled: only then
    // is the synthetic plan complete, and only then can `prepare` decide which
    // declarations exist (ADR 0022 §7).
    let mut local_reports: BTreeMap<String, (Report, Vec<(usize, DiagError)>)> = BTreeMap::new();
    // Dumps of the classes that were driven here and are reported later (locals,
    // deferred members, constant bodies): the artifact belongs to the class, the
    // report is only built once the whole output unit is assembled (spec §3.3).
    let mut local_dumps: BTreeMap<String, Option<Artifact>> = BTreeMap::new();
    let mut local_failures: BTreeMap<String, (DiagCode, String)> = BTreeMap::new();
    let mut driven_locals: Vec<(ClassRef, ClassFile, MethodOutcome)> = Vec::new();
    for local_ref in &planned.locals {
        let local_class = match load_class(unit, plan, local_ref) {
            Ok(class) => class,
            Err(error) => {
                local_failures.insert(
                    local_ref.as_str().to_string(),
                    (error.code, error.render_line(local_ref.as_str())),
                );
                continue;
            }
        };
        let view = PoolView::shared(&local_class, pool, cursor.clone(), pool_report.clone());
        let hierarchy = TypeHierarchy::new(
            &view,
            view.report(),
            &hierarchy_cache,
            opts.budget.max_hierarchy_nodes,
        );
        let mut local_nest = nest::plan(&local_class);
        local_nest.hosts_in_emit_unit = true;
        let driven = isolate(|| {
            drive::decompile_methods(
                &local_class,
                opts,
                &view,
                &hierarchy,
                &local_nest,
                true,
                unit_plan,
                &mut synth,
            )
        });
        match driven {
            Ok(Ok(outcome)) => driven_locals.push((local_ref.clone(), local_class, outcome)),
            Ok(Err(error)) => {
                local_failures.insert(
                    local_ref.as_str().to_string(),
                    (error.code, error.render_line(local_ref.as_str())),
                );
            }
            Err(_) => {
                let error = internal_panic(local_ref);
                local_failures.insert(
                    local_ref.as_str().to_string(),
                    (error.code, error.render_line(local_ref.as_str())),
                );
            }
        }
    }

    // Members of a local class fold into that class's declaration; they are
    // driven here and assembled after the parent's declaration exists.
    let mut driven_deferred: Vec<(ClassRef, ClassRef, ClassFile, MethodOutcome)> = Vec::new();
    for (member_ref, parent) in &planned.deferred_members {
        let member_class = match load_class(unit, plan, member_ref) {
            Ok(class) => class,
            Err(error) => {
                local_failures.insert(
                    member_ref.as_str().to_string(),
                    (error.code, error.render_line(member_ref.as_str())),
                );
                continue;
            }
        };
        let view = PoolView::shared(&member_class, pool, cursor.clone(), pool_report.clone());
        let hierarchy = TypeHierarchy::new(
            &view,
            view.report(),
            &hierarchy_cache,
            opts.budget.max_hierarchy_nodes,
        );
        let mut member_nest = nest::plan(&member_class);
        member_nest.hosts_in_emit_unit = true;
        let driven = isolate(|| {
            drive::decompile_methods(
                &member_class,
                opts,
                &view,
                &hierarchy,
                &member_nest,
                true,
                unit_plan,
                &mut synth,
            )
        });
        let Ok(Ok(outcome)) = driven else {
            local_failures.insert(
                member_ref.as_str().to_string(),
                (DiagCode::LocalClassUnhosted, String::new()),
            );
            continue;
        };
        driven_deferred.push((member_ref.clone(), parent.clone(), member_class, outcome));
    }

    // Enum constant bodies (ADR 0021 §4): driven like locals, then claimed by
    // their enum before `local_class` can see them.
    let mut driven_bodies: Vec<(ClassRef, ClassFile, MethodOutcome)> = Vec::new();
    for body_ref in &planned.enum_bodies {
        let body_class = match load_class(unit, plan, body_ref) {
            Ok(class) => class,
            Err(error) => {
                unit_failure(&mut outcomes, planned, body_ref, &error);
                writer.fail_root(&planned.root);
                return outcomes;
            }
        };
        let view = PoolView::shared(&body_class, pool, cursor.clone(), pool_report.clone());
        let hierarchy = TypeHierarchy::new(
            &view,
            view.report(),
            &hierarchy_cache,
            opts.budget.max_hierarchy_nodes,
        );
        let mut body_nest = nest::plan(&body_class);
        body_nest.hosts_in_emit_unit = true;
        let driven = isolate(|| {
            drive::decompile_methods(
                &body_class,
                opts,
                &view,
                &hierarchy,
                &body_nest,
                true,
                unit_plan,
                &mut synth,
            )
        });
        match driven {
            Ok(Ok(outcome)) => driven_bodies.push((body_ref.clone(), body_class, outcome)),
            Ok(Err(error)) => {
                unit_failure(&mut outcomes, planned, body_ref, &error);
                writer.fail_root(&planned.root);
                return outcomes;
            }
            Err(_) => {
                let error = internal_panic(body_ref);
                unit_failure(&mut outcomes, planned, body_ref, &error);
                writer.fail_root(&planned.root);
                return outcomes;
            }
        }
    }

    let file = planned.file.clone();
    let member_inputs: Vec<emit::MemberDecl<'_>> = members
        .iter()
        .map(|ir| emit::MemberDecl {
            class: &ir.class,
            nest: &ir.nest,
            bodies: &ir.outcome.bodies,
            stubs: &ir.outcome.stubs,
            overrides: &ir.outcome.overrides,
        })
        .collect();
    let assembled = emit::prepare_unit(
        &root_class,
        &root_nest,
        &synth,
        &root_outcome.bodies,
        &root_outcome.stubs,
        &root_outcome.overrides,
        &member_inputs,
        unit_plan,
    );
    let (mut unit_ir, mut rejected) = match assembled {
        Ok(prepared) => (prepared.unit, prepared.rejected),
        Err(error) => {
            unit_failure(&mut outcomes, planned, &planned.root.clone(), &error);
            writer.fail_root(&planned.root);
            return outcomes;
        }
    };
    let root_rejected = rejected.remove(&root_class.this_class).unwrap_or_default();

    // Constant bodies: prepared into declarations, then claimed by their enum
    // (ADR 0021 §2/§4). A body that cannot become a class body fails the enum,
    // not itself (ADR 0021 §6).
    let mut body_decls: BTreeMap<ClassRef, BodyDecl> = BTreeMap::new();
    for (body_ref, body_class, outcome) in driven_bodies {
        let mut outcome = outcome;
        let mut body_nest = nest::plan(&body_class);
        body_nest.hosts_in_emit_unit = true;
        match emit::prepare_enum_body_decl(
            &body_class,
            &body_nest,
            &synth,
            &outcome.bodies,
            &outcome.stubs,
            &outcome.overrides,
        ) {
            Ok((decl, refused)) => {
                let report = absorb_rejections(
                    &body_class,
                    &outcome.stats,
                    &mut outcome.stubs,
                    outcome.passes.clone(),
                    &mut outcome.collected,
                    refused,
                );
                body_decls.insert(
                    body_ref,
                    BodyDecl {
                        class: body_class,
                        decl,
                        report,
                        dump: outcome.dump.clone(),
                        collected: outcome.collected,
                    },
                );
            }
            Err(error) => {
                let host = body_class
                    .enclosing
                    .as_ref()
                    .map(|enclosing| enclosing.class.clone())
                    .unwrap_or_else(|| body_ref.clone());
                let error = DiagError::new(
                    Stage::Emit,
                    DiagCode::EnumConstantBodyUnsupported,
                    format!(
                        "{} cannot be written as a constant body: {}",
                        body_ref.as_str(),
                        error.message
                    ),
                );
                unit_failure(&mut outcomes, planned, &host, &error);
                writer.fail_root(&planned.root);
                return outcomes;
            }
        }
    }

    let mut candidates: Vec<LocalCandidate> = Vec::new();
    for (local_ref, local_class, outcome) in driven_locals {
        let mut outcome = outcome;
        let mut local_nest = nest::plan(&local_class);
        local_nest.hosts_in_emit_unit = true;
        match emit::prepare_local_decl(
            &local_class,
            &local_nest,
            &synth,
            &outcome.bodies,
            &outcome.stubs,
            &outcome.overrides,
        ) {
            Ok((decl, rejected)) => {
                let report = absorb_rejections(
                    &local_class,
                    &outcome.stats,
                    &mut outcome.stubs,
                    outcome.passes.clone(),
                    &mut outcome.collected,
                    rejected,
                );
                local_reports.insert(
                    local_ref.as_str().to_string(),
                    (report, outcome.collected.clone()),
                );
                local_dumps.insert(local_ref.as_str().to_string(), outcome.dump.clone());
                candidates.push(LocalCandidate {
                    class: local_class,
                    decl,
                });
            }
            Err(error) => {
                local_failures.insert(
                    local_ref.as_str().to_string(),
                    (error.code, error.render_line(local_ref.as_str())),
                );
            }
        }
    }

    let mut deferred_reports: BTreeMap<String, DeferredReport> = BTreeMap::new();
    let mut body_deferred_reports: BTreeMap<String, DeferredReport> = BTreeMap::new();
    for (member_ref, parent, member_class, outcome) in driven_deferred {
        let mut outcome = outcome;
        let member_dump = outcome.dump.clone();
        let mut member_nest = nest::plan(&member_class);
        member_nest.hosts_in_emit_unit = true;
        match emit::prepare_local_decl(
            &member_class,
            &member_nest,
            &synth,
            &outcome.bodies,
            &outcome.stubs,
            &outcome.overrides,
        ) {
            Ok((decl, rejected)) => {
                // A deferred member's rejections used to be dropped on the
                // floor: they must reach both the placeholder count and the
                // class's diagnostics (ADR 0022 §7.3).
                let report = absorb_rejections(
                    &member_class,
                    &outcome.stats,
                    &mut outcome.stubs,
                    outcome.passes.clone(),
                    &mut outcome.collected,
                    rejected,
                );
                if let Some(body) = body_decls.get_mut(&parent) {
                    body.decl.inner.push(decl);
                    body_deferred_reports.insert(
                        member_ref.as_str().to_string(),
                        (parent, report, outcome.collected),
                    );
                    local_dumps.insert(member_ref.as_str().to_string(), member_dump);
                } else if let Some(candidate) = candidates
                    .iter_mut()
                    .find(|candidate| candidate.decl.name == parent)
                {
                    candidate.decl.inner.push(decl);
                    deferred_reports.insert(
                        member_ref.as_str().to_string(),
                        (parent, report, outcome.collected),
                    );
                    local_dumps.insert(member_ref.as_str().to_string(), member_dump);
                } else {
                    local_failures.insert(
                        member_ref.as_str().to_string(),
                        (DiagCode::LocalClassUnhosted, String::new()),
                    );
                }
            }
            Err(error) => {
                local_failures.insert(
                    member_ref.as_str().to_string(),
                    (error.code, error.render_line(member_ref.as_str())),
                );
            }
        }
    }

    // The enum claims its constant bodies before `local_class` runs: a claimed
    // body never becomes a local/anonymous class, and the locals of a body
    // method are placed into the body's own methods afterwards (ADR 0021 §4/§7).
    let body_inputs: Vec<enum_body::BodyInput> = body_decls
        .values()
        .map(|body| enum_body::BodyInput {
            class: body.class.clone(),
            decl: body.decl.clone(),
        })
        .collect();
    if let Err((host, error)) = enum_body::apply(&mut unit_ir, body_inputs) {
        unit_failure(&mut outcomes, planned, &host, &error);
        writer.fail_root(&planned.root);
        return outcomes;
    }

    let local_outcome =
        local_class::apply(&mut unit_ir, candidates, &plan.meta, &plan.lambda_hosts);
    if let Some(diag) = local_outcome.root_failure.clone() {
        // ADR 0035 §2: the host unit prints a dropped self-containment class;
        // no file of this output unit may be written.
        unit_failure(&mut outcomes, planned, &planned.root.clone(), &diag);
        writer.fail_root(&planned.root);
        return outcomes;
    }

    // `UnitPlan.simple_enums` is a metadata approximation; the declarations are
    // the fact. Re-check every restored `case CONST:` before anything is
    // printed (spec §5.6, ADR 0021 §10).
    let refused_switches: Vec<emit::RefusedSwitch> =
        emit::refuse_degraded_enum_switches(&mut unit_ir, unit_plan);
    if let Some(class_level) = refused_switches
        .iter()
        .find(|refused| refused.method.is_none())
    {
        unit_failure(
            &mut outcomes,
            planned,
            &class_level.class.clone(),
            &class_level.diag,
        );
        writer.fail_root(&planned.root);
        return outcomes;
    }
    let mut refused_by_class: BTreeMap<ClassRef, Vec<(usize, DiagError)>> = BTreeMap::new();
    for refused in refused_switches {
        let Some(method) = refused.method else {
            continue;
        };
        refused_by_class
            .entry(refused.class)
            .or_default()
            .push((method, refused.diag));
    }
    for (class, refused) in &refused_by_class {
        let name = class.as_str().to_string();
        if let Some((report, collected)) = local_reports.get_mut(&name) {
            mark_refused(report, collected, refused);
        }
        if let Some((_, report, collected)) = deferred_reports.get_mut(&name) {
            mark_refused(report, collected, refused);
        }
    }

    let emitted = match inits::fold(&mut unit_ir).and_then(|_| emit::emit(&unit_ir, &root_view)) {
        Ok(emitted) => emitted,
        Err(error) => {
            unit_failure(&mut outcomes, planned, &planned.root.clone(), &error);
            writer.fail_root(&planned.root);
            return outcomes;
        }
    };

    // `inits`/`emit` walked the whole tree and named each diagnostic's
    // declaration; route them before any report is built (spec §7.2).
    let mut late_diags: BTreeMap<String, Vec<(usize, DiagError)>> = BTreeMap::new();
    let mut tree_diags = route_tree_diags(emitted.diags, &root_class.this_class, &mut late_diags);
    tree_diags.extend(route_tree_diags(
        std::mem::take(&mut unit_ir.diags),
        &root_class.this_class,
        &mut late_diags,
    ));

    // Host file first: every standalone class depends on it.
    if let Err(error) = writer.write(&file, &emitted.source) {
        let diag = DiagError::new(
            Stage::Input,
            DiagCode::WriteFailed,
            format!("cannot write {}: {}", error.path.display(), error.reason),
        );
        unit_failure(&mut outcomes, planned, &planned.root.clone(), &diag);
        writer.fail_root(&planned.root);
        return outcomes;
    }

    let root_pool_diags = pool_report.diagnostics();
    let MethodOutcome {
        bodies: _,
        stubs: mut root_stubs,
        stats: root_stats,
        overrides: _,
        dump: root_dump,
        collected: mut root_diags,
        passes: root_passes,
    } = root_outcome;
    // The reference closure runs inside `prepare_unit`; its rejections are
    // placeholders of the root class (ADR 0022 §7.3).
    for (index, diag) in root_rejected {
        root_stubs[index] = Some(diag.code);
        root_diags.push((index, diag));
    }
    root_diags.extend(tree_diags);
    merge_refused(
        &mut root_stubs,
        &mut root_diags,
        refused_by_class.get(&root_class.this_class),
    );
    sync_decl_stubs(
        find_decl(&unit_ir.root, &root_class.this_class),
        &mut root_stubs,
    );
    let mut root_diags = drive::sort_collected_diags(root_diags);
    root_diags.extend(entry_diag_errors(plan, &planned.root));
    root_diags.extend(root_pool_diags);
    let root_report = drive::build_report(&root_class, &root_stats, &root_stubs, root_passes);
    outcomes.push(CandidateOutcome::written(
        planned.root.as_str().to_string(),
        UnitVerdict::Output,
        file.clone(),
        root_dump,
        root_diags,
        root_report,
    ));
    for ir in members {
        let ClassIr {
            class,
            nest: _,
            outcome,
        } = ir;
        let MethodOutcome {
            bodies: _,
            mut stubs,
            stats,
            overrides: _,
            dump,
            mut collected,
            passes,
        } = outcome;
        for (index, diag) in rejected.remove(&class.this_class).unwrap_or_default() {
            stubs[index] = Some(diag.code);
            collected.push((index, diag));
        }
        merge_refused(
            &mut stubs,
            &mut collected,
            refused_by_class.get(&class.this_class),
        );
        sync_decl_stubs(find_decl(&unit_ir.root, &class.this_class), &mut stubs);
        collected.extend(
            late_diags
                .remove(class.this_class.as_str())
                .unwrap_or_default(),
        );
        let mut diags = drive::sort_collected_diags(collected);
        diags.extend(entry_diag_errors(plan, &class.this_class));
        let report = drive::build_report(&class, &stats, &stubs, passes);
        outcomes.push(CandidateOutcome::written(
            class.this_class.as_str().to_string(),
            UnitVerdict::Folded,
            file.clone(),
            dump,
            diags,
            report,
        ));
    }

    // A claimed constant body is written inside its enum's `.java`, so it is a
    // successful candidate and never a degraded one (ADR 0021 §6). Members of
    // a body are folded into it the same way.
    let mut enum_body_reports: BTreeMap<String, DeferredReport> = BTreeMap::new();
    for body in body_decls.into_values() {
        enum_body_reports.insert(
            body.class.this_class.as_str().to_string(),
            (body.class.this_class.clone(), body.report, body.collected),
        );
        local_dumps.insert(body.class.this_class.as_str().to_string(), body.dump);
    }
    enum_body_reports.extend(body_deferred_reports);
    for (name, (class, mut report, mut collected)) in enum_body_reports {
        let refused = refused_by_class.get(&class).cloned().unwrap_or_default();
        mark_refused(&mut report, &mut collected, &refused);
        // The body (or a member folded into it) was emitted as part of the
        // enum's tree, so `inits`/`emit` may have refused a method after this
        // report was built (ADR 0021 §6, spec §7.2).
        sync_report_stubs(
            find_decl(&unit_ir.root, &ClassRef::new(name.as_str())),
            &mut report,
        );
        collected.extend(late_diags.remove(name.as_str()).unwrap_or_default());
        let mut diags = drive::sort_collected_diags(collected);
        diags.extend(entry_diag_errors(plan, &class));
        let dump = local_dumps.remove(&name).flatten();
        outcomes.push(CandidateOutcome::written(
            name,
            UnitVerdict::Folded,
            file.clone(),
            dump,
            diags,
            report,
        ));
    }

    // Standalone fallback roots, in binary-name order (host sorts first).
    let mut standalone_files: BTreeMap<String, String> = BTreeMap::new();
    for decl in &local_outcome.standalones {
        let name = decl.name.as_str().to_string();
        let target = format!("{name}.java");
        if writer.depends_on_failed_root(&decl.name) {
            writer.fail_root(&decl.name);
            outcomes.push(CandidateOutcome::cascaded(name, DiagCode::WriteFailed));
            continue;
        }
        let mut standalone_unit = Unit {
            package: decl.name.package().map(Arc::from),
            root: decl.clone(),
            diags: Vec::new(),
        };
        // A standalone class is its own file: it takes the same enum-switch
        // check, with this declaration as the whole tree (spec §5.6).
        let standalone_refused =
            emit::refuse_degraded_enum_switches(&mut standalone_unit, unit_plan);
        if let Some(class_level) = standalone_refused
            .iter()
            .find(|refused| refused.method.is_none())
        {
            writer.fail_root(&decl.name);
            outcomes.push(CandidateOutcome::failed(
                name,
                class_level.diag.code,
                vec![class_level.diag.render_line(decl.name.as_str())],
            ));
            continue;
        }
        let rendered = inits::fold(&mut standalone_unit)
            .and_then(|_| emit::emit(&standalone_unit, &root_view));
        let rendered = match rendered {
            Ok(rendered) => rendered,
            Err(error) => {
                let line = error.render_line(&name);
                writer.fail_root(&decl.name);
                outcomes.push(CandidateOutcome::failed(name, error.code, vec![line]));
                continue;
            }
        };
        if let Err(error) = writer.write(&target, &rendered.source) {
            let diag = DiagError::new(
                Stage::Input,
                DiagCode::WriteFailed,
                format!("cannot write {}: {}", error.path.display(), error.reason),
            );
            writer.fail_root(&decl.name);
            outcomes.push(CandidateOutcome::failed(
                decl.name.as_str().to_string(),
                DiagCode::WriteFailed,
                vec![diag.render_line(decl.name.as_str())],
            ));
            continue;
        }
        standalone_files.insert(name.clone(), target.clone());
        let (mut report, mut collected) = local_reports
            .remove(&name)
            .unwrap_or_else(|| (empty_report(), Vec::new()));
        let dump = local_dumps.remove(&name).flatten();
        let standalone_refused: Vec<(usize, DiagError)> = standalone_refused
            .into_iter()
            .filter_map(|refused| refused.method.map(|method| (method, refused.diag)))
            .collect();
        mark_refused(&mut report, &mut collected, &standalone_refused);
        // The standalone class is its own output unit: `inits`/`emit` decided
        // on this declaration after the report was built (spec §7.2). Its own
        // diagnostics belong to this candidate; a nested member's are parked
        // for the member's own report.
        sync_report_stubs(Some(&standalone_unit.root), &mut report);
        let mut own = route_tree_diags(
            std::mem::take(&mut standalone_unit.diags),
            &decl.name,
            &mut late_diags,
        );
        own.extend(route_tree_diags(
            rendered.diags,
            &decl.name,
            &mut late_diags,
        ));
        own.extend(late_diags.remove(name.as_str()).unwrap_or_default());
        let mut diags: Vec<DiagError> = drive::sort_collected_diags(collected);
        diags.extend(local_class_diags(&local_outcome.diags, &name));
        diags.extend(own.into_iter().map(|(_, diag)| diag));
        outcomes.push(CandidateOutcome::written(
            name,
            UnitVerdict::Output,
            target,
            dump,
            diags,
            report,
        ));
    }

    // Inline candidates and failed ones.
    for (name, placement) in local_outcome.placements.iter() {
        match placement {
            local_class::Placement::Inline => {
                let mut diags = local_class_diags(&local_outcome.diags, name);
                diags.extend(entry_diag_errors(plan, &ClassRef::new(name.as_ref())));
                let (mut report, collected) = local_reports
                    .remove(name)
                    .unwrap_or_else(|| (empty_report(), Vec::new()));
                // An inlined local class is emitted inside its host, so its
                // declaration is the last word on its placeholders (spec §7.2).
                sync_report_stubs(
                    find_decl(&unit_ir.root, &ClassRef::new(name.as_ref())),
                    &mut report,
                );
                let mut collected = collected;
                collected.extend(late_diags.remove(name.as_str()).unwrap_or_default());
                let sorted = drive::sort_collected_diags(collected);
                let mut all = sorted;
                all.extend(diags);
                outcomes.push(CandidateOutcome::written(
                    name.to_string(),
                    UnitVerdict::Folded,
                    file.clone(),
                    local_dumps.remove(name).flatten(),
                    all,
                    report,
                ));
            }
            local_class::Placement::Standalone => {
                if !standalone_files.contains_key(name) {
                    // Already reported as a write failure/cascade above.
                    if !outcomes.iter().any(|outcome| &outcome.report.class == name) {
                        outcomes.push(CandidateOutcome::cascaded(
                            name.to_string(),
                            DiagCode::WriteFailed,
                        ));
                    }
                }
            }
            local_class::Placement::Failed(code) => {
                let lines = local_class_diags(&local_outcome.diags, name)
                    .into_iter()
                    .map(|diag| diag.render_line(name))
                    .collect();
                outcomes.push(CandidateOutcome::failed(name.to_string(), *code, lines));
            }
        }
    }
    for (name, (code, line)) in local_failures {
        let lines = if line.is_empty() {
            vec![DiagError::new(
                Stage::Emit,
                code,
                format!("{name} has no place to live in this output unit"),
            )
            .render_line(&name)]
        } else {
            vec![line]
        };
        outcomes.push(CandidateOutcome::failed(name, code, lines));
    }
    for (name, (parent, mut report, mut collected)) in deferred_reports {
        // A deferred member folds into its parent's file; its declaration is
        // under the host (inline) or the standalone fallback root (spec §7.2).
        let member = ClassRef::new(name.as_str());
        sync_report_stubs(
            find_decl(&unit_ir.root, &member).or_else(|| {
                local_outcome
                    .standalones
                    .iter()
                    .find_map(|root| find_decl(root, &member))
            }),
            &mut report,
        );
        let parent_placement = local_outcome.placements.get(parent.as_str());
        let (verdict, target, failure) = match parent_placement {
            Some(local_class::Placement::Inline) => (UnitVerdict::Folded, Some(file.clone()), None),
            Some(local_class::Placement::Standalone) => (
                UnitVerdict::Folded,
                standalone_files.get(parent.as_str()).cloned(),
                None,
            ),
            _ => (
                UnitVerdict::Failed,
                None,
                Some(DiagCode::LocalClassUnhosted),
            ),
        };
        if let Some(target) = target {
            collected.extend(late_diags.remove(name.as_str()).unwrap_or_default());
            let mut diags = drive::sort_collected_diags(std::mem::take(&mut collected));
            diags.extend(local_class_diags(&local_outcome.diags, &name));
            outcomes.push(CandidateOutcome::written(
                name.clone(),
                verdict,
                target,
                local_dumps.remove(&name).flatten(),
                diags,
                report,
            ));
        } else {
            outcomes.push(CandidateOutcome::cascaded(
                name,
                failure.unwrap_or(DiagCode::LocalClassUnhosted),
            ));
        }
    }
    if !late_diags.is_empty() {
        // Every declaration in this tree belongs to a candidate, so this is a
        // safety net: never drop a diagnostic a pass recorded. Render it on the
        // root rather than lose it (the root is always the first outcome).
        if let Some(root) = outcomes
            .iter_mut()
            .find(|outcome| outcome.report.class == planned.root.as_str())
        {
            for (owner, diags) in late_diags {
                for (_, diag) in diags {
                    root.diags.push(diag.render_line(&owner));
                }
            }
        }
    }
    outcomes
}

fn local_class_diags(diags: &[DiagError], class: &str) -> Vec<DiagError> {
    diags
        .iter()
        .filter(|diag| diag.render_subject() == Some(class))
        .cloned()
        .collect()
}

/// The declaration a candidate's report is built for, anywhere in the output
/// unit's tree: the root itself, a folded member, an enum constant body (or a
/// member of one), a local class in any method body, or an inline anonymous
/// class. A late placeholder the declaration wrote must reach its report
/// (spec §7.2), so this walk has to cover the whole tree, not just `inner`.
fn find_decl<'a>(decl: &'a ClassDecl, name: &ClassRef) -> Option<&'a ClassDecl> {
    local_class::find_class(decl, name.as_str())
}

/// A unit-wide pass (`inits`, `emit`) names the declaration it refused; its
/// diagnostics belong to the candidate that owns that declaration, not to the
/// root (spec §7.2). Root-owned and unowned diagnostics stay with the root;
/// every other owner is parked in `late` for its candidate to drain.
fn route_tree_diags(
    diags: Vec<DiagError>,
    root: &ClassRef,
    late: &mut BTreeMap<String, Vec<(usize, DiagError)>>,
) -> Vec<(usize, DiagError)> {
    let mut root_diags = Vec::new();
    for mut diag in diags {
        let index = diag.method_index().unwrap_or(usize::MAX);
        let owner = diag.owner().map(|class| class.as_str().to_string());
        match owner {
            Some(owner) if owner != root.as_str() => {
                diag.clear_owner();
                late.entry(owner).or_default().push((index, diag));
            }
            _ => {
                diag.clear_owner();
                root_diags.push((index, diag));
            }
        }
    }
    root_diags
}

/// A body may be refused after `decompile_methods` built `stubs`: `inits`
/// (`CtorUnrepresentable` heads, enum-only APIs, a degraded enum's `$values`)
/// and `emit` (a dangling reference) decide on the declaration. The report,
/// `summary.placeholders` and exit 4 all come from `stubs`, so copy the
/// declaration's verdict back before the report exists — a placeholder missed
/// here silently turns exit 4 into exit 0 (spec §7.2, ADR 0017 §1).
fn sync_decl_stubs(decl: Option<&ClassDecl>, stubs: &mut [Option<DiagCode>]) {
    let Some(decl) = decl else {
        return;
    };
    for method in &decl.methods {
        let Some(stub) = method.stub else {
            continue;
        };
        // `MethodDecl.id` is the classfile method index `prepare` selected by,
        // which is exactly the index the stub array and the report are keyed by.
        if let Some(slot) = stubs.get_mut(usize::from(method.id.0)) {
            *slot = Some(stub);
        }
    }
}

/// The same single-source rule for a report that already exists: an enum
/// constant body, an inlined local class or a standalone fallback is emitted
/// after its report was built, so the declaration's placeholder must be pulled
/// back into the report (and its total) instead of being lost.
///
/// Monotone by construction: a report placeholder already set — the reference
/// closure's reason — is never replaced, and a method without code is never
/// counted (ADR 0022 §7.3, spec §7.2).
fn sync_report_stubs(decl: Option<&ClassDecl>, report: &mut Report) {
    let Some(decl) = decl else {
        return;
    };
    for method in &decl.methods {
        let Some(stub) = method.stub else {
            continue;
        };
        let Some(slot) = report.methods.get_mut(usize::from(method.id.0)) else {
            continue;
        };
        if slot.stub.is_some() {
            continue;
        }
        slot.stub = Some(stub);
        if slot.code {
            report.totals.placeholders = report.totals.placeholders.saturating_add(1);
        }
    }
}

/// The unit-level enum-switch guard runs after some reports were built: keep the
/// placeholder count and the method report in step with the placeholder the
/// guard wrote into the declaration (spec §5.6, exit 4).
fn mark_refused(
    report: &mut Report,
    collected: &mut Vec<(usize, DiagError)>,
    refused: &[(usize, DiagError)],
) {
    for (index, diag) in refused {
        if let Some(method) = report.methods.get_mut(*index) {
            if method.stub.is_none() {
                method.stub = Some(diag.code);
                report.totals.placeholders = report.totals.placeholders.saturating_add(1);
            }
        }
        collected.push((*index, diag.clone()));
    }
}

/// A deferred member's report, its carrying class, and its diagnostics: the
/// host may still decide the verdict after every class of the unit is driven.
type DeferredReport = (ClassRef, Report, Vec<(usize, DiagError)>);

/// Merge the reference closure's rejections, *then* build the report. The order
/// is the point: a placeholder the closure added is a placeholder the summary
/// counts and exit 4 walks on (B3, ADR 0022 §7.3).
fn absorb_rejections(
    class: &ClassFile,
    stats: &[Option<StructureStats>],
    stubs: &mut [Option<DiagCode>],
    passes: PassReport,
    collected: &mut Vec<(usize, DiagError)>,
    rejected: Vec<(usize, DiagError)>,
) -> Report {
    for (index, diag) in rejected {
        if let Some(slot) = stubs.get_mut(index) {
            *slot = Some(diag.code);
        }
        collected.push((index, diag));
    }
    drive::build_report(class, stats, stubs, passes)
}

/// The same merge for a report that is still built from its stub array.
fn merge_refused(
    stubs: &mut [Option<DiagCode>],
    collected: &mut Vec<(usize, DiagError)>,
    refused: Option<&Vec<(usize, DiagError)>>,
) {
    let Some(refused) = refused else {
        return;
    };
    for (index, diag) in refused {
        if let Some(slot) = stubs.get_mut(*index) {
            *slot = Some(diag.code);
        }
        collected.push((*index, diag.clone()));
    }
}

fn empty_report() -> Report {
    Report {
        methods: Vec::new(),
        passes: PassReport {
            passes: PassId::ALL
                .iter()
                .map(|pass| (pass.name(), PassStats::default()))
                .collect(),
        },
        totals: Default::default(),
    }
}

/// One class fails; every other class of its output unit follows it into
/// failure with no diagnostic of its own (ADR 0017 §4).
fn unit_failure(
    outcomes: &mut Vec<CandidateOutcome>,
    planned: &roots::PlannedUnit,
    culprit: &ClassRef,
    error: &DiagError,
) {
    outcomes.push(CandidateOutcome::failed(
        culprit.as_str().to_string(),
        error.code,
        vec![error.render_line(culprit.as_str())],
    ));
    if culprit != &planned.root {
        outcomes.push(CandidateOutcome::cascaded(
            planned.root.as_str().to_string(),
            error.code,
        ));
    }
    for member in &planned.members {
        if member != culprit {
            outcomes.push(CandidateOutcome::cascaded(
                member.as_str().to_string(),
                error.code,
            ));
        }
    }
    for body in &planned.enum_bodies {
        if body != culprit {
            outcomes.push(CandidateOutcome::cascaded(
                body.as_str().to_string(),
                error.code,
            ));
        }
    }
    for local in &planned.locals {
        if local != culprit {
            outcomes.push(CandidateOutcome::cascaded(
                local.as_str().to_string(),
                error.code,
            ));
        }
    }
    for (member, _) in &planned.deferred_members {
        if member != culprit {
            outcomes.push(CandidateOutcome::cascaded(
                member.as_str().to_string(),
                error.code,
            ));
        }
    }
}

struct ClassIr {
    class: ClassFile,
    nest: NestPlan,
    outcome: MethodOutcome,
}

/// One claimed enum constant body: its classfile, its prepared declaration, and
/// the report its own candidates carry (ADR 0021 §6: absorbed bodies count as
/// written, never as degraded).
struct BodyDecl {
    class: ClassFile,
    decl: ClassDecl,
    report: Report,
    /// The body class's dump, when one was requested (spec §3.3).
    dump: Option<Artifact>,
    collected: Vec<(usize, DiagError)>,
}

/// One candidate's state until the summary is built.
struct CandidateOutcome {
    report: CandidateReport,
    /// Diagnostic lines, already rendered (spec §7.4).
    diags: Vec<String>,
    written: bool,
}

impl CandidateOutcome {
    fn failed(class: String, failure: DiagCode, diags: Vec<String>) -> Self {
        Self {
            report: CandidateReport {
                class,
                verdict: UnitVerdict::Failed,
                file: None,
                failure: Some(failure),
                degraded: Vec::new(),
                report: None,
                dump: None,
            },
            diags,
            written: false,
        }
    }

    /// A class that followed its host into failure: counted as failed, no
    /// diagnostic of its own (ADR 0017 §4).
    fn cascaded(class: String, failure: DiagCode) -> Self {
        Self {
            report: CandidateReport {
                class,
                verdict: UnitVerdict::Failed,
                file: None,
                failure: Some(failure),
                degraded: Vec::new(),
                report: None,
                dump: None,
            },
            diags: Vec::new(),
            written: false,
        }
    }

    fn written(
        class: String,
        verdict: UnitVerdict,
        file: String,
        dump: Option<Artifact>,
        diags: Vec<DiagError>,
        report: Report,
    ) -> Self {
        let mut degraded = diags
            .iter()
            .filter(|diag| diag.code.is_degraded())
            .map(|diag| diag.code)
            .collect::<Vec<_>>();
        degraded.sort_by_key(|code| code.as_str());
        degraded.dedup();
        let rendered = drive::diagnostic_lines(&diags, &report, &class);
        Self {
            report: CandidateReport {
                class,
                verdict,
                file: Some(file),
                failure: None,
                degraded,
                report: Some(report),
                dump,
            },
            diags: rendered,
            written: true,
        }
    }
}

fn summarize(
    outcomes: Vec<CandidateOutcome>,
    candidates: usize,
    skipped: usize,
    writer: &write::Writer,
) -> BatchOutput {
    let mut summary = Summary {
        candidates: count(candidates),
        files: count(writer.writes().len()),
        skipped: count(skipped),
        ..Summary::default()
    };
    let mut reports = Vec::with_capacity(outcomes.len());
    for outcome in outcomes {
        if outcome.report.verdict == UnitVerdict::Failed {
            summary.failed = summary.failed.saturating_add(1);
        }
        if outcome.written {
            if let Some(report) = &outcome.report.report {
                summary.placeholders = summary
                    .placeholders
                    .saturating_add(report.totals.placeholders);
            }
            if outcome
                .report
                .degraded
                .iter()
                .any(|code| code.is_degraded())
            {
                summary.degraded = summary.degraded.saturating_add(1);
            }
        }
        reports.push(outcome.report);
    }
    BatchOutput {
        candidates: reports,
        writes: writer.writes().to_vec(),
        summary,
    }
}

fn count(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

fn load_class(
    unit: &mut InputUnit,
    plan: &roots::BatchPlan,
    class: &ClassRef,
) -> Result<ClassFile, DiagError> {
    let Some(location) = plan.locations.get(class) else {
        return Err(DiagError::new(
            Stage::Input,
            DiagCode::EntryUnreadable,
            format!("{} has no entry in the input unit", class.as_str()),
        ));
    };
    let Some(bytes) = unit.take_entry_bytes(location) else {
        return Err(DiagError::new(
            Stage::Input,
            DiagCode::EntryUnreadable,
            format!("{location} disappeared after enumeration"),
        ));
    };
    classfile::parse(&bytes)
}

fn internal_panic(class: &ClassRef) -> DiagError {
    DiagError::new(
        Stage::Input,
        DiagCode::InternalPanic,
        format!(
            "the decompiler panicked while processing {}; the class is skipped",
            class.as_str()
        ),
    )
}

/// One class's pipeline under a silent panic hook: a panic fails this class
/// only (ADR 0017 §6).
fn isolate<T>(body: impl FnOnce() -> T) -> Result<T, Box<dyn std::any::Any + Send>> {
    let previous = panic::take_hook();
    panic::set_hook(Box::new(|_| {}));
    let result = panic::catch_unwind(AssertUnwindSafe(body));
    panic::set_hook(previous);
    result
}

fn unit_error(message: &str) -> DiagError {
    DiagError::new(Stage::Input, DiagCode::InvalidClassfile, message)
}

/// Input-entry diagnostics of one candidate, rendered as collected.
fn entry_diags(diags: &[input::InputDiag]) -> Vec<String> {
    diags.iter().map(|diag| diag.render()).collect()
}

/// The same diagnostics as data, with their entry subject kept, so they merge
/// into the class's rendered lines (`MisplacedClass` is a warn on a written
/// class and never changes the exit code).
fn entry_diag_errors(plan: &roots::BatchPlan, class: &ClassRef) -> Vec<DiagError> {
    plan.entry_diags
        .get(class)
        .map(|diags| {
            diags
                .iter()
                .map(|diag| {
                    DiagError::new(Stage::Input, diag.code, diag.message.clone())
                        .with_subject(diag.subject.clone())
                })
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::ir::body::Stmt;
    use crate::ir::unit::{ClassKind, MethodDecl, MethodId};
    use crate::model::{ClassFile, MethodDescriptor, MethodInfo};

    fn sample_class(methods: usize) -> ClassFile {
        let method = |index: usize| {
            Arc::new(MethodInfo {
                flags: crate::model::AccessFlags::empty(),
                name: Arc::from(format!("m{index}").as_str()),
                desc: MethodDescriptor::parse("()V").expect("descriptor"),
                signature: None,
                exceptions: Vec::new(),
                // A method without code is not a placeholder candidate.
                code: None,
            })
        };
        ClassFile {
            major: 52,
            access: crate::model::AccessFlags::empty(),
            signature: None,
            this_class: ClassRef::new("demo/T"),
            super_class: Some(ClassRef::new("java/lang/Object")),
            interfaces: Vec::new(),
            fields: Vec::new(),
            methods: (0..methods).map(Arc::new).map(|_| method(0)).collect(),
            inner_classes: Vec::new(),
            enclosing: None,
            source_file: None,
        }
    }

    fn empty_passes() -> PassReport {
        PassReport {
            passes: PassId::ALL
                .iter()
                .map(|pass| (pass.name(), PassStats::default()))
                .collect(),
        }
    }

    /// A class whose methods carry (or lack) a `Code` attribute, so the
    /// placeholder denominator behaves like a real classfile.
    fn class_with_code(code: &[bool]) -> ClassFile {
        let method = |(index, has_code): (usize, &bool)| {
            Arc::new(MethodInfo {
                flags: crate::model::AccessFlags::empty(),
                name: Arc::from(format!("m{index}").as_str()),
                desc: MethodDescriptor::parse("()V").expect("descriptor"),
                signature: None,
                exceptions: Vec::new(),
                code: has_code.then(|| crate::model::CodeView {
                    max_stack: 0,
                    max_locals: 0,
                    code_len: 0,
                    instrs: Vec::new(),
                    handlers: Vec::new(),
                    lvt: Vec::new(),
                    lvtt: Vec::new(),
                    frames: Vec::new(),
                }),
            })
        };
        let mut class = sample_class(0);
        class.methods = code.iter().enumerate().map(method).collect();
        class
    }

    /// A declaration whose method `index` carries `stub`, leaving every other
    /// method alone.
    fn decl_with_stub(class: &ClassFile, with_stub: usize, stub: Option<DiagCode>) -> ClassDecl {
        let mut decl = ClassDecl {
            name: class.this_class.clone(),
            kind: ClassKind::TopLevel,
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
        };
        for (index, info) in class.methods.iter().enumerate() {
            decl.methods.push(MethodDecl {
                id: MethodId(index as u16),
                info: info.clone(),
                body: None,
                elided_params: 0,
                enum_header: false,
                accessor_marker: false,
                override_annotation: false,
                stub: if index == with_stub { stub } else { None },
                param_slots: None,
            });
        }
        decl
    }

    /// The declaration-level refusal that `inits`/`emit` wrote after the report
    /// was built (enum constant body, inlined local, standalone fallback) must
    /// land in the report and its total: the declaration is the single source.
    #[test]
    fn a_late_declaration_stub_reaches_a_built_report() {
        let class = class_with_code(&[true, true, false]);
        let mut report = drive::build_report(
            &class,
            &[None, None, None],
            &[None, None, None],
            empty_passes(),
        );
        assert_eq!(report.totals.placeholders, 0);

        let decl = decl_with_stub(&class, 1, Some(DiagCode::CtorUnrepresentable));
        sync_report_stubs(Some(&decl), &mut report);

        assert_eq!(report.methods[1].stub, Some(DiagCode::CtorUnrepresentable));
        assert_eq!(report.totals.placeholders, 1);
    }

    /// Monotone: a placeholder the report already carries (the reference
    /// closure's reason) is never replaced, and never counted twice.
    #[test]
    fn a_late_declaration_stub_never_replaces_a_report_stub() {
        let class = class_with_code(&[true, true]);
        let mut report = drive::build_report(
            &class,
            &[None, None],
            &[Some(DiagCode::Unrepresentable), None],
            empty_passes(),
        );
        assert_eq!(report.totals.placeholders, 1);

        let mut decl = decl_with_stub(&class, 0, Some(DiagCode::CtorUnrepresentable));
        decl.methods[1].stub = Some(DiagCode::EmitFailed);
        sync_report_stubs(Some(&decl), &mut report);

        assert_eq!(report.methods[0].stub, Some(DiagCode::Unrepresentable));
        assert_eq!(report.methods[1].stub, Some(DiagCode::EmitFailed));
        assert_eq!(report.totals.placeholders, 2);
    }

    /// A method without code is never a placeholder: the declaration may carry
    /// a verdict for it, but the total (the placeholder-rate denominator) must
    /// not move.
    #[test]
    fn a_late_declaration_stub_on_a_bodyless_method_stays_out_of_the_total() {
        let class = class_with_code(&[true, false]);
        let mut report = drive::build_report(&class, &[None, None], &[None, None], empty_passes());
        let decl = decl_with_stub(&class, 1, Some(DiagCode::EmitFailed));
        sync_report_stubs(Some(&decl), &mut report);
        assert_eq!(report.methods[1].stub, Some(DiagCode::EmitFailed));
        assert_eq!(report.totals.placeholders, 0);
    }

    /// The declaration's own index is the classfile method index, which is what
    /// the stub array and the report are keyed by (no name/desc lookup).
    #[test]
    fn a_declaration_stub_syncs_by_method_index() {
        let class = sample_class(2);
        let mut stubs = vec![None, None];
        let decl = decl_with_stub(&class, 1, Some(DiagCode::CtorUnrepresentable));
        sync_decl_stubs(Some(&decl), &mut stubs);
        assert_eq!(stubs, [None, Some(DiagCode::CtorUnrepresentable)]);
    }

    /// B3: the reference closure's rejections must be merged before the report
    /// is built, or `placeholders` (and with it exit 4) silently loses them.
    #[test]
    fn a_rejected_body_is_counted_in_the_report() {
        let class = sample_class(2);
        let mut stubs = vec![None, None];
        let mut collected = Vec::new();
        let diag = DiagError::new(Stage::Emit, DiagCode::Unrepresentable, "dangling").for_method(1);
        let report = absorb_rejections(
            &class,
            &[None, None],
            &mut stubs,
            empty_passes(),
            &mut collected,
            vec![(1, diag)],
        );
        assert_eq!(stubs[1], Some(DiagCode::Unrepresentable));
        assert_eq!(collected.len(), 1);
        assert_eq!(report.methods[1].stub, Some(DiagCode::Unrepresentable));
        // The class has no emitted code in this fixture, so the total stays 0:
        // the merge is what the assertion above pins. A code-bearing class is
        // the same path with a non-zero total.
    }

    /// B3, the late guard: a report already built must pick up a placeholder the
    /// unit-level pass added after it.
    #[test]
    fn a_late_refusal_lands_in_a_built_report() {
        let class = sample_class(1);
        let stubs = vec![None];
        let mut collected = Vec::new();
        let mut report = drive::build_report(&class, &[None], &stubs, empty_passes());
        let diag =
            DiagError::new(Stage::Pass, DiagCode::EnumSwitchUnresolved, "degraded").for_method(0);
        mark_refused(&mut report, &mut collected, &[(0, diag)]);
        assert_eq!(report.methods[0].stub, Some(DiagCode::EnumSwitchUnresolved));
        assert_eq!(collected.len(), 1);
    }

    /// `find_decl` must reach every candidate's declaration, or a late
    /// placeholder never reaches the report that counts it (spec §7.2). The
    /// positions are a folded member (`inner`), a local class in a method body
    /// (any statement slot), an enum constant body, and a member of one.
    #[test]
    fn the_declaration_walk_covers_locals_bodies_and_body_members() {
        let named = |name: &str| {
            let mut class = class_with_code(&[true]);
            class.this_class = ClassRef::new(name);
            class
        };
        let root_class = named("demo/Host");
        let local_class = named("demo/Host$1Local");
        let body_class = named("demo/E$1");
        let member_class = named("demo/E$1$Helper");

        let mut member_decl = decl_with_stub(&member_class, 0, Some(DiagCode::Unrepresentable));
        member_decl.kind = ClassKind::Member;
        let mut body_decl = decl_with_stub(&body_class, 0, Some(DiagCode::CtorUnrepresentable));
        body_decl.kind = ClassKind::EnumConstantBody;
        body_decl.inner.push(member_decl);
        let mut local_decl = decl_with_stub(&local_class, 0, Some(DiagCode::Unrepresentable));
        local_decl.kind = ClassKind::Local;

        let mut root_decl = decl_with_stub(&root_class, 0, None);
        root_decl.methods[0].body = Some(crate::ir::body::Body {
            root: Stmt::LocalClass(Box::new(local_decl)),
            types: Default::default(),
            vars: Default::default(),
        });
        root_decl
            .enum_constants
            .push(crate::ir::unit::EnumConstantDecl {
                field: Arc::new(crate::model::FieldInfo {
                    flags: crate::model::AccessFlags::ENUM,
                    name: Arc::from("A"),
                    desc: crate::model::TypeRef::Class(body_class.this_class.clone()),
                    signature: None,
                    constant: None,
                }),
                args: Vec::new(),
                types: Arc::new(Default::default()),
                body: Some(body_decl),
            });

        for class in [&body_class, &member_class, &local_class] {
            let mut report = drive::build_report(class, &[None], &[None], empty_passes());
            assert_eq!(report.totals.placeholders, 0);
            sync_report_stubs(find_decl(&root_decl, &class.this_class), &mut report);
            assert_eq!(
                report.totals.placeholders,
                1,
                "{} is found by the declaration walk",
                class.this_class.as_str()
            );
            assert!(report.methods[0].stub.is_some());
        }
        // A name that is not in the tree stays `None` instead of aliasing a host.
        assert!(find_decl(&root_decl, &ClassRef::new("demo/Host$2Missing")).is_none());
    }

    #[test]
    fn a_panicking_class_is_isolated_and_the_hook_is_restored() {
        let result = isolate(|| panic!("expected test panic"));
        assert!(result.is_err(), "the panic is caught, not propagated");
        // The previous hook is back, so a second isolated call behaves the same.
        assert!(isolate(|| panic!("second")).is_err());
        assert!(matches!(isolate(|| 7), Ok(7)));
    }

    #[test]
    fn summary_line_is_fixed() {
        let summary = Summary {
            candidates: 7,
            files: 2,
            failed: 5,
            skipped: 1,
            placeholders: 3,
            degraded: 0,
        };
        assert_eq!(
            summary.to_string(),
            "candidates=7 files=2 failed=5 skipped=1 placeholders=3 degraded=0"
        );
    }

    #[test]
    fn exit_code_prioritises_write_failures() {
        let candidate = |failure: Option<DiagCode>| CandidateReport {
            class: "p/A".to_string(),
            verdict: if failure.is_some() {
                UnitVerdict::Failed
            } else {
                UnitVerdict::Output
            },
            file: None,
            failure,
            degraded: Vec::new(),
            report: None,
            dump: None,
        };
        let output =
            |candidates: Vec<CandidateReport>, failed: u32, placeholders: u32| BatchOutput {
                candidates,
                writes: Vec::new(),
                summary: Summary {
                    candidates: 1,
                    files: 0,
                    failed,
                    skipped: 0,
                    placeholders,
                    degraded: 0,
                },
            };
        assert_eq!(output(vec![candidate(None)], 0, 0).exit_code(), 0);
        assert_eq!(output(vec![candidate(None)], 0, 2).exit_code(), 4);
        assert_eq!(output(vec![candidate(None)], 1, 0).exit_code(), 6);
        assert_eq!(
            output(vec![candidate(Some(DiagCode::WriteFailed))], 1, 2).exit_code(),
            7
        );
        assert_eq!(
            output(
                vec![
                    candidate(Some(DiagCode::MissingHost)),
                    candidate(Some(DiagCode::WriteFailed)),
                ],
                2,
                0
            )
            .exit_code(),
            7
        );
    }
}
