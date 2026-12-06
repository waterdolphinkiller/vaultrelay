//! Dual-table SQLite FTS5 index (`fts_en` unicode61+porter + `fts_cjk` trigram
//! + 2-char CJK LIKE fallback), RRF fusion ranking, and in-memory linear fallback scan.
//!
//! Owned in Phase 2 by `coder-index`.

pub mod ranker;
pub mod sqlite;

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::UNIX_EPOCH;

use chrono::Utc;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::config::VaultConfig;
use crate::parser::{normalize_link_target, parse_markdown_document};
use crate::security::SecurityEngine;
use crate::types::{
    SearchBackend, SearchRequest, SearchResponse, TrustTier, VaultDocument, VaultError,
    VaultResult, CACHE_DIR,
};

/// Summary statistics returned by `VaultIndex::rebuild` and `VaultIndex::sync_incremental`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexStats {
    pub indexed: usize,
    pub skipped: usize,
    pub removed: usize,
    pub used_fallback: bool,
}

#[derive(Clone, Default)]
struct CachedReader(Arc<Mutex<Option<rusqlite::Connection>>>);

impl fmt::Debug for CachedReader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CachedReader").finish_non_exhaustive()
    }
}

/// Primary search & document index handle backed by `_vaultrelay/.cache/index.db`
/// with transparent Rayon parallel in-memory fallback when SQLite is unavailable.
#[derive(Debug, Clone)]
pub struct VaultIndex {
    config: VaultConfig,
    db_path: PathBuf,
    reader: CachedReader,
}

impl VaultIndex {
    /// Opens a `VaultIndex` handle for the given vault configuration.
    ///
    /// Does not fail if an existing SQLite cache is corrupted so that read/search
    /// paths can degrade transparently to the parallel in-memory linear fallback.
    pub fn open(config: VaultConfig) -> VaultResult<Self> {
        let db_path = config.vault_root.join(CACHE_DIR).join("index.db");
        if !db_path.exists() {
            let _ = sqlite::open_and_init(&db_path);
        }
        Ok(Self {
            config,
            db_path,
            reader: CachedReader::default(),
        })
    }

    fn invalidate_reader(&self) {
        if let Ok(mut guard) = self.reader.0.lock() {
            *guard = None;
        }
    }

    /// Returns the path to `_vaultrelay/.cache/index.db`.
    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    /// Returns a reference to the underlying `VaultConfig`.
    pub fn config(&self) -> &VaultConfig {
        &self.config
    }

    /// Performs a full Rayon parallel parse of all allowlisted Markdown files and
    /// rebuilds the SQLite dual-table FTS5 index inside a single WAL transaction.
    pub fn rebuild(&self) -> VaultResult<IndexStats> {
        self.invalidate_reader();
        let docs = self.parse_all_allowlisted_from_disk()?;
        let count = docs.len();

        let mut conn = match sqlite::open_and_init(&self.db_path) {
            Ok(c) => c,
            Err(_) => {
                // Attempt self-healing cleanup of a corrupted cache file on explicit rebuild.
                let _ = remove_sqlite_files(&self.db_path);
                match sqlite::open_and_init(&self.db_path) {
                    Ok(c) => c,
                    Err(_) => {
                        return Ok(IndexStats {
                            indexed: count,
                            skipped: 0,
                            removed: 0,
                            used_fallback: true,
                        });
                    }
                }
            }
        };

        if sqlite::rebuild_all(&mut conn, &docs).is_err() {
            return Ok(IndexStats {
                indexed: count,
                skipped: 0,
                removed: 0,
                used_fallback: true,
            });
        }

        Ok(IndexStats {
            indexed: count,
            skipped: 0,
            removed: 0,
            used_fallback: false,
        })
    }

