//! CFG -> Region. This module builds `If`, `Switch`, natural loops
//! (`While`/`DoWhile`/`Infinite`), structured escapes E (labeled
//! `break`/`continue`) and the `Try` boundary of a handler group. When a shape
//! cannot close, bounded copy D retries first; if that fails, a whole-method
//! dispatcher S is the last compilable fallback (handler methods reject it).

use std::collections::{BTreeMap, BTreeSet};

use crate::analysis::{self, NaturalLoop};
use crate::diag::{
    Budget, BudgetCursor, DiagCode, DiagError, FallbackLevel, Stage, StructureStats,
};
use crate::ir::cfg::{BlockId, Cfg, Term};
use crate::ir::region::{CatchClause, CatchKinds, LoopKind};
use crate::ir::value::{ValueArena, ValueId};
use crate::ir::{LabelId, Region, RegionArena, RegionId};
use crate::model::ClassRef;

#[derive(Clone, Debug)]
pub(crate) struct StructureOutput {
    pub arena: RegionArena,
    pub stats: StructureStats,
    /// The graph after any bounded-copy (D) rounds.
    pub cfg: Cfg,
    pub values: ValueArena,
    /// Warnings produced by a fallback (budget, copy rejection).
    pub diags: Vec<DiagError>,
}

/// Structure failure plus the fallback warnings that explain it. A method-level
/// placeholder keeps the reason code alongside the consequence code
/// (`StructDispatchUnsound`), as ADR 0005 requires.
#[derive(Clone, Debug)]
pub(crate) struct StructureFailure {
    pub error: DiagError,
    pub diags: Vec<DiagError>,
    pub stats: StructureStats,
}

impl StructureFailure {
    fn new(error: DiagError) -> Self {
        Self {
            error,
            diags: Vec::new(),
            stats: StructureStats::default(),
        }
    }
}

/// Test/helper entry point: no fallback budgets beyond the defaults.
#[allow(dead_code)]
pub(crate) fn structure(cfg: &Cfg) -> Result<StructureOutput, DiagError> {
    structure_with(cfg, &ValueArena::default(), &Budget::default(), &[])
        .map_err(|failure| failure.error)
}

/// Structure with the full E/D/S ladder:
///
/// 1. outside-in structuring (E is part of it);
/// 2. on failure, bounded copy rounds (`analysis::split`) up to
///    `max_split_rounds` / `max_copy_blocks`;
/// 3. whole-method dispatcher, guarded by `handlers.is_empty()`;
/// 4. otherwise the caller emits a placeholder with `StructDispatchUnsound`.
pub(crate) fn structure_with(
    cfg: &Cfg,
    values: &ValueArena,
    budget: &Budget,
    extra_uses: &[ValueId],
) -> Result<StructureOutput, Box<StructureFailure>> {
    if cfg.blocks.len() > budget.max_blocks_per_method {
        return Err(Box::new(StructureFailure::new(DiagError::new(
            Stage::Structure,
            DiagCode::MethodTooLarge,
            format!(
                "{} blocks exceeds max_blocks_per_method {}",
                cfg.blocks.len(),
                budget.max_blocks_per_method
            ),
        ))));
    }

    // Budget n is frozen at the method entry: D clones only consume work,
    // they never raise the visit/work ceiling.
    let entry_blocks = cfg.blocks.len();
    let mut working_cfg = cfg.clone();
    let mut working_values = values.clone();
    let mut reasons: BTreeMap<DiagCode, u32> = BTreeMap::new();
    let mut copied_blocks = 0u32;
    let mut split_work = 0usize;
    let mut cloned_pcs: BTreeSet<u32> = BTreeSet::new();
    let rejected_pcs: BTreeSet<u32> = BTreeSet::new();
    let mut rounds = 0u32;

    loop {
        match structure_once(&working_cfg, budget, entry_blocks, split_work) {
            Ok(mut once) => {
                let level = if copied_blocks > 0 {
                    FallbackLevel::Duplication
                } else {
                    FallbackLevel::None
                };
                once.stats.copied_blocks = copied_blocks;
                once.stats.fallback_level = level;
                once.stats.reasons = sorted_reasons(&reasons);
                return Ok(StructureOutput {
                    arena: once.arena,
                    stats: once.stats,
                    cfg: working_cfg,
                    values: working_values,
                    diags: reason_diags(&reasons),
                });
            }
            Err(error) => {
                if error.code == DiagCode::TryOverlap {
                    return Err(Box::new(StructureFailure {
                        error,
                        diags: reason_diags(&reasons),
                        stats: StructureStats::default(),
                    }));
                }
                if is_budget_code(error.code) {
                    add_reason(&mut reasons, error.code);
                    break;
                }
                if rounds >= budget.max_split_rounds
                    || copied_blocks as usize >= budget.max_copy_blocks
                {
                    add_reason(&mut reasons, DiagCode::CopyBudgetExceeded);
                    break;
                }
                match split_round(
                    &working_cfg,
                    &working_values,
                    budget,
                    extra_uses,
                    &cloned_pcs,
                    &rejected_pcs,
                    copied_blocks,
                    entry_blocks,
                    split_work,
                ) {
                    SplitRound::Applied { outcome, start_pc } => {
                        working_cfg = outcome.cfg;
                        working_values = outcome.values;
                        cloned_pcs.insert(start_pc);
                        copied_blocks = copied_blocks.saturating_add(1);
                        split_work = split_work.saturating_add(2);
                        rounds = rounds.saturating_add(1);
                    }
                    SplitRound::Rejected => {
                        add_reason(&mut reasons, DiagCode::CopyRejected);
                        break;
                    }
                    SplitRound::Budget => {
                        add_reason(&mut reasons, DiagCode::CopyBudgetExceeded);
                        break;
                    }
                }
            }
        }
    }

    if !working_cfg.handlers.is_empty() {
        let mut failure = StructureFailure::new(DiagError::new(
            Stage::Structure,
            DiagCode::StructDispatchUnsound,
            "method needs a whole-method dispatcher but has exception handlers",
        ));
        failure.diags = reason_diags(&reasons);
        failure.stats.copied_blocks = copied_blocks;
        failure.stats.fallback_level = FallbackLevel::Dispatcher;
        failure.stats.reasons = sorted_reasons(&reasons);
        return Err(Box::new(failure));
    }

    match build_dispatcher(&working_cfg) {
        Ok(arena) => {
            let sorted = sorted_reasons(&reasons);
            Ok(StructureOutput {
                stats: StructureStats {
                    blocks: working_cfg.blocks.len().saturating_sub(2) as u32,
                    regions: arena.regions.len() as u32,
                    labels: arena.labels.next,
                    escape_edges: 0,
                    copied_blocks,
                    dispatchers: 1,
                    fallback_level: FallbackLevel::Dispatcher,
                    reasons: sorted,
                },
                arena,
                cfg: working_cfg,
                values: working_values,
                diags: reason_diags(&reasons),
            })
        }
        Err(error) => Err(Box::new(StructureFailure {
            error,
            diags: reason_diags(&reasons),
            stats: StructureStats {
                copied_blocks,
                fallback_level: FallbackLevel::Dispatcher,
                reasons: sorted_reasons(&reasons),
                ..StructureStats::default()
            },
        })),
    }
}

fn structure_once(
    cfg: &Cfg,
    budget: &Budget,
    entry_blocks: usize,
    charged_work: usize,
) -> Result<StructureOutput, DiagError> {
    let first = match cfg.block(cfg.entry).map(|block| &block.term) {
        Some(Term::Goto(target)) => *target,
        _ => {
            return Err(DiagError::new(
                Stage::Structure,
                DiagCode::UnsupportedBytecode,
                "entry block does not jump to the method body",
            ))
        }
    };
    let dominators = analysis::idom(cfg);
    let mut natural = analysis::natural_loops(cfg);
    for loop_info in &mut natural {
        extend_loop_exits(cfg, &dominators, loop_info);
    }
    let mut by_header = BTreeMap::new();
    for (index, natural) in natural.iter().enumerate() {
        by_header.insert(natural.header, index);
    }
    let mut root_scope = analysis::reachable(cfg, first);
    root_scope.remove(&cfg.exit);
    let postdom = analysis::ipdom(cfg);
    let groups = handler_groups(cfg, &root_scope, first)?;
    let mut groups_by_pc: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
    for (index, group) in groups.iter().enumerate() {
        groups_by_pc
            .entry(group.min_start_pc)
            .or_default()
            .push(index);
    }
    let group_count = groups.len();
    let mut cursor = budget.cursor(entry_blocks);
    cursor.work_left = cursor.work_left.saturating_sub(charged_work);
    let mut structurer = Structurer {
        cfg,
        postdom: &postdom,
        loops: &natural,
        loop_by_header: by_header,
        arena: RegionArena::default(),
        owned: vec![false; cfg.blocks.len()],
        enclosing: Vec::new(),
        labels: BTreeMap::new(),
        next_key: 1,
        escape_edges: 0,
        groups,
        groups_by_pc,
        group_built: vec![false; group_count],
        max_depth: budget.max_struct_depth,
        depth: 0,
        cursor,
    };
    let ctx = Ctx::root(root_scope);
    structurer.region(first, &ctx)?;
    let stats = StructureStats {
        blocks: cfg.blocks.len().saturating_sub(2) as u32,
        regions: structurer.arena.regions.len() as u32,
        labels: structurer.arena.labels.next,
        escape_edges: structurer.escape_edges,
        copied_blocks: 0,
        dispatchers: 0,
        fallback_level: FallbackLevel::None,
        reasons: Vec::new(),
    };
    Ok(StructureOutput {
        arena: structurer.arena,
        stats,
        cfg: cfg.clone(),
        values: ValueArena::default(),
        diags: Vec::new(),
    })
}

enum SplitRound {
    Applied {
        outcome: analysis::SplitOutcome,
        start_pc: u32,
    },
    Rejected,
    Budget,
}

