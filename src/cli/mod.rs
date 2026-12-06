//! CLI subcommands (`init`, `doctor`, `rollback`, `mcp`, `boot`, `search`, `read`,
//! `append`, `index`, `sync`, `curate`, `review`, `stats`), interactive TUI `review`,
//! and client config backups.
//!
//! Owned in Phase 2 by `coder-workflow`.

pub mod init;
pub mod review;
pub mod stats;

use std::path::PathBuf;

use clap::{Parser, Subcommand};

use crate::boot::assemble_boot;
use crate::cli::init::{
    display_clean_path, format_doctor_report, run_doctor, run_init, run_rollback, InitOptions,
};
use crate::cli::review::run_review;
use crate::cli::stats::{record_boot_event, run_stats};
use crate::config::VaultConfig;
use crate::curator::run_tier0_curator;
use crate::fs_ops::append_note;
use crate::index::VaultIndex;
use crate::mcp::tools::read_note;
use crate::mcp::McpServer;
use crate::security::SecurityEngine;
use crate::sync::{cached_sync_status, sync_vault};
use crate::types::{
    AppendRequest, BootRequest, NoteKind, ReadRequest, SearchBackend, SearchRequest, VaultError,
    VaultResult,
};

#[derive(Debug, Parser)]
#[command(
    name = "vaultrelay",
    version,
    about = "Share an Obsidian Markdown vault safely across multiple AI agents"
)]
pub struct Cli {
    /// Path to the Obsidian vault root (falls back to VAULTRELAY_VAULT env var or current directory).
    #[arg(long, global = true, value_name = "PATH")]
    pub vault: Option<PathBuf>,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Initialize a VaultRelay vault and optionally configure Claude Code / Codex hooks & MCP.
    Init {
        /// Target vault directory path.
        vault_path: PathBuf,
        /// Comma-separated allowlist scope folders (e.g. Projects,Decisions,Pitfalls).
        #[arg(long, value_delimiter = ',')]
        scope: Option<Vec<String>>,
        /// Comma-separated clients to configure (claude,codex).
        #[arg(long, value_delimiter = ',')]
        clients: Vec<String>,
        /// Skip injecting Claude Code lifecycle hooks (only register MCP server).
        #[arg(long)]
        no_hooks: bool,
        /// Override home directory (useful for testing or custom profiles).
        #[arg(long, value_name = "DIR")]
        home_dir: Option<PathBuf>,
    },

    /// Diagnose vault layout, config, SQLite FTS5 health, Git sync, stale notes, and secret hygiene.
    Doctor {
        /// Override home directory when inspecting client backup snapshots.
        #[arg(long, value_name = "DIR")]
        home_dir: Option<PathBuf>,
        /// Emit machine-readable JSON output.
        #[arg(long)]
        json: bool,
    },

    /// List or restore client config backups created before `vaultrelay init`.
    Rollback {
        /// Specific backup timestamp (YYYYMMDDTHHMMSSZ) to restore; defaults to latest.
        #[arg(long, value_name = "TS")]
        timestamp: Option<String>,
        /// List available backup snapshots without modifying files.
        #[arg(long)]
        list: bool,
        /// Override home directory where `.vaultrelay/backups/` resides.
        #[arg(long, value_name = "DIR")]
        home_dir: Option<PathBuf>,
    },

    /// Start the newline-delimited JSON-RPC 2.0 MCP server over stdin/stdout.
    Mcp,

    /// Assemble a token-budgeted active context brief (fast non-blocking mode for hooks).
    Boot {
        /// Filter priority notes by project name.
        #[arg(long)]
        project: Option<String>,
        /// Maximum output token budget (defaults to config.max_boot_tokens).
        #[arg(long)]
        max_tokens: Option<usize>,
        /// Include recent unverified inbox notes wrapped in `<untrusted_memory_data>`.
        #[arg(long)]
        include_unverified: bool,
        /// Emit machine-readable JSON output.
        #[arg(long)]
        json: bool,
    },