    /// Incrementally updates the SQLite index using `(mtime_secs, size_bytes)` delta checks
    /// and prunes deleted or newly disallowed files.
    pub fn sync_incremental(&self) -> VaultResult<IndexStats> {
        match self.sync_incremental_inner() {
            Ok((_conn, stats)) => Ok(stats),
            Err(_) => {
                let files = self.config.list_allowlisted_markdown_files()?;
                Ok(IndexStats {
                    indexed: files.len(),
                    skipped: 0,
                    removed: 0,
                    used_fallback: true,
                })
            }
        }
    }

    /// Loads all allowlisted documents from SQLite (after incremental sync),
    /// transparently falling back to Rayon parallel disk parsing if SQLite fails.
    pub fn load_all_documents(&self) -> VaultResult<Vec<VaultDocument>> {
        if let Ok((conn, _)) = self.sync_incremental_inner() {
            if let Ok(docs) = sqlite::load_all_documents(&conn) {
                return Ok(docs);
            }
        }
        self.parse_all_allowlisted_from_disk()
    }

    /// Resolves either an exact relative path or a `[[wikilink]]`/note stem/title
    /// into a canonical, allowlisted forward-slash relative path.
    pub fn resolve_wikilink(&self, path_or_link: &str) -> VaultResult<String> {
        let trimmed = path_or_link.trim();
        if trimmed.is_empty() {
            return Err(VaultError::InvalidPath(
                "empty path or wikilink".to_string(),
            ));
        }

        let is_explicit_wikilink = trimmed.starts_with("[[") && trimmed.ends_with("]]");

        // Reject traversal / absolute / denied paths immediately when given a path-like input.
        if !is_explicit_wikilink {
            let looks_like_path = trimmed.contains('/')
                || trimmed.contains('\\')
                || trimmed.contains("..")
                || trimmed.starts_with('.')
                || trimmed.to_ascii_lowercase().ends_with(".md");

            if looks_like_path {
                let (norm_rel, abs_path) = self.config.resolve_safe_path(trimmed)?;
                if abs_path.is_file() {
                    return Ok(norm_rel);
                }
                // Try appending `.md` if caller omitted the extension on a relative path.
                if !norm_rel.to_ascii_lowercase().ends_with(".md") {
                    let with_md = format!("{norm_rel}.md");
                    if let Ok((norm_md, abs_md)) = self.config.resolve_safe_path(&with_md) {
                        if abs_md.is_file() {
                            return Ok(norm_md);
                        }
                    }
                }
            }
        }

        let target_norm = normalize_link_target(trimmed);
        if target_norm.is_empty() {
            return Err(VaultError::NotFound(format!(
                "could not resolve wikilink: {path_or_link}"
            )));
        }

        let allowlisted = self.config.list_allowlisted_markdown_files()?;

        // Priority 1: exact path without `.md` match.
        for (rel_path, _) in &allowlisted {
            if normalize_link_target(rel_path) == target_norm {
                return Ok(rel_path.clone());
            }
        }

        // Priority 2: exact filename stem match (case-insensitive).
        let mut stem_matches: Vec<String> = allowlisted
            .iter()
            .filter_map(|(rel_path, _)| {
                let norm = normalize_link_target(rel_path);
                let stem = norm.rsplit('/').next().unwrap_or(&norm);
                if stem == target_norm {
                    Some(rel_path.clone())
                } else {
                    None
                }
            })
            .collect();
        stem_matches.sort();
        if let Some(first) = stem_matches.into_iter().next() {
            return Ok(first);
        }

        // Priority 3: exact document title match (case-insensitive).
        let docs = self.load_all_documents()?;
        let mut title_matches: Vec<String> = docs
            .into_iter()
            .filter(|doc| normalize_link_target(&doc.title) == target_norm)
            .map(|doc| doc.rel_path)
            .collect();
        title_matches.sort();
        if let Some(first) = title_matches.into_iter().next() {
            return Ok(first);
        }

        Err(VaultError::NotFound(format!(
            "document not found for '{path_or_link}'"
        )))
    }

