//! SQLite WAL + dual-table FTS5 (`fts_en` porter unicode61 + `fts_cjk` trigram +
//! parameterized 1-2 char CJK `LIKE` fallback) persistence and query backend.
//!
//! Owned in Phase 2 by `coder-index`.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::Duration;

use chrono::{DateTime, NaiveDate, Utc};
use rusqlite::{params, Connection, OpenFlags, Row, Transaction};

use crate::index::ranker::{QueryTokens, RetrievalLists};
use crate::parser::{is_cjk_char, normalize_link_target};
use crate::types::{Frontmatter, LifecycleStatus, NoteKind, TrustTier, VaultDocument, VaultResult};

const SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS documents (
    rel_path TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    status TEXT NOT NULL,
    superseded_by TEXT,
    review_after TEXT,
    project TEXT,
    kind TEXT,
    agent TEXT,
    trust TEXT NOT NULL,
    is_inbox INTEGER NOT NULL,
    etag TEXT NOT NULL,
    mtime_secs INTEGER NOT NULL,
    size_bytes INTEGER NOT NULL,
    created_at TEXT,
    updated_at TEXT,
    tags_json TEXT NOT NULL,
    wikilinks_json TEXT NOT NULL,
    body TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS wikilinks (
    source_path TEXT NOT NULL,
    target_norm TEXT NOT NULL,
    PRIMARY KEY (source_path, target_norm)
);

CREATE INDEX IF NOT EXISTS idx_wikilinks_target ON wikilinks(target_norm);

CREATE TABLE IF NOT EXISTS doc_link_keys (
    link_key TEXT NOT NULL,
    rel_path TEXT NOT NULL,
    PRIMARY KEY (link_key, rel_path)
);

CREATE INDEX IF NOT EXISTS idx_doc_link_keys_rel ON doc_link_keys(rel_path);

CREATE VIRTUAL TABLE IF NOT EXISTS fts_en USING fts5(
    rel_path UNINDEXED,
    title,
    tags,
    body,
    tokenize = 'porter unicode61'
);

CREATE VIRTUAL TABLE IF NOT EXISTS fts_cjk USING fts5(
    rel_path UNINDEXED,
    title,
    tags,
    body,
    tokenize = 'trigram'
);
"#;

/// Opens a SQLite connection configured with WAL mode, `busy_timeout = 3000ms`,
/// and ensures the dual-table FTS5 schema exists.
pub fn open_and_init(db_path: &Path) -> VaultResult<Connection> {
    if let Some(parent) = db_path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let conn = Connection::open(db_path)?;
    conn.busy_timeout(Duration::from_millis(3000))?;
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA temp_store = MEMORY;
         PRAGMA cache_size = -16000;
         PRAGMA foreign_keys = ON;",
    )?;
    conn.execute_batch(SCHEMA_SQL)?;
    Ok(conn)
}

/// Fast read-only open of an already-initialized SQLite index without re-running DDL.
pub fn open_existing_readonly(db_path: &Path) -> VaultResult<Connection> {
    let conn = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(Duration::from_millis(3000))?;
    conn.execute_batch(
        "PRAGMA temp_store = MEMORY;
         PRAGMA cache_size = -16000;",
    )?;
    Ok(conn)
}

/// Returns the number of indexed documents currently stored in SQLite.
pub fn document_count(conn: &Connection) -> VaultResult<usize> {
    let count: i64 = conn.query_row("SELECT COUNT(*) FROM documents", [], |row| row.get(0))?;
    Ok(count.max(0) as usize)
}

/// Replaces all indexed rows atomically in a single transaction.
pub fn rebuild_all(conn: &mut Connection, docs: &[VaultDocument]) -> VaultResult<()> {
    let tx = conn.transaction()?;
    tx.execute_batch(
        "DELETE FROM wikilinks;
         DELETE FROM doc_link_keys;
         DELETE FROM fts_en;
         DELETE FROM fts_cjk;
         DELETE FROM documents;",
    )?;
    for doc in docs {
        upsert_document_tx(&tx, doc)?;
    }
    tx.commit()?;
    Ok(())
}

