//! Field and method descriptors (JVMS 4.3), plus the interned `ClassRef` and
//! `TypeRef` vocabulary used by every later stage.

use std::fmt;
use std::sync::Arc;

/// Interned internal class name (`pkg/Outer$Inner`), or an array descriptor
/// (`[I`, `[Ljava/lang/String;`) as allowed by the IR contract.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ClassRef(Arc<str>);

impl ClassRef {
    pub(crate) fn new(name: impl Into<Arc<str>>) -> Self {
        Self(name.into())
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }

    /// Dotted source spelling: internal names become `pkg.Outer.Inner`.
    pub(crate) fn source_name(&self) -> String {
        self.0.replace(['/', '$'], ".")
    }

    /// Package in dotted form, or `None` for the default package.
    pub(crate) fn package(&self) -> Option<String> {
        let slash = self.0.rfind('/')?;
        Some(self.0[..slash].replace('/', "."))
    }

    /// Binary simple name (no package).
    pub(crate) fn binary_simple_name(&self) -> &str {
        match self.0.rfind('/') {
            Some(ix) => &self.0[ix + 1..],
            None => &self.0,
        }
    }

    /// Dotted source spelling (ADR 0033 §1): the binary simple name decides
    /// how far the `$` segments nest, the package stays dotted. This is the
    /// *only* implementation of the rule; `NameTable`, signature rendering and
    /// class literals all reach it.
    pub(crate) fn source_type_name(&self) -> String {
        let spelled = spell_simple_name(self.binary_simple_name());
        match self.package() {
            Some(package) => format!("{package}.{spelled}"),
            None => spelled,
        }
    }
}

impl fmt::Display for ClassRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl fmt::Debug for ClassRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&*self.0, f)
    }
}

/// ADR 0033 §1, the three-part rule on one **binary simple name**: an empty
/// segment flattens the whole name; otherwise the *last* segment that starts
/// with an ASCII digit is the top-level boundary (prefix flat, rest nested);
/// otherwise every segment after the first must be a legal identifier, and one
/// that is not flattens the whole name.
fn spell_simple_name(simple: &str) -> String {
    let segments: Vec<&str> = simple.split('$').collect();
    if segments.iter().any(|segment| segment.is_empty()) {
        return simple.to_string();
    }
    if let Some(boundary) = segments
        .iter()
        .rposition(|segment| starts_with_ascii_digit(segment))
    {
        let mut text = segments[..=boundary].join("$");
        for segment in &segments[boundary + 1..] {
            text.push('.');
            text.push_str(segment);
        }
        return text;
    }
    if segments
        .iter()
        .skip(1)
        .all(|segment| is_identifier(segment))
    {
        return segments.join(".");
    }
    simple.to_string()
}

/// Whether `name` is a legal Java identifier. This is the same approximation as
/// `Character.isJavaIdentifierStart/Part` the local-class ladder uses (ADR 0015
/// §7), and the only rejection predicate of ADR 0033 §1.
pub(crate) fn is_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first == '_' || first == '$' || first.is_alphabetic())
        && chars.all(|ch| ch == '_' || ch == '$' || ch.is_alphanumeric())
}

