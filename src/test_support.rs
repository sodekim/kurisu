//! Test-only fixtures: a minimal class-file builder, a STORED zip writer and
//! scratch directories. No JDK is involved, so pool/input unit tests run
//! everywhere and can build shapes javac never emits (cycles, broken headers).

#[cfg(test)]
pub(crate) use imp::*;

#[cfg(test)]
mod imp {
    use std::fs;
    use std::path::{Path, PathBuf};

    /// One method for [`class_bytes_with`].
    pub(crate) struct MethodSpec<'a> {
        pub flags: u16,
        pub name: &'a str,
        pub desc: &'a str,
        /// `None` builds a method without a `Code` attribute.
        pub code: Option<&'a [u8]>,
    }

    /// A fresh, empty scratch directory under `target/test-work`.
    pub(crate) fn scratch(name: &str) -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/test-work")
            .join(name);
        let _ = fs::remove_dir_all(&dir);
        match fs::create_dir_all(&dir) {
            Ok(()) => dir,
            Err(error) => panic!("cannot create scratch dir {}: {error}", dir.display()),
        }
    }

    /// `static int value() { return 1; }` body: `iconst_1; ireturn`.
    pub(crate) const RETURN_ONE: &[u8] = &[0x04, 0xac];

    pub(crate) fn method<'a>(
        name: &'a str,
        desc: &'a str,
        code: Option<&'a [u8]>,
    ) -> MethodSpec<'a> {
        MethodSpec {
            flags: if code.is_some() { 0x0009 } else { 0x0401 },
            name,
            desc,
            code,
        }
    }

    /// Minimal valid classfile: `major`, super `java/lang/Object`, no members.
    pub(crate) fn class_bytes(name: &str, major: u16) -> Vec<u8> {
        class_bytes_with(name, major, "java/lang/Object", &[])
    }

    /// Classfile with an explicit super class and method table.
    pub(crate) fn class_bytes_with(
        name: &str,
        major: u16,
        super_name: &str,
        methods: &[MethodSpec<'_>],
    ) -> Vec<u8> {
        let mut pool = ConstantPool::default();
        let this = pool.class(name);
        let super_class = pool.class(super_name);
        let code_name = pool.utf8("Code");
        let mut method_entries = Vec::new();
        for spec in methods {
            let name_index = pool.utf8(spec.name);
            let desc_index = pool.utf8(spec.desc);
            let mut entry = Vec::new();
            entry.extend(spec.flags.to_be_bytes());
            entry.extend(name_index.to_be_bytes());
            entry.extend(desc_index.to_be_bytes());
            match spec.code {
                None => entry.extend(0u16.to_be_bytes()),
                Some(code) => {
                    entry.extend(1u16.to_be_bytes());
                    entry.extend(code_name.to_be_bytes());
                    let mut info = Vec::new();
                    info.extend(2u16.to_be_bytes());
                    info.extend(1u16.to_be_bytes());
                    info.extend(u32::try_from(code.len()).unwrap_or(u32::MAX).to_be_bytes());
                    info.extend(code);
                    info.extend(0u16.to_be_bytes());
                    info.extend(0u16.to_be_bytes());
                    entry.extend(u32::try_from(info.len()).unwrap_or(u32::MAX).to_be_bytes());
                    entry.extend(info);
                }
            }
            method_entries.push(entry);
        }

        let mut bytes = Vec::new();
        bytes.extend([0xca, 0xfe, 0xba, 0xbe]);
        bytes.extend(0u16.to_be_bytes());
        bytes.extend(major.to_be_bytes());
        bytes.extend(pool.count_plus_one().to_be_bytes());
        for entry in &pool.entries {
            bytes.extend(entry);
        }
        bytes.extend(0x0021u16.to_be_bytes());
        bytes.extend(this.to_be_bytes());
        bytes.extend(super_class.to_be_bytes());
        bytes.extend(0u16.to_be_bytes());
        bytes.extend(0u16.to_be_bytes());
        bytes.extend(
            u16::try_from(method_entries.len())
                .unwrap_or(0)
                .to_be_bytes(),
        );
        for entry in &method_entries {
            bytes.extend(entry);
        }
        bytes.extend(0u16.to_be_bytes());
        bytes
    }

    #[derive(Default)]
    struct ConstantPool {
        entries: Vec<Vec<u8>>,
        next: u16,
    }

    impl ConstantPool {
        fn push(&mut self, entry: Vec<u8>) -> u16 {
            self.entries.push(entry);
            self.next += 1;
            self.next
        }

        fn utf8(&mut self, value: &str) -> u16 {
            let mut entry = vec![1u8];
            entry.extend(u16::try_from(value.len()).unwrap_or(0).to_be_bytes());
            entry.extend(value.as_bytes());
            self.push(entry)
        }

        fn class(&mut self, name: &str) -> u16 {
            let name_index = self.utf8(name);
            let mut entry = vec![7u8];
            entry.extend(name_index.to_be_bytes());
            self.push(entry)
        }

        fn count_plus_one(&self) -> u16 {
            self.next + 1
        }
    }

    /// Write a STORED (uncompressed) zip with the given entries, in order.
    pub(crate) fn write_zip(path: &Path, entries: &[(&str, &[u8])]) {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for (name, data) in entries {
            let crc = crc32(data);
            let offset = u32::try_from(out.len()).unwrap_or(u32::MAX);
            let size = u32::try_from(data.len()).unwrap_or(u32::MAX);
            let name_len = u16::try_from(name.len()).unwrap_or(0);

            out.extend(0x0403_4b50u32.to_le_bytes());
            out.extend(20u16.to_le_bytes());
            out.extend(0u16.to_le_bytes());
            out.extend(0u16.to_le_bytes());
            out.extend(0u16.to_le_bytes());
            out.extend(0u16.to_le_bytes());
            out.extend(crc.to_le_bytes());
            out.extend(size.to_le_bytes());
            out.extend(size.to_le_bytes());
            out.extend(name_len.to_le_bytes());
            out.extend(0u16.to_le_bytes());
            out.extend(name.as_bytes());
            out.extend(*data);

            central.extend(0x0201_4b50u32.to_le_bytes());
            central.extend(20u16.to_le_bytes());
            central.extend(20u16.to_le_bytes());
            central.extend(0u16.to_le_bytes());
            central.extend(0u16.to_le_bytes());
            central.extend(0u16.to_le_bytes());
            central.extend(0u16.to_le_bytes());
            central.extend(crc.to_le_bytes());
            central.extend(size.to_le_bytes());
            central.extend(size.to_le_bytes());
            central.extend(name_len.to_le_bytes());
            central.extend(0u16.to_le_bytes());
            central.extend(0u16.to_le_bytes());
            central.extend(0u16.to_le_bytes());
            central.extend(0u16.to_le_bytes());
            central.extend(0u32.to_le_bytes());
            central.extend(offset.to_le_bytes());
            central.extend(name.as_bytes());
        }
        let central_offset = u32::try_from(out.len()).unwrap_or(u32::MAX);
        let central_size = u32::try_from(central.len()).unwrap_or(u32::MAX);
        out.extend(central);
        let count = u16::try_from(entries.len()).unwrap_or(0);
        out.extend(0x0605_4b50u32.to_le_bytes());
        out.extend(0u16.to_le_bytes());
        out.extend(0u16.to_le_bytes());
        out.extend(count.to_le_bytes());
        out.extend(count.to_le_bytes());
        out.extend(central_size.to_le_bytes());
        out.extend(central_offset.to_le_bytes());
        out.extend(0u16.to_le_bytes());
        if let Err(error) = fs::write(path, out) {
            panic!("cannot write zip {}: {error}", path.display());
        }
    }

    fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xffff_ffffu32;
        for byte in data {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xedb8_8320 & mask);
            }
        }
        !crc
    }

    /// A hand-built `Ctx` for hierarchy tests: supertypes, interfaces, flags
    /// and enclosing links are declared directly, so javac-only shapes
    /// (diamonds, cycles, 300-level chains) are possible.
    pub(crate) struct MapCtx {
        this: crate::model::ClassRef,
        supers: std::collections::BTreeMap<crate::model::ClassRef, Option<crate::model::ClassRef>>,
        interfaces: std::collections::BTreeMap<crate::model::ClassRef, Vec<crate::model::ClassRef>>,
        flags: std::collections::BTreeMap<crate::model::ClassRef, crate::model::AccessFlags>,
        methods: std::collections::BTreeMap<crate::model::ClassRef, Vec<crate::model::MethodInfo>>,
        enclosing: std::collections::BTreeMap<crate::model::ClassRef, crate::model::EnclosingInfo>,
    }

    impl MapCtx {
        pub(crate) fn new(this: &str) -> Self {
            Self {
                this: crate::model::ClassRef::new(this),
                supers: std::collections::BTreeMap::new(),
                interfaces: std::collections::BTreeMap::new(),
                flags: std::collections::BTreeMap::new(),
                methods: std::collections::BTreeMap::new(),
                enclosing: std::collections::BTreeMap::new(),
            }
        }

        pub(crate) fn see_super(&mut self, name: &str, super_name: Option<&str>) {
            self.supers.insert(
                crate::model::ClassRef::new(name),
                super_name.map(crate::model::ClassRef::new),
            );
        }

        pub(crate) fn see_interfaces(&mut self, name: &str, interfaces: &[&str]) {
            self.interfaces.insert(
                crate::model::ClassRef::new(name),
                interfaces
                    .iter()
                    .map(|interface| crate::model::ClassRef::new(*interface))
                    .collect(),
            );
        }

        pub(crate) fn see_flags(&mut self, name: &str, flags: crate::model::AccessFlags) {
            self.flags.insert(crate::model::ClassRef::new(name), flags);
        }

        pub(crate) fn see_method(
            &mut self,
            owner: &str,
            name: &str,
            desc: &str,
            flags: crate::model::AccessFlags,
        ) {
            let info = crate::model::MethodInfo {
                flags,
                name: std::sync::Arc::from(name),
                desc: crate::model::MethodDescriptor::parse(desc).expect("descriptor"),
                signature: None,
                exceptions: Vec::new(),
                code: None,
            };
            self.methods
                .entry(crate::model::ClassRef::new(owner))
                .or_default()
                .push(info);
        }

        pub(crate) fn see_enclosing(&mut self, name: &str, outer: &str, simple: Option<&str>) {
            self.enclosing.insert(
                crate::model::ClassRef::new(name),
                crate::model::EnclosingInfo {
                    outer: crate::model::ClassRef::new(outer),
                    name: simple.map(std::sync::Arc::from),
                },
            );
        }
    }

    impl crate::model::Ctx for MapCtx {
        fn this_class(&self) -> &crate::model::ClassRef {
            &self.this
        }

        fn source_level(&self) -> u32 {
            52
        }

        fn class_ref(&self, internal_name: &str) -> crate::model::ClassRef {
            crate::model::ClassRef::new(internal_name)
        }

        fn super_class(&self, class: &crate::model::ClassRef) -> Option<crate::model::ClassRef> {
            self.supers.get(class).cloned().flatten()
        }

        fn interfaces(&self, class: &crate::model::ClassRef) -> Vec<crate::model::ClassRef> {
            self.interfaces.get(class).cloned().unwrap_or_default()
        }

        fn class_flags(&self, class: &crate::model::ClassRef) -> Option<crate::model::AccessFlags> {
            self.flags.get(class).copied().or_else(|| {
                self.supers
                    .contains_key(class)
                    .then_some(crate::model::AccessFlags::PUBLIC | crate::model::AccessFlags::SUPER)
            })
        }

        fn field(
            &self,
            _owner: &crate::model::ClassRef,
            _name: &str,
            _desc: &crate::model::TypeRef,
        ) -> Option<crate::model::FieldInfo> {
            None
        }

        fn method(
            &self,
            _owner: &crate::model::ClassRef,
            _name: &str,
            _desc: &crate::model::MethodDescriptor,
        ) -> Option<crate::model::MethodInfo> {
            None
        }

        fn methods_named(
            &self,
            owner: &crate::model::ClassRef,
            name: &str,
        ) -> Vec<crate::model::MethodInfo> {
            self.methods
                .get(owner)
                .map(|methods| {
                    methods
                        .iter()
                        .filter(|method| &*method.name == name)
                        .cloned()
                        .collect()
                })
                .unwrap_or_default()
        }

        fn ctor(
            &self,
            _owner: &crate::model::ClassRef,
            _desc: &crate::model::MethodDescriptor,
        ) -> Option<crate::model::MethodInfo> {
            None
        }

        fn enclosing(&self, class: &crate::model::ClassRef) -> Option<crate::model::EnclosingInfo> {
            self.enclosing.get(class).cloned()
        }

        fn is_nested(&self, class: &crate::model::ClassRef) -> bool {
            self.enclosing.contains_key(class)
        }

        fn package_of(&self, class: &crate::model::ClassRef) -> String {
            class.package().unwrap_or_default()
        }

        fn method_code(
            &self,
            _owner: &crate::model::ClassRef,
            _name: &str,
            _desc: &crate::model::MethodDescriptor,
        ) -> crate::model::CodeLookup {
            crate::model::CodeLookup::Unresolved(crate::model::CodeUnresolved::ClassAbsent)
        }
    }
}
