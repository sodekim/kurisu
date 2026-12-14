//! The single-method pipeline and class-level assembly.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;

use crate::classfile;
use crate::classpool::{ClassPool, PoolView};
use crate::convert;
use crate::diag::{
    self, Budget, DiagCode, DiagError, FallbackLevel, PassStats, Stage, StructureStats,
};
use crate::emit;
use crate::hierarchy::{AncestorCache, TypeHierarchy};
use crate::inits;
use crate::input::{ClassSource, ClasspathSource};
use crate::ir::body::Body;
use crate::ir::cfg::Cfg;
use crate::ir::region::RegionArena;
use crate::ir::table::{TypeTable, VarTable};
use crate::ir::unit::MethodId;
use crate::ir::value::ValueArena;
use crate::lambda;
use crate::lift;
use crate::model::{
    ClassFile, Ctx, MethodHandleRef, MethodInfo, NestPlan, SyntheticPlan, UnitPlan,
};
use crate::nest;
use crate::passes;
use crate::structure;
use crate::types;

pub use crate::diag::PassReport;
pub use crate::passes::PassId;

#[derive(Clone, Debug, Default)]
pub struct Options {
    pub budget: Budget,
    pub dump: Option<DumpRequest>,
    /// Output root for a batch run (spec §7.2). `decompile_unit` requires it;
    /// the single-class entry ignores it because the CLI owns `-o` there.
    pub out: Option<PathBuf>,
    /// `-cp` in command-line order: resolution priority, never an output root
    /// (spec §3.3 correction 1, ADR 0014 §6).
    pub classpath: Vec<PathBuf>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DumpRequest {
    pub kind: DumpKind,
    pub after: Option<PassId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DumpKind {
    Cfg,
    Values,
    Region,
    Body,
}

#[derive(Clone, Debug)]
pub struct Output {
    pub artifact: Artifact,
    pub diags: Vec<DiagError>,
    pub report: Report,
}

impl Output {
    /// Diagnostics rendered in contract line format. `class_name` is used for
    /// class-level diagnostics (the CLI passes the input file stem); a
    /// diagnostic with its own subject (pool lookups) keeps that subject.
    pub fn diagnostic_lines(&self, class_name: &str) -> Vec<String> {
        diagnostic_lines(&self.diags, &self.report, class_name)
    }

    /// 0 when every diagnostic is a warning, 4 when a method-level error
    /// caused a placeholder. Class-level failures are returned as `Err`.
    pub fn exit_code(&self) -> u8 {
        if self.diags.iter().any(|diag| diag.code.exit_code() == 4) {
            4
        } else {
            0
        }
    }
}

/// Diagnostics rendered in contract line format (spec §7.4). Shared by the
/// single-class and batch entries so both print the same shape; a diagnostic
/// with its own subject (pool lookups, input entries) keeps that subject.
pub(crate) fn diagnostic_lines(
    diags: &[DiagError],
    report: &Report,
    class_name: &str,
) -> Vec<String> {
    diags
        .iter()
        .map(|diag| {
            if let Some(subject) = diag.render_subject() {
                return diag.render_line(subject);
            }
            let subject = match diag.method_index() {
                Some(index) => report
                    .methods
                    .get(index)
                    .map(|method| format!("{}{}", method.name, method.desc))
                    .unwrap_or_else(|| class_name.to_string()),
                None => class_name.to_string(),
            };
            diag.render_line(&subject)
        })
        .collect()
}

#[derive(Clone, Debug)]
pub enum Artifact {
    Source {
        text: String,
        file_name: String,
        package: Option<String>,
    },
    Dump {
        kind: DumpKind,
        text: String,
    },
}

#[derive(Clone, Debug)]
pub struct Report {
    pub methods: Vec<MethodReport>,
    pub passes: PassReport,
    pub totals: Totals,
}

#[derive(Clone, Debug)]
pub struct MethodReport {
    pub name: String,
    pub desc: String,
    pub stats: Option<StructureStats>,
    pub stub: Option<DiagCode>,
    /// Whether the classfile gave this method code. Only such a method can be a
    /// placeholder, so this is the guard a late `stub` merge needs: a report
    /// built before `inits`/`emit` decides is corrected from the declaration,
    /// and the placeholder total may only grow for a real body (spec §7.2).
    ///
    /// Crate-private: the public `Report`/`MethodReport` shape is v0.1's
    /// (spec §3.3, spec v0.1 §3.3), and the batch layer is the only reader.
    pub(crate) code: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Totals {
    pub methods: u32,
    pub placeholders: u32,
    pub fallback_none: u32,
    pub fallback_duplication: u32,
    pub fallback_dispatcher: u32,
}

#[derive(Clone, Default)]
pub(crate) struct MethodIr {
    cfg: Option<Cfg>,
    values: Option<ValueArena>,
    types: Option<TypeTable>,
    region: Option<RegionArena>,
    body: Option<Body>,
}

pub fn decompile(bytes: &[u8]) -> Result<Output, DiagError> {
    decompile_with(bytes, &Options::default())
}

pub fn decompile_with(bytes: &[u8], opts: &Options) -> Result<Output, DiagError> {
    let class = classfile::parse(bytes)?;
    let pool = open_pool(opts, None)?;
    decompile_class(&class, opts, &pool)
}

/// Build the run-level pool: the input unit first (when one is being driven),
/// then every `-cp` entry in command-line order. Invalid entries fail here,
/// before any class is touched (ADR 0014 §6).
pub(crate) fn open_pool(
    opts: &Options,
    unit: Option<Rc<dyn ClassSource>>,
) -> Result<ClassPool, DiagError> {
    let mut classpath: Vec<Rc<dyn ClassSource>> = Vec::new();
    for path in &opts.classpath {
        classpath.push(Rc::new(ClasspathSource::open(path)?));
    }
    Ok(ClassPool::new(unit, classpath, opts.budget))
}

/// One class's method pipeline: everything up to `prepare` (ADR 0016 §2/§5).
/// The batch layer runs it once per class of an output unit and assembles the
/// declarations itself; the single-class path feeds it straight into
/// `prepare`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn decompile_methods(
    class: &ClassFile,
    opts: &Options,
    view: &PoolView,
    hierarchy: &TypeHierarchy,
    nest: &NestPlan,
    allow_local: bool,
    unit: &UnitPlan,
    synth: &mut SyntheticPlan,
) -> Result<MethodOutcome, DiagError> {
    let count = class.methods.len();
    let mut bodies: Vec<Option<Body>> = vec![None; count];
    let mut stubs: Vec<Option<DiagCode>> = vec![None; count];
    let mut stats: Vec<Option<StructureStats>> = vec![None; count];
    let mut irs: Vec<MethodIr> = vec![MethodIr::default(); count];
    let mut collected: Vec<(usize, DiagError)> = Vec::new();
    let mut pass_report = PassReport {
        passes: PassId::ALL
            .iter()
            .map(|pass| (pass.name(), PassStats::default()))
            .collect(),
    };
    let dump_after = opts.dump.and_then(|request| request.after);

    for (index, method) in class.methods.iter().enumerate() {
        if method.code.is_none() || crate::model::synthetic::body_unused(method) {
            continue;
        }
        match lift::lift(class, method, &opts.budget) {
            Ok(mut lifted) => {
                collect_stage_diags(index, lifted.diags.clone(), &mut collected);
                if &*method.name == "<init>"
                    && !is_object_ctor(view, method)
                    && lifted.ctor_head.is_none()
                {
                    return Err(ctor_failure(view));
                }
                let cfg = lifted.cfg;
                if let Err(error) = nest::lower(
                    &cfg,
                    class,
                    method,
                    &mut lifted.values,
                    &mut lifted.ctor_head,
                    nest,
                    allow_local,
                    hierarchy,
                    synth,
                ) {
                    if error.code == DiagCode::CtorUnrepresentable {
                        return Err(error);
                    }
                    stub_method(
                        view,
                        method,
                        index,
                        error.stage,
                        error.code,
                        error.bci,
                        error.message,
                        lifted.ctor_head.as_ref(),
                        &lifted.values,
                        &lifted.types,
                        &lifted.vars,
                        &mut bodies,
                        &mut stubs,
                        &mut stats,
                        &mut collected,
                    )?;
                    continue;
                }
                let extra_uses: &[crate::ir::value::ValueId] = lifted
                    .ctor_head
                    .as_ref()
                    .map(|head| head.args.as_slice())
                    .unwrap_or(&[]);
                let structured =
                    match structure::structure_with(&cfg, &lifted.values, &opts.budget, extra_uses)
                    {
                        Ok(structured) => structured,
                        Err(failure) => {
                            let structure::StructureFailure {
                                error,
                                diags: structure_diags,
                                stats: structure_stats,
                            } = *failure;
                            collect_stage_diags(index, structure_diags, &mut collected);
                            stub_method(
                                view,
                                method,
                                index,
                                error.stage,
                                error.code,
                                error.bci,
                                error.message,
                                lifted.ctor_head.as_ref(),
                                &lifted.values,
                                &lifted.types,
                                &lifted.vars,
                                &mut bodies,
                                &mut stubs,
                                &mut stats,
                                &mut collected,
                            )?;
                            stats[index] = Some(structure_stats);
                            continue;
                        }
                    };
                let cfg = structured.cfg;
                let mut values = structured.values;
                collect_stage_diags(index, structured.diags.clone(), &mut collected);
                let mut decompiler = LambdaBodies {
                    class,
                    ctx: view,
                    hierarchy,
                    budget: &opts.budget,
                    depth: 0,
                    allow_local,
                    unit,
                    synth: &mut *synth,
                };
                if let Err(error) =
                    lambda::lower(&mut values, class, &opts.budget, 0, &mut decompiler)
                {
                    stub_method(
                        view,
                        method,
                        index,
                        error.stage,
                        error.code,
                        error.bci,
                        error.message,
                        lifted.ctor_head.as_ref(),
                        &lifted.values,
                        &lifted.types,
                        &lifted.vars,
                        &mut bodies,
                        &mut stubs,
                        &mut stats,
                        &mut collected,
                    )?;
                    continue;
                }
                match convert::convert(
                    &cfg,
                    &values,
                    &lifted.types,
                    &lifted.vars,
                    &structured.arena,
                    lifted.ctor_head.as_ref(),
                ) {
                    Ok(mut body) => {
                        collect_stage_diags(
                            index,
                            types::coarse(&mut body, &method.desc, &opts.budget),
                            &mut collected,
                        );
                        let (report, pass_diags, after_body) =
                            match passes::pipeline(&mut body, view, dump_after, unit, synth) {
                                Ok(outcome) => outcome,
                                Err(error) => {
                                    stub_method(
                                        view,
                                        method,
                                        index,
                                        error.stage,
                                        error.code,
                                        error.bci,
                                        error.message,
                                        lifted.ctor_head.as_ref(),
                                        &values,
                                        &lifted.types,
                                        &lifted.vars,
                                        &mut bodies,
                                        &mut stubs,
                                        &mut stats,
                                        &mut collected,
                                    )?;
                                    continue;
                                }
                            };
                        merge_passes(&mut pass_report, &report);
                        collect_stage_diags(index, pass_diags, &mut collected);
                        collect_stage_diags(
                            index,
                            types::fine(&mut body, &method.desc, hierarchy),
                            &mut collected,
                        );
                        stats[index] = Some(structured.stats.clone());
                        bodies[index] = Some(body.clone());
                        irs[index] = MethodIr {
                            cfg: Some(cfg),
                            values: Some(values),
                            types: Some(lifted.types),
                            region: Some(structured.arena),
                            body: Some(after_body.unwrap_or(body)),
                        };
                    }
                    Err(error) => {
                        if error.code == DiagCode::CtorUnrepresentable {
                            return Err(error);
                        }
                        if &*method.name == "<init>" {
                            let head = lifted
                                .ctor_head
                                .as_ref()
                                .ok_or_else(|| ctor_failure(view))?;
                            let mut body = convert::ctor_stub_from_values(
                                head,
                                &values,
                                &lifted.types,
                                &lifted.vars,
                            )
                            .map_err(ctor_stub_error)?;
                            passes::name_stub(&mut body, view);
                            bodies[index] = Some(body);
                            stubs[index] = Some(error.code);
                            stats[index] = Some(StructureStats::default());
                        } else {
                            stub_method(
                                view,
                                method,
                                index,
                                error.stage,
                                error.code,
                                error.bci,
                                error.message,
                                lifted.ctor_head.as_ref(),
                                &values,
                                &lifted.types,
                                &lifted.vars,
                                &mut bodies,
                                &mut stubs,
                                &mut stats,
                                &mut collected,
                            )?;
                            continue;
                        }
                        collected.push((
                            index,
                            DiagError::new(error.stage, error.code, error.message)
                                .at_optional(error.bci)
                                .for_method(index),
                        ));
                    }
                }
            }
            Err(error) => {
                if &*method.name == "<init>" && !is_object_ctor(view, method) {
                    let head = error.ctor_head.as_ref().ok_or_else(|| ctor_failure(view))?;
                    let body =
                        convert::ctor_stub(head, is_enum_class(view)).map_err(ctor_stub_error)?;
                    bodies[index] = Some(body);
                    stubs[index] = Some(error.code);
                    stats[index] = Some(StructureStats::default());
                } else {
                    stubs[index] = Some(error.code);
                    stats[index] = Some(StructureStats::default());
                }
                collected.push((
                    index,
                    DiagError::new(Stage::Lift, error.code, error.message)
                        .at_optional(error.bci)
                        .for_method(index),
                ));
            }
        }
    }

    // Class-level `assert` restoration (ADR 0030 §3): after every method's
    // pass chain and before `prepare` / the `--dump=body` projection. It is
    // atomic per class and never a `PassId`; `--dump-after` snapshots stay on
    // the desugared guard.
    crate::assert_sugar::restore(class, &mut bodies);
    // Class-level `@Override` decision (ADR 0030 §5): a read-only ancestor
    // member existence query. The result travels to `prepare` as
    // `MethodId -> bool`; the same walker node ceiling (through
    // `TypeHierarchy`'s ancestor cache) bounds it, with no new budget field.
    let mut overrides: BTreeMap<MethodId, bool> = BTreeMap::new();
    let mut override_cache: BTreeMap<(String, String), crate::hierarchy::Verdict> = BTreeMap::new();
    for (index, method) in class.methods.iter().enumerate() {
        let key = (method.name.to_string(), method.desc.to_string());
        let unit_scope = |ancestor: &crate::model::ClassRef| {
            if unit.is_real(ancestor) {
                unit.same_output_unit(&class.this_class, ancestor)
            } else {
                true
            }
        };
        let verdict = *override_cache
            .entry(key)
            .or_insert_with(|| hierarchy.overrides_with(&class.this_class, method, &unit_scope));
        overrides.insert(
            MethodId(index as u16),
            verdict == crate::hierarchy::Verdict::Yes,
        );
    }
    if dump_after.is_none() {
        for (index, body) in bodies.iter().enumerate() {
            if let Some(body) = body {
                if let Some(ir) = irs.get_mut(index) {
                    if ir.body.is_some() {
                        ir.body = Some(body.clone());
                    }
                }
            }
        }
    }
    if nest.restore_rejected {
        // The instance level is annotation only (ADR 0034 §1): it names the
        // field javac would have written, while the rejection itself is shape
        // based.
        let field = nest
            .outer_field_level()
            .map_or_else(|| "this$k".to_string(), |level| format!("this${level}"));
        collected.push((
            usize::MAX,
            DiagError::new(
                Stage::Nest,
                DiagCode::SugarDiverged,
                format!(
                    "{} keeps its {field} field: the external-instance conditions do not hold",
                    class.this_class.source_name()
                ),
            ),
        ));
    }
    // The dump is a projection of the per-method IR the batch layer discards:
    // build it here, where both are still in scope, so a batch candidate can
    // carry the same `Artifact::Dump` a single class input would (spec §3.3,
    // ADR 0024 §4).
    let dump = opts.dump.map(|request| Artifact::Dump {
        kind: request.kind,
        text: dump_text(request.kind, class, &irs),
    });
    Ok(MethodOutcome {
        bodies,
        stubs,
        stats,
        overrides,
        dump,
        collected,
        passes: pass_report,
    })
}

/// The single-class entry: one classfile in, one `.java` (or dump) out.
pub(crate) fn decompile_class(
    class: &ClassFile,
    opts: &Options,
    pool: &ClassPool,
) -> Result<Output, DiagError> {
    // ADR 0021 §5/§6: a constant body has no source form outside its enum's
    // constant list, and the enum needs the body classfile to recover it. A
    // single-class input has neither, so both are class-level failures.
    if let Some(host) = crate::enum_body::constant_body_host(class) {
        return Err(DiagError::new(
            Stage::Emit,
            DiagCode::EnumConstantBodyUnhosted,
            format!(
                "{} is an enum constant body of {}, which is not in the input unit",
                class.this_class.source_name(),
                host.source_name()
            ),
        ));
    }
    if class.access.contains(crate::model::AccessFlags::ENUM) {
        if let Some(body) = crate::enum_body::constructed_constant_bodies(class).first() {
            return Err(crate::enum_body::unsupported_constructed_body(
                &class.this_class.source_name(),
                &body.source_name(),
            ));
        }
    }
    let view = PoolView::new(class, pool);
    let cache = AncestorCache::default();
    let hierarchy = TypeHierarchy::new(
        &view,
        view.report(),
        &cache,
        opts.budget.max_hierarchy_nodes,
    );
    let nest = nest::plan(class);
    let plan = UnitPlan::single(&class.this_class);
    let mut synth = SyntheticPlan::new();
    let outcome = decompile_methods(
        class, opts, &view, &hierarchy, &nest, false, &plan, &mut synth,
    )?;
    let prepared = emit::prepare(class, &nest, &synth, &outcome.bodies, &outcome.overrides)?;
    let mut unit = prepared.unit;
    emit::apply_stubs(&mut unit, class, &outcome.stubs);
    inits::fold(&mut unit)?;
    let MethodOutcome {
        bodies: _,
        mut stubs,
        stats,
        overrides: _,
        dump,
        mut collected,
        passes,
    } = outcome;
    for (index, diag) in prepared
        .rejected
        .get(&class.this_class)
        .cloned()
        .unwrap_or_default()
    {
        stubs[index] = Some(diag.code);
        collected.push((index, diag.for_method(index)));
    }

    let artifact = match dump {
        Some(artifact) => artifact,
        None => {
            let emitted = emit::emit(&unit, &view)?;
            for diag in emitted.diags {
                collected.push((diag.method_index().unwrap_or(usize::MAX), diag));
            }
            Artifact::Source {
                text: emitted.source,
                file_name: emit::file_name(&unit),
                package: unit.package.as_ref().map(|package| package.to_string()),
            }
        }
    };
    for diag in &unit.diags {
        collected.push((diag.method_index().unwrap_or(usize::MAX), diag.clone()));
    }

    let report = build_report(class, &stats, &stubs, passes);
    let mut diags = sort_collected_diags(collected);
    // Pool diagnostics belong to this output unit: deduplicated by (code, name)
    // and rendered after the method/class diagnostics (ADR 0016 §9).
    diags.extend(view.diagnostics());
    Ok(Output {
        artifact,
        diags,
        report,
    })
}

/// Per-class state the batch layer keeps while it assembles one output unit.
pub(crate) struct MethodOutcome {
    pub(crate) bodies: Vec<Option<Body>>,
    pub(crate) stubs: Vec<Option<DiagCode>>,
    pub(crate) stats: Vec<Option<StructureStats>>,
    /// Classfile method index -> whether `prepare` should print `@Override`.
    pub(crate) overrides: BTreeMap<MethodId, bool>,
    /// The requested dump of this class, when `Options.dump` is set (spec §3.3).
    pub(crate) dump: Option<Artifact>,
    pub(crate) collected: Vec<(usize, DiagError)>,
    pub(crate) passes: PassReport,
}

#[allow(clippy::too_many_arguments)]
fn stub_method(
    ctx: &dyn Ctx,
    method: &MethodInfo,
    index: usize,
    stage: Stage,
    code: DiagCode,
    bci: Option<u32>,
    message: String,
    head: Option<&crate::ir::CtorHead>,
    values: &ValueArena,
    types: &TypeTable,
    vars: &VarTable,
    bodies: &mut [Option<Body>],
    stubs: &mut [Option<DiagCode>],
    stats: &mut [Option<StructureStats>],
    collected: &mut Vec<(usize, DiagError)>,
) -> Result<(), DiagError> {
    if &*method.name == "<init>" && !is_object_ctor(ctx, method) {
        // A constructor body that failed after a head needs the head to stay
        // compilable; without one the class is not expressible.
        let Some(head) = head else {
            return Err(ctor_failure(ctx));
        };
        let mut body =
            convert::ctor_stub_from_values(head, values, types, vars).map_err(ctor_stub_error)?;
        passes::name_stub(&mut body, ctx);
        bodies[index] = Some(body);
        stubs[index] = Some(code);
        stats[index] = Some(StructureStats::default());
        collected.push((
            index,
            DiagError::new(stage, code, message)
                .at_optional(bci)
                .for_method(index),
        ));
        return Ok(());
    }
    // Non-constructor and Object constructor: a plain placeholder body.
    stubs[index] = Some(code);
    stats[index] = Some(StructureStats::default());
    collected.push((
        index,
        DiagError::new(stage, code, message)
            .at_optional(bci)
            .for_method(index),
    ));
    let _ = bodies;
    Ok(())
}

fn is_enum_class(ctx: &dyn Ctx) -> bool {
    ctx.super_class(ctx.this_class())
        .is_some_and(|super_| super_.as_str() == "java/lang/Enum")
}

fn is_object_ctor(ctx: &dyn Ctx, method: &MethodInfo) -> bool {
    ctx.super_class(ctx.this_class()).is_none() && &*method.name == "<init>"
}

/// A constructor head that exists but cannot be printed is still a class-level
/// constructor failure (ADR 0012 §6), never a class-level `Unrepresentable`.
fn ctor_stub_error(error: DiagError) -> DiagError {
    if error.code == DiagCode::CtorUnrepresentable {
        return error;
    }
    DiagError::new(
        Stage::Inits,
        DiagCode::CtorUnrepresentable,
        format!("constructor head could not be printed: {}", error.message),
    )
}

fn ctor_failure(ctx: &dyn Ctx) -> DiagError {
    DiagError::new(
        Stage::Inits,
        DiagCode::CtorUnrepresentable,
        format!(
            "constructor head could not be recovered for {}",
            ctx.this_class().source_name()
        ),
    )
}

/// Recursive lambda-body decompiler. Each level reruns the whole per-method
/// pipeline, so the nested `Body` is a finished IR-B body with its own passes.
struct LambdaBodies<'a, 'h> {
    class: &'a ClassFile,
    ctx: &'a dyn Ctx,
    hierarchy: &'a TypeHierarchy<'h>,
    budget: &'a Budget,
    depth: usize,
    allow_local: bool,
    unit: &'a UnitPlan,
    synth: &'a mut SyntheticPlan,
}

impl lambda::MethodDecompiler for LambdaBodies<'_, '_> {
    fn decompile_lambda_body(&mut self, target: &MethodHandleRef) -> Result<Body, DiagError> {
        decompile_lambda_body(
            self.class,
            self.ctx,
            self.hierarchy,
            self.budget,
            target,
            self.depth.saturating_add(1),
            self.allow_local,
            self.unit,
            self.synth,
        )
    }
}

#[allow(clippy::too_many_arguments)]
fn decompile_lambda_body(
    class: &ClassFile,
    ctx: &dyn Ctx,
    hierarchy: &TypeHierarchy,
    budget: &Budget,
    target: &MethodHandleRef,
    depth: usize,
    allow_local: bool,
    unit: &UnitPlan,
    synth: &mut SyntheticPlan,
) -> Result<Body, DiagError> {
    let method = class
        .methods
        .iter()
        .find(|method| method.name == target.name && method.desc == target.desc)
        .ok_or_else(|| {
            DiagError::new(
                Stage::Lambda,
                DiagCode::Unrepresentable,
                format!("impl method {} was not found in the class", target.name),
            )
        })?;
    let nest = nest::plan(class);
    let mut lifted = lift::lift(class, method, budget).map_err(|error| {
        DiagError::new(Stage::Lift, error.code, error.message).at_optional(error.bci)
    })?;
    let cfg = lifted.cfg;
    nest::lower(
        &cfg,
        class,
        method,
        &mut lifted.values,
        &mut lifted.ctor_head,
        &nest,
        allow_local,
        hierarchy,
        synth,
    )?;
    let extra_uses: &[crate::ir::value::ValueId] = lifted
        .ctor_head
        .as_ref()
        .map(|head| head.args.as_slice())
        .unwrap_or(&[]);
    let structured = structure::structure_with(&cfg, &lifted.values, budget, extra_uses)
        .map_err(|failure| failure.error)?;
    let cfg = structured.cfg;
    let mut values = structured.values;
    let mut decompiler = LambdaBodies {
        class,
        ctx,
        hierarchy,
        budget,
        depth,
        allow_local,
        unit,
        synth,
    };
    lambda::lower(&mut values, class, budget, depth, &mut decompiler)?;
    let mut body = convert::convert(
        &cfg,
        &values,
        &lifted.types,
        &lifted.vars,
        &structured.arena,
        lifted.ctor_head.as_ref(),
    )?;
    let _ = types::coarse(&mut body, &method.desc, budget);
    passes::pipeline(&mut body, ctx, None, unit, synth)?;
    let _ = types::fine(&mut body, &method.desc, hierarchy);
    Ok(body)
}

fn collect_stage_diags(
    index: usize,
    diags: Vec<DiagError>,
    collected: &mut Vec<(usize, DiagError)>,
) {
    for diag in diags {
        collected.push((index, diag.for_method(index)));
    }
}

fn merge_passes(target: &mut PassReport, source: &PassReport) {
    for (index, (_, source)) in source.passes.iter().enumerate() {
        if let Some((_, target)) = target.passes.get_mut(index) {
            target.changed |= source.changed;
            target.rewritten = target.rewritten.saturating_add(source.rewritten);
            target.skipped = target.skipped.saturating_add(source.skipped);
            if target.budget_hit.is_none() {
                target.budget_hit = source.budget_hit;
            }
        }
    }
}

pub(crate) fn build_report(
    class: &ClassFile,
    stats: &[Option<StructureStats>],
    stubs: &[Option<DiagCode>],
    passes: PassReport,
) -> Report {
    let mut methods = Vec::with_capacity(class.methods.len());
    let mut totals = Totals::default();
    for (index, method) in class.methods.iter().enumerate() {
        if method.code.is_some() {
            totals.methods = totals.methods.saturating_add(1);
            if stubs.get(index).copied().flatten().is_some() {
                totals.placeholders = totals.placeholders.saturating_add(1);
            }
            match stats
                .get(index)
                .and_then(Option::as_ref)
                .map(|stats| stats.fallback_level)
            {
                Some(FallbackLevel::Duplication) => {
                    totals.fallback_duplication = totals.fallback_duplication.saturating_add(1)
                }
                Some(FallbackLevel::Dispatcher) => {
                    totals.fallback_dispatcher = totals.fallback_dispatcher.saturating_add(1)
                }
                _ => totals.fallback_none = totals.fallback_none.saturating_add(1),
            }
        }
        methods.push(MethodReport {
            name: method.name.to_string(),
            desc: method.desc.to_string(),
            stats: stats.get(index).cloned().flatten(),
            stub: stubs.get(index).copied().flatten(),
            code: method.code.is_some(),
        });
    }
    Report {
        methods,
        passes,
        totals,
    }
}

fn dump_text(kind: DumpKind, class: &ClassFile, irs: &[MethodIr]) -> String {
    let mut sections = Vec::new();
    for (index, method) in class.methods.iter().enumerate() {
        let Some(ir) = irs.get(index) else {
            continue;
        };
        let section = match kind {
            DumpKind::Cfg => ir.cfg.as_ref().map(|cfg| diag::dump_cfg(method, cfg)),
            DumpKind::Values => match (&ir.values, &ir.types) {
                (Some(values), Some(types)) => Some(diag::dump_values(method, values, types)),
                _ => None,
            },
            DumpKind::Region => ir
                .region
                .as_ref()
                .map(|region| diag::dump_region(method, region)),
            DumpKind::Body => ir.body.as_ref().map(|body| diag::dump_body(method, body)),
        };
        if let Some(section) = section {
            sections.push(section);
        }
    }
    if sections.is_empty() {
        return "\n".to_string();
    }
    let mut text = sections.join("\n");
    if !text.ends_with('\n') {
        text.push('\n');
    }
    text
}

pub(crate) fn sort_collected_diags(mut diags: Vec<(usize, DiagError)>) -> Vec<DiagError> {
    diags.sort_by(|left, right| {
        (
            left.1.method.unwrap_or(usize::MAX),
            left.1.bci.unwrap_or(0),
            left.1.code.as_str(),
            left.1.stage.as_str(),
            left.1.block.map(|block| block.0).unwrap_or(0),
        )
            .cmp(&(
                right.1.method.unwrap_or(usize::MAX),
                right.1.bci.unwrap_or(0),
                right.1.code.as_str(),
                right.1.stage.as_str(),
                right.1.block.map(|block| block.0).unwrap_or(0),
            ))
    });
    diags.dedup_by(|left, right| {
        left.1.method == right.1.method
            && left.1.stage == right.1.stage
            && left.1.code == right.1.code
            && left.1.bci == right.1.bci
            && left.1.block == right.1.block
    });
    diags.into_iter().map(|(_, diag)| diag).collect()
}

trait OptionalBci {
    fn at_optional(self, bci: Option<u32>) -> Self;
}

impl OptionalBci for DiagError {
    fn at_optional(mut self, bci: Option<u32>) -> Self {
        if let Some(bci) = bci {
            self.bci = Some(bci);
        }
        self
    }
}