/// Reads existing `(rel_path -> (mtime_secs, size_bytes))` metadata for incremental delta sync.
pub fn existing_file_stamps(conn: &Connection) -> VaultResult<HashMap<String, (i64, u64)>> {
    let mut stmt = conn.prepare("SELECT rel_path, mtime_secs, size_bytes FROM documents")?;
    let rows = stmt.query_map([], |row| {
        let rel_path: String = row.get(0)?;
        let mtime_secs: i64 = row.get(1)?;
        let size_bytes: i64 = row.get(2)?;
        Ok((rel_path, (mtime_secs, size_bytes.max(0) as u64)))
    })?;

    let mut map = HashMap::new();
    for row in rows {
        let (path, stamp) = row?;
        map.insert(path, stamp);
    }
    Ok(map)
}

/// Applies incremental upserts and deletions inside a single SQLite transaction.
pub fn apply_delta(
    conn: &mut Connection,
    upserts: &[VaultDocument],
    removals: &[String],
) -> VaultResult<()> {
    if upserts.is_empty() && removals.is_empty() {
        return Ok(());
    }

    let tx = conn.transaction()?;
    for rel_path in removals {
        delete_document_tx(&tx, rel_path)?;
    }
    for doc in upserts {
        delete_document_tx(&tx, &doc.rel_path)?;
        upsert_document_tx(&tx, doc)?;
    }
    tx.commit()?;
    Ok(())
}

fn row_to_document(row: &Row<'_>) -> rusqlite::Result<VaultDocument> {
    let rel_path: String = row.get(0)?;
    let title: String = row.get(1)?;
    let status_str: String = row.get(2)?;
    let superseded_by: Option<String> = row.get(3)?;
    let review_after_str: Option<String> = row.get(4)?;
    let project: Option<String> = row.get(5)?;
    let kind_str: Option<String> = row.get(6)?;
    let agent: Option<String> = row.get(7)?;
    let trust_str: String = row.get(8)?;
    let is_inbox_int: i64 = row.get(9)?;
    let etag: String = row.get(10)?;
    let mtime_secs: i64 = row.get(11)?;
    let size_bytes: i64 = row.get(12)?;
    let created_at_str: Option<String> = row.get(13)?;
    let updated_at_str: Option<String> = row.get(14)?;
    let tags_json: String = row.get(15)?;
    let wikilinks_json: String = row.get(16)?;
    let body: String = row.get(17)?;

    let status = status_str
        .parse::<LifecycleStatus>()
        .unwrap_or(LifecycleStatus::Active);
    let review_after = review_after_str
        .as_deref()
        .and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok());
    let kind = kind_str.as_deref().and_then(|s| s.parse::<NoteKind>().ok());
    let is_inbox = is_inbox_int != 0;
    let trust = if is_inbox {
        TrustTier::UnverifiedAgent
    } else {
        trust_str
            .parse::<TrustTier>()
            .unwrap_or(TrustTier::UnverifiedAgent)
    };
    let created_at = created_at_str
        .as_deref()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.with_timezone(&Utc));
    let updated_at = updated_at_str
        .as_deref()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.with_timezone(&Utc));

    let tags: Vec<String> = serde_json::from_str(&tags_json).unwrap_or_default();
    let wikilinks: Vec<String> = serde_json::from_str(&wikilinks_json).unwrap_or_default();

    let frontmatter = Frontmatter {
        title: Some(title.clone()),
        status,
        superseded_by,
        review_after,
        project,
        kind,
        tags: tags.clone(),
        agent,
        created_at,
        updated_at,
        trust: Some(trust),
    };

    Ok(VaultDocument {
        rel_path,
        title,
        frontmatter,
        body,
        wikilinks,
        tags,
        etag,
        mtime_secs,
        size_bytes: size_bytes.max(0) as u64,
        trust,
        is_inbox,
    })
}

/// Loads all indexed documents from SQLite.
pub fn load_all_documents(conn: &Connection) -> VaultResult<Vec<VaultDocument>> {
    let mut stmt = conn.prepare(
        "SELECT rel_path, title, status, superseded_by, review_after, project, kind, agent,
                trust, is_inbox, etag, mtime_secs, size_bytes, created_at, updated_at,
                tags_json, wikilinks_json, body
         FROM documents
         ORDER BY rel_path ASC",
    )?;

    let rows = stmt.query_map([], row_to_document)?;

    let mut docs = Vec::new();
    for row in rows {
        docs.push(row?);
    }
    Ok(docs)
}

