//! ADR 0008 §6 tier 2 (anonymous-class fallback) end to end.
//!
//! javac 8 never emits `FLAG_BRIDGES`, so the input is a hand-assembled class
//! with two `altMetafactory` call sites whose single bridge is return-type
//! incompatible with `instantiatedMethodType`:
//!
//! ```text
//! samMethodType         = (Ljava/lang/Object;)Ljava/lang/Object;
//! instantiatedMethodType= (Ljava/lang/String;)Ljava/lang/String;
//! bridges               = [(Ljava/lang/Object;)Ljava/lang/CharSequence;]
//! ```
//!
//! The JVM accepts the site (`String` is a `CharSequence`, and the bridge has
//! the SAM's arity), but a single lambda target cannot express both erased
//! return types.  Tier 2 must therefore render the call site as an anonymous
//! class, keep exit 0, warn with `SugarDiverged`, and produce source that
//! javac 8 compiles and the JVM runs.
//!
//! The two instance sites exercise capture rewriting inside the anonymous
//! class: one body reads `this.tag` (printed as `AnonBridge.this`), the other
//! calls `super.getClass()` (printed as `AnonBridge.super`).

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use kurisu::{decompile, Artifact, DiagCode};

mod support;

#[test]
fn incompatible_bridges_fall_back_to_an_anonymous_class() {
    let javac = support::javac8();
    let java = support::java8();
    support::verify_jdk8(&javac);

    let work = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/lambda-bridges/anon");
    let _ = fs::remove_dir_all(&work);
    let classes = work.join("classes");
    fs::create_dir_all(&classes)
        .unwrap_or_else(|error| panic!("cannot create classes dir: {error}"));
    let class_file = classes.join("AnonBridge.class");
    fs::write(&class_file, anon_bridge_class())
        .unwrap_or_else(|error| panic!("cannot write class file: {error}"));

    // The handcrafted sites must be real, runnable lambdas before the
    // decompiler is asked about them.
    assert_eq!(
        support::normalize(&support::run_java(&java, &classes, "AnonBridge")),
        "HI\nnull\nAnonBridge\n",
        "the handcrafted class must run with the original altMetafactory sites"
    );

    let bytes = fs::read(&class_file).unwrap_or_else(|error| panic!("cannot read class: {error}"));
    let output = decompile(&bytes).unwrap_or_else(|error| panic!("decompile failed: {error:?}"));
    assert_eq!(
        output.exit_code(),
        0,
        "tier 2 is a warning, not a method-level rejection: {:?}",
        output.diags
    );
    assert_eq!(
        output
            .diags
            .iter()
            .filter(|diag| {
                diag.code == DiagCode::SugarDiverged && diag.message.contains("anonymous-class")
            })
            .count(),
        3,
        "both tier 2 call sites must record a SugarDiverged warning: {:?}",
        output.diags
    );

    let Artifact::Source {
        text, file_name, ..
    } = &output.artifact
    else {
        panic!("expected a source artifact");
    };
    assert!(
        text.contains("new java.util.function.Function() {"),
        "the fallback must be an inline anonymous class:\n{text}"
    );
    assert!(
        text.contains("public Object apply(Object a0) {"),
        "the anonymous method must spell the erased samMethodType:\n{text}"
    );
    assert!(
        text.contains("String p0 = (String) a0;"),
        "the body preamble must cast to the instantiated parameter type:\n{text}"
    );
    assert!(
        text.contains("return AnonBridge.this.tag;"),
        "a captured enclosing instance must print as Outer.this:\n{text}"
    );
    assert!(
        text.contains("return AnonBridge.super.getClass().getName();"),
        "a super call must be qualified with the enclosing class:\n{text}"
    );
    assert!(
        !text.contains("->") && !text.contains("lambda$"),
        "tier 2 must not keep lambda syntax or the synthetic method:\n{text}"
    );

    let decoded = work.join("decoded");
    let recompiled = work.join("recompiled");
    for dir in [&decoded, &recompiled] {
        fs::create_dir_all(dir)
            .unwrap_or_else(|error| panic!("cannot create {}: {error}", dir.display()));
    }
    let source_path = decoded.join(file_name);
    fs::write(&source_path, text)
        .unwrap_or_else(|error| panic!("cannot write generated source: {error}"));
    let compiled = Command::new(&javac)
        .args(["-J-Duser.language=en", "-encoding", "UTF-8", "-d"])
        .arg(&recompiled)
        .arg(&source_path)
        .output()
        .unwrap_or_else(|error| panic!("cannot run javac: {error}"));
    assert!(
        compiled.status.success(),
        "generated source failed javac 8:\n{}\n--- source ---\n{text}",
        String::from_utf8_lossy(&compiled.stderr)
    );

    assert_eq!(
        support::normalize(&support::run_java(&java, &recompiled, "AnonBridge")),
        "HI\nnull\nAnonBridge\n",
        "the anonymous-class fallback must run like the original class"
    );
}

