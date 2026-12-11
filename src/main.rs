//! Binary entry point: forward `argv` to the CLI and keep the v0.1 panic guard.

use std::process::ExitCode;

fn main() -> ExitCode {
    std::panic::set_hook(Box::new(|_| {}));
    match std::panic::catch_unwind(|| {
        let arguments: Vec<String> = std::env::args().skip(1).collect();
        kurisu::run_cli(arguments)
    }) {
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
