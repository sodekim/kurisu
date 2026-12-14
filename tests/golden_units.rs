//! T1 unit golden: one input unit, one golden directory, three container forms
//! (ADR 0024, spec §9.3).
//!
//! `tests/golden/units/<Unit>/out/` is the literal output tree; `body/` holds
//! the per-class `--dump=body` sections of the classes that actually produced
//! one. The container form — directory, canonical jar, reversed jar — must not
//! change a byte of either. A second library run compares the ordered write
//! list, the tree bytes and the dump text; the CLI run proves the process
//! boundary writes the same tree with an empty stdout and no `error[` line.
//!
//! There is no `--bless`: golden changes are reviewed by hand.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use kurisu::{decompile_unit, Artifact, BatchOutput, DumpKind, DumpRequest, Options, UnitVerdict};

mod support;
use support::units;

/// The units T1 locks. `tests/golden/units/` must hold exactly these
/// directories: an unregistered golden is an orphan, an unregistered fixture is
/// a hole in the lock (ADR 0024 §7).
const UNITS: &[&str] = &[
    // M1b: local/anonymous classes inline into their host or fall back.
    "FoldLocal",
    "FoldStatic",
    "FoldAnon",
    "FoldMember",
    "InsertionLca",
    "InsertionSlots",
    "AnonMemberBase",
    "AnonLocalBase",
    "LambdaPromote",
    "LocalInLambda",
    "CaptureUnused",
    // M1b B7: a `for` header call site that used to be invisible (the
    // anonymous class fell back standalone instead of inlining).
    "AnonHeader",
    "JarTree",
    // M1c: cross-classfile synthetic members (ADR 0022).
    "AccessorInline",
    "AccessorKept",
    "EnumSwitchCross",
    "EnumSwitchKept",
    "AccessorCtor",
    // M2: enum constant body promotion (ADR 0021).
    "EnumBody",
    "EnumBodyArgs",
    "EnumBodyAbstract",
    "EnumBodyEmpty",
    "EnumBodyMembers",
    "EnumBodyNested",
    "EnumBodyAccess",
    "EnumBodyStatic",
    "EnumBodyNestedEnum",
    "EnumBodyStaticOwner",
    // M3: merge-point evidence and the type hierarchy (ADR 0023).
    "TypesMerge",
    // `lcmp`/`fcmp*`/`dcmp*` folded back into source comparisons (ADR 0028).
    "CompareWide",
    // M2: static initializer drop and the interface prefix fold (ADR 0029).
    "StaticInitDropped",
    // M2: nested external instances - anonymous classes over a member base and
    // two-level `this$k` folding (ADR 0034).
    "AnonInnerBase",
    "OuterLevels",
    // M4, family F: `@Override` existence query and printing (ADR 0030 §5).
    "OverrideShape",
    // M3, family D: one `$` spelling rule for signatures, class literals, the
    // `NameTable` fallback and the declaration/file name (ADR 0033).
    "DollarNames",
    // M3, family E: standalone self-containment and inline reachability (ADR 0035).
    "SelfContainedLocal",
    "SelfContainedInlinedAnon",
    "SelfContainedStaticInit",
];

fn repository_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn golden_root() -> PathBuf {
    repository_root().join("tests/golden/units")
}

fn golden_dir(unit: &str) -> PathBuf {
    golden_root().join(unit)
}

fn work_dir(unit: &str) -> PathBuf {
    repository_root().join("target/golden-units").join(unit)
}

fn body_request() -> Options {
    Options {
        dump: Some(DumpRequest {
            kind: DumpKind::Body,
            after: None,
        }),
        ..Options::default()
    }
}

fn run_batch(fixture: &units::Unit, variant: units::Variant, out: &Path) -> BatchOutput {
    let options = Options {
        out: Some(out.to_path_buf()),
        classpath: fixture.classpath.clone(),
        ..body_request()
    };
    let batch = decompile_unit(fixture.input(variant), &options).unwrap_or_else(|error| {
        panic!(
            "{} ({}): decompile_unit failed: {}",
            fixture.name,
            variant.as_str(),
            error.render_line(&fixture.name)
        )
    });
    assert_eq!(
        batch.exit_code(),
        0,
        "{} ({}): T1 only accepts units that finish cleanly\n{}",
        fixture.name,
        variant.as_str(),
        batch.summary
    );
    assert_eq!(
        batch.summary.failed, 0,
        "{}: {}",
        fixture.name, batch.summary
    );
    for candidate in &batch.candidates {
        assert!(
            candidate.verdict != UnitVerdict::Failed,
            "{} ({}): {} failed",
            fixture.name,
            variant.as_str(),
            candidate.class
        );
    }
    batch
}

