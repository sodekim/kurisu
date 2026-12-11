//! A class-level constructor failure that cannot come from Java source.
//!
//! A missing super/this head is *class-level* `CtorUnrepresentable` (5), never
//! a class-level `Unrepresentable` and never a method placeholder. The class
//! is assembled here because javac always emits a head for a constructor.

use kurisu::{decompile, DiagCode};

#[test]
fn missing_constructor_head_is_class_level_ctor_unrepresentable() {
    let error = decompile(&class_without_head()).expect_err("the class cannot be expressed");
    assert_eq!(error.code, DiagCode::CtorUnrepresentable);
    assert!(error.stage.as_str() == "inits" || error.stage.as_str() == "emit");
}

/// `public class NoHead { public NoHead() { return; } }` with no `invokespecial`.
fn class_without_head() -> Vec<u8> {
    let mut bytes = Vec::new();
    put_u4(&mut bytes, 0xCAFE_BABE);
    put_u2(&mut bytes, 0);
    put_u2(&mut bytes, 52);
    put_u2(&mut bytes, 8); // constant_pool_count
    utf8(&mut bytes, "NoHead"); // #1
    class(&mut bytes, 1); // #2
    utf8(&mut bytes, "java/lang/Object"); // #3
    class(&mut bytes, 3); // #4
    utf8(&mut bytes, "<init>"); // #5
    utf8(&mut bytes, "()V"); // #6
    utf8(&mut bytes, "Code"); // #7

    put_u2(&mut bytes, 0x0021);
    put_u2(&mut bytes, 2);
    put_u2(&mut bytes, 4);
    put_u2(&mut bytes, 0);
    put_u2(&mut bytes, 0);
    put_u2(&mut bytes, 1);
    put_u2(&mut bytes, 0x0001);
    put_u2(&mut bytes, 5);
    put_u2(&mut bytes, 6);
    put_u2(&mut bytes, 1);
    put_u2(&mut bytes, 7);
    put_u4(&mut bytes, 13);
    put_u2(&mut bytes, 0);
    put_u2(&mut bytes, 1);
    put_u4(&mut bytes, 1);
    bytes.push(0xB1); // return
    put_u2(&mut bytes, 0);
    put_u2(&mut bytes, 0);
    put_u2(&mut bytes, 0);
    bytes
}

fn utf8(bytes: &mut Vec<u8>, value: &str) {
    bytes.push(1);
    put_u2(bytes, value.len() as u16);
    bytes.extend_from_slice(value.as_bytes());
}

fn class(bytes: &mut Vec<u8>, name_index: u16) {
    bytes.push(7);
    put_u2(bytes, name_index);
}

fn put_u2(bytes: &mut Vec<u8>, value: u16) {
    bytes.extend_from_slice(&value.to_be_bytes());
}

fn put_u4(bytes: &mut Vec<u8>, value: u32) {
    bytes.extend_from_slice(&value.to_be_bytes());
}
