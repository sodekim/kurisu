//! Deterministic analyses. The straight-line skeleton only needs def-use;
//! dominators, loops and `split` arrive with control flow.

use crate::ir::cfg::Cfg;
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
    }
    for block in &cfg.blocks {
        match &block.term {
            crate::ir::cfg::Term::Return(Some(value)) | crate::ir::cfg::Term::Throw(value) => {
                add(*value)
            }
            _ => {}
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
