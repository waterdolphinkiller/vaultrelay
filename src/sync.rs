//! Non-blocking Git synchronization (`GIT_TERMINAL_PROMPT=0`, hard subprocess timeout).
//! Never runs `git commit` inside MCP request handlers.
//!
//! Owned in Phase 2 by `coder-workflow`.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::config::VaultConfig;
use crate::fs_ops::atomic_write_str;
use crate::types::{SyncProvider, SyncStatus, VaultError, VaultResult, CACHE_DIR};

const SYNC_STATE_FILENAME: &str = "sync_state.json";
const COMMIT_TIMEOUT_SECS: u64 = 10;

/// Cached sync state persisted in `_vaultrelay/.cache/sync_state.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SyncState {
    pub status: SyncStatus,
    pub updated_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Non-blocking Git sync provider implementing the frozen `SyncProvider` trait.
#[derive(Debug, Clone)]
pub struct GitSync {
    config: VaultConfig,
}

impl GitSync {
    pub fn new(config: VaultConfig) -> Self {
        Self { config }
    }
}

impl SyncProvider for GitSync {
    fn sync_pull(&self) -> SyncStatus {
        sync_vault(&self.config)
    }

    fn sync_status(&self) -> SyncStatus {
        cached_sync_status(&self.config)
    }
}

/// Path to the cached sync state JSON file (`_vaultrelay/.cache/sync_state.json`).
pub fn sync_state_path(vault_root: &Path) -> PathBuf {
    vault_root.join(CACHE_DIR).join(SYNC_STATE_FILENAME)
}

/// Fast (<1ms) read of cached sync state for `vault_boot` and agent hooks.
///
/// Never spawns a subprocess or performs network I/O.
pub fn cached_sync_status(config: &VaultConfig) -> SyncStatus {
    if !config.sync_enabled {
        return SyncStatus::Disabled;
    }
    let git_dir = config.vault_root.join(".git");
    if !git_dir.exists() {
        return SyncStatus::NotGitRepo;
    }

    let state_path = sync_state_path(&config.vault_root);
    if let Ok(raw) = std::fs::read_to_string(&state_path) {
        if let Ok(state) = serde_json::from_str::<SyncState>(&raw) {
            return state.status;
        }
    }

    // No cached sync state yet: inspect local `.git/config` quickly without spawning git.
    let git_config_path = git_dir.join("config");
    if let Ok(cfg) = std::fs::read_to_string(git_config_path) {
        if cfg.contains("[remote \"") {
            return SyncStatus::OfflineQueued;
        }
        return SyncStatus::Synced;
    }

    SyncStatus::OfflineQueued
}

/// Reads the full cached `SyncState` if present and valid.
pub fn read_cached_sync_state(config: &VaultConfig) -> Option<SyncState> {
    let raw = std::fs::read_to_string(sync_state_path(&config.vault_root)).ok()?;
    serde_json::from_str::<SyncState>(&raw).ok()
}

