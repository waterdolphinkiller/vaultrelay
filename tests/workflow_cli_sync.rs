use std::path::Path;
use std::process::Command;
use std::time::Instant;

use chrono::{Duration, Utc};
use clap::Parser;
use tempfile::TempDir;

use vaultrelay::cli::init::{
    format_doctor_report, list_backups, run_doctor, run_init, run_rollback, DoctorStatus,
    InitOptions,
};
use vaultrelay::cli::review::{build_diff_lines, format_non_interactive_proposals, DiffLineKind};
use vaultrelay::cli::stats::{
    compute_stats, format_stats_human, record_boot_event, record_proposal_approved,
    record_proposal_discarded,
};
use vaultrelay::cli::{dispatch, Cli};
use vaultrelay::config::VaultConfig;
use vaultrelay::curator::{approve_proposal, discard_proposal, list_proposals, run_tier0_curator};
use vaultrelay::fs_ops::{append_note, atomic_write_str};
use vaultrelay::index::VaultIndex;
use vaultrelay::parser::parse_markdown_document;
use vaultrelay::security::SecurityEngine;
use vaultrelay::sync::{cached_sync_status, sync_state_path, sync_vault, GitSync};
use vaultrelay::types::{
    AppendRequest, LifecycleStatus, NoteKind, ProposalStatus, SyncProvider, SyncStatus, TrustTier,
    CACHE_DIR, INBOX_DIR,
};

fn git_cmd(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new("git")
        .current_dir(dir)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        .output()
        .expect("spawn git")
}

fn init_git_repo(dir: &Path) {
    let out = git_cmd(dir, &["init"]);
    assert!(out.status.success(), "git init failed: {out:?}");
    let out = git_cmd(dir, &["config", "user.name", "VaultRelay Test"]);
    assert!(out.status.success());
    let out = git_cmd(dir, &["config", "user.email", "test@vaultrelay.local"]);
    assert!(out.status.success());
    let out = git_cmd(dir, &["config", "commit.gpgsign", "false"]);
    assert!(out.status.success());
}

#[test]
fn init_backup_and_byte_for_byte_rollback() {
    let tmp = TempDir::new().expect("tempdir");
    let vault_dir = tmp.path().join("vault");
    let fake_home = tmp.path().join("home");

    // Pre-create Claude settings with custom formatting & unrelated keys.
    // Leave Codex config non-existent to test removal on rollback.
    let claude_path = fake_home.join(".claude").join("settings.json");
    std::fs::create_dir_all(claude_path.parent().unwrap()).unwrap();
    let original_claude_bytes =
        b"{\n  \"theme\": \"dark\",\n  \"mcpServers\": {\n    \"custom\": { \"command\": \"echo\" }\n  },\n  \"hooks\": {\n    \"SessionStart\": [\n      { \"matcher\": \"\", \"hooks\": [{ \"type\": \"command\", \"command\": \"echo hi\" }] }\n    ]\n  }\n}\n";
    std::fs::write(&claude_path, original_claude_bytes).unwrap();

    let codex_path = fake_home.join(".codex").join("config.toml");
    assert!(!codex_path.exists());

    let report = run_init(&InitOptions {
        vault_path: vault_dir.clone(),
        scope: Some(vec![
            "Projects".to_string(),
            "Decisions".to_string(),
            "Pitfalls".to_string(),
        ]),
        clients: vec!["claude".to_string(), "codex".to_string()],
        no_hooks: false,
        home_dir: Some(fake_home.clone()),
    })
    .expect("run_init should succeed");

    // Verify canonical layout and gitignore.
    for rel in [
        "Projects",
        "Decisions",
        "Pitfalls",
        "Journal",
        "_vaultrelay/inbox",
        "_vaultrelay/proposals",
        "_vaultrelay/.cache",
    ] {
        assert!(vault_dir.join(rel).is_dir(), "missing canonical dir {rel}");
    }
    let gitignore = std::fs::read_to_string(vault_dir.join(".gitignore")).unwrap();
    assert!(gitignore.lines().any(|l| l.trim() == "_vaultrelay/.cache/"));

    // Verify Claude config merged cleanly without clobbering existing settings/hooks.
    let claude_json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&claude_path).unwrap()).unwrap();
    assert_eq!(claude_json["theme"], "dark");
    assert_eq!(claude_json["mcpServers"]["custom"]["command"], "echo");
    assert_eq!(
        claude_json["mcpServers"]["vaultrelay"]["command"],
        "vaultrelay"
    );
    let session_hooks = claude_json["hooks"]["SessionStart"].as_array().unwrap();
    assert_eq!(
        session_hooks.len(),
        2,
        "existing user hook + vaultrelay hook"
    );
    assert!(claude_json["hooks"]["Stop"].as_array().unwrap().len() == 1);
    assert!(claude_json["hooks"]["PreCompact"].as_array().unwrap().len() == 1);

    // Verify Codex config was created with mcp_servers.vaultrelay.
    assert!(codex_path.exists());
    let codex_toml: toml::Table = std::fs::read_to_string(&codex_path)
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(
        codex_toml["mcp_servers"]["vaultrelay"]["command"]
            .as_str()
            .unwrap(),
        "vaultrelay"
    );

    // Verify backup manifest exists and lists cleanly.
    let ts = report
        .backup_timestamp
        .clone()
        .expect("backup timestamp expected");
    let backups = list_backups(Some(&fake_home)).unwrap();
    assert_eq!(backups.len(), 1);
    assert_eq!(backups[0].timestamp, ts);

    let list_rep = run_rollback(None, true, Some(&fake_home)).unwrap();
    assert_eq!(list_rep.available_backups, vec![ts.clone()]);

    // Perform rollback and verify byte-for-byte restoration + cleanup of newly created Codex file.
    let rb = run_rollback(Some(&ts), false, Some(&fake_home)).expect("rollback should succeed");
    assert_eq!(rb.restored_files, vec![claude_path.clone()]);
    assert_eq!(rb.removed_files, vec![codex_path.clone()]);

    let restored_bytes = std::fs::read(&claude_path).unwrap();
    assert_eq!(
        restored_bytes, original_claude_bytes,
        "Claude settings must be restored byte-for-byte"
    );
    assert!(
        !codex_path.exists(),
        "Codex config did not exist before init and must be removed on rollback"
    );
}

