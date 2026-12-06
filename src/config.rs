//! Configuration loading, allowlist-first scope resolution, and vault discovery.
//!
//! Owned in Phase 2 by `coder-core`.

use std::path::{Component, Path, PathBuf};

use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use serde::{Deserialize, Serialize};
use walkdir::WalkDir;

use crate::fs_ops::atomic_write_str;
use crate::types::{
    SecurityError, VaultError, VaultResult, CONFIG_REL_PATH, DEFAULT_BOOT_MAX_TOKENS,
    DEFAULT_REVIEW_AFTER_DAYS,
};

const DEFAULT_SYNC_TIMEOUT_SECS: u64 = 5;

fn default_allow_globs() -> Vec<String> {
    vec![
        "Projects/**".to_string(),
        "Decisions/**".to_string(),
        "Pitfalls/**".to_string(),
        "_vaultrelay/inbox/**".to_string(),
    ]
}

fn default_deny_globs() -> Vec<String> {
    vec![
        ".git/**".to_string(),
        ".obsidian/**".to_string(),
        "_vaultrelay/.cache/**".to_string(),
        "_vaultrelay/proposals/**".to_string(),
        "Journal/**".to_string(),
        "Private/**".to_string(),
        "Finance/**".to_string(),
        "**/.env*".to_string(),
        "**/*.pem".to_string(),
        "**/*.key".to_string(),
    ]
}

fn default_guarded_anchor_globs() -> Vec<String> {
    vec!["Projects/**/*.md".to_string()]
}

fn default_max_boot_tokens() -> usize {
    DEFAULT_BOOT_MAX_TOKENS
}

fn default_sync_enabled() -> bool {
    true
}

fn default_sync_timeout_secs() -> u64 {
    DEFAULT_SYNC_TIMEOUT_SECS
}

fn default_review_after_days() -> i64 {
    DEFAULT_REVIEW_AFTER_DAYS
}

/// Allowlist-first vault configuration persisted at `_vaultrelay/config.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultConfig {
    #[serde(skip)]
    pub vault_root: PathBuf,
    #[serde(default = "default_allow_globs")]
    pub allow_globs: Vec<String>,
    #[serde(default = "default_deny_globs")]
    pub deny_globs: Vec<String>,
    #[serde(default = "default_guarded_anchor_globs")]
    pub guarded_anchor_globs: Vec<String>,
    #[serde(default = "default_max_boot_tokens")]
    pub max_boot_tokens: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_project: Option<String>,
    #[serde(default = "default_sync_enabled")]
    pub sync_enabled: bool,
    #[serde(default = "default_sync_timeout_secs")]
    pub sync_timeout_secs: u64,
    #[serde(default = "default_review_after_days")]
    pub review_after_days: i64,
}

impl VaultConfig {
    /// Returns the expected path to `_vaultrelay/config.toml` inside a vault.
    pub fn config_path(vault_root: &Path) -> PathBuf {
        vault_root.join(CONFIG_REL_PATH)
    }

    /// Creates a default allowlist-first configuration for `vault_root`.
    pub fn default_for_root(vault_root: impl AsRef<Path>) -> Self {
        Self {
            vault_root: vault_root.as_ref().to_path_buf(),
            allow_globs: default_allow_globs(),
            deny_globs: default_deny_globs(),
            guarded_anchor_globs: default_guarded_anchor_globs(),
            max_boot_tokens: default_max_boot_tokens(),
            default_project: None,
            sync_enabled: default_sync_enabled(),
            sync_timeout_secs: default_sync_timeout_secs(),
            review_after_days: default_review_after_days(),
        }
    }

    /// Loads `_vaultrelay/config.toml` from `vault_root`, falling back to defaults when
    /// the config file does not yet exist.
    pub fn load(vault_root: impl AsRef<Path>) -> VaultResult<Self> {
        let root = vault_root.as_ref().to_path_buf();
        if !root.exists() {
            return Err(VaultError::NotFound(format!(
                "vault root does not exist: {}",
                root.display()
            )));
        }
        if !root.is_dir() {
            return Err(VaultError::Config(format!(
                "vault root is not a directory: {}",
                root.display()
            )));
        }

        let cfg_path = Self::config_path(&root);
        if !cfg_path.exists() {
            return Ok(Self::default_for_root(&root));
        }

        let raw = std::fs::read_to_string(&cfg_path)?;
        let mut cfg: VaultConfig = toml::from_str(&raw).map_err(|err| {
            VaultError::Config(format!("failed to parse {}: {err}", cfg_path.display()))
        })?;
        cfg.vault_root = root;

        // Validate all configured globs eagerly so malformed patterns fail fast.
        compile_glob_set(&cfg.allow_globs, false)?;
        compile_glob_set(&cfg.deny_globs, true)?;
        compile_glob_set(&cfg.guarded_anchor_globs, false)?;

        Ok(cfg)
    }

