//! Throwaway prototype for wayfinder ticket #14.
//!
//! Question: can a thin "parse -> print" pipeline built on `cafebabe` turn one
//! Java 8 `.class` into a Java source skeleton (class / field / method
//! signatures, bodies throwing) that `javac 8` accepts? What does the
//! `cafebabe` API feel like while doing it, and is a CLI this small enough?
//!
//! This is not product code. It deliberately ignores bytecode, annotations,
//! nested-class emission, enums, and annotation types.

use std::fs;
use std::path::PathBuf;

use cafebabe::attributes::{AttributeData, AttributeInfo};
use cafebabe::constant_pool::LiteralConstant;
use cafebabe::descriptors::{FieldDescriptor, FieldType, ReturnDescriptor};
use cafebabe::{
    parse_class, ClassAccessFlags, ClassFile, FieldAccessFlags, FieldInfo, MethodAccessFlags,
    MethodInfo,
};

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("error: {message}");
            std::process::ExitCode::FAILURE
        }
    }
}

struct Args {
    input: PathBuf,
    out_dir: Option<PathBuf>,
}

fn parse_args() -> Result<Args, String> {
    let mut input = None;
    let mut out_dir = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-o" | "--out" => {
                out_dir = Some(PathBuf::from(args.next().ok_or("--out needs a directory")?));
            }
            "-h" | "--help" => {
                println!("usage: skeleton-pipeline [--out DIR] <input.class>");
                std::process::exit(0);
            }
            other if input.is_none() => input = Some(PathBuf::from(other)),
            other => return Err(format!("unexpected argument {other:?}")),
        }
    }
    Ok(Args {
        input: input.ok_or("usage: skeleton-pipeline [--out DIR] <input.class>")?,
        out_dir,
    })
}

fn run() -> Result<(), String> {
    let args = parse_args()?;
    let bytes =
        fs::read(&args.input).map_err(|e| format!("cannot read {}: {e}", args.input.display()))?;
    let class =
        parse_class(&bytes).map_err(|e| format!("cannot parse {}: {e}", args.input.display()))?;

    let mut warnings = Vec::new();
    let source = render_class(&class, &mut warnings)?;
    for warning in &warnings {
        eprintln!("warning: {warning}");
    }

    match args.out_dir {
        Some(dir) => {
            let (package, simple) = split_class_name(&class.this_class);
            let mut path = dir;
            if !package.is_empty() {
                path = path.join(package.replace('.', "/"));
            }
            fs::create_dir_all(&path)
                .map_err(|e| format!("cannot create {}: {e}", path.display()))?;
            let path = path.join(format!("{simple}.java"));
            fs::write(&path, source)
                .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
            println!("{}", path.display());
        }
        None => print!("{source}"),
    }
    Ok(())
}