fn starts_with_ascii_digit(segment: &str) -> bool {
    segment
        .as_bytes()
        .first()
        .is_some_and(|byte| byte.is_ascii_digit())
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum Primitive {
    Boolean,
    Byte,
    Char,
    Short,
    Int,
    Long,
    Float,
    Double,
    Void,
}

impl Primitive {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Primitive::Boolean => "boolean",
            Primitive::Byte => "byte",
            Primitive::Char => "char",
            Primitive::Short => "short",
            Primitive::Int => "int",
            Primitive::Long => "long",
            Primitive::Float => "float",
            Primitive::Double => "double",
            Primitive::Void => "void",
        }
    }

    pub(crate) fn descriptor_byte(self) -> u8 {
        match self {
            Primitive::Boolean => b'Z',
            Primitive::Byte => b'B',
            Primitive::Char => b'C',
            Primitive::Short => b'S',
            Primitive::Int => b'I',
            Primitive::Long => b'J',
            Primitive::Float => b'F',
            Primitive::Double => b'D',
            Primitive::Void => b'V',
        }
    }

    pub(crate) fn from_descriptor_byte(byte: u8) -> Option<Self> {
        Some(match byte {
            b'Z' => Primitive::Boolean,
            b'B' => Primitive::Byte,
            b'C' => Primitive::Char,
            b'S' => Primitive::Short,
            b'I' => Primitive::Int,
            b'J' => Primitive::Long,
            b'F' => Primitive::Float,
            b'D' => Primitive::Double,
            b'V' => Primitive::Void,
            _ => return None,
        })
    }

    pub(crate) fn slot_width(self) -> u16 {
        match self {
            Primitive::Long | Primitive::Double => 2,
            _ => 1,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub(crate) enum TypeRef {
    Primitive(Primitive),
    Class(ClassRef),
    /// Element type plus rank; `Array(int, 2)` is `int[][]`.
    Array(Box<TypeRef>, u8),
    /// Print-only intersection type (`(Runnable & Serializable)`), used by the
    /// lambda marker cast. Never enters the solver lattice (ADR 0008 §9).
    Intersection(Vec<TypeRef>),
    /// Only appears before type resolution; never printed by `emit`.
    Unknown,
}

impl TypeRef {
    pub(crate) fn void() -> Self {
        TypeRef::Primitive(Primitive::Void)
    }

    pub(crate) fn int() -> Self {
        TypeRef::Primitive(Primitive::Int)
    }

    pub(crate) fn boolean() -> Self {
        TypeRef::Primitive(Primitive::Boolean)
    }

    pub(crate) fn object() -> Self {
        TypeRef::Class(ClassRef::new("java/lang/Object"))
    }

    pub(crate) fn is_void(&self) -> bool {
        matches!(self, TypeRef::Primitive(Primitive::Void))
    }

    pub(crate) fn is_unknown(&self) -> bool {
        matches!(self, TypeRef::Unknown)
    }

    pub(crate) fn slot_width(&self) -> u16 {
        match self {
            TypeRef::Primitive(p) => p.slot_width(),
            _ => 1,
        }
    }

    /// Rank of an array type, `0` for non-arrays.
    pub(crate) fn rank(&self) -> u8 {
        match self {
            TypeRef::Array(_, rank) => *rank,
            _ => 0,
        }
    }

    /// Type of one array element: drops exactly one dimension.
    ///
    /// `Array(Int, 2)` is `int[][]`, so its element type is `Array(Int, 1)`
    /// (`int[]`), not the base `int`.
    pub(crate) fn element_type(&self) -> Option<TypeRef> {
        match self {
            TypeRef::Array(base, 1) => Some((**base).clone()),
            TypeRef::Array(base, rank) => {
                Some(TypeRef::Array(base.clone(), rank.saturating_sub(1)))
            }
            _ => None,
        }
    }

    /// Source rendering with fully-qualified class names. `emit` may replace
    /// the names through its `NameTable`; `diag` uses this form directly.
    pub(crate) fn source_name(&self) -> String {
        match self {
            TypeRef::Primitive(p) => p.name().to_string(),
            TypeRef::Class(class) => class.source_name(),
            TypeRef::Array(elem, rank) => {
                let mut name = elem.source_name();
                for _ in 0..*rank {
                    name.push_str("[]");
                }
                name
            }
            TypeRef::Intersection(parts) => parts
                .iter()
                .map(TypeRef::source_name)
                .collect::<Vec<_>>()
                .join(" & "),
            TypeRef::Unknown => "?".to_string(),
        }
    }

    pub(crate) fn to_descriptor(&self) -> String {
        match self {
            TypeRef::Primitive(p) => (p.descriptor_byte() as char).to_string(),
            TypeRef::Class(class) => format!("L{};", class.as_str()),
            TypeRef::Array(elem, rank) => {
                let mut out = String::new();
                for _ in 0..*rank {
                    out.push('[');
                }
                out.push_str(&elem.to_descriptor());
                out
            }
            TypeRef::Intersection(parts) => parts
                .first()
                .map(TypeRef::to_descriptor)
                .unwrap_or_else(|| "?".to_string()),
            TypeRef::Unknown => "?".to_string(),
        }
    }
}

impl fmt::Display for TypeRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.source_name())
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct MethodDescriptor {
    pub params: Vec<TypeRef>,
    pub ret: TypeRef,
}

impl MethodDescriptor {
    pub(crate) fn parse(text: &str) -> Result<Self, String> {
        let bytes = text.as_bytes();
        if bytes.first() != Some(&b'(') {
            return Err("method descriptor must start with '('".to_string());
        }
        let mut index = 1;
        let mut params = Vec::new();
        while bytes.get(index) != Some(&b')') {
            let ty = parse_type(bytes, &mut index)?;
            if ty.is_void() {
                return Err("void parameter in method descriptor".to_string());
            }
            params.push(ty);
        }
        index += 1;
        let ret = parse_type(bytes, &mut index)?;
        if index != bytes.len() {
            return Err("trailing bytes in method descriptor".to_string());
        }
        Ok(Self { params, ret })
    }
}

impl fmt::Display for MethodDescriptor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("(")?;
        for param in &self.params {
            f.write_str(&param.to_descriptor())?;
        }
        f.write_str(")")?;
        f.write_str(&self.ret.to_descriptor())
    }
}

