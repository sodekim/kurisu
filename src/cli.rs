//! Command-line surface (spec §7).
//!
//! The CLI lives in the library so the binary target stays a thin `main` that
//! only forwards `argv`: recognising directory/jar inputs and driving each
//! candidate needs crate-internal input/pool types. `batch` (M1) replaces the
//! transitional unit loop below and this module moves back behind a public
//! `decompile_unit`.

use std::ffi::OsStr;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use crate::classfile;
use crate::diag::{DiagCode, DiagError, Stage};
use crate::drive::{self, Artifact, DumpKind, DumpRequest, Options, PassId};
use crate::input::{self, sniff, CandidateState, ClassSource, InputKind};

const HELP: &str = "Usage: kurisu [OPTIONS] <INPUT>

Arguments:
  <INPUT>                  Java 8 class file (major 52), directory, or jar/zip

Options:
  -o, --out <DIR>          Write <DIR>/<package path>/<Root>.java; create dirs, overwrite
      --dump <KIND>        cfg|values|region|body; write dump to stdout (single class only)
      --dump-after <PASS>  only with --dump=body; one of the PASSES names
  -cp, --classpath <PATH>  Resolution path; repeatable; one path per occurrence
  -h, --help               Print help, exit 0
  -V, --version            Print version, exit 0
";

pub fn run(arguments: Vec<String>) -> u8 {
    for argument in &arguments {
        match argument.as_str() {
            "--" => break,
            "-h" | "--help" => {
                print!("{HELP}");
                return 0;
            }
            "-V" | "--version" => {
                println!("kurisu {}", env!("CARGO_PKG_VERSION"));
                return 0;
            }
            _ => {}
        }
    }
    let cli = match parse_args(&arguments) {
        Ok(Parsed::Help) => {
            print!("{HELP}");
            return 0;
        }
        Ok(Parsed::Version) => {
            println!("kurisu {}", env!("CARGO_PKG_VERSION"));
            return 0;
        }
        Ok(Parsed::Run(cli)) => cli,
        Err(message) => {
            usage_error(&message);
            return 2;
        }
    };
    if let Some(dir) = &cli.out {
        if dir.exists() && !dir.is_dir() {
            usage_error(&format!("--out is not a directory: {}", display(dir)));
            return 2;
        }
    }
    let kind = match sniff::detect(&cli.input) {
        Ok(kind) => kind,
        Err(error) => {
            eprintln!("{}", error.render_line(&file_basename(&cli.input)));
            return 3;
        }
    };
    match kind {
        InputKind::ClassFile => run_single_class(&cli),
        InputKind::Dir | InputKind::Jar => {
            // Directory and jar inputs are batches: they never write stdout and
            // need an output root (spec §7.1/§7.2).
            if cli.dump.is_some() {
                usage_error("--dump only supports a single class file input");
                return 2;
            }
            if cli.out.is_none() {
                usage_error("--out is required for a directory or jar input");
                return 2;
            }
            run_unit(&cli, kind)
        }
    }
}

fn usage_error(message: &str) {
    eprintln!("kurisu: {message}");
    eprintln!("Try 'kurisu --help' for more information.");
}

