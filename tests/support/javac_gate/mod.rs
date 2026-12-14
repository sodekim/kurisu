//! The whole-tree `javac 8` gate: invocation, timeout and the incident channel
//! (spec §9.4, ADR 0032 §3–§4).
//!
//! The gate runs **once** per corpus unit, in T2's parent process, over `out1`
//! (the tree the child already wrote and `file_hashes` already paired). It is
//! a counting dimension of T2, not a new layer (ADR 0032 §1).
//!
//! Three properties are the whole point of this module:
//!
//! 1. **One call, never two.** `file_hashes(out1) == file_hashes(out2)` is
//!    already an equality gate; compiling the same bytes twice says nothing
//!    new (ADR 0032 §3).
//! 2. **`0`/`1` are readings, `2`/`3`/`4` are harness incidents.** A missing
//!    `-d`, an argfile naming a source that is not there, a probe that does not
//!    start, a timeout, a truncated protocol: every one of those is a hard
//!    failure that prints the complete command line, and none of them ever
//!    becomes a number in `corpus/baseline.toml` (ADR 0032 §4).
//! 3. **An empty tree never launches `javac`.** An empty argfile is `exit 2`,
//!    which is indistinguishable from a harness fault, so `sources = 0` is
//!    answered without a process: `errors = 0`, four zero buckets,
//!    `stage = complete`, no sidecar (ADR 0032 §9).
//!
//! Windows notes (ADR 0032 §3, risk R13): the probe runs with `cwd = out1` and
//! a **relative, `/`-separated** source list; the io properties go on the JVM
//! command line, never into the list; `-d` is pre-created because JDK 8 reports
//! a missing one as `exit 2`; and the probe's streams go to files because a
//! 13k-file tree prints more than a pipe buffer holds.

pub mod buckets;

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use super::{java8, javac8, verify_jdk8};

/// `-Xmaxerrs 0` is the only spelling of "no cap" (ADR 0032 §3).
pub const MAXERRORS: u64 = 0;
/// Hard timeout for the gate's `javac` (ADR 0032 §3): 600s, eight times the
/// cold 13k-file run; overridable for slow machines only.
const DEFAULT_TIMEOUT_SECS: u64 = 600;
/// Locale and encodings are part of the measurement, not of the semantics.
const JVM_PROPERTIES: [&str; 4] = [
    "-Duser.language=en",
    "-Dfile.encoding=UTF-8",
    "-Dstdout.encoding=UTF-8",
    "-Dstderr.encoding=UTF-8",
];

/// The four error families (ADR 0032 §5). Declared in blocking order: a file
/// takes the family of its earliest blocking diagnostic, so `min()` is the
/// priority rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Bucket {
    Syntax,
    Symbol,
    Semantic,
    Other,
}

impl Bucket {
    pub const ALL: [Bucket; 4] = [
        Bucket::Syntax,
        Bucket::Symbol,
        Bucket::Semantic,
        Bucket::Other,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Bucket::Syntax => "syntax",
            Bucket::Symbol => "symbol",
            Bucket::Semantic => "semantic",
            Bucket::Other => "other",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub errors: u64,
    pub files: u64,
}

/// The four buckets: `errors` counts distinct error positions, `files` counts
/// source files, each file in exactly one bucket (ADR 0032 §5).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Buckets {
    pub syntax: Counts,
    pub symbol: Counts,
    pub semantic: Counts,
    pub other: Counts,
}

impl Buckets {
    pub fn get(&self, bucket: Bucket) -> Counts {
        match bucket {
            Bucket::Syntax => self.syntax,
            Bucket::Symbol => self.symbol,
            Bucket::Semantic => self.semantic,
            Bucket::Other => self.other,
        }
    }

    pub fn errors(&self) -> u64 {
        Bucket::ALL
            .iter()
            .map(|bucket| self.get(*bucket).errors)
            .sum()
    }

    pub fn files(&self) -> u64 {
        Bucket::ALL
            .iter()
            .map(|bucket| self.get(*bucket).files)
            .sum()
    }

    fn slot(&mut self, bucket: Bucket) -> &mut Counts {
        match bucket {
            Bucket::Syntax => &mut self.syntax,
            Bucket::Symbol => &mut self.symbol,
            Bucket::Semantic => &mut self.semantic,
            Bucket::Other => &mut self.other,
        }
    }

    fn count_errors(&mut self, bucket: Bucket, count: u64) {
        self.slot(bucket).errors += count;
    }