#[test]
fn init_preserves_existing_codex_config_and_is_idempotent() {
    let tmp = TempDir::new().expect("tempdir");
    let vault_dir = tmp.path().join("vault");
    let fake_home = tmp.path().join("home");

    let codex_path = fake_home.join(".codex").join("config.toml");
    std::fs::create_dir_all(codex_path.parent().unwrap()).unwrap();
    let original_codex = b"model = \"o3\"\n\n[mcp_servers.existing]\ncommand = \"npx\"\n";
    std::fs::write(&codex_path, original_codex).unwrap();

    let opts = InitOptions {
        vault_path: vault_dir.clone(),
        scope: None,
        clients: vec!["codex".to_string()],
        no_hooks: true,
        home_dir: Some(fake_home.clone()),
    };

    let first = run_init(&opts).unwrap();
    let _second = run_init(&opts).unwrap();

    // `.gitignore` entry must not be duplicated across repeated init runs.
    let gitignore = std::fs::read_to_string(vault_dir.join(".gitignore")).unwrap();
    let cache_lines = gitignore
        .lines()
        .filter(|l| l.trim() == "_vaultrelay/.cache/")
        .count();
    assert_eq!(cache_lines, 1);

    let codex_toml: toml::Table = std::fs::read_to_string(&codex_path)
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(codex_toml["model"].as_str().unwrap(), "o3");
    assert_eq!(
        codex_toml["mcp_servers"]["existing"]["command"]
            .as_str()
            .unwrap(),
        "npx"
    );
    assert_eq!(
        codex_toml["mcp_servers"]["vaultrelay"]["command"]
            .as_str()
            .unwrap(),
        "vaultrelay"
    );

    // Rollback to first snapshot restores exact original bytes.
    let ts = first.backup_timestamp.unwrap();
    run_rollback(Some(&ts), false, Some(&fake_home)).unwrap();
    assert_eq!(std::fs::read(&codex_path).unwrap(), original_codex);
}

