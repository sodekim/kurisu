//! Pool-facing entry to the synthetic-member shape extractors (ADR 0022 §11).
//!
//! The decoders are pure functions over `CodeView`, so they live in
//! `model::shapes` next to the metadata they read; this module is where the
//! pool and the unit planner reach them, under the names ADR 0022 §11 fixes.
//! A cross-classfile body is never lifted into IR-A: `CodeView` in, an
//! [`AccessorShape`](crate::model::AccessorShape) or a switch map out.

#[allow(unused_imports)]
pub(crate) use crate::model::shapes::{
    decode_accessor as accessor_shape, decode_switch_map as switch_map_shape, is_switch_map_holder,
};
