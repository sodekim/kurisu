//! Constant pool vocabulary, shared by `lift`, dump and `emit`.

use std::sync::Arc;

use crate::model::descriptor::{MethodDescriptor, Primitive, TypeRef};
use crate::model::MethodHandleRef;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Constant {
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    String(Arc<str>),
    /// CESU-8 that decodes to UTF-16 code units but not to a Rust `str`
    /// (unpaired surrogates). Rendering emits each unit as a `\uXXXX`
    /// escape, which javac accepts as the same UTF-16 constant.
    StringUtf16(Arc<[u16]>),
    /// Modified UTF-8 that is not well-formed CESU-8. It has no source form,
    /// so consumers fall back to `Unrepresentable`.
    StringRaw(Arc<[u8]>),
    #[allow(dead_code)]
    Char(char),
    #[allow(dead_code)]
    Boolean(bool),
    Null,
    Class(TypeRef),
    /// `ldc` of a `MethodType` / `MethodHandle` constant. Java 8 source has no
    /// spelling for these in expression position, so `emit` degrades the
    /// method with `Unrepresentable`.
    MethodType(MethodDescriptor),
    MethodHandle(MethodHandleRef),
}

impl Constant {
    /// Java source literal, or `None` for constants that cannot appear in
    /// source position (`StringRaw`).
    pub(crate) fn java_literal(&self) -> Option<String> {
        Some(match self {
            Constant::Int(value) => value.to_string(),
            Constant::Long(value) => format!("{value}L"),
            Constant::Float(value) => format_f32(*value),
            Constant::Double(value) => format_f64(*value),
            Constant::String(value) => quote_string(value),
            Constant::StringUtf16(units) => quote_string_units(units),
            Constant::StringRaw(_) => return None,
            Constant::Char(value) => quote_char(*value),
            Constant::Boolean(true) => "true".to_string(),
            Constant::Boolean(false) => "false".to_string(),
            Constant::Null => "null".to_string(),
            Constant::Class(ty) => format!("{}.class", ty.source_name()),
            Constant::MethodType(_) | Constant::MethodHandle(_) => return None,
        })
    }

    /// Dump spelling. Dump constants are Java literals except for the raw
    /// string fallback, which is shown as raw bytes.
    pub(crate) fn dump_literal(&self) -> String {
        match self {
            Constant::Float(value) => format_dump_f32(*value),
            Constant::Double(value) => format_dump_f64(*value),
            Constant::MethodType(desc) => format!("methodtype({desc})"),
            Constant::MethodHandle(handle) => format!(
                "methodhandle({} {}.{}{})",
                handle.kind.dump_name(),
                handle.owner.as_str(),
                handle.name,
                handle.desc
            ),
            Constant::StringRaw(bytes) => {
                let mut out = String::from("rawstring(0x");
                for byte in bytes.iter() {
                    out.push_str(&format!("{byte:02x}"));
                }
                out.push(')');
                out
            }
            other => other.java_literal().unwrap_or_else(|| "null".to_string()),
        }
    }
}

fn format_f32(value: f32) -> String {
    if value.is_nan() {
        return "Float.NaN".to_string();
    }
    if value.is_infinite() {
        return if value.is_sign_negative() {
            "Float.NEGATIVE_INFINITY".to_string()
        } else {
            "Float.POSITIVE_INFINITY".to_string()
        };
    }
    format_finite(value.is_sign_negative(), shortest_f32(value), "f")
}

fn format_f64(value: f64) -> String {
    if value.is_nan() {
        return "Double.NaN".to_string();
    }
    if value.is_infinite() {
        return if value.is_sign_negative() {
            "Double.NEGATIVE_INFINITY".to_string()
        } else {
            "Double.POSITIVE_INFINITY".to_string()
        };
    }
    format_finite(value.is_sign_negative(), shortest_f64(value), "")
}

fn format_dump_f32(value: f32) -> String {
    if value.is_nan() {
        return "NaNf".to_string();
    }
    if value.is_infinite() {
        return if value.is_sign_negative() {
            "-Infinityf".to_string()
        } else {
            "Infinityf".to_string()
        };
    }
    format_finite(value.is_sign_negative(), shortest_f32(value), "f")
}