    /// Atomically persists `_vaultrelay/config.toml`.
    pub fn save(&self) -> VaultResult<()> {
        compile_glob_set(&self.allow_globs, false)?;
        compile_glob_set(&self.deny_globs, true)?;
        compile_glob_set(&self.guarded_anchor_globs, false)?;

        let path = Self::config_path(&self.vault_root);
        let content = self.to_toml_string();
        atomic_write_str(&path, &content)
    }

    /// Renders a concise (`<25` lines) TOML representation of this configuration.
    pub fn to_toml_string(&self) -> String {
        let mut lines = Vec::with_capacity(10);
        lines.push("# VaultRelay configuration (allowlist-first)".to_string());
        lines.push(format!(
            "allow_globs = {}",
            format_toml_string_array(&self.allow_globs)
        ));
        lines.push(format!(
            "deny_globs = {}",
            format_toml_string_array(&self.deny_globs)
        ));
        lines.push(format!(
            "guarded_anchor_globs = {}",
            format_toml_string_array(&self.guarded_anchor_globs)
        ));
        lines.push(format!("max_boot_tokens = {}", self.max_boot_tokens));
        if let Some(project) = &self.default_project {
            lines.push(format!(
                "default_project = {}",
                toml::Value::String(project.clone())
            ));
        }
        lines.push(format!("sync_enabled = {}", self.sync_enabled));
        lines.push(format!("sync_timeout_secs = {}", self.sync_timeout_secs));
        lines.push(format!("review_after_days = {}", self.review_after_days));
        lines.join("\n") + "\n"
    }

    /// Normalizes a vault-relative path to forward slashes while rejecting NUL bytes,
    /// absolute/drive paths, and `..` traversal segments.
    pub fn normalize_rel_path(&self, rel_path: &str) -> VaultResult<String> {
        if rel_path.contains('\0') {
            return Err(scope_denied(rel_path, "path contains NUL byte"));
        }
        if rel_path.is_empty() {
            return Err(scope_denied(rel_path, "path must not be empty"));
        }

        let unified = rel_path.replace('\\', "/");

        if unified.starts_with('/') {
            return Err(scope_denied(rel_path, "absolute paths are not allowed"));
        }
        if has_windows_drive_prefix(&unified) {
            return Err(scope_denied(
                rel_path,
                "drive-qualified paths are not allowed",
            ));
        }

        for comp in Path::new(rel_path).components() {
            match comp {
                Component::Prefix(_) | Component::RootDir => {
                    return Err(scope_denied(rel_path, "absolute paths are not allowed"));
                }
                Component::ParentDir => {
                    return Err(scope_denied(
                        rel_path,
                        "path traversal ('..') is not allowed",
                    ));
                }
                Component::CurDir | Component::Normal(_) => {}
            }
        }

        let mut parts: Vec<&str> = Vec::new();
        for seg in unified.split('/') {
            if seg.is_empty() || seg == "." {
                continue;
            }
            if seg == ".." {
                return Err(scope_denied(
                    rel_path,
                    "path traversal ('..') is not allowed",
                ));
            }
            parts.push(seg);
        }

        if parts.is_empty() {
            return Err(scope_denied(rel_path, "path resolves to vault root"));
        }

        Ok(parts.join("/"))
    }

    /// Returns `true` iff `rel_path` is inside `allow_globs` and NOT matched by `deny_globs`.
    /// Deny rules always take precedence over allow rules.
    pub fn is_path_allowed(&self, rel_path: &str) -> VaultResult<bool> {
        let norm = self.normalize_rel_path(rel_path)?;
        let deny_set = compile_glob_set(&self.deny_globs, true)?;
        if deny_set.is_match(&norm) {
            return Ok(false);
        }
        let allow_set = compile_glob_set(&self.allow_globs, false)?;
        Ok(allow_set.is_match(&norm))
    }