/// Performs non-blocking Git pull/push synchronization with hard timeout and
/// automatic failure degradation. Never hangs on credentials or offline networks.
pub fn sync_vault(config: &VaultConfig) -> SyncStatus {
    if !config.sync_enabled {
        persist_sync_state(
            &config.vault_root,
            SyncStatus::Disabled,
            Some("sync disabled in config".to_string()),
        );
        return SyncStatus::Disabled;
    }

    let git_dir = config.vault_root.join(".git");
    if !git_dir.exists() {
        persist_sync_state(
            &config.vault_root,
            SyncStatus::NotGitRepo,
            Some("vault root has no .git directory".to_string()),
        );
        return SyncStatus::NotGitRepo;
    }

    let timeout = Duration::from_secs(config.sync_timeout_secs.max(1));

    // Check whether any remote is configured.
    let remotes_out = match run_git_with_timeout(&config.vault_root, &["remote"], timeout) {
        Ok(out) => out,
        Err(GitRunError::Timeout) => {
            let status = SyncStatus::OfflineQueued;
            persist_sync_state(
                &config.vault_root,
                status,
                Some("git remote check timed out".to_string()),
            );
            return status;
        }
        Err(GitRunError::Spawn(msg)) => {
            let status = SyncStatus::OfflineQueued;
            persist_sync_state(&config.vault_root, status, Some(msg));
            return status;
        }
    };

    if !remotes_out.status.success() {
        let status = classify_git_error(&remotes_out.combined_output());
        persist_sync_state(
            &config.vault_root,
            status,
            Some(truncate_detail(&remotes_out.combined_output())),
        );
        return status;
    }

    let remotes: Vec<&str> = remotes_out
        .stdout
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();

    if remotes.is_empty() {
        persist_sync_state(
            &config.vault_root,
            SyncStatus::Synced,
            Some("local-only git repo (no remote configured)".to_string()),
        );
        return SyncStatus::Synced;
    }

    // Attempt `git pull --rebase --autostash`.
    let pull_res = run_git_with_timeout(
        &config.vault_root,
        &["pull", "--rebase", "--autostash"],
        timeout,
    );

    let (status, detail) = match pull_res {
        Err(GitRunError::Timeout) => (
            SyncStatus::OfflineQueued,
            Some(format!("git pull timed out after {}s", timeout.as_secs())),
        ),
        Err(GitRunError::Spawn(msg)) => (SyncStatus::OfflineQueued, Some(msg)),
        Ok(pull_out) if !pull_out.status.success() => {
            let combined = pull_out.combined_output();
            let lower = combined.to_ascii_lowercase();

            // If rebase left a conflict state, abort cleanly so the vault stays usable.
            if git_dir.join("rebase-merge").exists() || git_dir.join("rebase-apply").exists() {
                let _ = run_git_with_timeout(
                    &config.vault_root,
                    &["rebase", "--abort"],
                    Duration::from_secs(3),
                );
            }

            if lower.contains("no tracking information")
                || lower.contains("there is no tracking information")
                || lower.contains("couldn't find remote ref")
                || lower.contains("you asked to pull from the remote")
            {
                // Probe remote reachability/credentials with `git ls-remote --heads <remote>`.
                let primary_remote = remotes[0];
                match run_git_with_timeout(
                    &config.vault_root,
                    &["ls-remote", "--heads", primary_remote],
                    timeout,
                ) {
                    Ok(probe) if probe.status.success() => (
                        SyncStatus::Synced,
                        Some("remote reachable; branch has no upstream tracking".to_string()),
                    ),
                    Ok(probe) => {
                        let probe_out = probe.combined_output();
                        (
                            classify_git_error(&probe_out),
                            Some(truncate_detail(&probe_out)),
                        )
                    }
                    Err(GitRunError::Timeout) => (
                        SyncStatus::OfflineQueued,
                        Some(format!(
                            "git remote probe timed out after {}s",
                            timeout.as_secs()
                        )),
                    ),
                    Err(GitRunError::Spawn(msg)) => (SyncStatus::OfflineQueued, Some(msg)),
                }
            } else {
                (
                    classify_git_error(&combined),
                    Some(truncate_detail(&combined)),
                )
            }
        }
        Ok(_) => {
            // Pull succeeded; push only if there are local commits ahead of upstream.
            if has_commits_ahead(&config.vault_root, timeout) {
                match run_git_with_timeout(&config.vault_root, &["push"], timeout) {
                    Ok(push_out) if push_out.status.success() => {
                        (SyncStatus::Synced, Some("pulled and pushed".to_string()))
                    }
                    Ok(push_out) => {
                        let combined = push_out.combined_output();
                        (
                            classify_git_error(&combined),
                            Some(truncate_detail(&combined)),
                        )
                    }
                    Err(GitRunError::Timeout) => (
                        SyncStatus::OfflineQueued,
                        Some(format!("git push timed out after {}s", timeout.as_secs())),
                    ),
                    Err(GitRunError::Spawn(msg)) => (SyncStatus::OfflineQueued, Some(msg)),
                }
            } else {
                (SyncStatus::Synced, Some("up to date".to_string()))
            }
        }
    };

    persist_sync_state(&config.vault_root, status, detail);
    status
}

