//! IR-A control-flow graph.

use smallvec::SmallVec;

use crate::ir::value::ValueId;
use crate::model::ClassRef;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct BlockId(pub(crate) u32);

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub(crate) struct CatchKind {
    pub(crate) class: Option<ClassRef>,
}

#[derive(Clone, Debug)]
pub(crate) struct ExceptionRange {
    pub start_pc: u32,
    pub end_pc: u32,
    pub handler: BlockId,
    pub catch: CatchKind,
}

#[derive(Clone, Debug)]
pub(crate) struct Block {
    pub id: BlockId,
    pub start_pc: u32,
    pub end_pc: u32,
    /// Instruction-index range in `model::CodeView` (contract §3.1). `convert`
    /// never reads it; statement ownership uses `Value.def_block`.
    #[allow(dead_code)]
    pub instrs: std::ops::Range<usize>,
    /// The block is exactly one `goto` instruction and carries no statements.
    /// `lift` derives it once; `structure` uses it to fold javac's empty
    /// break/continue trampolines without reading instructions.
    pub trampoline: bool,
    pub stack_in: Vec<ValueId>,
    pub term: Term,
    pub succ: SmallVec<[BlockId; 2]>,
    pub pred: SmallVec<[BlockId; 4]>,
}

#[derive(Clone, Debug)]
pub(crate) enum Term {
    Goto(BlockId),
    Branch {
        cond: ValueId,
        if_true: BlockId,
        if_false: BlockId,
    },
    /// `tableswitch`/`lookupswitch` (IR contract §3.2). `cases` is sorted by
    /// key and the keys are unique; both opcodes lower to this one shape.
    Switch {
        key: ValueId,
        cases: Vec<(i32, BlockId)>,
        default: BlockId,
    },
    Return(Option<ValueId>),
    Throw(ValueId),
}

impl Term {
    pub(crate) fn successors(&self) -> SmallVec<[BlockId; 2]> {
        match self {
            Term::Goto(target) => SmallVec::from_slice(&[*target]),
            Term::Branch {
                if_true, if_false, ..
            } => SmallVec::from_slice(&[*if_true, *if_false]),
            Term::Switch { cases, default, .. } => {
                // Two case keys may share a target; the edge is still one edge.
                let mut targets = SmallVec::new();
                targets.push(*default);
                for (_, target) in cases {
                    if *target != *default && !targets.contains(target) {
                        targets.push(*target);
                    }
                }
                targets
            }
            Term::Return(_) | Term::Throw(_) => SmallVec::new(),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Cfg {
    pub blocks: Vec<Block>,
    pub handlers: Vec<ExceptionRange>,
    pub entry: BlockId,
    pub exit: BlockId,
}

impl Cfg {
    pub(crate) fn new(
        blocks: Vec<Block>,
        handlers: Vec<ExceptionRange>,
        entry: BlockId,
        exit: BlockId,
    ) -> Self {
        let mut preds: Vec<SmallVec<[BlockId; 4]>> = vec![SmallVec::new(); blocks.len()];
        for block in &blocks {
            for succ in block.term.successors() {
                if let Some(slot) = preds.get_mut(succ.0 as usize) {
                    slot.push(block.id);
                }
            }
        }
        let blocks = blocks
            .into_iter()
            .enumerate()
            .map(|(index, mut block)| {
                block.id = BlockId(index as u32);
                block.succ = block.term.successors();
                block.pred = preds.get(index).cloned().unwrap_or_default();
                block
            })
            .collect();
        Self {
            blocks,
            handlers,
            entry,
            exit,
        }
    }

    pub(crate) fn block(&self, id: BlockId) -> Option<&Block> {
        self.blocks.get(id.0 as usize)
    }
}