    /// Returns `true` iff `rel_path` is eligible for Layer 3 guarded anchor writes.
    /// Deny rules always take precedence and the path must also be within allowlisted scope.
    pub fn is_guarded_anchor_allowed(&self, rel_path: &str) -> VaultResult<bool> {
        let norm = self.normalize_rel_path(rel_path)?;
        let deny_set = compile_glob_set(&self.deny_globs, true)?;
        if deny_set.is_match(&norm) {
            return Ok(false);
        }
        let allow_set = compile_glob_set(&self.allow_globs, false)?;
        if !allow_set.is_match(&norm) {
            return Ok(false);
        }
        let guarded_set = compile_glob_set(&self.guarded_anchor_globs, false)?;
        Ok(guarded_set.is_match(&norm))
    }

    /// Validates scope and symlink containment for `rel_path`, returning the normalized
    /// forward-slash relative path and its resolved absolute path inside `vault_root`.
    pub fn resolve_safe_path(&self, rel_path: &str) -> VaultResult<(String, PathBuf)> {
        let norm = self.normalize_rel_path(rel_path)?;
        if !self.is_path_allowed(&norm)? {
            return Err(scope_denied(
                &norm,
                "path is outside allow_globs or matched by deny_globs",
            ));
        }

        let canon_root = std::fs::canonicalize(&self.vault_root).map_err(|err| {
            VaultError::Config(format!(
                "failed to canonicalize vault root {}: {err}",
                self.vault_root.display()
            ))
        })?;

        let mut candidate = self.vault_root.clone();
        for seg in norm.split('/') {
            candidate.push(seg);
        }

        self.verify_symlink_containment(&norm, &canon_root, &candidate)?;

        Ok((norm, candidate))
    }

    /// Infers a project name from the current working directory (nearest git root if present,
    /// otherwise the directory basename).
    pub fn detect_project_from_cwd(cwd: &Path) -> Option<String> {
        let mut cursor = Some(cwd);
        while let Some(dir) = cursor {
            if dir.join(".git").exists() {
                if let Some(name) = dir.file_name().and_then(|n| n.to_str()) {
                    let trimmed = name.trim();
                    if !trimmed.is_empty() {
                        return Some(trimmed.to_string());
                    }
                }
            }
            cursor = dir.parent();
        }

        cwd.file_name()
            .and_then(|n| n.to_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
    }

    /// Walks `vault_root` without following symlinks and returns all allowlisted `.md` files
    /// sorted deterministically by normalized relative path.
    pub fn list_allowlisted_markdown_files(&self) -> VaultResult<Vec<(String, PathBuf)>> {
        let allow_set = compile_glob_set(&self.allow_globs, false)?;
        let deny_set = compile_glob_set(&self.deny_globs, true)?;
        let canon_root = std::fs::canonicalize(&self.vault_root).map_err(|err| {
            VaultError::Config(format!(
                "failed to canonicalize vault root {}: {err}",
                self.vault_root.display()
            ))
        })?;

        let mut results = Vec::new();
        let walker = WalkDir::new(&self.vault_root)
            .follow_links(false)
            .into_iter()
            .filter_entry(|entry| {
                if entry.depth() == 0 {
                    return true;
                }
                if entry.file_type().is_symlink() {
                    return false;
                }
                if entry.file_type().is_dir() {
                    if let Ok(rel) = entry.path().strip_prefix(&self.vault_root) {
                        let norm_dir = path_to_forward_slash(rel);
                        if !norm_dir.is_empty() {
                            let probe = format!("{norm_dir}/__probe__");
                            if deny_set.is_match(&probe) {
                                return false;
                            }
                        }
                    }
                    // Verify directory containment once per directory (catches NTFS junctions
                    // and symlinked folders without O(N_files) per-file canonicalize syscalls).
                    match std::fs::canonicalize(entry.path()) {
                        Ok(canon) if canon.starts_with(&canon_root) => {}
                        _ => return false,
                    }
                }
                true
            });

        for entry_res in walker {
            let entry = match entry_res {
                Ok(e) => e,
                Err(_) => continue,
            };
            if !entry.file_type().is_file() || entry.file_type().is_symlink() {
                continue;
            }
            let is_md = entry
                .path()
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("md"));
            if !is_md {
                continue;
            }

            let rel = match entry.path().strip_prefix(&self.vault_root) {
                Ok(r) => r,
                Err(_) => continue,
            };
            let norm = path_to_forward_slash(rel);
            if norm.is_empty() || deny_set.is_match(&norm) || !allow_set.is_match(&norm) {
                continue;
            }

            results.push((norm, entry.into_path()));
        }

        results.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(results)
    }

