//! Context brief assembly (`vault_boot` / `vaultrelay boot`) enforcing active-only
//! lifecycle filtering, trust prioritization, and strict token budgets.
//!
//! Owned in Phase 2 by `coder-index`.

use crate::types::{BootRequest, BootResult, SyncStatus, VaultResult, DEFAULT_BOOT_MAX_TOKENS};

/// Builds a token-budgeted project brief (Phase 1 stub).
pub fn build_boot_brief(request: &BootRequest) -> VaultResult<BootResult> {
    let max_tokens = request.max_tokens.unwrap_or(DEFAULT_BOOT_MAX_TOKENS);
    Ok(BootResult {
        project: request.project.clone(),
        markdown_brief: String::new(),
        token_count: 0,
        max_tokens,
        sync_status: SyncStatus::Disabled,
        included_paths: Vec::new(),
    })
}
