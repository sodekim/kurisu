//! `invokedynamic` lowering. The straight-line milestone rejects dynamic call
//! sites in `lift`; this stage is the seam the lambda milestone fills.

use crate::diag::DiagError;
use crate::ir::Cfg;

pub(crate) fn lower(_cfg: &mut Cfg) -> Result<(), DiagError> {
    Ok(())
}