    fn verify_symlink_containment(
        &self,
        norm: &str,
        canon_root: &Path,
        candidate: &Path,
    ) -> VaultResult<()> {
        let deny_set = compile_glob_set(&self.deny_globs, true)?;

        // Check every existing path prefix along the candidate for symlink escapes.
        let mut prefix = self.vault_root.clone();
        for seg in norm.split('/') {
            prefix.push(seg);
            match std::fs::symlink_metadata(&prefix) {
                Ok(meta) => {
                    if meta.file_type().is_symlink() {
                        let resolved = std::fs::canonicalize(&prefix).map_err(|_| {
                            scope_denied(norm, "dangling or unresolvable symlink is not allowed")
                        })?;
                        if !resolved.starts_with(canon_root) {
                            return Err(scope_denied(norm, "symlink escapes vault root"));
                        }
                        // Also ensure an in-vault symlink cannot jump into a denied file or dir.
                        if let Ok(rel_target) = resolved.strip_prefix(canon_root) {
                            let target_norm = path_to_forward_slash(rel_target);
                            if !target_norm.is_empty()
                                && is_denied_path_or_dir(&deny_set, &target_norm)
                            {
                                return Err(scope_denied(
                                    norm,
                                    "symlink target points into a denied scope",
                                ));
                            }
                        }
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => break,
                Err(err) => return Err(VaultError::Io(err)),
            }
        }

        if candidate.exists() {
            let canon_candidate = std::fs::canonicalize(candidate)
                .map_err(|_| scope_denied(norm, "unable to canonicalize path safely"))?;
            if !canon_candidate.starts_with(canon_root) {
                return Err(scope_denied(norm, "resolved path escapes vault root"));
            }
            if let Ok(rel_target) = canon_candidate.strip_prefix(canon_root) {
                let target_norm = path_to_forward_slash(rel_target);
                if !target_norm.is_empty()
                    && (is_denied_path_or_dir(&deny_set, &target_norm)
                        || !self.is_path_allowed(&target_norm)?)
                {
                    return Err(scope_denied(
                        norm,
                        "resolved path target is outside allowlisted scope",
                    ));
                }
            }
        } else {
            // For not-yet-created files (e.g. new inbox notes), verify the deepest existing ancestor.
            let mut ancestor = candidate.parent();
            while let Some(dir) = ancestor {
                if dir.exists() {
                    let canon_dir = std::fs::canonicalize(dir)
                        .map_err(|_| scope_denied(norm, "unable to canonicalize parent path"))?;
                    if !canon_dir.starts_with(canon_root) {
                        return Err(scope_denied(norm, "parent path escapes vault root"));
                    }
                    if let Ok(rel_ancestor) = canon_dir.strip_prefix(canon_root) {
                        let ancestor_norm = path_to_forward_slash(rel_ancestor);
                        if !ancestor_norm.is_empty()
                            && is_denied_path_or_dir(&deny_set, &ancestor_norm)
                        {
                            return Err(scope_denied(
                                norm,
                                "parent path resolves into a denied scope",
                            ));
                        }
                    }
                    break;
                }
                if dir == self.vault_root {
                    break;
                }
                ancestor = dir.parent();
            }
        }

        Ok(())
    }
}

fn is_denied_path_or_dir(deny_set: &GlobSet, rel_path: &str) -> bool {
    deny_set.is_match(rel_path) || deny_set.is_match(format!("{rel_path}/__probe__"))
}

fn scope_denied(path: &str, reason: impl Into<String>) -> VaultError {
    VaultError::Security(SecurityError::ScopeDenied {
        path: path.to_string(),
        reason: reason.into(),
    })
}

fn has_windows_drive_prefix(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn path_to_forward_slash(path: &Path) -> String {
    path.components()
        .filter_map(|c| match c {
            Component::Normal(os) => os.to_str(),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn compile_glob_set(patterns: &[String], case_insensitive: bool) -> VaultResult<GlobSet> {
    let mut builder = GlobSetBuilder::new();
    for pattern in patterns {
        let normalized = pattern.replace('\\', "/");
        let glob = GlobBuilder::new(&normalized)
            .literal_separator(true)
            .case_insensitive(case_insensitive)
            .build()
            .map_err(|err| VaultError::Config(format!("invalid glob '{pattern}': {err}")))?;
        builder.add(glob);
    }
    builder
        .build()
        .map_err(|err| VaultError::Config(format!("failed to compile glob set: {err}")))
}

fn format_toml_string_array(items: &[String]) -> String {
    let formatted: Vec<String> = items
        .iter()
        .map(|s| toml::Value::String(s.clone()).to_string())
        .collect();
    format!("[{}]", formatted.join(", "))
}
