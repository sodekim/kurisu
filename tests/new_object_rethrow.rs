//! Regression for the T2 finding: a `new` used only as the receiver of its
//! `<init>` must stay attached even when constructor arguments cross
//! effect barriers (`throw new T("x" + y)`, `return new T(...)`).
//!
//! This is an external-behavior test: compile a real class with javac 8 and
//! decompile it through the public library entry point.

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

use kurisu::{decompile, Artifact};

mod support;

#[test]
fn throw_new_keeps_the_constructor_attached() {
    let javac = support::jdk_tool("javac");
    support::verify_jdk8(&javac);

    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let dir = root.join("target/new-object-rethrow");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("src")).unwrap_or_else(|error| panic!("mkdir: {error}"));
    fs::create_dir_all(dir.join("classes")).unwrap_or_else(|error| panic!("mkdir: {error}"));
    let source = dir.join("src/ThrowNew.java");
    fs::write(
        &source,
        r#"
public class ThrowNew {
    static IllegalArgumentException make(int v) {
        if (v < 0) {
            throw new IllegalArgumentException("neg: " + v);
        }
        return new IllegalArgumentException("pos: " + v);
    }

    static String check(int v) {
        try {
            if (v < 0) {
                throw new IllegalArgumentException("bad " + v);
            }
            return "ok";
        } catch (IllegalArgumentException e) {
            return e.getMessage();
        }
    }
}
"#,
    )
    .unwrap_or_else(|error| panic!("write source: {error}"));

    let output = Command::new(&javac)
        .arg("-g")
        .arg("-encoding")
        .arg("UTF-8")
        .arg("-d")
        .arg(dir.join("classes"))
        .arg(&source)
        .output()
        .unwrap_or_else(|error| panic!("cannot run {}: {error}", javac.display()));
    assert!(
        output.status.success(),
        "javac failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let bytes = fs::read(dir.join("classes/ThrowNew.class"))
        .unwrap_or_else(|error| panic!("read class: {error}"));
    let output = decompile(&bytes).unwrap_or_else(|error| {
        panic!(
            "decompile failed with [{}] {}",
            error.code.as_str(),
            error.message
        )
    });
    assert_eq!(output.exit_code(), 0, "diags: {:?}", output.diags);
    assert!(
        !output.diags.iter().any(|diag| diag
            .message
            .contains("constructor invocation is not attached")),
        "constructor invocation was detached: {:?}",
        output.diags
    );
    let Artifact::Source { text, .. } = &output.artifact else {
        panic!("expected source output");
    };
    assert!(
        !text.contains("UnsupportedOperationException(\"kurisu:"),
        "method fell back to a placeholder:\n{text}"
    );
    assert!(
        text.contains("throw new IllegalArgumentException("),
        "throw-new was not rendered as one expression:\n{text}"
    );
    assert!(
        text.contains("return new IllegalArgumentException("),
        "return-new was not rendered as one expression:\n{text}"
    );
}
