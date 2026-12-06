//! Operational lifecycle commands: `init`, `doctor`, and `rollback`.
//!
//! - `init`: scaffolds canonical vault layout, updates `.gitignore` idempotently,
//!   writes `_vaultrelay/config.toml`, snapshots any existing Claude Code / Codex
//!   configs into `<home>/.vaultrelay/backups/<YYYYMMDDTHHMMSSZ>/` with `manifest.json`,
//!   and cleanly merges VaultRelay MCP server & hook entries without clobbering user settings.
//! - `rollback`: lists backups or restores byte-for-byte from a backup snapshot
//!   (removing newly created files that did not exist prior to `init`).
//! - `doctor`: validates vault structure, config, SQLite FTS5 index health, Git sync,
//!   stale `review_after` notes, and outbound secret hygiene with actionable fix hints.
//!
//! Owned in Phase 2 by `coder-workflow`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::config::VaultConfig;
use crate::fs_ops::{atomic_write_bytes, atomic_write_str, compute_etag};
use crate::index::VaultIndex;
use crate::security::SecurityEngine;
use crate::sync::{cached_sync_status, read_cached_sync_state};
use crate::types::{
    LifecycleStatus, SecretScanner, SecuritySeverity, SyncStatus, VaultError, VaultResult,
    CACHE_DIR, CONFIG_REL_PATH, INBOX_DIR, PROPOSALS_DIR,
};

const CANONICAL_DIRS: &[&str] = &[
    "Projects",
    "Decisions",
    "Pitfalls",
    "Journal",
    INBOX_DIR,
    PROPOSALS_DIR,
    CACHE_DIR,
];

const GITIGNORE_CACHE_ENTRY: &str = "_vaultrelay/.cache/";

/// Options for `vaultrelay init`.
#[derive(Debug, Clone)]
pub struct InitOptions {
    pub vault_path: PathBuf,
    pub scope: Option<Vec<String>>,
    pub clients: Vec<String>,
    pub no_hooks: bool,
    pub home_dir: Option<PathBuf>,
}

/// Summary returned after `vaultrelay init`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InitReport {
    pub vault_root: PathBuf,
    pub config_path: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup_dir: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup_timestamp: Option<String>,
    pub modified_client_files: Vec<PathBuf>,
}

/// Single file entry recorded inside `<home>/.vaultrelay/backups/<ts>/manifest.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BackupEntry {
    pub original_path: PathBuf,
    pub existed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup_file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_sha256: Option<String>,
}

/// Snapshot manifest persisted before `init` modifies any client configuration file.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BackupManifest {
    pub timestamp: String,
    pub created_at: DateTime<Utc>,
    pub vault_root: PathBuf,
    pub entries: Vec<BackupEntry>,
}

/// Result returned by `vaultrelay rollback`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RollbackReport {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<String>,
    pub restored_files: Vec<PathBuf>,
    pub removed_files: Vec<PathBuf>,
    pub available_backups: Vec<String>,
}

/// Severity status of a single `vaultrelay doctor` check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DoctorStatus {
    Ok,
    Warn,
    Fail,
}

impl DoctorStatus {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Ok => "OK",
            Self::Warn => "WARN",
            Self::Fail => "FAIL",
        }
    }
}

/// Individual diagnostic item reported by `vaultrelay doctor`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DoctorCheck {
    pub name: String,
    pub status: DoctorStatus,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fix_hint: Option<String>,
}

/// Complete report produced by `vaultrelay doctor`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DoctorReport {
    pub vault_root: PathBuf,
    pub checks: Vec<DoctorCheck>,
}

impl DoctorReport {
    pub fn has_failures(&self) -> bool {
        self.checks.iter().any(|c| c.status == DoctorStatus::Fail)
    }
}

