//! Budgets, diagnostic codes and deterministic dump views.

use std::fmt::Write as _;

pub use crate::ir::cfg::BlockId;

use crate::ir::body::{Body, Expr, ExprKind, LValue, Stmt};
use crate::ir::cfg::{Cfg, Term};
use crate::ir::region::{CatchKinds, Region, RegionArena};
use crate::ir::table::{TypeTable, TypeVarId};
use crate::ir::value::MethodRefForm;
use crate::ir::value::{CtorTarget, ValueArena, ValueOp};
use crate::model::{AccessFlags, BootstrapArg, BootstrapRef, MethodInfo, TypeRef, UnOpKind};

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
            | DiagCode::EmitFailed => 4,
            DiagCode::CtorUnrepresentable => 5,
            _ => 0,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Stage {
    Classfile,
    Model,
    Lift,
    Nest,
    Structure,
    Lambda,
    Convert,
    Types,
    Pass,
    Inits,
    Emit,
}

impl Stage {
    pub fn as_str(self) -> &'static str {
        match self {
            Stage::Classfile => "classfile",
            Stage::Model => "model",
            Stage::Lift => "lift",
            Stage::Nest => "nest",
            Stage::Structure => "structure",
            Stage::Lambda => "lambda",
            Stage::Convert => "convert",
            Stage::Types => "types",
            Stage::Pass => "pass",
            Stage::Inits => "inits",
            Stage::Emit => "emit",
        }
    }
}

