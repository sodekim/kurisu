//! Java 8 interface and annotation declaration output (spec §5.11).
//!
//! Interface classes used to fail with `EmitFailed`; v0.1 now renders fields,
//! abstract methods, static methods and default methods, plus the
//! empty-element-set `@interface` form. Annotation *uses* stay unprinted.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use kurisu::{decompile, Artifact};

mod support;

fn compile(directory: &str, file_stem: &str, source: &str) -> (PathBuf, PathBuf) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let work = root.join("target/interfaces").join(directory);
    let _ = fs::remove_dir_all(&work);
    let src = work.join("src/demo");
    fs::create_dir_all(&src).unwrap_or_else(|error| panic!("cannot create source dir: {error}"));
    let source_path = src.join(format!("{file_stem}.java"));
    fs::write(&source_path, source).unwrap_or_else(|error| panic!("cannot write source: {error}"));
    let classes = work.join("classes");
    fs::create_dir_all(&classes).unwrap_or_else(|error| panic!("cannot create classes: {error}"));
    let javac = support::javac8();
    support::verify_jdk8(&javac);
    let output = Command::new(&javac)
        .args(["-encoding", "UTF-8", "-g", "-d"])
        .arg(&classes)
        .arg(&source_path)
        .output()
        .unwrap_or_else(|error| panic!("cannot run javac: {error}"));
    assert!(
        output.status.success(),
        "javac failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    (classes, work)
}

fn emitted(bytes: &[u8]) -> String {
    let output = decompile(bytes).expect("interface output must not be a class failure");
    let Artifact::Source { text, .. } = output.artifact else {
        panic!("expected source artifact");
    };
    text
}

fn recompile(work: &Path, files: &[&PathBuf]) {
    let decoded = work.join("decoded/demo");
    let recompiled = work.join("recompiled");
    fs::create_dir_all(&recompiled).unwrap_or_else(|error| panic!("cannot create output: {error}"));
    let mut command = Command::new(support::javac8());
    command.args(["-encoding", "UTF-8", "-d"]).arg(&recompiled);
    for file in files {
        let name = file
            .file_stem()
            .map(|stem| format!("{}.java", stem.to_string_lossy()))
            .unwrap_or_default();
        let target = decoded.join(name);
        fs::create_dir_all(target.parent().unwrap_or(&decoded)).ok();
        fs::write(&target, emitted(&fs::read(file).unwrap_or_default()))
            .unwrap_or_else(|error| panic!("cannot write decoded source: {error}"));
        command.arg(target);
    }
    let output = command
        .output()
        .unwrap_or_else(|error| panic!("cannot run javac: {error}"));
    assert!(
        output.status.success(),
        "generated interfaces failed javac 8:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn java8_interface_members_are_rendered() {
    let source = r#"package demo;
public interface Iface {
    int CONST = 7;
    Object OBJ = new Object();
    int abstractMethod(int x);
    default int twice(int x) { return abstractMethod(x) * 2; }
    static int plusOne(int x) { return x + 1; }
}
"#;
    let (classes, work) = compile("members", "Iface", source);
    let file = classes.join("demo/Iface.class");
    let text = emitted(&fs::read(&file).unwrap());
    assert!(text.contains("public interface Iface {"), "{text}");
    assert!(
        text.contains("public static final int CONST = 7;"),
        "{text}"
    );
    assert!(
        text.contains("public abstract int abstractMethod(int p0);"),
        "{text}"
    );
    assert!(text.contains("public default int twice(int x)"), "{text}");
    assert!(text.contains("public static int plusOne(int x)"), "{text}");
    recompile(&work, &[&file]);
}

#[test]
fn annotation_type_uses_the_empty_element_set_form() {
    let source = r#"package demo;
public @interface Ann {
    String value() default "x";
    int count() default 1;
}
"#;
    let (classes, work) = compile("annotation", "Ann", source);
    let file = classes.join("demo/Ann.class");
    let text = emitted(&fs::read(&file).unwrap());
    assert!(text.contains("public @interface Ann {"), "{text}");
    assert!(text.contains("}\n"), "{text}");
    assert!(!text.contains("String value()"), "{text}");
    recompile(&work, &[&file]);
}