fn render_class(class: &ClassFile<'_>, warnings: &mut Vec<String>) -> Result<String, String> {
    if class.access_flags.contains(ClassAccessFlags::ENUM) {
        return Err("enum skeleton is not implemented in this prototype".into());
    }
    if class.access_flags.contains(ClassAccessFlags::ANNOTATION) {
        return Err("annotation-type skeleton is not implemented in this prototype".into());
    }
    if class.access_flags.contains(ClassAccessFlags::MODULE) {
        return Err("module-info is not implemented in this prototype".into());
    }
    if class.major_version != 52 {
        warnings.push(format!(
            "class file is major {}, expected Java 8 (52)",
            class.major_version
        ));
    }

    let this_name = &*class.this_class;
    let (package, simple) = split_class_name(this_name);
    let is_interface = class.access_flags.contains(ClassAccessFlags::INTERFACE);

    for attr in &class.attributes {
        if let AttributeData::InnerClasses(entries) = &attr.data {
            for entry in entries {
                if &*entry.inner_class_info == this_name && entry.outer_class_info.is_some() {
                    warnings.push(format!(
                        "{this_name} is a nested class; this prototype emits it as a top-level binary name"
                    ));
                }
            }
        }
    }

    let mut class_sig = None;
    if let Some(raw) = signature_attr(&class.attributes) {
        match parse_class_signature(raw) {
            Some(parsed) => class_sig = Some(parsed),
            None => warnings.push(format!("class Signature fell back to descriptors: {raw}")),
        }
    }

    let type_params = class_sig
        .as_ref()
        .map(|sig| render_type_params(&sig.type_params))
        .unwrap_or_default();

    let extends = if is_interface {
        let interfaces = match &class_sig {
            Some(sig) => sig.interfaces.clone(),
            None => class.interfaces.iter().map(|n| source_name(n)).collect(),
        };
        if interfaces.is_empty() {
            String::new()
        } else {
            format!(" extends {}", interfaces.join(", "))
        }
    } else {
        let superclass = match &class_sig {
            Some(sig) => sig.superclass.clone(),
            None => class
                .super_class
                .as_ref()
                .map(|n| source_name(n))
                .unwrap_or_else(|| "java.lang.Object".to_string()),
        };
        let mut extends = String::new();
        if superclass != "java.lang.Object" {
            extends.push_str(&format!(" extends {superclass}"));
        }
        let interfaces = match &class_sig {
            Some(sig) => sig.interfaces.clone(),
            None => class.interfaces.iter().map(|n| source_name(n)).collect(),
        };
        if !interfaces.is_empty() {
            extends.push_str(&format!(" implements {}", interfaces.join(", ")));
        }
        extends
    };

    let mut out = String::new();
    if !package.is_empty() {
        out.push_str(&format!("package {package};\n\n"));
    }

    let mut class_mods = String::new();
    if class.access_flags.contains(ClassAccessFlags::PUBLIC) {
        class_mods.push_str("public ");
    }
    if !is_interface {
        if class.access_flags.contains(ClassAccessFlags::ABSTRACT) {
            class_mods.push_str("abstract ");
        } else if class.access_flags.contains(ClassAccessFlags::FINAL) {
            class_mods.push_str("final ");
        }
        if class.access_flags.bits() & 0x0800 != 0 {
            class_mods.push_str("strictfp ");
        }
    }
    let keyword = if is_interface { "interface" } else { "class" };
    out.push_str(&format!(
        "{class_mods}{keyword} {simple}{type_params}{extends} {{\n"
    ));

    for field in &class.fields {
        render_field(&mut out, field, is_interface, warnings);
    }
    if !class.fields.is_empty() && !class.methods.is_empty() {
        out.push('\n');
    }
    for method in &class.methods {
        render_method(&mut out, method, &simple, is_interface, warnings);
    }
    out.push_str("}\n");
    Ok(out)
}

fn render_field(
    out: &mut String,
    field: &FieldInfo<'_>,
    is_interface: bool,
    warnings: &mut Vec<String>,
) {
    if field.access_flags.contains(FieldAccessFlags::SYNTHETIC)
        || field.access_flags.contains(FieldAccessFlags::ENUM)
    {
        return;
    }

    let field_type = match signature_attr(&field.attributes) {
        Some(raw) => match parse_field_signature(raw) {
            Some(parsed) => parsed,
            None => {
                warnings.push(format!(
                    "field {} Signature fell back to descriptor: {raw}",
                    field.name
                ));
                render_field_desc(&field.descriptor)
            }
        },
        None => render_field_desc(&field.descriptor),
    };

    let mods = field_mods(field.access_flags);
    let initializer = if is_interface
        || (field.access_flags.contains(FieldAccessFlags::STATIC)
            && field.access_flags.contains(FieldAccessFlags::FINAL))
    {
        match constant_value(&field.attributes) {
            Some(value) => format!(" = {}", render_constant(value, &field.descriptor)),
            None => format!(" = {}", zero_value(&field.descriptor)),
        }
    } else {
        String::new()
    };
    out.push_str(&format!(
        "    {mods}{field_type} {}{initializer};\n",
        field.name
    ));
}