fn run_single_class(cli: &Cli) -> u8 {
    let bytes = match fs::read(&cli.input) {
        Ok(bytes) => bytes,
        Err(error) => {
            eprintln!("kurisu: cannot read {}: {error}", display(&cli.input));
            return 3;
        }
    };
    let class_name = class_name_of(&cli.input);
    let mut options = Options::default();
    if let Some(limit) = cli.struct_limit {
        options.budget.max_struct_depth = limit;
    }
    options.dump = cli.dump.map(|kind| DumpRequest {
        kind,
        after: cli.dump_after,
    });
    options.classpath = cli.classpath.clone();
    match drive::decompile_with(&bytes, &options) {
        Ok(output) => {
            for line in output.diagnostic_lines(&class_name) {
                eprintln!("{line}");
            }
            match &output.artifact {
                Artifact::Source {
                    text,
                    file_name,
                    package,
                } => match &cli.out {
                    Some(dir) => {
                        if let Err(error) = write_source(dir, package.as_deref(), file_name, text) {
                            eprintln!(
                                "kurisu: cannot write {}: {}",
                                display(&error.path),
                                error.source
                            );
                            return 3;
                        }
                    }
                    None => {
                        if let Err(error) = write_stdout(text) {
                            eprintln!("kurisu: cannot write <stdout>: {error}");
                            return 3;
                        }
                    }
                },
                Artifact::Dump { text, .. } => {
                    if let Err(error) = write_stdout(text) {
                        eprintln!("kurisu: cannot write <stdout>: {error}");
                        return 3;
                    }
                }
            }
            output.exit_code()
        }
        Err(error) => {
            let subject = if matches!(error.code, DiagCode::InvalidClassfile) {
                file_basename(&cli.input)
            } else {
                class_name
            };
            eprintln!("{}", error.render_line(&subject));
            if matches!(error.code, DiagCode::InvalidClassfile) {
                3
            } else {
                5
            }
        }
    }
}

/// Transitional unit driver (M0 only, not a public promise): every candidate is
/// pushed through the v0.1 single-class pipeline with the unit as the first
/// class source. Member/local/anonymous classes are not candidates yet, the
/// output tree is not promised to recompile as a whole, and the exit code is the
/// worst per-candidate result (5 > 4 > 0) until `batch` lands in M1.
fn run_unit(cli: &Cli, kind: InputKind) -> u8 {
    let Some(out) = cli.out.clone() else {
        return 2;
    };
    let unit = match input::InputUnit::build(&cli.input, kind) {
        Ok(unit) => unit,
        Err(error) => {
            eprintln!("{}", error.render_line(&file_basename(&cli.input)));
            return 3;
        }
    };
    for diag in unit.unit_diagnostics() {
        eprintln!("{}", diag.render());
    }
    if let Err(message) = preflight_output_root(&out) {
        eprintln!("kurisu: {message}");
        return 3;
    }

    let mut options = Options::default();
    if let Some(limit) = cli.struct_limit {
        options.budget.max_struct_depth = limit;
    }
    options.classpath = cli.classpath.clone();
    let source: Rc<dyn ClassSource> = Rc::new(unit.source());
    let pool = match drive::open_pool(&options, Some(source)) {
        Ok(pool) => pool,
        Err(error) => {
            eprintln!("{}", error.render_line(&file_basename(&cli.input)));
            return 3;
        }
    };

    let mut worst = 0u8;
    for candidate in unit.candidates() {
        for diag in &candidate.diags {
            eprintln!("{}", diag.render());
        }
        if candidate.state != CandidateState::Ready {
            // Duplicates were dropped at enumeration; every other non-ready
            // candidate has no output and counts as a failed class.
            if candidate.state != CandidateState::Duplicate {
                worst = worst.max(5);
            }
            continue;
        }
        let Some(class) = candidate.class.clone() else {
            worst = worst.max(5);
            continue;
        };
        let bytes = match unit.bytes_of(&candidate.location) {
            input::SourceResult::Hit(bytes) => bytes,
            other => {
                let reason = match other {
                    input::SourceResult::Miss => "entry disappeared after enumeration",
                    _ => "entry could not be read",
                };
                eprintln!(
                    "{}",
                    DiagError::new(Stage::Input, DiagCode::EntryUnreadable, reason)
                        .render_line(class.as_str())
                );
                worst = worst.max(5);
                continue;
            }
        };
        let class_file = match classfile::parse(&bytes) {
            Ok(class_file) => class_file,
            Err(error) => {
                eprintln!("{}", error.render_line(class.as_str()));
                worst = worst.max(5);
                continue;
            }
        };
        let output = match drive::decompile_class(&class_file, &options, &pool) {
            Ok(output) => output,
            Err(error) => {
                eprintln!("{}", error.render_line(class.as_str()));
                worst = worst.max(5);
                continue;
            }
        };
        for line in output.diagnostic_lines(class.as_str()) {
            eprintln!("{line}");
        }
        match &output.artifact {
            Artifact::Source {
                text,
                file_name,
                package,
            } => {
                if let Err(error) = write_source(&out, package.as_deref(), file_name, text) {
                    // M0 has no exit 7 yet; a write failure stops the batch the
                    // way the v0.1 single-class writer does.
                    eprintln!(
                        "kurisu: cannot write {}: {}",
                        display(&error.path),
                        error.source
                    );
                    return 3;
                }
            }
            Artifact::Dump { .. } => {}
        }
        worst = worst.max(output.exit_code());
    }
    worst
}