/// Loads only the specified `rel_path` rows from SQLite in bounded chunks.
pub fn load_documents_by_paths(
    conn: &Connection,
    paths: &[String],
) -> VaultResult<Vec<VaultDocument>> {
    if paths.is_empty() {
        return Ok(Vec::new());
    }

    let mut docs = Vec::with_capacity(paths.len());
    for chunk in paths.chunks(250) {
        let placeholders: Vec<String> = (1..=chunk.len()).map(|i| format!("?{i}")).collect();
        let sql = format!(
            "SELECT rel_path, title, status, superseded_by, review_after, project, kind, agent,
                    trust, is_inbox, etag, mtime_secs, size_bytes, created_at, updated_at,
                    tags_json, wikilinks_json, body
             FROM documents
             WHERE rel_path IN ({})",
            placeholders.join(", ")
        );
        let mut stmt = conn.prepare(&sql)?;
        let params_ref: Vec<&dyn rusqlite::ToSql> =
            chunk.iter().map(|s| s as &dyn rusqlite::ToSql).collect();
        let rows = stmt.query_map(params_ref.as_slice(), row_to_document)?;
        for row in rows {
            docs.push(row?);
        }
    }

    Ok(docs)
}

/// Queries bidirectional 1-hop wikilink neighbors for `seed_paths` directly from SQLite indexes.
pub fn query_1hop_neighbors(
    conn: &Connection,
    seed_paths: &[String],
) -> VaultResult<HashMap<String, HashSet<String>>> {
    let mut adjacency: HashMap<String, HashSet<String>> = HashMap::new();
    if seed_paths.is_empty() {
        return Ok(adjacency);
    }

    let placeholders: Vec<String> = (1..=seed_paths.len()).map(|i| format!("?{i}")).collect();
    let in_clause = placeholders.join(", ");
    let params_ref: Vec<&dyn rusqlite::ToSql> = seed_paths
        .iter()
        .map(|s| s as &dyn rusqlite::ToSql)
        .collect();

    // Outgoing links: seed -> target
    let outgoing_sql = format!(
        "SELECT w.source_path, k.rel_path
         FROM wikilinks w
         JOIN doc_link_keys k ON w.target_norm = k.link_key
         WHERE w.source_path IN ({in_clause})"
    );
    let mut out_stmt = conn.prepare(&outgoing_sql)?;
    let out_rows = out_stmt.query_map(params_ref.as_slice(), |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    for row in out_rows {
        let (src, dst) = row?;
        if src != dst {
            adjacency.entry(src).or_default().insert(dst);
        }
    }

    // Incoming links: peer -> seed
    let incoming_sql = format!(
        "SELECT k.rel_path, w.source_path
         FROM doc_link_keys k
         JOIN wikilinks w ON w.target_norm = k.link_key
         WHERE k.rel_path IN ({in_clause})"
    );
    let mut in_stmt = conn.prepare(&incoming_sql)?;
    let in_rows = in_stmt.query_map(params_ref.as_slice(), |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    for row in in_rows {
        let (seed, peer) = row?;
        if seed != peer {
            adjacency.entry(seed).or_default().insert(peer);
        }
    }

    Ok(adjacency)
}

/// Runs dual-table FTS5 (`fts_en` + `fts_cjk`) plus parameterized `LIKE` search for
/// 1-2 char CJK terms (or pure-punctuation fallback) and returns rank-ordered path lists.
pub fn query_retrieval_lists(
    conn: &Connection,
    tokens: &QueryTokens,
) -> VaultResult<RetrievalLists> {
    let mut lists = RetrievalLists::default();
    if tokens.is_empty() {
        return Ok(lists);
    }

    if let Some(en_expr) = tokens.fts_en_match_expr() {
        let mut stmt = conn.prepare(
            "SELECT rel_path
             FROM fts_en
             WHERE fts_en MATCH ?1
             ORDER BY bm25(fts_en, 0.0, 5.0, 3.0, 1.0) ASC, rel_path ASC
             LIMIT 100",
        )?;
        let rows = stmt.query_map(params![en_expr], |row| row.get::<_, String>(0))?;
        for row in rows {
            lists.fts_en_paths.push(row?);
        }
    }

    if let Some(cjk_expr) = tokens.fts_cjk_match_expr() {
        let mut stmt = conn.prepare(
            "SELECT rel_path
             FROM fts_cjk
             WHERE fts_cjk MATCH ?1
             ORDER BY bm25(fts_cjk, 0.0, 5.0, 3.0, 1.0) ASC, rel_path ASC
             LIMIT 100",
        )?;
        let rows = stmt.query_map(params![cjk_expr], |row| row.get::<_, String>(0))?;
        for row in rows {
            lists.fts_cjk_paths.push(row?);
        }
    }

    // Parameterized LIKE search for 1-2 char CJK terms (which trigram FTS5 cannot index).
    let like_terms: Vec<String> = if !tokens.cjk_like_terms.is_empty() {
        tokens.cjk_like_terms.clone()
    } else if tokens.all_terms.is_empty() && !tokens.raw_trimmed.is_empty() {
        // Pure punctuation query safely falls back to parameterized LIKE.
        vec![tokens.raw_trimmed.clone()]
    } else {
        Vec::new()
    };

    if !like_terms.is_empty() {
        lists.cjk_like_paths = query_cjk_like(conn, &like_terms)?;
    }

    Ok(lists)
}

fn query_cjk_like(conn: &Connection, terms: &[String]) -> VaultResult<Vec<String>> {
    let mut clauses = Vec::with_capacity(terms.len());
    let mut param_values: Vec<String> = Vec::with_capacity(terms.len());

    for (idx, term) in terms.iter().enumerate() {
        let p = idx + 1;
        // For CJK terms (case-less) use SQLite's native C byte-level `INSTR`, which is
        // significantly faster than Unicode-folding `LIKE` and immune to wildcard chars.
        if term.chars().any(is_cjk_char) {
            clauses.push(format!(
                "(instr(title, ?{p}) > 0 OR instr(tags_json, ?{p}) > 0 OR instr(body, ?{p}) > 0)"
            ));
            param_values.push(term.clone());
        } else {
            clauses.push(format!(
                "(title LIKE ?{p} ESCAPE '\\' OR tags_json LIKE ?{p} ESCAPE '\\' OR body LIKE ?{p} ESCAPE '\\')"
            ));
            param_values.push(format!("%{}%", escape_like_pattern(term)));
        }
    }

    let sql = format!(
        "SELECT rel_path, title, tags_json, body FROM documents WHERE {}",
        clauses.join(" OR ")
    );

    let mut stmt = conn.prepare(&sql)?;
    let params_ref: Vec<&dyn rusqlite::ToSql> = param_values
        .iter()
        .map(|s| s as &dyn rusqlite::ToSql)
        .collect();

    let rows = stmt.query_map(params_ref.as_slice(), |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
        ))
    })?;

    let mut scored: Vec<(String, f64)> = Vec::new();
    for row in rows {
        let (rel_path, title, tags_json, body) = row?;
        let mut score = 0.0;
        for term in terms {
            let title_hits = title.matches(term).count() as f64;
            let tag_hits = tags_json.matches(term).count() as f64;
            let body_hits = body.matches(term).count().min(10) as f64;
            score += title_hits * 5.0 + tag_hits * 3.0 + body_hits * 1.0;
        }
        if score > 0.0 {
            scored.push((rel_path, score));
        }
    }

    scored.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    scored.truncate(100);
    Ok(scored.into_iter().map(|(p, _)| p).collect())
}