/// Hand-assembled class (javac 8 layout, major 52):
///
/// ```text
/// public class AnonBridge {
///     private String tag;
///     private static synthetic String lambda$main$0(String s) { return s.toUpperCase(); }
///     public static void main(String[] args) {
///         Function f = <altMetafactory, static impl, incompatible bridges>;
///         System.out.println(f.apply("hi"));
///         System.out.println(new AnonBridge().go());
///     }
///     private String go() {
///         Function f = <altMetafactory, instance impl, incompatible bridges>;
///         return (String) f.apply("s");
///     }
///     private String goSuper() {
///         Function f = <altMetafactory, instance impl, incompatible bridges>;
///         return (String) f.apply("s");
///     }
///     private synthetic String lambda$go$0(String s) { return this.tag; }
///     private synthetic String lambda$super$0(String s) { return super.getClass().getName(); }
/// }
/// ```
fn anon_bridge_class() -> Vec<u8> {
    const SAM: &str = "(Ljava/lang/Object;)Ljava/lang/Object;";
    const INSTANTIATED: &str = "(Ljava/lang/String;)Ljava/lang/String;";
    const BRIDGE: &str = "(Ljava/lang/Object;)Ljava/lang/CharSequence;";
    const STATIC_INDY: &str = "()Ljava/util/function/Function;";
    const INSTANCE_INDY: &str = "(LAnonBridge;)Ljava/util/function/Function;";
    const BSM_DESC: &str = "(Ljava/lang/invoke/MethodHandles$Lookup;Ljava/lang/String;Ljava/lang/invoke/MethodType;[Ljava/lang/Object;)Ljava/lang/invoke/CallSite;";

    let mut pool = Pool::default();
    let this_class = pool.class("AnonBridge");
    let object_class = pool.class("java/lang/Object");
    let static_impl = pool.method_ref("AnonBridge", "lambda$main$0", INSTANTIATED);
    let instance_impl = pool.method_ref("AnonBridge", "lambda$go$0", INSTANTIATED);
    let super_impl = pool.method_ref("AnonBridge", "lambda$super$0", INSTANTIATED);
    let static_handle = pool.method_handle(6, static_impl); // REF_invokeStatic
    let instance_handle = pool.method_handle(7, instance_impl); // REF_invokeSpecial
    let super_handle = pool.method_handle(7, super_impl); // REF_invokeSpecial
    let sam_type = pool.method_type(SAM);
    let instantiated_type = pool.method_type(INSTANTIATED);
    let bridge_type = pool.method_type(BRIDGE);
    let flags = pool.integer(4); // FLAG_BRIDGES
    let bridge_count = pool.integer(1);
    let bsm_ref = pool.method_ref(
        "java/lang/invoke/LambdaMetafactory",
        "altMetafactory",
        BSM_DESC,
    );
    let bsm_handle = pool.method_handle(6, bsm_ref);
    let static_site = pool.invoke_dynamic(0, "apply", STATIC_INDY);
    let instance_site = pool.invoke_dynamic(1, "apply", INSTANCE_INDY);
    let super_site = pool.invoke_dynamic(2, "apply", INSTANCE_INDY);
    let system_out = pool.field_ref("java/lang/System", "out", "Ljava/io/PrintStream;");
    let println_object = pool.method_ref("java/io/PrintStream", "println", "(Ljava/lang/Object;)V");
    let println_string = pool.method_ref("java/io/PrintStream", "println", "(Ljava/lang/String;)V");
    let to_upper_case = pool.method_ref("java/lang/String", "toUpperCase", "()Ljava/lang/String;");
    let apply = pool.interface_method_ref("java/util/function/Function", "apply", SAM);
    let tag = pool.field_ref("AnonBridge", "tag", "Ljava/lang/String;");
    let object_init = pool.method_ref("java/lang/Object", "<init>", "()V");
    let this_init = pool.method_ref("AnonBridge", "<init>", "()V");
    let go = pool.method_ref("AnonBridge", "go", "()Ljava/lang/String;");
    let go_super = pool.method_ref("AnonBridge", "goSuper", "()Ljava/lang/String;");
    let object_get_class = pool.method_ref("java/lang/Object", "getClass", "()Ljava/lang/Class;");
    let class_get_name = pool.method_ref("java/lang/Class", "getName", "()Ljava/lang/String;");
    let string_class = pool.class("java/lang/String");
    let hi = pool.string("hi");
    let s = pool.string("s");

    let main_name = pool.utf8("main");
    let main_desc = pool.utf8("([Ljava/lang/String;)V");
    let init_name = pool.utf8("<init>");
    let void_desc = pool.utf8("()V");
    let go_name = pool.utf8("go");
    let go_super_name = pool.utf8("goSuper");
    let string_desc = pool.utf8("Ljava/lang/String;");
    let go_desc = pool.utf8("()Ljava/lang/String;");
    let lambda_desc = pool.utf8(INSTANTIATED);
    let lambda_main = pool.utf8("lambda$main$0");
    let lambda_go = pool.utf8("lambda$go$0");
    let lambda_super = pool.utf8("lambda$super$0");
    let code_name = pool.utf8("Code");
    let bootstrap_name = pool.utf8("BootstrapMethods");

    // main: static lambda, print HI, then print new AnonBridge().go().
    let mut main_code = Vec::new();
    push_indy(&mut main_code, static_site);
    main_code.push(0x4c); // astore_1
    main_code.push(0xb2);
    main_code.extend_from_slice(&system_out.to_be_bytes()); // getstatic System.out
    main_code.push(0x2b); // aload_1
    main_code.push(0x12);
    main_code.push(hi as u8); // ldc "hi"
    push_invoke_interface(&mut main_code, apply);
    main_code.push(0xb6);
    main_code.extend_from_slice(&println_object.to_be_bytes());
    main_code.push(0xb2);
    main_code.extend_from_slice(&system_out.to_be_bytes()); // getstatic System.out
    main_code.push(0xbb);
    main_code.extend_from_slice(&this_class.to_be_bytes()); // new AnonBridge
    main_code.push(0x59); // dup
    main_code.push(0xb7);
    main_code.extend_from_slice(&this_init.to_be_bytes());
    main_code.push(0xb6);
    main_code.extend_from_slice(&go.to_be_bytes());
    main_code.push(0xb6);
    main_code.extend_from_slice(&println_string.to_be_bytes());
    main_code.push(0xb2);
    main_code.extend_from_slice(&system_out.to_be_bytes()); // getstatic System.out
    main_code.push(0xbb);
    main_code.extend_from_slice(&this_class.to_be_bytes()); // new AnonBridge
    main_code.push(0x59); // dup
    main_code.push(0xb7);
    main_code.extend_from_slice(&this_init.to_be_bytes());
    main_code.push(0xb6);
    main_code.extend_from_slice(&go_super.to_be_bytes());
    main_code.push(0xb6);
    main_code.extend_from_slice(&println_string.to_be_bytes());
    main_code.push(0xb1); // return

    // <init>: aload_0; invokespecial Object.<init>; return
    let mut init_code = Vec::new();
    init_code.push(0x2a);
    init_code.push(0xb7);
    init_code.extend_from_slice(&object_init.to_be_bytes());
    init_code.push(0xb1);

    // go: aload_0; invokedynamic (captures the receiver); astore_1;
    //     aload_1; ldc "s"; invokeinterface; checkcast String; areturn
    let mut go_code = Vec::new();
    go_code.push(0x2a);
    push_indy(&mut go_code, instance_site);
    go_code.push(0x4c); // astore_1
    go_code.push(0x2b); // aload_1
    go_code.push(0x12);
    go_code.push(s as u8); // ldc "s"
    push_invoke_interface(&mut go_code, apply);
    go_code.push(0xc0);
    go_code.extend_from_slice(&string_class.to_be_bytes()); // checkcast String
    go_code.push(0xb0); // areturn

    // goSuper: aload_0; invokedynamic (captures the receiver); astore_1;
    //          aload_1; ldc "s"; invokeinterface; checkcast String; areturn
    let mut go_super_code = Vec::new();
    go_super_code.push(0x2a);
    push_indy(&mut go_super_code, super_site);
    go_super_code.push(0x4c); // astore_1
    go_super_code.push(0x2b); // aload_1
    go_super_code.push(0x12);
    go_super_code.push(s as u8); // ldc "s"
    push_invoke_interface(&mut go_super_code, apply);
    go_super_code.push(0xc0);
    go_super_code.extend_from_slice(&string_class.to_be_bytes()); // checkcast String
    go_super_code.push(0xb0); // areturn

    // lambda$main$0: aload_0; invokevirtual String.toUpperCase; areturn
    let mut static_body = Vec::new();
    static_body.push(0x2a);
    static_body.push(0xb6);
    static_body.extend_from_slice(&to_upper_case.to_be_bytes());
    static_body.push(0xb0);

    // lambda$go$0: aload_0; getfield AnonBridge.tag; areturn
    let mut instance_body = Vec::new();
    instance_body.push(0x2a);
    instance_body.push(0xb4);
    instance_body.extend_from_slice(&tag.to_be_bytes());
    instance_body.push(0xb0);

    // lambda$super$0: aload_0; invokespecial Object.getClass;
    //                  invokevirtual Class.getName; areturn
    let mut super_body = Vec::new();
    super_body.push(0x2a);
    super_body.push(0xb7);
    super_body.extend_from_slice(&object_get_class.to_be_bytes());
    super_body.push(0xb6);
    super_body.extend_from_slice(&class_get_name.to_be_bytes());
    super_body.push(0xb0);

    // One BootstrapMethods entry per call site; both share the same argument
    // protocol and differ only in the impl MethodHandle.
    let mut bootstrap_body = Vec::new();
    bootstrap_body.extend_from_slice(&3u16.to_be_bytes());
    for handle in [static_handle, instance_handle, super_handle] {
        bootstrap_body.extend_from_slice(&bsm_handle.to_be_bytes());
        bootstrap_body.extend_from_slice(&6u16.to_be_bytes());
        for argument in [
            sam_type,
            handle,
            instantiated_type,
            flags,
            bridge_count,
            bridge_type,
        ] {
            bootstrap_body.extend_from_slice(&argument.to_be_bytes());
        }
    }
    let mut bootstrap_attribute = Vec::new();
    bootstrap_attribute.extend_from_slice(&bootstrap_name.to_be_bytes());
    bootstrap_attribute.extend_from_slice(&(bootstrap_body.len() as u32).to_be_bytes());
    bootstrap_attribute.extend_from_slice(&bootstrap_body);

    let mut field = Vec::new();
    field.extend_from_slice(&0x0002u16.to_be_bytes()); // private
    field.extend_from_slice(&pool.utf8("tag").to_be_bytes());
    field.extend_from_slice(&string_desc.to_be_bytes());
    field.extend_from_slice(&0u16.to_be_bytes()); // no attributes

    let mut out = Vec::new();
    out.extend_from_slice(&[0xca, 0xfe, 0xba, 0xbe]);
    out.extend_from_slice(&0u16.to_be_bytes()); // minor
    out.extend_from_slice(&52u16.to_be_bytes()); // major
    out.extend_from_slice(&((pool.entries.len() + 1) as u16).to_be_bytes());
    for entry in &pool.entries {
        out.extend_from_slice(entry);
    }
    out.extend_from_slice(&0x0021u16.to_be_bytes()); // public super
    out.extend_from_slice(&this_class.to_be_bytes());
    out.extend_from_slice(&object_class.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes()); // interfaces
    out.extend_from_slice(&1u16.to_be_bytes()); // fields
    out.extend_from_slice(&field);
    out.extend_from_slice(&7u16.to_be_bytes()); // methods
    push_method(
        &mut out, 0x0009, main_name, main_desc, code_name, 3, 2, &main_code,
    );
    push_method(
        &mut out, 0x0001, init_name, void_desc, code_name, 1, 1, &init_code,
    );
    push_method(
        &mut out, 0x0002, go_name, go_desc, code_name, 2, 2, &go_code,
    );
    push_method(
        &mut out,
        0x0002,
        go_super_name,
        go_desc,
        code_name,
        2,
        2,
        &go_super_code,
    );
    push_method(
        &mut out,
        0x100a, // private static synthetic
        lambda_main,
        lambda_desc,
        code_name,
        1,
        1,
        &static_body,
    );
    push_method(
        &mut out,
        0x1002, // private synthetic
        lambda_go,
        lambda_desc,
        code_name,
        1,
        2,
        &instance_body,
    );
    push_method(
        &mut out,
        0x1002, // private synthetic
        lambda_super,
        lambda_desc,
        code_name,
        1,
        2,
        &super_body,
    );
    out.extend_from_slice(&1u16.to_be_bytes()); // one class attribute
    out.extend_from_slice(&bootstrap_attribute);
    out
}

