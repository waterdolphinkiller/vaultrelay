//! Three-layer write defense and atomic filesystem operations:
//! 1. Human Zone strictly read-only
//! 2. Append-only `_vaultrelay/inbox/YYYY-MM-DD_<agent>_<ulid>.md`
//! 3. Guarded anchor writes with SHA-256 etag verification & atomic temp+fsync+rename
//!
//! Owned in Phase 2 by `coder-core`.

use sha2::{Digest, Sha256};

/// Computes lowercase hex SHA-256 etag for raw document bytes.
pub fn compute_etag(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}