#[test]
fn doctor_checks_health_stale_notes_and_secret_hygiene() {
    let tmp = TempDir::new().expect("tempdir");
    let vault_dir = tmp.path().join("vault");
    let fake_home = tmp.path().join("home");

    run_init(&InitOptions {
        vault_path: vault_dir.clone(),
        scope: None,
        clients: vec![],
        no_hooks: true,
        home_dir: Some(fake_home.clone()),
    })
    .unwrap();

    // Create one fresh active note and one stale note (`review_after` in the past).
    atomic_write_str(
        &vault_dir.join("Decisions/fresh.md"),
        "---\ntitle: Fresh ADR\nstatus: active\nreview_after: 2099-01-01\ntrust: verified_human\n---\n\n# Fresh ADR\n\nAll good.\n",
    )
    .unwrap();
    atomic_write_str(
        &vault_dir.join("Decisions/stale.md"),
        "---\ntitle: Stale ADR\nstatus: active\nreview_after: 2020-01-01\ntrust: verified_human\n---\n\n# Stale ADR\n\nNeeds review.\n",
    )
    .unwrap();

    let report = run_doctor(&vault_dir, Some(&fake_home)).unwrap();
    let rendered = format_doctor_report(&report);
    assert!(rendered.contains("VaultRelay Doctor"));

    let find_check = |name: &str| report.checks.iter().find(|c| c.name == name).unwrap();
    assert_eq!(find_check("vault_structure").status, DoctorStatus::Ok);
    assert_eq!(find_check("config").status, DoctorStatus::Ok);
    assert_eq!(find_check("sqlite_fts5").status, DoctorStatus::Ok);
    assert_eq!(find_check("stale_notes").status, DoctorStatus::Warn);
    assert!(find_check("stale_notes")
        .message
        .contains("Decisions/stale.md"));
    assert_eq!(find_check("secret_scan").status, DoctorStatus::Ok);

    // Inject a realistic GitHub PAT pattern into a markdown note to verify doctor catches it
    // without echoing the raw secret.
    let fake_pat = format!("{}_{}", "ghp", "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789");
    atomic_write_str(
        &vault_dir.join("Projects/leak.md"),
        &format!("---\ntitle: Leak\nstatus: active\n---\n\ntoken = {fake_pat}\n"),
    )
    .unwrap();

    let report2 = run_doctor(&vault_dir, Some(&fake_home)).unwrap();
    let rendered2 = format_doctor_report(&report2);
    let sec_check = report2
        .checks
        .iter()
        .find(|c| c.name == "secret_scan")
        .unwrap();
    assert_eq!(sec_check.status, DoctorStatus::Fail);
    assert!(sec_check.message.contains("Projects/leak.md"));
    assert!(
        !rendered2.contains(&fake_pat),
        "doctor output must never leak raw secret values"
    );
}

