//! The single-method pipeline and class-level assembly.

use std::path::PathBuf;
use std::rc::Rc;

use crate::classfile;
use crate::classpool::{ClassPool, PoolView};
use crate::convert;
use crate::diag::{
    self, Budget, DiagCode, DiagError, FallbackLevel, PassStats, Stage, StructureStats,
};
use crate::emit;
use crate::inits;
use crate::input::{ClassSource, ClasspathSource};
use crate::ir::body::Body;
use crate::ir::cfg::Cfg;
use crate::ir::region::RegionArena;
use crate::ir::table::{TypeTable, VarTable};
use crate::ir::value::ValueArena;
use crate::lambda;
use crate::lift;
use crate::model::{ClassFile, Ctx, MethodHandleRef, MethodInfo};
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
        self.diags
            .iter()
            .map(|diag| {
                if let Some(subject) = diag.render_subject() {
                    return diag.render_line(subject);
                }
                let subject = match diag.method_index() {
                    Some(index) => self
                        .report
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
struct MethodIr {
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

/// One output unit's pipeline. `class` is the complete classfile held by the
/// driver; every other class goes through `pool` (ADR 0016 §2/§5).
pub(crate) fn decompile_class(
    class: &ClassFile,
    opts: &Options,
    pool: &ClassPool,
) -> Result<Output, DiagError> {
    let view = PoolView::new(class, pool);
    let nest = nest::plan(class);
    let accessors = collect_accessors(class, &opts.budget);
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
        if &*method.name == "$deserializeLambda$" {
            collected.push((
                index,
                DiagError::new(
                    Stage::Pass,
                    DiagCode::SugarDiverged,
                    "serialization support method $deserializeLambda$ is dropped",
                )
                .for_method(index),
            ));
        }
        if method.code.is_none() || is_dropped_synthetic(method) {
            continue;
        }
        match lift::lift(class, method, &opts.budget) {
            Ok(mut lifted) => {
                collect_stage_diags(index, lifted.diags.clone(), &mut collected);
                if &*method.name == "<init>"
                    && !is_object_ctor(&view, method)
                    && lifted.ctor_head.is_none()
                {
                    return Err(ctor_failure(&view));
                }
                let cfg = lifted.cfg;
                if let Err(error) = nest::lower(
                    &cfg,
                    class,
                    method,
                    &mut lifted.values,
                    &mut lifted.ctor_head,
                    &nest,
                    &accessors,
                ) {
                    if error.code == DiagCode::CtorUnrepresentable {
                        return Err(error);
                    }
                    stub_method(
                        &view,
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
                                &view,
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
                    ctx: &view,
                    budget: &opts.budget,
                    depth: 0,
                };
                if let Err(error) =
                    lambda::lower(&mut values, class, &opts.budget, 0, &mut decompiler)
                {
                    stub_method(
                        &view,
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
                            passes::pipeline(&mut body, &view, dump_after);
                        merge_passes(&mut pass_report, &report);
                        collect_stage_diags(index, pass_diags, &mut collected);
                        collect_stage_diags(
                            index,
                            types::fine(&mut body, &method.desc, &view),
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
                                .ok_or_else(|| ctor_failure(&view))?;
                            let mut body = convert::ctor_stub_from_values(
                                head,
                                &values,
                                &lifted.types,
                                &lifted.vars,
                            )
                            .map_err(ctor_stub_error)?;
                            passes::name_stub(&mut body, &view);
                            bodies[index] = Some(body);
                            stubs[index] = Some(error.code);
                            stats[index] = Some(StructureStats::default());
                        } else {
                            stub_method(
                                &view,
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
                if &*method.name == "<init>" && !is_object_ctor(&view, method) {
                    let head = error
                        .ctor_head
                        .as_ref()
                        .ok_or_else(|| ctor_failure(&view))?;
                    let body =
                        convert::ctor_stub(head, is_enum_class(&view)).map_err(ctor_stub_error)?;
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

    if nest.restore_rejected {
        collected.push((
            usize::MAX,
            DiagError::new(
                Stage::Nest,
                DiagCode::SugarDiverged,
                format!(
                    "{} keeps its this$k field: the external-instance conditions do not hold",
                    class.this_class.source_name()
                ),
            ),
        ));
    }
    let mut unit = emit::prepare(class, &nest, &bodies)?;
    if let Some(input) = find_class_mut(&mut unit.root, class.this_class.as_str()) {
        for method in &mut input.methods {
            method.stub = stubs.get(usize::from(method.id.0)).copied().flatten();
        }
    }
    inits::fold(&mut unit)?;

    let artifact = match opts.dump {
        Some(request) => Artifact::Dump {
            kind: request.kind,
            text: dump_text(request.kind, class, &irs),
        },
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

    let report = build_report(class, &stats, &stubs, pass_report);
    let mut diags = sort_diags(collected);
    // Pool diagnostics belong to this output unit: deduplicated by (code, name)
    // and rendered after the method/class diagnostics (ADR 0016 §9).
    diags.extend(view.diagnostics());
    Ok(Output {
        artifact,
        diags,
        report,
    })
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

fn is_dropped_synthetic(method: &MethodInfo) -> bool {
    if method.flags.contains(crate::model::AccessFlags::SYNTHETIC)
        || method.flags.contains(crate::model::AccessFlags::BRIDGE)
    {
        return true;
    }
    let name = &*method.name;
    name.starts_with("access$") || name.starts_with("lambda$") || name == "$deserializeLambda$"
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
struct LambdaBodies<'a> {
    class: &'a ClassFile,
    ctx: &'a dyn Ctx,
    budget: &'a Budget,
    depth: usize,
}

impl lambda::MethodDecompiler for LambdaBodies<'_> {
    fn decompile_lambda_body(&mut self, target: &MethodHandleRef) -> Result<Body, DiagError> {
        decompile_lambda_body(
            self.class,
            self.ctx,
            self.budget,
            target,
            self.depth.saturating_add(1),
        )
    }
}

fn decompile_lambda_body(
    class: &ClassFile,
    ctx: &dyn Ctx,
    budget: &Budget,
    target: &MethodHandleRef,
    depth: usize,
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
    let accessors = collect_accessors(class, budget);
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
        &accessors,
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
        budget,
        depth,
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
    let _ = passes::pipeline(&mut body, ctx, None);
    let _ = types::fine(&mut body, &method.desc, ctx);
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

fn collect_accessors(
    class: &ClassFile,
    budget: &Budget,
) -> std::collections::BTreeMap<(String, String), nest::AccessorShape> {
    use std::collections::BTreeMap;
    let mut accessors = BTreeMap::new();
    for method in &class.methods {
        if !method.name.starts_with("access$") || method.code.is_none() {
            continue;
        }
        let Ok(lifted) = lift::lift(class, method, budget) else {
            continue;
        };
        if let Some(shape) = nest::accessor_shape(&lifted.values) {
            accessors.insert((method.name.to_string(), method.desc.to_string()), shape);
        }
    }
    accessors
}

fn find_class_mut<'a>(
    root: &'a mut crate::ir::unit::ClassDecl,
    name: &str,
) -> Option<&'a mut crate::ir::unit::ClassDecl> {
    if root.name.as_str() == name {
        return Some(root);
    }
    for inner in &mut root.inner {
        if let Some(found) = find_class_mut(inner, name) {
            return Some(found);
        }
    }
    None
}

fn build_report(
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

fn sort_diags(mut diags: Vec<(usize, DiagError)>) -> Vec<DiagError> {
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
