//! Negative paths of the `lambda` stage (issue #34, ADR 0008):
//!
//! - a call site whose bootstrap owner is not `LambdaMetafactory` is not a
//!   lambda call site and reaches the reject tier (`Unrepresentable`, exit 4);
//! - `MethodHandle` / `MethodType` constants in source position (`ldc`) have no
//!   Java 8 spelling and reject the method;
//! - `max_lambda_depth` rejects the call site without truncating the nested
//!   subtree.
//!
//! javac 8 cannot emit the first two shapes, so the class files here are a
//! patched javac output and a hand-assembled class.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use kurisu::{decompile_with, Budget, Options};

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_kurisu"))
}

fn work_dir(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target/lambda-negatives")
        .join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap_or_else(|error| panic!("cannot create work dir: {error}"));
    dir
}

fn assert_rejected(output: &Output, what: &str) {
    assert_eq!(
        output.status.code(),
        Some(4),
        "{what}: exit\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("[Unrepresentable]"),
        "{what}: stderr does not carry [Unrepresentable]:\n{stderr}"
    );
}

fn jdk_tool(tool: &str) -> PathBuf {
    let test_binary = if cfg!(windows) {
        format!("{tool}.exe")
    } else {
        tool.to_string()
    };
    if let Some(home) = env::var_os("JAVA_HOME") {
        let candidate = PathBuf::from(home).join("bin").join(&test_binary);
        if candidate.is_file() {
            return candidate;
        }
    }
    PathBuf::from(test_binary)
}

fn compile_fixture(name: &str, main: &str, classes: &Path) -> Vec<u8> {
    let javac = jdk_tool("javac");
    let version = Command::new(&javac)
        .arg("-version")
        .output()
        .unwrap_or_else(|error| panic!("JDK 8 is required but javac failed: {error}"));
    assert!(
        format!(
            "{}{}",
            String::from_utf8_lossy(&version.stdout),
            String::from_utf8_lossy(&version.stderr)
        )
        .contains("1.8"),
        "JDK 8 is required"
    );
    fs::create_dir_all(classes).unwrap_or_else(|error| panic!("cannot create classes: {error}"));
    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/java")
        .join(name)
        .join(format!("{name}.java"));
    let output = Command::new(&javac)
        .args(["-J-Duser.language=en", "-encoding", "UTF-8", "-g", "-d"])
        .arg(classes)
        .arg(&source)
        .output()
        .unwrap_or_else(|error| panic!("cannot run javac: {error}"));
    assert!(
        output.status.success(),
        "javac failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let class_file = classes.join(main.replace('.', "/")).with_extension("class");
    fs::read(&class_file).unwrap_or_else(|error| panic!("cannot read class file: {error}"))
}

#[test]
fn non_lambda_metafactory_bootstrap_is_rejected() {
    let work = work_dir("non-javac-indy");
    let bytes = compile_fixture("LambdaCapture", "demo.LambdaCapture", &work.join("classes"));
    let old = b"java/lang/invoke/LambdaMetafactory";
    let new = b"java/lang/invoke/XambdaMetafactory";
    assert_eq!(old.len(), new.len());
    let mut patched = Vec::with_capacity(bytes.len());
    let mut matched = 0usize;
    let mut cursor = 0usize;
    while cursor < bytes.len() {
        if bytes[cursor..].starts_with(old) {
            matched = matched.saturating_add(1);
            patched.extend_from_slice(new);
            cursor += old.len();
        } else {
            patched.push(bytes[cursor]);
            cursor += 1;
        }
    }
    assert_eq!(matched, 1, "bootstrap owner constant was not found once");
    let class_file = work.join("PatchedIndy.class");
    fs::write(&class_file, patched).unwrap_or_else(|error| panic!("cannot write class: {error}"));

    let output = bin()
        .arg(&class_file)
        .output()
        .unwrap_or_else(|error| panic!("cannot run kurisu: {error}"));
    assert_rejected(&output, "non-javac indy");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("lambda "),
        "the reject must come from the lambda stage:\n{stderr}"
    );
}