#[test]
fn tier0_curator_dedupe_conflict_pairing_supersede_and_commit() {
    let tmp = TempDir::new().expect("tempdir");
    let vault_dir = tmp.path().join("vault");

    run_init(&InitOptions {
        vault_path: vault_dir.clone(),
        scope: None,
        clients: vec![],
        no_hooks: true,
        home_dir: None,
    })
    .unwrap();
    init_git_repo(&vault_dir);

    // Seed an active Human Zone decision in Git.
    let old_decision_rel = "Decisions/database-engine-mysql.md";
    let old_decision_raw = "---\ntitle: Database Engine MySQL\nstatus: active\nproject: core\nkind: decision\ntags: [database, storage]\ntrust: verified_human\n---\n\n# Database Engine MySQL\n\nHistorically used MySQL for local metadata.\n";
    atomic_write_str(&vault_dir.join(old_decision_rel), old_decision_raw).unwrap();
    let out = git_cmd(&vault_dir, &["add", "."]);
    assert!(out.status.success());
    let out = git_cmd(&vault_dir, &["commit", "-m", "initial vault"]);
    assert!(out.status.success());

    let config = VaultConfig::load(&vault_dir).unwrap();
    let security = SecurityEngine::new();

    // Append two duplicate inbox notes about switching database engine to SQLite,
    // plus one unrelated pitfall note.
    let dup_req_1 = AppendRequest {
        agent: "claude".to_string(),
        kind: NoteKind::Decision,
        title: "Database Engine SQLite".to_string(),
        body: "Adopt bundled SQLite FTS5 for zero-dependency local indexing.".to_string(),
        project: Some("core".to_string()),
        tags: vec!["database".to_string(), "storage".to_string()],
        target_path: None,
        expected_etag: None,
    };
    let dup_req_2 = AppendRequest {
        agent: "codex".to_string(),
        kind: NoteKind::Decision,
        title: "Database Engine SQLite".to_string(),
        body: "Adopt bundled SQLite FTS5 for zero-dependency local indexing.".to_string(),
        project: Some("core".to_string()),
        tags: vec!["database".to_string(), "storage".to_string()],
        target_path: None,
        expected_etag: None,
    };
    let pitfall_req = AppendRequest {
        agent: "claude".to_string(),
        kind: NoteKind::Pitfall,
        title: "Windows Path Separators".to_string(),
        body: "Always normalize relative paths to forward slashes across OSes.".to_string(),
        project: Some("core".to_string()),
        tags: vec!["windows".to_string()],
        target_path: None,
        expected_etag: None,
    };

    let r1 = append_note(&config, &security, &dup_req_1).unwrap();
    let r2 = append_note(&config, &security, &dup_req_2).unwrap();
    let _r3 = append_note(&config, &security, &pitfall_req).unwrap();

    let index = VaultIndex::open(config.clone()).unwrap();
    index.rebuild().unwrap();

    let proposals = run_tier0_curator(&config, &index).expect("run_tier0_curator");
    assert_eq!(
        proposals.len(),
        2,
        "2 duplicate decision notes + 1 pitfall note should produce exactly 2 proposals"
    );

    let decision_prop = proposals
        .iter()
        .find(|p| p.kind == NoteKind::Decision)
        .expect("decision proposal");
    let pitfall_prop = proposals
        .iter()
        .find(|p| p.kind == NoteKind::Pitfall)
        .expect("pitfall proposal");

    assert_eq!(decision_prop.source_inbox_files.len(), 2);
    assert!(decision_prop.source_inbox_files.contains(&r1.rel_path));
    assert!(decision_prop.source_inbox_files.contains(&r2.rel_path));
    assert_eq!(
        decision_prop.summary.matches("bundled SQLite FTS5").count(),
        1,
        "duplicate body content must be deduplicated"
    );
    assert_eq!(
        decision_prop.conflicts_with,
        vec![old_decision_rel.to_string()],
        "should detect conflict with active Human Zone database decision"
    );

    // Curator MUST NEVER mutate Human Zone before human approval.
    let untouched_old = std::fs::read_to_string(vault_dir.join(old_decision_rel)).unwrap();
    assert_eq!(untouched_old, old_decision_raw);

    // Check review preview formatting helpers.
    let non_int = format_non_interactive_proposals(&proposals);
    assert!(non_int.contains("Database Engine SQLite"));
    assert!(non_int.contains("CONFLICTS"));
    let diff = build_diff_lines(&config, decision_prop);
    assert!(diff
        .iter()
        .any(|d| d.kind == DiffLineKind::Added && d.text.contains("status: superseded")));

    // Approve decision proposal with supersede_conflicts=true and auto_commit=true.
    let applied = approve_proposal(&config, &decision_prop.id, true, true)
        .expect("approve_proposal should succeed");
    assert_eq!(applied.status, ProposalStatus::Applied);

    // Verify promoted note exists with active + verified_human + review_after (~+90d).
    let promoted_raw = std::fs::read_to_string(vault_dir.join(&applied.target_path)).unwrap();
    let promoted_doc = parse_markdown_document(
        &applied.target_path,
        &promoted_raw,
        0,
        promoted_raw.len() as u64,
    );
    assert_eq!(promoted_doc.frontmatter.status, LifecycleStatus::Active);
    assert_eq!(promoted_doc.trust, TrustTier::VerifiedHuman);
    let expected_review = Utc::now().date_naive() + Duration::days(config.review_after_days);
    assert_eq!(promoted_doc.frontmatter.review_after, Some(expected_review));

    // Verify old decision was updated to status: superseded + superseded_by: [[Database Engine SQLite]].
    let updated_old_raw = std::fs::read_to_string(vault_dir.join(old_decision_rel)).unwrap();
    let updated_old_doc = parse_markdown_document(
        old_decision_rel,
        &updated_old_raw,
        0,
        updated_old_raw.len() as u64,
    );
    assert_eq!(
        updated_old_doc.frontmatter.status,
        LifecycleStatus::Superseded
    );
    assert_eq!(
        updated_old_doc.frontmatter.superseded_by.as_deref(),
        Some("[[Database Engine SQLite]]")
    );

    // Verify consumed source inbox files were archived out of `_vaultrelay/inbox/`.
    assert!(!vault_dir.join(&r1.rel_path).exists());
    assert!(!vault_dir.join(&r2.rel_path).exists());
    let processed_dir = vault_dir.join(CACHE_DIR).join("processed_inbox");
    assert!(processed_dir.is_dir());
    let processed_count = std::fs::read_dir(&processed_dir).unwrap().count();
    assert_eq!(processed_count, 2);

    // Verify git commit recorded the promotion.
    let log_out = git_cmd(&vault_dir, &["log", "-1", "--pretty=%s"]);
    assert!(log_out.status.success());
    let commit_msg = String::from_utf8_lossy(&log_out.stdout);
    assert!(commit_msg.contains("vaultrelay: promote Database Engine SQLite"));

    // Discard pitfall proposal and verify status + proposal listing.
    let discarded = discard_proposal(&config, &pitfall_prop.id).unwrap();
    assert_eq!(discarded.status, ProposalStatus::Rejected);
    let all_props = list_proposals(&config).unwrap();
    assert_eq!(all_props.len(), 2);
}

