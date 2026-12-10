//! Class-level initialization folding. The straight-line milestone emits
//! constructor heads from lift and static `ConstantValue` initializers from
//! `prepare`; instance-field recovery and `final` repair land with ADR 0012.

use crate::diag::DiagError;
use crate::ir::Unit;

pub(crate) fn fold(_unit: &mut Unit) -> Result<(), DiagError> {
    Ok(())
}