/// One D round: collect deterministic candidates from the current graph, try
/// each split on a copy once, and keep the first that lets `structure_once`
/// close. If none close, keep the first legal split so the next round can
/// combine copies. The same block (`start_pc`) is never cloned twice.
#[allow(clippy::too_many_arguments)]
fn split_round(
    cfg: &Cfg,
    values: &ValueArena,
    budget: &Budget,
    extra_uses: &[ValueId],
    cloned_pcs: &BTreeSet<u32>,
    rejected_pcs: &BTreeSet<u32>,
    copied_blocks: u32,
    entry_blocks: usize,
    split_work: usize,
) -> SplitRound {
    if copied_blocks as usize >= budget.max_copy_blocks {
        return SplitRound::Budget;
    }
    if budget.max_split_rounds == 0 {
        return SplitRound::Budget;
    }
    let mut targets: Vec<BlockId> = cfg
        .blocks
        .iter()
        .filter(|block| {
            block.id != cfg.entry
                && block.id != cfg.exit
                && !block.pred.is_empty()
                && !cloned_pcs.contains(&block.start_pc)
                && !rejected_pcs.contains(&block.start_pc)
        })
        .map(|block| block.id)
        .collect();
    targets.sort_by_key(|block| {
        (
            cfg.block(*block)
                .map(|block| block.start_pc)
                .unwrap_or(u32::MAX),
            block.0,
        )
    });
    let mut requests = Vec::new();
    for target in targets {
        let mut preds: Vec<BlockId> = cfg
            .block(target)
            .map(|block| block.pred.iter().copied().collect())
            .unwrap_or_default();
        preds.sort_by_key(|block| {
            (
                cfg.block(*block)
                    .map(|block| block.start_pc)
                    .unwrap_or(u32::MAX),
                block.0,
            )
        });
        for from in preds {
            requests.push(analysis::SplitRequest { target, from });
        }
    }
    if requests.is_empty() {
        return SplitRound::Rejected;
    }
    let mut fallback: Option<(analysis::SplitOutcome, u32)> = None;
    let mut tested = 0usize;
    for request in requests {
        if tested >= 64 || copied_blocks as usize + tested >= budget.max_copy_blocks {
            break;
        }
        let start_pc = cfg
            .block(request.target)
            .map(|block| block.start_pc)
            .unwrap_or(0);
        match analysis::split(cfg, values, request, extra_uses) {
            Ok(outcome) => {
                tested = tested.saturating_add(1);
                if structure_once(
                    &outcome.cfg,
                    budget,
                    entry_blocks,
                    split_work.saturating_add(2),
                )
                .is_ok()
                {
                    return SplitRound::Applied { outcome, start_pc };
                }
                if fallback.is_none() {
                    fallback = Some((outcome, start_pc));
                }
            }
            Err(analysis::SplitReject::NonPhiSlot) => return SplitRound::Rejected,
            Err(analysis::SplitReject::MissingEdge | analysis::SplitReject::Filtered) => {}
        }
    }
    match fallback {
        Some((outcome, start_pc)) => SplitRound::Applied { outcome, start_pc },
        None => SplitRound::Rejected,
    }
}

fn build_dispatcher(cfg: &Cfg) -> Result<RegionArena, DiagError> {
    if !cfg.handlers.is_empty() {
        return Err(DiagError::new(
            Stage::Structure,
            DiagCode::StructDispatchUnsound,
            "a whole-method dispatcher would drop the exception table",
        ));
    }
    let first = match cfg.block(cfg.entry).map(|block| &block.term) {
        Some(Term::Goto(target)) => *target,
        _ => {
            return Err(DiagError::new(
                Stage::Structure,
                DiagCode::UnsupportedBytecode,
                "entry block does not jump to the method body",
            ))
        }
    };
    let mut blocks: Vec<BlockId> = analysis::reachable(cfg, first)
        .into_iter()
        .filter(|block| *block != cfg.entry && *block != cfg.exit)
        .collect();
    blocks.sort_by_key(|block| {
        (
            cfg.block(*block)
                .map(|block| block.start_pc)
                .unwrap_or(u32::MAX),
            block.0,
        )
    });
    let mut arena = RegionArena::default();
    let mut leaves = Vec::with_capacity(blocks.len());
    for block in blocks {
        leaves.push(arena.push(Region::Block(block)));
    }
    arena.push(Region::Dispatch {
        entry: first,
        blocks: leaves,
    });
    Ok(arena)
}

fn is_budget_code(code: DiagCode) -> bool {
    matches!(
        code,
        DiagCode::StructDepthExceeded
            | DiagCode::StructVisitExceeded
            | DiagCode::StructWorkExceeded
    )
}

fn add_reason(reasons: &mut BTreeMap<DiagCode, u32>, code: DiagCode) {
    let count = reasons.entry(code).or_insert(0);
    *count = count.saturating_add(1);
}

fn sorted_reasons(reasons: &BTreeMap<DiagCode, u32>) -> Vec<(DiagCode, u32)> {
    let mut out: Vec<(DiagCode, u32)> = reasons
        .iter()
        .map(|(code, count)| (*code, *count))
        .collect();
    out.sort_by_key(|(code, _)| code.as_str());
    out
}

fn reason_diags(reasons: &BTreeMap<DiagCode, u32>) -> Vec<DiagError> {
    sorted_reasons(reasons)
        .into_iter()
        .map(|(code, count)| {
            DiagError::new(
                Stage::Structure,
                code,
                format!("structure fallback triggered {count} time(s)"),
            )
        })
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StopKind {
    RegionEnd,
    LoopHeader,
}

#[derive(Clone)]
struct Ctx {
    scope: BTreeSet<BlockId>,
    /// The block that ends the sequential walk (loop header or construct follow).
    stop: Option<BlockId>,
    stop_kind: StopKind,
    /// Other construct entries that also end the walk (the other case bodies
    /// of a switch). They are not part of this region.
    stops: BTreeSet<BlockId>,
    /// DoWhile/Infinite body starts at the header; do not rebuild that loop.
    own_header: Option<BlockId>,
    /// The DoWhile condition block is part of the body but its branch is the
    /// loop condition, not an If.
    do_latch: Option<BlockId>,
    /// Probe mode: stop when a block was already claimed by an earlier probe
    /// arm, so a shared tail is reported as that arm's exit.
    stop_on_owned: bool,
    key: usize,
}

impl Ctx {
    fn root(scope: BTreeSet<BlockId>) -> Ctx {
        Ctx {
            scope,
            stop: None,
            stop_kind: StopKind::RegionEnd,
            stops: BTreeSet::new(),
            own_header: None,
            do_latch: None,
            stop_on_owned: false,
            key: 0,
        }
    }
}

#[derive(Clone)]
struct Enclosing {
    node: RegionId,
    break_follow: Option<BlockId>,
    continue_header: Option<BlockId>,
    breakable: bool,
    is_loop: bool,
}

/// One handler group: the exception table entries that share a handler block,
/// as the recognition unit (ADR 0009). `covered` is the set of normally
/// reachable blocks inside the entries' ranges; it decides where the `Try`
/// starts and which clauses belong to it, never what the body contains.
struct HandlerGroup {
    handler: BlockId,
    kinds: CatchKinds,
    covered: BTreeSet<BlockId>,
    min_start_pc: u32,
}

struct Structurer<'a> {
    cfg: &'a Cfg,
    postdom: &'a [Option<BlockId>],
    loops: &'a [NaturalLoop],
    loop_by_header: BTreeMap<BlockId, usize>,
    arena: RegionArena,
    owned: Vec<bool>,
    enclosing: Vec<Enclosing>,
    labels: BTreeMap<RegionId, LabelId>,
    next_key: usize,
    escape_edges: u32,
    groups: Vec<HandlerGroup>,
    groups_by_pc: BTreeMap<u32, Vec<usize>>,
    group_built: Vec<bool>,
    max_depth: usize,
    depth: usize,
    cursor: BudgetCursor,
}

impl<'a> Structurer<'a> {
    fn charge_visit(&mut self) -> Result<(), DiagError> {
        if self.cursor.visits_left == 0 {
            return Err(DiagError::new(
                Stage::Structure,
                DiagCode::StructVisitExceeded,
                "region visit budget exhausted",
            ));
        }
        self.cursor.visits_left -= 1;
        Ok(())
    }

    fn charge_work(&mut self, amount: usize) -> Result<(), DiagError> {
        if self.cursor.work_left < amount {
            self.cursor.work_left = 0;
            return Err(DiagError::new(
                Stage::Structure,
                DiagCode::StructWorkExceeded,
                "structure work budget exhausted",
            ));
        }
        self.cursor.work_left -= amount;
        Ok(())
    }

    fn new_key(&mut self) -> usize {
        let key = self.next_key;
        self.next_key = self.next_key.saturating_add(1);
        key
    }

    fn claim(&mut self, block: BlockId, _key: usize) -> Result<(), DiagError> {
        let Some(slot) = self.owned.get_mut(block.0 as usize) else {
            return Err(unsupported(format!("missing block b{}", block.0)));
        };
        // If arms may legitimately share a join block: the historical
        // branch-shaped output duplicates the join in the region tree and the
        // boolean-fold passes consume that shape. Loops are kept single-entry
        // by `build_loop`'s pre-check instead.
        *slot = true;
        Ok(())
    }

    fn block_node(&mut self, block: BlockId, key: usize) -> Result<RegionId, DiagError> {
        self.claim(block, key)?;
        Ok(self.arena.push(Region::Block(block)))
    }

    fn region(&mut self, entry: BlockId, ctx: &Ctx) -> Result<RegionId, DiagError> {
        self.charge_visit()?;
        if self.depth >= self.max_depth {
            return Err(DiagError::new(
                Stage::Structure,
                DiagCode::StructDepthExceeded,
                format!("region depth exceeds max_struct_depth {}", self.max_depth),
            ));
        }
        self.depth = self.depth.saturating_add(1);
        let result = self.region_inner(entry, ctx);
        self.depth = self.depth.saturating_sub(1);
        result
    }