/// Every class's full dump text, keyed by internal name. Two runs must agree,
/// including classes with no body section (their text is the empty shell).
fn dump_texts(batch: &BatchOutput) -> BTreeMap<String, String> {
    batch
        .candidates
        .iter()
        .map(|candidate| {
            let text = match candidate.dump.as_ref() {
                Some(Artifact::Dump { text, .. }) => text.clone(),
                Some(Artifact::Source { .. }) => {
                    panic!(
                        "{}: a batch dump is never a source artifact",
                        candidate.class
                    )
                }
                None => panic!("{}: every written candidate needs a dump", candidate.class),
            };
            (candidate.class.clone(), text)
        })
        .collect()
}

/// The `body/<internal-name>/<index>_<method>.ir` files a batch produced.
///
/// Only candidates that actually emitted at least one body section get a
/// directory; a marker interface produces nothing and leaves no trace
/// (ADR 0024 §3).
fn body_files(batch: &BatchOutput) -> BTreeMap<String, Vec<u8>> {
    let mut files = BTreeMap::new();
    for candidate in &batch.candidates {
        let sections = units::body_sections(candidate);
        for section in sections {
            let path = format!(
                "{}/{}_{}.ir",
                candidate.class, section.index, section.method
            );
            assert!(
                files
                    .insert(path.clone(), section.text.into_bytes())
                    .is_none(),
                "{}: duplicate body golden {path}",
                candidate.class
            );
        }
    }
    files
}

/// Compare one produced tree with its golden: exact recursive file set, exact
/// bytes, and the source encoding contract for every `.java` file.
fn assert_output_tree(what: &str, actual: &Path, golden: &Path) {
    assert!(
        golden.is_dir(),
        "{what}: missing golden tree {}",
        golden.display()
    );
    units::assert_same_tree(actual, golden, what);
    for relative in units::relative_files(actual) {
        assert!(
            relative.ends_with(".java"),
            "{what}: the output tree holds only .java files, not {relative}"
        );
        let bytes = std::fs::read(actual.join(&relative))
            .unwrap_or_else(|error| panic!("{what}: cannot read {relative}: {error}"));
        units::assert_source_encoding(&format!("{what}: {relative}"), &bytes);
    }
}

/// Compare one batch's body sections with the golden `body/` tree.
fn assert_body_tree(what: &str, actual: BTreeMap<String, Vec<u8>>, golden: &Path) {
    if actual.is_empty() {
        assert!(
            !golden.exists(),
            "{what}: no class produced a body section, so {} must not exist",
            golden.display()
        );
        return;
    }
    assert!(
        golden.is_dir(),
        "{what}: missing golden body tree {}",
        golden.display()
    );
    let expected = units::read_tree(golden);
    let actual_paths: Vec<&String> = actual.keys().collect();
    let expected_paths: Vec<&String> = expected.keys().collect();
    assert_eq!(
        actual_paths,
        expected_paths,
        "{what}: body section sets differ from {}",
        golden.display()
    );
    for (relative, expected_bytes) in &expected {
        assert_eq!(
            &actual[relative], expected_bytes,
            "{what}: body golden {relative}"
        );
        assert!(
            expected_bytes.ends_with(b"\n") && !expected_bytes.ends_with(b"\n\n"),
            "{what}: {relative} must end with exactly one LF"
        );
    }
}

/// `writes` is the ordered write plan result: it must name exactly the files on
/// disk, each once.
fn assert_writes_match_tree(what: &str, batch: &BatchOutput, out: &Path) {
    let mut writes = batch.writes.clone();
    writes.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
    let mut unique = writes.clone();
    unique.dedup();
    assert_eq!(writes, unique, "{what}: writes holds a duplicate path");
    assert_eq!(
        writes,
        units::relative_files(out),
        "{what}: the write list and the tree on disk hold different files"
    );
}

/// The write plan orders output roots by internal name, so a standalone
/// fallback root — whose binary name carries the host name as a prefix — always
/// comes after its host (ADR 0024 §5). This reads the ordered list the batch
/// exposes; it does not introduce a second sort key.
fn assert_host_before_standalone(what: &str, writes: &[String]) {
    for (index, later) in writes.iter().enumerate() {
        let Some(stem) = later.strip_suffix(".java") else {
            continue;
        };
        let simple = stem.rsplit('/').next().unwrap_or(stem);
        let Some(dollar) = simple.find('$') else {
            continue;
        };
        let host = format!(
            "{}{}.java",
            &stem[..stem.len() - simple.len()],
            &simple[..dollar]
        );
        if let Some(host_index) = writes.iter().position(|write| write == &host) {
            assert!(
                host_index < index,
                "{what}: {host} must be written before its standalone fallback {later}"
            );
        }
    }
}