pub(crate) fn parse_field_descriptor(text: &str) -> Result<TypeRef, String> {
    let bytes = text.as_bytes();
    let mut index = 0;
    let ty = parse_type(bytes, &mut index)?;
    if ty.is_void() {
        return Err("void field descriptor".to_string());
    }
    if index != bytes.len() {
        return Err("trailing bytes in field descriptor".to_string());
    }
    Ok(ty)
}

/// The single `Class` name → `TypeRef` conversion (ADR 0031 decision one).
///
/// JVMS 8 §4.4.1 lets a `CONSTANT_Class` name an array class, so a classfile
/// boundary hands over `[I` / `[Ljava/lang/String;` just as often as a plain
/// internal name. `TypeRef::Class` must never carry such a descriptor: decode
/// it here, once, and let every later stage see `TypeRef::Array`.
///
/// A descriptor that does not parse degrades to `TypeRef::Unknown`: the caller
/// loses that one piece of evidence, never the frame or the method.
pub(crate) fn class_name_to_type(name: &str) -> TypeRef {
    if !name.starts_with('[') {
        return TypeRef::Class(ClassRef::new(name));
    }
    parse_field_descriptor(name).unwrap_or(TypeRef::Unknown)
}

fn parse_type(bytes: &[u8], index: &mut usize) -> Result<TypeRef, String> {
    let mut rank = 0u16;
    while bytes.get(*index) == Some(&b'[') {
        rank += 1;
        *index += 1;
        if rank > 255 {
            return Err("array rank exceeds 255".to_string());
        }
    }
    let rank = rank as u8;
    let byte = *bytes
        .get(*index)
        .ok_or_else(|| "truncated descriptor".to_string())?;
    *index += 1;
    let base = if byte == b'L' {
        let start = *index;
        while *index < bytes.len() && bytes[*index] != b';' {
            *index += 1;
        }
        if *index >= bytes.len() {
            return Err("unterminated class descriptor".to_string());
        }
        let name = std::str::from_utf8(&bytes[start..*index])
            .map_err(|_| "non-UTF-8 class descriptor".to_string())?;
        *index += 1;
        if name.is_empty() {
            return Err("empty class descriptor".to_string());
        }
        TypeRef::Class(ClassRef::new(name))
    } else {
        let primitive = Primitive::from_descriptor_byte(byte)
            .ok_or_else(|| format!("unknown descriptor byte 0x{byte:02x}"))?;
        TypeRef::Primitive(primitive)
    };
    if rank == 0 {
        Ok(base)
    } else {
        Ok(TypeRef::Array(Box::new(base), rank))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_field_descriptors() {
        assert_eq!(
            parse_field_descriptor("I").ok(),
            Some(TypeRef::Primitive(Primitive::Int))
        );
        assert_eq!(
            parse_field_descriptor("[[Ljava/lang/String;").ok(),
            Some(TypeRef::Array(
                Box::new(TypeRef::Class(ClassRef::new("java/lang/String"))),
                2
            ))
        );
        assert!(parse_field_descriptor("V").is_err());
        assert!(parse_field_descriptor("[I! ").is_err());
    }

    #[test]
    fn a_class_name_decodes_an_array_descriptor() {
        assert_eq!(
            class_name_to_type("java/lang/String"),
            TypeRef::Class(ClassRef::new("java/lang/String"))
        );
        assert_eq!(
            class_name_to_type("[I"),
            TypeRef::Array(Box::new(TypeRef::Primitive(Primitive::Int)), 1)
        );
        assert_eq!(
            class_name_to_type("[[Ljava/lang/String;"),
            TypeRef::Array(
                Box::new(TypeRef::Class(ClassRef::new("java/lang/String"))),
                2
            )
        );
        // A truncated descriptor is one lost fact, not a failure.
        assert!(class_name_to_type("[Ljava/lang/String").is_unknown());
        assert!(class_name_to_type("[").is_unknown());
    }

    #[test]
    fn spells_a_nested_binary_name_with_dots() {
        // ADR 0033 §1: a `$` chain of legal identifiers is a member chain.
        assert_eq!(
            ClassRef::new("Outer$Inner").source_type_name(),
            "Outer.Inner"
        );
        assert_eq!(
            ClassRef::new("pkg/Outer$Deep$Inner").source_type_name(),
            "pkg.Outer.Deep.Inner"
        );
        assert_eq!(
            ClassRef::new("java/util/Map$Entry").source_type_name(),
            "java.util.Map.Entry"
        );
        // A member name may itself carry `$`: the rule splits greedily.
        assert_eq!(ClassRef::new("Outer$A$B").source_type_name(), "Outer.A.B");
        // Unicode letters are identifier characters.
        assert_eq!(ClassRef::new("Outer$Ä").source_type_name(), "Outer.Ä");
    }

    #[test]
    fn spells_the_last_digit_segment_as_the_top_level_boundary() {
        // ADR 0033 §1 rule two: everything up to the *last* segment that starts
        // with an ASCII digit stays flat, the rest nests.
        assert_eq!(
            ClassRef::new("Outer$1Foo$Inner").source_type_name(),
            "Outer$1Foo.Inner"
        );
        assert_eq!(
            ClassRef::new("Outer$1Foo$Mid$Inner").source_type_name(),
            "Outer$1Foo.Mid.Inner"
        );
        assert_eq!(
            ClassRef::new("Outer$1$Inner").source_type_name(),
            "Outer$1.Inner"
        );
        assert_eq!(
            ClassRef::new("pkg/Outer$1Foo$Inner").source_type_name(),
            "pkg.Outer$1Foo.Inner"
        );
        // The last marker segment is the class itself.
        assert_eq!(
            ClassRef::new("Outer$1Foo$1Bar").source_type_name(),
            "Outer$1Foo$1Bar"
        );
        // The two corpus shapes: a local class's self-reference and a local
        // class under a generic member class.
        assert_eq!(
            ClassRef::new("java/util/stream/ReduceOps$1ReducingSink").source_type_name(),
            "java.util.stream.ReduceOps$1ReducingSink"
        );
        assert_eq!(
            ClassRef::new("com/google/common/reflect/Types$ClassOwnership$1LocalClass")
                .source_type_name(),
            "com.google.common.reflect.Types$ClassOwnership$1LocalClass"
        );
    }

    #[test]
    fn spells_an_empty_segment_flat() {
        // ADR 0033 §1 rule one: an empty segment cannot be told apart from a
        // separator, so the whole name stays flat.
        assert_eq!(ClassRef::new("Outer$$").source_type_name(), "Outer$$");
        assert_eq!(
            ClassRef::new("Outer$$Inner").source_type_name(),
            "Outer$$Inner"
        );
        assert_eq!(ClassRef::new("Outer$").source_type_name(), "Outer$");
        assert_eq!(ClassRef::new("$Foo").source_type_name(), "$Foo");
        assert_eq!(ClassRef::new("pkg/$Foo").source_type_name(), "pkg.$Foo");
    }

    #[test]
    fn spells_an_illegal_segment_flat() {
        // ADR 0033 §1 rule three: one illegal segment flattens the whole name.
        assert_eq!(ClassRef::new("Foo-Bar").source_type_name(), "Foo-Bar");
        assert_eq!(
            ClassRef::new("Outer$Foo-Bar").source_type_name(),
            "Outer$Foo-Bar"
        );
        assert_eq!(
            ClassRef::new("pkg/Outer$1x-Nope").source_type_name(),
            "pkg.Outer$1x-Nope"
        );
    }

    #[test]
    fn a_legal_identifier_is_the_rejection_predicate() {
        // ADR 0033 §1: only "the whole binary simple name is not a legal Java
        // identifier" has no source spelling at all (class-level `EmitFailed`).
        assert!(is_identifier("Outer"));
        assert!(is_identifier("Outer$1Foo"));
        assert!(is_identifier("_$x1"));
        assert!(!is_identifier(""));
        assert!(!is_identifier("1Outer"));
        assert!(!is_identifier("Foo-Bar"));
        assert!(!is_identifier("Outer$Foo-Bar"));
    }

    #[test]
    fn parses_method_descriptors() {
        let desc = MethodDescriptor::parse("(IJ)Ljava/lang/Object;").unwrap_or_else(|_| {
            MethodDescriptor {
                params: Vec::new(),
                ret: TypeRef::Unknown,
            }
        });
        assert_eq!(desc.params.len(), 2);
        assert_eq!(desc.ret.source_name(), "java.lang.Object");
        assert_eq!(desc.to_string(), "(IJ)Ljava/lang/Object;");
        assert!(MethodDescriptor::parse("(V)V").is_err());
    }
}