    fn region_inner(&mut self, entry: BlockId, ctx: &Ctx) -> Result<RegionId, DiagError> {
        let mut elems = Vec::new();
        let mut current = entry;
        loop {
            self.charge_work(1)?;
            if Some(current) == ctx.stop || current == self.cfg.exit {
                break;
            }
            if ctx.stops.contains(&current) {
                break;
            }
            if Some(current) == ctx.do_latch {
                elems.push(self.block_node(current, ctx.key)?);
                break;
            }
            if ctx.stop_on_owned && self.owned.get(current.0 as usize).copied().unwrap_or(false) {
                if elems.is_empty() {
                    return Err(unsupported(format!(
                        "probe arm re-entered block b{}",
                        current.0
                    )));
                }
                break;
            }
            if !ctx.scope.contains(&current) {
                let jump = self.resolve_jump(current, ctx)?;
                elems.push(jump);
                break;
            }
            if Some(current) != ctx.own_header {
                if let Some((node, follow)) = self.build_try(current, ctx)? {
                    elems.push(node);
                    if let Some(next) = self.after_construct(follow, ctx, &mut elems)? {
                        current = next;
                        continue;
                    }
                    break;
                }
                if self.is_enclosing_header(current) {
                    let jump = self.resolve_jump(current, ctx)?;
                    elems.push(jump);
                    break;
                }
                if self.loop_by_header.contains_key(&current) {
                    let (node, follow) = self.build_loop(current, ctx)?;
                    elems.push(node);
                    if let Some(next) = self.after_construct(follow, ctx, &mut elems)? {
                        current = next;
                        continue;
                    }
                    break;
                }
            }

            let block = self.cfg.block(current).ok_or_else(|| {
                unsupported(format!("region references missing block b{}", current.0))
            })?;
            let term = block.term.clone();
            match term {
                Term::Return(_) | Term::Throw(_) => {
                    elems.push(self.block_node(current, ctx.key)?);
                    break;
                }
                Term::Goto(target) => {
                    elems.push(self.block_node(current, ctx.key)?);
                    if Some(target) == ctx.stop || ctx.stops.contains(&target) {
                        if ctx.stop_kind == StopKind::LoopHeader {
                            // A tail jump to the loop header is the loop's
                            // natural fallthrough, not an explicit `continue`.
                        }
                        break;
                    }
                    if Some(target) == ctx.do_latch {
                        current = target;
                        continue;
                    }
                    if Some(target) == ctx.own_header {
                        break;
                    }
                    if self.is_enclosing_header(target) {
                        let jump = self.resolve_jump(target, ctx)?;
                        elems.push(jump);
                        break;
                    }
                    if ctx.scope.contains(&target) {
                        current = target;
                        continue;
                    }
                    let jump = self.resolve_jump(target, ctx)?;
                    elems.push(jump);
                    break;
                }
                Term::Branch {
                    if_true, if_false, ..
                } => {
                    if if_true == if_false {
                        elems.push(self.block_node(current, ctx.key)?);
                        if Some(if_true) == ctx.stop
                            || ctx.stops.contains(&if_true)
                            || if_true == self.cfg.exit
                        {
                            break;
                        }
                        if ctx.scope.contains(&if_true) {
                            current = if_true;
                            continue;
                        }
                        let jump = self.resolve_jump(if_true, ctx)?;
                        elems.push(jump);
                        break;
                    }
                    let (node, follow) = self.build_if(current, ctx)?;
                    elems.push(node);
                    if let Some(next) = self.after_construct(follow, ctx, &mut elems)? {
                        current = next;
                        continue;
                    }
                    break;
                }
                Term::Switch { cases, default, .. } => {
                    let (node, follow) = self.build_switch(current, &cases, default, ctx)?;
                    elems.push(node);
                    if let Some(next) = self.after_construct(follow, ctx, &mut elems)? {
                        current = next;
                        continue;
                    }
                    break;
                }
            }
        }
        Ok(self.seq(elems))
    }

    fn after_construct(
        &mut self,
        follow: Option<BlockId>,
        ctx: &Ctx,
        elems: &mut Vec<RegionId>,
    ) -> Result<Option<BlockId>, DiagError> {
        let Some(follow) = follow else {
            return Ok(None);
        };
        if follow == self.cfg.exit
            || Some(follow) == ctx.stop
            || ctx.stops.contains(&follow)
            || Some(follow) == ctx.own_header
            || Some(follow) == ctx.do_latch
        {
            return Ok(None);
        }
        if ctx.scope.contains(&follow) {
            return Ok(Some(follow));
        }
        let jump = self.resolve_jump(follow, ctx)?;
        elems.push(jump);
        Ok(None)
    }

    fn is_enclosing_header(&self, block: BlockId) -> bool {
        self.enclosing
            .iter()
            .any(|enclosing| enclosing.is_loop && enclosing.continue_header == Some(block))
    }

    fn boundary(&self, block: BlockId, ctx: &Ctx) -> bool {
        block == self.cfg.exit
            || Some(block) == ctx.stop
            || ctx.stops.contains(&block)
            || Some(block) == ctx.own_header
            || Some(block) == ctx.do_latch
            || self.is_enclosing_header(block)
    }

    fn seq(&mut self, elems: Vec<RegionId>) -> RegionId {
        let mut flat = Vec::new();
        for id in elems {
            match self.arena.get(id) {
                Some(Region::Seq(items)) => flat.extend(items.iter().copied()),
                _ => flat.push(id),
            }
        }
        self.arena.push(Region::Seq(flat))
    }

    fn arm_scope(
        &self,
        start: BlockId,
        follow: Option<BlockId>,
        parent: &BTreeSet<BlockId>,
        ctx: &Ctx,
    ) -> BTreeSet<BlockId> {
        let mut out = BTreeSet::new();
        let mut pending = vec![start];
        while let Some(block) = pending.pop() {
            if Some(block) == follow || !parent.contains(&block) || out.contains(&block) {
                continue;
            }
            if block != start && self.boundary(block, ctx) {
                continue;
            }
            out.insert(block);
            if let Some(block) = self.cfg.block(block) {
                pending.extend(block.term.successors());
            }
        }
        out
    }

    fn find_follow(&self, branch: BlockId, ctx: &Ctx) -> Option<BlockId> {
        let Term::Branch { .. } = self.cfg.block(branch).map(|block| &block.term)? else {
            return None;
        };
        let candidate = self
            .postdom
            .get(branch.0 as usize)
            .copied()
            .flatten()
            .filter(|candidate| {
                *candidate != branch
                    && *candidate != self.cfg.exit
                    && ctx.scope.contains(candidate)
                    && !self.boundary(*candidate, ctx)
                    && self.before_stop(*candidate, ctx)
            });
        candidate
    }

    /// A follow must lie before the region's end. `ipdom` of a branch inside a
    /// try body can point past the try (a break/return target); adopting it
    /// would make the walk skip the region boundary.
    fn before_stop(&self, candidate: BlockId, ctx: &Ctx) -> bool {
        if ctx.stop_kind != StopKind::RegionEnd {
            return true;
        }
        let (Some(stop), Some(candidate_block)) = (ctx.stop, self.cfg.block(candidate)) else {
            return true;
        };
        let Some(stop_block) = self.cfg.block(stop) else {
            return true;
        };
        candidate_block.start_pc < stop_block.start_pc
    }

    /// Build the `Try` boundary when `block` is the entry of an unbuilt
    /// handler group. The body is the ordinary outside-in region, not clipped
    /// to the covered ranges: javac's `finally` copies, close stubs and
    /// `monitorexit` tails sit outside them but are part of the region, and
    /// only `covered` decides the entry and the handler ownership.
    ///
    /// Groups that share an entry block nest (a `try` directly inside a `try`
    /// has the same first instruction). They are built innermost first and the
    /// outer `Try` wraps the inner one plus the tail region from its follow.
    fn build_try(
        &mut self,
        block: BlockId,
        ctx: &Ctx,
    ) -> Result<Option<(RegionId, Option<BlockId>)>, DiagError> {
        let Some(block_info) = self.cfg.block(block) else {
            return Ok(None);
        };
        let start_pc = block_info.start_pc;
        let Some(candidates) = self.groups_by_pc.get(&start_pc).cloned() else {
            return Ok(None);
        };
        let mut members: Vec<usize> = candidates
            .into_iter()
            .filter(|index| {
                !self.group_built.get(*index).copied().unwrap_or(true)
                    && self
                        .groups
                        .get(*index)
                        .is_some_and(|group| group.covered.contains(&block))
            })
            .collect();
        if members.is_empty() {
            return Ok(None);
        }
        // Equal covered sets are clauses of one `Try` (siblings); different
        // sets nest, innermost (smallest scope) first.
        let mut clusters: Vec<Vec<usize>> = Vec::new();
        for index in members.drain(..) {
            match clusters.iter_mut().find(|cluster| {
                cluster.first().is_some_and(|first| {
                    self.groups.get(*first).map(|group| &group.covered)
                        == self.groups.get(index).map(|group| &group.covered)
                })
            }) {
                Some(cluster) => cluster.push(index),
                None => clusters.push(vec![index]),
            }
        }
        clusters.sort_by_key(|cluster| {
            cluster.first().map_or(0, |index| {
                self.groups
                    .get(*index)
                    .map_or(0, |group| group.covered.len())
            })
        });
        for cluster in &clusters {
            for index in cluster {
                if let Some(slot) = self.group_built.get_mut(*index) {
                    *slot = true;
                }
            }
        }
        let mut inner: Option<RegionId> = None;
        let mut follow: Option<BlockId> = None;
        for (position, cluster) in clusters.iter().enumerate() {
            let Some(first) = cluster.first().copied() else {
                continue;
            };
            let covered = self
                .groups
                .get(first)
                .map(|group| group.covered.clone())
                .unwrap_or_default();
            let entry = if position == 0 { Some(block) } else { follow };
            follow = match entry {
                Some(entry) => self.try_follow(entry, &covered, ctx),
                None => None,
            };
            let (stop, stop_kind) = match follow {
                Some(follow) => (Some(follow), StopKind::RegionEnd),
                None => (ctx.stop, ctx.stop_kind),
            };
            let body = match entry {
                Some(entry) => {
                    let body_scope = self.unowned_reachable(entry);
                    let body_ctx = Ctx {
                        scope: body_scope,
                        stop,
                        stop_kind,
                        stops: ctx.stops.clone(),
                        own_header: None,
                        do_latch: None,
                        stop_on_owned: false,
                        key: self.new_key(),
                    };
                    let walked = self.region(entry, &body_ctx)?;
                    match inner.take() {
                        Some(inner) => self.seq(vec![inner, walked]),
                        None => walked,
                    }
                }
                None => match inner.take() {
                    Some(inner) => inner,
                    None => self.seq(Vec::new()),
                },
            };
            let mut catches = Vec::with_capacity(cluster.len());
            for index in cluster {
                let group = self
                    .groups
                    .get(*index)
                    .ok_or_else(|| unsupported("missing handler group"))?;
                let handler = group.handler;
                let kinds = group.kinds.clone();
                let scope = self.handler_scope(handler);
                let clause_ctx = Ctx {
                    scope,
                    stop,
                    stop_kind,
                    stops: ctx.stops.clone(),
                    own_header: None,
                    do_latch: None,
                    stop_on_owned: false,
                    key: self.new_key(),
                };
                let clause = self.region(handler, &clause_ctx)?;
                catches.push(CatchClause {
                    kinds,
                    body: clause,
                });
            }
            let node = self.arena.push(Region::Try {
                body,
                catches,
                finally_: None,
            });
            inner = Some(node);
        }
        Ok(inner.map(|node| (node, follow)))
    }

