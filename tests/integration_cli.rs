use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use serde_json::{json, Value};
use tempfile::TempDir;

use vaultrelay::types::{
    AppendReceipt, BootResult, Proposal, ReadResult, SearchResponse, TrustTier, WhoamiDiffResult,
};

fn vaultrelay_bin() -> &'static str {
    env!("CARGO_BIN_EXE_vaultrelay")
}

fn run_cli(args: &[&str]) -> Output {
    Command::new(vaultrelay_bin())
        .args(args)
        .output()
        .expect("execute vaultrelay binary")
}

fn assert_ok(out: &Output, label: &str) -> String {
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(
        out.status.success(),
        "{label} failed with status {:?}\nstdout:\n{stdout}\nstderr:\n{stderr}",
        out.status.code()
    );
    stdout
}

fn write_human_note(vault_root: &Path, rel_path: &str, content: &str) {
    let full = vault_root.join(rel_path);
    if let Some(parent) = full.parent() {
        fs::create_dir_all(parent).expect("create parent dirs");
    }
    fs::write(full, content).expect("write human note");
}

/// End-to-end compiled binary test exercising:
/// `init` -> `doctor` -> `append` -> `index` -> `search --json` -> `read --json`
/// -> `boot --json` -> `curate` -> `review --non-interactive` -> `stats --json` -> `rollback`
/// (verifying byte-for-byte restoration of pre-existing Claude & Codex config files).
#[test]
fn cli_full_e2e_lifecycle_and_byte_for_byte_rollback() {
    let tmp = TempDir::new().expect("create temp dir");
    let vault_dir = tmp.path().join("obsidian_vault");
    let fake_home = tmp.path().join("fake_home");

    // Pre-create both Claude Code and Codex config files with custom whitespace & user keys.
    let claude_path = fake_home.join(".claude").join("settings.json");
    fs::create_dir_all(claude_path.parent().unwrap()).unwrap();
    let original_claude_bytes = br#"{
  "theme": "solarized-dark",
  "mcpServers": {
    "existing-server": {
      "command": "node",
      "args": ["server.js"]
    }
  },
  "hooks": {
    "SessionStart": [
      { "matcher": "", "hooks": [{ "type": "command", "command": "echo existing-hook" }] }
    ]
  }
}
"#;
    fs::write(&claude_path, original_claude_bytes).unwrap();

    let codex_path = fake_home.join(".codex").join("config.toml");
    fs::create_dir_all(codex_path.parent().unwrap()).unwrap();
    let original_codex_bytes = b"# Existing user Codex config\nmodel = \"o3\"\n\n[mcp_servers.custom]\ncommand = \"custom-mcp\"\n";
    fs::write(&codex_path, original_codex_bytes).unwrap();

    let vault_str = vault_dir.to_str().unwrap();
    let home_str = fake_home.to_str().unwrap();

    // 1. init
    let init_out = run_cli(&[
        "init",
        vault_str,
        "--clients",
        "claude,codex",
        "--home-dir",
        home_str,
    ]);
    let init_stdout = assert_ok(&init_out, "vaultrelay init");
    assert!(init_stdout.contains("Initialized VaultRelay vault"));
    assert!(init_stdout.contains("Backup snapshot:"));
    assert!(vault_dir.join("_vaultrelay/config.toml").is_file());
    assert!(vault_dir.join(".gitignore").is_file());

    // Confirm client configs were genuinely updated before rollback.
    let modified_claude = fs::read_to_string(&claude_path).unwrap();
    assert!(modified_claude.contains("vaultrelay"));
    assert!(modified_claude.contains("existing-server"));
    let modified_codex = fs::read_to_string(&codex_path).unwrap();
    assert!(modified_codex.contains("vaultrelay"));
    assert!(modified_codex.contains("custom-mcp"));

    // Seed one verified human decision note alongside agent writes.
    write_human_note(
        &vault_dir,
        "Decisions/ADR-001-Database.md",
        "---\ntitle: \"Use Bundled SQLite FTS5\"\nstatus: active\nproject: alpha\nkind: decision\ntags: [sqlite, fts5]\n---\n\n# Use Bundled SQLite FTS5\n\nSingle binary zero-dependency FTS5 storage.\n",
    );

    // 2. doctor --json
    let doctor_out = run_cli(&[
        "doctor",
        "--vault",
        vault_str,
        "--home-dir",
        home_str,
        "--json",
    ]);
    let doctor_stdout = assert_ok(&doctor_out, "vaultrelay doctor --json");
    let doctor_json: Value = serde_json::from_str(&doctor_stdout).expect("valid doctor JSON");
    let checks = doctor_json["checks"].as_array().expect("checks array");
    assert!(!checks.is_empty());
    assert!(
        !checks.iter().any(|c| c["status"] == "fail"),
        "doctor reported unexpected failure: {doctor_stdout}"
    );

    // 3. append --json (safe note)
    let append_out = run_cli(&[
        "append",
        "--vault",
        vault_str,
        "--agent",
        "claude",
        "--kind",
        "pitfall",
        "--title",
        "SQLite WAL Lock Timeout",
        "--body",
        "Always enable WAL mode and busy_timeout=3000ms for concurrent MCP access.",
        "--project",
        "alpha",
        "--tags",
        "sqlite,wal",
        "--json",
    ]);
    let append_stdout = assert_ok(&append_out, "vaultrelay append --json");
    let receipt: AppendReceipt =
        serde_json::from_str(&append_stdout).expect("valid AppendReceipt JSON");
    assert!(receipt.rel_path.starts_with("_vaultrelay/inbox/"));
    assert_eq!(receipt.trust, TrustTier::UnverifiedAgent);
    assert!(vault_dir.join(&receipt.rel_path).is_file());

    // 3b. Verify secret rejection on CLI append exits non-zero and never leaks raw secret.
    let fake_secret = format!("{}{}", "ghp_", "9xK2mP4qR7sT1uV3wX5yZ8aB0cD2eF4gH6iJ");
    let bad_append = run_cli(&[
        "append",
        "--vault",
        vault_str,
        "--agent",
        "claude",
        "--kind",
        "finding",
        "--title",
        "Leaked Token",
        "--body",
        &format!("token={fake_secret}"),
    ]);
    assert!(
        !bad_append.status.success(),
        "append with secret must exit non-zero"
    );
    let combined_bad = format!(
        "{}{}",
        String::from_utf8_lossy(&bad_append.stdout),
        String::from_utf8_lossy(&bad_append.stderr)
    );
    assert!(
        !combined_bad.contains(&fake_secret),
        "CLI error leaked raw secret"
    );

    // 4. index --rebuild --json
    let index_out = run_cli(&["index", "--vault", vault_str, "--rebuild", "--json"]);
    let index_stdout = assert_ok(&index_out, "vaultrelay index --rebuild --json");
    let index_json: Value = serde_json::from_str(&index_stdout).expect("valid index JSON");
    assert_eq!(index_json["indexed"].as_u64(), Some(2));
    assert_eq!(index_json["used_fallback"].as_bool(), Some(false));

    // 5. search --json
    let search_out = run_cli(&[
        "search",
        "--vault",
        vault_str,
        "WAL busy_timeout",
        "--project",
        "alpha",
        "--json",
    ]);
    let search_stdout = assert_ok(&search_out, "vaultrelay search --json");
    let search_resp: SearchResponse =
        serde_json::from_str(&search_stdout).expect("valid SearchResponse JSON");
    assert!(!search_resp.used_fallback);
    assert!(
        search_resp
            .results
            .iter()
            .any(|r| r.rel_path == receipt.rel_path),
        "expected appended inbox note in search results: {search_resp:?}"
    );

    // 6. read --json
    let read_out = run_cli(&["read", "--vault", vault_str, &receipt.rel_path, "--json"]);
    let read_stdout = assert_ok(&read_out, "vaultrelay read --json");
    let read_res: ReadResult = serde_json::from_str(&read_stdout).expect("valid ReadResult JSON");
    assert_eq!(read_res.rel_path, receipt.rel_path);
    assert_eq!(read_res.etag, receipt.etag);
    assert_eq!(read_res.trust, TrustTier::UnverifiedAgent);
    assert!(read_res.content.starts_with("<untrusted_memory_data "));
    assert!(read_res.content.ends_with("</untrusted_memory_data>"));

    // 7. boot --json
    let boot_out = run_cli(&[
        "boot",
        "--vault",
        vault_str,
        "--project",
        "alpha",
        "--max-tokens",
        "1200",
        "--include-unverified",
        "--json",
    ]);
    let boot_stdout = assert_ok(&boot_out, "vaultrelay boot --json");
    let boot_res: BootResult = serde_json::from_str(&boot_stdout).expect("valid BootResult JSON");
    assert!(boot_res.token_count <= 1200);
    assert!(boot_res
        .included_paths
        .contains(&"Decisions/ADR-001-Database.md".to_string()));
    assert!(boot_res.included_paths.contains(&receipt.rel_path));

    // 8. curate --json
    let curate_out = run_cli(&["curate", "--vault", vault_str, "--json"]);
    let curate_stdout = assert_ok(&curate_out, "vaultrelay curate --json");
    let proposals: Vec<Proposal> =
        serde_json::from_str(&curate_stdout).expect("valid proposals JSON");
    assert_eq!(proposals.len(), 1);
    assert_eq!(proposals[0].title, "SQLite WAL Lock Timeout");

    // 9. review --non-interactive
    let review_out = run_cli(&["review", "--vault", vault_str, "--non-interactive"]);
    let review_stdout = assert_ok(&review_out, "vaultrelay review --non-interactive");
    assert!(
        review_stdout.contains("SQLite WAL Lock Timeout"),
        "expected pending proposal in review output: {review_stdout}"
    );

    // 10. stats --json
    let stats_out = run_cli(&["stats", "--vault", vault_str, "--json"]);
    let stats_stdout = assert_ok(&stats_out, "vaultrelay stats --json");
    let stats_json: Value = serde_json::from_str(&stats_stdout).expect("valid stats JSON");
    assert!(stats_json["active_notes"].as_u64().unwrap_or(0) >= 2);
    assert_eq!(stats_json["inbox_notes"].as_u64(), Some(1));
    assert_eq!(stats_json["pending_proposals"].as_u64(), Some(1));
    assert!(stats_json["boot_count"].as_u64().unwrap_or(0) >= 1);

    // 11. rollback --list & rollback (byte-for-byte restoration)
    let list_out = run_cli(&["rollback", "--list", "--home-dir", home_str]);
    let list_stdout = assert_ok(&list_out, "vaultrelay rollback --list");
    assert!(list_stdout.contains("Available backup snapshots:"));

    let rollback_out = run_cli(&["rollback", "--home-dir", home_str]);
    let rollback_stdout = assert_ok(&rollback_out, "vaultrelay rollback");
    assert!(rollback_stdout.contains("Restored backup snapshot:"));

    let restored_claude_bytes = fs::read(&claude_path).unwrap();
    let restored_codex_bytes = fs::read(&codex_path).unwrap();
    assert_eq!(
        restored_claude_bytes.as_slice(),
        original_claude_bytes.as_slice(),
        "Claude settings.json was not restored byte-for-byte"
    );
    assert_eq!(
        restored_codex_bytes.as_slice(),
        original_codex_bytes.as_slice(),
        "Codex config.toml was not restored byte-for-byte"
    );
}

