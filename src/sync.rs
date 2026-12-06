//! Non-blocking Git synchronization (`GIT_TERMINAL_PROMPT=0`, 5s timeout).
//! Never runs `git commit` inside MCP request handlers.
//!
//! Owned in Phase 2 by `coder-workflow`.

use crate::types::{SyncProvider, SyncStatus};

/// Placeholder Git sync provider (Phase 1 stub).
#[derive(Debug, Default)]
pub struct GitSync;

impl SyncProvider for GitSync {
    fn sync_pull(&self) -> SyncStatus {
        SyncStatus::Disabled
    }

    fn sync_status(&self) -> SyncStatus {
        SyncStatus::Disabled
    }
}