    /// Normal exit of the covered blocks: the block the try body stops at.
    ///
    /// javac appends statement-only tails after the protected ranges: the
    /// `finally` copies, the close stubs and the `monitorexit` blocks. A tail
    /// that only covered blocks reach belongs to the try body (IR contract
    /// §4.2 invariant 11), so the follow lies past it. A terminal epilogue
    /// (`return`/`throw`) that only the try body reaches is folded into the
    /// body as well: javac hoists the return value into a local before the
    /// copies, so the body has to own that epilogue or the local's declaration
    /// would fall outside the Java block that uses it.
    ///
    /// An exit that leaves the enclosing region is a `break`/`continue` path:
    /// the walk resolves it as an escape leaf, so only in-region landings can
    /// become the follow. Anything ambiguous falls back to the local
    /// post-dominator and then to the enclosing cap.
    fn try_follow(
        &self,
        entry: BlockId,
        covered: &BTreeSet<BlockId>,
        ctx: &Ctx,
    ) -> Option<BlockId> {
        let mut body = covered.clone();
        let mut tails: Vec<BlockId> = Vec::new();
        let mut candidates: BTreeSet<BlockId> = BTreeSet::new();
        for block in covered {
            let Some(block) = self.cfg.block(*block) else {
                continue;
            };
            for successor in block.term.successors() {
                if covered.contains(&successor) || successor == self.cfg.exit {
                    continue;
                }
                let successor = self.effective_target(successor);
                if successor == self.cfg.exit || successor == entry {
                    continue;
                }
                if self.preds_within(successor, covered) {
                    body.insert(successor);
                    tails.push(successor);
                } else {
                    candidates.insert(successor);
                }
            }
        }
        for tail in tails {
            let Some(tail_block) = self.cfg.block(tail) else {
                continue;
            };
            if tail_block.term.successors().is_empty() {
                continue;
            }
            for successor in tail_block.term.successors() {
                let successor = self.effective_target(successor);
                if successor == self.cfg.exit || successor == entry {
                    continue;
                }
                let terminal = matches!(
                    self.cfg.block(successor).map(|block| &block.term),
                    Some(Term::Return(_)) | Some(Term::Throw(_))
                );
                if terminal && self.preds_within(successor, &body) {
                    // Part of the body; nothing follows it.
                    continue;
                }
                candidates.insert(successor);
            }
        }
        let in_region: Vec<BlockId> = candidates
            .iter()
            .copied()
            .filter(|exit| ctx.scope.contains(exit) || Some(*exit) == ctx.stop)
            .collect();
        match in_region.len() {
            1 => return Some(in_region[0]),
            0 if !candidates.is_empty() => return None,
            _ => {}
        }
        let candidate = self
            .postdom
            .get(entry.0 as usize)
            .copied()
            .flatten()
            .filter(|candidate| {
                *candidate != self.cfg.exit
                    && *candidate != entry
                    && !body.contains(candidate)
                    && self.before_stop(*candidate, ctx)
            })
            .or(ctx.stop);
        candidate.filter(|follow| *follow != self.cfg.exit && *follow != entry)
    }

    /// Every predecessor of `block` is in `allowed`: the block can only be
    /// entered from inside the construct.
    fn preds_within(&self, block: BlockId, allowed: &BTreeSet<BlockId>) -> bool {
        let Some(info) = self.cfg.block(block) else {
            return false;
        };
        !info.pred.is_empty() && info.pred.iter().all(|pred| allowed.contains(pred))
    }

    /// Blocks a region walk from `entry` may claim: everything normally
    /// reachable that no earlier construct already owns. The try body and the
    /// handler bodies are not clipped to the enclosing region's block set —
    /// javac's break/continue copies of an enclosing loop are not in the
    /// natural loop and still belong to the try body.
    fn unowned_reachable(&self, entry: BlockId) -> BTreeSet<BlockId> {
        let mut out = BTreeSet::new();
        let mut pending = vec![entry];
        while let Some(block) = pending.pop() {
            if block == self.cfg.exit || out.contains(&block) {
                continue;
            }
            if block != entry && self.owned.get(block.0 as usize).copied().unwrap_or(false) {
                continue;
            }
            if block != entry
                && self
                    .enclosing
                    .iter()
                    .any(|enclosing| enclosing.break_follow == Some(block))
            {
                continue;
            }
            out.insert(block);
            if let Some(block) = self.cfg.block(block) {
                pending.extend(block.term.successors());
            }
        }
        out
    }

    /// Blocks a handler body may still claim: everything normally reachable
    /// from the handler that no earlier construct already owns. The handler
    /// entry itself is never part of a normal region, so this is the only
    /// place handler bodies enter the walk.
    fn handler_scope(&self, handler: BlockId) -> BTreeSet<BlockId> {
        self.unowned_reachable(handler)
    }

    fn build_if(
        &mut self,
        branch: BlockId,
        ctx: &Ctx,
    ) -> Result<(RegionId, Option<BlockId>), DiagError> {
        let Term::Branch {
            if_true, if_false, ..
        } = self
            .cfg
            .block(branch)
            .map(|block| block.term.clone())
            .ok_or_else(|| unsupported("missing if branch block"))?
        else {
            return Err(unsupported("if region does not start at a branch"));
        };
        if if_true == if_false {
            return Err(unsupported("degenerate branch is not an If"));
        }
        let follow = self.find_follow(branch, ctx);

        let (then_target, else_target) = match follow {
            Some(follow) if follow == if_true => (if_false, None),
            Some(follow) if follow == if_false => (if_true, None),
            None if ctx.stop_kind == StopKind::RegionEnd && Some(if_true) == ctx.stop => {
                (if_false, None)
            }
            None if ctx.stop_kind == StopKind::RegionEnd && Some(if_false) == ctx.stop => {
                (if_true, None)
            }
            _ if ctx.stops.contains(&if_true) => (if_false, None),
            _ if ctx.stops.contains(&if_false) => (if_true, None),
            _ => (if_true, Some(if_false)),
        };
        let then_ = self
            .make_arm(then_target, follow, ctx)?
            .ok_or_else(|| unsupported("if arm has no region"))?;
        let else_ = match else_target {
            Some(target) => self.make_arm(target, follow, ctx)?,
            None => None,
        };
        self.claim(branch, ctx.key)?;
        let node = self.arena.push(Region::If {
            branch,
            then_,
            else_,
            follow,
        });
        Ok((node, follow))
    }

    fn make_arm(
        &mut self,
        target: BlockId,
        follow: Option<BlockId>,
        ctx: &Ctx,
    ) -> Result<Option<RegionId>, DiagError> {
        if Some(target) == follow {
            return Ok(None);
        }
        if target == self.cfg.exit || ctx.stops.contains(&target) {
            return Ok(None);
        }
        if self.boundary(target, ctx) {
            let jump = self.resolve_jump(target, ctx)?;
            return Ok(Some(jump));
        }
        if !ctx.scope.contains(&target) {
            let jump = self.resolve_jump(target, ctx)?;
            return Ok(Some(jump));
        }
        let scope = self.arm_scope(target, follow, &ctx.scope, ctx);
        if scope.is_empty() {
            return Err(unsupported(format!(
                "if arm starting at b{} has no blocks",
                target.0
            )));
        }
        let arm_stop = follow.or_else(|| {
            if ctx.stop_kind == StopKind::RegionEnd {
                ctx.stop
            } else {
                None
            }
        });
        let arm_ctx = Ctx {
            scope: scope.clone(),
            stop: arm_stop,
            stop_kind: StopKind::RegionEnd,
            stops: ctx.stops.clone(),
            own_header: None,
            do_latch: None,
            stop_on_owned: false,
            key: self.new_key(),
        };
        let region = self.region(target, &arm_ctx)?;
        for block in scope {
            if !self.owned[block.0 as usize] {
                return Err(unsupported(format!(
                    "if arm left block b{} unstructured",
                    block.0
                )));
            }
        }
        Ok(Some(region))
    }