#[test]
fn source_position_method_handle_and_method_type_are_rejected() {
    let work = work_dir("ldc-constants");
    for (name, constant) in [
        ("MethodHandleLdc", LdcConstant::MethodHandle),
        ("MethodTypeLdc", LdcConstant::MethodType),
    ] {
        let class_file = work.join(format!("{name}.class"));
        fs::write(&class_file, minimal_ldc_class(name, constant))
            .unwrap_or_else(|error| panic!("cannot write class: {error}"));
        let output = bin()
            .arg(&class_file)
            .output()
            .unwrap_or_else(|error| panic!("cannot run kurisu: {error}"));
        assert_rejected(&output, name);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("constant cannot be rendered in source"),
            "{name}: unexpected stderr:\n{stderr}"
        );
    }
}

#[test]
fn lambda_depth_limit_rejects_the_call_site() {
    let work = work_dir("depth");
    let bytes = compile_fixture("LambdaCapture", "demo.LambdaCapture", &work.join("classes"));
    let options = Options {
        budget: Budget {
            max_lambda_depth: 0,
            ..Budget::default()
        },
        ..Options::default()
    };
    let output = decompile_with(&bytes, &options)
        .unwrap_or_else(|error| panic!("decompile failed: {error:?}"));
    assert_eq!(output.exit_code(), 4, "depth limit must reject the method");
    assert!(
        output.diags.iter().any(|diag| {
            diag.code == kurisu::DiagCode::Unrepresentable
                && diag.stage == kurisu::Stage::Lambda
                && diag.message.contains("max_lambda_depth")
        }),
        "no lambda-depth diagnostic: {:?}",
        output.diags
    );

    // The default budget accepts the same nested fixture end to end.
    let default = decompile_with(&bytes, &Options::default())
        .unwrap_or_else(|error| panic!("decompile failed: {error:?}"));
    assert_eq!(default.exit_code(), 0);
    assert!(
        !default
            .diags
            .iter()
            .any(|diag| diag.message.contains("max_lambda_depth")),
        "the default depth budget must not trip"
    );
}

#[derive(Clone, Copy)]
enum LdcConstant {
    MethodHandle,
    MethodType,
}

