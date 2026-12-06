//! Tier 0 deterministic Curator: clusters `_vaultrelay/inbox/` notes into
//! human-reviewable `Proposal` drafts under `_vaultrelay/proposals/` without
//! directly mutating the Human Zone.
//!
//! Owned in Phase 2 by `coder-workflow`.

use crate::types::{Proposal, VaultResult};

/// Generates pending promotion proposals from inbox notes (Phase 1 stub).
pub fn curate_inbox_stub() -> VaultResult<Vec<Proposal>> {
    Ok(Vec::new())
}
