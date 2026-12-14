//! The only class-level metadata query surface.

use std::sync::Arc;

use crate::model::{
    AccessFlags, ClassRef, CodeView, FieldInfo, MethodDescriptor, MethodInfo, TypeRef,
};

/// Enclosing information for nested-class name resolution. `name` is the
/// `InnerClasses.inner_name` when the class file carries one.
#[derive(Clone, Debug)]
#[allow(dead_code)]
pub(crate) struct EnclosingInfo {
    pub outer: ClassRef,
    pub name: Option<Arc<str>>,
}

/// Why a source could not turn a class name into metadata (ADR 0016 §4).
///
/// `InvalidClassfile` covers bytes that are not a parsable major-52 classfile,
/// `TooLarge` an external entry beyond `max_external_class_bytes`, and `Io` a
/// read that failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub(crate) enum Failure {
    InvalidClassfile,
    TooLarge,
    Io,
}

/// Which output-unit pool budget stopped a lookup (ADR 0016 §4/§7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BudgetKind {
    ExternalLoads,
    SiblingCodeFetches,
}

/// Why a method body could not be handed out. A bare `Option` cannot tell
/// "class missing" from "method has no code" from "budget exhausted", and the
/// callers need that difference (ADR 0016 §5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub(crate) enum CodeUnresolved {
    ClassAbsent,
    ClassFailed(Failure),
    MethodMissing,
    Budget(BudgetKind),
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub(crate) enum CodeLookup {
    /// The method exists and has a `Code` attribute.
    Found(Arc<CodeView>),
    /// The method exists but is abstract/native, so it has no body.
    NoCode,
    /// The owner class or the method was not available.
    Unresolved(CodeUnresolved),
}

#[allow(dead_code)] // the fake `Ctx` and full metadata queries land with later stages
pub(crate) trait Ctx {
    fn this_class(&self) -> &ClassRef;
    fn source_level(&self) -> u32;
    fn class_ref(&self, internal_name: &str) -> ClassRef;
    fn super_class(&self, class: &ClassRef) -> Option<ClassRef>;
    fn interfaces(&self, class: &ClassRef) -> Vec<ClassRef>;
    fn class_flags(&self, class: &ClassRef) -> Option<AccessFlags>;
    fn field(&self, owner: &ClassRef, name: &str, desc: &TypeRef) -> Option<FieldInfo>;
    fn method(&self, owner: &ClassRef, name: &str, desc: &MethodDescriptor) -> Option<MethodInfo>;
    /// Owned snapshot of every method named `name` declared by `owner`, with
    /// `code` stripped. Read-only: it serves only `@Override` existence
    /// queries and never produces a binding (ADR 0016 §5, ADR 0023 §9.1).
    fn methods_named(&self, owner: &ClassRef, name: &str) -> Vec<MethodInfo>;
    fn ctor(&self, owner: &ClassRef, desc: &MethodDescriptor) -> Option<MethodInfo>;
    fn enclosing(&self, class: &ClassRef) -> Option<EnclosingInfo>;
    fn is_nested(&self, class: &ClassRef) -> bool;
    fn package_of(&self, class: &ClassRef) -> String;
    /// Method body by owner/name/descriptor. `this` answers from the complete
    /// classfile the pipeline is processing; every other class goes through the
    /// pool and needs a code fetch (ADR 0016 §5).
    fn method_code(&self, owner: &ClassRef, name: &str, desc: &MethodDescriptor) -> CodeLookup;
}

/// Test double: the v0.1 "this only" view. Product code has exactly one `Ctx`
/// implementation (`classpool::PoolView`); module tests keep building a bare
/// classfile and expect every other class to be unknown.
#[cfg(test)]
impl Ctx for crate::model::ClassFile {
    fn this_class(&self) -> &ClassRef {
        &self.this_class
    }

    fn source_level(&self) -> u32 {
        52
    }

    fn class_ref(&self, internal_name: &str) -> ClassRef {
        ClassRef::new(internal_name)
    }

    fn super_class(&self, class: &ClassRef) -> Option<ClassRef> {
        if class == &self.this_class {
            self.super_class.clone()
        } else {
            None
        }
    }

    fn interfaces(&self, class: &ClassRef) -> Vec<ClassRef> {
        if class == &self.this_class {
            self.interfaces.clone()
        } else {
            Vec::new()
        }
    }

    fn class_flags(&self, class: &ClassRef) -> Option<AccessFlags> {
        if class == &self.this_class {
            return Some(self.access);
        }
        self.inner_classes
            .iter()
            .find(|entry| &entry.inner == class)
            .map(|entry| entry.flags)
    }

    fn field(&self, owner: &ClassRef, name: &str, desc: &TypeRef) -> Option<FieldInfo> {
        if owner != &self.this_class {
            return None;
        }
        self.field_info(name, desc).map(|field| (**field).clone())
    }

    fn method(&self, owner: &ClassRef, name: &str, desc: &MethodDescriptor) -> Option<MethodInfo> {
        if owner != &self.this_class {
            return None;
        }
        self.method_info(name, desc)
            .map(|method| (**method).clone())
    }

    fn methods_named(&self, owner: &ClassRef, name: &str) -> Vec<MethodInfo> {
        if owner != &self.this_class {
            return Vec::new();
        }
        self.methods
            .iter()
            .filter(|method| &*method.name == name)
            .map(|method| {
                let mut info = (**method).clone();
                info.code = None;
                info
            })
            .collect()
    }

    fn ctor(&self, owner: &ClassRef, desc: &MethodDescriptor) -> Option<MethodInfo> {
        self.method(owner, "<init>", desc)
    }

    fn enclosing(&self, class: &ClassRef) -> Option<EnclosingInfo> {
        if class != &self.this_class {
            return None;
        }
        if let Some(enclosing) = &self.enclosing {
            let name = self
                .inner_classes
                .iter()
                .find(|entry| entry.inner == self.this_class)
                .and_then(|entry| entry.inner_name.clone());
            return Some(EnclosingInfo {
                outer: enclosing.class.clone(),
                name,
            });
        }
        self.inner_classes
            .iter()
            .find(|entry| entry.inner == self.this_class)
            .and_then(|entry| {
                entry.outer.as_ref().map(|outer| EnclosingInfo {
                    outer: outer.clone(),
                    name: entry.inner_name.clone(),
                })
            })
    }

    fn is_nested(&self, class: &ClassRef) -> bool {
        self.enclosing(class).is_some()
    }

    fn package_of(&self, class: &ClassRef) -> String {
        class.package().unwrap_or_default()
    }

    fn method_code(&self, owner: &ClassRef, name: &str, desc: &MethodDescriptor) -> CodeLookup {
        if owner != &self.this_class {
            return CodeLookup::Unresolved(CodeUnresolved::ClassAbsent);
        }
        match self.method_info(name, desc) {
            None => CodeLookup::Unresolved(CodeUnresolved::MethodMissing),
            Some(method) => match &method.code {
                Some(code) => CodeLookup::Found(Arc::new(code.clone())),
                None => CodeLookup::NoCode,
            },
        }
    }
}