fn preflight_output_root(out: &Path) -> Result<(), String> {
    if let Err(error) = fs::create_dir_all(out) {
        return Err(format!("cannot create {}: {error}", display(out)));
    }
    if !out.is_dir() {
        return Err(format!("{} is not a directory", display(out)));
    }
    Ok(())
}

enum Parsed {
    Help,
    Version,
    Run(Cli),
}

struct Cli {
    input: PathBuf,
    out: Option<PathBuf>,
    dump: Option<DumpKind>,
    dump_after: Option<PassId>,
    struct_limit: Option<usize>,
    classpath: Vec<PathBuf>,
}

fn parse_args(arguments: &[String]) -> Result<Parsed, String> {
    let mut input = None;
    let mut out = None;
    let mut dump = None;
    let mut dump_after = None;
    let mut struct_limit = None;
    let mut classpath = Vec::new();
    let mut index = 0;
    let mut options_done = false;
    while index < arguments.len() {
        let argument = &arguments[index];
        if !options_done && argument == "--" {
            options_done = true;
            index += 1;
            continue;
        }
        if !options_done {
            match argument.as_str() {
                "-h" | "--help" => return Ok(Parsed::Help),
                "-V" | "--version" => return Ok(Parsed::Version),
                "-o" | "--out" => {
                    index += 1;
                    let value = arguments
                        .get(index)
                        .ok_or_else(|| "--out needs a directory".to_string())?;
                    out = Some(PathBuf::from(value));
                }
                "-cp" | "--classpath" => {
                    index += 1;
                    let value = arguments
                        .get(index)
                        .ok_or_else(|| "--classpath needs a path".to_string())?;
                    classpath.push(classpath_path(value)?);
                }
                "--dump" => {
                    index += 1;
                    let value = arguments
                        .get(index)
                        .ok_or_else(|| "--dump needs a kind".to_string())?;
                    if dump.is_some() {
                        return Err("--dump was specified more than once".to_string());
                    }
                    dump = Some(parse_dump_kind(value)?);
                }
                "--dump-after" => {
                    index += 1;
                    let value = arguments
                        .get(index)
                        .ok_or_else(|| "--dump-after needs a pass name".to_string())?;
                    dump_after = Some(parse_pass(value)?);
                }
                "--struct-limit" => {
                    index += 1;
                    let value = arguments
                        .get(index)
                        .ok_or_else(|| "--struct-limit needs a value".to_string())?;
                    struct_limit = Some(parse_limit(value)?);
                }
                other if other.starts_with("--out=") => {
                    out = Some(PathBuf::from(&other["--out=".len()..]));
                }
                other if other.starts_with("--classpath=") => {
                    classpath.push(classpath_path(&other["--classpath=".len()..])?);
                }
                other if other.starts_with("--dump=") => {
                    if dump.is_some() {
                        return Err("--dump was specified more than once".to_string());
                    }
                    dump = Some(parse_dump_kind(&other["--dump=".len()..])?);
                }
                other if other.starts_with("--dump-after=") => {
                    dump_after = Some(parse_pass(&other["--dump-after=".len()..])?);
                }
                other if other.starts_with("--struct-limit=") => {
                    struct_limit = Some(parse_limit(&other["--struct-limit=".len()..])?);
                }
                other if other.starts_with('-') && other != "-" => {
                    return Err(format!("unknown option '{other}'"));
                }
                _ => {
                    if input.is_some() {
                        return Err(format!("unexpected argument '{argument}'"));
                    }
                    input = Some(PathBuf::from(argument));
                }
            }
            index += 1;
            continue;
        }
        if input.is_some() {
            return Err(format!("unexpected argument '{argument}'"));
        }
        input = Some(PathBuf::from(argument));
        index += 1;
    }

    let input = input.ok_or_else(|| "missing input class file".to_string())?;
    if dump_after.is_some() && !matches!(dump, Some(DumpKind::Body)) {
        return Err("--dump-after requires --dump=body".to_string());
    }
    if dump.is_some() && out.is_some() {
        return Err("--dump and --out are mutually exclusive".to_string());
    }
    Ok(Parsed::Run(Cli {
        input,
        out,
        dump,
        dump_after,
        struct_limit,
        classpath,
    }))
}

