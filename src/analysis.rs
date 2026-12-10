//! Deterministic analyses: def-use, dominators and post-dominators.
//!
//! `idom`/`ipdom` use Cooper-Harvey-Kennedy over a reverse-postorder walk.
//! Both are computed once per method by `structure`; `split` is the bounded
//! copy transform (D) that structure applies before falling back to a
//! dispatcher.

use std::collections::{BTreeMap, BTreeSet};

use crate::ir::cfg::{BlockId, Cfg, Term};
use crate::ir::value::{ValueArena, ValueId, ValueOp};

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

/// One bounded-copy request: clone `target` and redirect the incoming edge
/// from `from` to the clone (ADR 0010).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SplitRequest {
    pub target: BlockId,
    pub from: BlockId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SplitReject {
    /// A value defined in the cloned block feeds a successor's non-Phi stack
    /// slot; v0.1 refuses that shape instead of rebuilding local SSA.
    NonPhiSlot,
    /// The requested predecessor does not actually enter the target.
    MissingEdge,
    /// Virtual block, handler entry or an exception-range boundary.
    Filtered,
}

#[derive(Clone, Debug)]
#[allow(dead_code)] // `clone`/`clone_of` are asserted by the D unit tests
pub(crate) struct SplitOutcome {
    pub cfg: Cfg,
    pub values: ValueArena,
    pub clone: BlockId,
    pub clone_of: Vec<Option<ValueId>>,
}

/// Clone `request.target` plus every value it defines and redirect the edge
/// `request.from -> target` to the clone. The clone's terminator uses the
/// cloned values; successor `Phi`s gain one `(clone, clone_of(value))` entry.
/// Non-Phi successor slots fed from inside the block are rejected (ADR 0010).
pub(crate) fn split(
    cfg: &Cfg,
    values: &ValueArena,
    request: SplitRequest,
    extra_uses: &[ValueId],
) -> Result<SplitOutcome, SplitReject> {
    let Some(target_block) = cfg.block(request.target) else {
        return Err(SplitReject::Filtered);
    };
    if request.target == cfg.entry
        || request.target == cfg.exit
        || !target_block.pred.contains(&request.from)
    {
        return Err(SplitReject::MissingEdge);
    }
    if cfg
        .handlers
        .iter()
        .any(|range| range.handler == request.target)
    {
        return Err(SplitReject::Filtered);
    }
    if cfg.handlers.iter().any(|range| {
        range.start_pc == target_block.start_pc
            || range.start_pc == target_block.end_pc
            || range.end_pc == target_block.start_pc
            || range.end_pc == target_block.end_pc
    }) {
        return Err(SplitReject::Filtered);
    }
    if target_block.stack_in.iter().any(|value| {
        values
            .get(*value)
            .is_some_and(|value| matches!(value.op, ValueOp::Phi(_)))
    }) {
        return Err(SplitReject::Filtered);
    }
    for successor in target_block.term.successors() {
        let Some(successor_block) = cfg.block(successor) else {
            return Err(SplitReject::Filtered);
        };
        for slot in &successor_block.stack_in {
            let Some(value) = values.get(*slot) else {
                return Err(SplitReject::Filtered);
            };
            if value.def_block == request.target && !matches!(value.op, ValueOp::Phi(_)) {
                return Err(SplitReject::NonPhiSlot);
            }
        }
    }

    let target_index = request.target.0 as usize;
    let old_to_new: Vec<BlockId> = (0..cfg.blocks.len())
        .map(|index| {
            let shift = usize::from(index > target_index);
            BlockId((index + shift) as u32)
        })
        .collect();
    let clone = BlockId((target_index + 1) as u32);

    let target_values: Vec<usize> = values
        .values
        .iter()
        .enumerate()
        .filter(|(_, value)| value.def_block == request.target)
        .map(|(index, _)| index)
        .collect();
    let first_clone = values.values.len() as u32;
    let mut clone_of: Vec<Option<ValueId>> = vec![None; values.values.len()];
    for (offset, index) in target_values.iter().enumerate() {
        clone_of[*index] = Some(ValueId(first_clone + offset as u32));
    }
    let clone_value = |value: ValueId| -> ValueId {
        clone_of
            .get(value.0 as usize)
            .copied()
            .flatten()
            .unwrap_or(value)
    };

    let mut new_values = values.clone();
    for index in &target_values {
        let original = &values.values[*index];
        let mut cloned = original.clone();
        cloned.def_block = request.target;
        cloned.args = original.args.iter().map(|arg| clone_value(*arg)).collect();
        if let ValueOp::Phi(args) = &original.op {
            cloned.op = ValueOp::Phi(
                args.iter()
                    .map(|(pred, value)| (*pred, clone_value(*value)))
                    .collect(),
            );
        }
        new_values.values.push(cloned);
        new_values.uses.push(0);
    }

    let mut new_blocks = Vec::with_capacity(cfg.blocks.len() + 1);
    for (index, block) in cfg.blocks.iter().enumerate() {
        let mut mapped = block.clone();
        mapped.id = old_to_new[index];
        let is_target = block.id == request.target;
        let is_from = block.id == request.from;
        let value_map = if is_target {
            Some(clone_of.as_slice())
        } else {
            None
        };
        mapped.term = remap_term(&block.term, &old_to_new, value_map);
        if is_from {
            redirect_term(&mut mapped.term, request.target, clone);
        }
        new_blocks.push(mapped);
        if is_target {
            let mut cloned = block.clone();
            cloned.id = clone;
            cloned.term = remap_term(&block.term, &old_to_new, Some(&clone_of));
            new_blocks.push(cloned);
        }
    }

    let original_count = values.values.len();
    for (index, value) in new_values.values.iter_mut().enumerate() {
        if index >= original_count {
            value.def_block = clone;
        } else if let Some(mapped) = old_to_new.get(value.def_block.0 as usize) {
            value.def_block = *mapped;
        }
        if let ValueOp::Phi(args) = &mut value.op {
            for (pred, _) in args {
                if let Some(mapped) = old_to_new.get(pred.0 as usize) {
                    *pred = *mapped;
                }
            }
        }
    }

    // Successor Phis gain the clone's incoming entry. This happens after the
    // block-id remap so the new predecessor id is not mapped twice.
    for successor in target_block.term.successors() {
        let Some(successor_block) = cfg.block(successor) else {
            continue;
        };
        for slot in &successor_block.stack_in {
            let Some(value) = new_values.values.get_mut(slot.0 as usize) else {
                continue;
            };
            let ValueOp::Phi(args) = &mut value.op else {
                continue;
            };
            let Some((_, incoming)) = args
                .iter()
                .find(|(pred, _)| *pred == request.target)
                .copied()
            else {
                continue;
            };
            args.push((clone, clone_value(incoming)));
        }
    }

    let handlers = cfg
        .handlers
        .iter()
        .map(|range| {
            let mut mapped = range.clone();
            mapped.handler = old_to_new[range.handler.0 as usize];
            mapped
        })
        .collect();
    let entry = old_to_new[cfg.entry.0 as usize];
    let exit = old_to_new[cfg.exit.0 as usize];
    let new_cfg = Cfg::new(new_blocks, handlers, entry, exit);
    new_values.uses = compute_uses(&new_cfg, &new_values, extra_uses);
    Ok(SplitOutcome {
        cfg: new_cfg,
        values: new_values,
        clone,
        clone_of,
    })
}