/// Stages and commits explicitly promoted/superseded files after human approval.
///
/// MUST ONLY be called from human-confirmed workflows (`review` / `approve_proposal`),
/// NEVER from MCP request handlers.
pub fn commit_promoted_files(
    vault_root: &Path,
    rel_paths: &[String],
    message: &str,
) -> VaultResult<()> {
    if rel_paths.is_empty() {
        return Ok(());
    }
    if !vault_root.join(".git").exists() {
        return Err(VaultError::Sync(format!(
            "cannot commit: '{}' is not a git repository",
            vault_root.display()
        )));
    }

    let timeout = Duration::from_secs(COMMIT_TIMEOUT_SECS);

    let mut add_args: Vec<&str> = Vec::with_capacity(rel_paths.len() + 2);
    add_args.push("add");
    add_args.push("--");
    for path in rel_paths {
        add_args.push(path.as_str());
    }

    let add_out = run_git_with_timeout(vault_root, &add_args, timeout)
        .map_err(|e| VaultError::Sync(format!("git add failed: {e}")))?;
    if !add_out.status.success() {
        return Err(VaultError::Sync(format!(
            "git add failed: {}",
            truncate_detail(&add_out.combined_output())
        )));
    }

    // Check if there are actually staged changes before committing.
    let diff_out = run_git_with_timeout(vault_root, &["diff", "--cached", "--quiet"], timeout)
        .map_err(|e| VaultError::Sync(format!("git diff --cached failed: {e}")))?;
    if diff_out.status.success() {
        // Exit code 0 means nothing is staged; treat as no-op.
        return Ok(());
    }

    let commit_out = run_git_with_timeout(vault_root, &["commit", "-m", message], timeout)
        .map_err(|e| VaultError::Sync(format!("git commit failed: {e}")))?;
    if commit_out.status.success() {
        return Ok(());
    }

    let first_err = commit_out.combined_output();
    if is_signing_error(&first_err) {
        let retry_out = run_git_with_timeout(
            vault_root,
            &["commit", "--no-gpg-sign", "-m", message],
            timeout,
        )
        .map_err(|e| VaultError::Sync(format!("git commit --no-gpg-sign failed: {e}")))?;
        if retry_out.status.success() {
            return Ok(());
        }
        return Err(VaultError::Sync(format!(
            "git commit --no-gpg-sign failed: {}",
            truncate_detail(&retry_out.combined_output())
        )));
    }

    Err(VaultError::Sync(format!(
        "git commit failed: {}",
        truncate_detail(&first_err)
    )))
}

fn has_commits_ahead(vault_root: &Path, timeout: Duration) -> bool {
    match run_git_with_timeout(vault_root, &["rev-list", "--count", "@{u}..HEAD"], timeout) {
        Ok(out) if out.status.success() => out
            .stdout
            .trim()
            .parse::<u64>()
            .map(|count| count > 0)
            .unwrap_or(false),
        _ => false,
    }
}

fn persist_sync_state(vault_root: &Path, status: SyncStatus, detail: Option<String>) {
    let state = SyncState {
        status,
        updated_at: Utc::now(),
        detail,
    };
    let path = sync_state_path(vault_root);
    if let Ok(json) = serde_json::to_string_pretty(&state) {
        let _ = atomic_write_str(&path, &json);
    }
}

fn is_signing_error(output: &str) -> bool {
    let lower = output.to_ascii_lowercase();
    lower.contains("gpg")
        || lower.contains("ssh-keygen")
        || lower.contains("failed to sign")
        || lower.contains("signing failed")
        || lower.contains("gpg.ssh")
}

/// Maps git command stderr/stdout to `CredentialError` vs `OfflineQueued`.
pub(crate) fn classify_git_error(output: &str) -> SyncStatus {
    let lower = output.to_ascii_lowercase();

    let is_cred = lower.contains("authentication failed")
        || lower.contains("could not read username")
        || lower.contains("could not read password")
        || lower.contains("terminal prompts disabled")
        || lower.contains("permission denied (publickey")
        || lower.contains("permission denied (keyboard-interactive")
        || lower.contains("host key verification failed")
        || lower.contains("invalid username or password")
        || lower.contains("bad credentials")
        || lower.contains("returned error: 401")
        || lower.contains("returned error: 403")
        || lower.contains("support for password authentication was removed")
        || lower.contains("access denied")
        || lower.contains("denied to ")
        || (lower.contains("credential") && lower.contains("fail"))
        || (lower.contains("publickey") && lower.contains("denied"));

    if is_cred {
        SyncStatus::CredentialError
    } else {
        SyncStatus::OfflineQueued
    }
}

