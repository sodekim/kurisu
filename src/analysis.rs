//! Deterministic analyses: def-use, dominators and post-dominators.
//!
//! `idom`/`ipdom` use Cooper-Harvey-Kennedy over a reverse-postorder walk.
//! Both are computed once per method by `structure`; loops, SCCs and `split`
//! arrive with the loop milestone.

use std::collections::{BTreeMap, BTreeSet};

use crate::ir::cfg::{BlockId, Cfg, Term};
use crate::ir::value::{ValueArena, ValueId};

/// Recompute `uses` from value arguments, terminators, stack-in slots and any
/// extra references owned by the stage (for example constructor-head args).
pub(crate) fn compute_uses(cfg: &Cfg, values: &ValueArena, extra: &[ValueId]) -> Vec<u32> {
    let mut uses = vec![0u32; values.values.len()];
    let mut add = |value: ValueId| {
        if let Some(slot) = uses.get_mut(value.0 as usize) {
            *slot = slot.saturating_add(1);
        }
    };
    for value in &values.values {
        for arg in &value.args {
            add(*arg);
        }
        if let crate::ir::value::ValueOp::Phi(args) = &value.op {
            for (_, arg) in args {
                add(*arg);
            }
        }
    }
    for block in &cfg.blocks {
        match &block.term {
            Term::Return(Some(value))
            | Term::Throw(value)
            | Term::Branch { cond: value, .. }
            | Term::Switch { key: value, .. } => add(*value),
            Term::Goto(_) | Term::Return(None) => {}
        }
        for value in &block.stack_in {
            add(*value);
        }
    }
    for value in extra {
        add(*value);
    }
    uses
}

/// Immediate dominator of every block, indexed by `BlockId`. The entry maps to
/// itself; blocks unreachable from the entry map to `None`.
#[allow(dead_code)] // used by the structure tests and later loop analysis
pub(crate) fn idom(cfg: &Cfg) -> Vec<Option<BlockId>> {
    let mut successors: Vec<Vec<BlockId>> = vec![Vec::new(); cfg.blocks.len()];
    for block in &cfg.blocks {
        if let Some(slot) = successors.get_mut(block.id.0 as usize) {
            *slot = block.term.successors().to_vec();
        }
    }
    dominators(cfg.blocks.len(), cfg.entry, &successors)
}

/// Immediate post-dominator of every block. Return/throw blocks are connected
/// to the virtual exit in this analysis view (IR contract §3.4 invariant 4).
pub(crate) fn ipdom(cfg: &Cfg) -> Vec<Option<BlockId>> {
    let mut predecessors: Vec<Vec<BlockId>> = vec![Vec::new(); cfg.blocks.len()];
    for block in &cfg.blocks {
        let successors = block.term.successors();
        if successors.is_empty() {
            if block.id != cfg.exit {
                if let Some(slot) = predecessors.get_mut(cfg.exit.0 as usize) {
                    slot.push(block.id);
                }
            }
        } else {
            for successor in successors {
                if let Some(slot) = predecessors.get_mut(successor.0 as usize) {
                    slot.push(block.id);
                }
            }
        }
    }
    dominators(cfg.blocks.len(), cfg.exit, &predecessors)
}

/// Cooper-Harvey-Kennedy. `edges[b]` lists the successors of `b` in the graph
/// whose root is `root`; for post-dominators the caller passes the reversed
/// edge table.
fn dominators(nodes: usize, root: BlockId, edges: &[Vec<BlockId>]) -> Vec<Option<BlockId>> {
    let mut visited = vec![false; nodes];
    let mut postorder = Vec::with_capacity(nodes);
    let mut stack: Vec<(BlockId, usize)> = vec![(root, 0)];
    visited[root.0 as usize] = true;
    while let Some((block, child)) = stack.pop() {
        let list = edges
            .get(block.0 as usize)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        if let Some(successor) = list.get(child) {
            stack.push((block, child + 1));
            if !visited[successor.0 as usize] {
                visited[successor.0 as usize] = true;
                stack.push((*successor, 0));
            }
        } else {
            postorder.push(block);
        }
    }
    let mut order = vec![usize::MAX; nodes];
    for (index, block) in postorder.iter().enumerate() {
        if let Some(slot) = order.get_mut(block.0 as usize) {
            *slot = index;
        }
    }
    let mut predecessors: Vec<Vec<BlockId>> = vec![Vec::new(); nodes];
    for (parent, list) in edges.iter().enumerate() {
        for child in list {
            if let Some(slot) = predecessors.get_mut(child.0 as usize) {
                slot.push(BlockId(parent as u32));
            }
        }
    }
    let mut dominator = vec![None; nodes];
    if let Some(slot) = dominator.get_mut(root.0 as usize) {
        *slot = Some(root);
    }
    let rpo: Vec<BlockId> = postorder.into_iter().rev().collect();
    let mut changed = true;
    while changed {
        changed = false;
        for block in &rpo {
            if *block == root {
                continue;
            }
            let mut new_dominator: Option<BlockId> = None;
            for pred in predecessors
                .get(block.0 as usize)
                .map(Vec::as_slice)
                .unwrap_or(&[])
            {
                if dominator[pred.0 as usize].is_none() {
                    continue;
                }
                new_dominator = Some(match new_dominator {
                    None => *pred,
                    Some(current) => intersect(current, *pred, &dominator, &order),
                });
            }
            if let Some(new_dominator) = new_dominator {
                if dominator[block.0 as usize] != Some(new_dominator) {
                    dominator[block.0 as usize] = Some(new_dominator);
                    changed = true;
                }
            }
        }
    }
    dominator
}

