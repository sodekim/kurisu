//! IR-A construction for straight-line methods.

use smallvec::SmallVec;

use crate::diag::{Budget, DiagCode};
use crate::ir::cfg::{Block, BlockId, CatchKind, Cfg, ExceptionRange, Term};
use crate::ir::table::{TypeTable, TypeVarId, VarInfo, VarTable};
use crate::ir::value::{
    CtorHead, CtorTarget, EffectMask, InvokeKind, LocalId, Value, ValueArena, ValueId, ValueOp,
};
use crate::model::{
    AccessFlags, BinOpKind, ClassFile, ClassRef, CmpKind, CodeView, Constant, Instr, Instruction,
    MethodInfo, Primitive, TypeRef,
};

#[derive(Clone, Debug)]
pub(crate) struct LiftOutput {
    pub cfg: Cfg,
    pub values: ValueArena,
    pub types: TypeTable,
    pub vars: VarTable,
    pub ctor_head: Option<CtorHead>,
    pub diags: Vec<crate::diag::DiagError>,
}

#[derive(Clone, Debug)]
pub(crate) struct LiftError {
    pub code: DiagCode,
    pub bci: Option<u32>,
    pub message: String,
    pub ctor_head: Option<CtorHead>,
}

impl LiftError {
    fn new(code: DiagCode, bci: Option<u32>, message: impl Into<String>) -> Self {
        Self {
            code,
            bci,
            message: message.into(),
            ctor_head: None,
        }
    }

    fn with_head(mut self, head: &Option<CtorHead>) -> Self {
        self.ctor_head = head.clone();
        self
    }
}

