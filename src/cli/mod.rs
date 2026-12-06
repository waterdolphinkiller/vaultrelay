//! CLI subcommands (`init`, `boot`, `search`, `read`, `append`, `curate`, `review`,
//! `sync`, `doctor`, `rollback`, `stats`, `mcp`), interactive TUI `review`, and backups.
//!
//! Owned in Phase 2 by `coder-workflow`.

use clap::{Parser, Subcommand};

use crate::types::VaultResult;

#[derive(Debug, Parser)]
#[command(
    name = "vaultrelay",
    version,
    about = "Share an Obsidian Markdown vault safely across multiple AI agents"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Print build and scaffold readiness status.
    Version,
}

/// Entrypoint invoked by `src/main.rs` (Phase 1 stub).
pub fn run() -> VaultResult<()> {
    let cli = Cli::parse();
    match cli.command {
        Some(Command::Version) | None => {
            println!("vaultrelay {}", env!("CARGO_PKG_VERSION"));
        }
    }
    Ok(())
}