fn format_dump_f64(value: f64) -> String {
    if value.is_nan() {
        return "NaN".to_string();
    }
    if value.is_infinite() {
        return if value.is_sign_negative() {
            "-Infinity".to_string()
        } else {
            "Infinity".to_string()
        };
    }
    format_finite(value.is_sign_negative(), shortest_f64(value), "")
}

/// Shortest significant digits that parse back to the same `f32`, plus a
/// decimal exponent. The search only uses Rust's correctly-rounded formatter
/// and a parse-back check; the digits themselves do not come from `Debug`.
fn shortest_f32(value: f32) -> (String, i32) {
    for precision in 0..=8 {
        let text = format!("{:.*e}", precision, value);
        if let Ok(parsed) = text.parse::<f32>() {
            if parsed.to_bits() == value.to_bits() {
                return split_scientific(&text);
            }
        }
    }
    split_scientific(&format!("{value:e}"))
}

fn shortest_f64(value: f64) -> (String, i32) {
    for precision in 0..=16 {
        let text = format!("{:.*e}", precision, value);
        if let Ok(parsed) = text.parse::<f64>() {
            if parsed.to_bits() == value.to_bits() {
                return split_scientific(&text);
            }
        }
    }
    split_scientific(&format!("{value:e}"))
}

fn split_scientific(text: &str) -> (String, i32) {
    let rest = text.strip_prefix('-').unwrap_or(text);
    let (mantissa, exponent) = rest.split_once('e').unwrap_or((rest, "0"));
    let exponent = exponent.parse::<i32>().unwrap_or(0);
    let mut digits: String = mantissa.chars().filter(|ch| *ch != '.').collect();
    while digits.len() > 1 && digits.ends_with('0') {
        digits.pop();
    }
    (digits, exponent)
}

fn format_finite(negative: bool, (digits, exponent): (String, i32), suffix: &str) -> String {
    let mut out = String::new();
    if negative {
        out.push('-');
    }
    if !(-4..=15).contains(&exponent) {
        let mut chars = digits.chars();
        if let Some(first) = chars.next() {
            out.push(first);
        }
        out.push('.');
        let rest: String = chars.collect();
        if rest.is_empty() {
            out.push('0');
        } else {
            out.push_str(&rest);
        }
        out.push('e');
        out.push_str(&exponent.to_string());
    } else if exponent < 0 {
        out.push_str("0.");
        for _ in 0..(-exponent - 1) {
            out.push('0');
        }
        out.push_str(&digits);
    } else {
        let split = usize::try_from(exponent + 1).unwrap_or(usize::MAX);
        if split >= digits.len() {
            out.push_str(&digits);
            for _ in digits.len()..split {
                out.push('0');
            }
            out.push_str(".0");
        } else {
            out.push_str(&digits[..split]);
            out.push('.');
            out.push_str(&digits[split..]);
        }
    }
    out.push_str(suffix);
    out
}

pub(crate) fn format_constant(constant: &Constant) -> Option<String> {
    constant.java_literal()
}

pub(crate) fn quote_string(value: &str) -> String {
    let units: Vec<u16> = value.encode_utf16().collect();
    quote_string_units(&units)
}

/// Quote a sequence of UTF-16 code units. Surrogate pairs stay two units in
/// the output (`\ud83d\ude00`); unpaired surrogates are emitted the same way.
pub(crate) fn quote_string_units(units: &[u16]) -> String {
    let mut out = String::with_capacity(units.len() + 2);
    out.push('"');
    for unit in units {
        push_utf16_escape(&mut out, *unit, '"');
    }
    out.push('"');
    out
}

pub(crate) fn quote_char(value: char) -> String {
    let mut out = String::new();
    out.push('\'');
    let mut buf = [0u16; 2];
    for unit in value.encode_utf16(&mut buf) {
        push_utf16_escape(&mut out, *unit, '\'');
    }
    out.push('\'');
    out
}