    fn build_loop(
        &mut self,
        header: BlockId,
        ctx: &Ctx,
    ) -> Result<(RegionId, Option<BlockId>), DiagError> {
        let info = self
            .loop_by_header
            .get(&header)
            .and_then(|index| self.loops.get(*index))
            .cloned()
            .ok_or_else(|| unsupported("missing natural loop"))?;
        for block in &info.blocks {
            if self.owned[block.0 as usize] {
                return Err(unsupported(format!(
                    "loop block b{} is already claimed",
                    block.0
                )));
            }
        }

        enum Shape {
            While {
                body_entry: BlockId,
                follow: BlockId,
            },
            DoWhile {
                latch: BlockId,
                follow: BlockId,
            },
            Infinite {
                follow: Option<BlockId>,
            },
        }
        let externals = self.external_targets(&info.blocks);
        let shape = match self.cfg.block(header).map(|block| block.term.clone()) {
            Some(Term::Return(_) | Term::Throw(_)) => {
                return Err(unsupported("loop header is terminal"))
            }
            Some(Term::Branch {
                if_true, if_false, ..
            }) => {
                let inside: Vec<BlockId> = [if_true, if_false]
                    .into_iter()
                    .filter(|target| info.blocks.contains(target))
                    .collect();
                let outside: Vec<BlockId> = [if_true, if_false]
                    .into_iter()
                    .filter(|target| !info.blocks.contains(target))
                    .collect();
                if inside.len() == 1 && outside.len() == 1 && inside[0] == header {
                    if externals.len() != 1 {
                        return Err(unsupported("do-while has more than one external target"));
                    }
                    Shape::DoWhile {
                        latch: header,
                        follow: outside[0],
                    }
                } else if inside.len() == 1 && outside.len() == 1 {
                    Shape::While {
                        body_entry: inside[0],
                        follow: outside[0],
                    }
                } else if inside.len() == 2 {
                    Shape::Infinite {
                        follow: unique_external(&externals),
                    }
                } else {
                    return Err(unsupported("loop header cannot be closed"));
                }
            }
            Some(_) => {
                let latch_branch = if info.latches.len() == 1 {
                    self.cfg
                        .block(info.latches[0])
                        .and_then(|block| match block.term.clone() {
                            Term::Branch {
                                if_true, if_false, ..
                            } => Some((info.latches[0], if_true, if_false)),
                            _ => None,
                        })
                } else {
                    None
                };
                if let Some((latch, if_true, if_false)) = latch_branch {
                    let back = if if_true == header && !info.blocks.contains(&if_false) {
                        Some(if_false)
                    } else if if_false == header && !info.blocks.contains(&if_true) {
                        Some(if_true)
                    } else {
                        None
                    };
                    if let (Some(follow), 1) = (back, externals.len()) {
                        Shape::DoWhile { latch, follow }
                    } else {
                        Shape::Infinite {
                            follow: unique_external(&externals),
                        }
                    }
                } else {
                    Shape::Infinite {
                        follow: unique_external(&externals),
                    }
                }
            }
            None => return Err(unsupported("loop header is missing")),
        };

        let content = self.arena.push(Region::Seq(Vec::new()));
        let (body_ctx, body_entry, kind, follow) = match shape {
            Shape::While { body_entry, follow } => {
                let scope = info
                    .blocks
                    .iter()
                    .copied()
                    .filter(|block| *block != header)
                    .collect();
                (
                    Ctx {
                        scope,
                        stop: Some(header),
                        stop_kind: StopKind::LoopHeader,
                        stops: ctx.stops.clone(),
                        own_header: None,
                        do_latch: None,
                        stop_on_owned: false,
                        key: self.new_key(),
                    },
                    body_entry,
                    LoopKind::While,
                    Some(follow),
                )
            }
            Shape::DoWhile { latch, follow } => (
                Ctx {
                    scope: info.blocks.clone(),
                    stop: None,
                    stop_kind: StopKind::RegionEnd,
                    stops: ctx.stops.clone(),
                    own_header: Some(header),
                    do_latch: Some(latch),
                    stop_on_owned: false,
                    key: self.new_key(),
                },
                header,
                LoopKind::DoWhile,
                Some(follow),
            ),
            Shape::Infinite { follow } => (
                Ctx {
                    scope: info.blocks.clone(),
                    stop: None,
                    stop_kind: StopKind::RegionEnd,
                    stops: ctx.stops.clone(),
                    own_header: Some(header),
                    do_latch: None,
                    stop_on_owned: false,
                    key: self.new_key(),
                },
                header,
                LoopKind::Infinite,
                follow,
            ),
        };

        self.enclosing.push(Enclosing {
            node: content,
            break_follow: follow,
            continue_header: Some(header),
            breakable: true,
            is_loop: true,
        });
        let body = self.region(body_entry, &body_ctx);
        self.enclosing.pop();
        let body = body?;
        if kind == LoopKind::While {
            self.claim(header, body_ctx.key)?;
        }
        for block in &info.blocks {
            if !self.owned[block.0 as usize] {
                return Err(unsupported(format!(
                    "loop left block b{} unstructured",
                    block.0
                )));
            }
        }
        if let Some(slot) = self.arena.regions.get_mut(content.0 as usize) {
            *slot = Region::Loop {
                kind,
                header,
                body,
                follow,
            };
        }
        let node = self.wrap_label(content);
        Ok((node, follow))
    }

    /// Structure a `tableswitch`/`lookupswitch` into `Region::Switch`. The
    /// follow comes from the immediate post-dominator when it is a forward
    /// block inside the enclosing region; otherwise the enclosing cap is used
    /// (the Java `break;` target at the end of a loop body), and at method
    /// scope a missing follow means every path returns.
    fn build_switch(
        &mut self,
        header: BlockId,
        cases: &[(i32, BlockId)],
        default: BlockId,
        ctx: &Ctx,
    ) -> Result<(RegionId, Option<BlockId>), DiagError> {
        let mut bodies: Vec<BlockId> = Vec::new();
        for (_, target) in cases {
            if !bodies.contains(target) {
                bodies.push(*target);
            }
        }
        if !bodies.contains(&default) {
            bodies.push(default);
        }
        bodies.sort_by_key(|body| {
            (
                self.cfg
                    .block(*body)
                    .map(|block| block.start_pc)
                    .unwrap_or(u32::MAX),
                body.0,
            )
        });

        let follow = match self.switch_follow(header, &bodies, ctx) {
            Some(follow) => Some(follow),
            None => self.probe_follow(header, &bodies, ctx)?.or_else(|| {
                ctx.stop
                    .filter(|block| *block != self.cfg.exit && *block != header)
            }),
        };
        let stop = follow.unwrap_or(self.cfg.exit);
        // Every case target must close inside the switch's follow. A target
        // past it needs the dispatcher D of ADR 0003 (#37), not an invented
        // if-chain.
        let header_pc = self
            .cfg
            .block(header)
            .map(|block| block.start_pc)
            .unwrap_or(0);
        let stop_pc = if stop == self.cfg.exit {
            u32::MAX
        } else {
            self.cfg
                .block(stop)
                .map(|block| block.start_pc)
                .unwrap_or(u32::MAX)
        };
        for body in &bodies {
            if Some(*body) == follow || *body == stop || *body == self.cfg.exit {
                continue;
            }
            let body_block = self
                .cfg
                .block(*body)
                .ok_or_else(|| unsupported("missing switch target block"))?;
            if body_block.start_pc <= header_pc {
                return Err(unsupported(format!("backward switch target b{}", body.0)));
            }
            if body_block.start_pc > stop_pc {
                return Err(unsupported(format!(
                    "switch target b{} cannot close inside follow b{} (D/S boundary, #37)",
                    body.0, stop.0
                )));
            }
        }
        let content = self.arena.push(Region::Seq(Vec::new()));
        let mut arms: BTreeMap<BlockId, RegionId> = BTreeMap::new();
        for body in &bodies {
            // A case whose target is the follow is an empty case: it leaves
            // the switch without a region of its own.
            if Some(*body) == follow || *body == self.cfg.exit {
                arms.insert(*body, self.arena.push(Region::Break(None)));
                continue;
            }
            let arm_stops: BTreeSet<BlockId> = bodies
                .iter()
                .copied()
                .filter(|other| other != body && Some(*other) != follow)
                .collect();
            let scope = self.arm_scope_stops(*body, &arm_stops, follow, &ctx.scope, ctx);
            if scope.is_empty() {
                return Err(unsupported(format!(
                    "switch case starting at b{} has no blocks",
                    body.0
                )));
            }
            let arm_ctx = Ctx {
                scope: scope.clone(),
                stop: Some(stop),
                stop_kind: StopKind::RegionEnd,
                stops: arm_stops,
                own_header: None,
                do_latch: None,
                stop_on_owned: false,
                key: self.new_key(),
            };
            self.enclosing.push(Enclosing {
                node: content,
                break_follow: follow,
                continue_header: None,
                breakable: true,
                is_loop: false,
            });
            let region = self.region(*body, &arm_ctx);
            self.enclosing.pop();
            let region = region?;
            for block in scope {
                if !self.owned[block.0 as usize] {
                    return Err(unsupported(format!(
                        "switch case left block b{} unstructured",
                        block.0
                    )));
                }
            }
            arms.insert(*body, region);
        }

        self.claim(header, ctx.key)?;
        // A case body may only leave through the follow or into the next case
        // body in bytecode order; anything else needs D/S (ADR 0003).
        for (position, body) in bodies.iter().enumerate() {
            let region = *arms
                .get(body)
                .ok_or_else(|| unsupported("switch body has no region"))?;
            let exits = self
                .arena
                .exits(self.cfg, region)
                .map_err(|message| unsupported(format!("switch body b{}: {message}", body.0)))?;
            if exits.len() > 1 {
                return Err(unsupported(format!(
                    "switch body b{} leaves to several blocks (D/S boundary, #37)",
                    body.0
                )));
            }
            let Some(exit) = exits.into_iter().next() else {
                continue;
            };
            if exit == stop || exit == self.cfg.exit {
                continue;
            }
            let next = bodies.get(position + 1).copied();
            if next != Some(exit) {
                return Err(unsupported(format!(
                    "switch body b{} leaves to b{} instead of the follow or the next case (D/S boundary, #37)",
                    body.0, exit.0
                )));
            }
        }
        let mut sorted: Vec<(i32, RegionId)> = Vec::with_capacity(cases.len());
        for (key, target) in cases {
            let region = *arms
                .get(target)
                .ok_or_else(|| unsupported("switch case has no region"))?;
            sorted.push((*key, region));
        }
        sorted.sort_by_key(|(key, _)| *key);
        let default_region = if Some(default) == follow {
            None
        } else {
            Some(
                *arms
                    .get(&default)
                    .ok_or_else(|| unsupported("switch default has no region"))?,
            )
        };
        if let Some(slot) = self.arena.regions.get_mut(content.0 as usize) {
            *slot = Region::Switch {
                header,
                cases: sorted,
                default: default_region,
                follow,
            };
        }
        let node = self.wrap_label(content);
        Ok((node, follow))
    }

    /// Structure the case bodies once with the enclosing cap and return the
    /// block they all leave into, if they agree on exactly one. Probe arms
    /// share their claim set: a tail already claimed by an earlier arm is that
    /// arm's exit, which is how a switch whose other arms return still gets a
    /// real follow. The pass is throwaway: its regions, labels and claims are
    /// rolled back before the real structuring starts.
    fn probe_follow(
        &mut self,
        header: BlockId,
        bodies: &[BlockId],
        ctx: &Ctx,
    ) -> Result<Option<BlockId>, DiagError> {
        let regions_mark = self.arena.regions.len();
        let labels_next = self.arena.labels.next;
        let owned_mark = self.owned.clone();
        let label_map = self.labels.clone();
        let enclosing_mark = self.enclosing.len();
        let next_key = self.next_key;
        let escape_edges = self.escape_edges;
        let boundary = ctx.stop.unwrap_or(self.cfg.exit);
        let mut collected: BTreeSet<BlockId> = BTreeSet::new();
        let mut failed = false;
        for body in bodies {
            if *body == boundary || *body == self.cfg.exit {
                continue;
            }
            let arm_stops: BTreeSet<BlockId> = bodies
                .iter()
                .copied()
                .filter(|other| other != body && *other != boundary)
                .collect();
            let probe_ctx = Ctx {
                scope: ctx.scope.clone(),
                stop: Some(boundary),
                stop_kind: StopKind::RegionEnd,
                stops: arm_stops,
                own_header: None,
                do_latch: None,
                stop_on_owned: true,
                key: self.new_key(),
            };
            match self.region(*body, &probe_ctx) {
                Ok(region) => match self.arena.exits(self.cfg, region) {
                    Ok(exits) => collected.extend(exits),
                    Err(_) => failed = true,
                },
                Err(_) => failed = true,
            }
        }
        self.arena.regions.truncate(regions_mark);
        self.arena.labels.next = labels_next;
        self.owned = owned_mark;
        self.labels = label_map;
        self.enclosing.truncate(enclosing_mark);
        self.next_key = next_key;
        self.escape_edges = escape_edges;
        if failed || collected.len() != 1 {
            return Ok(None);
        }
        let Some(candidate) = collected.into_iter().next() else {
            return Ok(None);
        };
        if bodies.contains(&candidate) || candidate == boundary || candidate == self.cfg.exit {
            return Ok(None);
        }
        let header_pc = self
            .cfg
            .block(header)
            .map(|block| block.start_pc)
            .unwrap_or(0);
        let boundary_pc = if boundary == self.cfg.exit {
            u32::MAX
        } else {
            self.cfg
                .block(boundary)
                .map(|block| block.start_pc)
                .unwrap_or(0)
        };
        let candidate_pc = self
            .cfg
            .block(candidate)
            .map(|block| block.start_pc)
            .unwrap_or(u32::MAX);
        if candidate_pc <= header_pc || candidate_pc > boundary_pc {
            return Ok(None);
        }
        Ok(Some(candidate))
    }

