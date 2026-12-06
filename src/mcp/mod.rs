//! Stdio JSON-RPC 2.0 MCP server exposing the 5 frozen VaultRelay tools:
//! `vault_boot`, `vault_search`, `vault_read`, `vault_append_note`, `vault_whoami_diff`.
//!
//! Owned in Phase 2 by `coder-index`.

/// Canonical MCP tool names exposed over stdio.
pub const MCP_TOOLS: [&str; 5] = [
    "vault_boot",
    "vault_search",
    "vault_read",
    "vault_append_note",
    "vault_whoami_diff",
];
