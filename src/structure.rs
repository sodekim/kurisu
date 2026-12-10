//! CFG -> Region. This milestone adds natural loops (`While`/`DoWhile`/
//! `Infinite`) and structured escapes E (labeled `break`/`continue`). `Switch`,
//! `Try`, copying D and dispatcher S own later tickets; a shape this pass cannot
//! close is rejected explicitly instead of being lowered to wrong code.

use std::collections::{BTreeMap, BTreeSet};

use crate::analysis::{self, NaturalLoop};
use crate::diag::{DiagCode, DiagError, FallbackLevel, Stage, StructureStats};
use crate::ir::cfg::{BlockId, Cfg, Term};
use crate::ir::region::LoopKind;
use crate::ir::{LabelId, Region, RegionArena, RegionId};

#[derive(Clone, Debug)]
pub(crate) struct StructureOutput {
    pub arena: RegionArena,
    pub stats: StructureStats,
}

pub(crate) fn structure(cfg: &Cfg) -> Result<StructureOutput, DiagError> {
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
    let natural = analysis::natural_loops(cfg);
    let mut by_header = BTreeMap::new();
    for (index, natural) in natural.iter().enumerate() {
        by_header.insert(natural.header, index);
    }
    let mut root_scope = analysis::reachable(cfg, first);
    root_scope.remove(&cfg.exit);
    let postdom = analysis::ipdom(cfg);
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
    })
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
    /// DoWhile/Infinite body starts at the header; do not rebuild that loop.
    own_header: Option<BlockId>,
    /// The DoWhile condition block is part of the body but its branch is the
    /// loop condition, not an If.
    do_latch: Option<BlockId>,
    key: usize,
}

impl Ctx {
    fn root(scope: BTreeSet<BlockId>) -> Ctx {
        Ctx {
            scope,
            stop: None,
            stop_kind: StopKind::RegionEnd,
            own_header: None,
            do_latch: None,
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
}

impl<'a> Structurer<'a> {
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
        let mut elems = Vec::new();
        let mut current = entry;
        loop {
            if Some(current) == ctx.stop || current == self.cfg.exit {
                break;
            }
            if Some(current) == ctx.do_latch {
                elems.push(self.block_node(current, ctx.key)?);
                break;
            }
            if !ctx.scope.contains(&current) {
                let jump = self.resolve_jump(current, ctx)?;
                elems.push(jump);
                break;
            }
            if Some(current) != ctx.own_header {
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
                    if Some(target) == ctx.stop {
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
                        if Some(if_true) == ctx.stop || if_true == self.cfg.exit {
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
            });
        candidate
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
        if target == self.cfg.exit {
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
            own_header: None,
            do_latch: None,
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
        _ctx: &Ctx,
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
                        own_header: None,
                        do_latch: None,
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
                    own_header: Some(header),
                    do_latch: Some(latch),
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
                    own_header: Some(header),
                    do_latch: None,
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
}