    /// The first block after the switch that every non-terminating case can
    /// reach. `ipdom` is the usual answer; when a case returns, the join can
    /// still be its forward candidate, so a forward post-dominator is accepted.
    fn switch_follow(&self, header: BlockId, _bodies: &[BlockId], ctx: &Ctx) -> Option<BlockId> {
        let candidate = self.postdom.get(header.0 as usize).copied().flatten()?;
        let header_pc = self
            .cfg
            .block(header)
            .map(|block| block.start_pc)
            .unwrap_or(0);
        let boundary = ctx.stop.unwrap_or(self.cfg.exit);
        let boundary_pc = if boundary == self.cfg.exit {
            u32::MAX
        } else {
            self.cfg
                .block(boundary)
                .map(|block| block.start_pc)
                .unwrap_or(0)
        };
        let candidate_pc = self
            .cfg
            .block(candidate)
            .map(|block| block.start_pc)
            .unwrap_or(u32::MAX);
        if candidate != self.cfg.exit
            && candidate != header
            && candidate_pc > header_pc
            && candidate_pc <= boundary_pc
            && (ctx.scope.contains(&candidate) || Some(candidate) == ctx.stop)
        {
            return Some(candidate);
        }
        None
    }

    fn arm_scope_stops(
        &self,
        start: BlockId,
        stops: &BTreeSet<BlockId>,
        follow: Option<BlockId>,
        parent: &BTreeSet<BlockId>,
        ctx: &Ctx,
    ) -> BTreeSet<BlockId> {
        let mut out = BTreeSet::new();
        let mut pending = vec![start];
        while let Some(block) = pending.pop() {
            if Some(block) == follow
                || stops.contains(&block)
                || !parent.contains(&block)
                || out.contains(&block)
            {
                continue;
            }
            if block != start && self.boundary(block, ctx) {
                continue;
            }
            out.insert(block);
            if let Some(block) = self.cfg.block(block) {
                pending.extend(block.term.successors());
            }
        }
        out
    }

    fn external_targets(&self, blocks: &BTreeSet<BlockId>) -> BTreeSet<BlockId> {
        let mut external = BTreeSet::new();
        for block in blocks {
            if let Some(block) = self.cfg.block(*block) {
                for successor in block.term.successors() {
                    if !blocks.contains(&successor) {
                        external.insert(self.effective_target(successor));
                    }
                }
            }
        }
        external
    }

    /// Follow javac's empty `goto` trampolines (they carry one instruction and
    /// no statements). They appear for labeled `break`/`continue` and for a
    /// `for` loop's continue-to-update edge. Folding them here keeps the
    /// region tree free of statement-less blocks while preserving all work.
    fn effective_target(&self, target: BlockId) -> BlockId {
        let mut effective = target;
        let mut seen = BTreeSet::new();
        for _ in 0..8 {
            if !seen.insert(effective) || self.loop_by_header.contains_key(&effective) {
                break;
            }
            let Some(block) = self.cfg.block(effective) else {
                break;
            };
            if !block.trampoline {
                break;
            }
            let Term::Goto(next) = block.term else {
                break;
            };
            if next == effective {
                break;
            }
            effective = next;
        }
        effective
    }

    fn resolve_jump(&mut self, target: BlockId, _ctx: &Ctx) -> Result<RegionId, DiagError> {
        let already_escape = self.enclosing.iter().any(|enclosing| {
            enclosing.break_follow == Some(target) || enclosing.continue_header == Some(target)
        });
        let effective = if already_escape {
            target
        } else {
            self.effective_target(target)
        };
        if effective != target {
            for block in [target, effective] {
                if let Some(slot) = self.owned.get_mut(block.0 as usize) {
                    *slot = true;
                }
            }
        }
        let target = effective;
        for index in (0..self.enclosing.len()).rev() {
            if self.enclosing[index].break_follow == Some(target) {
                let need_label = self.enclosing[index + 1..]
                    .iter()
                    .any(|enclosing| enclosing.breakable);
                let label = if need_label {
                    Some(self.label_for(self.enclosing[index].node))
                } else {
                    None
                };
                self.escape_edges = self.escape_edges.saturating_add(1);
                return Ok(self.arena.push(Region::Break(label)));
            }
        }
        for index in (0..self.enclosing.len()).rev() {
            if self.enclosing[index].is_loop
                && self.enclosing[index].continue_header == Some(target)
            {
                let need_label = self.enclosing[index + 1..]
                    .iter()
                    .any(|enclosing| enclosing.is_loop);
                let label = if need_label {
                    Some(self.label_for(self.enclosing[index].node))
                } else {
                    None
                };
                self.escape_edges = self.escape_edges.saturating_add(1);
                return Ok(self.arena.push(Region::Continue(label)));
            }
        }
        Err(unsupported(format!(
            "edge to b{} cannot be expressed as break/continue",
            target.0
        )))
    }

    fn label_for(&mut self, node: RegionId) -> LabelId {
        if let Some(label) = self.labels.get(&node) {
            return *label;
        }
        let label = self.arena.labels.alloc();
        self.labels.insert(node, label);
        label
    }

    fn wrap_label(&mut self, content: RegionId) -> RegionId {
        match self.labels.get(&content).copied() {
            Some(label) => self.arena.push(Region::Labeled {
                label,
                body: content,
            }),
            None => content,
        }
    }
}

/// Natural loops stop at blocks that do not reach a latch, which drops the
/// tail of an early `return`/`throw` inside the loop (`if (c) return x;`).
/// Those tails are dominated by the loop header, cannot reach it again, end
/// only in method-terminating blocks, and live before the loop's unique exit;
/// folding them into the loop body keeps the `if` arm inside the loop region
/// instead of producing an unstructured edge. Shapes with several exits (or a
/// trampoline) stay untouched and are rejected as before.
fn extend_loop_exits(cfg: &Cfg, dominators: &[Option<BlockId>], loop_info: &mut NaturalLoop) {
    let mut external = BTreeSet::new();
    for block in &loop_info.blocks {
        if let Some(block) = cfg.block(*block) {
            for successor in block.term.successors() {
                if !loop_info.blocks.contains(&successor) {
                    external.insert(successor);
                }
            }
        }
    }
    // A `while` header names its follow directly even when the loop also has
    // an early-return tail (that tail is one of the external successors).
    let header_follow = cfg.block(loop_info.header).and_then(|block| {
        let Term::Branch {
            if_true, if_false, ..
        } = block.term
        else {
            return None;
        };
        let true_inside = loop_info.blocks.contains(&if_true);
        let false_inside = loop_info.blocks.contains(&if_false);
        match (true_inside, false_inside) {
            (true, false) => Some(if_false),
            (false, true) => Some(if_true),
            _ => None,
        }
    });
    let Some(follow) = header_follow.or_else(|| unique_external(&external)) else {
        return;
    };
    if cfg.block(follow).is_none_or(|block| block.trampoline) {
        return;
    }
    let reachable = analysis::reachable(cfg, loop_info.header);
    let extras: Vec<BlockId> = reachable
        .into_iter()
        .filter(|block| {
            *block != loop_info.header
                && !loop_info.blocks.contains(block)
                && dominates(dominators, loop_info.header, *block)
                && !dominates(dominators, follow, *block)
                && cfg.block(*block).is_some_and(|block| !block.trampoline)
                && terminal_only(cfg, *block)
        })
        .collect();
    loop_info.blocks.extend(extras);
}

fn dominates(dominators: &[Option<BlockId>], dominator: BlockId, block: BlockId) -> bool {
    let mut current = Some(block);
    let mut steps = 0usize;
    while let Some(node) = current {
        if node == dominator {
            return true;
        }
        steps = steps.saturating_add(1);
        if steps > dominators.len() {
            return false;
        }
        current = dominators.get(node.0 as usize).copied().flatten();
        if current == Some(node) {
            return false;
        }
    }
    false
}

fn terminal_only(cfg: &Cfg, start: BlockId) -> bool {
    let mut seen = BTreeSet::new();
    let mut pending = vec![start];
    while let Some(block) = pending.pop() {
        if !seen.insert(block) {
            return false;
        }
        let Some(block) = cfg.block(block) else {
            return false;
        };
        match block.term {
            Term::Return(_) | Term::Throw(_) => {}
            Term::Goto(_) | Term::Branch { .. } | Term::Switch { .. } => {
                pending.extend(block.term.successors());
            }
        }
    }
    true
}