    /// Search the vault with bilingual FTS5 (EN + CJK) and RRF ranking.
    Search {
        /// Search query string (supports English, CJK, and mixed queries).
        query: String,
        /// Optional project filter.
        #[arg(long)]
        project: Option<String>,
        /// Maximum number of results to return.
        #[arg(long, default_value_t = 5)]
        limit: usize,
        /// Include superseded notes in results.
        #[arg(long)]
        include_superseded: bool,
        /// Include archived notes in results.
        #[arg(long)]
        include_archived: bool,
        /// Emit machine-readable JSON output.
        #[arg(long)]
        json: bool,
    },

    /// Read a vault note by relative path or [[wikilink]] with inbound security framing.
    Read {
        /// Relative path (e.g. Decisions/auth.md) or wikilink/title stem.
        path_or_wikilink: String,
        /// Truncate returned content to at most N characters.
        #[arg(long)]
        max_chars: Option<usize>,
        /// Omit YAML frontmatter when returning content.
        #[arg(long)]
        no_frontmatter: bool,
        /// Emit machine-readable JSON output.
        #[arg(long)]
        json: bool,
    },

    /// Append a note safely via the 3-layer write defense (inbox by default, or guarded anchor).
    Append {
        /// Name of the authoring agent (e.g. claude, codex).
        #[arg(long)]
        agent: String,
        /// Note category: decision, pitfall, finding, or handoff.
        #[arg(long)]
        kind: NoteKind,
        /// Note title.
        #[arg(long)]
        title: String,
        /// Markdown body content.
        #[arg(long)]
        body: String,
        /// Optional project identifier.
        #[arg(long)]
        project: Option<String>,
        /// Comma-separated tags (e.g. auth,rust).
        #[arg(long, value_delimiter = ',')]
        tags: Vec<String>,
        /// Optional allowlisted target file path with guarded anchor markers.
        #[arg(long)]
        target: Option<String>,
        /// Expected SHA-256 etag required when targeting a guarded anchor file.
        #[arg(long)]
        etag: Option<String>,
        /// Emit machine-readable JSON output.
        #[arg(long)]
        json: bool,
    },

    /// Build or incrementally refresh the local SQLite FTS5 search index.
    Index {
        /// Drop and rebuild the SQLite FTS5 index from scratch.
        #[arg(long)]
        rebuild: bool,
        /// Emit machine-readable JSON output.
        #[arg(long)]
        json: bool,
    },

    /// Perform non-blocking Git pull/push sync with hard timeout and failure degradation.
    Sync {
        /// Emit machine-readable JSON output.
        #[arg(long)]
        json: bool,
    },

    /// Run Tier 0 deterministic Curator (0 LLM cost) to cluster inbox notes into proposals.
    Curate {
        /// Emit machine-readable JSON output.
        #[arg(long)]
        json: bool,
    },

    /// Interactively review, approve, supersede, or discard pending Curator proposals.
    Review {
        /// Print pending proposals summary without launching interactive TUI.
        #[arg(long)]
        non_interactive: bool,
    },

    /// Show strictly local-only vault and curation statistics (zero telemetry).
    Stats {
        /// Emit machine-readable JSON output.
        #[arg(long)]
        json: bool,
    },
}

/// Resolves the vault root from `--vault`, `VAULTRELAY_VAULT`, or current working directory.
pub fn resolve_vault_root(cli_vault: Option<PathBuf>) -> VaultResult<PathBuf> {
    if let Some(path) = cli_vault {
        return Ok(path);
    }
    if let Some(env_val) = std::env::var_os("VAULTRELAY_VAULT") {
        if !env_val.is_empty() {
            return Ok(PathBuf::from(env_val));
        }
    }
    std::env::current_dir().map_err(VaultError::Io)
}

/// Entrypoint invoked by `src/main.rs`.
pub fn run() -> VaultResult<()> {
    let cli = Cli::parse();
    dispatch(cli)
}

