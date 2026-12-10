//! CFG -> Region. Branching milestone: a diamond/no-else `If` with a local
//! join chosen from the immediate post-dominator and capped by the enclosing
//! region's exit, plus `tableswitch`/`lookupswitch` as `Region::Switch`.
//! Loops, tries and the D/S fallbacks own later tickets; shapes outside this
//! surface are rejected explicitly instead of being approximated.

use std::collections::{BTreeMap, BTreeSet};

use crate::analysis;
use crate::diag::{DiagCode, DiagError, FallbackLevel, Stage, StructureStats};
use crate::ir::cfg::{BlockId, Cfg, Term};
use crate::ir::{Region, RegionArena, RegionId};

#[derive(Clone, Debug)]
pub(crate) struct StructureOutput {
    pub arena: RegionArena,
    pub stats: StructureStats,
}

pub(crate) fn structure(cfg: &Cfg) -> Result<StructureOutput, DiagError> {
    let postdom = analysis::ipdom(cfg);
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
    let mut structurer = Structurer {
        cfg,
        postdom: &postdom,
        arena: RegionArena::default(),
        claimed: BTreeSet::new(),
        allow_duplicates: false,
    };
    let mut path = BTreeSet::new();
    let (root, _) = structurer.region(first, cfg.exit, &BTreeSet::new(), &mut path)?;
    if !matches!(structurer.arena.get(root), Some(Region::Seq(_))) {
        structurer.arena.push(Region::Seq(vec![root]));
    }
    let stats = StructureStats {
        blocks: cfg.blocks.len().saturating_sub(2) as u32,
        regions: structurer.arena.regions.len() as u32,
        labels: structurer.arena.labels.next,
        escape_edges: 0,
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

struct Structurer<'a> {
    cfg: &'a Cfg,
    postdom: &'a [Option<BlockId>],
    arena: RegionArena,
    /// Blocks already placed in the region tree. Re-entering one is a jump
    /// into another region's interior, which only D/S can express; stopping
    /// there keeps the region block sets disjoint (IR contract §4.2 #3).
    claimed: BTreeSet<BlockId>,
    /// Set while structuring an `If` arm: arms get their own `if` blocks, so
    /// both may hold a copy of a block javac shares between them (a reused
    /// `return`/`throw` tail, an `||` guard body). Switch case bodies share
    /// one Java block scope and never get this exemption.
    allow_duplicates: bool,
}

impl<'a> Structurer<'a> {
    fn region(
        &mut self,
        entry: BlockId,
        boundary: BlockId,
        stops: &BTreeSet<BlockId>,
        path: &mut BTreeSet<BlockId>,
    ) -> Result<(RegionId, Option<BlockId>), DiagError> {
        let mut children = Vec::new();
        let mut current = entry;
        loop {
            if current == boundary || current == self.cfg.exit || stops.contains(&current) {
                break;
            }
            if self.claimed.contains(&current) {
                if children.is_empty() {
                    return Err(unsupported(format!(
                        "region entry b{} was already placed (D/S boundary, #37)",
                        current.0
                    )));
                }
                break;
            }
            let block = self.cfg.block(current).ok_or_else(|| {
                unsupported(format!("region references missing block b{}", current.0))
            })?;
            if !path.insert(current) {
                return Err(unsupported(format!(
                    "control-flow cycle through block b{} (loops are not supported yet)",
                    current.0
                )));
            }
            if boundary != self.cfg.exit {
                let boundary_pc = self
                    .cfg
                    .block(boundary)
                    .map(|block| block.start_pc)
                    .unwrap_or(u32::MAX);
                if block.start_pc >= boundary_pc {
                    return Err(unsupported(format!(
                        "block b{} escapes its region",
                        current.0
                    )));
                }
            }
            match block.term.clone() {
                Term::Return(_) | Term::Throw(_) => {
                    self.claim(current, &mut children);
                    break;
                }
                Term::Goto(target) => {
                    self.claim(current, &mut children);
                    if target == boundary
                        || target == self.cfg.exit
                        || stops.contains(&target)
                        || self.claimed.contains(&target)
                    {
                        break;
                    }
                    self.check_forward(current, target, boundary)?;
                    current = target;
                }
                Term::Branch {
                    if_true, if_false, ..
                } => {
                    if if_true == if_false {
                        // Degenerate branch: no condition, keep the block's
                        // values and continue as a Seq (IR contract §4.2 #4).
                        self.claim(current, &mut children);
                        if if_true == boundary
                            || if_true == self.cfg.exit
                            || stops.contains(&if_true)
                            || self.claimed.contains(&if_true)
                        {
                            break;
                        }
                        self.check_forward(current, if_true, boundary)?;
                        current = if_true;
                        continue;
                    }
                    // The If region owns the branch block; `convert` emits it
                    // from `Region::If.branch`, so it must not be a Block child
                    // here (only marked to keep block sets disjoint).
                    self.claimed.insert(current);
                    let follow = self.follow(current, boundary)?;
                    let arm_boundary = follow.unwrap_or(boundary);
                    let (then_target, else_target) =
                        self.arms(if_true, if_false, follow, arm_boundary)?;
                    let then_ = self.arm(then_target, arm_boundary)?;
                    let else_ = match else_target {
                        Some(target) => Some(self.arm(target, arm_boundary)?),
                        None => None,
                    };
                    children.push(self.arena.push(Region::If {
                        branch: current,
                        then_,
                        else_,
                        follow,
                    }));
                    if let Some(follow) = follow {
                        if follow == boundary || follow == self.cfg.exit {
                            break;
                        }
                        current = follow;
                    } else {
                        break;
                    }
                }
                Term::Switch {
                    key: _,
                    cases,
                    default,
                } => {
                    let (region, follow) = self.switch(current, boundary, &cases, default)?;
                    children.push(region);
                    match follow {
                        Some(follow) if follow != boundary && follow != self.cfg.exit => {
                            current = follow
                        }
                        _ => break,
                    }
                }
            }
        }
        let id = self.arena.push(Region::Seq(children));
        Ok((id, None))
    }

    /// `Region::Switch` plus its follow. Every case/default target must close
    /// inside the switch's follow; otherwise the region is rejected at the
    /// (not yet implemented) D/S boundary of #37 instead of an invented
    /// if-chain (ADR 0003, spec §5.4).
    fn switch(
        &mut self,
        header: BlockId,
        boundary: BlockId,
        cases: &[(i32, BlockId)],
        default: BlockId,
    ) -> Result<(RegionId, Option<BlockId>), DiagError> {
        let header_block = self
            .cfg
            .block(header)
            .ok_or_else(|| unsupported("missing switch header block"))?;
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
        // The switch region owns the header block; claiming it also stops a
        // case body that jumps back to it instead of recursing forever.
        self.claimed.insert(header);
        let (stop, follow) = self.switch_stop(header, boundary, &bodies)?;
        let stop_pc = if stop == self.cfg.exit {
            u32::MAX
        } else {
            self.cfg
                .block(stop)
                .map(|block| block.start_pc)
                .unwrap_or(u32::MAX)
        };
        for body in &bodies {
            if *body == stop {
                continue;
            }
            if *body == boundary || *body == self.cfg.exit {
                return Err(unsupported(format!(
                    "switch target b{} leaves the switch region (D/S boundary, #37)",
                    body.0
                )));
            }
            let body_block = self
                .cfg
                .block(*body)
                .ok_or_else(|| unsupported("missing switch target block"))?;
            if body_block.start_pc <= header_block.start_pc {
                return Err(unsupported(format!(
                    "backward switch target b{} (loops are not supported yet)",
                    body.0
                )));
            }
            if body_block.start_pc > stop_pc {
                return Err(unsupported(format!(
                    "switch target b{} cannot close inside follow b{} (D/S boundary, #37)",
                    body.0, stop.0
                )));
            }
        }
        let mut arms: BTreeMap<BlockId, RegionId> = BTreeMap::new();
        for body in &bodies {
            if *body == stop {
                arms.insert(*body, self.arena.push(Region::Break(None)));
                continue;
            }
            let arm_stops: BTreeSet<BlockId> = bodies
                .iter()
                .copied()
                .filter(|other| other != body && *other != stop)
                .collect();
            let mut path = BTreeSet::new();
            let saved = self.allow_duplicates;
            self.allow_duplicates = false;
            let result = self.region(*body, stop, &arm_stops, &mut path);
            self.allow_duplicates = saved;
            let (region, _) = result?;
            arms.insert(*body, region);
        }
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
        let default_region = if default == stop {
            None
        } else {
            Some(
                *arms
                    .get(&default)
                    .ok_or_else(|| unsupported("switch default has no region"))?,
            )
        };
        let id = self.arena.push(Region::Switch {
            header,
            cases: sorted,
            default: default_region,
            follow,
        });
        Ok((id, follow))
    }

    /// Where control continues after the switch, plus the stored follow.
    ///
    /// `ipdom(header)` is the first choice. When some case bodies `return` or
    /// `throw`, the immediate post-dominator is the virtual exit and the real
    /// join is only visible as the common normal exit of the case bodies; that
    /// is probed (a throwaway structuring pass) before falling back to the
    /// enclosing region cap.
    fn switch_stop(
        &mut self,
        header: BlockId,
        boundary: BlockId,
        bodies: &[BlockId],
    ) -> Result<(BlockId, Option<BlockId>), DiagError> {
        let candidate = self.postdom.get(header.0 as usize).copied().flatten();
        if let Some(candidate) = candidate {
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
            if candidate != self.cfg.exit
                && candidate != header
                && candidate_pc > header_pc
                && candidate_pc <= boundary_pc
            {
                return Ok((candidate, Some(candidate)));
            }
        }
        if let Some(candidate) = self.probe_follow(header, boundary, bodies)? {
            return Ok((candidate, Some(candidate)));
        }
        if boundary == self.cfg.exit {
            Ok((self.cfg.exit, None))
        } else {
            Ok((boundary, Some(boundary)))
        }
    }

    /// Structure the case bodies with the enclosing cap and return the block
    /// they all leave into, if they agree on exactly one. The pass is
    /// throwaway: its regions and block claims are rolled back so the real
    /// structuring restarts from a clean arena.
    fn probe_follow(
        &mut self,
        header: BlockId,
        boundary: BlockId,
        bodies: &[BlockId],
    ) -> Result<Option<BlockId>, DiagError> {
        let regions_mark = self.arena.regions.len();
        let claimed_mark = self.claimed.clone();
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
            let mut path = BTreeSet::new();
            let saved = self.allow_duplicates;
            self.allow_duplicates = false;
            let probed = self.region(*body, boundary, &arm_stops, &mut path);
            self.allow_duplicates = saved;
            match probed {
                Ok((region, _)) => match self.arena.exits(self.cfg, region) {
                    Ok(exits) => collected.extend(exits),
                    Err(_) => failed = true,
                },
                Err(_) => failed = true,
            }
        }
        self.arena.regions.truncate(regions_mark);
        self.claimed = claimed_mark;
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

    fn claim(&mut self, block: BlockId, children: &mut Vec<RegionId>) {
        if !self.allow_duplicates {
            self.claimed.insert(block);
        }
        children.push(self.arena.push(Region::Block(block)));
    }

    fn arm(&mut self, target: BlockId, boundary: BlockId) -> Result<RegionId, DiagError> {
        if target == boundary || target == self.cfg.exit {
            return Err(unsupported("if arm is empty after follow selection"));
        }
        let mut path = BTreeSet::new();
        let saved = self.allow_duplicates;
        self.allow_duplicates = true;
        let result = self.region(target, boundary, &BTreeSet::new(), &mut path);
        self.allow_duplicates = saved;
        let (region, _) = result?;
        Ok(region)
    }

    fn follow(&self, branch: BlockId, boundary: BlockId) -> Result<Option<BlockId>, DiagError> {
        let Some(candidate) = self.postdom.get(branch.0 as usize).copied().flatten() else {
            return Ok(None);
        };
        let Some(block) = self.cfg.block(branch) else {
            return Err(unsupported("missing branch block"));
        };
        if candidate == boundary || candidate == self.cfg.exit || candidate == branch {
            return Ok(None);
        }
        let candidate_block = self
            .cfg
            .block(candidate)
            .ok_or_else(|| unsupported("missing follow block"))?;
        if candidate_block.start_pc <= block.start_pc {
            return Err(unsupported(format!(
                "if follow b{} is not a forward join",
                candidate.0
            )));
        }
        let boundary_pc = if boundary == self.cfg.exit {
            u32::MAX
        } else {
            self.cfg
                .block(boundary)
                .map(|block| block.start_pc)
                .unwrap_or(0)
        };
        if candidate_block.start_pc > boundary_pc {
            // Capped by the region exit: the enclosing region continues after
            // this If, so the arm boundary is the cap rather than the global
            // post-dominator.
            return Ok(None);
        }
        Ok(Some(candidate))
    }

    fn arms(
        &self,
        if_true: BlockId,
        if_false: BlockId,
        follow: Option<BlockId>,
        arm_boundary: BlockId,
    ) -> Result<(BlockId, Option<BlockId>), DiagError> {
        if let Some(follow) = follow {
            if follow == if_true {
                return Ok((if_false, None));
            }
            if follow == if_false {
                return Ok((if_true, None));
            }
            return Ok((if_true, Some(if_false)));
        }
        if if_true == arm_boundary {
            return Ok((if_false, None));
        }
        if if_false == arm_boundary {
            return Ok((if_true, None));
        }
        Ok((if_true, Some(if_false)))
    }

    fn check_forward(
        &self,
        from: BlockId,
        target: BlockId,
        boundary: BlockId,
    ) -> Result<(), DiagError> {
        let from_block = self
            .cfg
            .block(from)
            .ok_or_else(|| unsupported("missing source block"))?;
        let target_block = self
            .cfg
            .block(target)
            .ok_or_else(|| unsupported("missing target block"))?;
        if target_block.start_pc <= from_block.start_pc {
            return Err(unsupported(format!(
                "backward edge b{} -> b{} (loops are not supported yet)",
                from.0, target.0
            )));
        }
        let boundary_pc = if boundary == self.cfg.exit {
            u32::MAX
        } else {
            self.cfg
                .block(boundary)
                .map(|block| block.start_pc)
                .unwrap_or(0)
        };
        if target_block.start_pc > boundary_pc {
            return Err(unsupported(format!(
                "edge b{} -> b{} leaves the current region",
                from.0, target.0
            )));
        }
        Ok(())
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
    fn switch_target_beyond_follow_is_rejected_not_rewritten_as_if_chain() {
        // The case body jumps past the enclosing if's follow: only D/S can
        // express that edge (#37), so `structure` must reject it instead of
        // inventing an if-chain.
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
        let error = structure(&cfg).expect_err("unclosable switch target");
        assert_eq!(error.code, DiagCode::UnsupportedBytecode);
        assert_eq!(error.stage, Stage::Structure);
        assert!(
            error.message.contains("D/S boundary"),
            "the rejection must name the D/S boundary it hands off to: {}",
            error.message
        );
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
