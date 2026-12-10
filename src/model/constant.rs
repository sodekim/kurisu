//! Constant pool vocabulary, shared by `lift`, dump and `emit`.

use std::sync::Arc;

use crate::model::descriptor::{MethodDescriptor, TypeRef};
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
    let mut text = format!("{value}");
    if !text.contains('.') && !text.contains('e') && !text.contains('E') {
        text.push_str(".0");
    }
    text.push('f');
    text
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
    let mut text = format!("{value}");
    if !text.contains('.') && !text.contains('e') && !text.contains('E') {
        text.push_str(".0");
    }
    text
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

#[cfg(test)]
mod tests {
    use super::*;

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
