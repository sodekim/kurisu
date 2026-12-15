//! Budgets, diagnostic codes and deterministic dump views.

use std::fmt::Write as _;

pub use crate::ir::cfg::BlockId;

use crate::ir::body::{Body, Expr, ExprKind, LValue, Stmt};
use crate::ir::cfg::{Cfg, Term};
use crate::ir::region::{CatchKinds, Region, RegionArena};
use crate::ir::table::{TypeTable, TypeVarId};
use crate::ir::value::MethodRefForm;
use crate::ir::value::{CtorTarget, ValueArena, ValueOp};
use crate::model::{
    AccessFlags, BootstrapArg, BootstrapRef, BudgetKind, ClassRef, MethodInfo, TypeRef, UnOpKind,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Budget {
    pub max_blocks_per_method: usize,
    pub max_struct_depth: usize,
    pub max_lambda_depth: usize,
    pub max_method_bytes: u32,
    pub visit_per_block: usize,
    pub visit_base: usize,
    pub work_per_block: usize,
    pub work_base: usize,
    pub max_copy_blocks: usize,
    pub max_split_rounds: u32,
    pub max_type_rounds: u32,
    pub max_sugar_rounds: u32,
    pub max_inline_cost: u32,

    // 输出单元级池预算（ADR 0016 §7）。按输出单元重置，纯计数。
    pub max_external_class_loads: usize,
    pub max_sibling_code_fetches: usize,
    pub max_external_class_bytes: usize,
    pub max_hierarchy_nodes: usize,
    pub meta_cache_capacity: usize,
    pub code_cache_capacity: usize,
}

impl Default for Budget {
    fn default() -> Self {
        Self {
            max_blocks_per_method: 4096,
            max_struct_depth: 256,
            max_lambda_depth: 8,
            max_method_bytes: 65535,
            visit_per_block: 8,
            visit_base: 128,
            work_per_block: 128,
            work_base: 600_000,
            max_copy_blocks: 64,
            max_split_rounds: 5,
            max_type_rounds: 8,
            max_sugar_rounds: 8,
            max_inline_cost: 8,
            max_external_class_loads: 2048,
            max_sibling_code_fetches: 256,
            max_external_class_bytes: 16 * 1024 * 1024,
            max_hierarchy_nodes: 256,
            meta_cache_capacity: 4096,
            code_cache_capacity: 8,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub(crate) struct BudgetCursor {
    pub visits_left: usize,
    pub work_left: usize,
}

impl Budget {
    /// `entry_blocks` is `Cfg.blocks.len()` at the structure entry, including
    /// virtual entry/exit and handler blocks.
    #[allow(dead_code)]
    pub(crate) fn cursor(&self, entry_blocks: usize) -> BudgetCursor {
        BudgetCursor {
            visits_left: self.visit_base + self.visit_per_block * entry_blocks,
            work_left: self.work_base + self.work_per_block * entry_blocks,
        }
    }
}

/// Per-output-unit class-pool cursor (ADR 0016 §4/§7): the two pool budgets
/// that reset for every output unit, plus the unit-scoped `Unavailable`
/// negative cache that ends when the unit does.
#[derive(Clone, Debug)]
pub(crate) struct PoolCursor {
    external_loads_left: usize,
    sibling_code_fetches_left: usize,
    unavailable: std::collections::BTreeMap<ClassRef, BudgetKind>,
}

#[allow(dead_code)]
impl PoolCursor {
    pub(crate) fn new(budget: &Budget) -> Self {
        Self {
            external_loads_left: budget.max_external_class_loads,
            sibling_code_fetches_left: budget.max_sibling_code_fetches,
            unavailable: std::collections::BTreeMap::new(),
        }
    }

    /// Counts one `-cp` class parse. `false` means the unit's load budget is
    /// exhausted (ADR 0016 §7: a new lookup then answers `Unavailable`).
    pub(crate) fn take_external_load(&mut self) -> bool {
        if self.external_loads_left == 0 {
            return false;
        }
        self.external_loads_left -= 1;
        true
    }

    /// A failed external class does not consume load budget (ADR 0016 §7).
    pub(crate) fn refund_external_load(&mut self) {
        self.external_loads_left = self.external_loads_left.saturating_add(1);
    }

    /// Counts one pool code query, cache hits included (ADR 0016 §7).
    pub(crate) fn take_code_fetch(&mut self) -> bool {
        if self.sibling_code_fetches_left == 0 {
            return false;
        }
        self.sibling_code_fetches_left -= 1;
        true
    }

    pub(crate) fn cached_unavailable(&self, class: &ClassRef) -> Option<BudgetKind> {
        self.unavailable.get(class).copied()
    }

    pub(crate) fn mark_unavailable(&mut self, class: &ClassRef, kind: BudgetKind) {
        self.unavailable.insert(class.clone(), kind);
    }
}

#[cfg(test)]
impl PoolCursor {
    pub(crate) fn external_loads_left(&self) -> usize {
        self.external_loads_left
    }

    pub(crate) fn sibling_code_fetches_left(&self) -> usize {
        self.sibling_code_fetches_left
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum DiagCode {
    InvalidClassfile,
    UnsupportedBytecode,
    StructIrreducible,
    StructDepthExceeded,
    StructTargetInterior,
    StructJumpIntoLoop,
    TryOverlap,
    SyncUnpaired,
    CopyBudgetExceeded,
    CopyRejected,
    MethodTooLarge,
    StructVisitExceeded,
    StructWorkExceeded,
    StructDispatchUnsound,
    TypeSolveDiverged,
    DropFrame,
    CoalesceFailed,
    NestUnresolved,
    TypeWidened,
    SugarDiverged,
    Unrepresentable,
    CtorUnrepresentable,
    EmitFailed,
    // v0.2 input/classpool codes (spec §7.5; ADR 0014/0016/0017).
    MisplacedClass,
    DuplicateClass,
    UnsupportedMultiRelease,
    UnsupportedEntry,
    UnsupportedVersion,
    EntryUnreadable,
    ExternalClassInvalid,
    ExternalClassTooLarge,
    PoolLoadExceeded,
    PoolCodeFetchExceeded,
    HierarchyTruncated,
    HierarchyCycle,
    // v0.2 batch codes (spec §7.5; ADR 0015/0017/0019).
    MissingHost,
    WriteFailed,
    InternalPanic,
    // v0.2 local/anonymous class codes (spec §7.5; ADR 0015 §9, ADR 0020 §4).
    LocalClassUnhosted,
    StandaloneIllegal,
    CaptureDiverged,
    LocalClassHostFailed,
    LocalAnonEscaped,
    AnonymousShapeDiverged,
    LocalClassInLambda,
    // v0.2 cross-classfile synthetic members (spec §7.5; ADR 0022 §10).
    AccessorKept,
    EnumSwitchKept,
    AccessorUnresolved,
    EnumSwitchUnresolved,
    // v0.2 enum constant bodies (spec §7.5; ADR 0021 §6).
    EnumConstantBodyUnsupported,
    EnumConstantBodyUnhosted,
    // v0.3 static initialization (spec §7.5; ADR 0029 §3).
    StaticInitDropped,
}

impl DiagCode {
    pub fn as_str(self) -> &'static str {
        match self {
            DiagCode::InvalidClassfile => "InvalidClassfile",
            DiagCode::UnsupportedBytecode => "UnsupportedBytecode",
            DiagCode::StructIrreducible => "StructIrreducible",
            DiagCode::StructDepthExceeded => "StructDepthExceeded",
            DiagCode::StructTargetInterior => "StructTargetInterior",
            DiagCode::StructJumpIntoLoop => "StructJumpIntoLoop",
            DiagCode::TryOverlap => "TryOverlap",
            DiagCode::SyncUnpaired => "SyncUnpaired",
            DiagCode::CopyBudgetExceeded => "CopyBudgetExceeded",
            DiagCode::CopyRejected => "CopyRejected",
            DiagCode::MethodTooLarge => "MethodTooLarge",
            DiagCode::StructVisitExceeded => "StructVisitExceeded",
            DiagCode::StructWorkExceeded => "StructWorkExceeded",
            DiagCode::StructDispatchUnsound => "StructDispatchUnsound",
            DiagCode::TypeSolveDiverged => "TypeSolveDiverged",
            DiagCode::DropFrame => "DropFrame",
            DiagCode::CoalesceFailed => "CoalesceFailed",
            DiagCode::NestUnresolved => "NestUnresolved",
            DiagCode::TypeWidened => "TypeWidened",
            DiagCode::SugarDiverged => "SugarDiverged",
            DiagCode::Unrepresentable => "Unrepresentable",
            DiagCode::CtorUnrepresentable => "CtorUnrepresentable",
            DiagCode::EmitFailed => "EmitFailed",
            DiagCode::MisplacedClass => "MisplacedClass",
            DiagCode::DuplicateClass => "DuplicateClass",
            DiagCode::UnsupportedMultiRelease => "UnsupportedMultiRelease",
            DiagCode::UnsupportedEntry => "UnsupportedEntry",
            DiagCode::UnsupportedVersion => "UnsupportedVersion",
            DiagCode::EntryUnreadable => "EntryUnreadable",
            DiagCode::ExternalClassInvalid => "ExternalClassInvalid",
            DiagCode::ExternalClassTooLarge => "ExternalClassTooLarge",
            DiagCode::PoolLoadExceeded => "PoolLoadExceeded",
            DiagCode::PoolCodeFetchExceeded => "PoolCodeFetchExceeded",
            DiagCode::HierarchyTruncated => "HierarchyTruncated",
            DiagCode::HierarchyCycle => "HierarchyCycle",
            DiagCode::MissingHost => "MissingHost",
            DiagCode::WriteFailed => "WriteFailed",
            DiagCode::InternalPanic => "InternalPanic",
            DiagCode::LocalClassUnhosted => "LocalClassUnhosted",
            DiagCode::StandaloneIllegal => "StandaloneIllegal",
            DiagCode::CaptureDiverged => "CaptureDiverged",
            DiagCode::LocalClassHostFailed => "LocalClassHostFailed",
            DiagCode::LocalAnonEscaped => "LocalAnonEscaped",
            DiagCode::AnonymousShapeDiverged => "AnonymousShapeDiverged",
            DiagCode::LocalClassInLambda => "LocalClassInLambda",
            DiagCode::AccessorKept => "AccessorKept",
            DiagCode::EnumSwitchKept => "EnumSwitchKept",
            DiagCode::AccessorUnresolved => "AccessorUnresolved",
            DiagCode::EnumSwitchUnresolved => "EnumSwitchUnresolved",
            DiagCode::EnumConstantBodyUnsupported => "EnumConstantBodyUnsupported",
            DiagCode::EnumConstantBodyUnhosted => "EnumConstantBodyUnhosted",
            DiagCode::StaticInitDropped => "StaticInitDropped",
        }
    }

    pub(crate) fn is_error(self) -> bool {
        matches!(
            self,
            DiagCode::InvalidClassfile
                | DiagCode::UnsupportedBytecode
                | DiagCode::TryOverlap
                | DiagCode::SyncUnpaired
                | DiagCode::MethodTooLarge
                | DiagCode::StructDispatchUnsound
                | DiagCode::NestUnresolved
                | DiagCode::Unrepresentable
                | DiagCode::CtorUnrepresentable
                | DiagCode::EmitFailed
                | DiagCode::DuplicateClass
                | DiagCode::UnsupportedVersion
                | DiagCode::EntryUnreadable
                | DiagCode::MissingHost
                | DiagCode::WriteFailed
                | DiagCode::InternalPanic
                | DiagCode::LocalClassUnhosted
                | DiagCode::StandaloneIllegal
                | DiagCode::AccessorUnresolved
                | DiagCode::EnumSwitchUnresolved
                | DiagCode::EnumConstantBodyUnsupported
                | DiagCode::EnumConstantBodyUnhosted
        )
    }

    /// Degraded forms (ADR 0015 §9, ADR 0022 §10, ADR 0029 §3): the class is
    /// written, but in a form that preserves semantics at the cost of source
    /// shape. These codes never enter the class-failure rate. `accessors`/
    /// `enum_switch` add `AccessorKept`/`EnumSwitchKept` in M1c; `prepare`/
    /// `inits`/`emit` add `StaticInitDropped` in v0.3.
    pub(crate) fn is_degraded(self) -> bool {
        matches!(
            self,
            DiagCode::CaptureDiverged
                | DiagCode::LocalClassHostFailed
                | DiagCode::LocalAnonEscaped
                | DiagCode::AnonymousShapeDiverged
                | DiagCode::LocalClassInLambda
                | DiagCode::AccessorKept
                | DiagCode::EnumSwitchKept
                // ADR 0029 §3: the class is written, but its static
                // initializer was dropped and its blank finals carry the JVM
                // default instead of the value `static {}` would have given.
                | DiagCode::StaticInitDropped
        )
    }

    /// Exit code this code contributes when it is a method/class verdict.
    pub(crate) fn exit_code(self) -> u8 {
        match self {
            DiagCode::InvalidClassfile => 3,
            DiagCode::UnsupportedBytecode
            | DiagCode::TryOverlap
            | DiagCode::SyncUnpaired
            | DiagCode::MethodTooLarge
            | DiagCode::StructDispatchUnsound
            | DiagCode::NestUnresolved
            | DiagCode::Unrepresentable
            | DiagCode::AccessorUnresolved
            | DiagCode::EnumSwitchUnresolved
            | DiagCode::EmitFailed => 4,
            DiagCode::CtorUnrepresentable => 5,
            DiagCode::UnsupportedVersion
            | DiagCode::EntryUnreadable
            | DiagCode::MissingHost
            | DiagCode::InternalPanic
            | DiagCode::LocalClassUnhosted
            | DiagCode::StandaloneIllegal
            | DiagCode::EnumConstantBodyUnsupported
            | DiagCode::EnumConstantBodyUnhosted => 6,
            DiagCode::WriteFailed => 7,
            _ => 0,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Stage {
    Input,
    Classfile,
    Model,
    Lift,
    Nest,
    Structure,
    Lambda,
    Convert,
    Types,
    Pool,
    Pass,
    /// `prepare`'s class-level decisions (ADR 0029 §3); the static-initializer
    /// drop is the first one that needs a stage of its own.
    Prepare,
    Inits,
    Emit,
}

impl Stage {
    pub fn as_str(self) -> &'static str {
        match self {
            Stage::Input => "input",
            Stage::Classfile => "classfile",
            Stage::Model => "model",
            Stage::Lift => "lift",
            Stage::Nest => "nest",
            Stage::Structure => "structure",
            Stage::Lambda => "lambda",
            Stage::Convert => "convert",
            Stage::Types => "types",
            Stage::Pool => "pool",
            Stage::Pass => "pass",
            Stage::Prepare => "prepare",
            Stage::Inits => "inits",
            Stage::Emit => "emit",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct DiagError {
    pub stage: Stage,
    pub code: DiagCode,
    pub block: Option<BlockId>,
    pub bci: Option<u32>,
    pub message: String,
    /// Method-table index for CLI rendering; not part of the public contract
    /// fields but keeps the stable diagnostic line unambiguous across methods.
    pub(crate) method: Option<usize>,
    /// Explicit rendering subject for diagnostics that are not about a method
    /// (pool lookups name the external class, not the class under work).
    pub(crate) subject: Option<String>,
    /// The declaration a unit-wide pass refused. `inits` and `emit` walk the
    /// whole output unit (root, members, constant bodies, inlined locals), so
    /// their diagnostics must name the class they belong to; the batch layer
    /// routes each one to that candidate instead of piling them on the root
    /// (spec §7.2). `None` for diagnostics that are scoped by their method or
    /// subject already.
    pub(crate) owner: Option<crate::model::ClassRef>,
}

impl DiagError {
    pub(crate) fn new(stage: Stage, code: DiagCode, message: impl Into<String>) -> Self {
        Self {
            stage,
            code,
            block: None,
            bci: None,
            message: message.into(),
            method: None,
            subject: None,
            owner: None,
        }
    }

    /// Name the declaration this diagnostic belongs to. Monotone: a nested
    /// class tags its own diagnostics first, so an outer walk never overwrites
    /// the inner owner.
    pub(crate) fn set_owner(&mut self, class: crate::model::ClassRef) {
        if self.owner.is_none() {
            self.owner = Some(class);
        }
    }

    pub(crate) fn owner(&self) -> Option<&crate::model::ClassRef> {
        self.owner.as_ref()
    }

    pub(crate) fn for_class(mut self, class: crate::model::ClassRef) -> Self {
        self.set_owner(class);
        self
    }

    /// Drop the owner once the batch layer has routed the diagnostic; a
    /// routed diagnostic renders against the candidate it was routed to.
    pub(crate) fn clear_owner(&mut self) {
        self.owner = None;
    }

    pub(crate) fn with_subject(mut self, subject: impl Into<String>) -> Self {
        self.subject = Some(subject.into());
        self
    }

    pub(crate) fn render_subject(&self) -> Option<&str> {
        self.subject.as_deref()
    }

    pub(crate) fn at_bci(mut self, bci: u32) -> Self {
        self.bci = Some(bci);
        self
    }

    pub(crate) fn for_method(mut self, method: usize) -> Self {
        self.method = Some(method);
        self
    }

    pub(crate) fn for_optional_method(self, method: Option<usize>) -> Self {
        match method {
            Some(method) => self.for_method(method),
            None => self,
        }
    }

    pub(crate) fn severity(&self) -> &'static str {
        if self.code.is_error() {
            "error"
        } else {
            "warn"
        }
    }

    pub(crate) fn method_index(&self) -> Option<usize> {
        self.method
    }

    /// Stable diagnostic line, e.g.
    /// `error[Unrepresentable] convert sumTo(I)I bci=44 block=b7: ...`.
    pub fn block_id(&self) -> Option<u32> {
        self.block.map(|block| block.0)
    }

    pub fn render_line(&self, subject: &str) -> String {
        let bci = match self.bci {
            Some(value) => value.to_string(),
            None => "-".to_string(),
        };
        let block = match self.block {
            Some(value) => format!("b{}", value.0),
            None => "-".to_string(),
        };
        format!(
            "{}[{}] {} {} bci={} block={}: {}",
            self.severity(),
            self.code.as_str(),
            self.stage.as_str(),
            subject,
            bci,
            block,
            self.message
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum FallbackLevel {
    #[default]
    None,
    Duplication,
    Dispatcher,
}

#[derive(Clone, Debug, Default)]
pub struct StructureStats {
    pub blocks: u32,
    pub regions: u32,
    pub labels: u32,
    pub escape_edges: u32,
    pub copied_blocks: u32,
    pub dispatchers: u32,
    pub fallback_level: FallbackLevel,
    pub reasons: Vec<(DiagCode, u32)>,
}

#[derive(Clone, Debug, Default)]
pub struct PassStats {
    pub changed: bool,
    pub rewritten: u32,
    pub skipped: u32,
    pub budget_hit: Option<DiagCode>,
}

#[derive(Clone, Debug, Default)]
pub struct PassReport {
    pub passes: Vec<(&'static str, PassStats)>,
}

// ---------------------------------------------------------------------------
// Deterministic dump views (IR contract §8).
// ---------------------------------------------------------------------------

pub(crate) fn dump_cfg(method: &MethodInfo, cfg: &Cfg) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "cfg {} ({}) -> {} access={}  blocks={} entry=b{} exit=b{}",
        method.name,
        method
            .desc
            .params
            .iter()
            .map(TypeRef::source_name)
            .collect::<Vec<_>>()
            .join(", "),
        method.desc.ret.source_name(),
        access_text(method.flags),
        cfg.blocks.len(),
        cfg.entry.0,
        cfg.exit.0
    );
    if !cfg.handlers.is_empty() {
        out.push_str("  handlers\n");
        for handler in &cfg.handlers {
            let catch = match &handler.catch.class {
                Some(class) => format!("catch {}", class.source_name()),
                None => "catch_all".to_string(),
            };
            let _ = writeln!(
                out,
                "    pc={}..{} -> {} at b{}",
                handler.start_pc, handler.end_pc, catch, handler.handler.0
            );
        }
    }
    let mut blocks: Vec<&crate::ir::cfg::Block> = cfg.blocks.iter().collect();
    blocks.sort_unstable_by_key(|block| block.id);
    for block in blocks {
        let stack: Vec<String> = block
            .stack_in
            .iter()
            .map(|value| format!("v{}", value.0))
            .collect();
        let mut preds: Vec<u32> = block.pred.iter().map(|id| id.0).collect();
        preds.sort_unstable();
        preds.dedup();
        let preds = preds
            .iter()
            .map(|id| format!("b{id}"))
            .collect::<Vec<_>>()
            .join(",");
        let mut succs: Vec<u32> = block.succ.iter().map(|id| id.0).collect();
        succs.sort_unstable();
        succs.dedup();
        let succs = succs
            .iter()
            .map(|id| format!("b{id}"))
            .collect::<Vec<_>>()
            .join(",");
        let where_ = if block.id == cfg.entry {
            "entry".to_string()
        } else if block.id == cfg.exit {
            "exit".to_string()
        } else {
            format!("pc={}..{}", block.start_pc, block.end_pc)
        };
        let _ = writeln!(
            out,
            "  b{} {}  preds=[{}] succs=[{}] stack_in=[{}]",
            block.id.0,
            where_,
            preds,
            succs,
            stack.join(",")
        );
        out.push_str("    ");
        out.push_str(&term_text(&block.term));
        out.push('\n');
    }
    out
}

fn term_text(term: &Term) -> String {
    match term {
        Term::Goto(target) => format!("goto b{}", target.0),
        Term::Branch {
            cond,
            if_true,
            if_false,
        } => format!(
            "branch v{}  if_true=b{} if_false=b{}",
            cond.0, if_true.0, if_false.0
        ),
        Term::Switch {
            key,
            cases,
            default,
        } => {
            let mut cases: Vec<(i32, BlockId)> = cases.clone();
            cases.sort_by_key(|(key, _)| *key);
            let cases = cases
                .iter()
                .map(|(key, block)| format!("{key}->b{}", block.0))
                .collect::<Vec<_>>()
                .join(", ");
            format!(
                "switch v{}  cases=[{}] default=b{}",
                key.0, cases, default.0
            )
        }
        Term::Return(Some(value)) => format!("return v{}", value.0),
        Term::Return(None) => "return".to_string(),
        Term::Throw(value) => format!("throw v{}", value.0),
    }
}

pub(crate) fn dump_values(method: &MethodInfo, arena: &ValueArena, types: &TypeTable) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "values {} ({}) -> {} access={}  count={}",
        method.name,
        method
            .desc
            .params
            .iter()
            .map(TypeRef::source_name)
            .collect::<Vec<_>>()
            .join(", "),
        method.desc.ret.source_name(),
        access_text(method.flags),
        arena.values.len()
    );
    let mut unresolved: Vec<u32> = arena
        .values
        .iter()
        .filter_map(|value| match types.get(value.ty) {
            Some(var) => match &var.resolved {
                Some(resolved) if !resolved.is_unknown() => None,
                _ => Some(value.ty.0),
            },
            None => Some(value.ty.0),
        })
        .collect();
    unresolved.sort_unstable();
    unresolved.dedup();
    if !unresolved.is_empty() {
        out.push_str("  types\n");
        for id in &unresolved {
            if let Some(var) = types.get(TypeVarId(*id)) {
                let _ = writeln!(
                    out,
                    "    t{} ?  lower={}  upper={}",
                    id,
                    var.lower.source_name(),
                    var.upper.source_name()
                );
            }
        }
    }
    for (id, value) in arena.values.iter().enumerate() {
        let ty = match types.get(value.ty) {
            Some(var) => match &var.resolved {
                Some(resolved) if !resolved.is_unknown() => resolved.source_name(),
                _ => format!("?t{}", value.ty.0),
            },
            None => format!("?t{}", value.ty.0),
        };
        let mut line = format!("  v{}  {}", id, value_op_text(&value.op));
        let _ = write!(
            line,
            "  ty={}  uses={}  bci={}  blk=b{}",
            ty,
            arena.uses.get(id).copied().unwrap_or(0),
            value.bci,
            value.def_block.0
        );
        if let ValueOp::Phi(args) = &value.op {
            let args = args
                .iter()
                .map(|(block, value)| format!("b{}->v{}", block.0, value.0))
                .collect::<Vec<_>>()
                .join(",");
            let _ = write!(line, "  args=[{args}]");
        } else if !value.args.is_empty() {
            let args = value
                .args
                .iter()
                .map(|value| format!("v{}", value.0))
                .collect::<Vec<_>>()
                .join(",");
            let _ = write!(line, "  args=[{args}]");
        }
        let effects = value.effects.dump_names();
        if !effects.is_empty() {
            let _ = write!(line, "  eff={}", effects.join("|"));
        }
        out.push_str(&line);
        out.push('\n');
    }
    out
}

fn value_op_text(op: &ValueOp) -> String {
    match op {
        ValueOp::Const(constant) => format!("const {}", constant.dump_literal()),
        ValueOp::LocalGet(local) => format!("local x{}.{}", local.slot, local.version),
        ValueOp::LocalPut(local) => format!("localput x{}.{}", local.slot, local.version),
        ValueOp::OuterThis { level } => format!("outer-this {level}"),
        ValueOp::Caught => "caught".to_string(),
        ValueOp::FieldGet {
            owner,
            name,
            desc,
            is_static,
        } => format!(
            "fieldget {} {}.{} : {}",
            if *is_static { "static" } else { "virtual" },
            owner.source_name(),
            name,
            desc.source_name()
        ),
        ValueOp::FieldPut {
            owner,
            name,
            desc,
            is_static,
        } => format!(
            "fieldput {} {}.{} : {}",
            if *is_static { "static" } else { "virtual" },
            owner.source_name(),
            name,
            desc.source_name()
        ),
        ValueOp::ArrayLoad => "arrayload".to_string(),
        ValueOp::ArrayStore => "arraystore".to_string(),
        ValueOp::NewArray { array } => format!("newarray {}", array.source_name()),
        ValueOp::Invoke {
            kind,
            owner,
            name,
            desc,
        } => match kind {
            crate::ir::InvokeKind::Dynamic { bootstrap } => {
                format!("invoke dynamic {}", bootstrap_text(bootstrap))
            }
            _ => format!(
                "invoke {} {}.{}({}) -> {}",
                kind.dump_name(),
                owner.source_name(),
                name,
                desc.params
                    .iter()
                    .map(TypeRef::source_name)
                    .collect::<Vec<_>>()
                    .join(", "),
                desc.ret.source_name()
            ),
        },
        ValueOp::New(class) => format!("new {}", class.source_name()),
        ValueOp::Cast(ty) => format!("cast {}", ty.source_name()),
        ValueOp::BinOp(op) => format!("binop {}", op.dump_name()),
        ValueOp::Cmp { kind } => format!("cmp {}", kind.dump_name()),
        ValueOp::UnOp(op) => format!("unop {}", unop_name(*op)),
        ValueOp::InstanceOf(ty) => format!("instanceof {}", ty.source_name()),
        ValueOp::Length => "length".to_string(),
        ValueOp::MonitorEnter => "monitor-enter".to_string(),
        ValueOp::MonitorExit => "monitor-exit".to_string(),
        ValueOp::Lambda(lambda) => format!(
            "lambda params=[{}]",
            lambda
                .params
                .iter()
                .map(|local| format!("x{}.{}", local.slot, local.version))
                .collect::<Vec<_>>()
                .join(",")
        ),
        ValueOp::MethodRef(info) => format!(
            "methodref {} {}.{}({}) -> {}",
            info.form.dump_name(),
            info.owner.source_name(),
            info.name,
            info.desc
                .params
                .iter()
                .map(TypeRef::source_name)
                .collect::<Vec<_>>()
                .join(", "),
            info.desc.ret.source_name()
        ),
        ValueOp::Phi(_) => "phi".to_string(),
    }
}

fn bootstrap_text(bootstrap: &BootstrapRef) -> String {
    let args = bootstrap
        .args
        .iter()
        .map(bootstrap_arg_text)
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "bootstrap invokestatic {}.{}{} args=[{}]",
        bootstrap.owner.as_str(),
        bootstrap.name,
        bootstrap.desc,
        args
    )
}

fn bootstrap_arg_text(arg: &BootstrapArg) -> String {
    match arg {
        BootstrapArg::MethodType(desc) => format!("methodtype({desc})"),
        BootstrapArg::MethodHandle(handle) => format!(
            "methodhandle({} {}.{}{})",
            handle.kind.dump_name(),
            handle.owner.source_name(),
            handle.name,
            handle.desc
        ),
        BootstrapArg::Class(class) => format!("class {}", class.source_name()),
        BootstrapArg::Int(value) => format!("int {value}"),
        BootstrapArg::String(value) => crate::model::constant::quote_string(value),
        BootstrapArg::Other => "other".to_string(),
    }
}

fn unop_name(op: UnOpKind) -> &'static str {
    match op {
        UnOpKind::Neg => "neg",
        UnOpKind::Not => "not",
    }
}

pub(crate) fn dump_region(method: &MethodInfo, arena: &RegionArena) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "region {} ({}) -> {} access={}  regions={} labels={}",
        method.name,
        method
            .desc
            .params
            .iter()
            .map(TypeRef::source_name)
            .collect::<Vec<_>>()
            .join(", "),
        method.desc.ret.source_name(),
        access_text(method.flags),
        arena.regions.len(),
        arena.labels.next
    );
    if let Some(root) = arena.regions.len().checked_sub(1) {
        dump_region_node(
            &mut out,
            arena,
            crate::ir::RegionId(u32::try_from(root).unwrap_or(u32::MAX)),
            1,
            None,
        );
    }
    out
}

fn dump_region_node(
    out: &mut String,
    arena: &RegionArena,
    id: crate::ir::RegionId,
    depth: usize,
    prefix: Option<&str>,
) {
    let Some(region) = arena.get(id) else {
        return;
    };
    let indent = "  ".repeat(depth);
    let child_indent = "  ".repeat(depth + 1);
    let prefix = prefix.unwrap_or("");
    let tag = format!("r{}", id.0);
    match region {
        Region::Block(block) => {
            let _ = writeln!(out, "{indent}{prefix}{tag} block b{}", block.0);
        }
        Region::Seq(children) => {
            let _ = writeln!(out, "{indent}{prefix}{tag} seq");
            for child in children {
                dump_region_node(out, arena, *child, depth + 1, None);
            }
        }
        Region::If {
            branch,
            then_,
            else_,
            follow,
        } => {
            let follow = follow
                .map(|block| format!("b{}", block.0))
                .unwrap_or_else(|| "-".to_string());
            let _ = writeln!(
                out,
                "{indent}{prefix}{tag} if branch=b{} follow={}",
                branch.0, follow
            );
            dump_region_node(out, arena, *then_, depth + 1, Some("then "));
            if let Some(else_) = else_ {
                dump_region_node(out, arena, *else_, depth + 1, Some("else "));
            }
        }
        Region::Switch {
            header,
            cases,
            default,
            follow,
        } => {
            let follow = follow
                .map(|block| format!("b{}", block.0))
                .unwrap_or_else(|| "-".to_string());
            let _ = writeln!(
                out,
                "{indent}{prefix}{tag} switch header=b{} follow={}",
                header.0, follow
            );
            // Keys sharing one case body share its `RegionId`; group them so
            // the body is dumped once (IR contract §4.2 #6). The default body
            // may be the same region as a case body, so it is folded into that
            // group as well.
            let mut grouped: Vec<(crate::ir::RegionId, Vec<i32>)> = Vec::new();
            for (key, region) in cases {
                match grouped.iter_mut().find(|(id, _)| id == region) {
                    Some((_, keys)) => keys.push(*key),
                    None => grouped.push((*region, vec![*key])),
                }
            }
            if let Some(default) = default {
                if !grouped.iter().any(|(id, _)| id == default) {
                    grouped.push((*default, Vec::new()));
                }
            }
            for (region, keys) in grouped {
                if Some(region) == *default {
                    let _ = writeln!(out, "{child_indent}default:");
                }
                if !keys.is_empty() {
                    let keys = keys
                        .iter()
                        .map(|key| key.to_string())
                        .collect::<Vec<_>>()
                        .join(", ");
                    let _ = writeln!(out, "{child_indent}case {keys}:");
                }
                dump_region_node(out, arena, region, depth + 2, None);
            }
        }
        Region::Loop {
            kind,
            header,
            body,
            follow,
        } => {
            let kind = match kind {
                crate::ir::region::LoopKind::While => "while",
                crate::ir::region::LoopKind::DoWhile => "do-while",
                crate::ir::region::LoopKind::Infinite => "infinite",
            };
            let follow = follow
                .map(|block| format!("b{}", block.0))
                .unwrap_or_else(|| "-".to_string());
            let _ = writeln!(
                out,
                "{indent}{prefix}{tag} loop kind={} header=b{} follow={}",
                kind, header.0, follow
            );
            dump_region_node(out, arena, *body, depth + 1, None);
        }
        Region::Labeled { label, body } => {
            let _ = writeln!(out, "{indent}{prefix}{tag} labeled label=lbl{}", label.0);
            dump_region_node(out, arena, *body, depth + 1, None);
        }
        Region::Try {
            body,
            catches,
            finally_,
        } => {
            let declared = arena.entry(*body).map(|block| format!("b{}", block.0));
            let _ = match declared {
                Some(entry) => writeln!(out, "{indent}{prefix}{tag} try entry={entry}"),
                None => writeln!(out, "{indent}{prefix}{tag} try entry=-"),
            };
            let _ = writeln!(out, "{child_indent}body");
            dump_region_node(out, arena, *body, depth + 2, None);
            for clause in catches {
                let kinds = match &clause.kinds {
                    CatchKinds::Any => "any".to_string(),
                    CatchKinds::Types(types) => types
                        .iter()
                        .map(|class| class.source_name())
                        .collect::<Vec<_>>()
                        .join(" | "),
                };
                let _ = writeln!(out, "{child_indent}catch [{kinds}]:");
                dump_region_node(out, arena, clause.body, depth + 2, None);
            }
            if let Some(finally_) = finally_ {
                let _ = writeln!(out, "{child_indent}finally:");
                dump_region_node(out, arena, *finally_, depth + 2, None);
            }
        }
        Region::Dispatch { entry, blocks } => {
            let _ = writeln!(out, "{indent}{prefix}{tag} dispatch entry=b{}", entry.0);
            for (index, region) in blocks.iter().enumerate() {
                let _ = writeln!(out, "{child_indent}state {index}:");
                dump_region_node(out, arena, *region, depth + 2, None);
            }
        }
        Region::Break(label) => {
            let _ = match label {
                Some(label) => writeln!(out, "{indent}{prefix}{tag} break lbl{}", label.0),
                None => writeln!(out, "{indent}{prefix}{tag} break"),
            };
        }
        Region::Continue(label) => {
            let _ = match label {
                Some(label) => writeln!(out, "{indent}{prefix}{tag} continue lbl{}", label.0),
                None => writeln!(out, "{indent}{prefix}{tag} continue"),
            };
        }
        Region::Return(Some(value)) => {
            let _ = writeln!(out, "{indent}{prefix}{tag} return v{}", value.0);
        }
        Region::Return(None) => {
            let _ = writeln!(out, "{indent}{prefix}{tag} return");
        }
        Region::Throw(value) => {
            let _ = writeln!(out, "{indent}{prefix}{tag} throw v{}", value.0);
        }
    }
}

pub(crate) fn dump_body(method: &MethodInfo, body: &Body) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "body {} ({}) -> {} access={}",
        method.name,
        method
            .desc
            .params
            .iter()
            .map(TypeRef::source_name)
            .collect::<Vec<_>>()
            .join(", "),
        method.desc.ret.source_name(),
        access_text(method.flags)
    );
    dump_stmt(&mut out, body, &body.root, 1);
    out
}

fn dump_stmt(out: &mut String, body: &Body, stmt: &Stmt, depth: usize) {
    let indent = "  ".repeat(depth);
    let child_indent = "  ".repeat(depth + 1);
    match stmt {
        Stmt::LocalClass(_) => {}
        Stmt::Seq(children) => {
            let _ = writeln!(out, "{indent}seq");
            for child in children {
                dump_stmt(out, body, child, depth + 1);
            }
        }
        Stmt::VarDecl { local, ty, init } => {
            let _ = writeln!(
                out,
                "{indent}decl x{}.{} : {}",
                local.slot,
                local.version,
                body.types.resolved(*ty).source_name()
            );
            if let Some(expr) = init {
                dump_expr(out, body, expr, depth + 1);
            }
        }
        Stmt::Assign { target, op, value } => {
            let op = op
                .map(|op| format!(" op={}", op.dump_name()))
                .unwrap_or_default();
            match target {
                LValue::Local(local) => {
                    let _ = writeln!(out, "{indent}assign x{}.{}{op}", local.slot, local.version);
                }
                LValue::Field {
                    target,
                    owner,
                    name,
                    desc,
                    is_static,
                } => {
                    let _ = writeln!(
                        out,
                        "{indent}assign field {} {}.{} : {}{op}",
                        if *is_static { "static" } else { "virtual" },
                        owner.source_name(),
                        name,
                        desc.source_name()
                    );
                    if let Some(target) = target {
                        dump_expr(out, body, target, depth + 1);
                    }
                }
                LValue::Array { array, index } => {
                    let _ = writeln!(out, "{indent}assign array{op}");
                    dump_expr(out, body, array, depth + 1);
                    dump_expr(out, body, index, depth + 1);
                }
            }
            dump_expr(out, body, value, depth + 1);
        }
        Stmt::CtorCall { target, args } => {
            let name = match target {
                CtorTarget::Super => "ctor-call super",
                CtorTarget::This => "ctor-call this",
            };
            let _ = writeln!(out, "{indent}{name}");
            for arg in args {
                dump_expr(out, body, arg, depth + 1);
            }
        }
        Stmt::Expr(expr) => {
            let _ = writeln!(out, "{indent}expr");
            dump_expr(out, body, expr, depth + 1);
        }
        Stmt::If { cond, then_, else_ } => {
            let _ = writeln!(out, "{indent}if");
            let _ = writeln!(out, "{child_indent}cond");
            dump_expr(out, body, cond, depth + 2);
            let _ = writeln!(out, "{child_indent}then");
            dump_stmt(out, body, then_, depth + 2);
            if let Some(else_) = else_ {
                let _ = writeln!(out, "{child_indent}else");
                dump_stmt(out, body, else_, depth + 2);
            }
        }
        Stmt::Switch {
            selector,
            cases,
            default,
        } => {
            let _ = writeln!(out, "{indent}switch");
            let _ = writeln!(out, "{child_indent}selector");
            dump_expr(out, body, selector, depth + 2);
            for case in cases {
                if case.is_default {
                    let _ = writeln!(out, "{child_indent}default:");
                }
                if !case.keys.is_empty() {
                    let keys = case
                        .keys
                        .iter()
                        .map(|key| key.source_text())
                        .collect::<Vec<_>>()
                        .join(", ");
                    let _ = writeln!(out, "{child_indent}case {keys}:");
                }
                for stmt in &case.body {
                    dump_stmt(out, body, stmt, depth + 2);
                }
            }
            if let Some(default) = default {
                let _ = writeln!(out, "{child_indent}default:");
                dump_stmt(out, body, default, depth + 2);
            }
        }
        Stmt::While {
            cond,
            body: loop_body,
        } => {
            let _ = writeln!(out, "{indent}while");
            let _ = writeln!(out, "{child_indent}cond");
            dump_expr(out, body, cond, depth + 2);
            let _ = writeln!(out, "{child_indent}body");
            dump_stmt(out, body, loop_body, depth + 2);
        }
        Stmt::DoWhile {
            body: loop_body,
            cond,
        } => {
            let _ = writeln!(out, "{indent}do-while");
            let _ = writeln!(out, "{child_indent}body");
            dump_stmt(out, body, loop_body, depth + 2);
            let _ = writeln!(out, "{child_indent}cond");
            dump_expr(out, body, cond, depth + 2);
        }
        Stmt::For {
            init,
            cond,
            update,
            body: loop_body,
        } => {
            let _ = writeln!(out, "{indent}for");
            if !init.is_empty() {
                let _ = writeln!(out, "{child_indent}init");
                for stmt in init {
                    dump_stmt(out, body, stmt, depth + 2);
                }
            }
            if let Some(cond) = cond {
                let _ = writeln!(out, "{child_indent}cond");
                dump_expr(out, body, cond, depth + 2);
            }
            if !update.is_empty() {
                let _ = writeln!(out, "{child_indent}step");
                for stmt in update {
                    dump_stmt(out, body, stmt, depth + 2);
                }
            }
            let _ = writeln!(out, "{child_indent}body");
            dump_stmt(out, body, loop_body, depth + 2);
        }
        Stmt::ForEach {
            local,
            ty,
            iterable,
            body: loop_body,
        } => {
            let _ = writeln!(
                out,
                "{indent}foreach x{}.{} : {}",
                local.slot,
                local.version,
                body.types.resolved(*ty).source_name()
            );
            let _ = writeln!(out, "{child_indent}iterable");
            dump_expr(out, body, iterable, depth + 2);
            let _ = writeln!(out, "{child_indent}body");
            dump_stmt(out, body, loop_body, depth + 2);
        }
        Stmt::Labeled {
            label,
            body: labeled,
        } => {
            let _ = writeln!(out, "{indent}labeled lbl{}", label.0);
            dump_stmt(out, body, labeled, depth + 1);
        }
        Stmt::Try {
            resources,
            body: try_body,
            catches,
            finally_,
        } => {
            let _ = writeln!(out, "{indent}try");
            for resource in resources {
                let _ = writeln!(
                    out,
                    "{child_indent}resource x{}.{} : {}",
                    resource.local.slot,
                    resource.local.version,
                    body.types.resolved(resource.ty).source_name()
                );
                dump_expr(out, body, &resource.init, depth + 2);
            }
            let _ = writeln!(out, "{child_indent}body");
            dump_stmt(out, body, try_body, depth + 2);
            for clause in catches {
                let kinds = match &clause.kinds {
                    CatchKinds::Any => "any".to_string(),
                    CatchKinds::Types(types) => types
                        .iter()
                        .map(|class| class.source_name())
                        .collect::<Vec<_>>()
                        .join(" | "),
                };
                let _ = writeln!(
                    out,
                    "{child_indent}catch [{kinds}] (x{}.{}):",
                    clause.param.slot, clause.param.version
                );
                dump_stmt(out, body, &clause.body, depth + 2);
            }
            if let Some(finally_) = finally_ {
                let _ = writeln!(out, "{child_indent}finally:");
                dump_stmt(out, body, finally_, depth + 2);
            }
        }
        Stmt::Break(label) => {
            let _ = match label {
                Some(label) => writeln!(out, "{indent}break lbl{}", label.0),
                None => writeln!(out, "{indent}break"),
            };
        }
        Stmt::Continue(label) => {
            let _ = match label {
                Some(label) => writeln!(out, "{indent}continue lbl{}", label.0),
                None => writeln!(out, "{indent}continue"),
            };
        }
        Stmt::MonitorEnter(expr) => {
            let _ = writeln!(out, "{indent}monitor-enter");
            dump_expr(out, body, expr, depth + 1);
        }
        Stmt::MonitorExit(expr) => {
            let _ = writeln!(out, "{indent}monitor-exit");
            dump_expr(out, body, expr, depth + 1);
        }
        Stmt::Synchronized {
            lock,
            body: sync_body,
        } => {
            let _ = writeln!(out, "{indent}synchronized");
            let _ = writeln!(out, "{child_indent}lock");
            dump_expr(out, body, lock, depth + 2);
            let _ = writeln!(out, "{child_indent}body");
            dump_stmt(out, body, sync_body, depth + 2);
        }
        Stmt::Return(expr) => {
            let _ = writeln!(out, "{indent}return");
            if let Some(expr) = expr {
                dump_expr(out, body, expr, depth + 1);
            }
        }
        Stmt::Throw(expr) => {
            let _ = writeln!(out, "{indent}throw");
            dump_expr(out, body, expr, depth + 1);
        }
        Stmt::Assert { cond, detail } => {
            let _ = writeln!(out, "{indent}assert");
            let _ = writeln!(out, "{child_indent}cond");
            dump_expr(out, body, cond, depth + 2);
            if let Some(detail) = detail {
                let _ = writeln!(out, "{child_indent}detail");
                dump_expr(out, body, detail, depth + 2);
            }
        }
        Stmt::Empty => {
            let _ = writeln!(out, "{indent}empty");
        }
    }
}

fn dump_expr(out: &mut String, body: &Body, expr: &Expr, depth: usize) {
    let indent = "  ".repeat(depth);
    let child_indent = "  ".repeat(depth + 1);
    let ty = body.types.resolved(expr.ty).source_name();
    match &expr.kind {
        ExprKind::NewAnon { .. } | ExprKind::Capture { .. } => {}
        ExprKind::Const(constant) => {
            let _ = writeln!(
                out,
                "{indent}const {}  ty={}  bci={}",
                constant.dump_literal(),
                ty,
                expr.bci
            );
        }
        ExprKind::Local(local) => {
            let _ = writeln!(
                out,
                "{indent}local x{}.{}  ty={}  bci={}",
                local.slot, local.version, ty, expr.bci
            );
        }
        ExprKind::OuterThis { level } => {
            let _ = writeln!(
                out,
                "{indent}outer-this {level}  ty={}  bci={}",
                ty, expr.bci
            );
        }
        ExprKind::FieldGet {
            target,
            owner,
            name,
            desc,
            is_static,
        } => {
            let _ = writeln!(
                out,
                "{indent}fieldget {} {}.{} : {}  ty={}  bci={}",
                if *is_static { "static" } else { "virtual" },
                owner.source_name(),
                name,
                desc.source_name(),
                ty,
                expr.bci
            );
            if let Some(target) = target {
                dump_expr(out, body, target, depth + 1);
            }
        }
        ExprKind::ArrayLoad { array, index } => {
            let _ = writeln!(out, "{indent}arrayload  ty={ty}  bci={}", expr.bci);
            dump_expr(out, body, array, depth + 1);
            dump_expr(out, body, index, depth + 1);
        }
        ExprKind::Invoke {
            kind,
            owner,
            name,
            desc,
            args,
        } => {
            let _ = writeln!(
                out,
                "{indent}invoke {} {}.{}({}) -> {}  ty={}  bci={}",
                kind.dump_name(),
                owner.source_name(),
                name,
                desc.params
                    .iter()
                    .map(TypeRef::source_name)
                    .collect::<Vec<_>>()
                    .join(", "),
                desc.ret.source_name(),
                ty,
                expr.bci
            );
            for arg in args {
                dump_expr(out, body, arg, depth + 1);
            }
        }
        ExprKind::New(class) => {
            let _ = writeln!(
                out,
                "{indent}new {}  ty={}  bci={}",
                class.source_name(),
                ty,
                expr.bci
            );
        }
        ExprKind::NewArray { elem, dims } => {
            let _ = writeln!(
                out,
                "{indent}newarray {}  ty={}  bci={}",
                elem.source_name(),
                ty,
                expr.bci
            );
            for dim in dims {
                dump_expr(out, body, dim, depth + 1);
            }
        }
        ExprKind::ArrayInit { elem, values } => {
            let _ = writeln!(
                out,
                "{indent}arrayinit {}  ty={}  bci={}",
                elem.source_name(),
                ty,
                expr.bci
            );
            for value in values {
                dump_expr(out, body, value, depth + 1);
            }
        }
        ExprKind::Cast { value, to } => {
            let _ = writeln!(
                out,
                "{indent}cast {}  ty={}  bci={}",
                to.source_name(),
                ty,
                expr.bci
            );
            dump_expr(out, body, value, depth + 1);
        }
        ExprKind::BinOp { op, lhs, rhs } => {
            let _ = writeln!(
                out,
                "{indent}binop {}  ty={}  bci={}",
                op.dump_name(),
                ty,
                expr.bci
            );
            dump_expr(out, body, lhs, depth + 1);
            dump_expr(out, body, rhs, depth + 1);
        }
        ExprKind::UnOp { op, value } => {
            let _ = writeln!(
                out,
                "{indent}unop {}  ty={}  bci={}",
                unop_name(*op),
                ty,
                expr.bci
            );
            dump_expr(out, body, value, depth + 1);
        }
        ExprKind::InstanceOf { value, ty: target } => {
            let _ = writeln!(
                out,
                "{indent}instanceof {}  ty={}  bci={}",
                target.source_name(),
                ty,
                expr.bci
            );
            dump_expr(out, body, value, depth + 1);
        }
        ExprKind::Length(value) => {
            let _ = writeln!(out, "{indent}length  ty={ty}  bci={}", expr.bci);
            dump_expr(out, body, value, depth + 1);
        }
        ExprKind::Ternary { cond, then_, else_ } => {
            let _ = writeln!(out, "{indent}ternary  ty={ty}  bci={}", expr.bci);
            dump_expr(out, body, cond, depth + 1);
            dump_expr(out, body, then_, depth + 1);
            dump_expr(out, body, else_, depth + 1);
        }
        ExprKind::Lambda {
            params,
            body: nested,
            captures,
            anon,
        } => {
            let params = params
                .iter()
                .map(|local| format!("x{}.{}", local.slot, local.version))
                .collect::<Vec<_>>()
                .join(",");
            // ADR 0008 §6 tier 2; tier 1 golden dumps stay byte-identical.
            let fallback = if anon.is_some() {
                " fallback=anonymous"
            } else {
                ""
            };
            let _ = writeln!(
                out,
                "{indent}lambda params=[{params}]{fallback}  ty={ty}  bci={}",
                expr.bci
            );
            for capture in captures {
                let _ = writeln!(out, "{child_indent}capture");
                dump_expr(out, body, capture, depth + 2);
            }
            let _ = writeln!(out, "{child_indent}body");
            dump_stmt(out, nested, &nested.root, depth + 2);
        }
        ExprKind::MethodRef {
            form,
            owner,
            name,
            desc,
            receiver,
        } => {
            let _ = writeln!(
                out,
                "{indent}methodref {} {}.{}({}) -> {}  ty={}  bci={}",
                method_ref_form(*form),
                owner.source_name(),
                name,
                desc.params
                    .iter()
                    .map(TypeRef::source_name)
                    .collect::<Vec<_>>()
                    .join(", "),
                desc.ret.source_name(),
                ty,
                expr.bci
            );
            if let Some(receiver) = receiver {
                dump_expr(out, body, receiver, depth + 1);
            }
        }
    }
}

fn method_ref_form(form: MethodRefForm) -> &'static str {
    form.dump_name()
}

fn access_text(flags: AccessFlags) -> String {
    let mut parts = Vec::new();
    for (flag, name) in [
        (AccessFlags::PUBLIC, "public"),
        (AccessFlags::PRIVATE, "private"),
        (AccessFlags::PROTECTED, "protected"),
        (AccessFlags::STATIC, "static"),
        (AccessFlags::FINAL, "final"),
        (AccessFlags::SYNCHRONIZED, "synchronized"),
        (AccessFlags::BRIDGE, "bridge"),
        (AccessFlags::VARARGS, "varargs"),
        (AccessFlags::NATIVE, "native"),
        (AccessFlags::ABSTRACT, "abstract"),
        (AccessFlags::STRICT, "strict"),
        (AccessFlags::SYNTHETIC, "synthetic"),
    ] {
        if flags.contains(flag) {
            parts.push(name);
        }
    }
    if parts.is_empty() {
        "-".to_string()
    } else {
        parts.join(" ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::cfg::{Block, Cfg};
    use crate::ir::region::{CatchClause, Region};
    use crate::ir::table::VarTable;
    use crate::ir::value::{EffectMask, Value, ValueId};
    use crate::model::{Constant, MethodDescriptor};
    use smallvec::SmallVec;
    use std::sync::Arc;

    fn method() -> MethodInfo {
        MethodInfo {
            flags: AccessFlags::STATIC,
            name: Arc::from("m"),
            desc: MethodDescriptor::parse("(I)I").expect("test descriptor"),
            signature: None,
            exceptions: Vec::new(),
            code: None,
        }
    }

    fn block(id: u32, term: Term, succ: &[u32]) -> Block {
        let mut successors = SmallVec::new();
        successors.extend(succ.iter().copied().map(BlockId));
        Block {
            id: BlockId(id),
            start_pc: id,
            end_pc: id + 1,
            instrs: 0..0,
            trampoline: false,
            stack_in: Vec::new(),
            term,
            succ: successors,
            pred: SmallVec::new(),
        }
    }

    #[test]
    fn cfg_terms_use_the_contract_spelling() {
        let cfg = Cfg::new(
            vec![
                block(0, Term::Goto(BlockId(1)), &[1]),
                block(
                    1,
                    Term::Branch {
                        cond: ValueId(4),
                        if_true: BlockId(3),
                        if_false: BlockId(2),
                    },
                    &[3, 2],
                ),
                block(2, Term::Goto(BlockId(3)), &[3]),
                block(3, Term::Return(None), &[]),
            ],
            Vec::new(),
            BlockId(0),
            BlockId(3),
        );
        let text = dump_cfg(&method(), &cfg);
        assert!(
            text.contains("    branch v4  if_true=b3 if_false=b2\n"),
            "{text}"
        );
        assert!(text.contains("succs=[b2,b3]"), "{text}");
        assert!(text.ends_with('\n') && !text.ends_with("\n\n"), "{text}");
    }

    #[test]
    fn cfg_switch_cases_are_key_sorted() {
        let cfg = Cfg::new(
            vec![
                block(0, Term::Goto(BlockId(1)), &[1]),
                block(
                    1,
                    Term::Switch {
                        key: ValueId(5),
                        cases: vec![(1, BlockId(3)), (0, BlockId(2))],
                        default: BlockId(4),
                    },
                    &[2, 3, 4],
                ),
                block(2, Term::Return(None), &[]),
                block(3, Term::Return(None), &[]),
                block(4, Term::Return(None), &[]),
            ],
            Vec::new(),
            BlockId(0),
            BlockId(4),
        );
        let text = dump_cfg(&method(), &cfg);
        assert!(
            text.contains("switch v5  cases=[0->b2, 1->b3] default=b4"),
            "{text}"
        );
    }

    #[test]
    fn region_nodes_carry_ids_and_if_prefixes() {
        let mut arena = RegionArena::default();
        let b1 = arena.push(Region::Block(BlockId(1)));
        let seq = arena.push(Region::Seq(vec![b1]));
        let then_ = arena.push(Region::Block(BlockId(2)));
        let if_ = arena.push(Region::If {
            branch: BlockId(1),
            then_,
            else_: None,
            follow: Some(BlockId(3)),
        });
        let _root = arena.push(Region::Seq(vec![seq, if_]));
        let text = dump_region(&method(), &arena);
        assert!(text.contains("  r4 seq\n"), "{text}");
        assert!(text.contains("    r1 seq\n"), "{text}");
        assert!(text.contains("      r0 block b1\n"), "{text}");
        assert!(
            text.contains("    r3 if branch=b1 follow=b3\n      then r2 block b2\n"),
            "{text}"
        );
    }

    #[test]
    fn region_try_keeps_the_body_and_catch_prefixes() {
        let mut arena = RegionArena::default();
        let body = arena.push(Region::Block(BlockId(1)));
        let handler = arena.push(Region::Block(BlockId(2)));
        let try_ = arena.push(Region::Try {
            body,
            catches: vec![CatchClause {
                kinds: CatchKinds::Any,
                body: handler,
            }],
            finally_: None,
        });
        let _root = arena.push(Region::Seq(vec![try_]));
        let text = dump_region(&method(), &arena);
        assert!(text.contains("    r2 try entry=b1\n"), "{text}");
        assert!(text.contains("      body\n        r0 block b1\n"), "{text}");
        assert!(
            text.contains("      catch [any]:\n        r1 block b2\n"),
            "{text}"
        );
    }

    #[test]
    fn values_types_block_is_after_the_header() {
        let mut types = TypeTable::default();
        let unresolved = types.add(TypeRef::object(), TypeRef::object());
        let mut arena = ValueArena::default();
        arena.push(Value {
            op: ValueOp::Const(Constant::Null),
            args: SmallVec::new(),
            ty: unresolved,
            bci: 0,
            def_block: BlockId(1),
            effects: EffectMask::PURE,
        });
        let text = dump_values(&method(), &arena, &types);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.get(1).copied(), Some("  types"), "{text}");
        assert_eq!(
            lines.get(2).copied(),
            Some("    t0 ?  lower=java.lang.Object  upper=java.lang.Object"),
            "{text}"
        );
        assert!(
            lines.get(3).is_some_and(|line| line.starts_with("  v0  ")),
            "{text}"
        );
    }

    #[test]
    fn body_if_switch_and_synchronized_have_named_children() {
        let mut types = TypeTable::default();
        let int = types.add_resolved(TypeRef::int());
        let one = Expr {
            kind: ExprKind::Const(Constant::Int(1)),
            ty: int,
            bci: 0,
        };
        let two = Expr {
            kind: ExprKind::Const(Constant::Int(2)),
            ty: int,
            bci: 1,
        };
        let body = Body {
            root: Stmt::Seq(vec![
                Stmt::If {
                    cond: one.clone(),
                    then_: Box::new(Stmt::Empty),
                    else_: Some(Box::new(Stmt::Empty)),
                },
                Stmt::Synchronized {
                    lock: two,
                    body: Box::new(Stmt::Empty),
                },
                Stmt::Switch {
                    selector: one,
                    cases: vec![crate::ir::body::SwitchCase {
                        keys: vec![crate::ir::body::SwitchKey::Int(0)],
                        body: vec![Stmt::Empty],
                        falls_through: false,
                        is_default: false,
                    }],
                    default: None,
                },
            ]),
            types,
            vars: VarTable::default(),
        };
        let text = dump_body(&method(), &body);
        for expected in [
            "    if\n      cond\n        const 1  ty=int  bci=0\n      then\n        empty\n      else\n        empty\n",
            "    synchronized\n      lock\n        const 2  ty=int  bci=1\n      body\n        empty\n",
            "    switch\n      selector\n        const 1  ty=int  bci=0\n      case 0:\n        empty\n",
        ] {
            assert!(text.contains(expected), "missing {expected:?} in:\n{text}");
        }
    }

    /// The v0.2 input/pool codes are part of the diagnostic contract: stable
    /// spelling, severity, and the exit code each one contributes (spec §7.5).
    #[test]
    fn v02_input_and_pool_codes_follow_the_contract_table() {
        let table: &[(DiagCode, &str, bool, u8)] = &[
            (DiagCode::MisplacedClass, "MisplacedClass", false, 0),
            (DiagCode::DuplicateClass, "DuplicateClass", true, 0),
            (
                DiagCode::UnsupportedMultiRelease,
                "UnsupportedMultiRelease",
                false,
                0,
            ),
            (DiagCode::UnsupportedEntry, "UnsupportedEntry", false, 0),
            (DiagCode::UnsupportedVersion, "UnsupportedVersion", true, 6),
            (DiagCode::EntryUnreadable, "EntryUnreadable", true, 6),
            (
                DiagCode::ExternalClassInvalid,
                "ExternalClassInvalid",
                false,
                0,
            ),
            (
                DiagCode::ExternalClassTooLarge,
                "ExternalClassTooLarge",
                false,
                0,
            ),
            (DiagCode::PoolLoadExceeded, "PoolLoadExceeded", false, 0),
            (
                DiagCode::PoolCodeFetchExceeded,
                "PoolCodeFetchExceeded",
                false,
                0,
            ),
            (DiagCode::HierarchyTruncated, "HierarchyTruncated", false, 0),
            (DiagCode::HierarchyCycle, "HierarchyCycle", false, 0),
        ];
        for (code, name, is_error, exit) in table {
            assert_eq!(code.as_str(), *name);
            assert_eq!(code.is_error(), *is_error, "{name} severity");
            assert_eq!(code.exit_code(), *exit, "{name} exit code");
        }
    }

    /// v0.3 adds exactly one code (spec §7.5, ADR 0029): a degraded static
    /// initializer drop is a warning, contributes nothing to the exit code and
    /// belongs to `prepare`, `inits` or `emit` depending on who dropped it.
    #[test]
    fn static_init_dropped_is_warn_degraded_and_names_three_stages() {
        let code = DiagCode::StaticInitDropped;
        assert_eq!(code.as_str(), "StaticInitDropped");
        assert!(!code.is_error(), "a degraded code is never an error");
        assert!(code.is_degraded(), "it enters CandidateReport.degraded");
        assert_eq!(code.exit_code(), 0, "it contributes no exit code");
        assert_eq!(Stage::Prepare.as_str(), "prepare");
        assert_eq!(Stage::Inits.as_str(), "inits");
        assert_eq!(Stage::Emit.as_str(), "emit");
    }

    /// `Stage` ordering is part of the contract: `Input` first, `Pool` right
    /// before `Pass` (spec §4.1, CONTRACT §7).
    #[test]
    fn stage_order_matches_the_v02_contract() {
        let order = [
            Stage::Input,
            Stage::Classfile,
            Stage::Model,
            Stage::Lift,
            Stage::Nest,
            Stage::Structure,
            Stage::Lambda,
            Stage::Convert,
            Stage::Types,
            Stage::Pool,
            Stage::Pass,
            Stage::Prepare,
            Stage::Inits,
            Stage::Emit,
        ];
        for pair in order.windows(2) {
            assert!(
                pair[0] < pair[1],
                "{:?} must sort before {:?}",
                pair[0],
                pair[1]
            );
        }
        assert_eq!(Stage::Input.as_str(), "input");
        assert_eq!(Stage::Pool.as_str(), "pool");
    }

    /// Pool budgets are output-unit scoped counts with the ADR 0016 defaults.
    #[test]
    fn budget_defaults_carry_the_output_unit_pool_limits() {
        let budget = Budget::default();
        assert_eq!(budget.max_external_class_loads, 2048);
        assert_eq!(budget.max_sibling_code_fetches, 256);
        assert_eq!(budget.max_external_class_bytes, 16 * 1024 * 1024);
        assert_eq!(budget.max_hierarchy_nodes, 256);
        assert_eq!(budget.meta_cache_capacity, 4096);
        assert_eq!(budget.code_cache_capacity, 8);
    }

    #[test]
    fn pool_cursor_starts_from_the_budget_and_caches_unavailable_per_unit() {
        let budget = Budget {
            max_external_class_loads: 2,
            max_sibling_code_fetches: 1,
            ..Budget::default()
        };
        let mut cursor = PoolCursor::new(&budget);
        assert_eq!(cursor.external_loads_left(), 2);
        assert_eq!(cursor.sibling_code_fetches_left(), 1);
        assert!(cursor.take_external_load());
        assert!(cursor.take_external_load());
        assert!(!cursor.take_external_load(), "budget must run out");
        cursor.refund_external_load();
        assert_eq!(cursor.external_loads_left(), 1);
        assert!(cursor.take_code_fetch());
        assert!(!cursor.take_code_fetch());

        let name = ClassRef::new("demo/Missing");
        assert_eq!(cursor.cached_unavailable(&name), None);
        cursor.mark_unavailable(&name, BudgetKind::ExternalLoads);
        assert_eq!(
            cursor.cached_unavailable(&name),
            Some(BudgetKind::ExternalLoads)
        );
    }
}