fn cli_args<'a>(
    input: &'a std::ffi::OsStr,
    classpath: &'a [PathBuf],
    out: &'a std::ffi::OsStr,
) -> Vec<&'a std::ffi::OsStr> {
    let mut args: Vec<&std::ffi::OsStr> = vec![input];
    for entry in classpath {
        args.push(std::ffi::OsStr::new("-cp"));
        args.push(entry.as_os_str());
    }
    args.push(std::ffi::OsStr::new("-o"));
    args.push(out);
    args
}

fn check_unit(name: &str) {
    let work = work_dir(name);
    let fixture = units::materialize(name, &work);
    let golden = golden_dir(name);
    let golden_out = golden.join("out");
    let golden_body = golden.join("body");
    assert!(
        golden_out.is_dir(),
        "{name}: missing golden output tree {}",
        golden_out.display()
    );

    let mut reference_out: Option<PathBuf> = None;
    let mut reference_body: Option<BTreeMap<String, Vec<u8>>> = None;
    let mut reference_batch: Option<(units::Variant, BatchOutput, PathBuf)> = None;

    for (variant, _) in fixture.inputs() {
        let label = format!("{name} ({})", variant.as_str());
        let out = work.join("runs").join(variant.as_str()).join("out");
        let batch = run_batch(&fixture, variant, &out);

        assert_writes_match_tree(&label, &batch, &out);
        assert_host_before_standalone(&label, &batch.writes);
        assert_output_tree(&label, &out, &golden_out);
        let bodies = body_files(&batch);
        assert_body_tree(&label, bodies.clone(), &golden_body);

        // The three forms share one golden, so comparing each against it proves
        // that they are byte-identical to each other.
        if let Some(reference) = &reference_out {
            units::assert_same_tree(&out, reference, &format!("{label}: cross-form tree"));
        } else {
            reference_out = Some(out.clone());
        }
        // The ordered write list is part of the contract, not just the set:
        // entry order in the container must not reach the plan (spec §9.3).
        if let Some((_, reference, _)) = &reference_batch {
            assert_eq!(
                batch.writes, reference.writes,
                "{label}: the three container forms must share one ordered write list"
            );
        }
        if let Some(reference) = &reference_body {
            assert_eq!(&bodies, reference, "{label}: cross-form body sections");
        } else {
            reference_body = Some(bodies);
        }
        if reference_batch.is_none() {
            reference_batch = Some((variant, batch, out.clone()));
        }
    }

    let (first_variant, first, first_out) =
        reference_batch.expect("the fixture declares at least one variant");

    // Double run: a fresh output root, the same ordered write list, the same
    // bytes, the same dump text (ADR 0024 §5).
    let again_out = work.join("runs").join("again").join("out");
    let again = run_batch(&fixture, first_variant, &again_out);
    assert_eq!(
        first.writes, again.writes,
        "{name}: the ordered write list must be identical across runs"
    );
    units::assert_same_tree(&again_out, &first_out, &format!("{name}: second run tree"));
    assert_host_before_standalone(name, &again.writes);
    assert_eq!(
        dump_texts(&first),
        dump_texts(&again),
        "{name}: dump text must be identical across runs"
    );

    // The process boundary writes the same tree, says nothing on stdout and
    // never reports a class-level error on stderr.
    let cli_out = work.join("runs").join("cli").join("out");
    let input = fixture.input(units::Variant::Dir);
    let output = units::run_cli(&cli_args(
        input.as_os_str(),
        &fixture.classpath,
        cli_out.as_os_str(),
    ));
    assert_eq!(
        output.status.code(),
        Some(0),
        "{name}: CLI exit\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stdout.is_empty(),
        "{name}: directory input never writes stdout"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr.contains("error["),
        "{name}: T1 units are exit-0 positives, so stderr has no error line:\n{stderr}"
    );
    units::assert_same_tree(&cli_out, &first_out, &format!("{name}: CLI tree"));
}

#[test]
fn the_golden_directories_match_the_registry() {
    let mut expected: Vec<String> = UNITS.iter().map(|unit| (*unit).to_string()).collect();
    expected.sort();
    expected.dedup();
    assert_eq!(expected.len(), UNITS.len(), "the registry repeats a unit");

    let mut actual: Vec<String> = std::fs::read_dir(golden_root())
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", golden_root().display()))
        .map(|entry| {
            let entry = entry.unwrap_or_else(|error| panic!("entry: {error}"));
            assert!(
                entry.file_type().is_ok_and(|kind| kind.is_dir()),
                "{}: the golden root holds only unit directories",
                entry.path().display()
            );
            entry.file_name().to_string_lossy().into_owned()
        })
        .collect();
    actual.sort();
    assert_eq!(
        actual, expected,
        "every golden directory must be registered and every registered unit must have one"
    );
}

#[test]
fn every_unit_matches_its_golden_in_three_forms() {
    for unit in UNITS {
        check_unit(unit);
    }
}
