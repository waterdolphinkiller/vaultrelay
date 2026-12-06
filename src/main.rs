//! Binary entrypoint for `vaultrelay`.
//!
//! All diagnostics go strictly to `stderr` so `vaultrelay mcp` keeps `stdout`
//! clean for newline-delimited JSON-RPC 2.0 frames.

use std::process::ExitCode;

fn main() -> ExitCode {
    if let Err(err) = vaultrelay::cli::run() {
        eprintln!("vaultrelay error: {err}");
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
