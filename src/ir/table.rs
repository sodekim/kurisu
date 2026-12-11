//! Type variables and local-variable identities.

use std::sync::Arc;

use crate::ir::value::LocalId;
use crate::model::{SignatureRef, TypeRef};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub(crate) struct TypeVarId(pub(crate) u32);

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TypeVar {
    pub lower: TypeRef,
    pub upper: TypeRef,
    pub resolved: Option<TypeRef>,
    /// Declaration-site generic signature; printing only, never part of the
    /// solver lattice.
    pub signature: Option<SignatureRef>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct TypeTable {
    pub vars: Vec<TypeVar>,
}

impl TypeTable {
    pub(crate) fn add(&mut self, lower: TypeRef, upper: TypeRef) -> TypeVarId {
        let id = TypeVarId(self.vars.len() as u32);
        self.vars.push(TypeVar {
            lower,
            upper,
            resolved: None,
            signature: None,
        });
        id
    }

    pub(crate) fn add_resolved(&mut self, ty: TypeRef) -> TypeVarId {
        let id = self.add(ty.clone(), ty);
        if let Some(var) = self.vars.get_mut(id.0 as usize) {
            var.resolved = Some(var.lower.clone());
        }
        id
    }

    pub(crate) fn get(&self, id: TypeVarId) -> Option<&TypeVar> {
        self.vars.get(id.0 as usize)
    }

    /// The type printed for a value or declaration. `Unknown` never escapes:
    /// references fall back to `Object`, everything else to `int`.
    pub(crate) fn resolved(&self, id: TypeVarId) -> TypeRef {
        let Some(var) = self.get(id) else {
            // A dangling `TypeVarId` is an internal bug, but `resolved` is
            // also the printing path; never leak `Unknown` into output.
            return TypeRef::int();
        };
        if let Some(resolved) = &var.resolved {
            if !resolved.is_unknown() {
                return resolved.clone();
            }
        }
        if !var.lower.is_unknown() {
            return var.lower.clone();
        }
        if !var.upper.is_unknown() && !var.upper.is_void() {
            return var.upper.clone();
        }
        TypeRef::int()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct VarInfo {
    pub local: LocalId,
    pub name: Option<Arc<str>>,
    pub ty: TypeVarId,
    pub decl_bci: Option<u32>,
    /// LVT scope. `Some` means this is a source variable and is never inlined.
    pub range: Option<(u32, u32)>,
    pub is_param: bool,
    pub is_this: bool,
    /// True for temporaries materialized by `convert`; named `t<k>`.
    pub synthetic: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct VarTable {
    pub vars: Vec<VarInfo>,
}

impl VarTable {
    pub(crate) fn insert(&mut self, info: VarInfo) {
        self.vars.push(info);
    }

    pub(crate) fn index_of(&self, local: LocalId) -> Option<usize> {
        self.vars.iter().position(|info| info.local == local)
    }

    pub(crate) fn get(&self, local: LocalId) -> Option<&VarInfo> {
        self.index_of(local).and_then(|index| self.vars.get(index))
    }

    pub(crate) fn get_mut(&mut self, local: LocalId) -> Option<&mut VarInfo> {
        let index = self.index_of(local)?;
        self.vars.get_mut(index)
    }
}