fn render_method(
    out: &mut String,
    method: &MethodInfo<'_>,
    simple_class_name: &str,
    is_interface: bool,
    warnings: &mut Vec<String>,
) {
    if &*method.name == "<clinit>" {
        return;
    }
    if method.access_flags.contains(MethodAccessFlags::SYNTHETIC)
        || method.access_flags.contains(MethodAccessFlags::BRIDGE)
    {
        return;
    }

    let is_constructor = &*method.name == "<init>";
    if is_interface && is_constructor {
        warnings.push(format!(
            "skipping constructor {}{} on interface",
            method.name, method.descriptor
        ));
        return;
    }

    let mut method_sig = None;
    if let Some(raw) = signature_attr(&method.attributes) {
        match parse_method_signature(raw) {
            Some(parsed) if parsed.params.len() == method.descriptor.parameters.len() => {
                method_sig = Some(parsed);
            }
            Some(parsed) => warnings.push(format!(
                "method {} Signature has {} params, descriptor has {}; using descriptor",
                method.name,
                parsed.params.len(),
                method.descriptor.parameters.len()
            )),
            None => warnings.push(format!(
                "method {} Signature fell back to descriptors: {raw}",
                method.name
            )),
        }
    }

    let mut type_params = method_sig
        .as_ref()
        .map(|sig| render_type_params(&sig.type_params))
        .unwrap_or_default();
    if !type_params.is_empty() {
        type_params.push(' ');
    }
    let mut parameter_types = match &method_sig {
        Some(sig) => sig.params.clone(),
        None => method
            .descriptor
            .parameters
            .iter()
            .map(render_field_desc)
            .collect(),
    };
    let return_type = if is_constructor {
        String::new()
    } else {
        match &method_sig {
            Some(sig) => format!("{} ", sig.ret),
            None => format!("{} ", render_return_desc(&method.descriptor.return_type)),
        }
    };
    let throws = match &method_sig {
        Some(sig) if !sig.throws.is_empty() => sig.throws.clone(),
        _ => exceptions_attr(&method.attributes)
            .into_iter()
            .map(source_name)
            .collect(),
    };

    let parameter_names = parameter_names(method, parameter_types.len());
    if method.access_flags.contains(MethodAccessFlags::VARARGS) {
        if let Some(last) = parameter_types.last_mut() {
            if last.ends_with("[]") {
                last.truncate(last.len() - 2);
                last.push_str("...");
            } else {
                warnings.push(format!(
                    "method {} is marked varargs but last parameter {last} is not an array",
                    method.name
                ));
            }
        }
    }
    let parameters = parameter_types
        .iter()
        .zip(parameter_names)
        .map(|(ty, name)| format!("{ty} {name}"))
        .collect::<Vec<_>>()
        .join(", ");

    let name = if is_constructor {
        simple_class_name
    } else {
        method.name.as_ref()
    };
    let mods = method_mods(method.access_flags, is_interface, is_constructor);
    let throws = if throws.is_empty() {
        String::new()
    } else {
        format!(" throws {}", throws.join(", "))
    };
    let no_body = method.access_flags.contains(MethodAccessFlags::ABSTRACT)
        || method.access_flags.contains(MethodAccessFlags::NATIVE);
    let body = if no_body {
        ";\n".to_string()
    } else {
        " {\n        throw new RuntimeException();\n    }\n".to_string()
    };

    out.push_str(&format!(
        "    {mods}{type_params}{return_type}{name}({parameters}){throws}{body}"
    ));
}

fn split_class_name(internal_name: &str) -> (String, String) {
    match internal_name.rsplit_once('/') {
        Some((package, simple)) => (package.replace('/', "."), simple.to_string()),
        None => (String::new(), internal_name.to_string()),
    }
}

/// Render a binary type name as Java source. `javac 8` prints nested classes
/// with `$` in signatures and descriptors, but source needs `Outer.Inner`.
fn source_name(internal_name: &str) -> String {
    internal_name.replace('/', ".").replace('$', ".")
}