fn classpath_path(value: &str) -> Result<PathBuf, String> {
    if value.is_empty() {
        return Err("--classpath needs a non-empty path".to_string());
    }
    Ok(PathBuf::from(value))
}

fn parse_dump_kind(value: &str) -> Result<DumpKind, String> {
    match value {
        "cfg" => Ok(DumpKind::Cfg),
        "values" => Ok(DumpKind::Values),
        "region" => Ok(DumpKind::Region),
        "body" => Ok(DumpKind::Body),
        _ => Err(format!(
            "unknown dump kind '{value}' (expected cfg, values, region or body)"
        )),
    }
}

fn parse_pass(value: &str) -> Result<PassId, String> {
    PassId::from_name(value).ok_or_else(|| {
        format!(
            "unknown pass '{value}' (expected one of: {})",
            PassId::ALL
                .iter()
                .map(|pass| pass.name())
                .collect::<Vec<_>>()
                .join(", ")
        )
    })
}

fn parse_limit(value: &str) -> Result<usize, String> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err("--struct-limit expects a non-negative decimal integer".to_string());
    }
    value
        .parse::<usize>()
        .map_err(|_| "--struct-limit is out of range".to_string())
}

struct WriteError {
    path: PathBuf,
    source: io::Error,
}

impl WriteError {
    fn new(path: PathBuf, source: io::Error) -> Self {
        Self { path, source }
    }
}

fn write_source(
    dir: &Path,
    package: Option<&str>,
    file_name: &str,
    text: &str,
) -> Result<(), WriteError> {
    let mut directory = dir.to_path_buf();
    if let Some(package) = package {
        for segment in package.split('.') {
            if !segment.is_empty() {
                directory.push(segment);
            }
        }
    }
    fs::create_dir_all(&directory).map_err(|error| WriteError::new(directory.clone(), error))?;
    let final_path = directory.join(file_name);
    let temp_path = directory.join(format!("{file_name}.{}.tmp", std::process::id()));
    if let Err(error) = fs::write(&temp_path, text) {
        let _ = fs::remove_file(&temp_path);
        return Err(WriteError::new(final_path, error));
    }
    if final_path.exists() {
        if let Err(error) = fs::remove_file(&final_path) {
            let _ = fs::remove_file(&temp_path);
            return Err(WriteError::new(final_path, error));
        }
    }
    if let Err(error) = fs::rename(&temp_path, &final_path) {
        let _ = fs::remove_file(&temp_path);
        return Err(WriteError::new(final_path, error));
    }
    Ok(())
}

fn write_stdout(text: &str) -> io::Result<()> {
    let mut stdout = io::stdout().lock();
    stdout.write_all(text.as_bytes())?;
    stdout.flush()
}

fn class_name_of(path: &Path) -> String {
    let name = file_basename(path);
    name.strip_suffix(".class").unwrap_or(&name).to_string()
}

fn file_basename(path: &Path) -> String {
    path.file_name()
        .and_then(OsStr::to_str)
        .unwrap_or("input.class")
        .to_string()
}

fn display(path: &Path) -> String {
    path.display().to_string()
}