    fn count_file(&mut self, bucket: Bucket) {
        self.slot(bucket).files += 1;
    }
}

/// The regime (ADR 0032 §6). A report item, never an equality: `parse -> attr`
/// is a good thing, but it explains why `errors` grew.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Parse,
    Enter,
    Attr,
    Flow,
    Other,
    Complete,
    /// Only reachable on a harness incident, which never reaches a baseline.
    Incident,
}

impl Stage {
    pub fn as_str(self) -> &'static str {
        match self {
            Stage::Parse => "parse",
            Stage::Enter => "enter",
            Stage::Attr => "attr",
            Stage::Flow => "flow",
            Stage::Other => "other",
            Stage::Complete => "complete",
            Stage::Incident => "incident",
        }
    }
}

/// One diagnostic as the probe reported it. `file` is `/`-separated and
/// relative to the tree root; `-` means javac attached no source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub file: String,
    pub line: i64,
    pub column: i64,
    pub kind: String,
    pub code: String,
    pub message: String,
}

impl Diagnostic {
    pub fn is_error(&self) -> bool {
        self.kind == "ERROR"
    }

    pub fn has_source(&self) -> bool {
        self.file != "-" && !self.file.is_empty()
    }
}

/// `0`/`1` are readings; `2`/`3`/`4` are harness incidents (ADR 0032 §4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Clean,
    Errors,
    Incident { code: u8, detail: String },
}

/// The compile face of one unit (ADR 0032 §7). The caller turns this into the
/// `[<unit>.compile]` table; the seven identities are asserted by the caller
/// too, because `sources == [unit].files` needs the corpus manifest.
#[derive(Clone, Debug)]
pub struct Report {
    pub jdk: String,
    pub sources: u64,
    pub maxerrors: u64,
    pub errors: u64,
    pub error_files: u64,
    pub buckets: Buckets,
    pub stage: Stage,
    /// `<path>:<line>: <message>` of the first error by `(path, line, column)`.
    pub first: String,
    pub ms: u64,
    /// javac's result: `0` accepted the tree, `1` reported errors.
    pub exit: u8,
    /// `compiler.err.*` -> count, errors only.
    pub codes: BTreeMap<String, u64>,
    pub diagnostics: Vec<Diagnostic>,
    /// The complete command line, always populated for a non-empty tree.
    pub command: String,
    pub outcome: Outcome,
}

impl Report {
    /// `Some` for a harness incident: the detail plus the complete command
    /// line, ready to be printed by the caller's hard failure (ADR 0032 §4).
    pub fn incident_message(&self) -> Option<String> {
        match &self.outcome {
            Outcome::Incident { code, detail } => Some(format!(
                "javac gate harness incident (exit {code}): {detail}\n  command: {}",
                self.command
            )),
            _ => None,
        }
    }

    /// The gate's only failure mode. T2 calls this before it touches the
    /// baseline, so an incident can never be signed (ADR 0032 §4).
    pub fn require_ok(&self) -> &Report {
        if let Some(message) = self.incident_message() {
            panic!("{message}");
        }
        self
    }
}

/// One gate run over one output tree.
pub struct Spec {
    /// The tree root: the probe's `cwd` and the base of the source list.
    pub out: PathBuf,
    /// The fresh `-d`; the gate creates it, because a missing one is `exit 2`.
    pub dest: PathBuf,
    /// An empty `-sourcepath`; the gate creates it.
    pub sourcepath: PathBuf,
    /// The unit's `compile_cp` jars, already resolved and ordered.
    pub dep_jars: Vec<PathBuf>,
    /// Where to write the relative, `/`-separated source list.
    pub sources_list: PathBuf,
    pub timeout: Duration,
    /// The token sidecar; `None` disables it. Never gated, never in git.
    pub sidecar: Option<PathBuf>,
}

/// The JDK 8 tools and the compiled probe: built once per parent process.
pub struct Toolchain {
    java: PathBuf,
    version: String,
    probe_classes: PathBuf,
}