fn source_class_type(internal_name: &str) -> String {
    source_name(internal_name)
}

fn render_field_desc(descriptor: &FieldDescriptor<'_>) -> String {
    let mut rendered = match &descriptor.field_type {
        FieldType::Byte => "byte".to_string(),
        FieldType::Char => "char".to_string(),
        FieldType::Double => "double".to_string(),
        FieldType::Float => "float".to_string(),
        FieldType::Integer => "int".to_string(),
        FieldType::Long => "long".to_string(),
        FieldType::Short => "short".to_string(),
        FieldType::Boolean => "boolean".to_string(),
        FieldType::Object(name) => source_name(name),
    };
    for _ in 0..descriptor.dimensions {
        rendered.push_str("[]");
    }
    rendered
}

fn render_return_desc(descriptor: &ReturnDescriptor<'_>) -> String {
    match descriptor {
        ReturnDescriptor::Void => "void".to_string(),
        ReturnDescriptor::Return(field) => render_field_desc(field),
    }
}

fn field_mods(flags: FieldAccessFlags) -> String {
    let mut mods = String::new();
    for (flag, keyword) in [
        (FieldAccessFlags::PUBLIC, "public"),
        (FieldAccessFlags::PRIVATE, "private"),
        (FieldAccessFlags::PROTECTED, "protected"),
        (FieldAccessFlags::STATIC, "static"),
        (FieldAccessFlags::FINAL, "final"),
        (FieldAccessFlags::TRANSIENT, "transient"),
        (FieldAccessFlags::VOLATILE, "volatile"),
    ] {
        if flags.contains(flag) {
            mods.push_str(keyword);
            mods.push(' ');
        }
    }
    mods
}

fn method_mods(flags: MethodAccessFlags, is_interface: bool, is_constructor: bool) -> String {
    let mut mods = String::new();
    for (flag, keyword) in [
        (MethodAccessFlags::PUBLIC, "public"),
        (MethodAccessFlags::PRIVATE, "private"),
        (MethodAccessFlags::PROTECTED, "protected"),
    ] {
        if flags.contains(flag) {
            mods.push_str(keyword);
            mods.push(' ');
        }
    }
    if is_constructor {
        return mods;
    }
    if is_interface {
        if flags.contains(MethodAccessFlags::STATIC) {
            mods.push_str("static ");
        } else if flags.contains(MethodAccessFlags::ABSTRACT) {
            mods.push_str("abstract ");
        } else {
            mods.push_str("default ");
        }
    } else {
        for (flag, keyword) in [
            (MethodAccessFlags::STATIC, "static"),
            (MethodAccessFlags::FINAL, "final"),
            (MethodAccessFlags::ABSTRACT, "abstract"),
            (MethodAccessFlags::SYNCHRONIZED, "synchronized"),
            (MethodAccessFlags::NATIVE, "native"),
            (MethodAccessFlags::STRICT, "strictfp"),
        ] {
            if flags.contains(flag) {
                mods.push_str(keyword);
                mods.push(' ');
            }
        }
    }
    mods
}

