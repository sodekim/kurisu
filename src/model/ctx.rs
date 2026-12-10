//! The only class-level metadata query surface.

use std::sync::Arc;

use crate::model::{
    AccessFlags, ClassFile, ClassRef, FieldInfo, MethodDescriptor, MethodInfo, TypeRef,
};

/// Enclosing information for nested-class name resolution. `name` is the
/// `InnerClasses.inner_name` when the class file carries one.
#[derive(Clone, Debug)]
#[allow(dead_code)]
pub(crate) struct EnclosingInfo {
    pub outer: ClassRef,
    pub name: Option<Arc<str>>,
}

#[allow(dead_code)] // the fake `Ctx` and full metadata queries land with later stages
pub(crate) trait Ctx {
    fn this_class(&self) -> &ClassRef;
    fn source_level(&self) -> u32;
    fn super_class(&self) -> Option<&ClassRef>;
    fn interfaces(&self) -> &[ClassRef];
    fn class_flags(&self, class: &ClassRef) -> Option<AccessFlags>;
    fn field(&self, owner: &ClassRef, name: &str, desc: &TypeRef) -> Option<FieldInfo>;
    fn method(&self, owner: &ClassRef, name: &str, desc: &MethodDescriptor) -> Option<MethodInfo>;
    fn ctor(&self, owner: &ClassRef, desc: &MethodDescriptor) -> Option<MethodInfo>;
    fn enclosing(&self, class: &ClassRef) -> Option<EnclosingInfo>;
    fn is_nested(&self, class: &ClassRef) -> bool;
    fn package_of(&self, class: &ClassRef) -> &str;
    fn class_ref(&self, internal_name: &str) -> ClassRef;
}

#[allow(dead_code)]
impl Ctx for ClassFile {
    fn this_class(&self) -> &ClassRef {
        &self.this_class
    }

    fn source_level(&self) -> u32 {
        52
    }

    fn super_class(&self) -> Option<&ClassRef> {
        self.super_class.as_ref()
    }

    fn interfaces(&self) -> &[ClassRef] {
        &self.interfaces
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

    fn package_of(&self, _class: &ClassRef) -> &str {
        // v0.1 only needs the package of the input class while assembling a
        // unit; `Unit.package` carries it. External package queries are not
        // used by the straight-line skeleton.
        ""
    }

    fn class_ref(&self, internal_name: &str) -> ClassRef {
        ClassRef::new(internal_name)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::model::{AccessFlags, ClassFile, Constant, FieldInfo, MethodDescriptor, MethodInfo};

    fn sample_class() -> ClassFile {
        let field = Arc::new(FieldInfo {
            flags: AccessFlags::STATIC | AccessFlags::FINAL,
            name: Arc::from("VALUE"),
            desc: TypeRef::int(),
            signature: None,
            constant: Some(Constant::Int(3)),
        });
        let method = Arc::new(MethodInfo {
            flags: AccessFlags::PUBLIC | AccessFlags::STATIC,
            name: Arc::from("main"),
            desc: MethodDescriptor::parse("([Ljava/lang/String;)V").expect("descriptor"),
            signature: None,
            exceptions: Vec::new(),
            code: None,
        });
        ClassFile {
            major: 52,
            access: AccessFlags::PUBLIC,
            signature: None,
            this_class: ClassRef::new("demo/Sample"),
            super_class: Some(ClassRef::new("java/lang/Object")),
            interfaces: vec![ClassRef::new("java/lang/Runnable")],
            fields: vec![field],
            methods: vec![method],
            inner_classes: Vec::new(),
            enclosing: None,
            source_file: None,
        }
    }

    #[test]
    fn class_metadata_queries_are_stable() {
        let class = sample_class();
        assert_eq!(class.this_class().as_str(), "demo/Sample");
        assert_eq!(class.source_level(), 52);
        assert_eq!(
            class.super_class().map(ClassRef::as_str),
            Some("java/lang/Object")
        );
        assert_eq!(class.interfaces().len(), 1);
        assert!(class
            .class_flags(&ClassRef::new("demo/Sample"))
            .is_some_and(|flags| flags.contains(AccessFlags::PUBLIC)));
        assert!(class
            .field(&ClassRef::new("demo/Sample"), "VALUE", &TypeRef::int())
            .is_some_and(|field| matches!(field.constant, Some(Constant::Int(3)))));
        assert!(class
            .method(
                &ClassRef::new("demo/Sample"),
                "main",
                &MethodDescriptor::parse("([Ljava/lang/String;)V").expect("descriptor")
            )
            .is_some());
        assert!(class
            .ctor(
                &ClassRef::new("demo/Sample"),
                &MethodDescriptor::parse("()V").expect("descriptor")
            )
            .is_none());
        assert!(!class.is_nested(&ClassRef::new("demo/Sample")));
        assert_eq!(class.class_ref("demo/Other").as_str(), "demo/Other");
        assert!(class.enclosing(&ClassRef::new("demo/Sample")).is_none());
    }
}