impl Toolchain {
    /// Verify the hard JDK 8 axis and compile the probe into `work`.
    ///
    /// The probe is a `.java` source compiled at run time (ADR 0032 §3): its
    /// `.class` files land under `target/` and never in git.
    pub fn prepare(work: &Path) -> Toolchain {
        let javac = javac8();
        verify_jdk8(&javac);
        let java = java8();
        let version = javac_version(&javac);
        assert!(
            version.starts_with("1.8."),
            "the compile gate only runs on the JDK 8 hard axis (ADR 0032 §10), but {} reports {version}",
            javac.display()
        );
        let probe_classes = work.join("probe-classes");
        let _ = fs::remove_dir_all(&probe_classes);
        fs::create_dir_all(&probe_classes)
            .unwrap_or_else(|error| panic!("cannot create {}: {error}", probe_classes.display()));
        let source = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/support/javac_gate/probe/GateProbe.java");
        let output = Command::new(&javac)
            .args(["-encoding", "UTF-8", "-source", "8", "-target", "8", "-d"])
            .arg(&probe_classes)
            .arg(&source)
            .stdin(Stdio::null())
            .output()
            .unwrap_or_else(|error| panic!("cannot run {}: {error}", javac.display()));
        assert!(
            output.status.success(),
            "cannot compile the gate probe {}:\n{}",
            source.display(),
            String::from_utf8_lossy(&output.stderr)
        );
        Toolchain {
            java,
            version,
            probe_classes,
        }
    }

    /// The `javac -version` token this gate was calibrated on.
    pub fn version(&self) -> &str {
        &self.version
    }

    pub fn probe_classes(&self) -> &Path {
        &self.probe_classes
    }
}

/// The timeout of one gate run (ADR 0032 §3).
pub fn timeout() -> Duration {
    match env::var("KURISU_T2_COMPILE_TIMEOUT_SECS") {
        Ok(text) => {
            let secs: u64 = text.trim().parse().unwrap_or_else(|_| {
                panic!("KURISU_T2_COMPILE_TIMEOUT_SECS={text} is not a number")
            });
            assert!(secs > 0, "KURISU_T2_COMPILE_TIMEOUT_SECS must be positive");
            Duration::from_secs(secs)
        }
        Err(_) => Duration::from_secs(DEFAULT_TIMEOUT_SECS),
    }
}

/// Run the gate over `spec.out`.
pub fn compile_tree(tools: &Toolchain, spec: &Spec) -> Report {
    for dir in [&spec.dest, &spec.sourcepath] {
        let _ = fs::remove_dir_all(dir);
        fs::create_dir_all(dir)
            .unwrap_or_else(|error| panic!("cannot create {}: {error}", dir.display()));
    }
    if let Some(sidecar) = &spec.sidecar {
        // Rewritten every run: a stale sidecar must never outlive its reading.
        let _ = fs::remove_file(sidecar);
    }

    let sources = java_files(&spec.out);
    let options = javac_options(spec);
    let command = command_line(
        tools,
        &spec.out,
        &tools.probe_classes,
        &spec.sources_list,
        &options,
    );
    if sources.is_empty() {
        // The empty tree is vacuously clean and must not start a compiler.
        return empty_report(tools, command);
    }
    if let Some(missing) = sources
        .iter()
        .find(|relative| !spec.out.join(relative.as_str()).is_file())
    {
        return incident(
            tools,
            sources.len() as u64,
            &command,
            2,
            format!("the source list names a file that is not there: {missing}"),
        );
    }
    write_sources_list(&sources, &spec.sources_list);

    let report = invoke(
        tools,
        &spec.out,
        &tools.probe_classes,
        &spec.sources_list,
        &options,
        spec.timeout,
    );
    if report.sources != sources.len() as u64 {
        return incident(
            tools,
            sources.len() as u64,
            &report.command,
            4,
            format!(
                "the probe read {} sources but the tree holds {}",
                report.sources,
                sources.len()
            ),
        );
    }
    if let Some(sidecar) = &spec.sidecar {
        write_sidecar(sidecar, &report);
    }
    report
}