pub(crate) fn lift(
    class: &ClassFile,
    method: &MethodInfo,
    budget: &Budget,
) -> Result<LiftOutput, LiftError> {
    let Some(code) = &method.code else {
        return Err(LiftError::new(
            DiagCode::UnsupportedBytecode,
            None,
            "method has no Code attribute",
        ));
    };
    if code.code_len > budget.max_method_bytes {
        return Err(LiftError::new(
            DiagCode::MethodTooLarge,
            None,
            format!(
                "code length {} exceeds max_method_bytes {}",
                code.code_len, budget.max_method_bytes
            ),
        ));
    }

    let plan = plan_blocks(code)?;
    let mut lifter = Lifter::new(
        class,
        method,
        code,
        plan.pc_to_block.clone(),
        plan.instr_ranges.clone(),
        plan.loop_headers.clone(),
    );
    let initial_local = lifter.initial_local.clone();
    let mut ctor_head = None;
    let block_count = plan.blocks.len() + 2;
    lifter.block_entry_locals = vec![None; block_count];
    let mut block_entry_locals = vec![None; block_count];
    let mut blocks: Vec<Option<Block>> = vec![None; block_count];
    let mut incoming: Vec<Vec<Incoming>> = (0..block_count).map(|_| Vec::new()).collect();

    if plan.blocks.is_empty() {
        return Err(LiftError::new(
            DiagCode::UnsupportedBytecode,
            None,
            "method has no reachable code",
        ));
    }
    blocks[0] = Some(Block {
        id: BlockId(0),
        start_pc: 0,
        end_pc: 0,
        instrs: 0..0,
        trampoline: false,
        stack_in: Vec::new(),
        term: Term::Goto(BlockId(1)),
        succ: SmallVec::new(),
        pred: SmallVec::new(),
    });
    blocks[block_count - 1] = Some(Block {
        id: BlockId(block_count as u32 - 1),
        start_pc: code.code_len,
        end_pc: code.code_len,
        instrs: code.instrs.len()..code.instrs.len(),
        trampoline: false,
        stack_in: Vec::new(),
        term: Term::Return(None),
        succ: SmallVec::new(),
        pred: SmallVec::new(),
    });

    for (index, planned) in plan.blocks.iter().enumerate() {
        let block_id = BlockId(index as u32 + 1);
        let (entry_stack, entry_locals) = if index == 0 {
            (Vec::new(), initial_local.clone())
        } else if plan.handler_entry.get(index).is_some_and(Option::is_some) {
            let catch = plan.handler_entry.get(index).cloned().flatten().flatten();
            match lifter.handler_entry(block_id, planned.start_pc, &incoming[index], catch) {
                Ok(entry) => entry,
                Err(error) => return Err(error.with_head(&ctor_head)),
            }
        } else {
            match lifter.build_entry(block_id, planned.start_pc, &incoming[index]) {
                Ok(entry) => entry,
                Err(error) => return Err(error.with_head(&ctor_head)),
            }
        };
        block_entry_locals[block_id.0 as usize] = Some(entry_locals.clone());
        lifter.block_entry_locals = block_entry_locals.clone();
        let outgoing = match lifter.simulate(
            block_id,
            planned.end_pc,
            &plan.instr_ranges[index + 1],
            entry_stack,
            entry_locals,
            &mut ctor_head,
        ) {
            Ok(outgoing) => outgoing,
            Err(error) => return Err(error.with_head(&ctor_head)),
        };
        let succ = outgoing.term.successors();
        blocks[index + 1] = Some(Block {
            id: block_id,
            start_pc: planned.start_pc,
            end_pc: planned.end_pc,
            instrs: plan.instr_ranges[index + 1].clone(),
            trampoline: planned.trampoline,
            stack_in: outgoing.stack_in,
            term: outgoing.term,
            succ: SmallVec::new(),
            pred: SmallVec::new(),
        });
        for successor in succ {
            let slot = (successor.0 as usize).saturating_sub(1);
            if let Some(entry) = incoming.get_mut(slot) {
                entry.push(Incoming {
                    pred: block_id,
                    stack: outgoing.stack.clone(),
                    locals: outgoing.locals.clone(),
                });
            }
        }
        // Exception edges: every covered block contributes its outgoing local
        // state to the handler entry. The stack is replaced by the caught
        // exception in `handler_entry`.
        for handler in plan.covered_by.get(index).map(Vec::as_slice).unwrap_or(&[]) {
            let slot = (handler.0 as usize).saturating_sub(1);
            if let Some(entry) = incoming.get_mut(slot) {
                entry.push(Incoming {
                    pred: block_id,
                    stack: Vec::new(),
                    locals: outgoing.locals.clone(),
                });
            }
        }
    }

    let blocks = blocks
        .into_iter()
        .map(|block| {
            block.ok_or_else(|| {
                LiftError::new(
                    DiagCode::UnsupportedBytecode,
                    None,
                    "control-flow graph left a reachable block unresolved",
                )
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let cfg = Cfg::new(
        blocks,
        plan.handlers.clone(),
        BlockId(0),
        BlockId(block_count as u32 - 1),
    );
    lifter.recompute_uses(&cfg, ctor_head.as_ref());
    // No `cmp` result may survive: `condition_value` folds each one into the
    // branch that reads it, so a remaining use means the int sign is stored,
    // returned or passed on. Source has no expression for it (and `a < b`
    // is a boolean, not the `-1/0/1` the bytecode produces), so the method is
    // refused instead of printing an illegal comparison.
    let escaping = (0..lifter.values.values.len()).find(|index| {
        matches!(lifter.values.values[*index].op, ValueOp::Cmp { .. })
            && lifter.values.uses.get(*index).copied().unwrap_or(0) > 0
    });
    if let Some(index) = escaping {
        let bci = lifter.values.values[index].bci;
        return Err(LiftError::new(
            DiagCode::UnsupportedBytecode,
            Some(bci),
            "comparison result escapes a branch",
        )
        .with_head(&ctor_head));
    }
    Ok(LiftOutput {
        cfg,
        values: lifter.values,
        types: lifter.types,
        vars: lifter.vars,
        ctor_head,
        diags: lifter.diags,
    })
}

struct Incoming {
    pred: BlockId,
    stack: Vec<ValueId>,
    locals: Vec<Option<LocalId>>,
}

struct Outgoing {
    term: Term,
    stack: Vec<ValueId>,
    locals: Vec<Option<LocalId>>,
    stack_in: Vec<ValueId>,
}

struct PlannedBlock {
    start_pc: u32,
    end_pc: u32,
    trampoline: bool,
}

struct BlockPlan {
    blocks: Vec<PlannedBlock>,
    pc_to_block: std::collections::BTreeMap<u32, BlockId>,
    instr_ranges: Vec<std::ops::Range<usize>>,
    /// Innermost natural-loop header for each planned block, indexed like
    /// `blocks` (planned block `i` is `BlockId(i + 1)`).
    loop_headers: Vec<Option<BlockId>>,
    /// `Some(catch_type)` marks an exception handler entry block; the inner
    /// `None` is a `catch_all` handler. Indexed like `blocks`.
    handler_entry: Vec<Option<Option<ClassRef>>>,
    /// Handler blocks whose protected range covers each planned block.
    covered_by: Vec<Vec<BlockId>>,
    /// The exception table, in table order, with handler pcs mapped to blocks.
    handlers: Vec<ExceptionRange>,
}

fn plan_blocks(code: &CodeView) -> Result<BlockPlan, LiftError> {
    if code.instrs.is_empty() {
        return Err(LiftError::new(
            DiagCode::UnsupportedBytecode,
            None,
            "method has an empty instruction list",
        ));
    }
    let instr_index: std::collections::BTreeMap<u32, usize> = code
        .instrs
        .iter()
        .enumerate()
        .map(|(index, instruction)| (instruction.pc, index))
        .collect();
    let mut leaders: std::collections::BTreeSet<u32> = std::collections::BTreeSet::new();
    leaders.insert(0);
    for instruction in &code.instrs {
        let next_pc = instruction.pc.saturating_add(instruction.len);
        match &instruction.op {
            Instr::Branch { target, .. } | Instr::Goto(target) => {
                let target = u32::try_from(*target).map_err(|_| {
                    LiftError::new(
                        DiagCode::UnsupportedBytecode,
                        Some(instruction.pc),
                        "negative branch offset",
                    )
                })?;
                leaders.insert(target);
                if next_pc < code.code_len {
                    leaders.insert(next_pc);
                }
            }
            Instr::Switch(table) => {
                for (_, target) in &table.cases {
                    let target = u32::try_from(*target).map_err(|_| {
                        LiftError::new(
                            DiagCode::UnsupportedBytecode,
                            Some(instruction.pc),
                            "negative switch offset",
                        )
                    })?;
                    leaders.insert(target);
                }
                let default = u32::try_from(table.default).map_err(|_| {
                    LiftError::new(
                        DiagCode::UnsupportedBytecode,
                        Some(instruction.pc),
                        "negative switch offset",
                    )
                })?;
                leaders.insert(default);
                if next_pc < code.code_len {
                    leaders.insert(next_pc);
                }
            }
            Instr::Return | Instr::Throw if next_pc < code.code_len => {
                leaders.insert(next_pc);
            }
            Instr::Return | Instr::Throw => {}
            _ => {}
        }
    }
    let mut leader_list: Vec<u32> = leaders.into_iter().collect();
    leader_list.sort_unstable();
    // Exception table boundaries must land on block starts (IR contract §3.4
    // invariant 5); the handler entry is a block entry that is only reachable
    // through an exception edge and is therefore seeded into reachability.
    for handler in &code.handlers {
        for pc in [handler.start_pc, handler.end_pc, handler.handler_pc] {
            if pc < code.code_len {
                leader_list.push(pc);
            }
        }
    }
    leader_list.sort_unstable();
    leader_list.dedup();
    for pc in &leader_list {
        if !instr_index.contains_key(pc) {
            return Err(LiftError::new(
                DiagCode::UnsupportedBytecode,
                Some(*pc),
                format!("control-flow target {pc} is not an instruction boundary"),
            ));
        }
    }
    let raw_pc_to_index: std::collections::BTreeMap<u32, usize> = leader_list
        .iter()
        .enumerate()
        .map(|(index, pc)| (*pc, index))
        .collect();

    struct RawBlock {
        start_pc: u32,
        end_pc: u32,
        instrs: std::ops::Range<usize>,
        succ: SmallVec<[BlockId; 2]>,
    }
    let mut raw: Vec<RawBlock> = Vec::with_capacity(leader_list.len());
    for (index, start_pc) in leader_list.iter().enumerate() {
        let end_pc = leader_list.get(index + 1).copied().unwrap_or(code.code_len);
        let start_index = instr_index[start_pc];
        let end_index = if index + 1 < leader_list.len() {
            instr_index[&leader_list[index + 1]]
        } else {
            code.instrs.len()
        };
        if start_index >= end_index {
            return Err(LiftError::new(
                DiagCode::UnsupportedBytecode,
                Some(*start_pc),
                "empty basic block",
            ));
        }
        raw.push(RawBlock {
            start_pc: *start_pc,
            end_pc,
            instrs: start_index..end_index,
            succ: SmallVec::new(),
        });
    }

    for index in 0..raw.len() {
        let last_index = raw[index].instrs.end.saturating_sub(1);
        let instruction = &code.instrs[last_index];
        let fallthrough = if index + 1 < raw.len() {
            Some(BlockId(index as u32 + 2))
        } else {
            None
        };
        match &instruction.op {
            Instr::Branch { target, .. } => {
                let target_pc = u32::try_from(*target).map_err(|_| {
                    LiftError::new(
                        DiagCode::UnsupportedBytecode,
                        Some(instruction.pc),
                        "negative branch offset",
                    )
                })?;
                let target_index = *raw_pc_to_index.get(&target_pc).ok_or_else(|| {
                    LiftError::new(
                        DiagCode::UnsupportedBytecode,
                        Some(instruction.pc),
                        format!("branch target {target_pc} has no block"),
                    )
                })?;
                let if_false = fallthrough.ok_or_else(|| {
                    LiftError::new(
                        DiagCode::UnsupportedBytecode,
                        Some(instruction.pc),
                        "conditional branch has no fallthrough block",
                    )
                })?;
                raw[index].succ.push(BlockId(target_index as u32 + 1));
                raw[index].succ.push(if_false);
            }
            Instr::Goto(target) => {
                let target_pc = u32::try_from(*target).map_err(|_| {
                    LiftError::new(
                        DiagCode::UnsupportedBytecode,
                        Some(instruction.pc),
                        "negative branch offset",
                    )
                })?;
                let target_index = *raw_pc_to_index.get(&target_pc).ok_or_else(|| {
                    LiftError::new(
                        DiagCode::UnsupportedBytecode,
                        Some(instruction.pc),
                        format!("goto target {target_pc} has no block"),
                    )
                })?;
                raw[index].succ.push(BlockId(target_index as u32 + 1));
            }
            Instr::Switch(table) => {
                let mut targets: Vec<i32> = table.cases.iter().map(|(_, target)| *target).collect();
                targets.push(table.default);
                for target in targets {
                    let target_pc = u32::try_from(target).map_err(|_| {
                        LiftError::new(
                            DiagCode::UnsupportedBytecode,
                            Some(instruction.pc),
                            "negative switch offset",
                        )
                    })?;
                    let target_index = *raw_pc_to_index.get(&target_pc).ok_or_else(|| {
                        LiftError::new(
                            DiagCode::UnsupportedBytecode,
                            Some(instruction.pc),
                            format!("switch target {target_pc} has no block"),
                        )
                    })?;
                    if raw[target_index].start_pc <= raw[index].start_pc {
                        return Err(LiftError::new(
                            DiagCode::UnsupportedBytecode,
                            Some(instruction.pc),
                            "backward switch target (loops are not supported yet)",
                        ));
                    }
                    let successor = BlockId(target_index as u32 + 1);
                    if !raw[index].succ.contains(&successor) {
                        raw[index].succ.push(successor);
                    }
                }
            }
            Instr::Return | Instr::Throw => {}
            Instr::Jsr | Instr::Ret | Instr::InvokeDynamic { .. } => {}
            Instr::Unrepresentable(_) | Instr::Unsupported(_) => {}
            _ => {
                if let Some(next) = fallthrough {
                    raw[index].succ.push(next);
                }
            }
        }
    }

    // Natural loops over the raw successor graph. `lift` coalesces stores to a
    // slot inside a loop onto the loop header's entry LocalId, so loop-carried
    // locals stay one Java variable instead of gaining a version per update.
    let mut raw_preds: Vec<Vec<usize>> = vec![Vec::new(); raw.len()];
    for (index, block) in raw.iter().enumerate() {
        for successor in &block.succ {
            if let Some(slot) = raw_preds.get_mut(successor.0 as usize - 1) {
                slot.push(index);
            }
        }
    }
    let mut latches: std::collections::BTreeMap<usize, std::collections::BTreeSet<usize>> =
        std::collections::BTreeMap::new();
    for (index, block) in raw.iter().enumerate() {
        for successor in &block.succ {
            let target = successor.0 as usize - 1;
            if raw[target].start_pc <= block.start_pc {
                latches.entry(target).or_default().insert(index);
            }
        }
    }
    let mut raw_loop_of: Vec<Option<usize>> = vec![None; raw.len()];
    for (header, latch_set) in latches {
        let mut body = std::collections::BTreeSet::new();
        body.insert(header);
        let mut pending: Vec<usize> = latch_set.into_iter().collect();
        while let Some(block) = pending.pop() {
            if block == header || !body.insert(block) {
                continue;
            }
            if let Some(preds) = raw_preds.get(block) {
                pending.extend(preds.iter().copied());
            }
        }
        for block in body {
            let replace = match raw_loop_of[block] {
                Some(existing) => raw[header].start_pc > raw[existing].start_pc,
                None => true,
            };
            if replace {
                raw_loop_of[block] = Some(header);
            }
        }
    }

    let mut reachable = std::collections::BTreeSet::new();
    let mut pending = vec![0usize];
    for handler in &code.handlers {
        if let Some(index) = raw_pc_to_index.get(&handler.handler_pc) {
            pending.push(*index);
        }
    }
    while let Some(index) = pending.pop() {
        if !reachable.insert(index) {
            continue;
        }
        for successor in &raw[index].succ {
            let next = (successor.0 as usize).saturating_sub(1);
            if next < raw.len() {
                pending.push(next);
            }
        }
    }

    let mut kept: Vec<usize> = reachable.into_iter().collect();
    kept.sort_unstable();
    let mut new_index = std::collections::BTreeMap::new();
    for (position, old) in kept.iter().enumerate() {
        new_index.insert(*old, position);
    }
    let mut blocks = Vec::with_capacity(kept.len());
    let mut pc_to_block = std::collections::BTreeMap::new();
    let mut instr_ranges = vec![0..0; kept.len() + 2];
    let mut loop_headers = Vec::with_capacity(kept.len());
    for (position, old) in kept.iter().enumerate() {
        let block_id = BlockId(position as u32 + 1);
        pc_to_block.insert(raw[*old].start_pc, block_id);
        instr_ranges[position + 1] = raw[*old].instrs.clone();
        let trampoline = raw[*old].instrs.len() == 1
            && matches!(
                code.instrs
                    .get(raw[*old].instrs.start)
                    .map(|instruction| &instruction.op),
                Some(Instr::Goto(_))
            );
        blocks.push(PlannedBlock {
            start_pc: raw[*old].start_pc,
            end_pc: raw[*old].end_pc,
            trampoline,
        });
        loop_headers.push(
            raw_loop_of[*old]
                .and_then(|header| new_index.get(&header).copied())
                .map(|position| BlockId(position as u32 + 1)),
        );
    }
    instr_ranges[kept.len() + 1] = code.instrs.len()..code.instrs.len();
    let mut handler_entry: Vec<Option<Option<ClassRef>>> = vec![None; kept.len()];
    for (position, old) in kept.iter().enumerate() {
        let start_pc = raw[*old].start_pc;
        let first = code
            .handlers
            .iter()
            .find(|handler| handler.handler_pc == start_pc);
        if let Some(first) = first {
            let same = code
                .handlers
                .iter()
                .filter(|handler| handler.handler_pc == start_pc)
                .all(|handler| handler.catch_type == first.catch_type);
            // A multi-catch handler has one entry per type; the exception's
            // static type is their least upper bound, which we cannot compute
            // without a class hierarchy, so `Throwable` is the safe spelling.
            let catch = if same { first.catch_type.clone() } else { None };
            handler_entry[position] = Some(catch);
        }
    }
    let mut covered_by: Vec<Vec<BlockId>> = vec![Vec::new(); kept.len()];
    let mut handlers = Vec::with_capacity(code.handlers.len());
    for handler in &code.handlers {
        let Some(index) = raw_pc_to_index.get(&handler.handler_pc) else {
            continue;
        };
        let Some(position) = new_index.get(index) else {
            continue;
        };
        let block = BlockId(*position as u32 + 1);
        handlers.push(ExceptionRange {
            start_pc: handler.start_pc,
            end_pc: handler.end_pc,
            handler: block,
            catch: CatchKind {
                class: handler.catch_type.clone(),
            },
        });
        for (slot, old) in kept.iter().enumerate() {
            // A handler entry is entered by the JVM, never by falling into it:
            // its local state is not evidence for another handler's frame.
            if handler_entry.get(slot).is_some_and(Option::is_some) {
                continue;
            }
            let start_pc = raw[*old].start_pc;
            if handler.start_pc <= start_pc && start_pc < handler.end_pc {
                covered_by[slot].push(block);
            }
        }
    }
    for covered in &mut covered_by {
        covered.sort_unstable();
        covered.dedup();
    }
    Ok(BlockPlan {
        blocks,
        pc_to_block,
        instr_ranges,
        loop_headers,
        handler_entry,
        covered_by,
        handlers,
    })
}

struct Lifter<'a> {
    class: &'a ClassFile,
    method: &'a MethodInfo,
    code: &'a CodeView,
    values: ValueArena,
    types: TypeTable,
    vars: VarTable,
    stack: Vec<ValueId>,
    current_local: Vec<Option<LocalId>>,
    initial_local: Vec<Option<LocalId>>,
    next_version: Vec<u16>,
    pc_to_block: std::collections::BTreeMap<u32, BlockId>,
    instr_ranges: Vec<std::ops::Range<usize>>,
    current_block: BlockId,
    fallthrough: Option<BlockId>,
    term: Option<Term>,
    loop_headers: Vec<Option<BlockId>>,
    block_entry_locals: Vec<Option<Vec<Option<LocalId>>>>,
    frames: Vec<crate::model::StackMapFrame>,
    diags: Vec<crate::diag::DiagError>,
}

impl<'a> Lifter<'a> {
    fn new(
        class: &'a ClassFile,
        method: &'a MethodInfo,
        code: &'a CodeView,
        pc_to_block: std::collections::BTreeMap<u32, BlockId>,
        instr_ranges: Vec<std::ops::Range<usize>>,
        loop_headers: Vec<Option<BlockId>>,
    ) -> Self {
        let mut types = TypeTable::default();
        let mut vars = VarTable::default();
        let slots = usize::from(code.max_locals.max(1));
        let mut current_local = vec![None; slots];
        let this_type = types.add_resolved(TypeRef::Class(class.this_class.clone()));

        if !method.flags.contains(AccessFlags::STATIC) {
            let local = LocalId::new(0, 0);
            let lvt = lvt_for(code, 0, 0);
            vars.insert(VarInfo {
                local,
                name: lvt.map(|entry| entry.name.clone()),
                ty: this_type,
                decl_bci: None,
                range: lvt_range(lvt),
                is_param: false,
                is_this: true,
                synthetic: false,
            });
            if let Some(slot) = current_local.get_mut(0) {
                *slot = Some(local);
            }
        }

        let mut slot = if method.flags.contains(AccessFlags::STATIC) {
            0
        } else {
            1
        };
        for (index, param) in method.desc.params.iter().enumerate() {
            let ty = types.add_resolved(param.clone());
            if let Some(lvtt) = lvtt_for(code, slot, 0) {
                if let Some(var) = types.vars.get_mut(ty.0 as usize) {
                    var.signature = Some(lvtt.signature.clone());
                }
            }
            let local = LocalId::new(slot, 0);
            let lvt = lvt_for(code, slot, 0);
            vars.insert(VarInfo {
                local,
                name: lvt.map(|entry| entry.name.clone()),
                ty,
                decl_bci: None,
                range: lvt_range(lvt),
                is_param: true,
                is_this: false,
                synthetic: false,
            });
            if let Some(entry) = current_local.get_mut(usize::from(slot)) {
                *entry = Some(local);
            }
            slot = slot.saturating_add(param.slot_width());
            let _ = index;
        }

        let mut next_version = vec![0u16; slots];
        for local in current_local.iter().flatten() {
            if let Some(version) = next_version.get_mut(usize::from(local.slot)) {
                *version = (*version).max(local.version.saturating_add(1));
            }
        }
        let initial_local = current_local.clone();
        Self {
            class,
            method,
            code,
            values: ValueArena::default(),
            types,
            vars,
            stack: Vec::new(),
            current_local,
            initial_local,
            next_version,
            pc_to_block,
            instr_ranges,
            current_block: BlockId(1),
            fallthrough: None,
            term: None,
            loop_headers,
            block_entry_locals: Vec::new(),
            frames: code.frames.clone(),
            diags: Vec::new(),
        }
    }

    fn step(
        &mut self,
        instruction: &Instruction,
        ctor_head: &mut Option<CtorHead>,
    ) -> Result<(), LiftError> {
        let bci = instruction.pc;
        match &instruction.op {
            Instr::Nop => {}
            Instr::AconstNull => {
                let ty = self.types.add(TypeRef::Unknown, TypeRef::object());
                self.push(
                    ValueOp::Const(Constant::Null),
                    SmallVec::new(),
                    ty,
                    bci,
                    EffectMask::PURE,
                );
            }
            Instr::Iconst(value) => {
                let ty = self.types.add_resolved(TypeRef::int());
                self.push(
                    ValueOp::Const(Constant::Int(*value)),
                    SmallVec::new(),
                    ty,
                    bci,
                    EffectMask::PURE,
                );
            }
            Instr::Lconst(value) => {
                let ty = self.types.add_resolved(TypeRef::Primitive(Primitive::Long));
                self.push(
                    ValueOp::Const(Constant::Long(*value)),
                    SmallVec::new(),
                    ty,
                    bci,
                    EffectMask::PURE,
                );
            }
            Instr::Fconst(value) => {
                let ty = self
                    .types
                    .add_resolved(TypeRef::Primitive(Primitive::Float));
                self.push(
                    ValueOp::Const(Constant::Float(*value)),
                    SmallVec::new(),
                    ty,
                    bci,
                    EffectMask::PURE,
                );
            }
            Instr::Dconst(value) => {
                let ty = self
                    .types
                    .add_resolved(TypeRef::Primitive(Primitive::Double));
                self.push(
                    ValueOp::Const(Constant::Double(*value)),
                    SmallVec::new(),
                    ty,
                    bci,
                    EffectMask::PURE,
                );
            }
            Instr::Ldc(constant) => {
                if matches!(constant, Constant::StringRaw(_)) {
                    return Err(LiftError::new(
                        DiagCode::Unrepresentable,
                        Some(bci),
                        "string constant is not representable in source",
                    ));
                }
                let ty = self.constant_type(constant);
                self.push(
                    ValueOp::Const(constant.clone()),
                    SmallVec::new(),
                    ty,
                    bci,
                    EffectMask::PURE,
                );
            }
            Instr::Load { slot, ty: hint } => {
                let local = self.current_local(*slot).ok_or_else(|| {
                    LiftError::new(
                        DiagCode::UnsupportedBytecode,
                        Some(bci),
                        format!("read of uninitialized local slot {slot}"),
                    )
                })?;
                let ty = self
                    .vars
                    .get(local)
                    .map(|info| self.types.resolved(info.ty))
                    .filter(|ty| !ty.is_unknown())
                    .unwrap_or_else(|| hint.clone());
                let ty = self.types.add_resolved(ty);
                self.push(
                    ValueOp::LocalGet(local),
                    SmallVec::new(),
                    ty,
                    bci,
                    EffectMask::PURE,
                );
            }
            Instr::Store { slot, ty: hint } => {
                let value = self.pop(Some(bci))?;
                let stored = self.value_type(value);
                let next_pc = bci.saturating_add(instruction.len);
                let declared = self
                    .lvt_type(*slot, next_pc)
                    .or_else(|| self.lvt_type(*slot, bci))
                    .unwrap_or_else(|| {
                        if stored.is_unknown() || stored.is_void() {
                            hint.clone()
                        } else {
                            stored
                        }
                    });
                self.store_local(*slot, value, declared, bci, next_pc);
            }
            Instr::Iinc { slot, incr } => {
                let local = self.current_local(*slot).ok_or_else(|| {
                    LiftError::new(
                        DiagCode::UnsupportedBytecode,
                        Some(bci),
                        format!("increment of uninitialized local slot {slot}"),
                    )
                })?;
                let int_ty = self.types.add_resolved(TypeRef::int());
                // `iinc` is an abstract read-add-write; it does not touch the
                // operand stack, so these nodes are created without pushing.
                let read = self.create(
                    ValueOp::LocalGet(local),
                    SmallVec::new(),
                    int_ty,
                    bci,
                    EffectMask::PURE,
                );
                let amount = self.create(
                    ValueOp::Const(Constant::Int(i32::from(*incr))),
                    SmallVec::new(),
                    int_ty,
                    bci,
                    EffectMask::PURE,
                );
                let sum = self.create(
                    ValueOp::BinOp(BinOpKind::Add),
                    SmallVec::from_slice(&[read, amount]),
                    int_ty,
                    bci,
                    EffectMask::PURE,
                );
                self.store_local(
                    *slot,
                    sum,
                    TypeRef::int(),
                    bci,
                    bci.saturating_add(instruction.len),
                );
            }
            Instr::Pop => {
                self.pop(Some(bci))?;
            }
            Instr::Pop2 => {
                if self.is_category2(self.peek(Some(bci))?) {
                    self.pop(Some(bci))?;
                } else {
                    self.pop(Some(bci))?;
                    self.pop(Some(bci))?;
                }
            }
            Instr::Dup => {
                let value = self.peek(Some(bci))?;
                self.stack.push(value);
            }
            Instr::DupX1 => {
                let v1 = self.pop(Some(bci))?;
                let v2 = self.pop(Some(bci))?;
                self.stack.push(v1);
                self.stack.push(v2);
                self.stack.push(v1);
            }
            Instr::DupX2 => {
                let v1 = self.pop(Some(bci))?;
                let v2 = self.pop(Some(bci))?;
                if self.is_category2(v2) {
                    self.stack.push(v1);
                    self.stack.push(v2);
                    self.stack.push(v1);
                } else {
                    let v3 = self.pop(Some(bci))?;
                    self.stack.push(v1);
                    self.stack.push(v3);
                    self.stack.push(v2);
                    self.stack.push(v1);
                }
            }
            Instr::Dup2 => {
                let v1 = self.peek(Some(bci))?;
                if self.is_category2(v1) {
                    self.stack.push(v1);
                } else {
                    let a = self.pop(Some(bci))?;
                    let b = self.pop(Some(bci))?;
                    self.stack.push(b);
                    self.stack.push(a);
                    self.stack.push(b);
                    self.stack.push(a);
                }
            }
            Instr::Dup2X1 => {
                let v1 = self.peek(Some(bci))?;
                if self.is_category2(v1) {
                    let v1 = self.pop(Some(bci))?;
                    let v2 = self.pop(Some(bci))?;
                    self.stack.push(v1);
                    self.stack.push(v2);
                    self.stack.push(v1);
                } else {
                    let v1 = self.pop(Some(bci))?;
                    let v2 = self.pop(Some(bci))?;
                    let v3 = self.pop(Some(bci))?;
                    self.stack.push(v2);
                    self.stack.push(v1);
                    self.stack.push(v3);
                    self.stack.push(v2);
                    self.stack.push(v1);
                }
            }
            Instr::Dup2X2 => {
                let v1 = self.peek(Some(bci))?;
                if self.is_category2(v1) {
                    let v1 = self.pop(Some(bci))?;
                    let v2 = self.pop(Some(bci))?;
                    self.stack.push(v1);
                    self.stack.push(v2);
                    self.stack.push(v1);
                } else {
                    let v1 = self.pop(Some(bci))?;
                    let v2 = self.pop(Some(bci))?;
                    if self.is_category2(v2) {
                        let v3 = self.pop(Some(bci))?;
                        self.stack.push(v2);
                        self.stack.push(v1);
                        self.stack.push(v3);
                        self.stack.push(v2);
                        self.stack.push(v1);
                    } else {
                        let v3 = self.pop(Some(bci))?;
                        let v4 = self.pop(Some(bci))?;
                        self.stack.push(v2);
                        self.stack.push(v1);
                        self.stack.push(v4);
                        self.stack.push(v3);
                        self.stack.push(v2);
                        self.stack.push(v1);
                    }
                }
            }
            Instr::Swap => {
                let v1 = self.pop(Some(bci))?;
                let v2 = self.pop(Some(bci))?;
                self.stack.push(v1);
                self.stack.push(v2);
            }
            Instr::BinOp(op) => {
                let rhs = self.pop(Some(bci))?;
                let lhs = self.pop(Some(bci))?;
                let ty = self.value_type(lhs);
                let effects = if matches!(op, BinOpKind::Div | BinOpKind::Rem) {
                    EffectMask::MAY_THROW
                } else {
                    EffectMask::PURE
                };
                let ty = self.types.add_resolved(ty);
                self.push(
                    ValueOp::BinOp(*op),
                    SmallVec::from_slice(&[lhs, rhs]),
                    ty,
                    bci,
                    effects,
                );
            }
            Instr::UnOp(op) => {
                let value = self.pop(Some(bci))?;
                let ty = self.types.add_resolved(self.value_type(value));
                self.push(
                    ValueOp::UnOp(*op),
                    SmallVec::from_slice(&[value]),
                    ty,
                    bci,
                    EffectMask::PURE,
                );
            }
            Instr::Convert { to } => {
                let value = self.pop(Some(bci))?;
                let ty = self.types.add_resolved(to.clone());
                self.push(
                    ValueOp::Cast(to.clone()),
                    SmallVec::from_slice(&[value]),
                    ty,
                    bci,
                    EffectMask::PURE,
                );
            }
            Instr::Narrow { to } => {
                let value = self.pop(Some(bci))?;
                let ty = self.types.add_resolved(TypeRef::int());
                self.push(
                    ValueOp::Cast(TypeRef::Primitive(*to)),
                    SmallVec::from_slice(&[value]),
                    ty,
                    bci,
                    EffectMask::PURE,
                );
            }
            Instr::Cmp(kind) => {
                let rhs = self.pop(Some(bci))?;
                let lhs = self.pop(Some(bci))?;
                // The sign is an `int` that only a following `if<cond>` may
                // read; `condition_value` folds the pair into one source
                // comparison, and a surviving use is refused in `lift`.
                let ty = self.types.add_resolved(TypeRef::int());
                self.push(
                    ValueOp::Cmp { kind: *kind },
                    SmallVec::from_slice(&[lhs, rhs]),
                    ty,
                    bci,
                    EffectMask::PURE,
                );
            }
            Instr::FieldGet {
                owner,
                name,
                desc,
                is_static,
            } => {
                let args = if *is_static {
                    SmallVec::new()
                } else {
                    let target = self.pop(Some(bci))?;
                    SmallVec::from_slice(&[target])
                };
                let ty = self.types.add_resolved(desc.clone());
                self.push(
                    ValueOp::FieldGet {
                        owner: owner.clone(),
                        name: name.clone(),
                        desc: desc.clone(),
                        is_static: *is_static,
                    },
                    args,
                    ty,
                    bci,
                    EffectMask::READS,
                );
            }
            Instr::FieldPut {
                owner,
                name,
                desc,
                is_static,
            } => {
                let value = self.pop(Some(bci))?;
                self.coerce_value(value, desc.clone());
                let args = if *is_static {
                    SmallVec::from_slice(&[value])
                } else {
                    let target = self.pop(Some(bci))?;
                    SmallVec::from_slice(&[target, value])
                };
                let ty = self.types.add_resolved(TypeRef::void());
                self.create(
                    ValueOp::FieldPut {
                        owner: owner.clone(),
                        name: name.clone(),
                        desc: desc.clone(),
                        is_static: *is_static,
                    },
                    args,
                    ty,
                    bci,
                    EffectMask::WRITES | EffectMask::MAY_THROW,
                );
            }
            Instr::ArrayLoad { elem } => {
                let index = self.pop(Some(bci))?;
                let array = self.pop(Some(bci))?;
                let ty = match elem {
                    TypeRef::Unknown => self
                        .value_type(array)
                        .element_type()
                        .unwrap_or(TypeRef::object()),
                    other => other.clone(),
                };
                let ty = self.types.add_resolved(ty);
                self.push(
                    ValueOp::ArrayLoad,
                    SmallVec::from_slice(&[array, index]),
                    ty,
                    bci,
                    EffectMask::READS | EffectMask::MAY_THROW,
                );
            }
            Instr::ArrayStore => {
                let value = self.pop(Some(bci))?;
                let index = self.pop(Some(bci))?;
                let array = self.pop(Some(bci))?;
                let ty = self.types.add_resolved(TypeRef::void());
                self.create(
                    ValueOp::ArrayStore,
                    SmallVec::from_slice(&[array, index, value]),
                    ty,
                    bci,
                    EffectMask::WRITES | EffectMask::MAY_THROW,
                );
            }
            Instr::NewArray { array, given } => {
                let count = usize::from(*given);
                if count == 0 || count > usize::from(array.rank()) {
                    return Err(LiftError::new(
                        DiagCode::UnsupportedBytecode,
                        Some(bci),
                        format!(
                            "array creation gives {count} dimensions for rank {}",
                            array.rank()
                        ),
                    ));
                }
                let mut dims = self.pop_many(count, bci)?;
                dims.reverse();
                let ty = self.types.add_resolved(array.clone());
                self.push(
                    ValueOp::NewArray {
                        array: array.clone(),
                    },
                    SmallVec::from_vec(dims),
                    ty,
                    bci,
                    EffectMask::MAY_THROW,
                );
            }
            Instr::ArrayLength => {
                let array = self.pop(Some(bci))?;
                let ty = self.types.add_resolved(TypeRef::int());
                self.push(
                    ValueOp::Length,
                    SmallVec::from_slice(&[array]),
                    ty,
                    bci,
                    EffectMask::READS | EffectMask::MAY_THROW,
                );
            }
            Instr::New(owner) => {
                let ty = self.types.add_resolved(TypeRef::Class(owner.clone()));
                self.push(
                    ValueOp::New(owner.clone()),
                    SmallVec::new(),
                    ty,
                    bci,
                    EffectMask::MAY_THROW,
                );
            }
            Instr::Invoke {
                kind,
                owner,
                name,
                desc,
            } => {
                let mut args = self.pop_many(desc.params.len(), bci)?;
                args.reverse();
                for (arg, param) in args.iter().zip(desc.params.iter()) {
                    self.coerce_value(*arg, param.clone());
                }
                if !kind.is_static_like() {
                    let receiver = self.pop(Some(bci))?;
                    if *kind == InvokeKind::Special
                        && &**name == "<init>"
                        && ctor_head.is_none()
                        && self.is_this_receiver(receiver)
                        && (owner == &self.class.this_class
                            || self.class.super_class.as_ref() == Some(owner))
                    {
                        let target = if owner == &self.class.this_class {
                            CtorTarget::This
                        } else {
                            CtorTarget::Super
                        };
                        let mut head_args = SmallVec::<[ValueId; 4]>::new();
                        head_args.extend(args.iter().copied());
                        *ctor_head = Some(CtorHead {
                            target,
                            desc: desc.clone(),
                            args: head_args.into_vec(),
                        });
                        return Ok(());
                    }
                    let mut invoke_args = SmallVec::<[ValueId; 4]>::new();
                    invoke_args.push(receiver);
                    invoke_args.extend(args.iter().copied());
                    // `new + dup + <init>` is folded into the invoke value:
                    // the value is the created object, so it takes the
                    // receiver's type instead of the descriptor's `void`.
                    let folded_new = *kind == InvokeKind::Special
                        && &**name == "<init>"
                        && matches!(
                            self.values.get(receiver).map(|value| &value.op),
                            Some(ValueOp::New(_))
                        );
                    let ty = match self.values.get(receiver) {
                        Some(value) if folded_new => value.ty,
                        _ => self.types.add_resolved(desc.ret.clone()),
                    };
                    let invoke = self.create(
                        ValueOp::Invoke {
                            kind: kind.clone(),
                            owner: owner.clone(),
                            name: name.clone(),
                            desc: desc.clone(),
                        },
                        invoke_args,
                        ty,
                        bci,
                        EffectMask::CALLS,
                    );
                    if !desc.ret.is_void() {
                        self.stack.push(invoke);
                    }
                    if *kind == InvokeKind::Special && &**name == "<init>" {
                        // Fold `new + dup + <init>` into the invoke value: the
                        // duplicate object reference on the stack becomes the
                        // invocation's result, so the new expression has one
                        // definition site. The dedicated `new_object` pass
                        // later owns richer shapes.
                        for entry in &mut self.stack {
                            if *entry == receiver {
                                *entry = invoke;
                            }
                        }
                    }
                } else {
                    let ty = self.types.add_resolved(desc.ret.clone());
                    let result = self.create(
                        ValueOp::Invoke {
                            kind: kind.clone(),
                            owner: owner.clone(),
                            name: name.clone(),
                            desc: desc.clone(),
                        },
                        SmallVec::from_vec(args),
                        ty,
                        bci,
                        EffectMask::CALLS,
                    );
                    if !desc.ret.is_void() {
                        self.stack.push(result);
                    }
                }
            }
            Instr::CheckCast(target) => {
                let value = self.pop(Some(bci))?;
                let ty = self.types.add_resolved(target.clone());
                self.push(
                    ValueOp::Cast(target.clone()),
                    SmallVec::from_slice(&[value]),
                    ty,
                    bci,
                    EffectMask::MAY_THROW,
                );
            }
            Instr::InstanceOf(target) => {
                let value = self.pop(Some(bci))?;
                let ty = self.types.add_resolved(TypeRef::boolean());
                self.push(
                    ValueOp::InstanceOf(target.clone()),
                    SmallVec::from_slice(&[value]),
                    ty,
                    bci,
                    EffectMask::PURE,
                );
            }
            Instr::MonitorEnter | Instr::MonitorExit => {
                let lock = self.pop(Some(bci))?;
                let ty = self.types.add_resolved(TypeRef::void());
                let op = if matches!(instruction.op, Instr::MonitorEnter) {
                    ValueOp::MonitorEnter
                } else {
                    ValueOp::MonitorExit
                };
                self.create(
                    op,
                    SmallVec::from_slice(&[lock]),
                    ty,
                    bci,
                    EffectMask::SYNC | EffectMask::MAY_THROW,
                );
            }
            Instr::Return => {
                let value = if self.method.desc.ret.is_void() {
                    None
                } else {
                    Some(self.pop(Some(bci))?)
                };
                if !self.stack.is_empty() {
                    return Err(LiftError::new(
                        DiagCode::UnsupportedBytecode,
                        Some(bci),
                        format!(
                            "operand stack is not empty at return ({} values left)",
                            self.stack.len()
                        ),
                    ));
                }
                if let Some(value) = value {
                    let ret = self.method.desc.ret.clone();
                    self.coerce_value(value, ret);
                }
                self.term = Some(Term::Return(value));
            }
            Instr::Throw => {
                let value = self.pop(Some(bci))?;
                if !self.stack.is_empty() {
                    return Err(LiftError::new(
                        DiagCode::UnsupportedBytecode,
                        Some(bci),
                        format!(
                            "operand stack is not empty at throw ({} values left)",
                            self.stack.len()
                        ),
                    ));
                }
                self.term = Some(Term::Throw(value));
            }
            Instr::Branch { kind, target } => {
                let cond = self.condition_value(*kind, bci)?;
                let if_true = self.target_block(*target, bci)?;
                let if_false = self.fallthrough.ok_or_else(|| {
                    self.unsupported(bci, "conditional branch has no fallthrough block")
                })?;
                self.term = Some(Term::Branch {
                    cond,
                    if_true,
                    if_false,
                });
            }
            Instr::Goto(target) => {
                let target = self.target_block(*target, bci)?;
                self.term = Some(Term::Goto(target));
            }
            Instr::Switch(table) => {
                let key = self.pop(Some(bci))?;
                if !self.stack.is_empty() {
                    return Err(self.unsupported(
                        bci,
                        format!(
                            "operand stack is not empty at switch ({} values left)",
                            self.stack.len()
                        ),
                    ));
                }
                if table.cases.windows(2).any(|pair| pair[0].0 >= pair[1].0) {
                    return Err(LiftError::new(
                        DiagCode::InvalidClassfile,
                        Some(bci),
                        "switch case keys are not strictly ascending",
                    ));
                }
                let mut cases = Vec::with_capacity(table.cases.len());
                for (key, target) in &table.cases {
                    cases.push((*key, self.target_block(*target, bci)?));
                }
                let default = self.target_block(table.default, bci)?;
                self.term = Some(Term::Switch {
                    key,
                    cases,
                    default,
                });
            }
            Instr::Jsr => return Err(self.unsupported(bci, "jsr is not supported")),
            Instr::Ret => return Err(self.unsupported(bci, "ret is not supported")),
            Instr::InvokeDynamic {
                name,
                desc,
                bootstrap,
            } => {
                let mut args = self.pop_many(desc.params.len(), bci)?;
                args.reverse();
                for (arg, param) in args.iter().zip(desc.params.iter()) {
                    self.coerce_value(*arg, param.clone());
                }
                let ty = self.types.add_resolved(desc.ret.clone());
                let result = self.create(
                    ValueOp::Invoke {
                        kind: InvokeKind::Dynamic {
                            bootstrap: Box::new(bootstrap.clone()),
                        },
                        owner: bootstrap.owner.clone(),
                        name: name.clone(),
                        desc: desc.clone(),
                    },
                    SmallVec::from_vec(args),
                    ty,
                    bci,
                    EffectMask::CALLS,
                );
                if !desc.ret.is_void() {
                    self.stack.push(result);
                }
            }
            Instr::Unrepresentable(what) => {
                return Err(LiftError::new(
                    DiagCode::Unrepresentable,
                    Some(bci),
                    format!("{what} is not representable in source"),
                ))
            }
            Instr::Unsupported(what) => {
                return Err(self.unsupported(bci, format!("{what} is not supported")))
            }
        }
        Ok(())
    }

    fn simulate(
        &mut self,
        block: BlockId,
        end_pc: u32,
        instrs: &std::ops::Range<usize>,
        entry_stack: Vec<ValueId>,
        entry_locals: Vec<Option<LocalId>>,
        ctor_head: &mut Option<CtorHead>,
    ) -> Result<Outgoing, LiftError> {
        let stack_in = entry_stack.clone();
        self.current_block = block;
        self.stack = entry_stack;
        self.current_local = entry_locals;
        self.term = None;
        let real_blocks = self.instr_ranges.len().saturating_sub(2);
        self.fallthrough = if (block.0 as usize) < real_blocks {
            Some(BlockId(block.0 + 1))
        } else {
            None
        };
        for index in instrs.clone() {
            let instruction = self.code.instrs.get(index).ok_or_else(|| {
                LiftError::new(
                    DiagCode::UnsupportedBytecode,
                    Some(end_pc),
                    "block instruction range is out of bounds",
                )
            })?;
            if self.term.is_some() {
                return Err(
                    self.unsupported(instruction.pc, "instruction follows a block terminator")
                );
            }
            self.step(instruction, ctor_head)?;
        }
        let term = match self.term.take() {
            Some(term) => term,
            None => match self.fallthrough {
                Some(next) => Term::Goto(next),
                None => {
                    return Err(self.unsupported(
                        end_pc.saturating_sub(1),
                        "method has no final return, throw or jump",
                    ))
                }
            },
        };
        Ok(Outgoing {
            term,
            stack: self.stack.clone(),
            locals: self.current_local.clone(),
            stack_in,
        })
    }

    fn build_entry(
        &mut self,
        block: BlockId,
        start_pc: u32,
        incoming: &[Incoming],
    ) -> Result<(Vec<ValueId>, Vec<Option<LocalId>>), LiftError> {
        if incoming.is_empty() {
            return Err(LiftError::new(
                DiagCode::UnsupportedBytecode,
                Some(start_pc),
                "reachable block has no incoming edge",
            ));
        }
        let frame = self.find_frame(start_pc);
        if let Some(frame) = &frame {
            if self.frame_conflicts(frame, incoming) {
                self.diags.push(
                    crate::diag::DiagError::new(
                        crate::diag::Stage::Lift,
                        DiagCode::DropFrame,
                        format!(
                            "StackMapTable frame at bci {start_pc} conflicts with a declaration; dropped"
                        ),
                    )
                    .at_bci(start_pc),
                );
                self.frames.retain(|candidate| candidate.offset != start_pc);
            }
        }
        let frame = frame.filter(|frame| {
            self.frames
                .iter()
                .any(|candidate| candidate.offset == frame.offset)
        });
        let stack_len = incoming.first().map(|entry| entry.stack.len()).unwrap_or(0);
        if incoming.iter().any(|entry| entry.stack.len() != stack_len) {
            return Err(LiftError::new(
                DiagCode::UnsupportedBytecode,
                Some(start_pc),
                "predecessors disagree on the operand stack depth",
            ));
        }
        let mut stack = Vec::with_capacity(stack_len);
        for position in 0..stack_len {
            let values: Vec<(BlockId, ValueId)> = incoming
                .iter()
                .filter_map(|entry| entry.stack.get(position).map(|value| (entry.pred, *value)))
                .collect();
            if values.windows(2).all(|pair| pair[0].1 == pair[1].1) {
                if let Some((_, value)) = values.first() {
                    if let Some(ty) = frame
                        .as_ref()
                        .and_then(|frame| frame.stack.get(position))
                        .and_then(frame_type_ref)
                    {
                        self.refine_value(*value, ty);
                    }
                    stack.push(*value);
                }
            } else {
                let first_ty = self
                    .values
                    .get(values[0].1)
                    .map(|value| value.ty)
                    .unwrap_or_else(|| self.types.add_resolved(TypeRef::Unknown));
                let mut ty = self.value_type(values[0].1);
                if self.type_var_open(first_ty) {
                    if let Some(filled) = frame
                        .as_ref()
                        .and_then(|frame| frame.stack.get(position))
                        .and_then(frame_type_ref)
                    {
                        ty = filled;
                    }
                }
                let ty = self.types.add_resolved(ty);
                let phi = self.values.push(Value {
                    op: ValueOp::Phi(values.clone()),
                    args: SmallVec::new(),
                    ty,
                    bci: start_pc,
                    def_block: block,
                    effects: EffectMask::PURE,
                });
                stack.push(phi);
            }
        }

        let slots = incoming
            .iter()
            .map(|entry| entry.locals.len())
            .max()
            .unwrap_or(0)
            .max(self.initial_local.len());
        let mut locals = vec![None; slots];
        for (slot, entry) in locals.iter_mut().enumerate() {
            let per_pred: Vec<(BlockId, LocalId)> = incoming
                .iter()
                .filter_map(|entry| {
                    entry
                        .locals
                        .get(slot)
                        .copied()
                        .flatten()
                        .map(|local| (entry.pred, local))
                })
                // An LVT range bounds the local's source scope. A version
                // whose range ends before this block (a catch parameter, for
                // instance) cannot be carried across the join: Java has no
                // variable for it there, and emitting the phi would reference
                // a local that is out of scope.
                .collect();
            let Some((_, first)) = per_pred.first().copied() else {
                continue;
            };
            if per_pred.iter().all(|(_, local)| *local == first) {
                if let Some(ty) = frame
                    .as_ref()
                    .and_then(|frame| frame.local(u16::try_from(slot).unwrap_or(u16::MAX)))
                    .and_then(frame_type_ref)
                {
                    self.refine_var(first, ty);
                }
                *entry = Some(first);
                continue;
            }
            let mut ty = self
                .vars
                .get(first)
                .map(|info| info.ty)
                .unwrap_or_else(|| self.types.add_resolved(TypeRef::Unknown));
            if self.type_var_open(ty) {
                if let Some(filled) = frame
                    .as_ref()
                    .and_then(|frame| frame.local(u16::try_from(slot).unwrap_or(u16::MAX)))
                    .and_then(frame_type_ref)
                {
                    let id = self.types.add_resolved(filled);
                    ty = id;
                }
            }
            let local = self.phi_local(u16::try_from(slot).unwrap_or(u16::MAX), ty, start_pc);
            let mut args = Vec::with_capacity(per_pred.len());
            for (pred, value_local) in &per_pred {
                let value = self.local_value(*pred, *value_local);
                args.push((*pred, value));
            }
            let phi = self.values.push(Value {
                op: ValueOp::Phi(args),
                args: SmallVec::new(),
                ty,
                bci: start_pc,
                def_block: block,
                effects: EffectMask::PURE,
            });
            self.values.push(Value {
                op: ValueOp::LocalPut(local),
                args: SmallVec::from_slice(&[phi]),
                ty: self.types.add_resolved(TypeRef::void()),
                bci: start_pc,
                def_block: block,
                effects: EffectMask::WRITES,
            });
            *entry = Some(local);
        }
        Ok((stack, locals))
    }

    /// Entry state of an exception handler: the operand stack holds exactly
    /// the caught exception and locals are the state shared by the covered
    /// blocks. javac's handler entry frames require that state to agree, so a
    /// slot with several versions takes the earliest one — the value the
    /// `try` started with, which `coalesce` unifies when the LVT range covers
    /// the whole construct.
    fn handler_entry(
        &mut self,
        block: BlockId,
        start_pc: u32,
        incoming: &[Incoming],
        catch: Option<ClassRef>,
    ) -> Result<(Vec<ValueId>, Vec<Option<LocalId>>), LiftError> {
        let class = catch.unwrap_or_else(|| ClassRef::new("java/lang/Throwable"));
        let ty = self.types.add_resolved(TypeRef::Class(class.clone()));
        let caught = self.values.push(Value {
            op: ValueOp::Caught,
            args: SmallVec::new(),
            ty,
            bci: start_pc,
            def_block: block,
            effects: EffectMask::PURE,
        });
        let slots = incoming
            .iter()
            .map(|entry| entry.locals.len())
            .max()
            .unwrap_or(0)
            .max(self.initial_local.len());
        let mut locals = vec![None; slots];
        for (slot, entry) in locals.iter_mut().enumerate() {
            // A handler is entered from every throw point in its range, so a
            // slot is only defined when *all* covered blocks name the same
            // version. Merging otherwise would let a local that only exists on
            // one path (a nested handler's parameter, for instance) leak into
            // the handler body, where it is out of scope. Java's definite
            // assignment gives the same answer for source-level variables.
            let mut versions = incoming
                .iter()
                .map(|incoming| incoming.locals.get(slot).copied().flatten());
            let Some(Some(first)) = versions.next() else {
                continue;
            };
            if versions.any(|version| version != Some(first)) {
                continue;
            }
            if let Some(ty) = self
                .find_frame(start_pc)
                .and_then(|frame| {
                    frame
                        .local(u16::try_from(slot).unwrap_or(u16::MAX))
                        .cloned()
                })
                .and_then(|ty| frame_type_ref(&ty))
            {
                self.refine_var(first, ty);
            }
            *entry = Some(first);
        }
        Ok((vec![caught], locals))
    }

    fn local_value(&mut self, pred: BlockId, local: LocalId) -> ValueId {
        let ty = self
            .vars
            .get(local)
            .map(|info| info.ty)
            .unwrap_or_else(|| self.types.add_resolved(TypeRef::Unknown));
        let bci = self
            .code
            .instrs
            .get(
                self.instr_ranges
                    .get(pred.0 as usize)
                    .map_or(0, |range| range.end.saturating_sub(1)),
            )
            .map(|instruction| instruction.pc)
            .unwrap_or(0);
        self.values.push(Value {
            op: ValueOp::LocalGet(local),
            args: SmallVec::new(),
            ty,
            bci,
            def_block: pred,
            effects: EffectMask::PURE,
        })
    }

    fn phi_local(&mut self, slot: u16, ty: TypeVarId, bci: u32) -> LocalId {
        let next = self
            .next_version
            .get(usize::from(slot))
            .copied()
            .unwrap_or(0);
        let local = LocalId::new(slot, next);
        if let Some(version) = self.next_version.get_mut(usize::from(slot)) {
            *version = version.saturating_add(1);
        }
        let lvt = lvt_for(self.code, slot, bci);
        if let Some(lvtt) = lvtt_for(self.code, slot, bci) {
            if let Some(var) = self.types.vars.get_mut(ty.0 as usize) {
                var.signature = Some(lvtt.signature.clone());
            }
        }
        if self.vars.index_of(local).is_none() {
            self.vars.insert(VarInfo {
                local,
                name: lvt.map(|entry| entry.name.clone()),
                ty,
                decl_bci: Some(bci),
                range: lvt_range(lvt),
                is_param: false,
                is_this: false,
                synthetic: false,
            });
        }
        local
    }

    fn target_block(&self, pc: i32, bci: u32) -> Result<BlockId, LiftError> {
        let pc = u32::try_from(pc).map_err(|_| self.unsupported(bci, "negative branch target"))?;
        self.pc_to_block.get(&pc).copied().ok_or_else(|| {
            LiftError::new(
                DiagCode::UnsupportedBytecode,
                Some(bci),
                format!("branch target {pc} is not a block entry"),
            )
        })
    }

    fn condition_value(
        &mut self,
        kind: crate::model::CondKind,
        bci: u32,
    ) -> Result<ValueId, LiftError> {
        use crate::model::CondKind;
        let bool_ty = self.types.add_resolved(TypeRef::boolean());
        let comparison = |this: &mut Self, op: BinOpKind, lhs: ValueId, rhs: ValueId| {
            this.values.push(Value {
                op: ValueOp::BinOp(op),
                args: SmallVec::from_slice(&[lhs, rhs]),
                ty: bool_ty,
                bci,
                def_block: this.current_block,
                effects: EffectMask::PURE,
            })
        };
        let negate = |this: &mut Self, value: ValueId| {
            this.values.push(Value {
                op: ValueOp::UnOp(crate::model::UnOpKind::Not),
                args: SmallVec::from_slice(&[value]),
                ty: bool_ty,
                bci,
                def_block: this.current_block,
                effects: EffectMask::PURE,
            })
        };
        match kind {
            CondKind::Eq
            | CondKind::Ne
            | CondKind::Lt
            | CondKind::Ge
            | CondKind::Gt
            | CondKind::Le => {
                let value = self.pop(Some(bci))?;
                // `cmp` + `if<cond>` is one source comparison: the sign on the
                // stack exists only for this branch. Rewrite the branch over
                // the `cmp` operands and leave the node behind with no use
                // (a dead `PURE` value, dropped by `convert`).
                let folded = match self.values.get(value) {
                    Some(Value {
                        op: ValueOp::Cmp { kind: cmp },
                        args,
                        ..
                    }) => Some((*cmp, args.first().copied(), args.get(1).copied())),
                    _ => None,
                };
                if let Some((cmp, lhs, rhs)) = folded {
                    let (lhs, rhs) = match (lhs, rhs) {
                        (Some(lhs), Some(rhs)) => (lhs, rhs),
                        _ => return Err(self.unsupported(bci, "comparison without two operands")),
                    };
                    let (op, negated) = cmp_predicate(cmp, kind)
                        .ok_or_else(|| self.unsupported(bci, "comparison on a non-int branch"))?;
                    let predicate = comparison(self, op, lhs, rhs);
                    return Ok(if negated {
                        negate(self, predicate)
                    } else {
                        predicate
                    });
                }
                if matches!(
                    self.value_type(value),
                    TypeRef::Primitive(Primitive::Boolean)
                ) {
                    return match kind {
                        CondKind::Ne => Ok(value),
                        CondKind::Eq => Ok(self.values.push(Value {
                            op: ValueOp::UnOp(crate::model::UnOpKind::Not),
                            args: SmallVec::from_slice(&[value]),
                            ty: bool_ty,
                            bci,
                            def_block: self.current_block,
                            effects: EffectMask::PURE,
                        })),
                        _ => Err(self.unsupported(bci, "ordered comparison of a boolean value")),
                    };
                }
                let zero = self.values.push(Value {
                    op: ValueOp::Const(Constant::Int(0)),
                    args: SmallVec::new(),
                    ty: self.types.add_resolved(TypeRef::int()),
                    bci,
                    def_block: self.current_block,
                    effects: EffectMask::PURE,
                });
                let op = match kind {
                    CondKind::Eq => BinOpKind::Eq,
                    CondKind::Ne => BinOpKind::Ne,
                    CondKind::Lt => BinOpKind::Lt,
                    CondKind::Ge => BinOpKind::Ge,
                    CondKind::Gt => BinOpKind::Gt,
                    CondKind::Le => BinOpKind::Le,
                    _ => return Err(self.unsupported(bci, "unsupported comparison opcode")),
                };
                Ok(comparison(self, op, value, zero))
            }
            CondKind::ICmpEq
            | CondKind::ICmpNe
            | CondKind::ICmpLt
            | CondKind::ICmpGe
            | CondKind::ICmpGt
            | CondKind::ICmpLe => {
                let rhs = self.pop(Some(bci))?;
                let lhs = self.pop(Some(bci))?;
                let op = match kind {
                    CondKind::ICmpEq => BinOpKind::Eq,
                    CondKind::ICmpNe => BinOpKind::Ne,
                    CondKind::ICmpLt => BinOpKind::Lt,
                    CondKind::ICmpGe => BinOpKind::Ge,
                    CondKind::ICmpGt => BinOpKind::Gt,
                    CondKind::ICmpLe => BinOpKind::Le,
                    _ => return Err(self.unsupported(bci, "unsupported integer comparison opcode")),
                };
                Ok(comparison(self, op, lhs, rhs))
            }
            CondKind::ACmpEq | CondKind::ACmpNe => {
                let rhs = self.pop(Some(bci))?;
                let lhs = self.pop(Some(bci))?;
                let op = if kind == CondKind::ACmpEq {
                    BinOpKind::Eq
                } else {
                    BinOpKind::Ne
                };
                Ok(comparison(self, op, lhs, rhs))
            }
            CondKind::IsNull | CondKind::NonNull => {
                let value = self.pop(Some(bci))?;
                let null = self.values.push(Value {
                    op: ValueOp::Const(Constant::Null),
                    args: SmallVec::new(),
                    ty: self.types.add(TypeRef::Unknown, TypeRef::object()),
                    bci,
                    def_block: self.current_block,
                    effects: EffectMask::PURE,
                });
                let op = if kind == CondKind::IsNull {
                    BinOpKind::Eq
                } else {
                    BinOpKind::Ne
                };
                Ok(comparison(self, op, value, null))
            }
        }
    }

    fn recompute_uses(&mut self, cfg: &Cfg, ctor_head: Option<&CtorHead>) {
        let extra: Vec<ValueId> = ctor_head.map(|head| head.args.clone()).unwrap_or_default();
        self.values.uses = crate::analysis::compute_uses(cfg, &self.values, &extra);
    }

    fn unsupported(&self, bci: u32, message: impl Into<String>) -> LiftError {
        LiftError::new(DiagCode::UnsupportedBytecode, Some(bci), message)
    }

    fn constant_type(&mut self, constant: &Constant) -> TypeVarId {
        match constant {
            Constant::Int(_) => self.types.add_resolved(TypeRef::int()),
            Constant::Long(_) => self.types.add_resolved(TypeRef::Primitive(Primitive::Long)),
            Constant::Float(_) => self
                .types
                .add_resolved(TypeRef::Primitive(Primitive::Float)),
            Constant::Double(_) => self
                .types
                .add_resolved(TypeRef::Primitive(Primitive::Double)),
            Constant::String(_) | Constant::StringUtf16(_) => self
                .types
                .add_resolved(TypeRef::Class(ClassRef::new("java/lang/String"))),
            Constant::Class(_) => self
                .types
                .add_resolved(TypeRef::Class(ClassRef::new("java/lang/Class"))),
            Constant::Null => self.types.add(TypeRef::Unknown, TypeRef::object()),
            Constant::StringRaw(_) => self.types.add(TypeRef::Unknown, TypeRef::object()),
            Constant::Char(_) => self.types.add_resolved(TypeRef::Primitive(Primitive::Char)),
            Constant::Boolean(_) => self.types.add_resolved(TypeRef::boolean()),
            Constant::MethodType(_) => self
                .types
                .add_resolved(TypeRef::Class(ClassRef::new("java/lang/invoke/MethodType"))),
            Constant::MethodHandle(_) => self.types.add_resolved(TypeRef::Class(ClassRef::new(
                "java/lang/invoke/MethodHandle",
            ))),
        }
    }

    fn value_type(&self, value: ValueId) -> TypeRef {
        self.values
            .get(value)
            .map(|value| self.types.resolved(value.ty))
            .unwrap_or(TypeRef::Unknown)
    }

    fn push(
        &mut self,
        op: ValueOp,
        args: SmallVec<[ValueId; 4]>,
        ty: TypeVarId,
        bci: u32,
        effects: EffectMask,
    ) -> ValueId {
        let id = self.create(op, args, ty, bci, effects);
        self.stack.push(id);
        id
    }

    fn create(
        &mut self,
        op: ValueOp,
        args: SmallVec<[ValueId; 4]>,
        ty: TypeVarId,
        bci: u32,
        effects: EffectMask,
    ) -> ValueId {
        self.values.push(Value {
            op,
            args,
            ty,
            bci,
            def_block: self.current_block,
            effects,
        })
    }

    fn pop(&mut self, bci: Option<u32>) -> Result<ValueId, LiftError> {
        self.stack.pop().ok_or_else(|| {
            LiftError::new(
                DiagCode::UnsupportedBytecode,
                bci,
                "operand stack underflow",
            )
        })
    }

    fn peek(&self, bci: Option<u32>) -> Result<ValueId, LiftError> {
        self.stack.last().copied().ok_or_else(|| {
            LiftError::new(
                DiagCode::UnsupportedBytecode,
                bci,
                "operand stack underflow",
            )
        })
    }

    fn pop_many(&mut self, count: usize, bci: u32) -> Result<Vec<ValueId>, LiftError> {
        let mut values = Vec::with_capacity(count);
        for _ in 0..count {
            values.push(self.pop(Some(bci))?);
        }
        Ok(values)
    }

    fn is_category2(&self, value: ValueId) -> bool {
        matches!(
            self.value_type(value),
            TypeRef::Primitive(Primitive::Long | Primitive::Double)
        )
    }

    fn is_this_receiver(&self, value: ValueId) -> bool {
        matches!(
            self.values.get(value).map(|value| &value.op),
            Some(ValueOp::LocalGet(local)) if local.slot == 0 && local.version == 0
        )
    }

    fn current_local(&self, slot: u16) -> Option<LocalId> {
        self.current_local.get(usize::from(slot)).copied().flatten()
    }

    fn coerce_value(&mut self, value: ValueId, ty: TypeRef) {
        if ty.is_unknown() || ty.is_void() {
            return;
        }
        let is_boolean = matches!(ty, TypeRef::Primitive(Primitive::Boolean));
        let resolved = self.types.add_resolved(ty.clone());
        let mut phi_args = Vec::new();
        if let Some(entry) = self.values.values.get_mut(value.0 as usize) {
            if is_boolean {
                match entry.op {
                    ValueOp::Const(Constant::Int(0)) => {
                        entry.op = ValueOp::Const(Constant::Boolean(false))
                    }
                    ValueOp::Const(Constant::Int(1)) => {
                        entry.op = ValueOp::Const(Constant::Boolean(true))
                    }
                    _ => {}
                }
                entry.ty = resolved;
            } else if matches!(entry.op, ValueOp::Phi(_)) {
                entry.ty = resolved;
            }
            if let ValueOp::Phi(args) = &entry.op {
                phi_args = args.iter().map(|(_, arg)| *arg).collect();
            }
        }
        if is_boolean {
            for arg in phi_args {
                self.coerce_value(arg, ty.clone());
            }
        }
    }

    fn store_local(&mut self, slot: u16, value: ValueId, ty: TypeRef, bci: u32, next_pc: u32) {
        self.coerce_value(value, ty.clone());
        let lvt = lvt_for(self.code, slot, next_pc).or_else(|| lvt_for(self.code, slot, bci));
        if let Some(base) = self.loop_local_for(slot) {
            let same_name = match (self.vars.get(base), lvt) {
                (Some(info), Some(entry)) => {
                    info.name.is_none()
                        || info.name.as_deref() == Some(&*entry.name)
                        || entry.name.is_empty()
                }
                _ => true,
            };
            if same_name {
                if let Some(entry) = self.current_local.get_mut(usize::from(slot)) {
                    *entry = Some(base);
                }
                self.values.push(Value {
                    op: ValueOp::LocalPut(base),
                    args: SmallVec::from_slice(&[value]),
                    ty: self.types.add_resolved(TypeRef::void()),
                    bci,
                    def_block: self.current_block,
                    effects: EffectMask::WRITES,
                });
                return;
            }
        }
        let next_version = self
            .next_version
            .get(usize::from(slot))
            .copied()
            .unwrap_or(0);
        if let Some(version) = self.next_version.get_mut(usize::from(slot)) {
            *version = version.saturating_add(1);
        }
        let local = LocalId::new(slot, next_version);
        let lvtt = lvtt_for(self.code, slot, next_pc).or_else(|| lvtt_for(self.code, slot, bci));
        let ty = self.types.add_resolved(ty);
        if let Some(lvtt) = lvtt {
            if let Some(var) = self.types.vars.get_mut(ty.0 as usize) {
                var.signature = Some(lvtt.signature.clone());
            }
        }
        if self.vars.index_of(local).is_none() {
            self.vars.insert(VarInfo {
                local,
                name: lvt.map(|entry| entry.name.clone()),
                ty,
                decl_bci: Some(bci),
                range: lvt_range(lvt),
                is_param: false,
                is_this: false,
                synthetic: false,
            });
        }
        if let Some(entry) = self.current_local.get_mut(usize::from(slot)) {
            *entry = Some(local);
        }
        self.values.push(Value {
            op: ValueOp::LocalPut(local),
            args: SmallVec::from_slice(&[value]),
            ty: self.types.add_resolved(TypeRef::void()),
            bci,
            def_block: self.current_block,
            effects: EffectMask::WRITES,
        });
    }

    fn loop_local_for(&self, slot: u16) -> Option<LocalId> {
        let header = self
            .loop_headers
            .get(self.current_block.0 as usize - 1)
            .copied()
            .flatten()?;
        self.block_entry_locals
            .get(header.0 as usize)
            .and_then(|locals| locals.as_ref())
            .and_then(|locals| locals.get(usize::from(slot)).copied().flatten())
    }

    fn lvt_type(&self, slot: u16, bci: u32) -> Option<TypeRef> {
        lvt_for(self.code, slot, bci).map(|entry| entry.ty.clone())
    }

    fn find_frame(&self, start_pc: u32) -> Option<crate::model::StackMapFrame> {
        self.frames
            .iter()
            .find(|frame| frame.offset == start_pc)
            .cloned()
    }

    fn frame_conflicts(&self, frame: &crate::model::StackMapFrame, incoming: &[Incoming]) -> bool {
        for entry in incoming {
            for (slot, local) in entry.locals.iter().enumerate() {
                let Some(local) = local else {
                    continue;
                };
                let Some(info) = self.vars.get(*local) else {
                    continue;
                };
                if !info.is_param && info.range.is_none() {
                    continue;
                }
                let declared = self.types.resolved(info.ty);
                let Some(crate::model::FrameType::Object(frame_ty)) =
                    frame.local(u16::try_from(slot).unwrap_or(u16::MAX))
                else {
                    continue;
                };
                if !declared.is_unknown()
                    && matches!(declared, TypeRef::Class(_) | TypeRef::Array(_, _))
                    && declared != *frame_ty
                {
                    return true;
                }
            }
        }
        false
    }

    fn refine_value(&mut self, value: ValueId, ty: TypeRef) {
        let Some(entry) = self.values.get(value) else {
            return;
        };
        let id = entry.ty;
        if self.type_var_open(id) {
            if let Some(var) = self.types.vars.get_mut(id.0 as usize) {
                var.lower = ty.clone();
                var.resolved = Some(ty);
            }
        }
    }

    fn type_var_open(&self, id: TypeVarId) -> bool {
        self.types.get(id).is_some_and(|var| {
            var.resolved
                .as_ref()
                .map_or(var.lower.is_unknown(), TypeRef::is_unknown)
        })
    }

    fn refine_var(&mut self, local: LocalId, ty: TypeRef) {
        let Some(info) = self.vars.get(local) else {
            return;
        };
        let id = info.ty;
        if self.type_var_open(id) {
            if let Some(var) = self.types.vars.get_mut(id.0 as usize) {
                var.lower = ty.clone();
                var.resolved = Some(ty);
            }
        }
    }
}

fn frame_type_ref(ty: &crate::model::FrameType) -> Option<TypeRef> {
    match ty {
        // The classfile boundary already decoded the descriptor, so an array
        // frame reaches the lattice as `TypeRef::Array` (ADR 0031 decision one).
        crate::model::FrameType::Object(ty) => Some(ty.clone()),
        crate::model::FrameType::Null => Some(TypeRef::Class(ClassRef::new("java/lang/Object"))),
        crate::model::FrameType::Other => None,
    }
}

fn lvt_for(code: &CodeView, slot: u16, bci: u32) -> Option<&crate::model::LocalVarEntry> {
    code.lvt.iter().find(|entry| {
        entry.slot == slot
            && entry.start_pc <= bci
            && bci < entry.start_pc.saturating_add(entry.length)
    })
}

fn lvt_range(entry: Option<&crate::model::LocalVarEntry>) -> Option<(u32, u32)> {
    entry.map(|entry| (entry.start_pc, entry.start_pc.saturating_add(entry.length)))
}

fn lvtt_for(code: &CodeView, slot: u16, bci: u32) -> Option<&crate::model::LocalVarTypeEntry> {
    code.lvtt.iter().find(|entry| {
        entry.slot == slot
            && entry.start_pc <= bci
            && bci < entry.start_pc.saturating_add(entry.length)
    })
}

/// The source predicate that is true exactly when `cmp(lhs, rhs) <cond> 0` is
/// true, as an ordered operator plus an optional negation.
///
/// The predicate must reproduce the **int sign**, NaN included: `cmpg` puts
/// NaN on the greater side (`NaN → 1`) and `cmpl` on the less side (`NaN → -1`),
/// so a test that NaN satisfies has to become the negated strict-less (resp.
/// strict-greater) form. `!(a <= b)` is not the same as `a > b` when either
/// operand is NaN, and the bytecode says which one it meant.
fn cmp_predicate(kind: CmpKind, cond: crate::model::CondKind) -> Option<(BinOpKind, bool)> {
    use crate::model::CondKind as C;
    use CmpKind::*;
    Some(match (kind, cond) {
        // `NaN == x` is false and `NaN != x` is true for every `cmp` kind, so
        // equality needs no special case.
        (_, C::Eq) => (BinOpKind::Eq, false),
        (_, C::Ne) => (BinOpKind::Ne, false),
        // `lcmp` never yields NaN.
        (Long, C::Lt) => (BinOpKind::Lt, false),
        (Long, C::Le) => (BinOpKind::Le, false),
        (Long, C::Gt) => (BinOpKind::Gt, false),
        (Long, C::Ge) => (BinOpKind::Ge, false),
        // NaN compares as `1`: `cmp >= 0` and `cmp > 0` hold for NaN.
        (FloatG | DoubleG, C::Lt) => (BinOpKind::Lt, false),
        (FloatG | DoubleG, C::Le) => (BinOpKind::Le, false),
        (FloatG | DoubleG, C::Ge) => (BinOpKind::Lt, true),
        (FloatG | DoubleG, C::Gt) => (BinOpKind::Le, true),
        // NaN compares as `-1`: `cmp < 0` and `cmp <= 0` hold for NaN.
        (FloatL | DoubleL, C::Lt) => (BinOpKind::Ge, true),
        (FloatL | DoubleL, C::Le) => (BinOpKind::Gt, true),
        (FloatL | DoubleL, C::Gt) => (BinOpKind::Gt, false),
        (FloatL | DoubleL, C::Ge) => (BinOpKind::Ge, false),
        // Only the six `if<cond>`-on-int forms reach here; the reference and
        // integer compare opcodes keep their own `CondKind`s.
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::convert;
    use crate::diag::Budget;
    use crate::ir::body::{Body, ExprKind, LValue, Stmt};
    use crate::model::{
        AccessFlags, ClassFile, CodeView, FrameEntry, FrameType, Instruction, LocalVarEntry,
        MethodDescriptor, StackMapFrame,
    };
    use crate::passes;
    use crate::structure::{self, StructureOutput};

    fn instruction(pc: u32, op: Instr) -> Instruction {
        Instruction { pc, len: 1, op }
    }

    fn method(name: &str, desc: &str, flags: AccessFlags, code: CodeView) -> MethodInfo {
        MethodInfo {
            flags,
            name: Arc::from(name),
            desc: MethodDescriptor::parse(desc).expect("test descriptor"),
            signature: None,
            exceptions: Vec::new(),
            code: Some(code),
        }
    }

    fn class(method: MethodInfo) -> ClassFile {
        ClassFile {
            major: 52,
            access: AccessFlags::PUBLIC,
            signature: None,
            this_class: ClassRef::new("T"),
            super_class: Some(ClassRef::new("java/lang/Object")),
            interfaces: Vec::new(),
            fields: Vec::new(),
            methods: vec![Arc::new(method)],
            inner_classes: Vec::new(),
            enclosing: None,
            source_file: None,
        }
    }

    fn convert_for(class: &ClassFile, method: &MethodInfo) -> (LiftOutput, StructureOutput, Body) {
        let lifted = lift(class, method, &Budget::default()).expect("lift");
        let structured = structure::structure(&lifted.cfg).expect("structure");
        let mut body = convert::convert(
            &lifted.cfg,
            &lifted.values,
            &lifted.types,
            &lifted.vars,
            &structured.arena,
            lifted.ctor_head.as_ref(),
        )
        .expect("convert");
        let plan = crate::model::UnitPlan::single(&class.this_class);
        let mut synth = crate::model::SyntheticPlan::new();
        passes::pipeline(&mut body, class, None, &plan, &mut synth).expect("pipeline");
        crate::types::coarse(&mut body, &method.desc, &Budget::default());
        let report = crate::classpool::PoolReport::default();
        let cache = crate::hierarchy::AncestorCache::default();
        let hierarchy = crate::hierarchy::TypeHierarchy::new(
            class,
            &report,
            &cache,
            Budget::default().max_hierarchy_nodes,
        );
        crate::types::fine(&mut body, &method.desc, &hierarchy);
        (lifted, structured, body)
    }

    /// A `cmp` immediately followed by its `if<cond>` is one source
    /// comparison; the `Cmp` node must end up with no use so the dead-value
    /// rule drops it instead of printing a sign.
    fn cmp_method(
        kind: CmpKind,
        cond: crate::model::CondKind,
        operands: TypeRef,
    ) -> (ClassFile, MethodInfo) {
        let code = CodeView {
            max_stack: 4,
            max_locals: 4,
            code_len: 8,
            instrs: vec![
                instruction(
                    0,
                    Instr::Load {
                        slot: 0,
                        ty: operands.clone(),
                    },
                ),
                instruction(
                    1,
                    Instr::Load {
                        slot: 2,
                        ty: operands.clone(),
                    },
                ),
                instruction(2, Instr::Cmp(kind)),
                instruction(
                    3,
                    Instr::Branch {
                        kind: cond,
                        target: 6,
                    },
                ),
                instruction(4, Instr::Iconst(1)),
                instruction(5, Instr::Return),
                instruction(6, Instr::Iconst(0)),
                instruction(7, Instr::Return),
            ],
            handlers: Vec::new(),
            lvt: Vec::new(),
            lvtt: Vec::new(),
            frames: Vec::new(),
        };
        let desc = match &operands {
            TypeRef::Primitive(Primitive::Long) => "(JJ)Z",
            TypeRef::Primitive(Primitive::Float) => "(FF)Z",
            _ => "(DD)Z",
        };
        let method = method("lt", desc, AccessFlags::STATIC, code);
        let class = class(method.clone());
        (class, method)
    }

    fn branch_cond(lifted: &LiftOutput) -> (ValueOp, Vec<ValueId>) {
        for block in &lifted.cfg.blocks {
            if let Term::Branch { cond, .. } = &block.term {
                let value = lifted.values.get(*cond).expect("branch condition");
                return (value.op.clone(), value.args.to_vec());
            }
        }
        panic!("no branch in the lifted method");
    }

    #[test]
    fn a_cmp_and_its_branch_become_one_source_comparison() {
        use crate::model::CondKind;
        // `a < b` on doubles is `dcmpg; ifge` (javac 8): the branch is the
        // *skip* edge, so the source predicate is `!(a < b)`.
        let (class, method) = cmp_method(
            CmpKind::DoubleG,
            CondKind::Ge,
            TypeRef::Primitive(Primitive::Double),
        );
        let lifted = lift(&class, &method, &Budget::default()).expect("lift");
        let (op, args) = branch_cond(&lifted);
        assert!(
            matches!(op, ValueOp::UnOp(crate::model::UnOpKind::Not)),
            "{op:?}"
        );
        let inner = lifted.values.get(args[0]).expect("negated predicate");
        assert!(
            matches!(inner.op, ValueOp::BinOp(BinOpKind::Lt)),
            "{:?}",
            inner.op
        );
        assert_eq!(inner.args.len(), 2);
        // The operands are the two loads, not the `cmp` node.
        for arg in &inner.args {
            let operand = lifted.values.get(*arg).expect("operand");
            assert!(matches!(operand.op, ValueOp::LocalGet(_)), "{operand:?}");
        }
        let cmp = lifted
            .values
            .values
            .iter()
            .position(|value| matches!(value.op, ValueOp::Cmp { .. }))
            .expect("the lift still allocates the cmp node");
        assert_eq!(lifted.values.uses[cmp], 0, "the cmp node must have no use");
    }

    #[test]
    fn a_long_cmp_branch_keeps_the_plain_operator() {
        use crate::model::CondKind;
        // `lcmp` has no NaN, so `ifge` maps to plain `>=`.
        let (class, method) = cmp_method(
            CmpKind::Long,
            CondKind::Ge,
            TypeRef::Primitive(Primitive::Long),
        );
        let lifted = lift(&class, &method, &Budget::default()).expect("lift");
        let (op, args) = branch_cond(&lifted);
        assert!(matches!(op, ValueOp::BinOp(BinOpKind::Ge)), "{op:?}");
        assert_eq!(args.len(), 2);
    }

    #[test]
    fn a_comparison_result_that_escapes_a_branch_is_refused() {
        // No javac lowering stores the sign, but handcrafted/vendor bytecode
        // can: the result must be a method-level refusal, never an expression.
        let int = TypeRef::int();
        let code = CodeView {
            max_stack: 4,
            max_locals: 5,
            code_len: 5,
            instrs: vec![
                instruction(
                    0,
                    Instr::Load {
                        slot: 0,
                        ty: TypeRef::Primitive(Primitive::Long),
                    },
                ),
                instruction(
                    1,
                    Instr::Load {
                        slot: 2,
                        ty: TypeRef::Primitive(Primitive::Long),
                    },
                ),
                instruction(2, Instr::Cmp(CmpKind::Long)),
                instruction(3, Instr::Store { slot: 4, ty: int }),
                instruction(4, Instr::Return),
            ],
            handlers: Vec::new(),
            lvt: Vec::new(),
            lvtt: Vec::new(),
            frames: Vec::new(),
        };
        let method = method("sign", "(JJ)V", AccessFlags::STATIC, code);
        let class = class(method.clone());
        let error = lift(&class, &method, &Budget::default()).expect_err("an escaping cmp");
        assert_eq!(error.code, DiagCode::UnsupportedBytecode);
        assert!(
            error.message.contains("escapes a branch"),
            "{}",
            error.message
        );
    }

    /// The table is the NaN contract: for every operand pair, the predicate the
    /// branch is rewritten to must have the same truth value as the bytecode's
    /// sign test. A "natural" mapping (`fcmpl; ifle` -> `a <= b`) fails here on
    /// the NaN rows, which is exactly the bug this locks down.
    #[test]
    fn cmp_predicate_reproduces_the_nan_sign() {
        use crate::model::CondKind as C;
        let conds = [C::Lt, C::Le, C::Gt, C::Ge, C::Eq, C::Ne];
        let values = [f64::NAN, -1.0, 0.0, 1.0];
        for kind in [
            CmpKind::FloatL,
            CmpKind::FloatG,
            CmpKind::DoubleL,
            CmpKind::DoubleG,
        ] {
            for cond in conds {
                let (op, negated) = cmp_predicate(kind, cond).expect("ordered on int");
                for lhs in values {
                    for rhs in values {
                        let sign = match kind {
                            CmpKind::FloatG | CmpKind::DoubleG => {
                                if lhs < rhs {
                                    -1
                                } else if lhs == rhs {
                                    0
                                } else {
                                    1
                                }
                            }
                            _ => {
                                if lhs < rhs {
                                    -1
                                } else if lhs == rhs {
                                    0
                                } else if lhs > rhs {
                                    1
                                } else {
                                    -1
                                }
                            }
                        };
                        let expected = match cond {
                            C::Lt => sign < 0,
                            C::Le => sign <= 0,
                            C::Gt => sign > 0,
                            C::Ge => sign >= 0,
                            C::Eq => sign == 0,
                            _ => sign != 0,
                        };
                        let base = match op {
                            BinOpKind::Lt => lhs < rhs,
                            BinOpKind::Le => lhs <= rhs,
                            BinOpKind::Gt => lhs > rhs,
                            BinOpKind::Ge => lhs >= rhs,
                            BinOpKind::Eq => lhs == rhs,
                            _ => lhs != rhs,
                        };
                        assert_eq!(
                            base != negated,
                            expected,
                            "{kind:?} {cond:?} lhs={lhs} rhs={rhs}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn a_long_cmp_table_matches_integer_order() {
        use crate::model::CondKind as C;
        for (cond, check) in [
            (C::Lt, (|a: i64, b: i64| a < b) as fn(i64, i64) -> bool),
            (C::Le, |a, b| a <= b),
            (C::Gt, |a, b| a > b),
            (C::Ge, |a, b| a >= b),
            (C::Eq, |a, b| a == b),
            (C::Ne, |a, b| a != b),
        ] {
            let (op, negated) = cmp_predicate(CmpKind::Long, cond).expect("ordered on int");
            for lhs in [-2i64, -1, 0, 1, 2] {
                for rhs in [-2i64, -1, 0, 1, 2] {
                    let base = match op {
                        BinOpKind::Lt => lhs < rhs,
                        BinOpKind::Le => lhs <= rhs,
                        BinOpKind::Gt => lhs > rhs,
                        BinOpKind::Ge => lhs >= rhs,
                        BinOpKind::Eq => lhs == rhs,
                        _ => lhs != rhs,
                    };
                    assert_eq!(base != negated, check(lhs, rhs), "{cond:?} {lhs} {rhs}");
                }
            }
        }
    }

    #[test]
    fn lift_records_uses_def_block_and_bci() {
        let int = TypeRef::int();
        let code = CodeView {
            max_stack: 2,
            max_locals: 2,
            code_len: 8,
            instrs: vec![
                instruction(
                    0,
                    Instr::Load {
                        slot: 0,
                        ty: int.clone(),
                    },
                ),
                instruction(1, Instr::Iconst(1)),
                instruction(2, Instr::BinOp(BinOpKind::Add)),
                instruction(
                    3,
                    Instr::Store {
                        slot: 1,
                        ty: int.clone(),
                    },
                ),
                instruction(
                    4,
                    Instr::Load {
                        slot: 1,
                        ty: int.clone(),
                    },
                ),
                instruction(
                    5,
                    Instr::Load {
                        slot: 1,
                        ty: int.clone(),
                    },
                ),
                instruction(6, Instr::BinOp(BinOpKind::Add)),
                instruction(7, Instr::Return),
            ],
            handlers: Vec::new(),
            lvt: vec![
                LocalVarEntry {
                    slot: 0,
                    name: Arc::from("x"),
                    ty: int.clone(),
                    start_pc: 0,
                    length: 8,
                },
                LocalVarEntry {
                    slot: 1,
                    name: Arc::from("y"),
                    ty: int.clone(),
                    start_pc: 4,
                    length: 4,
                },
            ],
            lvtt: Vec::new(),
            frames: Vec::new(),
        };
        let method = method("f", "(I)I", AccessFlags::STATIC, code);
        let class = class(method.clone());
        let lifted = lift(&class, &method, &Budget::default()).expect("lift");
        assert_eq!(lifted.values.values.len(), 7);
        assert_eq!(lifted.values.uses, vec![1, 1, 1, 0, 1, 1, 1]);
        for value in &lifted.values.values {
            assert_eq!(value.def_block, BlockId(1));
        }
        let bcis: Vec<u32> = lifted.values.values.iter().map(|value| value.bci).collect();
        assert_eq!(bcis, vec![0, 1, 2, 3, 4, 5, 6]);
        assert!(matches!(lifted.values.values[3].op, ValueOp::LocalPut(_)));
        assert_eq!(lifted.ctor_head, None);

        let (_, structured, body) = convert_for(&class, &method);
        assert_eq!(structured.stats.regions, 2);
        assert_eq!(
            body.vars
                .get(LocalId::new(1, 0))
                .and_then(|info| info.name.as_deref()),
            Some("y")
        );
        match &body.root {
            Stmt::Seq(stmts) => {
                assert_eq!(stmts.len(), 2);
                assert!(matches!(stmts[0], Stmt::VarDecl { .. }));
                assert!(matches!(stmts[1], Stmt::Return(Some(_))));
            }
            other => panic!("unexpected root: {other:?}"),
        }
    }

    #[test]
    fn field_put_becomes_an_assignment() {
        let code = CodeView {
            max_stack: 2,
            max_locals: 1,
            code_len: 4,
            instrs: vec![
                instruction(
                    0,
                    Instr::Load {
                        slot: 0,
                        ty: TypeRef::object(),
                    },
                ),
                instruction(1, Instr::Iconst(1)),
                instruction(
                    2,
                    Instr::FieldPut {
                        owner: ClassRef::new("T"),
                        name: Arc::from("f"),
                        desc: TypeRef::int(),
                        is_static: false,
                    },
                ),
                instruction(3, Instr::Return),
            ],
            handlers: Vec::new(),
            lvt: Vec::new(),
            lvtt: Vec::new(),
            frames: Vec::new(),
        };
        let method = method("set", "()V", AccessFlags::empty(), code);
        let class = class(method.clone());
        let (_, _, body) = convert_for(&class, &method);
        match &body.root {
            Stmt::Seq(stmts) => {
                assert_eq!(stmts.len(), 2);
                match &stmts[0] {
                    Stmt::Assign {
                        target:
                            LValue::Field {
                                name, is_static, ..
                            },
                        op: _,
                        value,
                    } => {
                        assert_eq!(&**name, "f");
                        assert!(!is_static);
                        assert!(matches!(value.kind, ExprKind::Const(Constant::Int(1))));
                    }
                    other => panic!("unexpected statement: {other:?}"),
                }
                assert!(matches!(stmts[1], Stmt::Return(None)));
            }
            other => panic!("unexpected root: {other:?}"),
        }
    }

    #[test]
    fn array_store_becomes_an_assignment() {
        let code = CodeView {
            max_stack: 3,
            max_locals: 1,
            code_len: 6,
            instrs: vec![
                instruction(0, Instr::Iconst(2)),
                instruction(
                    1,
                    Instr::NewArray {
                        array: TypeRef::Array(Box::new(TypeRef::int()), 1),
                        given: 1,
                    },
                ),
                instruction(2, Instr::Iconst(0)),
                instruction(3, Instr::Iconst(5)),
                instruction(4, Instr::ArrayStore),
                instruction(5, Instr::Return),
            ],
            handlers: Vec::new(),
            lvt: Vec::new(),
            lvtt: Vec::new(),
            frames: Vec::new(),
        };
        let method = method("a", "()V", AccessFlags::STATIC, code);
        let class = class(method.clone());
        let (_, _, body) = convert_for(&class, &method);
        match &body.root {
            Stmt::Seq(stmts) => {
                assert!(matches!(
                    stmts.first(),
                    Some(Stmt::Assign {
                        target: LValue::Array { .. },
                        ..
                    })
                ));
                assert!(matches!(stmts.last(), Some(Stmt::Return(None))));
            }
            other => panic!("unexpected root: {other:?}"),
        }
    }

    #[test]
    fn monitors_are_translated_before_emit() {
        let code = CodeView {
            max_stack: 1,
            max_locals: 1,
            code_len: 6,
            instrs: vec![
                instruction(
                    0,
                    Instr::Load {
                        slot: 0,
                        ty: TypeRef::object(),
                    },
                ),
                instruction(1, Instr::MonitorEnter),
                instruction(
                    2,
                    Instr::Load {
                        slot: 0,
                        ty: TypeRef::object(),
                    },
                ),
                instruction(3, Instr::MonitorExit),
                instruction(4, Instr::Nop),
                instruction(5, Instr::Return),
            ],
            handlers: Vec::new(),
            lvt: Vec::new(),
            lvtt: Vec::new(),
            frames: Vec::new(),
        };
        let method = method("m", "()V", AccessFlags::empty(), code);
        let class = class(method.clone());
        let (_, _, body) = convert_for(&class, &method);
        match &body.root {
            Stmt::Seq(stmts) => {
                assert!(matches!(stmts.first(), Some(Stmt::MonitorEnter(_))));
                assert!(matches!(stmts.get(1), Some(Stmt::MonitorExit(_))));
                assert!(matches!(stmts.last(), Some(Stmt::Return(None))));
            }
            other => panic!("unexpected root: {other:?}"),
        }
    }

    #[test]
    fn iinc_writes_a_local_without_leaving_a_stack_value() {
        let int = TypeRef::int();
        let code = CodeView {
            max_stack: 1,
            max_locals: 1,
            code_len: 2,
            instrs: vec![
                instruction(0, Instr::Iinc { slot: 0, incr: 1 }),
                instruction(1, Instr::Return),
            ],
            handlers: Vec::new(),
            lvt: vec![LocalVarEntry {
                slot: 0,
                name: Arc::from("x"),
                ty: int,
                start_pc: 0,
                length: 2,
            }],
            lvtt: Vec::new(),
            frames: Vec::new(),
        };
        let method = method("inc", "(I)V", AccessFlags::STATIC, code);
        let class = class(method.clone());
        let lifted = lift(&class, &method, &Budget::default()).expect("lift");
        assert!(lifted
            .cfg
            .block(BlockId(1))
            .is_some_and(|block| { matches!(block.term, Term::Return(None)) }));
        assert_eq!(lifted.values.values.len(), 4);
        assert_eq!(lifted.values.uses, vec![1, 1, 1, 0]);
        let (_, _, body) = convert_for(&class, &method);
        match &body.root {
            Stmt::Seq(stmts) => {
                assert!(matches!(
                    stmts.first(),
                    Some(Stmt::Assign {
                        target: LValue::Local(local),
                        op: Some(BinOpKind::Add),
                        ..
                    }) if *local == LocalId::new(0, 0)
                ));
                assert!(matches!(stmts.last(), Some(Stmt::Return(None))));
            }
            other => panic!("unexpected root: {other:?}"),
        }
    }

    #[test]
    fn multi_dimension_array_keeps_dimension_order() {
        let array = TypeRef::Array(Box::new(TypeRef::int()), 2);
        let code = CodeView {
            max_stack: 2,
            max_locals: 1,
            code_len: 5,
            instrs: vec![
                instruction(0, Instr::Iconst(2)),
                instruction(1, Instr::Iconst(3)),
                instruction(2, Instr::NewArray { array, given: 2 }),
                instruction(3, Instr::Pop),
                instruction(4, Instr::Return),
            ],
            handlers: Vec::new(),
            lvt: Vec::new(),
            lvtt: Vec::new(),
            frames: Vec::new(),
        };
        let method = method("arr", "()V", AccessFlags::STATIC, code);
        let class = class(method.clone());
        let lifted = lift(&class, &method, &Budget::default()).expect("lift");
        let new_array = lifted
            .values
            .values
            .iter()
            .find(|value| matches!(value.op, ValueOp::NewArray { .. }))
            .expect("array value");
        assert_eq!(new_array.args.len(), 2);
        assert_eq!(lifted.values.values[new_array.args[0].0 as usize].bci, 0);
        assert_eq!(lifted.values.values[new_array.args[1].0 as usize].bci, 1);
    }

    #[test]
    fn a_frame_fills_an_unknown_stack_type() {
        let code = CodeView {
            max_stack: 1,
            max_locals: 0,
            code_len: 3,
            instrs: vec![
                instruction(0, Instr::AconstNull),
                instruction(1, Instr::Goto(2)),
                instruction(2, Instr::Return),
            ],
            handlers: Vec::new(),
            lvt: Vec::new(),
            lvtt: Vec::new(),
            frames: vec![StackMapFrame {
                offset: 2,
                locals: Vec::new(),
                stack: vec![FrameType::Object(TypeRef::Class(ClassRef::new(
                    "java/lang/String",
                )))],
            }],
        };
        let method = method("f", "()Ljava/lang/Object;", AccessFlags::STATIC, code);
        let class = class(method.clone());
        let lifted = lift(&class, &method, &Budget::default()).expect("lift");
        assert!(lifted.diags.is_empty());
        let null = lifted
            .values
            .values
            .iter()
            .find(|value| matches!(value.op, ValueOp::Const(crate::model::Constant::Null)))
            .expect("null constant");
        assert_eq!(
            lifted.types.resolved(null.ty),
            TypeRef::Class(ClassRef::new("java/lang/String"))
        );
    }

    #[test]
    fn a_frame_that_conflicts_with_a_declaration_is_dropped() {
        let object = TypeRef::object();
        let code = CodeView {
            max_stack: 0,
            max_locals: 1,
            code_len: 2,
            instrs: vec![
                instruction(0, Instr::Goto(1)),
                instruction(1, Instr::Return),
            ],
            handlers: Vec::new(),
            lvt: vec![LocalVarEntry {
                slot: 0,
                name: Arc::from("o"),
                ty: object,
                start_pc: 0,
                length: 2,
            }],
            lvtt: Vec::new(),
            frames: vec![StackMapFrame {
                offset: 1,
                locals: vec![FrameEntry {
                    ty: FrameType::Object(TypeRef::Class(ClassRef::new("java/lang/String"))),
                    slots: 1,
                }],
                stack: Vec::new(),
            }],
        };
        let method = method("f", "(Ljava/lang/Object;)V", AccessFlags::STATIC, code);
        let class = class(method.clone());
        let lifted = lift(&class, &method, &Budget::default()).expect("lift");
        assert!(
            lifted
                .diags
                .iter()
                .any(|diag| diag.code == DiagCode::DropFrame),
            "expected DropFrame, got {:?}",
            lifted.diags
        );
    }

    /// A frame whose reference is an array type refines a null value to the
    /// array, not to a fake class named `[I` (ADR 0031 decision one).
    #[test]
    fn an_array_frame_refines_a_value_to_the_array_type() {
        let array = TypeRef::Array(Box::new(TypeRef::int()), 1);
        let code = CodeView {
            max_stack: 1,
            max_locals: 0,
            code_len: 3,
            instrs: vec![
                instruction(0, Instr::AconstNull),
                instruction(1, Instr::Goto(2)),
                instruction(2, Instr::Return),
            ],
            handlers: Vec::new(),
            lvt: Vec::new(),
            lvtt: Vec::new(),
            frames: vec![StackMapFrame {
                offset: 2,
                locals: Vec::new(),
                stack: vec![FrameType::Object(array.clone())],
            }],
        };
        let method = method("f", "()Ljava/lang/Object;", AccessFlags::STATIC, code);
        let class = class(method.clone());
        let lifted = lift(&class, &method, &Budget::default()).expect("lift");
        assert!(lifted.diags.is_empty(), "got {:?}", lifted.diags);
        let null = lifted
            .values
            .values
            .iter()
            .find(|value| matches!(value.op, ValueOp::Const(crate::model::Constant::Null)))
            .expect("null constant");
        assert_eq!(lifted.types.resolved(null.ty), array);
    }

    /// An array frame that agrees with the declared array type is evidence, not
    /// a conflict: `declared != TypeRef::Class("[I")` used to drop it.
    #[test]
    fn an_array_frame_that_agrees_with_the_declaration_is_kept() {
        let array = TypeRef::Array(Box::new(TypeRef::int()), 1);
        let code = CodeView {
            max_stack: 0,
            max_locals: 1,
            code_len: 2,
            instrs: vec![
                instruction(0, Instr::Goto(1)),
                instruction(1, Instr::Return),
            ],
            handlers: Vec::new(),
            lvt: vec![LocalVarEntry {
                slot: 0,
                name: Arc::from("a"),
                ty: array.clone(),
                start_pc: 0,
                length: 2,
            }],
            lvtt: Vec::new(),
            frames: vec![StackMapFrame {
                offset: 1,
                locals: vec![FrameEntry {
                    ty: FrameType::Object(array),
                    slots: 1,
                }],
                stack: Vec::new(),
            }],
        };
        let method = method("f", "([I)V", AccessFlags::STATIC, code);
        let class = class(method.clone());
        let lifted = lift(&class, &method, &Budget::default()).expect("lift");
        assert!(
            !lifted
                .diags
                .iter()
                .any(|diag| diag.code == DiagCode::DropFrame),
            "an agreeing array frame must be kept, got {:?}",
            lifted.diags
        );
    }

    #[test]
    fn backward_goto_lifts_as_a_self_loop() {
        let code = CodeView {
            max_stack: 0,
            max_locals: 0,
            code_len: 1,
            instrs: vec![instruction(0, Instr::Goto(0))],
            handlers: Vec::new(),
            lvt: Vec::new(),
            lvtt: Vec::new(),
            frames: Vec::new(),
        };
        let method = method("b", "()V", AccessFlags::STATIC, code);
        let class = class(method.clone());
        let lifted = lift(&class, &method, &Budget::default()).expect("loop lifts");
        let structured = structure::structure(&lifted.cfg).expect("loop structures");
        assert!(structured
            .arena
            .regions
            .iter()
            .any(|region| matches!(region, crate::ir::region::Region::Loop { .. })));
    }

    #[test]
    fn constructor_head_is_captured() {
        let code = CodeView {
            max_stack: 1,
            max_locals: 1,
            code_len: 3,
            instrs: vec![
                instruction(
                    0,
                    Instr::Load {
                        slot: 0,
                        ty: TypeRef::object(),
                    },
                ),
                instruction(
                    1,
                    Instr::Invoke {
                        kind: InvokeKind::Special,
                        owner: ClassRef::new("java/lang/Object"),
                        name: Arc::from("<init>"),
                        desc: MethodDescriptor::parse("()V").expect("descriptor"),
                    },
                ),
                instruction(2, Instr::Return),
            ],
            handlers: Vec::new(),
            lvt: Vec::new(),
            lvtt: Vec::new(),
            frames: Vec::new(),
        };
        let method = method("<init>", "()V", AccessFlags::PUBLIC, code);
        let class = class(method.clone());
        let lifted = lift(&class, &method, &Budget::default()).expect("lift");
        let head = lifted.ctor_head.as_ref().expect("head");
        assert_eq!(head.target, CtorTarget::Super);
        assert!(head.args.is_empty());
        let (_, _, body) = convert_for(&class, &method);
        match &body.root {
            Stmt::Seq(stmts) => {
                assert!(matches!(
                    stmts.first(),
                    Some(Stmt::CtorCall {
                        target: CtorTarget::Super,
                        ..
                    })
                ));
            }
            other => panic!("unexpected root: {other:?}"),
        }
    }

    #[test]
    fn malformed_string_constant_is_unrepresentable() {
        let code = CodeView {
            max_stack: 1,
            max_locals: 0,
            code_len: 2,
            instrs: vec![
                instruction(
                    0,
                    Instr::Ldc(Constant::StringRaw(Arc::from(
                        vec![0x80u8].into_boxed_slice(),
                    ))),
                ),
                instruction(1, Instr::Return),
            ],
            handlers: Vec::new(),
            lvt: Vec::new(),
            lvtt: Vec::new(),
            frames: Vec::new(),
        };
        let method = method("bad", "()V", AccessFlags::STATIC, code);
        let class = class(method.clone());
        let error = lift(&class, &method, &Budget::default()).expect_err("malformed string");
        assert_eq!(error.code, DiagCode::Unrepresentable);
        assert_eq!(error.bci, Some(0));
    }

    #[test]
    fn static_field_read_and_write_are_translated() {
        let field = |bci: u32, put: bool| {
            instruction(
                bci,
                if put {
                    Instr::FieldPut {
                        owner: ClassRef::new("T"),
                        name: Arc::from("counter"),
                        desc: TypeRef::int(),
                        is_static: true,
                    }
                } else {
                    Instr::FieldGet {
                        owner: ClassRef::new("T"),
                        name: Arc::from("counter"),
                        desc: TypeRef::int(),
                        is_static: true,
                    }
                },
            )
        };
        let code = CodeView {
            max_stack: 1,
            max_locals: 0,
            code_len: 6,
            instrs: vec![
                field(0, false),
                instruction(1, Instr::Iconst(1)),
                instruction(2, Instr::BinOp(BinOpKind::Add)),
                field(3, true),
                field(4, false),
                instruction(5, Instr::Return),
            ],
            handlers: Vec::new(),
            lvt: Vec::new(),
            lvtt: Vec::new(),
            frames: Vec::new(),
        };
        let method = method("bump", "()I", AccessFlags::STATIC, code);
        let class = class(method.clone());
        let lifted = lift(&class, &method, &Budget::default()).expect("lift");
        let put = lifted
            .values
            .values
            .iter()
            .find(|value| {
                matches!(
                    value.op,
                    ValueOp::FieldPut {
                        is_static: true,
                        ..
                    }
                )
            })
            .expect("static field put");
        assert_eq!(put.args.len(), 1);
        assert_eq!(put.bci, 3);
        let (_, _, body) = convert_for(&class, &method);
        match &body.root {
            Stmt::Seq(stmts) => {
                match stmts.first() {
                    Some(Stmt::Assign {
                        target:
                            LValue::Field {
                                name,
                                is_static: true,
                                target: None,
                                ..
                            },
                        op,
                        value,
                    }) => {
                        assert_eq!(&**name, "counter");
                        assert_eq!(*op, Some(BinOpKind::Add));
                        assert!(matches!(value.kind, ExprKind::Const(Constant::Int(1))));
                    }
                    other => panic!("unexpected first statement: {other:?}"),
                }
                match stmts.last() {
                    Some(Stmt::Return(Some(value))) => {
                        assert!(matches!(
                            value.kind,
                            ExprKind::FieldGet {
                                is_static: true,
                                ..
                            }
                        ));
                    }
                    other => panic!("unexpected last statement: {other:?}"),
                }
            }
            other => panic!("unexpected root: {other:?}"),
        }
    }

    #[test]
    fn instance_field_read_keeps_this_as_the_target() {
        let code = CodeView {
            max_stack: 1,
            max_locals: 1,
            code_len: 3,
            instrs: vec![
                instruction(
                    0,
                    Instr::Load {
                        slot: 0,
                        ty: TypeRef::object(),
                    },
                ),
                instruction(
                    1,
                    Instr::FieldGet {
                        owner: ClassRef::new("T"),
                        name: Arc::from("value"),
                        desc: TypeRef::int(),
                        is_static: false,
                    },
                ),
                instruction(2, Instr::Return),
            ],
            handlers: Vec::new(),
            lvt: Vec::new(),
            lvtt: Vec::new(),
            frames: Vec::new(),
        };
        let method = method("getValue", "()I", AccessFlags::empty(), code);
        let class = class(method.clone());
        let (_, _, body) = convert_for(&class, &method);
        match &body.root {
            Stmt::Seq(stmts) => match stmts.last() {
                Some(Stmt::Return(Some(value))) => match &value.kind {
                    ExprKind::FieldGet {
                        target: Some(target),
                        name,
                        is_static: false,
                        ..
                    } => {
                        assert_eq!(&**name, "value");
                        assert!(matches!(
                            &target.kind,
                            ExprKind::Local(local) if local.slot == 0 && local.version == 0
                        ));
                    }
                    other => panic!("unexpected field read: {other:?}"),
                },
                other => panic!("unexpected last statement: {other:?}"),
            },
            other => panic!("unexpected root: {other:?}"),
        }
    }

    #[test]
    fn object_creation_value_is_typed_as_the_created_class() {
        let code = CodeView {
            max_stack: 2,
            max_locals: 1,
            code_len: 5,
            instrs: vec![
                instruction(0, Instr::New(ClassRef::new("T"))),
                instruction(1, Instr::Dup),
                instruction(
                    2,
                    Instr::Invoke {
                        kind: InvokeKind::Special,
                        owner: ClassRef::new("T"),
                        name: Arc::from("<init>"),
                        desc: MethodDescriptor::parse("()V").expect("descriptor"),
                    },
                ),
                instruction(
                    3,
                    Instr::Store {
                        slot: 0,
                        ty: TypeRef::object(),
                    },
                ),
                instruction(4, Instr::Return),
            ],
            handlers: Vec::new(),
            lvt: Vec::new(),
            lvtt: Vec::new(),
            frames: Vec::new(),
        };
        let method = method("make", "()V", AccessFlags::STATIC, code);
        let class = class(method.clone());
        let lifted = lift(&class, &method, &Budget::default()).expect("lift");
        let created = lifted
            .values
            .values
            .iter()
            .find(|value| {
                matches!(
                    &value.op,
                    ValueOp::Invoke { kind: InvokeKind::Special, name, .. } if &**name == "<init>"
                )
            })
            .expect("constructor invoke");
        assert_eq!(
            lifted.types.resolved(created.ty),
            TypeRef::Class(ClassRef::new("T"))
        );
        let (_, _, body) = convert_for(&class, &method);
        match &body.root {
            Stmt::Seq(stmts) => match stmts.first() {
                Some(Stmt::VarDecl {
                    init: Some(init), ..
                }) => match &init.kind {
                    ExprKind::Invoke {
                        kind: InvokeKind::Special,
                        name,
                        args,
                        ..
                    } => {
                        assert_eq!(&**name, "<init>");
                        assert!(matches!(
                            args.first().map(|arg| &arg.kind),
                            Some(ExprKind::New(class)) if class.as_str() == "T"
                        ));
                    }
                    other => panic!("unexpected initializer: {other:?}"),
                },
                other => panic!("unexpected first statement: {other:?}"),
            },
            other => panic!("unexpected root: {other:?}"),
        }
    }
}