#[derive(Clone, Debug)]
pub struct DiagError {
    pub stage: Stage,
    pub code: DiagCode,
    pub block: Option<BlockId>,
    pub bci: Option<u32>,
    pub message: String,
    /// Method-table index for CLI rendering; not part of the public contract
    /// fields but keeps the stable diagnostic line unambiguous across methods.
    pub(crate) method: Option<usize>,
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
        }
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
    for block in &cfg.blocks {
        let stack: Vec<String> = block
            .stack_in
            .iter()
            .map(|value| format!("v{}", value.0))
            .collect();
        let preds = block
            .pred
            .iter()
            .map(|id| format!("b{}", id.0))
            .collect::<Vec<_>>()
            .join(",");
        let succs = block
            .succ
            .iter()
            .map(|id| format!("b{}", id.0))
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
        } => format!("branch v{} -> b{} else b{}", cond.0, if_true.0, if_false.0),
        Term::Switch {
            key,
            cases,
            default,
        } => {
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
    let mut unresolved: Vec<u32> = Vec::new();
    for (id, value) in arena.values.iter().enumerate() {
        let ty = match types.get(value.ty) {
            Some(var) => match &var.resolved {
                Some(resolved) if !resolved.is_unknown() => resolved.source_name(),
                _ => {
                    if !unresolved.contains(&value.ty.0) {
                        unresolved.push(value.ty.0);
                    }
                    format!("?t{}", value.ty.0)
                }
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
    if !unresolved.is_empty() {
        unresolved.sort_unstable();
        out.push_str("  types\n");
        for id in unresolved {
            if let Some(var) = types.get(TypeVarId(id)) {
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
        BootstrapArg::String(value) => format!("\"{value}\""),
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
    if let Some(root) = arena.regions.last() {
        dump_region_node(&mut out, arena, root, 1);
    }
    out
}

fn dump_region_node(out: &mut String, arena: &RegionArena, region: &Region, depth: usize) {
    let indent = "  ".repeat(depth);
    match region {
        Region::Block(block) => {
            let _ = writeln!(out, "{indent}block b{}", block.0);
        }
        Region::Seq(children) => {
            let _ = writeln!(out, "{indent}seq");
            for child in children {
                if let Some(region) = arena.get(*child) {
                    dump_region_node(out, arena, region, depth + 1);
                }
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
            let _ = writeln!(out, "{indent}if b{} follow={}", branch.0, follow);
            let _ = writeln!(out, "{indent} then");
            if let Some(region) = arena.get(*then_) {
                dump_region_node(out, arena, region, depth + 1);
            }
            if let Some(else_) = else_ {
                let _ = writeln!(out, "{indent} else");
                if let Some(region) = arena.get(*else_) {
                    dump_region_node(out, arena, region, depth + 1);
                }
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
            let _ = writeln!(out, "{indent}switch header=b{} follow={}", header.0, follow);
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
                    let _ = writeln!(out, "{indent} default:");
                }
                if !keys.is_empty() {
                    let keys = keys
                        .iter()
                        .map(|key| key.to_string())
                        .collect::<Vec<_>>()
                        .join(", ");
                    let _ = writeln!(out, "{indent} case {keys}:");
                }
                if let Some(region) = arena.get(region) {
                    dump_region_node(out, arena, region, depth + 1);
                }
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
                "{indent}loop kind={} header=b{} follow={}",
                kind, header.0, follow
            );
            if let Some(region) = arena.get(*body) {
                dump_region_node(out, arena, region, depth + 1);
            }
        }
        Region::Labeled { label, body } => {
            let _ = writeln!(out, "{indent}labeled label=lbl{}", label.0);
            if let Some(region) = arena.get(*body) {
                dump_region_node(out, arena, region, depth + 1);
            }
        }
        Region::Try {
            body,
            catches,
            finally_,
        } => {
            let declared = arena.entry(*body).map(|block| format!("b{}", block.0));
            let _ = match declared {
                Some(entry) => writeln!(out, "{indent}try entry={entry}"),
                None => writeln!(out, "{indent}try entry=-"),
            };
            let _ = writeln!(out, "{indent} body");
            if let Some(region) = arena.get(*body) {
                dump_region_node(out, arena, region, depth + 1);
            }
            for clause in catches {
                let kinds = match &clause.kinds {
                    CatchKinds::Any => "any".to_string(),
                    CatchKinds::Types(types) => types
                        .iter()
                        .map(|class| class.source_name())
                        .collect::<Vec<_>>()
                        .join(" | "),
                };
                let _ = writeln!(out, "{indent} catch [{kinds}]:");
                if let Some(region) = arena.get(clause.body) {
                    dump_region_node(out, arena, region, depth + 1);
                }
            }
            if let Some(finally_) = finally_ {
                let _ = writeln!(out, "{indent} finally:");
                if let Some(region) = arena.get(*finally_) {
                    dump_region_node(out, arena, region, depth + 1);
                }
            }
        }
        Region::Dispatch { entry, blocks } => {
            let _ = writeln!(out, "{indent}dispatch entry=b{}", entry.0);
            for (index, region) in blocks.iter().enumerate() {
                let _ = writeln!(out, "{indent} state {index}:");
                if let Some(region) = arena.get(*region) {
                    dump_region_node(out, arena, region, depth + 1);
                }
            }
        }
        Region::Break(label) => {
            let _ = match label {
                Some(label) => writeln!(out, "{indent}break lbl{}", label.0),
                None => writeln!(out, "{indent}break"),
            };
        }
        Region::Continue(label) => {
            let _ = match label {
                Some(label) => writeln!(out, "{indent}continue lbl{}", label.0),
                None => writeln!(out, "{indent}continue"),
            };
        }
        Region::Return(Some(value)) => {
            let _ = writeln!(out, "{indent}return v{}", value.0);
        }
        Region::Return(None) => {
            let _ = writeln!(out, "{indent}return");
        }
        Region::Throw(value) => {
            let _ = writeln!(out, "{indent}throw v{}", value.0);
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
    match stmt {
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
            dump_expr(out, body, cond, depth + 1);
            let _ = writeln!(out, "{indent}then");
            dump_stmt(out, body, then_, depth + 1);
            if let Some(else_) = else_ {
                let _ = writeln!(out, "{indent}else");
                dump_stmt(out, body, else_, depth + 1);
            }
        }
        Stmt::Switch {
            selector,
            cases,
            default,
        } => {
            let _ = writeln!(out, "{indent}switch");
            dump_expr(out, body, selector, depth + 1);
            for case in cases {
                if case.is_default {
                    let _ = writeln!(out, "{indent}default:");
                }
                if !case.keys.is_empty() {
                    let keys = case
                        .keys
                        .iter()
                        .map(|key| key.to_string())
                        .collect::<Vec<_>>()
                        .join(", ");
                    let _ = writeln!(out, "{indent}case {keys}:");
                }
                for stmt in &case.body {
                    dump_stmt(out, body, stmt, depth + 1);
                }
            }
            if let Some(default) = default {
                let _ = writeln!(out, "{indent}default:");
                dump_stmt(out, body, default, depth + 1);
            }
        }
        Stmt::While {
            cond,
            body: loop_body,
        } => {
            let _ = writeln!(out, "{indent}while");
            let _ = writeln!(out, "{indent}cond");
            dump_expr(out, body, cond, depth + 1);
            let _ = writeln!(out, "{indent}body");
            dump_stmt(out, body, loop_body, depth + 1);
        }
        Stmt::DoWhile {
            body: loop_body,
            cond,
        } => {
            let _ = writeln!(out, "{indent}do-while");
            let _ = writeln!(out, "{indent}body");
            dump_stmt(out, body, loop_body, depth + 1);
            let _ = writeln!(out, "{indent}cond");
            dump_expr(out, body, cond, depth + 1);
        }
        Stmt::For {
            init,
            cond,
            update,
            body: loop_body,
        } => {
            let _ = writeln!(out, "{indent}for");
            if !init.is_empty() {
                let _ = writeln!(out, "{indent}init");
                for stmt in init {
                    dump_stmt(out, body, stmt, depth + 1);
                }
            }
            if let Some(cond) = cond {
                let _ = writeln!(out, "{indent}cond");
                dump_expr(out, body, cond, depth + 1);
            }
            if !update.is_empty() {
                let _ = writeln!(out, "{indent}step");
                for stmt in update {
                    dump_stmt(out, body, stmt, depth + 1);
                }
            }
            let _ = writeln!(out, "{indent}body");
            dump_stmt(out, body, loop_body, depth + 1);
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
            let _ = writeln!(out, "{indent}iterable");
            dump_expr(out, body, iterable, depth + 1);
            let _ = writeln!(out, "{indent}body");
            dump_stmt(out, body, loop_body, depth + 1);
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
                    "{indent} resource x{}.{} : {}",
                    resource.local.slot,
                    resource.local.version,
                    body.types.resolved(resource.ty).source_name()
                );
                dump_expr(out, body, &resource.init, depth + 1);
            }
            let _ = writeln!(out, "{indent} body");
            dump_stmt(out, body, try_body, depth + 1);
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
                    "{indent} catch [{kinds}] (x{}.{}):",
                    clause.param.slot, clause.param.version
                );
                dump_stmt(out, body, &clause.body, depth + 1);
            }
            if let Some(finally_) = finally_ {
                let _ = writeln!(out, "{indent} finally:");
                dump_stmt(out, body, finally_, depth + 1);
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
            dump_expr(out, body, lock, depth + 1);
            dump_stmt(out, body, sync_body, depth + 1);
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
        Stmt::Empty => {
            let _ = writeln!(out, "{indent}empty");
        }
    }
}

fn dump_expr(out: &mut String, body: &Body, expr: &Expr, depth: usize) {
    let indent = "  ".repeat(depth);
    let ty = body.types.resolved(expr.ty).source_name();
    match &expr.kind {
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
        } => {
            let params = params
                .iter()
                .map(|local| format!("x{}.{}", local.slot, local.version))
                .collect::<Vec<_>>()
                .join(",");
            let _ = writeln!(
                out,
                "{indent}lambda params=[{params}]  ty={ty}  bci={}",
                expr.bci
            );
            for capture in captures {
                let _ = writeln!(out, "{indent}capture");
                dump_expr(out, body, capture, depth + 1);
            }
            let _ = writeln!(out, "{indent}body");
            dump_stmt(out, nested, &nested.root, depth + 1);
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