/// The invocation seam. Everything above `invoke` prepares paths; everything
/// below it classifies the probe's answer. `2`/`3`/`4` never escape as data.
pub fn invoke(
    tools: &Toolchain,
    cwd: &Path,
    probe_classes: &Path,
    sources_list: &Path,
    options: &[String],
    timeout: Duration,
) -> Report {
    let command = command_line(tools, cwd, probe_classes, sources_list, options);
    let work = sources_list
        .parent()
        .unwrap_or_else(|| panic!("{} has no parent directory", sources_list.display()));
    let stdout_path = work.join("probe.stdout.log");
    let stderr_path = work.join("probe.stderr.log");
    let stdout_file = fs::File::create(&stdout_path)
        .unwrap_or_else(|error| panic!("cannot create {}: {error}", stdout_path.display()));
    let stderr_file = fs::File::create(&stderr_path)
        .unwrap_or_else(|error| panic!("cannot create {}: {error}", stderr_path.display()));

    let mut child = Command::new(&tools.java)
        .args(JVM_PROPERTIES)
        .arg("-cp")
        .arg(probe_classes)
        .arg("GateProbe")
        .arg(sources_list)
        .args(options)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout_file))
        .stderr(Stdio::from(stderr_file))
        .spawn()
        .unwrap_or_else(|error| {
            panic!(
                "cannot run {}: {error}\n  command: {command}",
                tools.java.display()
            )
        });

    let started = Instant::now();
    let status = wait_with_timeout(&mut child, timeout);
    let ms = started.elapsed().as_millis() as u64;
    let stdout = fs::read_to_string(&stdout_path).unwrap_or_default();
    let stderr = fs::read_to_string(&stderr_path).unwrap_or_default();

    let Some(status) = status else {
        return incident(
            tools,
            0,
            &command,
            4,
            format!(
                "the probe exceeded its {}s timeout (KURISU_T2_COMPILE_TIMEOUT_SECS)",
                timeout.as_secs()
            ),
        );
    };
    parse(tools, &command, ms, &stdout, &stderr, status.code())
}

/// `None` means the timeout fired and the probe was killed.
fn wait_with_timeout(child: &mut Child, timeout: Duration) -> Option<std::process::ExitStatus> {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(error) => panic!("cannot wait for the gate probe: {error}"),
        }
    }
}

/// Turn the probe's protocol into a report. Every malformed frame, every
/// missing marker and every internal contradiction is an incident: the gate
/// may answer "this tree does not compile", never "I could not tell".
fn parse(
    tools: &Toolchain,
    command: &str,
    ms: u64,
    stdout: &str,
    stderr: &str,
    status: Option<i32>,
) -> Report {
    let mut frames: Vec<Vec<&str>> = Vec::new();
    for line in stdout.lines() {
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.first() == Some(&"GATE") && parts.len() >= 2 {
            frames.push(parts);
        }
    }
    let Some(first) = frames.first() else {
        return incident(
            tools,
            0,
            command,
            4,
            format!(
                "the probe printed no protocol frame (exit {status:?}): {}",
                tail(stderr)
            ),
        );
    };
    let last = frames.last().and_then(|frame| frame.get(1)).copied();
    if first.get(1) != Some(&"probe") || !matches!(last, Some("end" | "fatal")) {
        return incident(
            tools,
            0,
            command,
            4,
            format!(
                "the probe did not finish its protocol (exit {status:?}): {}",
                tail(stderr)
            ),
        );
    }

    let mut jdk = String::new();
    let mut sources = 0u64;
    let mut exit: Option<u8> = None;
    let mut diagnostics: Vec<Diagnostic> = Vec::new();
    let mut fatal: Option<(u8, String)> = None;
    for frame in &frames {
        match frame.get(1).copied().unwrap_or_default() {
            "probe" | "end" => {}
            "jdk" => jdk = frame.get(2).copied().unwrap_or_default().to_string(),
            "sources" => sources = number(frame.get(2).copied().unwrap_or_default()),
            "exit" => exit = Some(number(frame.get(2).copied().unwrap_or_default()) as u8),
            "fatal" => {
                fatal = Some((
                    number(frame.get(2).copied().unwrap_or_default()) as u8,
                    frame.get(3).copied().unwrap_or_default().to_string(),
                ));
            }
            "diagnostic" => diagnostics.push(Diagnostic {
                kind: field(frame, 2),
                file: normalize(&field(frame, 3)),
                line: signed(field(frame, 4)),
                column: signed(field(frame, 5)),
                code: field(frame, 6),
                message: frame
                    .get(7..)
                    .map(|rest| rest.join("\t"))
                    .unwrap_or_default(),
            }),
            other => {
                return incident(
                    tools,
                    sources,
                    command,
                    4,
                    format!("unknown protocol frame {other:?}"),
                );
            }
        }
    }

    if let Some((code, detail)) = fatal {
        let code = if (2..=4).contains(&code) { code } else { 4 };
        return incident(tools, sources, command, code, detail);
    }
    let Some(exit) = exit else {
        return incident(
            tools,
            sources,
            command,
            4,
            "the probe printed no exit frame".to_string(),
        );
    };
    if status != Some(i32::from(exit)) {
        return incident(
            tools,
            sources,
            command,
            4,
            format!(
                "the probe reported exit {exit} but the process exited {status:?}: {}",
                tail(stderr)
            ),
        );
    }
    if jdk != tools.version {
        return incident(
            tools,
            sources,
            command,
            3,
            format!(
                "the probe runs {jdk} but javac reports {}: mixed toolchains",
                tools.version
            ),
        );
    }

    let mut report = assemble(tools, command, ms, exit, sources, &diagnostics);
    if let Some(reading) = diagnostics.iter().find(|diagnostic| {
        diagnostic.is_error() && diagnostic.code == "compiler.err.error.reading.file"
    }) {
        // javac could not read a file the gate enumerated: a stale tree or a
        // written argfile, never an output defect. javac's CLI calls it a
        // command error (ADR 0032 §4).
        report.outcome = Outcome::Incident {
            code: 2,
            detail: format!("javac could not read {}: {}", reading.file, reading.message),
        };
        return report;
    }
    if (report.errors == 0) != (exit == 0) {
        report.outcome = Outcome::Incident {
            code: 4,
            detail: format!(
                "javac reported {} error(s) with exit {exit}: the gate cannot read this tree",
                report.errors
            ),
        };
        return report;
    }
    report.outcome = if report.errors == 0 {
        Outcome::Clean
    } else {
        Outcome::Errors
    };
    report
}