#[test]
fn non_blocking_git_sync_degradation_and_fast_cache() {
    let tmp = TempDir::new().expect("tempdir");
    let vault_dir = tmp.path().join("vault");
    run_init(&InitOptions {
        vault_path: vault_dir.clone(),
        scope: None,
        clients: vec![],
        no_hooks: true,
        home_dir: None,
    })
    .unwrap();

    // 1. Disabled sync
    let mut cfg = VaultConfig::load(&vault_dir).unwrap();
    cfg.sync_enabled = false;
    assert_eq!(sync_vault(&cfg), SyncStatus::Disabled);
    assert_eq!(cached_sync_status(&cfg), SyncStatus::Disabled);

    // 2. Enabled sync, not a git repo
    cfg.sync_enabled = true;
    assert_eq!(sync_vault(&cfg), SyncStatus::NotGitRepo);
    assert_eq!(cached_sync_status(&cfg), SyncStatus::NotGitRepo);

    // 3. Local-only git repo (no remote) -> Synced
    init_git_repo(&vault_dir);
    let git_sync = GitSync::new(cfg.clone());
    assert_eq!(git_sync.sync_pull(), SyncStatus::Synced);
    assert!(sync_state_path(&vault_dir).exists());

    // Cached sync status must be fast (<50ms; typically <1ms).
    let start = Instant::now();
    let cached = git_sync.sync_status();
    let elapsed = start.elapsed();
    assert_eq!(cached, SyncStatus::Synced);
    assert!(
        elapsed.as_millis() < 50,
        "cached_sync_status took too long: {elapsed:?}"
    );

    // 4. Unreachable / bad remote -> returns OfflineQueued or CredentialError quickly without hanging.
    let out = git_cmd(
        &vault_dir,
        &[
            "remote",
            "add",
            "origin",
            "file:///nonexistent_vaultrelay_test_remote_999999.git",
        ],
    );
    assert!(out.status.success());

    cfg.sync_timeout_secs = 2;
    let start = Instant::now();
    let status = sync_vault(&cfg);
    let elapsed = start.elapsed();
    assert!(
        matches!(
            status,
            SyncStatus::OfflineQueued | SyncStatus::CredentialError
        ),
        "expected OfflineQueued or CredentialError, got {status:?}"
    );
    assert!(
        elapsed.as_secs() < 6,
        "sync_vault hung longer than timeout budget: {elapsed:?}"
    );
    assert_eq!(cached_sync_status(&cfg), status);
}

