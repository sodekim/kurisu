//! Command-line surface (spec §7).
//!
//! The binary target stays a thin `main` that forwards `argv`; the CLI itself
//! lives here because routing an input needs the content sniffer. Directory and
//! jar inputs go through [`crate::batch`]: it owns root selection, the write
//! plan, the summary line and the `7 > 6 > 4 > 0` aggregation. Single class
//! files keep the v0.1 path byte for byte.

use std::ffi::OsStr;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::batch;
use crate::diag::DiagCode;
use crate::drive::{self, Artifact, DumpKind, DumpRequest, Options, PassId};
use crate::input::{sniff, InputKind};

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
            run_batch(&cli)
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

/// Directory/jar input: one batch run, one summary line, no stdout (spec §7.2).
fn run_batch(cli: &Cli) -> u8 {
    let mut options = Options::default();
    if let Some(limit) = cli.struct_limit {
        options.budget.max_struct_depth = limit;
    }
    options.out = cli.out.clone();
    options.classpath = cli.classpath.clone();
    match batch::run(&cli.input, &options) {
        Ok(run) => {
            for line in &run.diags {
                eprintln!("{line}");
            }
            eprintln!("kurisu: summary: {}", run.output.summary);
            run.output.exit_code()
        }
        Err(error) => {
            // Unit-level failures (input, `-cp`, output-root preflight) stop
            // before processing: no tree, no summary (ADR 0017 §1).
            eprintln!("{}", error.render_line(&file_basename(&cli.input)));
            3
        }
    }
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
