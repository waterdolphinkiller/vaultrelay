//! Markdown frontmatter, wikilink (`[[...]]`), tag, and guarded-anchor parser.
//!
//! Owned in Phase 2 by `coder-index`.

use crate::types::{Frontmatter, TrustTier, VaultDocument};

/// Parses a Markdown document into a canonical `VaultDocument` (Phase 1 stub).
pub fn parse_markdown_stub(rel_path: &str, raw: &str, etag: String) -> VaultDocument {
    VaultDocument {
        rel_path: rel_path.to_string(),
        title: rel_path.to_string(),
        frontmatter: Frontmatter::default(),
        body: raw.to_string(),
        wikilinks: Vec::new(),
        tags: Vec::new(),
        etag,
        mtime_secs: 0,
        size_bytes: raw.len() as u64,
        trust: TrustTier::UnverifiedAgent,
        is_inbox: false,
    }
}
