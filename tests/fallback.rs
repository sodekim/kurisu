//! Fallback diagnostics that cannot be produced by javac from a Java source:
//! `jsr` is the canonical `UnsupportedBytecode` input.

use kurisu::{decompile, DiagCode};

#[test]
fn jsr_is_a_method_placeholder_with_unsupported_bytecode() {
    let output = decompile(&class_with_jsr()).expect("the class wrapper is valid");
    assert_eq!(output.exit_code(), 4);
    assert!(output.diags.iter().any(|diag| {
        diag.code == DiagCode::UnsupportedBytecode && diag.stage == kurisu::Stage::Lift
    }));
    assert!(output
        .report
        .methods
        .iter()
        .any(|method| method.stub == Some(DiagCode::UnsupportedBytecode)));
    assert!(output
        .diagnostic_lines("Unsupported")
        .iter()
        .any(|line| { line.starts_with("error[UnsupportedBytecode] lift m()V ") }));
}

/// Hand-assembled Java 8 class:
///
/// ```java
/// public class Unsupported {
///     public static void m() {
///         jsr 0; // rejected by lift
///     }
/// }
/// ```
fn class_with_jsr() -> Vec<u8> {
    let mut bytes = Vec::new();
    put_u4(&mut bytes, 0xCAFE_BABE);
    put_u2(&mut bytes, 0); // minor
    put_u2(&mut bytes, 52); // major
    put_u2(&mut bytes, 8); // constant_pool_count
    utf8(&mut bytes, "Unsupported"); // #1
    class(&mut bytes, 1); // #2
    utf8(&mut bytes, "java/lang/Object"); // #3
    class(&mut bytes, 3); // #4
    utf8(&mut bytes, "m"); // #5
    utf8(&mut bytes, "()V"); // #6
    utf8(&mut bytes, "Code"); // #7

    put_u2(&mut bytes, 0x0021); // ACC_PUBLIC | ACC_SUPER
    put_u2(&mut bytes, 2); // this
    put_u2(&mut bytes, 4); // super
    put_u2(&mut bytes, 0); // interfaces
    put_u2(&mut bytes, 0); // fields

    put_u2(&mut bytes, 1); // methods
    put_u2(&mut bytes, 0x0009); // public static
    put_u2(&mut bytes, 5); // name
    put_u2(&mut bytes, 6); // descriptor
    put_u2(&mut bytes, 1); // attributes
    put_u2(&mut bytes, 7); // "Code"
    put_u4(&mut bytes, 15);
    put_u2(&mut bytes, 0); // max_stack
    put_u2(&mut bytes, 0); // max_locals
    put_u4(&mut bytes, 3); // code_length
    bytes.extend_from_slice(&[0xA8, 0x00, 0x00]); // jsr 0
    put_u2(&mut bytes, 0); // exception table
    put_u2(&mut bytes, 0); // code attributes

    put_u2(&mut bytes, 0); // class attributes
    bytes
}

fn utf8(bytes: &mut Vec<u8>, value: &str) {
    put_u1(bytes, 1);
    put_u2(bytes, value.len() as u16);
    bytes.extend_from_slice(value.as_bytes());
}

fn class(bytes: &mut Vec<u8>, name_index: u16) {
    put_u1(bytes, 7);
    put_u2(bytes, name_index);
}

fn put_u1(bytes: &mut Vec<u8>, value: u8) {
    bytes.push(value);
}

fn put_u2(bytes: &mut Vec<u8>, value: u16) {
    bytes.extend_from_slice(&value.to_be_bytes());
}

fn put_u4(bytes: &mut Vec<u8>, value: u32) {
    bytes.extend_from_slice(&value.to_be_bytes());
}