fn truncate_detail(s: &str) -> String {
    let trimmed = s.trim();
    const MAX_LEN: usize = 300;
    if trimmed.chars().count() <= MAX_LEN {
        trimmed.to_string()
    } else {
        let prefix: String = trimmed.chars().take(MAX_LEN).collect();
        format!("{prefix}...")
    }
}

#[derive(Debug)]
struct GitOutput {
    status: ExitStatus,
    stdout: String,
    stderr: String,
}

impl GitOutput {
    fn combined_output(&self) -> String {
        if self.stderr.trim().is_empty() {
            self.stdout.clone()
        } else if self.stdout.trim().is_empty() {
            self.stderr.clone()
        } else {
            format!("{}\n{}", self.stderr.trim(), self.stdout.trim())
        }
    }
}

#[derive(Debug)]
enum GitRunError {
    Timeout,
    Spawn(String),
}

impl std::fmt::Display for GitRunError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Timeout => write!(f, "subprocess timed out"),
            Self::Spawn(msg) => write!(f, "{msg}"),
        }
    }
}

fn run_git_with_timeout(
    vault_root: &Path,
    args: &[&str],
    timeout: Duration,
) -> Result<GitOutput, GitRunError> {
    let mut child = Command::new("git")
        .current_dir(vault_root)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        .env(
            "GIT_SSH_COMMAND",
            "ssh -o BatchMode=yes -o ConnectTimeout=4",
        )
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| GitRunError::Spawn(format!("failed to spawn git: {e}")))?;

    let mut stdout_pipe = child.stdout.take();
    let mut stderr_pipe = child.stderr.take();

    let stdout_handle = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut pipe) = stdout_pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        String::from_utf8_lossy(&buf).into_owned()
    });

    let stderr_handle = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut pipe) = stderr_pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        String::from_utf8_lossy(&buf).into_owned()
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    // Detach pipe reader threads on timeout so a lingering grandchild
                    // process holding inherited handles on Windows can never block return.
                    drop(stdout_handle);
                    drop(stderr_handle);
                    return Err(GitRunError::Timeout);
                }
                thread::sleep(Duration::from_millis(20));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                drop(stdout_handle);
                drop(stderr_handle);
                return Err(GitRunError::Spawn(format!("failed waiting on git: {e}")));
            }
        }
    };

    let stdout = stdout_handle.join().unwrap_or_default();
    let stderr = stderr_handle.join().unwrap_or_default();

    Ok(GitOutput {
        status,
        stdout,
        stderr,
    })
}

#[cfg(test)]
mod tests {
    use super::classify_git_error;
    use crate::types::SyncStatus;

    #[test]
    fn classify_git_error_distinguishes_credentials_from_offline() {
        assert_eq!(
            classify_git_error("fatal: could not read Username for 'https://github.com': terminal prompts disabled"),
            SyncStatus::CredentialError
        );
        assert_eq!(
            classify_git_error("git@github.com: Permission denied (publickey).\nfatal: Could not read from remote repository."),
            SyncStatus::CredentialError
        );
        assert_eq!(
            classify_git_error("remote: Invalid username or password.\nfatal: Authentication failed for 'https://example.com/repo.git'"),
            SyncStatus::CredentialError
        );
        assert_eq!(
            classify_git_error("fatal: unable to access 'https://github.com/org/repo.git/': Could not resolve host: github.com"),
            SyncStatus::OfflineQueued
        );
        assert_eq!(
            classify_git_error("ssh: connect to host github.com port 22: Connection timed out"),
            SyncStatus::OfflineQueued
        );
    }
}
