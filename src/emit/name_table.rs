//! Type-name resolution for the straight-line skeleton.
//!
//! The full contract (two passes, single-type imports, bucket conflicts) lands
//! with the output-layer milestone. Until then names are fully qualified, with
//! `java.lang` stripped for readability. That is always legal Java and keeps
//! the skeleton deterministic without an import collector.

use crate::ir::Unit;
use crate::model::{ClassRef, TypeRef};

#[derive(Clone, Debug)]
pub(crate) struct NameTable {
    root: ClassRef,
}

impl NameTable {
    pub(crate) fn new(unit: &Unit) -> Self {
        Self {
            root: unit.root.name.clone(),
        }
    }

    pub(crate) fn is_root(&self, class: &ClassRef) -> bool {
        class == &self.root
    }

    pub(crate) fn class_name(&self, class: &ClassRef) -> String {
        if class == &self.root {
            return class.top_level_simple_name().to_string();
        }
        let source = class.source_name();
        match source.strip_prefix("java.lang.") {
            Some(simple) if !simple.contains('.') => simple.to_string(),
            _ => source,
        }
    }

    pub(crate) fn type_name(&self, ty: &TypeRef) -> String {
        match ty {
            TypeRef::Primitive(primitive) => primitive.name().to_string(),
            TypeRef::Class(class) => self.class_name(class),
            TypeRef::Array(element, rank) => {
                let mut text = self.type_name(element);
                for _ in 0..*rank {
                    text.push_str("[]");
                }
                text
            }
            TypeRef::Intersection(parts) => parts
                .iter()
                .map(|part| self.type_name(part))
                .collect::<Vec<_>>()
                .join(" & "),
            TypeRef::Unknown => "Object".to_string(),
        }
    }
}
