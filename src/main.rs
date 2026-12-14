//! Binary entry point: run the CLI on a large-stack worker and keep the v0.1
//! panic guard.
//!
//! Windows gives the main thread 1 MiB; a left-deep expression such as
//! `corpus/edge`'s `Wide` (300 locals) needs more, and overflowing the main
//! thread aborts without a summary (spec §7.2). The CLI therefore runs on a
//! thread with an explicit 64 MiB stack, and this function only translates the
//! result (including a panic payload) into the process exit code.

use std::process::ExitCode;

/// Stack for the CLI worker. This matches the T2 harness budget and is large
/// enough for the deepest corpus shape; the OS reserves it lazily.
const CLI_STACK: usize = 64 * 1024 * 1024;

fn main() -> ExitCode {
    std::panic::set_hook(Box::new(|_| {}));
    let worker = std::thread::Builder::new()
        .name("kurisu-cli".to_string())
        .stack_size(CLI_STACK)
        .spawn(|| {
            let arguments: Vec<String> = std::env::args().skip(1).collect();
            kurisu::run_cli(arguments)
        });
    let handle = match worker {
        Ok(handle) => handle,
        Err(error) => {
            eprintln!("kurisu: internal error (panic): cannot start the CLI worker: {error}");
            return ExitCode::from(5);
        }
    };
    match handle.join() {
        Ok(code) => ExitCode::from(code),
        Err(payload) => {
            eprintln!(
                "kurisu: internal error (panic): {}",
                panic_message(&payload)
            );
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