/// Count, bucket and sort the diagnostics of one run.
fn assemble(
    tools: &Toolchain,
    command: &str,
    ms: u64,
    exit: u8,
    sources: u64,
    diagnostics: &[Diagnostic],
) -> Report {
    let mut sorted: Vec<Diagnostic> = diagnostics.to_vec();
    sorted.sort_by(|left, right| {
        (left.file.as_bytes(), left.line, left.column).cmp(&(
            right.file.as_bytes(),
            right.line,
            right.column,
        ))
    });

    let mut codes: BTreeMap<String, u64> = BTreeMap::new();
    let mut buckets = Buckets::default();
    let mut file_codes: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for diagnostic in diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.is_error())
    {
        *codes.entry(diagnostic.code.clone()).or_insert(0) += 1;
        if diagnostic.has_source() {
            file_codes
                .entry(diagnostic.file.as_str())
                .or_default()
                .insert(diagnostic.code.as_str());
        }
    }
    for (file, keys) in &file_codes {
        match buckets::file_bucket(keys.iter().copied()) {
            Some(bucket) => buckets.count_file(bucket),
            None => panic!("{file}: an error file with no error key"),
        }
    }
    for (code, count) in &codes {
        buckets.count_errors(buckets::classify(code), *count);
    }
    let error_files = buckets.files();
    debug_assert_eq!(buckets.errors(), codes.values().sum::<u64>());

    let first = sorted
        .iter()
        .find(|diagnostic| diagnostic.is_error())
        .map(|diagnostic| {
            format!(
                "{}:{}: {}",
                diagnostic.file, diagnostic.line, diagnostic.message
            )
        })
        .unwrap_or_default();
    Report {
        jdk: tools.version.clone(),
        sources,
        maxerrors: MAXERRORS,
        errors: codes.values().sum(),
        error_files,
        stage: buckets::stage(&buckets, &codes),
        buckets,
        first,
        ms,
        exit,
        codes,
        diagnostics: sorted,
        command: command.to_string(),
        outcome: Outcome::Clean,
    }
}

/// A tree with no `.java` at all: `exit 2` from an empty argfile would look
/// like a harness fault, so there is no process, no timeout and no sidecar
/// (ADR 0032 §9).
fn empty_report(tools: &Toolchain, _command: String) -> Report {
    Report {
        jdk: tools.version.clone(),
        sources: 0,
        maxerrors: MAXERRORS,
        errors: 0,
        error_files: 0,
        buckets: Buckets::default(),
        stage: Stage::Complete,
        first: String::new(),
        ms: 0,
        exit: 0,
        codes: BTreeMap::new(),
        diagnostics: Vec::new(),
        command: String::new(),
        outcome: Outcome::Clean,
    }
}

fn incident(tools: &Toolchain, sources: u64, command: &str, code: u8, detail: String) -> Report {
    Report {
        jdk: tools.version.clone(),
        sources,
        maxerrors: MAXERRORS,
        errors: 0,
        error_files: 0,
        buckets: Buckets::default(),
        stage: Stage::Incident,
        first: String::new(),
        ms: 0,
        exit: 0,
        codes: BTreeMap::new(),
        diagnostics: Vec::new(),
        command: command.to_string(),
        outcome: Outcome::Incident { code, detail },
    }
}

