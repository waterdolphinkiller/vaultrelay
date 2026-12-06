//! Dual-table SQLite FTS5 index (`fts_en` unicode61+porter + `fts_cjk` trigram
//! + 2-char CJK LIKE fallback), RRF fusion ranking, and in-memory linear fallback scan.
//!
//! Owned in Phase 2 by `coder-index`.

use crate::types::{SearchBackend, SearchRequest, SearchResponse, VaultResult};

/// Placeholder search index handle (Phase 1 stub).
#[derive(Debug, Default)]
pub struct VaultIndex;

impl SearchBackend for VaultIndex {
    fn search(&self, _request: &SearchRequest) -> VaultResult<SearchResponse> {
        Ok(SearchResponse {
            results: Vec::new(),
            used_fallback: false,
            total_candidates: 0,
        })
    }
}