fn signature_attr<'a>(attributes: &'a [AttributeInfo<'a>]) -> Option<&'a str> {
    attributes.iter().find_map(|attr| match &attr.data {
        AttributeData::Signature(signature) => Some(signature.as_ref()),
        _ => None,
    })
}

fn exceptions_attr<'a>(attributes: &'a [AttributeInfo<'a>]) -> Vec<&'a str> {
    for attr in attributes {
        if let AttributeData::Exceptions(classes) = &attr.data {
            return classes.iter().map(|class| class.as_ref()).collect();
        }
    }
    Vec::new()
}

fn constant_value<'a>(attributes: &'a [AttributeInfo<'a>]) -> Option<&'a LiteralConstant<'a>> {
    attributes.iter().find_map(|attr| match &attr.data {
        AttributeData::ConstantValue(value) => Some(value),
        _ => None,
    })
}

fn render_constant(value: &LiteralConstant<'_>, descriptor: &FieldDescriptor<'_>) -> String {
    if descriptor.dimensions > 0 {
        return "null".to_string();
    }
    match (&descriptor.field_type, value) {
        (FieldType::Boolean, LiteralConstant::Integer(v)) => {
            if *v == 0 { "false" } else { "true" }.to_string()
        }
        (FieldType::Byte, LiteralConstant::Integer(v)) => format!("(byte) {v}"),
        (FieldType::Short, LiteralConstant::Integer(v)) => format!("(short) {v}"),
        (FieldType::Char, LiteralConstant::Integer(v)) => format!("(char) {v}"),
        (FieldType::Integer, LiteralConstant::Integer(v)) => format!("{v}"),
        (FieldType::Long, LiteralConstant::Long(v)) => format!("{v}L"),
        (FieldType::Float, LiteralConstant::Float(v)) => float_literal(*v),
        (FieldType::Double, LiteralConstant::Double(v)) => double_literal(*v),
        (FieldType::Object(name), LiteralConstant::String(s)) if &**name == "java/lang/String" => {
            java_string_literal(s)
        }
        _ => zero_value(descriptor),
    }
}

fn zero_value(descriptor: &FieldDescriptor<'_>) -> String {
    if descriptor.dimensions > 0 {
        return "null".to_string();
    }
    match &descriptor.field_type {
        FieldType::Byte => "(byte) 0".to_string(),
        FieldType::Char => "(char) 0".to_string(),
        FieldType::Double => "0.0".to_string(),
        FieldType::Float => "0.0f".to_string(),
        FieldType::Integer => "0".to_string(),
        FieldType::Long => "0L".to_string(),
        FieldType::Short => "(short) 0".to_string(),
        FieldType::Boolean => "false".to_string(),
        FieldType::Object(_) => "null".to_string(),
    }
}

fn float_literal(value: f32) -> String {
    if value.is_nan() {
        "java.lang.Float.NaN".to_string()
    } else if value == f32::INFINITY {
        "java.lang.Float.POSITIVE_INFINITY".to_string()
    } else if value == f32::NEG_INFINITY {
        "java.lang.Float.NEGATIVE_INFINITY".to_string()
    } else {
        format!("{value:?}f")
    }
}

fn double_literal(value: f64) -> String {
    if value.is_nan() {
        "java.lang.Double.NaN".to_string()
    } else if value == f64::INFINITY {
        "java.lang.Double.POSITIVE_INFINITY".to_string()
    } else if value == f64::NEG_INFINITY {
        "java.lang.Double.NEGATIVE_INFINITY".to_string()
    } else {
        format!("{value:?}")
    }
}

fn java_string_literal(value: &str) -> String {
    let mut out = String::from("\"");
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || (c as u32) == 0x7f => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn parameter_names(method: &MethodInfo<'_>, count: usize) -> Vec<String> {
    for attr in &method.attributes {
        if let AttributeData::MethodParameters(parameters) = &attr.data {
            if parameters.len() == count {
                return parameters
                    .iter()
                    .enumerate()
                    .map(|(index, parameter)| {
                        parameter
                            .name
                            .as_deref()
                            .filter(|name| is_java_identifier(name))
                            .map(str::to_string)
                            .unwrap_or_else(|| format!("arg{index}"))
                    })
                    .collect();
            }
        }
    }
    (0..count).map(|index| format!("arg{index}")).collect()
}

fn is_java_identifier(name: &str) -> bool {
    const KEYWORDS: &[&str] = &[
        "abstract",
        "assert",
        "boolean",
        "break",
        "byte",
        "case",
        "catch",
        "char",
        "class",
        "const",
        "continue",
        "default",
        "do",
        "double",
        "else",
        "enum",
        "extends",
        "final",
        "finally",
        "float",
        "for",
        "goto",
        "if",
        "implements",
        "import",
        "instanceof",
        "int",
        "interface",
        "long",
        "native",
        "new",
        "package",
        "private",
        "protected",
        "public",
        "return",
        "short",
        "static",
        "strictfp",
        "super",
        "switch",
        "synchronized",
        "this",
        "throw",
        "throws",
        "transient",
        "try",
        "void",
        "volatile",
        "while",
        "true",
        "false",
        "null",
    ];
    if name.is_empty() || KEYWORDS.contains(&name) {
        return false;
    }
    let mut chars = name.chars();
    let first = chars.next().unwrap();
    if !(first.is_ascii_alphabetic() || first == '_' || first == '$') {
        return false;
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
}

// --- Signatures -----------------------------------------------------------
//
// cafebabe 0.9.0 exposes `Signature` as the raw string. This is the smallest
// renderer that covers javac 8 output; anything it cannot parse falls back to
// the descriptor at the call site.

#[derive(Clone, Debug)]
struct TypeParam {
    name: String,
    bounds: Vec<String>,
}

#[derive(Clone, Debug)]
struct ClassSignature {
    type_params: Vec<TypeParam>,
    superclass: String,
    interfaces: Vec<String>,
}

#[derive(Clone, Debug)]
struct MethodSignature {
    type_params: Vec<TypeParam>,
    params: Vec<String>,
    ret: String,
    throws: Vec<String>,
}

fn parse_class_signature(raw: &str) -> Option<ClassSignature> {
    let mut parser = SigParser::new(raw);
    let type_params = parser.type_params().ok()?;
    let superclass = parser.class_type().ok()?;
    let mut interfaces = Vec::new();
    while parser.peek().is_some() {
        interfaces.push(parser.class_type().ok()?);
    }
    Some(ClassSignature {
        type_params,
        superclass,
        interfaces,
    })
}

fn parse_method_signature(raw: &str) -> Option<MethodSignature> {
    let mut parser = SigParser::new(raw);
    let type_params = parser.type_params().ok()?;
    if !parser.eat('(') {
        return None;
    }
    let mut params = Vec::new();
    while parser.peek() != Some(')') {
        params.push(parser.type_signature().ok()?);
    }
    parser.bump()?;
    let ret = parser.return_type().ok()?;
    let mut throws = Vec::new();
    while parser.peek() == Some('^') {
        parser.bump();
        throws.push(parser.ref_type().ok()?);
    }
    if parser.peek().is_some() {
        return None;
    }
    Some(MethodSignature {
        type_params,
        params,
        ret,
        throws,
    })
}

fn parse_field_signature(raw: &str) -> Option<String> {
    let mut parser = SigParser::new(raw);
    let parsed = parser.ref_type().ok()?;
    if parser.peek().is_some() {
        None
    } else {
        Some(parsed)
    }
}

fn render_type_params(type_params: &[TypeParam]) -> String {
    if type_params.is_empty() {
        return String::new();
    }
    let rendered = type_params
        .iter()
        .map(|param| {
            if param.bounds.is_empty() {
                param.name.clone()
            } else {
                format!("{} extends {}", param.name, param.bounds.join(" & "))
            }
        })
        .collect::<Vec<_>>();
    format!("<{}>", rendered.join(", "))
}

struct SigParser<'a> {
    raw: &'a str,
    index: usize,
}

impl<'a> SigParser<'a> {
    fn new(raw: &'a str) -> Self {
        Self { raw, index: 0 }
    }

    fn peek(&self) -> Option<char> {
        self.raw[self.index..].chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.index += c.len_utf8();
        Some(c)
    }

    fn eat(&mut self, expected: char) -> bool {
        if self.peek() == Some(expected) {
            self.bump();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, expected: char) -> Result<(), String> {
        if self.eat(expected) {
            Ok(())
        } else {
            Err(format!(
                "expected {expected:?} at byte {} of {:?}",
                self.index, self.raw
            ))
        }
    }

    fn ident_until(&mut self, stops: &[char]) -> Result<String, String> {
        let start = self.index;
        while let Some(c) = self.peek() {
            if stops.contains(&c) {
                break;
            }
            self.index += c.len_utf8();
        }
        if self.index == start {
            Err(format!(
                "expected identifier at byte {} of {:?}",
                self.index, self.raw
            ))
        } else {
            Ok(self.raw[start..self.index].to_string())
        }
    }

    fn type_params(&mut self) -> Result<Vec<TypeParam>, String> {
        let mut params = Vec::new();
        if self.peek() != Some('<') {
            return Ok(params);
        }
        self.bump();
        while !self.eat('>') {
            let name = self.ident_until(&[':', '<', '>', ';'])?;
            self.expect(':')?;
            let mut bounds = Vec::new();
            if !matches!(self.peek(), Some(':') | Some('>')) {
                bounds.push(self.ref_type()?);
            }
            while self.eat(':') {
                bounds.push(self.ref_type()?);
            }
            if bounds.len() == 1 && bounds[0] == "java.lang.Object" {
                bounds.clear();
            }
            params.push(TypeParam { name, bounds });
        }
        Ok(params)
    }

    fn type_args(&mut self) -> Result<Option<String>, String> {
        if self.peek() != Some('<') {
            return Ok(None);
        }
        self.bump();
        let mut args = Vec::new();
        while self.peek() != Some('>') {
            args.push(self.type_arg()?);
        }
        self.bump();
        Ok(Some(format!("<{}>", args.join(", "))))
    }

    fn type_arg(&mut self) -> Result<String, String> {
        match self.peek() {
            Some('*') => {
                self.bump();
                Ok("?".to_string())
            }
            Some('+') => {
                self.bump();
                Ok(format!("? extends {}", self.ref_type()?))
            }
            Some('-') => {
                self.bump();
                Ok(format!("? super {}", self.ref_type()?))
            }
            _ => self.ref_type(),
        }
    }

    fn class_type(&mut self) -> Result<String, String> {
        self.expect('L')?;
        let name = self.ident_until(&['<', ';'])?;
        let mut rendered = source_class_type(&name);
        if let Some(args) = self.type_args()? {
            rendered.push_str(&args);
        }
        while self.peek() == Some('.') {
            self.bump();
            let segment = self.ident_until(&['<', ';', '.'])?;
            rendered.push('.');
            rendered.push_str(&segment);
            if let Some(args) = self.type_args()? {
                rendered.push_str(&args);
            }
        }
        self.expect(';')?;
        Ok(rendered)
    }

    fn ref_type(&mut self) -> Result<String, String> {
        match self.peek() {
            Some('L') => self.class_type(),
            Some('T') => {
                self.bump();
                let name = self.ident_until(&[';'])?;
                self.expect(';')?;
                Ok(name)
            }
            Some('[') => {
                self.bump();
                Ok(format!("{}[]", self.type_signature()?))
            }
            Some(other) => Err(format!(
                "unexpected {other:?} at byte {} of {:?}",
                self.index, self.raw
            )),
            None => Err(format!("unexpected end of {:?}", self.raw)),
        }
    }

    fn type_signature(&mut self) -> Result<String, String> {
        match self.peek() {
            Some('B') => {
                self.bump();
                Ok("byte".to_string())
            }
            Some('C') => {
                self.bump();
                Ok("char".to_string())
            }
            Some('D') => {
                self.bump();
                Ok("double".to_string())
            }
            Some('F') => {
                self.bump();
                Ok("float".to_string())
            }
            Some('I') => {
                self.bump();
                Ok("int".to_string())
            }
            Some('J') => {
                self.bump();
                Ok("long".to_string())
            }
            Some('S') => {
                self.bump();
                Ok("short".to_string())
            }
            Some('Z') => {
                self.bump();
                Ok("boolean".to_string())
            }
            _ => self.ref_type(),
        }
    }

    fn return_type(&mut self) -> Result<String, String> {
        if self.eat('V') {
            Ok("void".to_string())
        } else {
            self.type_signature()
        }
    }
}