fn push_utf16_escape(out: &mut String, unit: u16, quote: char) {
    match unit {
        0x08 => out.push_str("\\b"),
        0x09 => out.push_str("\\t"),
        0x0a => out.push_str("\\n"),
        0x0c => out.push_str("\\f"),
        0x0d => out.push_str("\\r"),
        0x22 if quote == '"' => out.push_str("\\\""),
        0x5c => out.push_str("\\\\"),
        0x27 if quote == '\'' => out.push_str("\\'"),
        0x20..=0x7e => out.push(char::from_u32(u32::from(unit)).unwrap_or('?')),
        _ => out.push_str(&format!("\\u{unit:04x}")),
    }
}

/// The JVM default value of a type, in its Java source spelling.
///
/// This is the one `TypeRef -> Constant` default mapping: `prepare` fills a
/// blank static final that nothing writes, `inits` fills the one an interface
/// static initializer cannot fold, and `render` fills the one a dropped static
/// initializer leaves behind (ADR 0029 §5). A second copy is a bug.
pub(crate) fn zero_value(desc: &TypeRef) -> Constant {
    match desc {
        TypeRef::Primitive(Primitive::Boolean) => Constant::Boolean(false),
        TypeRef::Primitive(Primitive::Char) => Constant::Char('\0'),
        TypeRef::Primitive(Primitive::Long) => Constant::Long(0),
        TypeRef::Primitive(Primitive::Float) => Constant::Float(0.0),
        TypeRef::Primitive(Primitive::Double) => Constant::Double(0.0),
        TypeRef::Primitive(_) => Constant::Int(0),
        TypeRef::Class(_) | TypeRef::Array(_, _) | TypeRef::Intersection(_) | TypeRef::Unknown => {
            Constant::Null
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_value_is_the_jvm_default_in_source_spelling() {
        assert_eq!(
            zero_value(&TypeRef::Primitive(Primitive::Boolean)),
            Constant::Boolean(false)
        );
        assert_eq!(
            zero_value(&TypeRef::Primitive(Primitive::Byte)),
            Constant::Int(0)
        );
        assert_eq!(
            zero_value(&TypeRef::Primitive(Primitive::Char)),
            Constant::Char('\0')
        );
        assert_eq!(
            zero_value(&TypeRef::Primitive(Primitive::Short)),
            Constant::Int(0)
        );
        assert_eq!(
            zero_value(&TypeRef::Primitive(Primitive::Int)),
            Constant::Int(0)
        );
        assert_eq!(
            zero_value(&TypeRef::Primitive(Primitive::Long)),
            Constant::Long(0)
        );
        assert_eq!(
            zero_value(&TypeRef::Primitive(Primitive::Float)),
            Constant::Float(0.0)
        );
        assert_eq!(
            zero_value(&TypeRef::Primitive(Primitive::Double)),
            Constant::Double(0.0)
        );
        assert_eq!(zero_value(&TypeRef::object()), Constant::Null);
        assert_eq!(
            zero_value(&TypeRef::Array(Box::new(TypeRef::int()), 1)),
            Constant::Null
        );
        assert_eq!(zero_value(&TypeRef::Unknown), Constant::Null);
        assert_eq!(
            zero_value(&TypeRef::Intersection(vec![TypeRef::object()])),
            Constant::Null
        );
    }

    #[test]
    fn formats_literals() {
        assert_eq!(Constant::Int(7).java_literal().as_deref(), Some("7"));
        assert_eq!(Constant::Long(7).java_literal().as_deref(), Some("7L"));
        assert_eq!(Constant::Float(1.0).java_literal().as_deref(), Some("1.0f"));
        assert_eq!(Constant::Double(0.5).java_literal().as_deref(), Some("0.5"));
        assert_eq!(
            Constant::String(Arc::from("a\nb"))
                .java_literal()
                .as_deref(),
            Some("\"a\\nb\"")
        );
        assert_eq!(
            Constant::Char('\n').java_literal().as_deref(),
            Some("'\\n'")
        );
    }

    #[test]
    fn floating_literals_are_shortest_round_trip() {
        assert_eq!(format_f32(1.0), "1.0f");
        assert_eq!(format_f32(0.5), "0.5f");
        assert_eq!(format_f32(1.1), "1.1f");
        assert_eq!(format_f32(1.0e20), "1.0e20f");
        assert_eq!(format_f32(1.0e-5), "1.0e-5f");
        assert_eq!(format_f32(1.0e-4), "0.0001f");
        assert_eq!(format_f32(-0.0), "-0.0f");
        assert_eq!(format_f64(1.0), "1.0");
        assert_eq!(format_f64(0.5), "0.5");
        assert_eq!(format_f64(0.1), "0.1");
        assert_eq!(format_f64(1.0e300), "1.0e300");
        assert_eq!(format_f64(1.0e-5), "1.0e-5");
        assert_eq!(format_f64(-0.0), "-0.0");
    }

    #[test]
    fn floating_literals_parse_back_to_the_same_bits() {
        for value in [
            0.0f32,
            -0.0,
            1.0,
            1.1,
            0.1,
            f32::MIN_POSITIVE,
            f32::MAX,
            1.4e-45,
            -3.4028235e38,
        ] {
            let text = format_f32(value);
            let literal = text.strip_suffix('f').expect("float suffix");
            let parsed: f32 = literal.parse().expect("float literal");
            assert_eq!(parsed.to_bits(), value.to_bits(), "{text}");
        }
        for value in [
            0.0f64,
            -0.0,
            1.0,
            1.1,
            0.1,
            f64::MIN_POSITIVE,
            f64::MAX,
            5.0e-324,
            -1.7976931348623157e308,
        ] {
            let text = format_f64(value);
            let parsed: f64 = text.parse().expect("double literal");
            assert_eq!(parsed.to_bits(), value.to_bits(), "{text}");
        }
    }

    #[test]
    fn dump_special_floats_use_the_contract_spelling() {
        assert_eq!(Constant::Float(f32::NAN).dump_literal(), "NaNf");
        assert_eq!(Constant::Float(f32::INFINITY).dump_literal(), "Infinityf");
        assert_eq!(
            Constant::Float(f32::NEG_INFINITY).dump_literal(),
            "-Infinityf"
        );
        assert_eq!(Constant::Double(f64::NAN).dump_literal(), "NaN");
        assert_eq!(Constant::Double(f64::INFINITY).dump_literal(), "Infinity");
        assert_eq!(
            Constant::Double(f64::NEG_INFINITY).dump_literal(),
            "-Infinity"
        );
        assert_eq!(
            Constant::Float(f32::NAN).java_literal().as_deref(),
            Some("Float.NaN")
        );
        assert_eq!(
            Constant::Double(f64::NEG_INFINITY)
                .java_literal()
                .as_deref(),
            Some("Double.NEGATIVE_INFINITY")
        );
    }

    #[test]
    fn quotes_utf16_units_with_fixed_lowercase_escapes() {
        let units: Vec<u16> = vec![
            0x0a, 0x0d, 0x5c, 0x22, 0x00, 0x07, 0x7f, 0xd83d, 0xde00, 0xd800,
        ];
        let text = quote_string_units(&units);
        assert_eq!(text, r#""\n\r\\\"\u0000\u0007\u007f\ud83d\ude00\ud800""#);
        for forbidden in ["\\u000a", "\\u000d", "\\u005c"] {
            assert!(!text.contains(forbidden), "{text} contains {forbidden}");
        }
        assert_eq!(quote_string("a\u{e9}"), "\"a\\u00e9\"");
    }

    #[test]
    fn unpaired_surrogate_constants_render_as_escapes() {
        let constant = Constant::StringUtf16(Arc::from(
            vec![0x0041, 0xd800, 0xd83d, 0xde00].into_boxed_slice(),
        ));
        assert_eq!(
            constant.java_literal().as_deref(),
            Some(r#""A\ud800\ud83d\ude00""#)
        );
        assert_eq!(constant.dump_literal(), r#""A\ud800\ud83d\ude00""#);
    }
}
