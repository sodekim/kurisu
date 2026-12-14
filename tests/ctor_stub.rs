//! A refused constructor keeps its `CtorCall` (ADR 0012 §6, #65).
//!
//! The reference closure refuses a body that still calls a member `prepare`
//! dropped. When that body is a constructor, the placeholder must print the
//! original `super(...)`/`this(...)` before the fixed throw: a base class with
//! no no-arg constructor leaves no implicit `super()` to fall back on.
//!
//! The input is hand-assembled because `javac` cannot emit a direct call to a
//! dropped synthetic (`lambda$…`) method from Java source; the *output* is the
//! real product and is recompiled with `javac 8` against a base class that has
//! only `Base(int)`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use kurisu::{decompile, Artifact};

mod support;

const BASE: &str = r#"package demo;

public class Base {
    public Base(int x) {
    }
}
"#;

fn work_dir(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target/ctor-stub-tests")
        .join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap_or_else(|error| panic!("cannot create work dir: {error}"));
    dir
}

fn javac() -> PathBuf {
    let javac = support::javac8();
    support::verify_jdk8(&javac);
    javac
}

fn compile_java(javac: &Path, source: &Path, out: &Path, classpath: Option<&Path>) {
    fs::create_dir_all(out)
        .unwrap_or_else(|error| panic!("cannot create {}: {error}", out.display()));
    let mut command = Command::new(javac);
    command
        .args(["-J-Duser.language=en", "-encoding", "UTF-8", "-d"])
        .arg(out);
    if let Some(classpath) = classpath {
        command.arg("-cp").arg(classpath);
    }
    command.arg(source);
    let output = command
        .output()
        .unwrap_or_else(|error| panic!("cannot run javac: {error}"));
    assert!(
        output.status.success(),
        "javac failed for {}:\n{}",
        source.display(),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// A constant pool with the four entry kinds this fixture needs.
struct Pool {
    entries: Vec<u8>,
    next: u16,
}

impl Pool {
    fn new() -> Self {
        Pool {
            entries: Vec::new(),
            next: 1,
        }
    }

    fn push(&mut self, bytes: &[u8]) -> u16 {
        let index = self.next;
        self.entries.extend_from_slice(bytes);
        self.next += 1;
        index
    }

    fn utf8(&mut self, value: &str) -> u16 {
        let mut bytes = vec![1];
        put_u2(&mut bytes, value.len() as u16);
        bytes.extend_from_slice(value.as_bytes());
        self.push(&bytes)
    }

    fn class(&mut self, name: u16) -> u16 {
        let mut bytes = vec![7];
        put_u2(&mut bytes, name);
        self.push(&bytes)
    }

    fn name_and_type(&mut self, name: u16, desc: u16) -> u16 {
        let mut bytes = vec![12];
        put_u2(&mut bytes, name);
        put_u2(&mut bytes, desc);
        self.push(&bytes)
    }

    fn methodref(&mut self, class: u16, nat: u16) -> u16 {
        let mut bytes = vec![10];
        put_u2(&mut bytes, class);
        put_u2(&mut bytes, nat);
        self.push(&bytes)
    }

    fn fieldref(&mut self, class: u16, nat: u16) -> u16 {
        let mut bytes = vec![9];
        put_u2(&mut bytes, class);
        put_u2(&mut bytes, nat);
        self.push(&bytes)
    }

    fn string(&mut self, utf8: u16) -> u16 {
        let mut bytes = vec![8];
        put_u2(&mut bytes, utf8);
        self.push(&bytes)
    }
}

/// One method entry: flags, name index, descriptor index and its Code bytes.
struct Method {
    flags: u16,
    name: u16,
    desc: u16,
    max_stack: u16,
    max_locals: u16,
    code: Vec<u8>,
}

/// `enum demo/EnumStub { A }` whose constructor is `super(name, ordinal)`
/// followed by a call to the synthetic `lambda$new$0`, which `prepare` drops.
///
/// `complex` adds a user static call to `<clinit>` so `is_simple_enum` fails and
/// the class is written as the v0.1 degraded `final class`: the simple enum
/// drops its whole head (no explicit `super`), the degraded one reduces
/// `super(Enum)` to `super()`.
fn enum_class(complex: bool) -> Vec<u8> {
    let mut pool = Pool::new();
    let this_name = pool.utf8("demo/EnumStub");
    let this_class = pool.class(this_name);
    let enum_name = pool.utf8("java/lang/Enum");
    let enum_class_ref = pool.class(enum_name);
    let init_name = pool.utf8("<init>");
    let init_desc = pool.utf8("(Ljava/lang/String;I)V");
    let clinit_name = pool.utf8("<clinit>");
    let void_desc = pool.utf8("()V");
    let code_name = pool.utf8("Code");
    let lambda_name = pool.utf8("lambda$new$0");
    let helper_name = pool.utf8("helper");
    let constant_name = pool.utf8("A");
    let constant_desc = pool.utf8("Ldemo/EnumStub;");
    let init_nat = pool.name_and_type(init_name, init_desc);
    let enum_init = pool.methodref(enum_class_ref, init_nat);
    let this_init = pool.methodref(this_class, init_nat);
    let lambda_nat = pool.name_and_type(lambda_name, void_desc);
    let lambda_ref = pool.methodref(this_class, lambda_nat);
    let helper_nat = pool.name_and_type(helper_name, void_desc);
    let helper_ref = pool.methodref(this_class, helper_nat);
    let constant_nat = pool.name_and_type(constant_name, constant_desc);
    let constant_ref = pool.fieldref(this_class, constant_nat);
    let constant_text = pool.string(constant_name);

    let mut ctor_code = vec![0x2A, 0x2B, 0x1C]; // aload_0, aload_1, iload_2
    ctor_code.push(0xB7); // invokespecial Enum.<init>(String,int)
    put_u2(&mut ctor_code, enum_init);
    ctor_code.push(0xB8); // invokestatic lambda$new$0
    put_u2(&mut ctor_code, lambda_ref);
    ctor_code.push(0xB1);
    let mut clinit_code = vec![0xBB]; // new EnumStub
    put_u2(&mut clinit_code, this_class);
    clinit_code.push(0x59); // dup
    clinit_code.push(0x12); // ldc "A"
    clinit_code.push(u8::try_from(constant_text).expect("ldc index fits"));
    clinit_code.push(0x03); // iconst_0
    clinit_code.push(0xB7); // invokespecial EnumStub.<init>(String,int)
    put_u2(&mut clinit_code, this_init);
    clinit_code.push(0xB3); // putstatic A
    put_u2(&mut clinit_code, constant_ref);
    if complex {
        clinit_code.push(0xB8); // invokestatic helper()
        put_u2(&mut clinit_code, helper_ref);
    }
    clinit_code.push(0xB1);

    let mut methods = vec![
        Method {
            flags: 0x0002, // private
            name: init_name,
            desc: init_desc,
            max_stack: 2,
            max_locals: 3,
            code: ctor_code,
        },
        Method {
            flags: 0x0002 | 0x0008 | 0x1000, // private static synthetic
            name: lambda_name,
            desc: void_desc,
            max_stack: 0,
            max_locals: 0,
            code: vec![0xB1],
        },
        Method {
            flags: 0x0008, // static
            name: clinit_name,
            desc: void_desc,
            max_stack: 3,
            max_locals: 0,
            code: clinit_code,
        },
    ];
    if complex {
        methods.push(Method {
            flags: 0x0008,
            name: helper_name,
            desc: void_desc,
            max_stack: 0,
            max_locals: 0,
            code: vec![0xB1],
        });
    }

    let mut bytes = Vec::new();
    put_u4(&mut bytes, 0xCAFE_BABE);
    put_u2(&mut bytes, 0); // minor
    put_u2(&mut bytes, 52); // major
    put_u2(&mut bytes, pool.next); // constant_pool_count
    bytes.extend_from_slice(&pool.entries);

    put_u2(&mut bytes, 0x4021); // ACC_PUBLIC | ACC_SUPER | ACC_ENUM
    put_u2(&mut bytes, this_class);
    put_u2(&mut bytes, enum_class_ref);
    put_u2(&mut bytes, 0); // interfaces
    put_u2(&mut bytes, 1); // fields
    put_u2(&mut bytes, 0x4019); // ACC_PUBLIC | ACC_STATIC | ACC_FINAL | ACC_ENUM
    put_u2(&mut bytes, constant_name);
    put_u2(&mut bytes, constant_desc);
    put_u2(&mut bytes, 0); // field attributes

    put_u2(
        &mut bytes,
        u16::try_from(methods.len()).expect("method count"),
    );
    for method in methods {
        put_u2(&mut bytes, method.flags);
        put_u2(&mut bytes, method.name);
        put_u2(&mut bytes, method.desc);
        put_u2(&mut bytes, 1);
        code_attribute(
            &mut bytes,
            code_name,
            method.max_stack,
            method.max_locals,
            &method.code,
        );
    }

    put_u2(&mut bytes, 0); // class attributes
    bytes
}

/// `public class Probe extends Base` whose constructor is `super(x)` followed by
/// a call to the synthetic `lambda$new$0`, which `prepare` drops.
fn probe_class() -> Vec<u8> {
    let mut pool = Pool::new();
    let this_name = pool.utf8("demo/Probe");
    let this_class = pool.class(this_name);
    let super_name = pool.utf8("demo/Base");
    let super_class = pool.class(super_name);
    let init_name = pool.utf8("<init>");
    let init_desc = pool.utf8("(I)V");
    let code_name = pool.utf8("Code");
    let lambda_name = pool.utf8("lambda$new$0");
    let void_desc = pool.utf8("()V");
    let init_nat = pool.name_and_type(init_name, init_desc);
    let base_init = pool.methodref(super_class, init_nat);
    let lambda_nat = pool.name_and_type(lambda_name, void_desc);
    let lambda_ref = pool.methodref(this_class, lambda_nat);

    let mut bytes = Vec::new();
    put_u4(&mut bytes, 0xCAFE_BABE);
    put_u2(&mut bytes, 0); // minor
    put_u2(&mut bytes, 52); // major
    put_u2(&mut bytes, pool.next); // constant_pool_count
    bytes.extend_from_slice(&pool.entries);

    put_u2(&mut bytes, 0x0021); // ACC_PUBLIC | ACC_SUPER
    put_u2(&mut bytes, this_class);
    put_u2(&mut bytes, super_class);
    put_u2(&mut bytes, 0); // interfaces
    put_u2(&mut bytes, 0); // fields

    put_u2(&mut bytes, 2); // methods
                           // public Probe(int x) { super(x); lambda$new$0(); }
    put_u2(&mut bytes, 0x0001);
    put_u2(&mut bytes, init_name);
    put_u2(&mut bytes, init_desc);
    put_u2(&mut bytes, 1);
    let mut ctor_code = Vec::new();
    ctor_code.push(0x2A); // aload_0
    ctor_code.push(0x1B); // iload_1
    ctor_code.push(0xB7); // invokespecial
    put_u2(&mut ctor_code, base_init);
    ctor_code.push(0xB8); // invokestatic
    put_u2(&mut ctor_code, lambda_ref);
    ctor_code.push(0xB1); // return
    code_attribute(&mut bytes, code_name, 2, 2, &ctor_code);

    // private static synthetic void lambda$new$0() { return; }
    put_u2(&mut bytes, 0x0002 | 0x0008 | 0x1000);
    put_u2(&mut bytes, lambda_name);
    put_u2(&mut bytes, void_desc);
    put_u2(&mut bytes, 1);
    code_attribute(&mut bytes, code_name, 0, 0, &[0xB1]);

    put_u2(&mut bytes, 0); // class attributes
    bytes
}

fn code_attribute(
    bytes: &mut Vec<u8>,
    code_name: u16,
    max_stack: u16,
    max_locals: u16,
    code: &[u8],
) {
    put_u2(bytes, code_name);
    put_u4(bytes, (2 + 2 + 4 + code.len() + 2 + 2) as u32);
    put_u2(bytes, max_stack);
    put_u2(bytes, max_locals);
    put_u4(bytes, code.len() as u32);
    bytes.extend_from_slice(code);
    put_u2(bytes, 0); // exception table
    put_u2(bytes, 0); // Code attributes
}

fn put_u2(bytes: &mut Vec<u8>, value: u16) {
    bytes.extend_from_slice(&value.to_be_bytes());
}

fn put_u4(bytes: &mut Vec<u8>, value: u32) {
    bytes.extend_from_slice(&value.to_be_bytes());
}

/// A base class with only `Base(int)` makes a headless placeholder
/// uncompilable: the constructor would implicitly call a no-arg super.
#[test]
fn a_refused_constructor_keeps_its_head_and_the_output_recompiles() {
    let work = work_dir("ctor-stub");
    let javac = javac();

    let base_source = work.join("src/demo/Base.java");
    fs::create_dir_all(base_source.parent().expect("source dir"))
        .unwrap_or_else(|error| panic!("cannot create source dir: {error}"));
    fs::write(&base_source, BASE).unwrap_or_else(|error| panic!("cannot write Base.java: {error}"));
    let classes = work.join("classes");
    compile_java(&javac, &base_source, &classes, None);

    let probe = classes.join("demo/Probe.class");
    fs::write(&probe, probe_class())
        .unwrap_or_else(|error| panic!("cannot write Probe.class: {error}"));

    let bytes = fs::read(&probe).unwrap_or_else(|error| panic!("cannot read Probe.class: {error}"));
    let output = decompile(&bytes).expect("the class wrapper is valid");
    assert_eq!(output.exit_code(), 4, "the body is a placeholder");
    assert!(
        output.diags.iter().any(|diag| {
            diag.code == kurisu::DiagCode::Unrepresentable && diag.message.contains("lambda$new$0")
        }),
        "the dangling reference is the reason: {:?}",
        output.diags
    );
    let Artifact::Source { text, .. } = &output.artifact else {
        panic!("the artifact is source");
    };

    assert!(
        !text.contains("lambda$new$0"),
        "the dropped synthetic is gone:\n{text}"
    );
    let head = text
        .find("super(")
        .unwrap_or_else(|| panic!("the placeholder calls the base constructor:\n{text}"));
    let thrown = text
        .find("UnsupportedOperationException")
        .unwrap_or_else(|| panic!("the placeholder throws:\n{text}"));
    assert!(head < thrown, "the head prints before the throw:\n{text}");
    assert!(
        text.contains("kurisu: Unrepresentable"),
        "the placeholder names the reason:\n{text}"
    );

    // The real contract: the output compiles against `Base(int)`.
    let out_source = work.join("out/demo/Probe.java");
    fs::create_dir_all(out_source.parent().expect("out dir"))
        .unwrap_or_else(|error| panic!("cannot create out dir: {error}"));
    fs::write(&out_source, text).unwrap_or_else(|error| panic!("cannot write output: {error}"));
    let recompiled = work.join("recompiled");
    compile_java(&javac, &out_source, &recompiled, Some(&classes));
    assert!(
        recompiled.join("demo/Probe.class").is_file(),
        "the recompiled class exists"
    );
}

/// ADR 0012 §8, ADR 0021 §6: a refused enum constructor still normalises its
/// head. A simple enum has no explicit `super` at all (the `(String, int)`
/// header is dropped); a degraded enum reduces `super(Enum)` to `super()`.
/// Both placeholders must recompile with `javac 8`.
fn refused_enum_ctor_recompiles(complex: bool, work_name: &str) -> String {
    let work = work_dir(work_name);
    let javac = javac();
    let class_file = work.join("classes/demo/EnumStub.class");
    fs::create_dir_all(class_file.parent().expect("classes dir"))
        .unwrap_or_else(|error| panic!("cannot create classes dir: {error}"));
    fs::write(&class_file, enum_class(complex))
        .unwrap_or_else(|error| panic!("cannot write EnumStub.class: {error}"));

    let bytes =
        fs::read(&class_file).unwrap_or_else(|error| panic!("cannot read EnumStub.class: {error}"));
    let output = decompile(&bytes).expect("the class wrapper is valid");
    assert_eq!(output.exit_code(), 4, "the constructor is a placeholder");
    assert!(
        output.diags.iter().any(|diag| {
            diag.code == kurisu::DiagCode::Unrepresentable && diag.message.contains("lambda$new$0")
        }),
        "the dangling reference is the reason: {:?}",
        output.diags
    );
    let Artifact::Source { text, .. } = &output.artifact else {
        panic!("the artifact is source");
    };
    assert!(
        !text.contains("lambda$new$0"),
        "the dropped synthetic is gone:\n{text}"
    );
    assert!(
        text.contains("UnsupportedOperationException(\"kurisu: Unrepresentable\")"),
        "the constructor keeps a placeholder body:\n{text}"
    );

    // The real contract: the normalised head compiles under `javac 8`.
    let out_source = work.join("out/demo/EnumStub.java");
    fs::create_dir_all(out_source.parent().expect("out dir"))
        .unwrap_or_else(|error| panic!("cannot create out dir: {error}"));
    fs::write(&out_source, text).unwrap_or_else(|error| panic!("cannot write output: {error}"));
    let recompiled = work.join("recompiled");
    compile_java(&javac, &out_source, &recompiled, None);
    assert!(
        recompiled.join("demo/EnumStub.class").is_file(),
        "{work_name}: the recompiled enum exists"
    );
    text.clone()
}

#[test]
fn a_refused_simple_enum_constructor_drops_its_head_and_recompiles() {
    let text = refused_enum_ctor_recompiles(false, "simple-enum-stub");
    assert!(
        text.contains("enum EnumStub"),
        "a simple enum keeps `enum` syntax:\n{text}"
    );
    assert!(
        !text.contains("super("),
        "the simple enum's whole head is dropped:\n{text}"
    );
}

#[test]
fn a_refused_degraded_enum_constructor_reduces_its_head_and_recompiles() {
    let text = refused_enum_ctor_recompiles(true, "complex-enum-stub");
    assert!(
        text.contains("final class EnumStub"),
        "a degraded enum is written as the v0.1 `final class`:\n{text}"
    );
    assert!(
        text.contains("super();"),
        "`super(Enum)` becomes `super()`:\n{text}"
    );
    assert!(
        !text.contains("extends java.lang.Enum"),
        "the degraded class no longer extends Enum:\n{text}"
    );
}