fn intersect(
    mut left: BlockId,
    mut right: BlockId,
    dominator: &[Option<BlockId>],
    order: &[usize],
) -> BlockId {
    while left != right {
        while order[left.0 as usize] < order[right.0 as usize] {
            match dominator[left.0 as usize] {
                Some(next) if next != left => left = next,
                _ => return left,
            }
        }
        while order[right.0 as usize] < order[left.0 as usize] {
            match dominator[right.0 as usize] {
                Some(next) if next != right => right = next,
                _ => return right,
            }
        }
    }
    left
}

/// A natural loop: one header and every back edge that targets it.
#[derive(Clone, Debug)]
pub(crate) struct NaturalLoop {
    pub header: BlockId,
    pub latches: Vec<BlockId>,
    pub blocks: BTreeSet<BlockId>,
    /// Number of immediate-dominator steps from the method entry; outer loops
    /// sort before inner loops.
    pub depth: usize,
}

/// Natural loops over normal control flow. A back edge `latch -> header` is
/// only accepted when `header` dominates `latch`; the body is the set of
/// blocks dominated by the header that can reach a latch. Loops are keyed by
/// header and ordered by header domination depth.
pub(crate) fn natural_loops(cfg: &Cfg) -> Vec<NaturalLoop> {
    let dominators = idom(cfg);
    let mut latches: BTreeMap<BlockId, BTreeSet<BlockId>> = BTreeMap::new();
    for block in &cfg.blocks {
        for successor in block.term.successors() {
            if dominates(&dominators, successor, block.id) {
                latches.entry(successor).or_default().insert(block.id);
            }
        }
    }

    let mut loops = Vec::new();
    for (header, latch_set) in latches {
        let latches: Vec<BlockId> = latch_set.into_iter().collect();
        let mut body = BTreeSet::new();
        body.insert(header);
        // Walk predecessors from the latches, but never past the header: a
        // path that re-enters through the header is not part of this loop.
        let mut pending: Vec<BlockId> = latches.clone();
        while let Some(block) = pending.pop() {
            if block == header || !body.insert(block) {
                continue;
            }
            if !dominates(&dominators, header, block) {
                continue;
            }
            if let Some(block) = cfg.block(block) {
                pending.extend(block.pred.iter().copied());
            }
        }
        loops.push(NaturalLoop {
            header,
            latches,
            blocks: body,
            depth: dominator_depth(&dominators, header),
        });
    }
    loops.sort_by_key(|natural| (natural.depth, natural.header));
    loops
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

fn dominator_depth(dominators: &[Option<BlockId>], block: BlockId) -> usize {
    let mut depth = 0usize;
    let mut current = dominators.get(block.0 as usize).copied().flatten();
    let mut steps = 0usize;
    while let Some(node) = current {
        if node == block || steps > dominators.len() {
            break;
        }
        depth = depth.saturating_add(1);
        steps = steps.saturating_add(1);
        current = dominators.get(node.0 as usize).copied().flatten();
    }
    depth
}

/// Blocks reachable from `start` over normal control flow. Used by `structure`
/// to keep each arm inside its own region.
#[allow(dead_code)]
pub(crate) fn reachable(cfg: &Cfg, start: BlockId) -> BTreeSet<BlockId> {
    let mut seen = BTreeSet::new();
    let mut pending = vec![start];
    while let Some(block) = pending.pop() {
        if !seen.insert(block) {
            continue;
        }
        if let Some(block) = cfg.block(block) {
            pending.extend(block.term.successors());
        }
    }
    seen
}

#[cfg(test)]
mod tests {
    use smallvec::SmallVec;

    use super::*;
    use crate::ir::cfg::{Block, Term};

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

    fn diamond() -> Cfg {
        let blocks = vec![
            block(0, Term::Goto(BlockId(1))),
            block(
                1,
                Term::Branch {
                    cond: ValueId(0),
                    if_true: BlockId(2),
                    if_false: BlockId(3),
                },
            ),
            block(2, Term::Goto(BlockId(4))),
            block(3, Term::Goto(BlockId(4))),
            block(4, Term::Return(None)),
            block(5, Term::Return(None)),
        ];
        Cfg::new(blocks, Vec::new(), BlockId(0), BlockId(5))
    }

    #[test]
    fn uses_count_branch_conditions_phi_args_and_stack_slots() {
        use crate::ir::table::TypeTable;
        use crate::ir::value::{EffectMask, Value, ValueOp};
        let cfg = diamond();
        let mut types = TypeTable::default();
        let ty = types.add_resolved(crate::model::TypeRef::int());
        let mut arena = ValueArena::default();
        let condition = arena.push(Value {
            op: ValueOp::Const(crate::model::Constant::Int(0)),
            args: SmallVec::new(),
            ty,
            bci: 0,
            def_block: BlockId(1),
            effects: EffectMask::PURE,
        });
        let incoming = arena.push(Value {
            op: ValueOp::Const(crate::model::Constant::Int(1)),
            args: SmallVec::new(),
            ty,
            bci: 0,
            def_block: BlockId(2),
            effects: EffectMask::PURE,
        });
        let phi = arena.push(Value {
            op: ValueOp::Phi(vec![(BlockId(2), incoming)]),
            args: SmallVec::new(),
            ty,
            bci: 4,
            def_block: BlockId(4),
            effects: EffectMask::PURE,
        });
        let uses = compute_uses(&cfg, &arena, &[]);
        assert_eq!(uses[condition.0 as usize], 1);
        assert_eq!(uses[incoming.0 as usize], 1);
        assert_eq!(uses[phi.0 as usize], 0);
    }

    #[test]
    fn cooper_harvey_kennedy_finds_diamond_joins() {
        let cfg = diamond();
        let idoms = idom(&cfg);
        assert_eq!(idoms[1], Some(BlockId(0)));
        assert_eq!(idoms[2], Some(BlockId(1)));
        assert_eq!(idoms[3], Some(BlockId(1)));
        assert_eq!(idoms[4], Some(BlockId(1)));
        let postdom = ipdom(&cfg);
        assert_eq!(postdom[1], Some(BlockId(4)));
        assert_eq!(postdom[2], Some(BlockId(4)));
        assert_eq!(postdom[3], Some(BlockId(4)));
        assert_eq!(postdom[4], Some(BlockId(5)));
    }

    #[test]
    fn returning_arms_postdominate_to_the_virtual_exit() {
        let blocks = vec![
            block(0, Term::Goto(BlockId(1))),
            block(
                1,
                Term::Branch {
                    cond: ValueId(0),
                    if_true: BlockId(2),
                    if_false: BlockId(3),
                },
            ),
            block(2, Term::Return(None)),
            block(3, Term::Return(None)),
            block(4, Term::Return(None)),
        ];
        let cfg = Cfg::new(blocks, Vec::new(), BlockId(0), BlockId(4));
        let postdom = ipdom(&cfg);
        assert_eq!(postdom[1], Some(BlockId(4)));
    }

    #[test]
    fn natural_loop_body_stops_at_the_header() {
        let blocks = vec![
            block(0, Term::Goto(BlockId(1))),
            block(1, branch_term(2, 5)),
            block(2, Term::Goto(BlockId(3))),
            block(3, Term::Goto(BlockId(4))),
            block(4, Term::Goto(BlockId(1))),
            block(5, Term::Return(None)),
            block(6, Term::Return(None)),
        ];
        let cfg = Cfg::new(blocks, Vec::new(), BlockId(0), BlockId(6));
        let loops = natural_loops(&cfg);
        assert_eq!(loops.len(), 1);
        assert_eq!(loops[0].header, BlockId(1));
        assert_eq!(loops[0].latches, vec![BlockId(4)]);
        let body: Vec<u32> = loops[0].blocks.iter().map(|block| block.0).collect();
        assert_eq!(body, vec![1, 2, 3, 4]);
    }

    #[test]
    fn nested_loop_bodies_do_not_swallow_outer_latches() {
        let blocks = vec![
            block(0, Term::Goto(BlockId(1))),
            block(1, branch_term(2, 8)),
            block(2, Term::Goto(BlockId(3))),
            block(3, branch_term(4, 6)),
            block(4, Term::Goto(BlockId(5))),
            block(5, Term::Goto(BlockId(3))),
            block(6, Term::Goto(BlockId(7))),
            block(7, Term::Goto(BlockId(1))),
            block(8, Term::Return(None)),
            block(9, Term::Return(None)),
        ];
        let cfg = Cfg::new(blocks, Vec::new(), BlockId(0), BlockId(9));
        let loops = natural_loops(&cfg);
        assert_eq!(loops.len(), 2);
        let outer = loops
            .iter()
            .find(|natural| natural.header == BlockId(1))
            .expect("outer loop");
        assert!(outer.blocks.contains(&BlockId(7)));
        let inner = loops
            .iter()
            .find(|natural| natural.header == BlockId(3))
            .expect("inner loop");
        assert!(!inner.blocks.contains(&BlockId(7)));
        assert_eq!(
            inner.blocks.iter().map(|block| block.0).collect::<Vec<_>>(),
            vec![3, 4, 5]
        );
    }

    fn branch_term(if_true: u32, if_false: u32) -> Term {
        Term::Branch {
            cond: ValueId(0),
            if_true: BlockId(if_true),
            if_false: BlockId(if_false),
        }
    }
}
