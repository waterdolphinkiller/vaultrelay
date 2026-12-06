//! VaultRelay: single-binary Rust CLI, stdio MCP server, and Agent Hooks tool
//! for sharing an Obsidian Markdown vault across multiple AI agents.

pub mod boot;
pub mod cli;
pub mod config;
pub mod curator;
pub mod fs_ops;
pub mod index;
pub mod mcp;
pub mod parser;
pub mod security;
pub mod sync;
pub mod types;

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use rusqlite::Connection;

    use crate::types::{
        AppendReceipt, AppendRequest, BootRequest, BootResult, Frontmatter, LifecycleStatus,
        NoteKind, Proposal, ProposalStatus, ReadRequest, ReadResult, SearchRequest, SearchResponse,
        SearchResult, SecurityError, SecurityFinding, SecurityFindingKind, SecuritySeverity,
        SyncStatus, TrustTier, WhoamiDiffEntry, WhoamiDiffRequest, WhoamiDiffResult,
    };

    #[test]
    fn bundled_sqlite_fts5_unicode61_porter_and_trigram_work() {
        let conn = Connection::open_in_memory().expect("open in-memory sqlite");

        conn.execute_batch(
            "CREATE VIRTUAL TABLE fts_en USING fts5(title, body, tokenize='porter unicode61');
             CREATE VIRTUAL TABLE fts_cjk USING fts5(title, body, tokenize='trigram');
             INSERT INTO fts_en (title, body) VALUES ('Auth Decision', 'Running atomic writes safely');
             INSERT INTO fts_cjk (title, body) VALUES ('架构决策', '共享记忆库支持中文三元组检索');",
        )
        .expect("create and populate dual FTS5 tables");

        let en_hits: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM fts_en WHERE fts_en MATCH 'run'",
                [],
                |row| row.get(0),
            )
            .expect("query fts_en with porter stemming");
        assert_eq!(en_hits, 1);

        let cjk_hits: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM fts_cjk WHERE fts_cjk MATCH '记忆库'",
                [],
                |row| row.get(0),
            )
            .expect("query fts_cjk with trigram tokenizer");
        assert_eq!(cjk_hits, 1);
    }

    #[test]
    fn frozen_types_serde_roundtrip() {
        let now = Utc::now();

        assert_eq!(LifecycleStatus::default(), LifecycleStatus::Active);
        assert_eq!(TrustTier::default(), TrustTier::UnverifiedAgent);

        let fm = Frontmatter {
            title: Some("API Auth".to_string()),
            status: LifecycleStatus::Active,
            kind: Some(NoteKind::Decision),
            trust: Some(TrustTier::VerifiedHuman),
            tags: vec!["auth".to_string()],
            created_at: Some(now),
            updated_at: Some(now),
            ..Default::default()
        };
        let fm_json = serde_json::to_string(&fm).expect("serialize frontmatter");
        let fm_back: Frontmatter = serde_json::from_str(&fm_json).expect("deserialize frontmatter");
        assert_eq!(fm, fm_back);

        let _boot_req = BootRequest::default();
        let boot_res = BootResult {
            project: Some("vaultrelay".to_string()),
            markdown_brief: "# Brief".to_string(),
            token_count: 10,
            max_tokens: 1200,
            sync_status: SyncStatus::Synced,
            included_paths: vec!["Decisions/auth.md".to_string()],
        };
        let _: BootResult =
            serde_json::from_str(&serde_json::to_string(&boot_res).unwrap()).unwrap();

        let search_req = SearchRequest {
            query: "auth".to_string(),
            project: None,
            limit: 5,
            include_superseded: false,
            include_archived: false,
            trust_filter: Some(TrustTier::VerifiedHuman),
        };
        let search_res = SearchResponse {
            results: vec![SearchResult {
                rel_path: "Decisions/auth.md".to_string(),
                title: "Auth".to_string(),
                status: LifecycleStatus::Active,
                trust: TrustTier::VerifiedHuman,
                snippet: "snippet".to_string(),
                score: 1.0,
                updated_at: Some(now),
                etag: "abc123".to_string(),
            }],
            used_fallback: false,
            total_candidates: 1,
        };
        let _: SearchRequest =
            serde_json::from_str(&serde_json::to_string(&search_req).unwrap()).unwrap();
        let _: SearchResponse =
            serde_json::from_str(&serde_json::to_string(&search_res).unwrap()).unwrap();

        let read_req = ReadRequest {
            rel_path: "Decisions/auth.md".to_string(),
            max_chars: Some(4000),
            include_frontmatter: true,
        };
        let read_res = ReadResult {
            rel_path: "Decisions/auth.md".to_string(),
            title: "Auth".to_string(),
            status: LifecycleStatus::Active,
            trust: TrustTier::VerifiedHuman,
            agent: None,
            etag: "abc123".to_string(),
            content: "hello".to_string(),
            truncated: false,
            security_findings: vec![],
        };
        let _: ReadRequest =
            serde_json::from_str(&serde_json::to_string(&read_req).unwrap()).unwrap();
        let _: ReadResult =
            serde_json::from_str(&serde_json::to_string(&read_res).unwrap()).unwrap();

        let append_req = AppendRequest {
            agent: "codex".to_string(),
            kind: NoteKind::Finding,
            title: "Note".to_string(),
            body: "Body".to_string(),
            project: Some("vaultrelay".to_string()),
            tags: vec!["rust".to_string()],
            target_path: None,
            expected_etag: None,
        };
        let append_res = AppendReceipt {
            rel_path: "_vaultrelay/inbox/2026-12-06_codex_01J.md".to_string(),
            etag: "def456".to_string(),
            kind: NoteKind::Finding,
            trust: TrustTier::UnverifiedAgent,
            created_at: now,
        };
        let _: AppendRequest =
            serde_json::from_str(&serde_json::to_string(&append_req).unwrap()).unwrap();
        let _: AppendReceipt =
            serde_json::from_str(&serde_json::to_string(&append_res).unwrap()).unwrap();

        let diff_req = WhoamiDiffRequest::default();
        let diff_res = WhoamiDiffResult {
            cursor: None,
            next_cursor: now.to_rfc3339(),
            entries: vec![WhoamiDiffEntry {
                rel_path: append_res.rel_path.clone(),
                title: "Note".to_string(),
                agent: Some("codex".to_string()),
                kind: Some(NoteKind::Finding),
                status: LifecycleStatus::Active,
                trust: TrustTier::UnverifiedAgent,
                updated_at: now,
                etag: "def456".to_string(),
                summary: "Body".to_string(),
            }],
        };
        let _: WhoamiDiffRequest =
            serde_json::from_str(&serde_json::to_string(&diff_req).unwrap()).unwrap();
        let _: WhoamiDiffResult =
            serde_json::from_str(&serde_json::to_string(&diff_res).unwrap()).unwrap();

        let sec_err = SecurityError::SecretDetected {
            findings: vec![SecurityFinding {
                rule_id: "SEC-001".to_string(),
                kind: SecurityFindingKind::Secret,
                severity: SecuritySeverity::Block,
                message: "high entropy token".to_string(),
                line: Some(1),
                redacted_match: Some("sk-****".to_string()),
            }],
        };
        let _: SecurityError =
            serde_json::from_str(&serde_json::to_string(&sec_err).unwrap()).unwrap();

        let proposal = Proposal {
            id: "01JEXAMPLE".to_string(),
            project: Some("vaultrelay".to_string()),
            kind: NoteKind::Decision,
            title: "Promote Auth".to_string(),
            summary: "Summary".to_string(),
            source_inbox_files: vec![append_res.rel_path],
            target_path: "Decisions/auth.md".to_string(),
            conflicts_with: vec![],
            status: ProposalStatus::Pending,
            created_at: now,
        };
        let _: Proposal = serde_json::from_str(&serde_json::to_string(&proposal).unwrap()).unwrap();
    }
}