/// Group the exception table into handler groups and validate the relations
/// ADR 0009 allows. Self-covering entries are dropped before grouping; a
/// handler whose entries disagree on the covered set or mix `Any` with typed
/// entries, and any pair whose covered sets partially overlap, is the one
/// construct no Java source can express (`TryOverlap`, exit 4).
fn handler_groups(
    cfg: &Cfg,
    normal: &BTreeSet<BlockId>,
    first: BlockId,
) -> Result<Vec<HandlerGroup>, DiagError> {
    let reachable = analysis::reachable(cfg, first);
    let normal: BTreeSet<BlockId> = normal.intersection(&reachable).copied().collect();
    let mut by_handler: Vec<(BlockId, Vec<usize>)> = Vec::new();
    for (index, range) in cfg.handlers.iter().enumerate() {
        let Some(handler_block) = cfg.block(range.handler) else {
            continue;
        };
        if range.start_pc <= handler_block.start_pc && handler_block.start_pc < range.end_pc {
            continue;
        }
        match by_handler
            .iter_mut()
            .find(|(handler, _)| *handler == range.handler)
        {
            Some((_, entries)) => entries.push(index),
            None => by_handler.push((range.handler, vec![index])),
        }
    }
    let mut groups: Vec<HandlerGroup> = Vec::with_capacity(by_handler.len());
    for (handler, entries) in by_handler {
        let mut any = false;
        // One union per catch kind: a multi-catch clause can only be one Java
        // clause when every type protects the same blocks.
        let mut by_kind: Vec<(Option<ClassRef>, BTreeSet<BlockId>)> = Vec::new();
        let mut min_start_pc = u32::MAX;
        for index in entries {
            let Some(range) = cfg.handlers.get(index) else {
                continue;
            };
            min_start_pc = min_start_pc.min(range.start_pc);
            match &range.catch.class {
                Some(_) => {}
                None => any = true,
            }
            let set: BTreeSet<BlockId> = normal
                .iter()
                .copied()
                .filter(|block| {
                    cfg.block(*block).is_some_and(|block| {
                        range.start_pc <= block.start_pc && block.start_pc < range.end_pc
                    })
                })
                .collect();
            match by_kind
                .iter_mut()
                .find(|(class, _)| *class == range.catch.class)
            {
                Some((_, covered)) => covered.extend(set),
                None => by_kind.push((range.catch.class.clone(), set)),
            }
        }
        if any && by_kind.iter().any(|(class, _)| class.is_some()) {
            return Err(try_overlap(format!(
                "handler b{} mixes catch_all and typed entries",
                handler.0
            )));
        }
        if by_kind.len() > 1 {
            let first = by_kind.first().map(|(_, covered)| covered.clone());
            if by_kind
                .iter()
                .any(|(_, covered)| Some(covered.clone()) != first)
            {
                return Err(try_overlap(format!(
                    "handler b{} protects different blocks per catch type",
                    handler.0
                )));
            }
        }
        let types: Vec<ClassRef> = if any {
            Vec::new()
        } else {
            by_kind
                .iter()
                .filter_map(|(class, _)| class.clone())
                .collect()
        };
        let mut covered = BTreeSet::new();
        for (_, set) in &by_kind {
            covered.extend(set.iter().copied());
        }
        let kinds = if any {
            CatchKinds::Any
        } else {
            CatchKinds::Types(types)
        };
        groups.push(HandlerGroup {
            handler,
            kinds,
            covered,
            min_start_pc,
        });
    }
    for left in 0..groups.len() {
        for right in left + 1..groups.len() {
            let a = &groups[left].covered;
            let b = &groups[right].covered;
            if a.is_disjoint(b) || a.is_subset(b) || b.is_subset(a) {
                continue;
            }
            return Err(try_overlap(format!(
                "handlers b{} and b{} partially overlap",
                groups[left].handler.0, groups[right].handler.0
            )));
        }
    }
    Ok(groups)
}

fn try_overlap(message: impl Into<String>) -> DiagError {
    DiagError::new(Stage::Structure, DiagCode::TryOverlap, message)
}

fn unique_external(external: &BTreeSet<BlockId>) -> Option<BlockId> {
    if external.len() == 1 {
        external.iter().next().copied()
    } else {
        None
    }
}

fn unsupported(message: impl Into<String>) -> DiagError {
    DiagError::new(Stage::Structure, DiagCode::UnsupportedBytecode, message)
}

#[cfg(test)]
mod tests {
    use smallvec::SmallVec;

    use super::*;
    use crate::ir::cfg::{Block, Term};
    use crate::ir::value::ValueId;

    fn block(id: u32, term: Term) -> Block {
        Block {
            id: BlockId(id),
            start_pc: id,
            end_pc: id + 1,
            instrs: id as usize..id as usize + 1,
            trampoline: false,
            stack_in: Vec::new(),
            term,
            succ: SmallVec::new(),
            pred: SmallVec::new(),
        }
    }

    fn branch(if_true: u32, if_false: u32) -> Term {
        Term::Branch {
            cond: ValueId(0),
            if_true: BlockId(if_true),
            if_false: BlockId(if_false),
        }
    }

    fn loop_region(arena: &RegionArena, header: u32) -> &Region {
        arena
            .regions
            .iter()
            .find(|region| {
                matches!(
                    region,
                    Region::Loop { header: actual, .. } if actual.0 == header
                )
            })
            .expect("loop region")
    }

    #[test]
    fn back_edge_to_a_dominating_branch_builds_a_while() {
        let blocks = vec![
            block(0, Term::Goto(BlockId(1))),
            block(1, branch(2, 5)),
            block(2, Term::Goto(BlockId(3))),
            block(3, Term::Goto(BlockId(1))),
            block(4, Term::Goto(BlockId(5))),
            block(5, Term::Return(None)),
            block(6, Term::Return(None)),
        ];
        let cfg = Cfg::new(blocks, Vec::new(), BlockId(0), BlockId(6));
        let output = structure(&cfg).expect("structure");
        match loop_region(&output.arena, 1) {
            Region::Loop {
                kind, follow, body, ..
            } => {
                assert_eq!(*kind, LoopKind::While);
                assert_eq!(*follow, Some(BlockId(5)));
                assert!(matches!(output.arena.get(*body), Some(Region::Seq(_))));
            }
            other => panic!("unexpected region: {other:?}"),
        }
        assert_eq!(output.stats.escape_edges, 0);
        assert_eq!(output.stats.labels, 0);
    }

    #[test]
    fn self_loop_header_is_a_do_while() {
        let blocks = vec![
            block(0, Term::Goto(BlockId(1))),
            block(1, branch(1, 2)),
            block(2, Term::Return(None)),
            block(3, Term::Return(None)),
        ];
        let cfg = Cfg::new(blocks, Vec::new(), BlockId(0), BlockId(3));
        let output = structure(&cfg).expect("structure");
        match loop_region(&output.arena, 1) {
            Region::Loop { kind, follow, .. } => {
                assert_eq!(*kind, LoopKind::DoWhile);
                assert_eq!(*follow, Some(BlockId(2)));
            }
            other => panic!("unexpected region: {other:?}"),
        }
    }

    #[test]
    fn unconditional_header_with_a_goto_latch_is_infinite() {
        let blocks = vec![
            block(0, Term::Goto(BlockId(1))),
            block(1, Term::Goto(BlockId(2))),
            block(2, branch(3, 5)),
            block(3, Term::Goto(BlockId(4))),
            block(4, Term::Goto(BlockId(1))),
            block(5, Term::Return(None)),
            block(6, Term::Return(None)),
        ];
        let cfg = Cfg::new(blocks, Vec::new(), BlockId(0), BlockId(6));
        let output = structure(&cfg).expect("structure");
        match loop_region(&output.arena, 1) {
            Region::Loop { kind, follow, .. } => {
                assert_eq!(*kind, LoopKind::Infinite);
                assert_eq!(*follow, Some(BlockId(5)));
            }
            other => panic!("unexpected region: {other:?}"),
        }
        assert!(output
            .arena
            .regions
            .iter()
            .any(|region| matches!(region, Region::Break(None))));
        assert_eq!(output.stats.escape_edges, 2);
    }

    fn if_regions(arena: &RegionArena) -> Vec<&Region> {
        arena
            .regions
            .iter()
            .filter(|region| matches!(region, Region::If { .. }))
            .collect()
    }

    #[test]
    fn diamond_uses_the_merge_as_follow() {
        let blocks = vec![
            block(0, Term::Goto(BlockId(1))),
            block(1, branch(2, 3)),
            block(2, Term::Goto(BlockId(4))),
            block(3, Term::Goto(BlockId(4))),
            block(4, Term::Return(None)),
            block(5, Term::Return(None)),
        ];
        let cfg = Cfg::new(blocks, Vec::new(), BlockId(0), BlockId(5));
        let output = structure(&cfg).expect("structure");
        let regions = if_regions(&output.arena);
        assert_eq!(regions.len(), 1);
        match regions[0] {
            Region::If {
                branch,
                then_,
                else_,
                follow,
            } => {
                assert_eq!(*branch, BlockId(1));
                assert_eq!(*follow, Some(BlockId(4)));
                assert!(else_.is_some());
                assert_ne!(*then_, else_.expect("else"));
            }
            other => panic!("unexpected region: {other:?}"),
        }
    }

    #[test]
    fn no_else_branch_uses_the_other_side_as_then() {
        let blocks = vec![
            block(0, Term::Goto(BlockId(1))),
            block(1, branch(4, 2)),
            block(2, Term::Goto(BlockId(4))),
            block(3, Term::Return(None)),
            block(4, Term::Return(None)),
            block(5, Term::Return(None)),
        ];
        let cfg = Cfg::new(blocks, Vec::new(), BlockId(0), BlockId(5));
        let output = structure(&cfg).expect("structure");
        let regions = if_regions(&output.arena);
        assert_eq!(regions.len(), 1);
        match regions[0] {
            Region::If {
                then_,
                else_,
                follow,
                ..
            } => {
                assert_eq!(*follow, Some(BlockId(4)));
                assert!(else_.is_none());
                assert!(output.arena.get(*then_).is_some());
            }
            other => panic!("unexpected region: {other:?}"),
        }
    }

    #[test]
    fn terminating_arms_have_no_follow() {
        let blocks = vec![
            block(0, Term::Goto(BlockId(1))),
            block(1, branch(2, 3)),
            block(2, Term::Return(None)),
            block(3, Term::Return(None)),
            block(4, Term::Return(None)),
        ];
        let cfg = Cfg::new(blocks, Vec::new(), BlockId(0), BlockId(4));
        let output = structure(&cfg).expect("structure");
        let regions = if_regions(&output.arena);
        assert_eq!(regions.len(), 1);
        match regions[0] {
            Region::If { follow, .. } => assert_eq!(*follow, None),
            other => panic!("unexpected region: {other:?}"),
        }
    }

    fn switch(key: u32, cases: &[(i32, u32)], default: u32) -> Term {
        Term::Switch {
            key: ValueId(key),
            cases: cases
                .iter()
                .map(|(key, block)| (*key, BlockId(*block)))
                .collect(),
            default: BlockId(default),
        }
    }

    fn switch_regions(arena: &RegionArena) -> Vec<&Region> {
        arena
            .regions
            .iter()
            .filter(|region| matches!(region, Region::Switch { .. }))
            .collect()
    }