/// The gate's javac options (ADR 0032 §3). `-Xmaxerrs 0` first: everything
/// else about the reading depends on it.
fn javac_options(spec: &Spec) -> Vec<String> {
    let mut options: Vec<String> = [
        "-Xmaxerrs",
        "0",
        "-proc:none",
        "-implicit:none",
        "-encoding",
        "UTF-8",
        "-source",
        "8",
        "-target",
        "8",
        "-sourcepath",
    ]
    .iter()
    .map(|option| (*option).to_string())
    .collect();
    options.push(slash(&spec.sourcepath));
    options.push("-d".to_string());
    options.push(slash(&spec.dest));
    if !spec.dep_jars.is_empty() {
        options.push("-cp".to_string());
        options.push(
            env::join_paths(&spec.dep_jars)
                .unwrap_or_else(|error| panic!("cannot join the compile classpath: {error}"))
                .to_string_lossy()
                .into_owned(),
        );
    }
    options
}

fn command_line(
    tools: &Toolchain,
    cwd: &Path,
    probe_classes: &Path,
    sources_list: &Path,
    options: &[String],
) -> String {
    let mut text = String::new();
    let _ = write!(
        text,
        "cd {} && {}",
        quote(&slash(cwd)),
        quote(&slash(&tools.java))
    );
    for property in JVM_PROPERTIES {
        let _ = write!(text, " {property}");
    }
    let _ = write!(
        text,
        " -cp {} GateProbe {}",
        quote(&slash(probe_classes)),
        quote(&slash(sources_list))
    );
    for option in options {
        let _ = write!(text, " {}", quote(option));
    }
    text
}

fn quote(value: &str) -> String {
    if value.is_empty() || value.contains(' ') || value.contains('\t') {
        format!("\"{value}\"")
    } else {
        value.to_string()
    }
}

/// Every `.java` under `root`, relative, `/`-separated and sorted (ADR 0032 §3:
/// relative paths keep a 13k-entry list readable).
fn java_files(root: &Path) -> Vec<String> {
    let mut files = Vec::new();
    walk(root, root, &mut files);
    files.sort();
    files
}

fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk(root, &path, out);
            continue;
        }
        if path.extension().and_then(|value| value.to_str()) != Some("java") {
            continue;
        }
        let relative = path
            .strip_prefix(root)
            .unwrap_or_else(|_| panic!("{} escaped {}", path.display(), root.display()))
            .components()
            .map(|part| part.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        out.push(relative);
    }
}

fn write_sources_list(sources: &[String], path: &Path) {
    let mut text = String::new();
    for source in sources {
        text.push_str(source);
        text.push('\n');
    }
    fs::write(path, text)
        .unwrap_or_else(|error| panic!("cannot write {}: {error}", path.display()));
}

/// The token sidecar (ADR 0032 §5): one row per diagnostic, rewritten every
/// run, never in git and never gated.
fn write_sidecar(path: &Path, report: &Report) {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let mut text = String::new();
    for diagnostic in &report.diagnostics {
        let _ = writeln!(
            text,
            "{}\t{}\t{}\t{}\t{}\t{}",
            diagnostic.file,
            diagnostic.line,
            diagnostic.column,
            diagnostic.kind,
            diagnostic.code,
            buckets::token(&diagnostic.message)
        );
    }
    fs::write(path, text)
        .unwrap_or_else(|error| panic!("cannot write {}: {error}", path.display()));
}

fn javac_version(javac: &Path) -> String {
    let output = Command::new(javac)
        .arg("-version")
        .stdin(Stdio::null())
        .output()
        .unwrap_or_else(|error| panic!("cannot run {}: {error}", javac.display()));
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    text.split_whitespace()
        .find(|token| {
            token.starts_with("1.") || token.chars().next().is_some_and(|c| c.is_ascii_digit())
        })
        .map(|token| token.to_string())
        .unwrap_or_else(|| panic!("{} -version printed {text:?}", javac.display()))
}

fn normalize(file: &str) -> String {
    file.replace('\\', "/")
}

fn slash(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn field(frame: &[&str], index: usize) -> String {
    frame.get(index).copied().unwrap_or_default().to_string()
}

fn number(text: &str) -> u64 {
    text.trim().parse().unwrap_or(0)
}

fn signed(text: String) -> i64 {
    text.trim().parse().unwrap_or(-1)
}

/// The last stderr line, for an incident message that stays one line.
fn tail(stderr: &str) -> String {
    stderr
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("no stderr")
        .trim()
        .to_string()
}
