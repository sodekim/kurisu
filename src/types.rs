//! Type-solver seams. `lift` already assigns the descriptor/instruction type
//! to every value; the straight-line milestone only needs the coarse/fine
//! passes to make sure `resolved` is populated. Lattice refinement, casts and
//! `coalesce` land with the type milestone.

use crate::ir::Body;

pub(crate) fn coarse(body: &mut Body) {
    resolve_all(body);
}

pub(crate) fn fine(body: &mut Body) {
    resolve_all(body);
}

fn resolve_all(body: &mut Body) {
    for var in &mut body.types.vars {
        if var.resolved.is_none() {
            if !var.lower.is_unknown() {
                var.resolved = Some(var.lower.clone());
            } else if !var.upper.is_unknown() && !var.upper.is_void() {
                var.resolved = Some(var.upper.clone());
            } else {
                var.resolved = Some(crate::model::TypeRef::int());
            }
        }
    }
}