fn escape_like_pattern(term: &str) -> String {
    let mut out = String::with_capacity(term.len());
    for ch in term.chars() {
        match ch {
            '\\' | '%' | '_' => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out
}

fn delete_document_tx(tx: &Transaction<'_>, rel_path: &str) -> VaultResult<()> {
    tx.prepare_cached("DELETE FROM wikilinks WHERE source_path = ?1")?
        .execute(params![rel_path])?;
    tx.prepare_cached("DELETE FROM doc_link_keys WHERE rel_path = ?1")?
        .execute(params![rel_path])?;
    tx.prepare_cached("DELETE FROM fts_en WHERE rel_path = ?1")?
        .execute(params![rel_path])?;
    tx.prepare_cached("DELETE FROM fts_cjk WHERE rel_path = ?1")?
        .execute(params![rel_path])?;
    tx.prepare_cached("DELETE FROM documents WHERE rel_path = ?1")?
        .execute(params![rel_path])?;
    Ok(())
}

fn upsert_document_tx(tx: &Transaction<'_>, doc: &VaultDocument) -> VaultResult<()> {
    let review_after_str = doc
        .frontmatter
        .review_after
        .map(|d| d.format("%Y-%m-%d").to_string());
    let kind_str = doc.frontmatter.kind.map(|k| k.as_str().to_string());
    let created_at_str = doc.frontmatter.created_at.map(|dt| dt.to_rfc3339());
    let updated_at_str = doc.frontmatter.updated_at.map(|dt| dt.to_rfc3339());
    let tags_json = serde_json::to_string(&doc.tags).unwrap_or_else(|_| "[]".to_string());
    let wikilinks_json = serde_json::to_string(&doc.wikilinks).unwrap_or_else(|_| "[]".to_string());
    let tags_text = doc.tags.join(" ");

    tx.prepare_cached(
        "INSERT INTO documents (
            rel_path, title, status, superseded_by, review_after, project, kind, agent,
            trust, is_inbox, etag, mtime_secs, size_bytes, created_at, updated_at,
            tags_json, wikilinks_json, body
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)",
    )?
    .execute(params![
        doc.rel_path,
        doc.title,
        doc.frontmatter.status.as_str(),
        doc.frontmatter.superseded_by,
        review_after_str,
        doc.frontmatter.project,
        kind_str,
        doc.frontmatter.agent,
        doc.trust.as_str(),
        if doc.is_inbox { 1i64 } else { 0i64 },
        doc.etag,
        doc.mtime_secs,
        doc.size_bytes as i64,
        created_at_str,
        updated_at_str,
        tags_json,
        wikilinks_json,
        doc.body,
    ])?;

    tx.prepare_cached("INSERT INTO fts_en (rel_path, title, tags, body) VALUES (?1, ?2, ?3, ?4)")?
        .execute(params![doc.rel_path, doc.title, tags_text, doc.body])?;

    let cjk_title = extract_cjk_trigram_text(&doc.title);
    let cjk_tags = extract_cjk_trigram_text(&tags_text);
    let cjk_body = extract_cjk_trigram_text(&doc.body);
    if !cjk_title.is_empty() || !cjk_tags.is_empty() || !cjk_body.is_empty() {
        tx.prepare_cached(
            "INSERT INTO fts_cjk (rel_path, title, tags, body) VALUES (?1, ?2, ?3, ?4)",
        )?
        .execute(params![doc.rel_path, cjk_title, cjk_tags, cjk_body])?;
    }

    let mut link_key_stmt = tx.prepare_cached(
        "INSERT OR IGNORE INTO doc_link_keys (link_key, rel_path) VALUES (?1, ?2)",
    )?;
    let norm_path = normalize_link_target(&doc.rel_path);
    if !norm_path.is_empty() {
        link_key_stmt.execute(params![norm_path, doc.rel_path])?;
        if let Some(stem) = norm_path.rsplit('/').next() {
            if !stem.is_empty() && stem != norm_path {
                link_key_stmt.execute(params![stem, doc.rel_path])?;
            }
        }
    }
    let norm_title = normalize_link_target(&doc.title);
    if !norm_title.is_empty() {
        link_key_stmt.execute(params![norm_title, doc.rel_path])?;
    }

    if !doc.wikilinks.is_empty() {
        let mut wl_stmt = tx.prepare_cached(
            "INSERT OR IGNORE INTO wikilinks (source_path, target_norm) VALUES (?1, ?2)",
        )?;
        for link in &doc.wikilinks {
            let target_norm = normalize_link_target(link);
            if !target_norm.is_empty() {
                wl_stmt.execute(params![doc.rel_path, target_norm])?;
            }
        }
    }

    Ok(())
}

/// Extracts contiguous CJK runs of length >= 3 separated by spaces so `fts_cjk` (trigram)
/// indexes only CJK trigram content rather than millions of unqueried ASCII trigrams.
fn extract_cjk_trigram_text(input: &str) -> String {
    if input.is_ascii() {
        return String::new();
    }
    let mut out = String::new();
    let mut run_start: Option<usize> = None;
    let mut run_chars = 0usize;

    for (byte_idx, ch) in input.char_indices() {
        if is_cjk_char(ch) {
            if run_start.is_none() {
                run_start = Some(byte_idx);
            }
            run_chars += 1;
        } else if let Some(start) = run_start.take() {
            if run_chars >= 3 {
                if !out.is_empty() {
                    out.push(' ');
                }
                out.push_str(&input[start..byte_idx]);
            }
            run_chars = 0;
        }
    }

    if let Some(start) = run_start {
        if run_chars >= 3 {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(&input[start..]);
        }
    }

    out
}