/// Initializes a VaultRelay vault and optionally injects MCP/hook configs for selected clients.
pub fn run_init(opts: &InitOptions) -> VaultResult<InitReport> {
    std::fs::create_dir_all(&opts.vault_path)?;
    let vault_root = opts
        .vault_path
        .canonicalize()
        .unwrap_or_else(|_| opts.vault_path.clone());

    for rel_dir in CANONICAL_DIRS {
        std::fs::create_dir_all(vault_root.join(rel_dir))?;
    }

    ensure_gitignore_cache_entry(&vault_root)?;

    let mut config = VaultConfig::default_for_root(&vault_root);
    if let Some(ref scope_dirs) = opts.scope {
        let mut allow_globs = Vec::new();
        let mut seen = BTreeSet::new();
        for item in scope_dirs {
            let trimmed = item.trim().trim_matches('/');
            if trimmed.is_empty() {
                continue;
            }
            let glob = if trimmed.contains('*') {
                trimmed.to_string()
            } else {
                format!("{trimmed}/**")
            };
            if seen.insert(glob.clone()) {
                allow_globs.push(glob);
            }
        }
        let inbox_glob = format!("{INBOX_DIR}/**");
        if seen.insert(inbox_glob.clone()) {
            allow_globs.push(inbox_glob);
        }
        if !allow_globs.is_empty() {
            config.allow_globs = allow_globs;
        }
    }
    config.save()?;
    let config_path = VaultConfig::config_path(&vault_root);

    let selected_clients = parse_clients(&opts.clients)?;
    let mut backup_dir = None;
    let mut backup_timestamp = None;
    let mut modified_client_files = Vec::new();

    if !selected_clients.is_empty() {
        let home = resolve_home_dir(opts.home_dir.as_deref())?;
        let targets: Vec<(ClientKind, PathBuf, &'static str)> = selected_clients
            .iter()
            .map(|kind| match kind {
                ClientKind::Claude => (
                    ClientKind::Claude,
                    home.join(".claude").join("settings.json"),
                    "claude_settings.json",
                ),
                ClientKind::Codex => (
                    ClientKind::Codex,
                    home.join(".codex").join("config.toml"),
                    "codex_config.toml",
                ),
            })
            .collect();

        // Snapshot all target client files BEFORE editing anything.
        let (ts, snap_dir) = create_backup_snapshot(&home, &vault_root, &targets)?;
        backup_timestamp = Some(ts);
        backup_dir = Some(snap_dir);

        let vault_str = display_clean_path(&vault_root);
        for (kind, path, _) in targets {
            match kind {
                ClientKind::Claude => {
                    inject_claude_config(&path, &vault_str, !opts.no_hooks)?;
                }
                ClientKind::Codex => {
                    inject_codex_config(&path, &vault_str)?;
                }
            }
            modified_client_files.push(path);
        }
    }

    Ok(InitReport {
        vault_root,
        config_path,
        backup_dir,
        backup_timestamp,
        modified_client_files,
    })
}

/// Lists all backup manifests stored under `<home>/.vaultrelay/backups/`, newest first.
pub fn list_backups(home_dir: Option<&Path>) -> VaultResult<Vec<BackupManifest>> {
    let home = resolve_home_dir(home_dir)?;
    let backups_root = backups_root_dir(&home);
    if !backups_root.exists() {
        return Ok(Vec::new());
    }

    let mut manifests = Vec::new();
    for entry in std::fs::read_dir(&backups_root)? {
        let entry = entry?;
        let dir_path = entry.path();
        if !dir_path.is_dir() {
            continue;
        }
        let manifest_path = dir_path.join("manifest.json");
        if !manifest_path.exists() {
            continue;
        }
        let raw = std::fs::read_to_string(&manifest_path)?;
        if let Ok(manifest) = serde_json::from_str::<BackupManifest>(&raw) {
            manifests.push(manifest);
        }
    }

    manifests.sort_by(|a, b| {
        b.created_at
            .cmp(&a.created_at)
            .then_with(|| b.timestamp.cmp(&a.timestamp))
    });
    Ok(manifests)
}

/// Lists backups or restores client configuration files byte-for-byte from a backup snapshot.
pub fn run_rollback(
    timestamp: Option<&str>,
    list_only: bool,
    home_dir: Option<&Path>,
) -> VaultResult<RollbackReport> {
    let home = resolve_home_dir(home_dir)?;
    let manifests = list_backups(Some(&home))?;
    let available_backups: Vec<String> = manifests.iter().map(|m| m.timestamp.clone()).collect();

    if list_only {
        return Ok(RollbackReport {
            timestamp: None,
            restored_files: Vec::new(),
            removed_files: Vec::new(),
            available_backups,
        });
    }

    let selected = match timestamp {
        Some(ts) => {
            if ts.contains('/') || ts.contains('\\') || ts.contains("..") {
                return Err(VaultError::InvalidPath(format!(
                    "invalid backup timestamp: '{ts}'"
                )));
            }
            manifests
                .into_iter()
                .find(|m| m.timestamp == ts)
                .ok_or_else(|| VaultError::NotFound(format!("backup snapshot '{ts}' not found")))?
        }
        None => manifests.into_iter().next().ok_or_else(|| {
            VaultError::NotFound(format!(
                "no backup snapshots found under {}",
                backups_root_dir(&home).display()
            ))
        })?,
    };

    let backup_dir = backups_root_dir(&home).join(&selected.timestamp);
    let mut restored_files = Vec::new();
    let mut removed_files = Vec::new();

    for entry in &selected.entries {
        if entry.existed {
            let backup_name = entry.backup_file.as_deref().ok_or_else(|| {
                VaultError::Config(format!(
                    "backup manifest entry missing backup_file for {}",
                    entry.original_path.display()
                ))
            })?;
            let backup_path = backup_dir.join(backup_name);
            let raw_bytes = std::fs::read(&backup_path)?;
            if let Some(expected_hash) = &entry.original_sha256 {
                let actual_hash = compute_etag(&raw_bytes);
                if &actual_hash != expected_hash {
                    return Err(VaultError::Config(format!(
                        "backup integrity mismatch for '{}': expected {expected_hash}, got {actual_hash}",
                        backup_path.display()
                    )));
                }
            }
            atomic_write_bytes(&entry.original_path, &raw_bytes)?;
            restored_files.push(entry.original_path.clone());
        } else if entry.original_path.exists() {
            std::fs::remove_file(&entry.original_path)?;
            removed_files.push(entry.original_path.clone());
        }
    }

    Ok(RollbackReport {
        timestamp: Some(selected.timestamp),
        restored_files,
        removed_files,
        available_backups,
    })
}

/// Runs diagnostic health checks across vault structure, config, FTS5 index,
/// Git sync state, stale `review_after` notes, and secret scan hygiene.
pub fn run_doctor(vault_root: &Path, home_dir: Option<&Path>) -> VaultResult<DoctorReport> {
    let mut checks = Vec::new();
    let vault_str = display_clean_path(vault_root);

    // 1. Vault structure & .gitignore check
    let mut missing_dirs = Vec::new();
    for rel_dir in CANONICAL_DIRS {
        if !vault_root.join(rel_dir).is_dir() {
            missing_dirs.push(*rel_dir);
        }
    }
    let gitignore_has_cache = std::fs::read_to_string(vault_root.join(".gitignore"))
        .map(|raw| raw.lines().any(|line| line.trim() == GITIGNORE_CACHE_ENTRY))
        .unwrap_or(false);

    if missing_dirs.is_empty() && gitignore_has_cache {
        checks.push(DoctorCheck {
            name: "vault_structure".to_string(),
            status: DoctorStatus::Ok,
            message: "canonical folders and .gitignore cache exclusion present".to_string(),
            fix_hint: None,
        });
    } else {
        let mut issues = Vec::new();
        if !missing_dirs.is_empty() {
            issues.push(format!("missing directories: {}", missing_dirs.join(", ")));
        }
        if !gitignore_has_cache {
            issues.push(format!(".gitignore missing '{GITIGNORE_CACHE_ENTRY}'"));
        }
        checks.push(DoctorCheck {
            name: "vault_structure".to_string(),
            status: DoctorStatus::Warn,
            message: issues.join("; "),
            fix_hint: Some(format!("vaultrelay init \"{vault_str}\"")),
        });
    }

    // 2. Config validity
    let config = match VaultConfig::load(vault_root) {
        Ok(cfg) => {
            if cfg.allow_globs.is_empty() {
                checks.push(DoctorCheck {
                    name: "config".to_string(),
                    status: DoctorStatus::Warn,
                    message: format!("{CONFIG_REL_PATH} loaded but allow_globs is empty"),
                    fix_hint: Some(format!("vaultrelay init \"{vault_str}\"")),
                });
            } else {
                checks.push(DoctorCheck {
                    name: "config".to_string(),
                    status: DoctorStatus::Ok,
                    message: format!(
                        "{CONFIG_REL_PATH} valid ({} allow globs, {} deny globs, max_boot_tokens={})",
                        cfg.allow_globs.len(),
                        cfg.deny_globs.len(),
                        cfg.max_boot_tokens
                    ),
                    fix_hint: None,
                });
            }
            Some(cfg)
        }
        Err(err) => {
            checks.push(DoctorCheck {
                name: "config".to_string(),
                status: DoctorStatus::Fail,
                message: format!("failed to load {CONFIG_REL_PATH}: {err}"),
                fix_hint: Some(format!("vaultrelay init \"{vault_str}\"")),
            });
            None
        }
    };

    // 3. SQLite FTS5 index health & 4. Git sync & 5. Stale notes & 6. Secret scan
    if let Some(cfg) = config {
        match VaultIndex::open(cfg.clone()) {
            Ok(index) => {
                match index.sync_incremental() {
                    Ok(stats) if !stats.used_fallback => {
                        checks.push(DoctorCheck {
                            name: "sqlite_fts5".to_string(),
                            status: DoctorStatus::Ok,
                            message: format!(
                                "SQLite FTS5 index healthy (indexed={}, skipped={}, removed={})",
                                stats.indexed, stats.skipped, stats.removed
                            ),
                            fix_hint: None,
                        });
                    }
                    Ok(_) => {
                        checks.push(DoctorCheck {
                            name: "sqlite_fts5".to_string(),
                            status: DoctorStatus::Warn,
                            message: "SQLite FTS5 index degraded (running in linear fallback mode)"
                                .to_string(),
                            fix_hint: Some(format!(
                                "vaultrelay index --rebuild --vault \"{vault_str}\""
                            )),
                        });
                    }
                    Err(err) => {
                        checks.push(DoctorCheck {
                            name: "sqlite_fts5".to_string(),
                            status: DoctorStatus::Fail,
                            message: format!("SQLite FTS5 index error: {err}"),
                            fix_hint: Some(format!(
                                "vaultrelay index --rebuild --vault \"{vault_str}\""
                            )),
                        });
                    }
                }

                // 5. Stale `review_after` check
                let today = Utc::now().date_naive();
                match index.load_all_documents() {
                    Ok(docs) => {
                        let stale: Vec<String> = docs
                            .iter()
                            .filter(|doc| doc.frontmatter.status == LifecycleStatus::Active)
                            .filter(|doc| {
                                doc.frontmatter
                                    .review_after
                                    .map(|d| d < today)
                                    .unwrap_or(false)
                            })
                            .map(|doc| doc.rel_path.clone())
                            .collect();

                        if stale.is_empty() {
                            checks.push(DoctorCheck {
                                name: "stale_notes".to_string(),
                                status: DoctorStatus::Ok,
                                message: "no active notes past review_after date".to_string(),
                                fix_hint: None,
                            });
                        } else {
                            let sample =
                                stale.iter().take(5).cloned().collect::<Vec<_>>().join(", ");
                            checks.push(DoctorCheck {
                                name: "stale_notes".to_string(),
                                status: DoctorStatus::Warn,
                                message: format!(
                                    "{} active note(s) past review_after: {}",
                                    stale.len(),
                                    sample
                                ),
                                fix_hint: Some(
                                    "Review stale notes and update `review_after` or mark `status: archived`/`superseded`."
                                        .to_string(),
                                ),
                            });
                        }
                    }
                    Err(err) => {
                        checks.push(DoctorCheck {
                            name: "stale_notes".to_string(),
                            status: DoctorStatus::Warn,
                            message: format!("unable to inspect notes for review_after: {err}"),
                            fix_hint: Some(format!(
                                "vaultrelay index --rebuild --vault \"{vault_str}\""
                            )),
                        });
                    }
                }
            }
            Err(err) => {
                checks.push(DoctorCheck {
                    name: "sqlite_fts5".to_string(),
                    status: DoctorStatus::Fail,
                    message: format!("failed to open index: {err}"),
                    fix_hint: Some(format!(
                        "vaultrelay index --rebuild --vault \"{vault_str}\""
                    )),
                });
            }
        }

        // 4. Git sync / credential check (non-blocking cached state)
        let sync_status = cached_sync_status(&cfg);
        let sync_detail = read_cached_sync_state(&cfg)
            .and_then(|s| s.detail)
            .unwrap_or_default();
        match sync_status {
            SyncStatus::Synced => checks.push(DoctorCheck {
                name: "git_sync".to_string(),
                status: DoctorStatus::Ok,
                message: "Git sync status: synced".to_string(),
                fix_hint: None,
            }),
            SyncStatus::Disabled => checks.push(DoctorCheck {
                name: "git_sync".to_string(),
                status: DoctorStatus::Ok,
                message: "Git sync is disabled in config".to_string(),
                fix_hint: None,
            }),
            SyncStatus::NotGitRepo => checks.push(DoctorCheck {
                name: "git_sync".to_string(),
                status: DoctorStatus::Warn,
                message: "Vault is not a Git repository (sync inactive)".to_string(),
                fix_hint: Some(format!("git -C \"{vault_str}\" init")),
            }),
            SyncStatus::OfflineQueued => checks.push(DoctorCheck {
                name: "git_sync".to_string(),
                status: DoctorStatus::Warn,
                message: if sync_detail.is_empty() {
                    "Git sync offline/queued (last sync did not complete)".to_string()
                } else {
                    format!("Git sync offline/queued: {sync_detail}")
                },
                fix_hint: Some(format!("vaultrelay sync --vault \"{vault_str}\"")),
            }),
            SyncStatus::CredentialError => checks.push(DoctorCheck {
                name: "git_sync".to_string(),
                status: DoctorStatus::Fail,
                message: if sync_detail.is_empty() {
                    "Git credential or SSH authentication error".to_string()
                } else {
                    format!("Git credential error: {sync_detail}")
                },
                fix_hint: Some(
                    "Verify SSH key / Git credential helper (`ssh -T git@...` or `git credential-manager`), then run `vaultrelay sync`."
                        .to_string(),
                ),
            }),
        }

        // 6. Secret scan sanity over allowlisted Markdown files (never leaks raw secrets).
        let security = SecurityEngine::new();
        match cfg.list_allowlisted_markdown_files() {
            Ok(files) => {
                let mut flagged: Vec<String> = Vec::new();
                for (rel_path, abs_path) in &files {
                    if let Ok(raw) = std::fs::read_to_string(abs_path) {
                        let findings = security.scan_secrets(&raw);
                        let blocking: Vec<&str> = findings
                            .iter()
                            .filter(|f| f.severity == SecuritySeverity::Block)
                            .map(|f| f.rule_id.as_str())
                            .collect();
                        if !blocking.is_empty() {
                            flagged.push(format!("{rel_path} ({})", blocking.join(",")));
                        }
                    }
                }
                if flagged.is_empty() {
                    checks.push(DoctorCheck {
                        name: "secret_scan".to_string(),
                        status: DoctorStatus::Ok,
                        message: format!(
                            "scanned {} allowlisted markdown file(s); 0 secrets detected",
                            files.len()
                        ),
                        fix_hint: None,
                    });
                } else {
                    checks.push(DoctorCheck {
                        name: "secret_scan".to_string(),
                        status: DoctorStatus::Fail,
                        message: format!(
                            "potential secret(s) detected in {} file(s): {}",
                            flagged.len(),
                            flagged.iter().take(5).cloned().collect::<Vec<_>>().join("; ")
                        ),
                        fix_hint: Some(
                            "Remove exposed secrets from the flagged files immediately and rotate affected credentials."
                                .to_string(),
                        ),
                    });
                }
            }
            Err(err) => {
                checks.push(DoctorCheck {
                    name: "secret_scan".to_string(),
                    status: DoctorStatus::Warn,
                    message: format!("unable to list allowlisted markdown files: {err}"),
                    fix_hint: None,
                });
            }
        }
    }

    // 7. Backup snapshots visibility
    if let Ok(backups) = list_backups(home_dir) {
        checks.push(DoctorCheck {
            name: "client_backups".to_string(),
            status: DoctorStatus::Ok,
            message: format!(
                "{} client config rollback snapshot(s) available",
                backups.len()
            ),
            fix_hint: None,
        });
    }

    Ok(DoctorReport {
        vault_root: vault_root.to_path_buf(),
        checks,
    })
}

/// Formats a `DoctorReport` for human-readable CLI output.
pub fn format_doctor_report(report: &DoctorReport) -> String {
    let mut out = format!(
        "VaultRelay Doctor ({})\n",
        display_clean_path(&report.vault_root)
    );
    for check in &report.checks {
        out.push_str(&format!(
            "  [{}] {}: {}\n",
            check.status.label(),
            check.name,
            check.message
        ));
        if let Some(ref hint) = check.fix_hint {
            out.push_str(&format!("         Fix: {hint}\n"));
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum ClientKind {
    Claude,
    Codex,
}

fn parse_clients(clients: &[String]) -> VaultResult<Vec<ClientKind>> {
    let mut set = BTreeSet::new();
    for raw in clients {
        for part in raw.split(',') {
            let norm = part.trim().to_ascii_lowercase();
            if norm.is_empty() || norm == "none" {
                continue;
            }
            match norm.as_str() {
                "claude" | "claude-code" | "claudecode" => {
                    set.insert(ClientKind::Claude);
                }
                "codex" => {
                    set.insert(ClientKind::Codex);
                }
                other => {
                    return Err(VaultError::Config(format!(
                        "unsupported client '{other}' (expected: claude, codex, or none)"
                    )));
                }
            }
        }
    }
    Ok(set.into_iter().collect())
}

fn resolve_home_dir(override_dir: Option<&Path>) -> VaultResult<PathBuf> {
    if let Some(dir) = override_dir {
        return Ok(dir.to_path_buf());
    }
    dirs::home_dir().ok_or_else(|| {
        VaultError::Config("could not determine home directory; pass --home-dir <path>".to_string())
    })
}

fn backups_root_dir(home: &Path) -> PathBuf {
    home.join(".vaultrelay").join("backups")
}

fn ensure_gitignore_cache_entry(vault_root: &Path) -> VaultResult<()> {
    let gitignore_path = vault_root.join(".gitignore");
    let existing = if gitignore_path.exists() {
        std::fs::read_to_string(&gitignore_path)?
    } else {
        String::new()
    };

    if existing
        .lines()
        .any(|line| line.trim() == GITIGNORE_CACHE_ENTRY)
    {
        return Ok(());
    }

    let mut updated = existing;
    if !updated.is_empty() && !updated.ends_with('\n') {
        updated.push('\n');
    }
    updated.push_str(GITIGNORE_CACHE_ENTRY);
    updated.push('\n');
    atomic_write_str(&gitignore_path, &updated)
}

fn create_backup_snapshot(
    home: &Path,
    vault_root: &Path,
    targets: &[(ClientKind, PathBuf, &'static str)],
) -> VaultResult<(String, PathBuf)> {
    let now = Utc::now();
    let base_ts = now.format("%Y%m%dT%H%M%SZ").to_string();
    let root = backups_root_dir(home);
    std::fs::create_dir_all(&root)?;

    let mut timestamp = base_ts.clone();
    let mut snap_dir = root.join(&timestamp);
    let mut suffix = 1u32;
    while snap_dir.exists() {
        timestamp = format!("{base_ts}_{suffix}");
        snap_dir = root.join(&timestamp);
        suffix += 1;
    }
    std::fs::create_dir_all(&snap_dir)?;

    let mut entries = Vec::with_capacity(targets.len());
    for (_, path, backup_name) in targets {
        if path.exists() {
            let raw_bytes = std::fs::read(path)?;
            let sha = compute_etag(&raw_bytes);
            atomic_write_bytes(&snap_dir.join(backup_name), &raw_bytes)?;
            entries.push(BackupEntry {
                original_path: path.clone(),
                existed: true,
                backup_file: Some((*backup_name).to_string()),
                original_sha256: Some(sha),
            });
        } else {
            entries.push(BackupEntry {
                original_path: path.clone(),
                existed: false,
                backup_file: None,
                original_sha256: None,
            });
        }
    }

    let manifest = BackupManifest {
        timestamp: timestamp.clone(),
        created_at: now,
        vault_root: vault_root.to_path_buf(),
        entries,
    };
    let manifest_json = serde_json::to_string_pretty(&manifest)
        .map_err(|e| VaultError::Serialization(format!("serialize backup manifest: {e}")))?;
    atomic_write_str(&snap_dir.join("manifest.json"), &manifest_json)?;

    Ok((timestamp, snap_dir))
}

fn inject_claude_config(path: &Path, vault_str: &str, include_hooks: bool) -> VaultResult<()> {
    let mut root = if path.exists() {
        let raw = std::fs::read_to_string(path)?;
        if raw.trim().is_empty() {
            serde_json::json!({})
        } else {
            serde_json::from_str::<serde_json::Value>(&raw).map_err(|e| {
                VaultError::Config(format!(
                    "existing Claude config '{}' is not valid JSON: {e}",
                    path.display()
                ))
            })?
        }
    } else {
        serde_json::json!({})
    };

    let root_obj = root.as_object_mut().ok_or_else(|| {
        VaultError::Config(format!(
            "existing Claude config '{}' must be a JSON object",
            path.display()
        ))
    })?;

    // Merge `mcpServers.vaultrelay` without clobbering sibling servers.
    let mcp_entry = root_obj
        .entry("mcpServers".to_string())
        .or_insert_with(|| serde_json::json!({}));
    let mcp_obj = mcp_entry.as_object_mut().ok_or_else(|| {
        VaultError::Config("Claude settings `mcpServers` is not a JSON object".to_string())
    })?;
    mcp_obj.insert(
        "vaultrelay".to_string(),
        serde_json::json!({
            "command": "vaultrelay",
            "args": ["mcp", "--vault", vault_str]
        }),
    );

    if include_hooks {
        let hooks_entry = root_obj
            .entry("hooks".to_string())
            .or_insert_with(|| serde_json::json!({}));
        let hooks_obj = hooks_entry.as_object_mut().ok_or_else(|| {
            VaultError::Config("Claude settings `hooks` is not a JSON object".to_string())
        })?;

        let hook_specs = [
            (
                "SessionStart",
                format!("vaultrelay boot --vault \"{vault_str}\""),
            ),
            (
                "PreCompact",
                format!("vaultrelay boot --vault \"{vault_str}\" --max-tokens 600"),
            ),
            ("Stop", format!("vaultrelay sync --vault \"{vault_str}\"")),
        ];

        for (event_name, cmd) in hook_specs {
            let list_val = hooks_obj
                .entry(event_name.to_string())
                .or_insert_with(|| serde_json::json!([]));
            let list = list_val.as_array_mut().ok_or_else(|| {
                VaultError::Config(format!(
                    "Claude settings `hooks.{event_name}` is not a JSON array"
                ))
            })?;

            // Remove any prior vaultrelay entry so repeated `init` stays idempotent
            // while preserving all unrelated user hooks untouched.
            list.retain(|item| !is_vaultrelay_hook_entry(item));
            list.push(serde_json::json!({
                "matcher": "",
                "hooks": [{
                    "type": "command",
                    "command": cmd
                }]
            }));
        }
    }

    let formatted = serde_json::to_string_pretty(&root)
        .map_err(|e| VaultError::Serialization(format!("serialize Claude config: {e}")))?;
    atomic_write_str(path, &format!("{formatted}\n"))
}

fn is_vaultrelay_hook_entry(item: &serde_json::Value) -> bool {
    item.get("hooks")
        .and_then(|h| h.as_array())
        .map(|arr| {
            arr.iter().any(|entry| {
                entry
                    .get("command")
                    .and_then(|c| c.as_str())
                    .map(|c| c.starts_with("vaultrelay "))
                    .unwrap_or(false)
            })
        })
        .unwrap_or(false)
}

fn inject_codex_config(path: &Path, vault_str: &str) -> VaultResult<()> {
    let mut table = if path.exists() {
        let raw = std::fs::read_to_string(path)?;
        if raw.trim().is_empty() {
            toml::map::Map::new()
        } else {
            raw.parse::<toml::Table>().map_err(|e| {
                VaultError::Config(format!(
                    "existing Codex config '{}' is not valid TOML: {e}",
                    path.display()
                ))
            })?
        }
    } else {
        toml::map::Map::new()
    };

    let mcp_servers = table
        .entry("mcp_servers".to_string())
        .or_insert_with(|| toml::Value::Table(toml::map::Map::new()));
    let mcp_table = mcp_servers.as_table_mut().ok_or_else(|| {
        VaultError::Config("Codex config `mcp_servers` is not a TOML table".to_string())
    })?;

    let mut vr_table = toml::map::Map::new();
    vr_table.insert(
        "command".to_string(),
        toml::Value::String("vaultrelay".to_string()),
    );
    vr_table.insert(
        "args".to_string(),
        toml::Value::Array(vec![
            toml::Value::String("mcp".to_string()),
            toml::Value::String("--vault".to_string()),
            toml::Value::String(vault_str.to_string()),
        ]),
    );
    mcp_table.insert("vaultrelay".to_string(), toml::Value::Table(vr_table));

    let rendered = toml::to_string_pretty(&table)
        .map_err(|e| VaultError::Serialization(format!("serialize Codex config: {e}")))?;
    atomic_write_str(path, &rendered)
}

/// Strips Windows extended-length `\\?\` prefix for cleaner user-facing config paths.
pub(crate) fn display_clean_path(path: &Path) -> String {
    let s = path.to_string_lossy();
    s.strip_prefix(r"\\?\").unwrap_or(&s).to_string()
}