/// Hand-assembled class with a source-position `ldc_w` of a `MethodHandle` or
/// `MethodType` constant:
///
/// ```text
/// public class <Name> {
///     public <Name>() { super(); }
///     public static Object load() { return <constant>; }
/// }
/// ```
fn minimal_ldc_class(name: &str, constant: LdcConstant) -> Vec<u8> {
    let mut pool: Vec<Vec<u8>> = Vec::new();
    let utf8 = |pool: &mut Vec<Vec<u8>>, text: &str| -> u16 {
        let bytes = text.as_bytes();
        let mut entry = vec![1u8];
        entry.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
        entry.extend_from_slice(bytes);
        pool.push(entry);
        pool.len() as u16
    };
    let this_name = utf8(&mut pool, name);
    let this_class = {
        pool.push(vec![7, (this_name >> 8) as u8, this_name as u8]);
        pool.len() as u16
    };
    let object_name = utf8(&mut pool, "java/lang/Object");
    let object_class = {
        pool.push(vec![7, (object_name >> 8) as u8, object_name as u8]);
        pool.len() as u16
    };
    let init_name = utf8(&mut pool, "<init>");
    let void_desc = utf8(&mut pool, "()V");
    let init_nat = {
        pool.push(vec![
            12,
            (init_name >> 8) as u8,
            init_name as u8,
            (void_desc >> 8) as u8,
            void_desc as u8,
        ]);
        pool.len() as u16
    };
    let init_ref = {
        pool.push(vec![
            10,
            (object_class >> 8) as u8,
            object_class as u8,
            (init_nat >> 8) as u8,
            init_nat as u8,
        ]);
        pool.len() as u16
    };
    let code_name = utf8(&mut pool, "Code");
    let load_name = utf8(&mut pool, "load");
    let load_desc = utf8(&mut pool, "()Ljava/lang/Object;");
    let target_name = utf8(&mut pool, "target");
    let target_nat = {
        pool.push(vec![
            12,
            (target_name >> 8) as u8,
            target_name as u8,
            (void_desc >> 8) as u8,
            void_desc as u8,
        ]);
        pool.len() as u16
    };
    let target_ref = {
        pool.push(vec![
            10,
            (this_class >> 8) as u8,
            this_class as u8,
            (target_nat >> 8) as u8,
            target_nat as u8,
        ]);
        pool.len() as u16
    };
    let constant_index = {
        let entry = match constant {
            LdcConstant::MethodHandle => {
                // REF_invokeStatic target
                vec![15, 6, (target_ref >> 8) as u8, target_ref as u8]
            }
            LdcConstant::MethodType => {
                // MethodType ()V
                vec![16, (void_desc >> 8) as u8, void_desc as u8]
            }
        };
        pool.push(entry);
        pool.len() as u16
    };

    let mut out = Vec::new();
    out.extend_from_slice(&[0xca, 0xfe, 0xba, 0xbe]);
    out.extend_from_slice(&0u16.to_be_bytes()); // minor
    out.extend_from_slice(&52u16.to_be_bytes()); // major
    out.extend_from_slice(&((pool.len() + 1) as u16).to_be_bytes());
    for entry in &pool {
        out.extend_from_slice(entry);
    }
    out.extend_from_slice(&0x0021u16.to_be_bytes()); // public super
    out.extend_from_slice(&this_class.to_be_bytes());
    out.extend_from_slice(&object_class.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes()); // interfaces
    out.extend_from_slice(&0u16.to_be_bytes()); // fields
    out.extend_from_slice(&2u16.to_be_bytes()); // methods

    // <init>: aload_0; invokespecial Object.<init>; return
    push_method(
        &mut out,
        0x0001,
        init_name,
        void_desc,
        code_name,
        1,
        1,
        &[0x2a, 0xb7, (init_ref >> 8) as u8, init_ref as u8, 0xb1],
    );
    // static Object load(): ldc_w <constant>; areturn
    push_method(
        &mut out,
        0x0009,
        load_name,
        load_desc,
        code_name,
        1,
        0,
        &[
            0x13,
            (constant_index >> 8) as u8,
            constant_index as u8,
            0xb0,
        ],
    );
    out.extend_from_slice(&0u16.to_be_bytes()); // class attributes
    out
}

#[allow(clippy::too_many_arguments)]
fn push_method(
    out: &mut Vec<u8>,
    access: u16,
    name: u16,
    desc: u16,
    code_name: u16,
    max_stack: u16,
    max_locals: u16,
    code: &[u8],
) {
    out.extend_from_slice(&access.to_be_bytes());
    out.extend_from_slice(&name.to_be_bytes());
    out.extend_from_slice(&desc.to_be_bytes());
    out.extend_from_slice(&1u16.to_be_bytes()); // one attribute
    let attribute_len = 2 + 2 + 4 + code.len() as u32 + 2 + 2;
    out.extend_from_slice(&code_name.to_be_bytes());
    out.extend_from_slice(&attribute_len.to_be_bytes());
    out.extend_from_slice(&max_stack.to_be_bytes());
    out.extend_from_slice(&max_locals.to_be_bytes());
    out.extend_from_slice(&(code.len() as u32).to_be_bytes());
    out.extend_from_slice(code);
    out.extend_from_slice(&0u16.to_be_bytes()); // exception table
    out.extend_from_slice(&0u16.to_be_bytes()); // code attributes
}
