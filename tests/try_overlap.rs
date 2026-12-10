//! `TryOverlap` negative case.
//!
//! No Java source can produce partially overlapping exception ranges (javac
//! always nests or shares them), so the class file is assembled here: two
//! handler groups whose normally reachable block sets overlap without either
//! containing the other. The decoder must reject the method with `TryOverlap`,
//! which is a method-level placeholder (exit 4), never invalid source.

use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn utf8(bytes: &mut Vec<u8>, text: &str) {
    bytes.push(1);
    bytes.extend_from_slice(&(text.len() as u16).to_be_bytes());
    bytes.extend_from_slice(text.as_bytes());
}

fn class(bytes: &mut Vec<u8>, name_index: u16) {
    bytes.push(7);
    bytes.extend_from_slice(&name_index.to_be_bytes());
}

/// `public class TryOverlap { static void m(); }` whose exception table is
///
/// ```text
/// [0,3) -> handler at 4, catch java/lang/RuntimeException
/// [1,4) -> handler at 6, catch_all
/// ```
fn overlap_class() -> Vec<u8> {
    let mut constant_pool: Vec<u8> = Vec::new();
    // 1: Utf8 TryOverlap
    utf8(&mut constant_pool, "TryOverlap");
    // 2: Class #1
    class(&mut constant_pool, 1);
    // 3: Utf8 java/lang/Object
    utf8(&mut constant_pool, "java/lang/Object");
    // 4: Class #3
    class(&mut constant_pool, 3);
    // 5: Utf8 m
    utf8(&mut constant_pool, "m");
    // 6: Utf8 ()V
    utf8(&mut constant_pool, "()V");
    // 7: Utf8 Code
    utf8(&mut constant_pool, "Code");
    // 8: Utf8 java/lang/RuntimeException
    utf8(&mut constant_pool, "java/lang/RuntimeException");
    // 9: Class #8
    class(&mut constant_pool, 8);
    let constant_pool_count: u16 = 10;

    // nop; nop; nop; return; astore_0; return; astore_0; return
    let code: [u8; 8] = [0x00, 0x00, 0x00, 0xb1, 0x4b, 0xb1, 0x4b, 0xb1];
    // max_stack, max_locals, code_len, code, exception_table_length, entries,
    // attributes_count
    let exception_bytes: u16 = 2;
    let code_attribute_length: u32 =
        2 + 2 + 4 + code.len() as u32 + 2 + u32::from(exception_bytes) * 8 + 2;

    let mut code_attribute: Vec<u8> = Vec::new();
    code_attribute.extend_from_slice(&7u16.to_be_bytes());
    code_attribute.extend_from_slice(&code_attribute_length.to_be_bytes());
    code_attribute.extend_from_slice(&1u16.to_be_bytes());
    code_attribute.extend_from_slice(&1u16.to_be_bytes());
    code_attribute.extend_from_slice(&(code.len() as u32).to_be_bytes());
    code_attribute.extend_from_slice(&code);
    code_attribute.extend_from_slice(&exception_bytes.to_be_bytes());
    // [0,3) -> 4, RuntimeException
    code_attribute.extend_from_slice(&0u16.to_be_bytes());
    code_attribute.extend_from_slice(&3u16.to_be_bytes());
    code_attribute.extend_from_slice(&4u16.to_be_bytes());
    code_attribute.extend_from_slice(&9u16.to_be_bytes());
    // [1,4) -> 6, catch_all
    code_attribute.extend_from_slice(&1u16.to_be_bytes());
    code_attribute.extend_from_slice(&4u16.to_be_bytes());
    code_attribute.extend_from_slice(&6u16.to_be_bytes());
    code_attribute.extend_from_slice(&0u16.to_be_bytes());
    // no sub-attributes
    code_attribute.extend_from_slice(&0u16.to_be_bytes());

    let mut bytes: Vec<u8> = Vec::new();
    bytes.extend_from_slice(&[0xca, 0xfe, 0xba, 0xbe]);
    bytes.extend_from_slice(&0u16.to_be_bytes());
    bytes.extend_from_slice(&52u16.to_be_bytes());
    bytes.extend_from_slice(&constant_pool_count.to_be_bytes());
    bytes.extend_from_slice(&constant_pool);
    bytes.extend_from_slice(&0x0021u16.to_be_bytes());
    bytes.extend_from_slice(&2u16.to_be_bytes());
    bytes.extend_from_slice(&4u16.to_be_bytes());
    bytes.extend_from_slice(&0u16.to_be_bytes());
    bytes.extend_from_slice(&0u16.to_be_bytes());
    bytes.extend_from_slice(&1u16.to_be_bytes());
    bytes.extend_from_slice(&0x0009u16.to_be_bytes());
    bytes.extend_from_slice(&5u16.to_be_bytes());
    bytes.extend_from_slice(&6u16.to_be_bytes());
    bytes.extend_from_slice(&1u16.to_be_bytes());
    bytes.extend_from_slice(&code_attribute);
    bytes.extend_from_slice(&0u16.to_be_bytes());
    bytes
}

#[test]
fn overlapping_exception_ranges_are_rejected() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let work = root.join("target/try-overlap");
    let _ = fs::remove_dir_all(&work);
    fs::create_dir_all(&work).unwrap_or_else(|error| panic!("cannot create work dir: {error}"));
    let class_file = work.join("TryOverlap.class");
    fs::write(&class_file, overlap_class())
        .unwrap_or_else(|error| panic!("cannot write class file: {error}"));

    let output = Command::new(env!("CARGO_BIN_EXE_kurisu"))
        .arg(&class_file)
        .output()
        .unwrap_or_else(|error| panic!("cannot run kurisu: {error}"));
    assert_eq!(
        output.status.code(),
        Some(4),
        "overlap must be a method-level placeholder:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("[TryOverlap]"),
        "stderr must name the reason code:\n{stderr}"
    );
    let source = String::from_utf8_lossy(&output.stdout);
    assert!(
        source.contains("kurisu: TryOverlap"),
        "the placeholder body must carry the code:\n{source}"
    );
}
