//! JVMS 4.7.9.1 generic signatures: parse, validate against the erased
//! descriptor, and print. Signatures are print-only evidence (ADR 0002 §11):
//! the type solver never reads them.

use std::fmt::Write as _;
use std::sync::Arc;

use crate::model::{ClassRef, MethodDescriptor, Primitive, TypeRef};

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct SignatureRef(pub(crate) Arc<str>);

impl SignatureRef {
    pub(crate) fn new(raw: impl Into<Arc<str>>) -> Self {
        Self(raw.into())
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct TypeParam {
    pub name: String,
    pub bounds: Vec<TypeSig>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct MethodSig {
    pub type_params: Vec<TypeParam>,
    pub params: Vec<TypeSig>,
    pub ret: TypeSig,
    pub throws: Vec<TypeSig>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct ClassSig {
    pub type_params: Vec<TypeParam>,
    pub super_: TypeSig,
    pub interfaces: Vec<TypeSig>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum TypeSig {
    Primitive(Primitive),
    Class(ClassSigType),
    Array(Box<TypeSig>),
    Var(String),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct ClassSigType {
    pub segments: Vec<ClassSegment>,
    pub args: Vec<TypeArg>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct ClassSegment {
    pub name: String,
    pub args: Vec<TypeArg>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum TypeArg {
    Any,
    Exact(TypeSig),
    Extends(TypeSig),
    Super(TypeSig),
}

impl ClassSigType {
    /// Source name used for the names pass' type-shadow set.
    pub(crate) fn binary_for_names(&self) -> String {
        self.binary().source_name()
    }

    fn binary(&self) -> ClassRef {
        let mut name = self
            .segments
            .first()
            .map(|segment| segment.name.clone())
            .unwrap_or_default();
        for segment in self.segments.iter().skip(1) {
            name.push('$');
            name.push_str(&segment.name);
        }
        ClassRef::new(name)
    }

    /// ADR 0033 §3: the class name comes from the caller's spelling function.
    /// The signature already fixes the nesting of its own segments, so only the
    /// *first* segment (the one that can carry a package and a `$` chain) is
    /// re-spelled; a later segment is a member name and may itself contain `$`.
    fn render(&self, name: &dyn Fn(&ClassRef) -> String) -> String {
        let mut text = String::new();
        for (index, segment) in self.segments.iter().enumerate() {
            if index == 0 {
                text.push_str(&name(&ClassRef::new(segment.name.as_str())));
            } else {
                text.push('.');
                text.push_str(&segment.name);
            }
            text.push_str(&render_args(&segment.args, name));
        }
        if self.segments.is_empty() {
            text.push_str(&name(&self.binary()));
        }
        text.push_str(&render_args(&self.args, name));
        text
    }
}

pub(crate) fn parse_field(text: &str) -> Result<TypeSig, String> {
    let mut parser = Parser::new(text);
    let ty = parser.type_sig()?;
    parser.finish()?;
    Ok(ty)
}

pub(crate) fn parse_method(text: &str) -> Result<MethodSig, String> {
    let mut parser = Parser::new(text);
    let type_params = parser.type_params()?;
    parser.expect(b'(')?;
    let mut params = Vec::new();
    while parser.peek() != Some(b')') {
        params.push(parser.type_sig()?);
    }
    parser.expect(b')')?;
    let ret = parser.result()?;
    let mut throws = Vec::new();
    while parser.peek() == Some(b'^') {
        parser.pos = parser.pos.saturating_add(1);
        if parser.peek() == Some(b'T') {
            throws.push(parser.type_sig()?);
        } else {
            throws.push(parser.class_sig()?);
        }
    }
    parser.finish()?;
    Ok(MethodSig {
        type_params,
        params,
        ret,
        throws,
    })
}

pub(crate) fn parse_class(text: &str) -> Result<ClassSig, String> {
    let mut parser = Parser::new(text);
    let type_params = parser.type_params()?;
    let super_ = parser.class_sig()?;
    let mut interfaces = Vec::new();
    while !parser.done() {
        interfaces.push(parser.class_sig()?);
    }
    Ok(ClassSig {
        type_params,
        super_,
        interfaces,
    })
}

/// Erased type of a signature node. Type variables erase to their first
/// bound, or `Object` without one.
pub(crate) fn erasure(ty: &TypeSig, params: &[TypeParam]) -> TypeRef {
    match ty {
        TypeSig::Primitive(primitive) => TypeRef::Primitive(*primitive),
        TypeSig::Class(class) => TypeRef::Class(class.binary()),
        TypeSig::Array(elem) => match erasure(elem, params) {
            TypeRef::Array(inner, rank) => TypeRef::Array(inner, rank.saturating_add(1)),
            other => TypeRef::Array(Box::new(other), 1),
        },
        TypeSig::Var(name) => params
            .iter()
            .find(|param| &param.name == name)
            .and_then(|param| param.bounds.first())
            .map(|bound| erasure(bound, params))
            .unwrap_or_else(TypeRef::object),
    }
}

pub(crate) fn render_type(ty: &TypeSig, name: &dyn Fn(&ClassRef) -> String) -> String {
    match ty {
        TypeSig::Primitive(primitive) => primitive.name().to_string(),
        TypeSig::Class(class) => class.render(name),
        TypeSig::Array(elem) => format!("{}[]", render_type(elem, name)),
        TypeSig::Var(name) => name.clone(),
    }
}

/// `name` is the unit's class-name function (`NameTable::class_name`); `model`
/// never reaches into `emit` (ADR 0033 §3).
pub(crate) fn render_type_params(
    params: &[TypeParam],
    name: &dyn Fn(&ClassRef) -> String,
) -> String {
    if params.is_empty() {
        return String::new();
    }
    let mut out = String::from("<");
    for (index, param) in params.iter().enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        out.push_str(&param.name);
        let bounds: Vec<&TypeSig> = param
            .bounds
            .iter()
            .filter(|bound| !matches!(bound, TypeSig::Class(class) if class.binary().as_str() == "java/lang/Object" && class.args.is_empty()))
            .collect();
        for (bound_index, bound) in bounds.iter().enumerate() {
            if bound_index == 0 {
                out.push_str(" extends ");
            } else {
                out.push_str(" & ");
            }
            out.push_str(&render_type(bound, name));
        }
    }
    out.push('>');
    out
}

/// Keep a signature only when its erasure agrees with the descriptor
/// (ADR 0002 §11; emit contract §5.1).
pub(crate) fn validate_field(sig: &TypeSig, desc: &TypeRef, class_params: &[TypeParam]) -> bool {
    erasure(sig, class_params) == *desc
}

pub(crate) fn validate_method(
    sig: &MethodSig,
    desc: &MethodDescriptor,
    class_params: &[TypeParam],
) -> bool {
    if sig.params.len() != desc.params.len() {
        return false;
    }
    let mut type_params = sig.type_params.clone();
    type_params.extend_from_slice(class_params);
    let type_params = &type_params;
    if sig
        .params
        .iter()
        .zip(desc.params.iter())
        .any(|(param, desc)| erasure(param, type_params) != *desc)
    {
        return false;
    }
    erasure(&sig.ret, type_params) == desc.ret
}

/// Whether every `TypeSig::Var` in `ty` is declared by `params` (ADR 0035 §1).
/// A bare type variable with no declaration has no source form in a standalone
/// class; `erasure` would silently turn it into `Object`, so the self-
/// containment gate asks this question before `validate_*` decides to print.
pub(crate) fn vars_in_scope(ty: &TypeSig, params: &[TypeParam]) -> bool {
    match ty {
        TypeSig::Primitive(_) => true,
        TypeSig::Var(name) => params.iter().any(|param| &param.name == name),
        TypeSig::Array(elem) => vars_in_scope(elem, params),
        TypeSig::Class(class) => class_vars_in_scope(class, params),
    }
}

fn class_vars_in_scope(class: &ClassSigType, params: &[TypeParam]) -> bool {
    class
        .args
        .iter()
        .all(|arg| type_arg_vars_in_scope(arg, params))
        && class.segments.iter().all(|segment| {
            segment
                .args
                .iter()
                .all(|arg| type_arg_vars_in_scope(arg, params))
        })
}

fn type_arg_vars_in_scope(arg: &TypeArg, params: &[TypeParam]) -> bool {
    match arg {
        TypeArg::Any => true,
        TypeArg::Exact(ty) | TypeArg::Extends(ty) | TypeArg::Super(ty) => vars_in_scope(ty, params),
    }
}

/// The class signature's own type parameters are the only ones in scope for
/// its bounds, supertype and interfaces.
pub(crate) fn class_sig_vars_in_scope(sig: &ClassSig) -> bool {
    let params = &sig.type_params;
    params.iter().all(|param| {
        param
            .bounds
            .iter()
            .all(|bound| vars_in_scope(bound, params))
    }) && vars_in_scope(&sig.super_, params)
        && sig
            .interfaces
            .iter()
            .all(|iface| vars_in_scope(iface, params))
}

/// A field signature sees the enclosing class's type parameters only.
pub(crate) fn field_sig_vars_in_scope(sig: &TypeSig, class_params: &[TypeParam]) -> bool {
    vars_in_scope(sig, class_params)
}

/// A method signature sees its own type parameters plus the class's.
pub(crate) fn method_sig_vars_in_scope(sig: &MethodSig, class_params: &[TypeParam]) -> bool {
    let mut params = sig.type_params.clone();
    params.extend_from_slice(class_params);
    sig.type_params.iter().all(|param| {
        param
            .bounds
            .iter()
            .all(|bound| vars_in_scope(bound, &params))
    }) && sig.params.iter().all(|ty| vars_in_scope(ty, &params))
        && vars_in_scope(&sig.ret, &params)
        && sig.throws.iter().all(|ty| vars_in_scope(ty, &params))
}

pub(crate) fn validate_class(
    sig: &ClassSig,
    super_: Option<&ClassRef>,
    interfaces: &[ClassRef],
) -> bool {
    if let Some(super_) = super_ {
        if erasure(&sig.super_, &sig.type_params) != TypeRef::Class(super_.clone()) {
            return false;
        }
    }
    let mut expected: Vec<&ClassRef> = interfaces.iter().collect();
    for iface in &sig.interfaces {
        let TypeRef::Class(class) = erasure(iface, &sig.type_params) else {
            return false;
        };
        if let Some(position) = expected.iter().position(|candidate| **candidate == class) {
            expected.remove(position);
        } else {
            return false;
        }
    }
    expected.is_empty()
}

struct Parser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            bytes: text.as_bytes(),
            pos: 0,
        }
    }

    fn done(&self) -> bool {
        self.pos >= self.bytes.len()
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn expect(&mut self, byte: u8) -> Result<(), String> {
        if self.peek() == Some(byte) {
            self.pos = self.pos.saturating_add(1);
            Ok(())
        } else {
            Err(format!("expected '{}' at {}", byte as char, self.pos))
        }
    }

    fn finish(&mut self) -> Result<(), String> {
        if self.done() {
            Ok(())
        } else {
            Err(format!("trailing signature bytes at {}", self.pos))
        }
    }

    fn type_params(&mut self) -> Result<Vec<TypeParam>, String> {
        let mut params = Vec::new();
        if self.peek() != Some(b'<') {
            return Ok(params);
        }
        self.pos = self.pos.saturating_add(1);
        while self.peek() != Some(b'>') {
            let name = self.identifier(b':');
            self.expect(b':')?;
            let mut bounds = Vec::new();
            if self.peek() != Some(b':') && self.peek() != Some(b'>') {
                bounds.push(self.type_sig()?);
            }
            while self.peek() == Some(b':') {
                self.pos = self.pos.saturating_add(1);
                bounds.push(self.type_sig()?);
            }
            params.push(TypeParam { name, bounds });
        }
        self.expect(b'>')?;
        Ok(params)
    }

    fn identifier(&mut self, stop: u8) -> String {
        let start = self.pos;
        while let Some(byte) = self.peek() {
            if byte == stop {
                break;
            }
            self.pos = self.pos.saturating_add(1);
        }
        String::from_utf8_lossy(&self.bytes[start..self.pos]).into_owned()
    }

    fn result(&mut self) -> Result<TypeSig, String> {
        if self.peek() == Some(b'V') {
            self.pos = self.pos.saturating_add(1);
            return Ok(TypeSig::Primitive(Primitive::Void));
        }
        self.type_sig()
    }

    fn type_sig(&mut self) -> Result<TypeSig, String> {
        let byte = self.peek().ok_or_else(|| "truncated type".to_string())?;
        if let Some(primitive) = Primitive::from_descriptor_byte(byte) {
            self.pos = self.pos.saturating_add(1);
            return Ok(TypeSig::Primitive(primitive));
        }
        match byte {
            b'[' => {
                self.pos = self.pos.saturating_add(1);
                Ok(TypeSig::Array(Box::new(self.type_sig()?)))
            }
            b'T' => {
                self.pos = self.pos.saturating_add(1);
                let name = self.identifier(b';');
                self.expect(b';')?;
                Ok(TypeSig::Var(name))
            }
            b'L' => self.class_sig(),
            other => Err(format!("unknown signature byte 0x{other:02x}")),
        }
    }

    fn class_sig(&mut self) -> Result<TypeSig, String> {
        self.expect(b'L')?;
        let mut segments = Vec::new();
        loop {
            let start = self.pos;
            while let Some(byte) = self.peek() {
                if matches!(byte, b'<' | b'.' | b';') {
                    break;
                }
                self.pos = self.pos.saturating_add(1);
            }
            let name = String::from_utf8_lossy(&self.bytes[start..self.pos]).into_owned();
            if name.is_empty() {
                return Err("empty class signature segment".to_string());
            }
            let args = self.type_args()?;
            segments.push(ClassSegment { name, args });
            match self.peek() {
                Some(b'.') => {
                    self.pos = self.pos.saturating_add(1);
                }
                Some(b';') => {
                    self.pos = self.pos.saturating_add(1);
                    break;
                }
                _ => return Err("unterminated class signature".to_string()),
            }
        }
        Ok(TypeSig::Class(ClassSigType {
            segments,
            args: Vec::new(),
        }))
    }

    fn type_args(&mut self) -> Result<Vec<TypeArg>, String> {
        let mut args = Vec::new();
        if self.peek() != Some(b'<') {
            return Ok(args);
        }
        self.pos = self.pos.saturating_add(1);
        while self.peek() != Some(b'>') {
            match self.peek() {
                Some(b'*') => {
                    self.pos = self.pos.saturating_add(1);
                    args.push(TypeArg::Any);
                }
                Some(b'+') => {
                    self.pos = self.pos.saturating_add(1);
                    args.push(TypeArg::Extends(self.type_sig()?));
                }
                Some(b'-') => {
                    self.pos = self.pos.saturating_add(1);
                    args.push(TypeArg::Super(self.type_sig()?));
                }
                Some(_) => args.push(TypeArg::Exact(self.type_sig()?)),
                None => return Err("unterminated type arguments".to_string()),
            }
        }
        self.expect(b'>')?;
        Ok(args)
    }
}

fn render_args(args: &[TypeArg], name: &dyn Fn(&ClassRef) -> String) -> String {
    if args.is_empty() {
        return String::new();
    }
    let mut out = String::from("<");
    for (index, arg) in args.iter().enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        match arg {
            TypeArg::Any => out.push('?'),
            TypeArg::Exact(ty) => out.push_str(&render_type(ty, name)),
            TypeArg::Extends(ty) => {
                let _ = write!(out, "? extends {}", render_type(ty, name));
            }
            TypeArg::Super(ty) => {
                let _ = write!(out, "? super {}", render_type(ty, name));
            }
        }
    }
    out.push('>');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rule itself lives in `descriptor`; this is the seam `emit` passes.
    fn source(class: &ClassRef) -> String {
        class.source_type_name()
    }

    #[test]
    fn parses_and_prints_a_field_signature() {
        let sig = parse_field("Ljava/util/List<Ljava/lang/String;>;").expect("signature");
        assert_eq!(
            render_type(&sig, &source),
            "java.util.List<java.lang.String>"
        );
        assert_eq!(
            erasure(&sig, &[]),
            TypeRef::Class(ClassRef::new("java/util/List"))
        );
    }

    #[test]
    fn parses_type_variables_wildcards_and_nested_classes() {
        let sig = parse_field(
            "Ljava/util/Map<Ljava/lang/String;+Ljava/util/List<+Ljava/lang/Number;>;>.Entry<TT;>;",
        )
        .expect("signature");
        assert_eq!(
            render_type(&sig, &source),
            "java.util.Map<java.lang.String, ? extends java.util.List<? extends java.lang.Number>>.Entry<T>"
        );
        assert_eq!(
            erasure(&sig, &[]),
            TypeRef::Class(ClassRef::new("java/util/Map$Entry"))
        );
    }

    #[test]
    fn nested_binary_names_render_with_dots() {
        let sig = parse_field("Ljava/util/Map$Entry<Ljava/lang/String;>;").expect("signature");
        assert_eq!(
            render_type(&sig, &source),
            "java.util.Map.Entry<java.lang.String>"
        );
    }

    #[test]
    fn parses_method_type_parameters_and_throws() {
        let sig = parse_method("<T:La/B;:Ljava/io/Serializable;>(TT;[I)TT;^Ljava/io/IOException;")
            .expect("signature");
        assert_eq!(sig.type_params.len(), 1);
        assert_eq!(sig.type_params[0].bounds.len(), 2);
        assert_eq!(render_type(&sig.ret, &source), "T");
        assert_eq!(sig.throws.len(), 1);
    }

    #[test]
    fn incompatible_signature_is_rejected() {
        let desc = MethodDescriptor::parse("(I)V").expect("desc");
        let sig = parse_method("(Ljava/lang/String;)V").expect("signature");
        assert!(!validate_method(&sig, &desc, &[]));
        let field = parse_field("Ljava/util/List<Ljava/lang/String;>;").expect("signature");
        assert!(!validate_field(&field, &TypeRef::int(), &[]));
        assert!(validate_field(&field, &erasure(&field, &[]), &[]));
    }

    #[test]
    fn class_signature_validates_super_and_interfaces() {
        let sig =
            parse_class("<T:La/B;>Ljava/lang/Object;Ljava/lang/Runnable;").expect("signature");
        assert!(validate_class(
            &sig,
            Some(&ClassRef::new("java/lang/Object")),
            &[ClassRef::new("java/lang/Runnable")]
        ));
        assert_eq!(
            erasure(&sig.super_, &sig.type_params),
            TypeRef::Class(ClassRef::new("java/lang/Object"))
        );
    }

    #[test]
    fn type_variables_must_be_declared_in_scope() {
        let declared = [TypeParam {
            name: "T".to_string(),
            bounds: vec![parse_field("Ljava/lang/Comparable<TT;>;").expect("bound")],
        }];
        let self_bound = parse_field("Ljava/lang/Comparable<TT;>;").expect("signature");
        assert!(vars_in_scope(&self_bound, &declared));
        let host_var = parse_field("Ljava/util/List<TU;>;").expect("signature");
        assert!(!vars_in_scope(&host_var, &declared));

        let class_sig =
            parse_class("<T:Ljava/lang/Object;>Ljava/util/ArrayList<TT;>;").expect("sig");
        assert!(class_sig_vars_in_scope(&class_sig));
        let escaped = parse_class("Ljava/util/ArrayList<TU;>;").expect("sig");
        assert!(!class_sig_vars_in_scope(&escaped));

        let method = parse_method("<M:Ljava/lang/Object;>(TM;TC;)TU;").expect("method");
        let class_params = [TypeParam {
            name: "C".to_string(),
            bounds: Vec::new(),
        }];
        assert!(!method_sig_vars_in_scope(&method, &class_params));
        let ok = parse_method("<M:Ljava/lang/Object;>(TM;TC;)TM;").expect("method");
        assert!(method_sig_vars_in_scope(&ok, &class_params));
        let field = parse_field("TT;").expect("field");
        assert!(!field_sig_vars_in_scope(&field, &class_params));
    }

    #[test]
    fn array_and_primitive_signatures() {
        let sig = parse_field("[[Ljava/lang/String;").expect("signature");
        assert_eq!(render_type(&sig, &source), "java.lang.String[][]");
        assert_eq!(
            erasure(&sig, &[]),
            TypeRef::Array(
                Box::new(TypeRef::Class(ClassRef::new("java/lang/String"))),
                2
            )
        );
        assert!(render_type_params(
            &[TypeParam {
                name: "T".to_string(),
                bounds: vec![parse_field("Ljava/lang/Object;").expect("bound")],
            }],
            &source,
        )
        .eq("<T>"));
    }
}
