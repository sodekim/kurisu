//! CFG -> Region. Only the straight-line shape (a single body block) is
//! recognized here; If/Loop/Switch/Try and the E/D/S fallbacks follow in the
//! control-flow milestone.

use crate::ir::cfg::{BlockId, Cfg};
use crate::ir::{Region, RegionArena};

#[derive(Clone, Debug)]
pub(crate) struct StructureOutput {
    pub arena: RegionArena,
    pub stats: crate::diag::StructureStats,
}

pub(crate) fn structure(cfg: &Cfg) -> StructureOutput {
    let mut arena = RegionArena::default();
    let body = cfg
        .blocks
        .iter()
        .find(|block| block.id != cfg.entry && block.id != cfg.exit)
        .map(|block| block.id)
        .unwrap_or(BlockId(0));
    let block = arena.push(Region::Block(body));
    let _root = arena.push(Region::Seq(vec![block]));
    let stats = crate::diag::StructureStats {
        blocks: cfg.blocks.len() as u32,
        regions: arena.regions.len() as u32,
        labels: 0,
        escape_edges: 0,
        copied_blocks: 0,
        dispatchers: 0,
        fallback_level: crate::diag::FallbackLevel::None,
        reasons: Vec::new(),
    };
    StructureOutput { arena, stats }
}
