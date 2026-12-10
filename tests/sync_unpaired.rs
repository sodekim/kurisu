//! `SyncUnpaired` negative case.
//!
//! A stack-valid method with a bare `monitorenter` and no matching
//! `monitorexit` cannot come from Java source. The class file is assembled
//! here so the decoder has to leave the monitor unpaired: the method must get
//! a placeholder body carrying `SyncUnpaired` (exit 4), never synthesized
//! paired source.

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

/// `public class SyncUnpaired { public void m() { monitorenter this; } }`
fn unpaired_class() -> Vec<u8> {
    let mut constant_pool: Vec<u8> = Vec::new();
    // 1: Utf8 SyncUnpaired
    utf8(&mut constant_pool, "SyncUnpaired");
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
    let constant_pool_count: u16 = 8;

    // aload_0; monitorenter; return
    let code: [u8; 3] = [0x2a, 0xc2, 0xb1];
    let code_attribute_length: u32 = 2 + 2 + 4 + code.len() as u32 + 2 + 2;

    let mut code_attribute: Vec<u8> = Vec::new();
    code_attribute.extend_from_slice(&7u16.to_be_bytes());
    code_attribute.extend_from_slice(&code_attribute_length.to_be_bytes());
    code_attribute.extend_from_slice(&1u16.to_be_bytes());
    code_attribute.extend_from_slice(&1u16.to_be_bytes());
    code_attribute.extend_from_slice(&(code.len() as u32).to_be_bytes());
    code_attribute.extend_from_slice(&code);
    // no exception table, no sub-attributes
    code_attribute.extend_from_slice(&0u16.to_be_bytes());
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
    bytes.extend_from_slice(&0x0001u16.to_be_bytes());
    bytes.extend_from_slice(&5u16.to_be_bytes());
    bytes.extend_from_slice(&6u16.to_be_bytes());
    bytes.extend_from_slice(&1u16.to_be_bytes());
    bytes.extend_from_slice(&code_attribute);
    bytes.extend_from_slice(&0u16.to_be_bytes());
    bytes
}

#[test]
fn unpaired_monitor_is_a_method_level_sync_unpaired() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let work = root.join("target/sync-unpaired");
    let _ = fs::remove_dir_all(&work);
    fs::create_dir_all(&work).unwrap_or_else(|error| panic!("cannot create work dir: {error}"));
    let class_file = work.join("SyncUnpaired.class");
    fs::write(&class_file, unpaired_class())
        .unwrap_or_else(|error| panic!("cannot write class file: {error}"));

    let output = Command::new(env!("CARGO_BIN_EXE_kurisu"))
        .arg(&class_file)
        .output()
        .unwrap_or_else(|error| panic!("cannot run kurisu: {error}"));
    assert_eq!(
        output.status.code(),
        Some(4),
        "an unpaired monitor must be a method-level placeholder:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("[SyncUnpaired]"),
        "stderr must name the reason code:\n{stderr}"
    );
    let source = String::from_utf8_lossy(&output.stdout);
    assert!(
        source.contains("kurisu: SyncUnpaired"),
        "the placeholder body must carry the code:\n{source}"
    );
    assert!(
        !source.contains("monitorenter") && !source.contains("monitorexit"),
        "bare monitor operations must never be emitted:\n{source}"
    );
}