fn push_indy(code: &mut Vec<u8>, index: u16) {
    code.push(0xba); // invokedynamic
    code.extend_from_slice(&index.to_be_bytes());
    code.extend_from_slice(&[0x00, 0x00]);
}

fn push_invoke_interface(code: &mut Vec<u8>, index: u16) {
    code.push(0xb9); // invokeinterface
    code.extend_from_slice(&index.to_be_bytes());
    code.extend_from_slice(&[0x02, 0x00]); // receiver + one argument
}

/// `(constant-pool tag, first key, second key, third key)`.
type PoolKey = (u8, &'static str, &'static str, &'static str);

#[derive(Default)]
struct Pool {
    entries: Vec<Vec<u8>>,
    index: Vec<(PoolKey, u16)>,
}

impl Pool {
    fn intern(&mut self, key: PoolKey, entry: Vec<u8>) -> u16 {
        if let Some((_, index)) = self.index.iter().find(|(existing, _)| *existing == key) {
            return *index;
        }
        self.entries.push(entry);
        let index = self.entries.len() as u16;
        self.index.push((key, index));
        index
    }

    fn utf8(&mut self, text: &'static str) -> u16 {
        let key = (1, text, "", "");
        let bytes = text.as_bytes();
        let mut entry = vec![1u8];
        entry.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
        entry.extend_from_slice(bytes);
        self.intern(key, entry)
    }

    fn class(&mut self, name: &'static str) -> u16 {
        let key = (7, name, "", "");
        let name_index = self.utf8(name);
        let mut entry = vec![7u8];
        entry.extend_from_slice(&name_index.to_be_bytes());
        self.intern(key, entry)
    }

    fn string(&mut self, text: &'static str) -> u16 {
        let key = (8, text, "", "");
        let text_index = self.utf8(text);
        let mut entry = vec![8u8];
        entry.extend_from_slice(&text_index.to_be_bytes());
        self.intern(key, entry)
    }

    fn name_and_type(&mut self, name: &'static str, desc: &'static str) -> u16 {
        let key = (12, name, desc, "");
        let name_index = self.utf8(name);
        let desc_index = self.utf8(desc);
        let mut entry = vec![12u8];
        entry.extend_from_slice(&name_index.to_be_bytes());
        entry.extend_from_slice(&desc_index.to_be_bytes());
        self.intern(key, entry)
    }

    fn method_ref(&mut self, owner: &'static str, name: &'static str, desc: &'static str) -> u16 {
        let key = (10, owner, name, desc);
        let class_index = self.class(owner);
        let nat_index = self.name_and_type(name, desc);
        let mut entry = vec![10u8];
        entry.extend_from_slice(&class_index.to_be_bytes());
        entry.extend_from_slice(&nat_index.to_be_bytes());
        self.intern(key, entry)
    }

    fn interface_method_ref(
        &mut self,
        owner: &'static str,
        name: &'static str,
        desc: &'static str,
    ) -> u16 {
        let key = (11, owner, name, desc);
        let class_index = self.class(owner);
        let nat_index = self.name_and_type(name, desc);
        let mut entry = vec![11u8];
        entry.extend_from_slice(&class_index.to_be_bytes());
        entry.extend_from_slice(&nat_index.to_be_bytes());
        self.intern(key, entry)
    }

    fn field_ref(&mut self, owner: &'static str, name: &'static str, desc: &'static str) -> u16 {
        let key = (9, owner, name, desc);
        let class_index = self.class(owner);
        let nat_index = self.name_and_type(name, desc);
        let mut entry = vec![9u8];
        entry.extend_from_slice(&class_index.to_be_bytes());
        entry.extend_from_slice(&nat_index.to_be_bytes());
        self.intern(key, entry)
    }

    fn method_handle(&mut self, kind: u8, reference: u16) -> u16 {
        self.entries
            .push(vec![15, kind, (reference >> 8) as u8, reference as u8]);
        self.entries.len() as u16
    }

    fn method_type(&mut self, desc: &'static str) -> u16 {
        let desc_index = self.utf8(desc);
        self.entries
            .push(vec![16, (desc_index >> 8) as u8, desc_index as u8]);
        self.entries.len() as u16
    }

    fn integer(&mut self, value: i32) -> u16 {
        let bytes = value.to_be_bytes();
        self.entries
            .push(vec![3, bytes[0], bytes[1], bytes[2], bytes[3]]);
        self.entries.len() as u16
    }

    fn invoke_dynamic(&mut self, bootstrap: u16, name: &'static str, desc: &'static str) -> u16 {
        let nat_index = self.name_and_type(name, desc);
        self.entries.push(vec![
            18,
            (bootstrap >> 8) as u8,
            bootstrap as u8,
            (nat_index >> 8) as u8,
            nat_index as u8,
        ]);
        self.entries.len() as u16
    }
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
