//! Configuration loading, allowlist-first scope resolution, and vault discovery.
//!
//! Owned in Phase 2 by `coder-core`.

use std::path::{Path, PathBuf};

use crate::types::{VaultError, VaultResult, CONFIG_REL_PATH};

/// Placeholder vault configuration handle to be expanded by `coder-core`.
#[derive(Debug, Clone)]
pub struct VaultConfig {
    pub vault_root: PathBuf,
}

impl VaultConfig {
    /// Returns the expected path to `_vaultrelay/config.toml` inside a vault.
    pub fn config_path(vault_root: &Path) -> PathBuf {
        vault_root.join(CONFIG_REL_PATH)
    }

    /// Loads configuration from the vault root (Phase 1 stub).
    pub fn load(vault_root: impl AsRef<Path>) -> VaultResult<Self> {
        let root = vault_root.as_ref().to_path_buf();
        if !root.exists() {
            return Err(VaultError::NotFound(format!(
                "vault root does not exist: {}",
                root.display()
            )));
        }
        Ok(Self { vault_root: root })
    }
}