    #[test]
    fn switch_cases_sort_by_key_and_keep_the_local_follow() {
        let blocks = vec![
            block(0, Term::Goto(BlockId(1))),
            block(1, switch(0, &[(1, 3), (0, 2)], 4)),
            block(2, Term::Goto(BlockId(5))),
            block(3, Term::Goto(BlockId(5))),
            block(4, Term::Goto(BlockId(5))),
            block(5, Term::Return(None)),
            block(6, Term::Return(None)),
        ];
        let cfg = Cfg::new(blocks, Vec::new(), BlockId(0), BlockId(6));
        let output = structure(&cfg).expect("structure");
        let regions = switch_regions(&output.arena);
        assert_eq!(regions.len(), 1);
        match regions[0] {
            Region::Switch {
                header,
                cases,
                default,
                follow,
            } => {
                assert_eq!(*header, BlockId(1));
                assert_eq!(*follow, Some(BlockId(5)));
                assert!(default.is_some());
                let keys: Vec<i32> = cases.iter().map(|(key, _)| *key).collect();
                assert_eq!(keys, vec![0, 1], "cases must be sorted by key");
                assert_ne!(cases[0].1, cases[1].1, "distinct targets, distinct regions");
            }
            other => panic!("unexpected region: {other:?}"),
        }
    }

    #[test]
    fn shared_switch_target_keeps_one_region_for_both_keys() {
        let blocks = vec![
            block(0, Term::Goto(BlockId(1))),
            block(1, switch(0, &[(0, 2), (1, 2)], 4)),
            block(2, Term::Goto(BlockId(4))),
            block(3, Term::Return(None)),
            block(4, Term::Return(None)),
            block(5, Term::Return(None)),
        ];
        let cfg = Cfg::new(blocks, Vec::new(), BlockId(0), BlockId(5));
        let output = structure(&cfg).expect("structure");
        let regions = switch_regions(&output.arena);
        assert_eq!(regions.len(), 1);
        match regions[0] {
            Region::Switch { cases, default, .. } => {
                assert_eq!(cases.len(), 2);
                assert_eq!(cases[0].1, cases[1].1);
                assert!(default.is_none(), "default target equals the follow");
            }
            other => panic!("unexpected region: {other:?}"),
        }
    }

    #[test]
    fn case_target_equal_to_follow_is_a_break_leaf() {
        let blocks = vec![
            block(0, Term::Goto(BlockId(1))),
            block(1, switch(0, &[(0, 4)], 3)),
            block(2, Term::Return(None)),
            block(3, Term::Goto(BlockId(4))),
            block(4, Term::Return(None)),
            block(5, Term::Return(None)),
        ];
        let cfg = Cfg::new(blocks, Vec::new(), BlockId(0), BlockId(5));
        let output = structure(&cfg).expect("structure");
        let regions = switch_regions(&output.arena);
        assert_eq!(regions.len(), 1);
        match regions[0] {
            Region::Switch {
                cases,
                default,
                follow,
                ..
            } => {
                assert_eq!(*follow, Some(BlockId(4)));
                assert_eq!(cases.len(), 1);
                assert!(
                    matches!(output.arena.get(cases[0].1), Some(Region::Break(None))),
                    "an empty case is a Break leaf"
                );
                let default = *default.as_ref().expect("default body");
                assert_eq!(output.arena.entry(default), Some(BlockId(3)));
            }
            other => panic!("unexpected region: {other:?}"),
        }
    }

    #[test]
    fn switch_target_beyond_follow_is_repaired_by_bounded_copy() {
        // The case body jumps past the enclosing if's follow. D clones the
        // join that caused the double entry instead of inventing an if-chain.
        let blocks = vec![
            block(0, Term::Goto(BlockId(1))),
            block(1, branch(2, 4)),
            block(2, switch(0, &[(0, 6)], 4)),
            block(3, Term::Return(None)),
            block(4, Term::Goto(BlockId(5))),
            block(5, Term::Return(None)),
            block(6, Term::Goto(BlockId(5))),
        ];
        let cfg = Cfg::new(blocks, Vec::new(), BlockId(0), BlockId(3));
        let output = structure(&cfg).expect("D repairs the switch boundary");
        assert_eq!(output.stats.fallback_level, FallbackLevel::Duplication);
        assert_eq!(output.stats.copied_blocks, 1);
        assert_eq!(output.stats.dispatchers, 0);
    }

    #[test]
    fn zero_struct_depth_falls_back_to_a_dispatcher() {
        let cfg = Cfg::new(
            vec![
                block(0, Term::Goto(BlockId(1))),
                block(1, branch(2, 3)),
                block(2, Term::Return(None)),
                block(3, Term::Return(None)),
                block(4, Term::Return(None)),
            ],
            Vec::new(),
            BlockId(0),
            BlockId(4),
        );
        let budget = Budget {
            max_struct_depth: 0,
            ..Budget::default()
        };
        let output = structure_with(&cfg, &ValueArena::default(), &budget, &[])
            .expect("handler-free dispatcher");
        assert_eq!(output.stats.fallback_level, FallbackLevel::Dispatcher);
        assert_eq!(output.stats.dispatchers, 1);
        assert_eq!(
            output.stats.reasons,
            vec![(DiagCode::StructDepthExceeded, 1)]
        );
        assert!(matches!(
            output.arena.regions.last(),
            Some(Region::Dispatch { .. })
        ));
        let codes: Vec<DiagCode> = output.diags.iter().map(|diag| diag.code).collect();
        assert_eq!(codes, vec![DiagCode::StructDepthExceeded]);
    }

    #[test]
    fn zero_struct_depth_with_handlers_is_unsound() {
        use crate::ir::cfg::{CatchKind, ExceptionRange};
        let cfg = Cfg::new(
            vec![
                block(0, Term::Goto(BlockId(1))),
                block(1, Term::Return(None)),
                block(2, Term::Return(None)),
                block(3, Term::Return(None)),
            ],
            vec![ExceptionRange {
                start_pc: 1,
                end_pc: 2,
                handler: BlockId(2),
                catch: CatchKind {
                    class: Some(ClassRef::new("java/lang/RuntimeException")),
                },
            }],
            BlockId(0),
            BlockId(3),
        );
        let budget = Budget {
            max_struct_depth: 0,
            ..Budget::default()
        };
        let failure = structure_with(&cfg, &ValueArena::default(), &budget, &[])
            .expect_err("dispatcher must not drop handlers");
        assert_eq!(failure.error.code, DiagCode::StructDispatchUnsound);
        assert_eq!(failure.error.stage, Stage::Structure);
        let codes: Vec<DiagCode> = failure.diags.iter().map(|diag| diag.code).collect();
        assert_eq!(codes, vec![DiagCode::StructDepthExceeded]);
    }

    #[test]
    fn block_hard_limit_is_method_too_large() {
        let cfg = Cfg::new(
            vec![
                block(0, Term::Goto(BlockId(1))),
                block(1, branch(2, 3)),
                block(2, Term::Return(None)),
                block(3, Term::Return(None)),
                block(4, Term::Return(None)),
            ],
            Vec::new(),
            BlockId(0),
            BlockId(4),
        );
        let budget = Budget {
            max_blocks_per_method: 4,
            ..Budget::default()
        };
        let failure =
            structure_with(&cfg, &ValueArena::default(), &budget, &[]).expect_err("hard limit");
        assert_eq!(failure.error.code, DiagCode::MethodTooLarge);
    }

    #[test]
    fn visit_and_work_exhaustion_fall_back_with_their_reason() {
        let cfg = Cfg::new(
            vec![
                block(0, Term::Goto(BlockId(1))),
                block(1, Term::Return(None)),
                block(2, Term::Return(None)),
            ],
            Vec::new(),
            BlockId(0),
            BlockId(2),
        );
        let no_visits = Budget {
            visit_base: 0,
            visit_per_block: 0,
            ..Budget::default()
        };
        let output = structure_with(&cfg, &ValueArena::default(), &no_visits, &[])
            .expect("dispatcher after visit exhaustion");
        assert_eq!(
            output.stats.reasons,
            vec![(DiagCode::StructVisitExceeded, 1)]
        );

        let no_work = Budget {
            work_base: 0,
            work_per_block: 0,
            ..Budget::default()
        };
        let output = structure_with(&cfg, &ValueArena::default(), &no_work, &[])
            .expect("dispatcher after work exhaustion");
        assert_eq!(
            output.stats.reasons,
            vec![(DiagCode::StructWorkExceeded, 1)]
        );
    }

    #[test]
    fn non_phi_slot_rejects_copy_and_falls_back_to_dispatcher() {
        use crate::ir::table::TypeTable;
        use crate::ir::value::{EffectMask, Value, ValueOp};
        let mut blocks = vec![
            block(0, Term::Goto(BlockId(1))),
            block(1, branch(2, 4)),
            block(2, switch(0, &[(0, 6)], 4)),
            block(3, Term::Return(None)),
            block(4, Term::Goto(BlockId(5))),
            block(5, Term::Return(None)),
            block(6, Term::Goto(BlockId(5))),
        ];
        let mut types = TypeTable::default();
        let ty = types.add_resolved(crate::model::TypeRef::int());
        let mut values = ValueArena::default();
        let condition = values.push(Value {
            op: ValueOp::Const(crate::model::Constant::Int(0)),
            args: smallvec::SmallVec::new(),
            ty,
            bci: 1,
            def_block: BlockId(1),
            effects: EffectMask::PURE,
        });
        blocks[2].stack_in = vec![condition];
        let cfg = Cfg::new(blocks, Vec::new(), BlockId(0), BlockId(3));
        let output = structure_with(&cfg, &values, &Budget::default(), &[])
            .expect("dispatcher after rejected copy");
        assert_eq!(output.stats.fallback_level, FallbackLevel::Dispatcher);
        assert_eq!(output.stats.reasons, vec![(DiagCode::CopyRejected, 1)]);
        assert_eq!(output.stats.copied_blocks, 0);
        assert!(output
            .diags
            .iter()
            .any(|diag| diag.code == DiagCode::CopyRejected));
    }

    #[test]
    fn equal_branch_targets_degrade_to_seq() {
        let blocks = vec![
            block(0, Term::Goto(BlockId(1))),
            block(1, branch(2, 2)),
            block(2, Term::Return(None)),
            block(3, Term::Return(None)),
        ];
        let cfg = Cfg::new(blocks, Vec::new(), BlockId(0), BlockId(3));
        let output = structure(&cfg).expect("structure");
        assert!(if_regions(&output.arena).is_empty());
        let root = output.arena.regions.last().expect("root");
        assert!(matches!(root, Region::Seq(_)));
    }
}
