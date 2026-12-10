//! CFG -> Region. Branching milestone: a diamond/no-else `If` with a local
//! join chosen from the immediate post-dominator and capped by the enclosing
//! region's exit. Loops, switches, tries and the D/S fallbacks own later
//! tickets; shapes outside this ticket's surface are rejected explicitly.

use std::collections::BTreeSet;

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
    };
    let mut path = BTreeSet::new();
    let (root, _) = structurer.region(first, cfg.exit, &mut path)?;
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
}

impl<'a> Structurer<'a> {
    fn region(
        &mut self,
        entry: BlockId,
        boundary: BlockId,
        path: &mut BTreeSet<BlockId>,
    ) -> Result<(RegionId, Option<BlockId>), DiagError> {
        let mut children = Vec::new();
        let mut current = entry;
        loop {
            if current == boundary || current == self.cfg.exit {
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
                    children.push(self.arena.push(Region::Block(current)));
                    break;
                }
                Term::Goto(target) => {
                    children.push(self.arena.push(Region::Block(current)));
                    if target == boundary || target == self.cfg.exit {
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
                        children.push(self.arena.push(Region::Block(current)));
                        if if_true == boundary || if_true == self.cfg.exit {
                            break;
                        }
                        self.check_forward(current, if_true, boundary)?;
                        current = if_true;
                        continue;
                    }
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
            }
        }
        let id = self.arena.push(Region::Seq(children));
        Ok((id, None))
    }

    fn arm(&mut self, target: BlockId, boundary: BlockId) -> Result<RegionId, DiagError> {
        if target == boundary || target == self.cfg.exit {
            return Err(unsupported("if arm is empty after follow selection"));
        }
        let mut path = BTreeSet::new();
        let (region, _) = self.region(target, boundary, &mut path)?;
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