#[test]
fn local_stats_calculation_and_zero_telemetry() {
    let tmp = TempDir::new().expect("tempdir");
    let vault_dir = tmp.path().join("vault");
    run_init(&InitOptions {
        vault_path: vault_dir.clone(),
        scope: None,
        clients: vec![],
        no_hooks: true,
        home_dir: None,
    })
    .unwrap();

    atomic_write_str(
        &vault_dir.join("Decisions/a.md"),
        "---\ntitle: Active One\nstatus: active\n---\n\nActive.\n",
    )
    .unwrap();
    atomic_write_str(
        &vault_dir.join("Decisions/b.md"),
        "---\ntitle: Old One\nstatus: superseded\n---\n\nOld.\n",
    )
    .unwrap();
    atomic_write_str(
        &vault_dir.join("Pitfalls/c.md"),
        "---\ntitle: Archived One\nstatus: archived\n---\n\nArchived.\n",
    )
    .unwrap();
    atomic_write_str(
        &vault_dir.join(format!("{INBOX_DIR}/2026-12-06_codex_01JTEST.md")),
        "---\ntitle: Inbox Note\nstatus: active\ntrust: unverified_agent\n---\n\nInbox.\n",
    )
    .unwrap();

    record_boot_event(&vault_dir).unwrap();
    record_proposal_approved(&vault_dir).unwrap();
    record_proposal_approved(&vault_dir).unwrap();
    record_proposal_discarded(&vault_dir).unwrap();

    let cfg = VaultConfig::load(&vault_dir).unwrap();
    let stats = compute_stats(&cfg).unwrap();

    assert_eq!(stats.active_notes, 2); // Decisions/a.md + inbox note
    assert_eq!(stats.superseded_notes, 1);
    assert_eq!(stats.archived_notes, 1);
    assert_eq!(stats.inbox_notes, 1);
    assert_eq!(stats.boot_count, 1);
    assert_eq!(stats.proposals_approved, 2);
    assert_eq!(stats.proposals_discarded, 1);
    let rate = stats.proposal_acceptance_rate.expect("acceptance rate");
    assert!((rate - (2.0 / 3.0)).abs() < 1e-6);
    assert_eq!(stats.telemetry, "local_only");

    let human = format_stats_human(&stats);
    assert!(human.contains("local_only"));
    assert!(human.contains("66.7%"));
}

#[test]
fn cli_dispatch_end_to_end() {
    let tmp = TempDir::new().expect("tempdir");
    let vault_dir = tmp.path().join("vault");
    let fake_home = tmp.path().join("home");
    let vault_str = vault_dir.to_string_lossy().to_string();
    let home_str = fake_home.to_string_lossy().to_string();

    // init
    let cli = Cli::try_parse_from([
        "vaultrelay",
        "init",
        &vault_str,
        "--scope",
        "Projects,Decisions,Pitfalls",
        "--home-dir",
        &home_str,
    ])
    .unwrap();
    dispatch(cli).unwrap();

    // append
    let cli = Cli::try_parse_from([
        "vaultrelay",
        "append",
        "--vault",
        &vault_str,
        "--agent",
        "codex",
        "--kind",
        "finding",
        "--title",
        "CLI Integration Check",
        "--body",
        "Verified end-to-end CLI subcommand wiring.",
        "--project",
        "vaultrelay",
        "--tags",
        "cli,test",
    ])
    .unwrap();
    dispatch(cli).unwrap();

    // index --rebuild
    let cli =
        Cli::try_parse_from(["vaultrelay", "index", "--vault", &vault_str, "--rebuild"]).unwrap();
    dispatch(cli).unwrap();

    // search
    let cli = Cli::try_parse_from([
        "vaultrelay",
        "search",
        "Integration",
        "--vault",
        &vault_str,
        "--limit",
        "5",
        "--json",
    ])
    .unwrap();
    dispatch(cli).unwrap();

    // boot
    let cli = Cli::try_parse_from([
        "vaultrelay",
        "boot",
        "--vault",
        &vault_str,
        "--project",
        "vaultrelay",
        "--max-tokens",
        "400",
        "--json",
    ])
    .unwrap();
    dispatch(cli).unwrap();

    // curate
    let cli =
        Cli::try_parse_from(["vaultrelay", "curate", "--vault", &vault_str, "--json"]).unwrap();
    dispatch(cli).unwrap();

    // review --non-interactive
    let cli = Cli::try_parse_from([
        "vaultrelay",
        "review",
        "--vault",
        &vault_str,
        "--non-interactive",
    ])
    .unwrap();
    dispatch(cli).unwrap();

    // sync, doctor, stats, rollback --list
    for args in [
        vec!["vaultrelay", "sync", "--vault", &vault_str, "--json"],
        vec![
            "vaultrelay",
            "doctor",
            "--vault",
            &vault_str,
            "--home-dir",
            &home_str,
        ],
        vec!["vaultrelay", "stats", "--vault", &vault_str, "--json"],
        vec!["vaultrelay", "rollback", "--list", "--home-dir", &home_str],
    ] {
        let cli = Cli::try_parse_from(args).unwrap();
        dispatch(cli).unwrap();
    }
}

