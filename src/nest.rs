//! Nested-class lowering. The straight-line milestone has no `this$k`
//! rewriting yet; `prepare` rejects nested-class inputs explicitly so the
//! boundary is visible instead of emitting a broken top-level class.

use crate::diag::DiagError;
use crate::ir::Cfg;
use crate::model::{nest_plan, ClassFile, NestPlan};

pub(crate) fn plan(class: &ClassFile) -> NestPlan {
    nest_plan(class)
}

pub(crate) fn lower(_cfg: &mut Cfg, _plan: &NestPlan) -> Result<(), DiagError> {
    Ok(())
}