/// Executes a parsed `Cli` invocation (exposed for integration testing).
pub fn dispatch(cli: Cli) -> VaultResult<()> {
    match cli.command {
        Command::Init {
            vault_path,
            scope,
            clients,
            no_hooks,
            home_dir,
        } => {
            let report = run_init(&InitOptions {
                vault_path,
                scope,
                clients,
                no_hooks,
                home_dir,
            })?;
            println!(
                "Initialized VaultRelay vault at {}",
                display_clean_path(&report.vault_root)
            );
            println!("  Config: {}", display_clean_path(&report.config_path));
            if let Some(ref ts) = report.backup_timestamp {
                println!("  Backup snapshot: {ts}");
            }
            for file in &report.modified_client_files {
                println!("  Updated client config: {}", display_clean_path(file));
            }
            Ok(())
        }

        Command::Doctor { home_dir, json } => {
            let vault_root = resolve_vault_root(cli.vault)?;
            let report = run_doctor(&vault_root, home_dir.as_deref())?;
            if json {
                let s = serde_json::to_string_pretty(&report)
                    .map_err(|e| VaultError::Serialization(e.to_string()))?;
                println!("{s}");
            } else {
                print!("{}", format_doctor_report(&report));
            }
            Ok(())
        }

        Command::Rollback {
            timestamp,
            list,
            home_dir,
        } => {
            let report = run_rollback(timestamp.as_deref(), list, home_dir.as_deref())?;
            if list {
                if report.available_backups.is_empty() {
                    println!("No backup snapshots found.");
                } else {
                    println!("Available backup snapshots:");
                    for ts in &report.available_backups {
                        println!("  - {ts}");
                    }
                }
            } else {
                if let Some(ref ts) = report.timestamp {
                    println!("Restored backup snapshot: {ts}");
                }
                for path in &report.restored_files {
                    println!("  Restored: {}", display_clean_path(path));
                }
                for path in &report.removed_files {
                    println!("  Removed newly created file: {}", display_clean_path(path));
                }
            }
            Ok(())
        }

        Command::Mcp => {
            let vault_root = resolve_vault_root(cli.vault)?;
            let config = VaultConfig::load(&vault_root)?;
            let server = McpServer::new(config)?;
            server.run_stdio()
        }

        Command::Boot {
            project,
            max_tokens,
            include_unverified,
            json,
        } => {
            let vault_root = resolve_vault_root(cli.vault)?;
            let config = VaultConfig::load(&vault_root)?;
            let sync_status = cached_sync_status(&config);
            let index = VaultIndex::open(config.clone())?;
            let security = SecurityEngine::new();
            let detected_project =
                project
                    .or_else(|| config.default_project.clone())
                    .or_else(|| {
                        std::env::current_dir()
                            .ok()
                            .and_then(|cwd| VaultConfig::detect_project_from_cwd(&cwd))
                    });
            let req = BootRequest {
                project: detected_project,
                max_tokens,
                include_unverified,
            };
            let result = assemble_boot(&config, &index, &security, &req, sync_status)?;
            let _ = record_boot_event(&config.vault_root);
            if json {
                let s = serde_json::to_string_pretty(&result)
                    .map_err(|e| VaultError::Serialization(e.to_string()))?;
                println!("{s}");
            } else {
                println!("{}", result.markdown_brief);
            }
            Ok(())
        }

        Command::Search {
            query,
            project,
            limit,
            include_superseded,
            include_archived,
            json,
        } => {
            let vault_root = resolve_vault_root(cli.vault)?;
            let config = VaultConfig::load(&vault_root)?;
            let index = VaultIndex::open(config)?;
            let _ = index.sync_incremental();
            let req = SearchRequest {
                query,
                project,
                limit,
                include_superseded,
                include_archived,
                trust_filter: None,
            };
            let resp = index.search(&req)?;
            if json {
                let s = serde_json::to_string_pretty(&resp)
                    .map_err(|e| VaultError::Serialization(e.to_string()))?;
                println!("{s}");
            } else if resp.results.is_empty() {
                println!("No results found.");
            } else {
                for (idx, hit) in resp.results.iter().enumerate() {
                    println!(
                        "{}. {} [{} | {} | score={:.3}]",
                        idx + 1,
                        hit.rel_path,
                        hit.status,
                        hit.trust,
                        hit.score
                    );
                    println!("   {} — {}", hit.title, hit.snippet.replace('\n', " "));
                }
                if resp.used_fallback {
                    eprintln!("note: search used linear fallback mode");
                }
            }
            Ok(())
        }

        Command::Read {
            path_or_wikilink,
            max_chars,
            no_frontmatter,
            json,
        } => {
            let vault_root = resolve_vault_root(cli.vault)?;
            let config = VaultConfig::load(&vault_root)?;
            let index = VaultIndex::open(config.clone())?;
            let _ = index.sync_incremental();
            let security = SecurityEngine::new();
            let req = ReadRequest {
                rel_path: path_or_wikilink,
                max_chars,
                include_frontmatter: !no_frontmatter,
            };
            let result = read_note(&config, &index, &security, &req)?;

            if json {
                let s = serde_json::to_string_pretty(&result)
                    .map_err(|e| VaultError::Serialization(e.to_string()))?;
                println!("{s}");
            } else {
                println!("{}", result.content);
            }
            Ok(())
        }

        Command::Append {
            agent,
            kind,
            title,
            body,
            project,
            tags,
            target,
            etag,
            json,
        } => {
            let vault_root = resolve_vault_root(cli.vault)?;
            let config = VaultConfig::load(&vault_root)?;
            let security = SecurityEngine::new();
            let req = AppendRequest {
                agent,
                kind,
                title,
                body,
                project,
                tags,
                target_path: target,
                expected_etag: etag,
            };
            let receipt = append_note(&config, &security, &req)?;
            if let Ok(index) = VaultIndex::open(config) {
                let _ = index.sync_incremental();
            }
            if json {
                let s = serde_json::to_string_pretty(&receipt)
                    .map_err(|e| VaultError::Serialization(e.to_string()))?;
                println!("{s}");
            } else {
                println!("Appended {} (etag={})", receipt.rel_path, receipt.etag);
            }
            Ok(())
        }

        Command::Index { rebuild, json } => {
            let vault_root = resolve_vault_root(cli.vault)?;
            let config = VaultConfig::load(&vault_root)?;
            let index = VaultIndex::open(config)?;
            let stats = if rebuild {
                index.rebuild()?
            } else {
                index.sync_incremental()?
            };
            if json {
                let val = serde_json::json!({
                    "indexed": stats.indexed,
                    "skipped": stats.skipped,
                    "removed": stats.removed,
                    "used_fallback": stats.used_fallback,
                });
                println!(
                    "{}",
                    serde_json::to_string_pretty(&val)
                        .map_err(|e| VaultError::Serialization(e.to_string()))?
                );
            } else {
                println!(
                    "Index complete: indexed={}, skipped={}, removed={}, fallback={}",
                    stats.indexed, stats.skipped, stats.removed, stats.used_fallback
                );
            }
            Ok(())
        }

        Command::Sync { json } => {
            let vault_root = resolve_vault_root(cli.vault)?;
            let config = VaultConfig::load(&vault_root)?;
            let status = sync_vault(&config);
            if json {
                let val = serde_json::json!({ "sync_status": status });
                println!(
                    "{}",
                    serde_json::to_string_pretty(&val)
                        .map_err(|e| VaultError::Serialization(e.to_string()))?
                );
            } else {
                println!("sync_status: {status}");
            }
            Ok(())
        }

        Command::Curate { json } => {
            let vault_root = resolve_vault_root(cli.vault)?;
            let config = VaultConfig::load(&vault_root)?;
            let index = VaultIndex::open(config.clone())?;
            let proposals = run_tier0_curator(&config, &index)?;
            if json {
                let s = serde_json::to_string_pretty(&proposals)
                    .map_err(|e| VaultError::Serialization(e.to_string()))?;
                println!("{s}");
            } else {
                println!("Curated {} proposal(s).", proposals.len());
                for prop in &proposals {
                    let conflict_note = if prop.conflicts_with.is_empty() {
                        String::new()
                    } else {
                        format!(" [conflicts: {}]", prop.conflicts_with.join(", "))
                    };
                    println!(
                        "  - {} [{}] \"{}\" -> {}{}",
                        prop.id, prop.kind, prop.title, prop.target_path, conflict_note
                    );
                }
            }
            Ok(())
        }

        Command::Review { non_interactive } => {
            let vault_root = resolve_vault_root(cli.vault)?;
            let config = VaultConfig::load(&vault_root)?;
            run_review(&config, non_interactive)
        }

        Command::Stats { json } => {
            let vault_root = resolve_vault_root(cli.vault)?;
            let config = VaultConfig::load(&vault_root)?;
            run_stats(&config, json)
        }
    }
}
