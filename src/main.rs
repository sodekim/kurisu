//! Command-line surface (spec §7).

use std::ffi::OsStr;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use kurisu::{decompile_with, DumpKind, DumpRequest, Options, PassId};

const HELP: &str = "Usage: kurisu [OPTIONS] <INPUT.class>

Arguments:
  <INPUT.class>            Java 8 class file (major 52)

Options:
  -o, --out <DIR>          Write <DIR>/<package path>/<Root>.java; create dirs, overwrite
      --dump <KIND>        cfg|values|region|body; write dump to stdout
      --dump-after <PASS>  only with --dump=body; one of the PASSES names
  -h, --help               Print help, exit 0
  -V, --version            Print version, exit 0
";

fn main() -> ExitCode {
    std::panic::set_hook(Box::new(|_| {}));
    match std::panic::catch_unwind(run) {
        Ok(code) => ExitCode::from(code),
        Err(payload) => {
            let message = panic_message(&payload);
            eprintln!("kurisu: internal error (panic): {message}");
            ExitCode::from(5)
        }
    }
}

fn panic_message(payload: &Box<dyn std::any::Any + Send>) -> String {
    if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_string()
    } else if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else {
        "unknown panic payload".to_string()
    }
}

fn run() -> u8 {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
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
    let parsed = match parse_args(&arguments) {
        Ok(parsed) => parsed,
        Err(message) => {
            eprintln!("kurisu: {message}");
            eprintln!("Try 'kurisu --help' for more information.");
            return 2;
        }
    };
    let cli = match parsed {
        Parsed::Help => {
            print!("{HELP}");
            return 0;
        }
        Parsed::Version => {
            println!("kurisu {}", env!("CARGO_PKG_VERSION"));
            return 0;
        }
        Parsed::Run(cli) => cli,
    };
    if let Some(dir) = &cli.out {
        if dir.exists() && !dir.is_dir() {
            eprintln!("kurisu: --out is not a directory: {}", display(dir));
            eprintln!("Try 'kurisu --help' for more information.");
            return 2;
        }
    }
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
    match decompile_with(&bytes, &options) {
        Ok(output) => {
            for line in output.diagnostic_lines(&class_name) {
                eprintln!("{line}");
            }
            match &output.artifact {
                kurisu::Artifact::Source {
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
                kurisu::Artifact::Dump { text, .. } => {
                    if let Err(error) = write_stdout(text) {
                        eprintln!("kurisu: cannot write <stdout>: {error}");
                        return 3;
                    }
                }
            }
            output.exit_code()
        }
        Err(error) => {
            let subject = if matches!(error.code, kurisu::DiagCode::InvalidClassfile) {
                file_basename(&cli.input)
            } else {
                class_name
            };
            eprintln!("{}", error.render_line(&subject));
            if matches!(error.code, kurisu::DiagCode::InvalidClassfile) {
                3
            } else {
                5
            }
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
}

fn parse_args(arguments: &[String]) -> Result<Parsed, String> {
    let mut input = None;
    let mut out = None;
    let mut dump = None;
    let mut dump_after = None;
    let mut struct_limit = None;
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
    }))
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