    fn sync_incremental_inner(&self) -> VaultResult<(rusqlite::Connection, IndexStats)> {
        let mut conn = sqlite::open_and_init(&self.db_path)?;
        let existing = sqlite::existing_file_stamps(&conn)?;
        let allowlisted = self.config.list_allowlisted_markdown_files()?;

        let mut current_paths = HashSet::with_capacity(allowlisted.len());
        let mut to_parse: Vec<(String, PathBuf, i64, u64)> = Vec::new();
        let mut skipped = 0usize;

        for (rel_path, abs_path) in allowlisted {
            current_paths.insert(rel_path.clone());
            let (mtime_secs, size_bytes) = file_stamp(&abs_path);
            if let Some(&(old_mtime, old_size)) = existing.get(&rel_path) {
                if old_mtime == mtime_secs && old_size == size_bytes {
                    skipped += 1;
                    continue;
                }
            }
            to_parse.push((rel_path, abs_path, mtime_secs, size_bytes));
        }

        let removals: Vec<String> = existing
            .keys()
            .filter(|p| !current_paths.contains(*p))
            .cloned()
            .collect();

        let upserts: Vec<VaultDocument> = to_parse
            .par_iter()
            .filter_map(|(rel_path, abs_path, mtime_secs, size_bytes)| {
                let raw = std::fs::read_to_string(abs_path).ok()?;
                Some(parse_markdown_document(
                    rel_path,
                    &raw,
                    *mtime_secs,
                    *size_bytes,
                ))
            })
            .collect();

        let indexed = upserts.len();
        let removed = removals.len();

        sqlite::apply_delta(&mut conn, &upserts, &removals)?;
        if indexed > 0 || removed > 0 {
            self.invalidate_reader();
        }

        Ok((
            conn,
            IndexStats {
                indexed,
                skipped,
                removed,
                used_fallback: false,
            },
        ))
    }

    fn parse_all_allowlisted_from_disk(&self) -> VaultResult<Vec<VaultDocument>> {
        let files = self.config.list_allowlisted_markdown_files()?;
        let mut docs: Vec<VaultDocument> = files
            .par_iter()
            .filter_map(|(rel_path, abs_path)| {
                let (raw, mtime_secs, size_bytes) = read_file_and_stamp(abs_path)?;
                Some(parse_markdown_document(
                    rel_path, &raw, mtime_secs, size_bytes,
                ))
            })
            .collect();
        docs.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
        Ok(docs)
    }

    fn try_sqlite_search(
        &self,
        tokens: &ranker::QueryTokens,
        request: &SearchRequest,
    ) -> VaultResult<SearchResponse> {
        // Reuse cached read-only SQLite connection to eliminate per-query open/schema overhead.
        if let Ok(mut guard) = self.reader.0.lock() {
            if let Some(conn) = guard.as_ref() {
                match self.search_with_conn(conn, tokens, request) {
                    Ok(resp) => return Ok(resp),
                    Err(_) => {
                        *guard = None;
                    }
                }
            }
        }

        let conn = if self.db_path.is_file() {
            let ro = sqlite::open_existing_readonly(&self.db_path)?;
            if sqlite::document_count(&ro)? == 0 {
                drop(ro);
                let _ = self.sync_incremental_inner()?;
                sqlite::open_existing_readonly(&self.db_path)?
            } else {
                ro
            }
        } else {
            let _ = self.sync_incremental_inner()?;
            sqlite::open_existing_readonly(&self.db_path)?
        };

        let resp = self.search_with_conn(&conn, tokens, request)?;
        if let Ok(mut guard) = self.reader.0.lock() {
            *guard = Some(conn);
        }
        Ok(resp)
    }