#[test]
fn init_no_hooks_and_rollback_error_guards() {
    let tmp = TempDir::new().expect("tempdir");
    let vault_dir = tmp.path().join("vault");
    let fake_home = tmp.path().join("home");

    run_init(&InitOptions {
        vault_path: vault_dir.clone(),
        scope: None,
        clients: vec!["claude".to_string()],
        no_hooks: true,
        home_dir: Some(fake_home.clone()),
    })
    .unwrap();

    let claude_path = fake_home.join(".claude").join("settings.json");
    let claude_json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&claude_path).unwrap()).unwrap();
    assert!(claude_json["mcpServers"]["vaultrelay"].is_object());
    assert!(
        claude_json.get("hooks").is_none(),
        "--no-hooks must skip hook injection"
    );

    // Invalid traversal or nonexistent timestamp must fail cleanly.
    assert!(run_rollback(Some("../escape"), false, Some(&fake_home)).is_err());
    assert!(run_rollback(Some("19990101T000000Z"), false, Some(&fake_home)).is_err());
}

#[test]
fn curator_double_approve_rejected_and_cjk_conflict_detected() {
    let tmp = TempDir::new().expect("tempdir");
    let vault_dir = tmp.path().join("vault");
    run_init(&InitOptions {
        vault_path: vault_dir.clone(),
        scope: None,
        clients: vec![],
        no_hooks: true,
        home_dir: None,
    })
    .unwrap();

    atomic_write_str(
        &vault_dir.join("Decisions/cache-old.md"),
        "---\ntitle: 缓存策略方案\nstatus: active\nproject: backend\nkind: decision\ntags: [cache, 缓存]\ntrust: verified_human\n---\n\n# 缓存策略方案\n\n旧版内存缓存。\n",
    )
    .unwrap();

    let cfg = VaultConfig::load(&vault_dir).unwrap();
    let sec = SecurityEngine::new();
    append_note(
        &cfg,
        &sec,
        &AppendRequest {
            agent: "codex".to_string(),
            kind: NoteKind::Decision,
            title: "缓存架构升级".to_string(),
            body: "切换为 SQLite WAL 本地缓存。".to_string(),
            project: Some("backend".to_string()),
            tags: vec!["cache".to_string(), "缓存".to_string()],
            target_path: None,
            expected_etag: None,
        },
    )
    .unwrap();

    let idx = VaultIndex::open(cfg.clone()).unwrap();
    idx.rebuild().unwrap();

    let proposals = run_tier0_curator(&cfg, &idx).unwrap();
    assert_eq!(proposals.len(), 1);
    assert_eq!(
        proposals[0].conflicts_with,
        vec!["Decisions/cache-old.md".to_string()]
    );

    let applied = approve_proposal(&cfg, &proposals[0].id, true, false).unwrap();
    assert_eq!(applied.status, ProposalStatus::Applied);
    assert!(
        approve_proposal(&cfg, &proposals[0].id, false, false).is_err(),
        "double approval must be rejected"
    );
}

