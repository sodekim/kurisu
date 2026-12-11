//! The batch layer: per-candidate driving, output units, the write plan, the
//! summary line and exit-code aggregation (spec §7.2, ADR 0015 §1,
//! ADR 0017 §1–§6).
//!
//! One run processes one input unit. Every output unit is decompiled on its
//! own (a panic in one class never aborts the batch), the files are written in
//! output-root byte order through [`write::Writer`], and the result is
//! aggregated as `7 > 6 > 4 > 0`.
//!
//! M1a covers top-level and member classes: a member folds into its host's
//! `inner`, while local and anonymous classes wait for `local_class` (M1b) and
//! are neither output nor diagnosed here.

pub(crate) mod roots;
pub(crate) mod write;

use std::panic::{self, AssertUnwindSafe};
use std::path::Path;
use std::rc::Rc;

use crate::classfile;
use crate::classpool::{ClassPool, PoolView};
use crate::diag::{DiagCode, DiagError, Stage};
use crate::drive::{self, MethodOutcome, Options, Report};
use crate::emit;
use crate::inits;
use crate::input::{self, sniff, CandidateState, InputUnit};
use crate::model::{ClassFile, ClassRef, NestPlan};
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
    /// code string. M1a produces none: the codes arrive with the standalone
    /// fallback, kept accessors and kept switch maps (M1b/M1c).
    pub degraded: Vec<DiagCode>,
    /// Per-method report; `None` when the class produced no output.
    pub report: Option<Report>,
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
    if opts.dump.is_some() {
        return Err(unit_error(
            "dump output is not available through decompile_unit yet",
        ));
    }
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

/// Drive one output unit: root plus folded members, then one write.
fn drive_output_unit(
    unit: &mut InputUnit,
    planned: &roots::PlannedUnit,
    plan: &roots::UnitPlan,
    opts: &Options,
    pool: &ClassPool,
    writer: &mut write::Writer,
) -> Vec<CandidateOutcome> {
    let mut outcomes = Vec::new();

    if writer.depends_on_failed_root(&planned.root) {
        // Its host never reached the tree, so this fallback root cannot be
        // written either (ADR 0017 §5): counted as failed, no second line.
        for member in &planned.members {
            outcomes.push(CandidateOutcome::cascaded(
                member.as_str().to_string(),
                DiagCode::WriteFailed,
            ));
        }
        outcomes.push(CandidateOutcome::cascaded(
            planned.root.as_str().to_string(),
            DiagCode::WriteFailed,
        ));
        return outcomes;
    }

    let root_class = match load_class(unit, plan, &planned.root) {
        Ok(class) => class,
        Err(error) => {
            unit_failure(&mut outcomes, planned, &planned.root.clone(), &error);
            writer.fail_root(&planned.root);
            return outcomes;
        }
    };
    let root_view = PoolView::new(&root_class, pool);
    let root_nest = nest::plan(&root_class);
    let root_outcome =
        match isolate(|| drive::decompile_methods(&root_class, opts, &root_view, &root_nest)) {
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
    let mut member_pool_diags: Vec<DiagError> = Vec::new();
    for member in &planned.members {
        let member_class = match load_class(unit, plan, member) {
            Ok(class) => class,
            Err(error) => {
                unit_failure(&mut outcomes, planned, member, &error);
                writer.fail_root(&planned.root);
                return outcomes;
            }
        };
        let view = PoolView::new(&member_class, pool);
        let member_nest = nest::plan(&member_class);
        let driven = isolate(|| drive::decompile_methods(&member_class, opts, &view, &member_nest));
        member_pool_diags.extend(view.diagnostics());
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

    let file = planned.file.clone();
    let member_inputs: Vec<emit::MemberDecl<'_>> = members
        .iter()
        .map(|ir| emit::MemberDecl {
            class: &ir.class,
            nest: &ir.nest,
            bodies: &ir.outcome.bodies,
            stubs: &ir.outcome.stubs,
        })
        .collect();
    let assembled = emit::prepare_unit(
        &root_class,
        &root_nest,
        &root_outcome.bodies,
        &root_outcome.stubs,
        &member_inputs,
    )
    .and_then(|mut unit_ir| {
        inits::fold(&mut unit_ir)?;
        Ok(unit_ir)
    });
    let unit_ir = match assembled {
        Ok(unit_ir) => unit_ir,
        Err(error) => {
            unit_failure(&mut outcomes, planned, &planned.root.clone(), &error);
            writer.fail_root(&planned.root);
            return outcomes;
        }
    };
    let emitted = match emit::emit(&unit_ir, &root_view) {
        Ok(emitted) => emitted,
        Err(error) => {
            unit_failure(&mut outcomes, planned, &planned.root.clone(), &error);
            writer.fail_root(&planned.root);
            return outcomes;
        }
    };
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

    // Root and members produced this file; each keeps its own method report.
    let root_pool_diags = root_view.diagnostics();
    let MethodOutcome {
        bodies: _,
        stubs: root_stubs,
        stats: root_stats,
        irs: _,
        collected: mut root_diags,
        passes: root_passes,
    } = root_outcome;
    for diag in emitted.diags {
        root_diags.push((diag.method_index().unwrap_or(usize::MAX), diag));
    }
    for diag in &unit_ir.diags {
        root_diags.push((diag.method_index().unwrap_or(usize::MAX), diag.clone()));
    }
    let mut root_diags = drive::sort_collected_diags(root_diags);
    root_diags.extend(entry_diag_errors(plan, &planned.root));
    root_diags.extend(root_pool_diags);
    root_diags.extend(member_pool_diags);
    let root_report = drive::build_report(&root_class, &root_stats, &root_stubs, root_passes);
    outcomes.push(CandidateOutcome::written(
        planned.root.as_str().to_string(),
        UnitVerdict::Output,
        file.clone(),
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
            stubs,
            stats,
            irs: _,
            collected,
            passes,
        } = outcome;
        let mut diags = drive::sort_collected_diags(collected);
        diags.extend(entry_diag_errors(plan, &class.this_class));
        let report = drive::build_report(&class, &stats, &stubs, passes);
        outcomes.push(CandidateOutcome::written(
            class.this_class.as_str().to_string(),
            UnitVerdict::Folded,
            file.clone(),
            diags,
            report,
        ));
    }
    outcomes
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
}

struct ClassIr {
    class: ClassFile,
    nest: NestPlan,
    outcome: MethodOutcome,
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
            },
            diags: Vec::new(),
            written: false,
        }
    }

    fn written(
        class: String,
        verdict: UnitVerdict,
        file: String,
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
    plan: &roots::UnitPlan,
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
fn entry_diag_errors(plan: &roots::UnitPlan, class: &ClassRef) -> Vec<DiagError> {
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
    use super::*;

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
