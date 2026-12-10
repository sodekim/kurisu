//! Control tree. Only the shapes produced by the straight-line skeleton are
//! constructed here; the control-flow milestone fills in the remaining
//! variants and their invariants.

use crate::ir::cfg::BlockId;
use crate::ir::value::ValueId;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub(crate) struct RegionId(pub(crate) u32);

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
#[allow(dead_code)]
pub(crate) struct LabelId(pub(crate) u32);

#[derive(Clone, Debug, Default)]
#[allow(dead_code)]
pub(crate) struct LabelAllocator {
    pub next: u32,
}

impl LabelAllocator {
    #[allow(dead_code)]
    pub(crate) fn alloc(&mut self) -> LabelId {
        let id = LabelId(self.next);
        self.next += 1;
        id
    }
}

#[derive(Clone, Debug)]
pub(crate) enum Region {
    Block(BlockId),
    Seq(Vec<RegionId>),
    If {
        branch: BlockId,
        then_: RegionId,
        else_: Option<RegionId>,
        follow: Option<BlockId>,
    },
    #[allow(dead_code)] // terminal leaves; the If milestone emits them as Block terms.
    Return(Option<ValueId>),
    #[allow(dead_code)]
    Throw(ValueId),
}

#[derive(Clone, Debug, Default)]
pub(crate) struct RegionArena {
    pub regions: Vec<Region>,
    pub labels: LabelAllocator,
}

impl RegionArena {
    pub(crate) fn push(&mut self, region: Region) -> RegionId {
        let id = RegionId(self.regions.len() as u32);
        self.regions.push(region);
        id
    }

    pub(crate) fn get(&self, id: RegionId) -> Option<&Region> {
        self.regions.get(id.0 as usize)
    }
}