    fn search_with_conn(
        &self,
        conn: &rusqlite::Connection,
        tokens: &ranker::QueryTokens,
        request: &SearchRequest,
    ) -> VaultResult<SearchResponse> {
        let lists = sqlite::query_retrieval_lists(conn, tokens)?;

        // Collect unique direct hit paths in rank order.
        let mut direct_set: HashSet<String> = HashSet::new();
        let mut direct_paths: Vec<String> = Vec::new();
        for path in lists
            .fts_en_paths
            .iter()
            .chain(lists.fts_cjk_paths.iter())
            .chain(lists.cjk_like_paths.iter())
        {
            if direct_set.insert(path.clone()) {
                direct_paths.push(path.clone());
            }
        }

        if direct_paths.is_empty() {
            return Ok(SearchResponse {
                results: Vec::new(),
                used_fallback: false,
                total_candidates: 0,
            });
        }

        // Fetch 1-hop wikilink neighbors directly via SQLite indexes (top 24 direct hits
        // ensure all top-8 post-filter seeds have complete neighbor expansion).
        let seed_slice_len = direct_paths.len().min(24);
        let neighbors = sqlite::query_1hop_neighbors(conn, &direct_paths[..seed_slice_len])?;

        let mut needed_paths = direct_paths;
        for peer_set in neighbors.values() {
            for peer in peer_set {
                if direct_set.insert(peer.clone()) {
                    needed_paths.push(peer.clone());
                }
            }
        }

        let docs = sqlite::load_documents_by_paths(conn, &needed_paths)?;
        let (mut results, total_candidates) = ranker::fuse_and_rank_with_neighbors(
            &docs,
            &lists,
            &neighbors,
            tokens,
            request,
            Utc::now(),
        );
        sanitize_untrusted_snippets(&docs, &mut results);

        Ok(SearchResponse {
            results,
            used_fallback: false,
            total_candidates,
        })
    }
}

impl SearchBackend for VaultIndex {
    fn search(&self, request: &SearchRequest) -> VaultResult<SearchResponse> {
        let tokens = ranker::QueryTokens::parse(&request.query);
        if tokens.is_empty() {
            return Ok(SearchResponse {
                results: Vec::new(),
                used_fallback: false,
                total_candidates: 0,
            });
        }

        if let Ok(response) = self.try_sqlite_search(&tokens, request) {
            return Ok(response);
        }

        // Transparent Rayon parallel in-memory linear fallback when SQLite is locked or corrupted.
        let docs = self.parse_all_allowlisted_from_disk()?;
        let (mut results, total_candidates) =
            ranker::linear_fallback_search(&docs, &tokens, request, Utc::now());
        sanitize_untrusted_snippets(&docs, &mut results);

        Ok(SearchResponse {
            results,
            used_fallback: true,
            total_candidates,
        })
    }
}

fn sanitize_untrusted_snippets(docs: &[VaultDocument], results: &mut [crate::types::SearchResult]) {
    let agent_by_path: HashMap<&str, Option<&str>> = docs
        .iter()
        .map(|d| (d.rel_path.as_str(), d.frontmatter.agent.as_deref()))
        .collect();
    let security = SecurityEngine::new();

    for res in results.iter_mut() {
        if res.trust == TrustTier::UnverifiedAgent {
            let agent = agent_by_path.get(res.rel_path.as_str()).copied().flatten();
            let (wrapped, _) =
                security.sanitize_inbound(&res.rel_path, agent, res.trust, &res.snippet);
            res.snippet = wrapped;
        }
    }
}

fn read_file_and_stamp(path: &Path) -> Option<(String, i64, u64)> {
    let mut file = std::fs::File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let size = meta.len();
    let mut raw = String::with_capacity(size.min(65536) as usize);
    file.read_to_string(&mut raw).ok()?;
    Some((raw, mtime, size))
}

fn file_stamp(path: &Path) -> (i64, u64) {
    match std::fs::metadata(path) {
        Ok(meta) => {
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            (mtime, meta.len())
        }
        Err(_) => (0, 0),
    }
}

fn remove_sqlite_files(db_path: &Path) -> std::io::Result<()> {
    if db_path.is_file() {
        std::fs::remove_file(db_path)?;
    }
    let db_str = db_path.to_string_lossy();
    let wal = PathBuf::from(format!("{db_str}-wal"));
    if wal.is_file() {
        let _ = std::fs::remove_file(wal);
    }
    let shm = PathBuf::from(format!("{db_str}-shm"));
    if shm.is_file() {
        let _ = std::fs::remove_file(shm);
    }
    Ok(())
}