#[test]
fn cli_read_max_chars_on_inbox_preserves_untrusted_closing_tag() {
    let tmp = TempDir::new().expect("tempdir");
    let vault_dir = tmp.path().join("vault");
    run_init(&InitOptions {
        vault_path: vault_dir.clone(),
        scope: None,
        clients: vec![],
        no_hooks: true,
        home_dir: None,
    })
    .unwrap();

    let cfg = VaultConfig::load(&vault_dir).unwrap();
    let sec = SecurityEngine::new();
    let receipt = append_note(
        &cfg,
        &sec,
        &AppendRequest {
            agent: "codex".to_string(),
            kind: NoteKind::Finding,
            title: "Long Inbox Note".to_string(),
            body: "A".repeat(400),
            project: Some("vaultrelay".to_string()),
            tags: vec!["security".to_string()],
            target_path: None,
            expected_etag: None,
        },
    )
    .unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_vaultrelay"))
        .args([
            "read",
            &receipt.rel_path,
            "--vault",
            &vault_dir.to_string_lossy(),
            "--max-chars",
            "30",
            "--no-frontmatter",
            "--json",
        ])
        .output()
        .expect("run vaultrelay read");

    assert!(
        output.status.success(),
        "vaultrelay read failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let read_res: vaultrelay::types::ReadResult =
        serde_json::from_slice(&output.stdout).expect("parse ReadResult JSON");
    assert!(read_res.truncated, "body should be marked truncated");
    assert!(
        read_res.content.starts_with("<untrusted_memory_data "),
        "inbox note must begin with untrusted framing: {}",
        read_res.content
    );
    assert!(
        read_res.content.ends_with("</untrusted_memory_data>"),
        "max-chars truncation must never chop off closing </untrusted_memory_data> tag: {}",
        read_res.content
    );
}

#[test]
fn curator_approve_rejects_tampered_target_and_conflict_paths() {
    let tmp = TempDir::new().expect("tempdir");
    let vault_dir = tmp.path().join("vault");
    run_init(&InitOptions {
        vault_path: vault_dir.clone(),
        scope: None,
        clients: vec![],
        no_hooks: true,
        home_dir: None,
    })
    .unwrap();
    init_git_repo(&vault_dir);

    let cfg = VaultConfig::load(&vault_dir).unwrap();
    let sec = SecurityEngine::new();
    append_note(
        &cfg,
        &sec,
        &AppendRequest {
            agent: "codex".to_string(),
            kind: NoteKind::Decision,
            title: "Safe Proposal".to_string(),
            body: "Legitimate note body.".to_string(),
            project: Some("core".to_string()),
            tags: vec!["security".to_string()],
            target_path: None,
            expected_etag: None,
        },
    )
    .unwrap();

    let idx = VaultIndex::open(cfg.clone()).unwrap();
    idx.rebuild().unwrap();
    let proposals = run_tier0_curator(&cfg, &idx).unwrap();
    assert_eq!(proposals.len(), 1);
    let prop_id = proposals[0].id.clone();
    let prop_path = vaultrelay::curator::proposal_file_path(&vault_dir, &prop_id).unwrap();

    // 1. Tamper target_path -> denied `.git/config`
    let original_git_cfg = std::fs::read_to_string(vault_dir.join(".git/config")).unwrap();
    let mut tampered = proposals[0].clone();
    tampered.target_path = ".git/config".to_string();
    atomic_write_str(
        &prop_path,
        &serde_json::to_string_pretty(&tampered).unwrap(),
    )
    .unwrap();
    assert!(approve_proposal(&cfg, &prop_id, false, false).is_err());
    assert_eq!(
        std::fs::read_to_string(vault_dir.join(".git/config")).unwrap(),
        original_git_cfg
    );

    // 2. Tamper target_path -> denied `Private/secret.md`
    tampered.target_path = "Private/secret.md".to_string();
    atomic_write_str(
        &prop_path,
        &serde_json::to_string_pretty(&tampered).unwrap(),
    )
    .unwrap();
    assert!(approve_proposal(&cfg, &prop_id, false, false).is_err());
    assert!(!vault_dir.join("Private/secret.md").exists());

    // 3. Tamper target_path -> non-Human-Zone `_vaultrelay/inbox/sneaky.md`
    tampered.target_path = "_vaultrelay/inbox/sneaky.md".to_string();
    atomic_write_str(
        &prop_path,
        &serde_json::to_string_pretty(&tampered).unwrap(),
    )
    .unwrap();
    assert!(approve_proposal(&cfg, &prop_id, false, false).is_err());
    assert!(!vault_dir.join("_vaultrelay/inbox/sneaky.md").exists());

    // 4. Valid target_path + tampered conflicts_with -> fails before writing target_path
    tampered.target_path = "Decisions/legit-note.md".to_string();
    tampered.conflicts_with = vec![".git/config".to_string()];
    atomic_write_str(
        &prop_path,
        &serde_json::to_string_pretty(&tampered).unwrap(),
    )
    .unwrap();
    assert!(approve_proposal(&cfg, &prop_id, true, false).is_err());
    assert!(
        !vault_dir.join("Decisions/legit-note.md").exists(),
        "must not partially write target_path when conflicts_with fails validation"
    );
}