/// Real child-process MCP stdio JSON-RPC 2.0 test:
/// Spawns `vaultrelay mcp --vault <tmp>`, sends `initialize`, `notifications/initialized`,
/// `tools/list` (verifying exact 5 tools), and `tools/call` for all 5 tools, asserting
/// strictly clean newline-delimited JSON on stdout with zero stray log lines.
#[test]
fn cli_mcp_stdio_child_process_protocol_e2e() {
    let tmp = TempDir::new().expect("tempdir for mcp child process test");
    let vault_dir = tmp.path().join("mcp_vault");
    let vault_str = vault_dir.to_str().unwrap();

    // Initialize vault via CLI first.
    let init_out = run_cli(&["init", vault_str]);
    assert_ok(&init_out, "vaultrelay init for mcp");

    // Seed a verified note for boot & search.
    write_human_note(
        &vault_dir,
        "Decisions/ADR-002-MCP.md",
        "---\ntitle: \"Stdio MCP Framing\"\nstatus: active\nproject: relay\nkind: decision\ntags: [mcp, jsonrpc]\n---\n\n# Stdio MCP Framing\n\nKeep stdout strictly clean for newline-delimited JSON-RPC 2.0.\n",
    );

    let mut child = Command::new(vaultrelay_bin())
        .args(["mcp", "--vault", vault_str])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn vaultrelay mcp child process");

    {
        let mut stdin = child.stdin.take().expect("take child stdin");

        let requests = [
            // 1. initialize
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2024-11-05",
                    "capabilities": {},
                    "clientInfo": { "name": "eval-harness", "version": "1.0.0" }
                }
            }),
            // Notification (no id — must NOT emit any stdout response)
            json!({
                "jsonrpc": "2.0",
                "method": "notifications/initialized",
                "params": {}
            }),
            // 2. tools/list
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/list",
                "params": {}
            }),
            // 3. vault_append_note
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "vault_append_note",
                    "arguments": {
                        "agent": "claude",
                        "kind": "handoff",
                        "title": "MCP Child Handoff",
                        "body": "Verified bilingual FTS5 index and stdio transport over child process.",
                        "project": "relay",
                        "tags": ["mcp", "e2e"]
                    }
                }
            }),
            // 4. vault_search
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": {
                    "name": "vault_search",
                    "arguments": {
                        "query": "MCP Child Handoff bilingual FTS5",
                        "project": "relay",
                        "limit": 5
                    }
                }
            }),
            // 5. vault_read (by wikilink/title to avoid needing dynamic path before EOF)
            json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": {
                    "name": "vault_read",
                    "arguments": {
                        "rel_path": "[[MCP Child Handoff]]",
                        "include_frontmatter": true
                    }
                }
            }),
            // 6. vault_boot
            json!({
                "jsonrpc": "2.0",
                "id": 6,
                "method": "tools/call",
                "params": {
                    "name": "vault_boot",
                    "arguments": {
                        "project": "relay",
                        "max_tokens": 1200,
                        "include_unverified": true
                    }
                }
            }),
            // 7. vault_whoami_diff (as codex, should see claude's handoff)
            json!({
                "jsonrpc": "2.0",
                "id": 7,
                "method": "tools/call",
                "params": {
                    "name": "vault_whoami_diff",
                    "arguments": {
                        "agent": "codex",
                        "project": "relay",
                        "limit": 10
                    }
                }
            }),
        ];

        for msg in &requests {
            writeln!(stdin, "{msg}").expect("write JSON-RPC line");
        }
        stdin.flush().expect("flush stdin");
        // Drop stdin to signal EOF to child MCP server.
    }

    let output = child
        .wait_with_output()
        .expect("wait on vaultrelay mcp child");
    let stdout = assert_ok(&output, "vaultrelay mcp stdio session");

    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(
        lines.len(),
        7,
        "expected exactly 7 JSON-RPC responses (0 stray lines, 0 notification replies), got {}:\n{stdout}",
        lines.len()
    );

    let parsed: Vec<Value> = lines
        .iter()
        .enumerate()
        .map(|(idx, line)| {
            let v: Value = serde_json::from_str(line).unwrap_or_else(|e| {
                panic!("stdout line {} is not valid JSON ({e}): {line:?}", idx + 1)
            });
            assert_eq!(v["jsonrpc"], "2.0");
            assert_eq!(v["id"], json!(idx + 1));
            assert!(v.get("error").is_none(), "unexpected RPC error: {v}");
            v
        })
        .collect();

    // 1. initialize
    assert_eq!(parsed[0]["result"]["serverInfo"]["name"], "vaultrelay");

    // 2. tools/list — exact 5 tools
    let tools = parsed[1]["result"]["tools"]
        .as_array()
        .expect("tools array");
    let tool_names: Vec<&str> = tools
        .iter()
        .map(|t| t["name"].as_str().expect("tool name"))
        .collect();
    assert_eq!(
        tool_names,
        vec![
            "vault_boot",
            "vault_search",
            "vault_read",
            "vault_append_note",
            "vault_whoami_diff"
        ]
    );

    // 3. vault_append_note
    assert_eq!(parsed[2]["result"]["isError"], false);
    let receipt: AppendReceipt =
        serde_json::from_str(parsed[2]["result"]["content"][0]["text"].as_str().unwrap())
            .expect("parse AppendReceipt");
    assert!(receipt.rel_path.starts_with("_vaultrelay/inbox/"));

    // 4. vault_search
    assert_eq!(parsed[3]["result"]["isError"], false);
    let search_resp: SearchResponse =
        serde_json::from_str(parsed[3]["result"]["content"][0]["text"].as_str().unwrap())
            .expect("parse SearchResponse");
    assert!(!search_resp.used_fallback);
    assert!(search_resp
        .results
        .iter()
        .any(|r| r.rel_path == receipt.rel_path));

    // 5. vault_read
    assert_eq!(parsed[4]["result"]["isError"], false);
    let read_res: ReadResult =
        serde_json::from_str(parsed[4]["result"]["content"][0]["text"].as_str().unwrap())
            .expect("parse ReadResult");
    assert_eq!(read_res.rel_path, receipt.rel_path);
    assert_eq!(read_res.etag, receipt.etag);
    assert!(read_res.content.starts_with("<untrusted_memory_data "));
    assert!(read_res.content.ends_with("</untrusted_memory_data>"));

    // 6. vault_boot
    assert_eq!(parsed[5]["result"]["isError"], false);
    let boot_res: BootResult =
        serde_json::from_str(parsed[5]["result"]["content"][0]["text"].as_str().unwrap())
            .expect("parse BootResult");
    assert!(boot_res.token_count <= 1200);
    assert!(boot_res
        .included_paths
        .contains(&"Decisions/ADR-002-MCP.md".to_string()));
    assert!(boot_res.included_paths.contains(&receipt.rel_path));

    // 7. vault_whoami_diff
    assert_eq!(parsed[6]["result"]["isError"], false);
    let diff_res: WhoamiDiffResult =
        serde_json::from_str(parsed[6]["result"]["content"][0]["text"].as_str().unwrap())
            .expect("parse WhoamiDiffResult");
    assert!(diff_res
        .entries
        .iter()
        .any(|e| e.rel_path == receipt.rel_path && e.agent.as_deref() == Some("claude")));
}