fn remap_term(term: &Term, blocks: &[BlockId], values: Option<&[Option<ValueId>]>) -> Term {
    let map_value = |value: ValueId| -> ValueId {
        values
            .and_then(|map| map.get(value.0 as usize))
            .copied()
            .flatten()
            .unwrap_or(value)
    };
    let map_block =
        |block: BlockId| -> BlockId { blocks.get(block.0 as usize).copied().unwrap_or(block) };
    match term {
        Term::Goto(target) => Term::Goto(map_block(*target)),
        Term::Branch {
            cond,
            if_true,
            if_false,
        } => Term::Branch {
            cond: map_value(*cond),
            if_true: map_block(*if_true),
            if_false: map_block(*if_false),
        },
        Term::Switch {
            key,
            cases,
            default,
        } => Term::Switch {
            key: map_value(*key),
            cases: cases
                .iter()
                .map(|(key, target)| (*key, map_block(*target)))
                .collect(),
            default: map_block(*default),
        },
        Term::Return(value) => Term::Return(value.map(map_value)),
        Term::Throw(value) => Term::Throw(map_value(*value)),
    }
}

fn redirect_term(term: &mut Term, target: BlockId, clone: BlockId) {
    let redirect = |block: &mut BlockId| {
        if *block == target {
            *block = clone;
        }
    };
    match term {
        Term::Goto(block) => redirect(block),
        Term::Branch {
            if_true, if_false, ..
        } => {
            redirect(if_true);
            redirect(if_false);
        }
        Term::Switch { cases, default, .. } => {
            for (_, block) in cases {
                redirect(block);
            }
            redirect(default);
        }
        Term::Return(_) | Term::Throw(_) => {}
    }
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

    fn value(
        op: crate::ir::value::ValueOp,
        args: Vec<ValueId>,
        ty: crate::ir::table::TypeVarId,
        bci: u32,
        def_block: BlockId,
    ) -> crate::ir::value::Value {
        use crate::ir::value::{EffectMask, Value};
        Value {
            op,
            args: args.into_iter().collect(),
            ty,
            bci,
            def_block,
            effects: EffectMask::PURE,
        }
    }

    #[test]
    fn split_clones_values_and_patches_successor_phi() {
        use crate::ir::table::TypeTable;
        use crate::ir::value::ValueOp;
        let blocks = vec![
            block(0, Term::Goto(BlockId(1))),
            block(1, branch_term(2, 3)),
            block(2, Term::Goto(BlockId(4))),
            block(3, Term::Goto(BlockId(4))),
            block(4, Term::Return(None)),
        ];
        let cfg = Cfg::new(blocks, Vec::new(), BlockId(0), BlockId(4));
        let mut types = TypeTable::default();
        let ty = types.add_resolved(crate::model::TypeRef::int());
        let mut values = ValueArena::default();
        let cond = values.push(value(
            ValueOp::Const(crate::model::Constant::Int(0)),
            Vec::new(),
            ty,
            1,
            BlockId(1),
        ));
        let left = values.push(value(
            ValueOp::Const(crate::model::Constant::Int(1)),
            Vec::new(),
            ty,
            2,
            BlockId(2),
        ));
        let left_use = values.push(value(
            ValueOp::BinOp(crate::model::BinOpKind::Add),
            vec![left],
            ty,
            2,
            BlockId(2),
        ));
        let right = values.push(value(
            ValueOp::Const(crate::model::Constant::Int(2)),
            Vec::new(),
            ty,
            3,
            BlockId(3),
        ));
        let phi = values.push(value(
            ValueOp::Phi(vec![(BlockId(2), left_use), (BlockId(3), right)]),
            Vec::new(),
            ty,
            4,
            BlockId(4),
        ));
        let mut cfg = cfg;
        cfg.blocks[1].term = Term::Branch {
            cond,
            if_true: BlockId(2),
            if_false: BlockId(3),
        };
        cfg.blocks[4].stack_in = vec![phi];
        let cfg = Cfg::new(cfg.blocks, Vec::new(), BlockId(0), BlockId(4));
        let outcome = split(
            &cfg,
            &values,
            SplitRequest {
                target: BlockId(2),
                from: BlockId(1),
            },
            &[],
        )
        .expect("split");
        let clone = outcome.clone;
        assert_eq!(
            outcome.cfg.block(BlockId(2)).map(|block| block.start_pc),
            Some(2)
        );
        assert_eq!(
            outcome.cfg.block(clone).map(|block| block.start_pc),
            Some(2)
        );
        let cloned_left = outcome.clone_of[left.0 as usize].expect("value clone");
        let cloned_use = outcome.clone_of[left_use.0 as usize].expect("value clone");
        assert_eq!(
            outcome.values.get(cloned_left).map(|value| value.def_block),
            Some(clone)
        );
        assert_eq!(
            outcome.values.get(cloned_use).map(|value| value.def_block),
            Some(clone)
        );
        assert_eq!(
            outcome
                .values
                .get(cloned_use)
                .map(|value| value.args.as_slice().to_vec()),
            Some(vec![cloned_left])
        );
        let Term::Goto(target) = outcome.cfg.block(clone).expect("clone").term else {
            panic!("clone term");
        };
        assert_eq!(
            outcome.cfg.block(target).map(|block| block.start_pc),
            Some(4)
        );
        let ValueOp::Phi(args) = &outcome.values.get(phi).expect("successor phi").op else {
            panic!("phi");
        };
        assert!(args.contains(&(clone, cloned_use)));
        assert_eq!(
            outcome
                .cfg
                .block(BlockId(1))
                .expect("branch")
                .term
                .successors()
                .as_slice(),
            &[clone, BlockId(4)]
        );
    }

    #[test]
    fn split_rejects_non_phi_successor_slot_from_the_block() {
        use crate::ir::table::TypeTable;
        use crate::ir::value::ValueOp;
        let mut blocks = vec![
            block(0, Term::Goto(BlockId(1))),
            block(1, Term::Goto(BlockId(2))),
            block(2, Term::Goto(BlockId(3))),
            block(3, Term::Return(None)),
        ];
        let mut types = TypeTable::default();
        let ty = types.add_resolved(crate::model::TypeRef::int());
        let mut values = ValueArena::default();
        let defined = values.push(value(
            ValueOp::Const(crate::model::Constant::Int(1)),
            Vec::new(),
            ty,
            2,
            BlockId(2),
        ));
        blocks[3].stack_in = vec![defined];
        let cfg = Cfg::new(blocks, Vec::new(), BlockId(0), BlockId(3));
        let error = split(
            &cfg,
            &values,
            SplitRequest {
                target: BlockId(2),
                from: BlockId(1),
            },
            &[],
        )
        .expect_err("non-phi slot must reject");
        assert_eq!(error, SplitReject::NonPhiSlot);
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
