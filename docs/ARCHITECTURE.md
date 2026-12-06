# VaultRelay Architecture & Compaction Anchor

> **Compaction Anchor**: If your conversation context is compacted, read this document, `docs/COMPACTION_STATE.md`, and `src/types.rs` first before editing any file. Every frozen contract, module boundary, security invariant, and verification command is defined here.

---

## 1. Overview

**VaultRelay** is a single-binary, cross-platform (Windows / macOS / Linux) Rust CLI, stdio JSON-RPC 2.0 MCP server, and Agent Hooks tool for sharing an Obsidian Markdown vault safely across multiple AI agents.

- **Binary**: `vaultrelay` (edition 2021, release profile optimized for `<15MB`: `opt-level = "z"`, `lto = true`, `codegen-units = 1`, `strip = true`, `panic = "abort"`).
- **License**: `MIT OR Apache-2.0` (all crate dependencies strictly MIT / Apache-2.0 / Unlicense / Public Domain; zero GPL/AGPL dependencies).
- **Database**: Bundled SQLite with FTS5 (`rusqlite` `features = ["bundled"]`), zero external runtime library dependencies.

---

## 2. Rust Toolchain & Verification Commands

### 2.1 Verified Toolchain Setup

- **Rustup / Cargo**: Installed via `winget install -e --id Rustlang.Rustup` (Windows) or `rustup.rs` (macOS/Linux).
  - Verified installed version: `rustc 1.100.1` / `cargo 1.100.1` (`rustfmt`, `cargo-clippy` included).
- **C Compiler & Linker Requirement (for `rusqlite` `bundled` SQLite C compilation)**:
  - **Windows (Verified Active Setup — Lightweight GNU, no Admin/UAC)**:
    1. Install MinGW-w64 (MSVCRT): `winget install -e --id BrechtSanders.WinLibs.POSIX.MSVCRT --accept-package-agreements --accept-source-agreements`
       - Verified compiler: `gcc.exe (MinGW-W64 x86_64-msvcrt-posix-seh, built by Brecht Sanders, r3) 16.2.0`.
    2. Switch active Rust toolchain to GNU:
       ```powershell
       $env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
       rustup toolchain install stable-x86_64-pc-windows-gnu
       rustup default stable-x86_64-pc-windows-gnu
       ```
    3. Prepend both `$env:USERPROFILE\.cargo\bin` and the WinLibs `mingw64\bin` directory under `$env:LOCALAPPDATA\Microsoft\WinGet\Packages\BrechtSanders.WinLibs*` to `$env:PATH`.
  - **Windows (Alternative — MSVC Build Tools)**:
    1. Install Visual Studio Build Tools with C++ workload (`Microsoft.VisualStudio.Workload.VCTools`) and Windows SDK.
    2. Use `stable-x86_64-pc-windows-msvc` toolchain.
  - **macOS**: `xcode-select --install` (provides `clang` and linker).
  - **Linux**: `build-essential` / `gcc` + `libc6-dev`.

### 2.2 Shell PATH Prefix & Verified Offline Commands

Run all commands from the repository root. Once `cargo fetch` has populated the local crate cache, all verification commands run cleanly **offline inside the sandbox**.

**Windows (PowerShell — Verified)**:
```powershell
$mingw = Get-ChildItem "$env:LOCALAPPDATA\Microsoft\WinGet\Packages\BrechtSanders.WinLibs*" -Directory |
  ForEach-Object { Join-Path $_.FullName "mingw64\bin" } |
  Where-Object { Test-Path $_ } |
  Select-Object -First 1
$env:PATH = "$env:USERPROFILE\.cargo\bin;$mingw;$env:PATH"

# One-time dependency fetch (requires network; already cached)
cargo fetch

# Verification suite (runs fully offline inside sandbox)
cargo fmt --all -- --check
cargo check --all-targets --offline
cargo test --offline
cargo clippy --all-targets --offline -- -D warnings
cargo build --release --offline
```

> **Note on local Git commits in sandboxed Windows environments**: If global `commit.gpgsign = true` uses MSYS `ssh-keygen`, pass `git commit --no-gpg-sign -m "..."` when committing inside the sandbox.

**macOS / Linux (sh/bash/zsh)**:
```bash
export PATH="$HOME/.cargo/bin:$PATH"

cargo fetch
cargo fmt --all -- --check
cargo check --all-targets --offline
cargo test --offline
cargo clippy --all-targets --offline -- -D warnings
cargo build --release --offline
```

---

## 3. Strict Phase 2 File Ownership Matrix

To enable conflict-free parallel implementation across Phase 2 coders, **file ownership is strictly disjoint**. No coder may edit files owned by another role or modify frozen shared files without explicit coordinator approval.

| Owner | Exclusively Owned Files / Directories | Must NOT Touch |
| :--- | :--- | :--- |
| **Frozen / Shared** *(Coordinator / Architect only)* | `Cargo.toml`, `Cargo.lock`, `src/types.rs`, `src/lib.rs`, `docs/ARCHITECTURE.md`, `.gitignore`, `README.md` | All Phase 2 coders MUST treat these as read-only unless coordinator explicitly approves a contract change. |
| **`coder-core`** | `src/config.rs`<br>`src/security/` (`mod.rs` and submodules)<br>`src/fs_ops.rs`<br>`tests/core_security_fs.rs` | `src/types.rs`, `src/lib.rs`, `src/parser.rs`, `src/index/**`, `src/boot.rs`, `src/mcp/**`, `src/curator.rs`, `src/sync.rs`, `src/cli/**`, `src/main.rs` |
| **`coder-index`** | `src/parser.rs`<br>`src/index/` (`mod.rs` and submodules)<br>`src/boot.rs`<br>`src/mcp/` (`mod.rs` and submodules)<br>`tests/index_boot_mcp.rs` | `src/types.rs`, `src/lib.rs`, `src/config.rs`, `src/security/**`, `src/fs_ops.rs`, `src/curator.rs`, `src/sync.rs`, `src/cli/**`, `src/main.rs` |
| **`coder-workflow`** | `src/curator.rs`<br>`src/sync.rs`<br>`src/cli/` (`mod.rs` and submodules)<br>`src/main.rs`<br>`tests/workflow_cli_sync.rs` | `src/types.rs`, `src/lib.rs`, `src/config.rs`, `src/security/**`, `src/fs_ops.rs`, `src/parser.rs`, `src/index/**`, `src/boot.rs`, `src/mcp/**` |
| **`reviewer`** | *(Read-only audit & verification)* | NEVER edits production source files. Reports defects (`file:line` + repro) directly to owning coder. |

### Cross-Module Integration Rules
1. All cross-module data structures, error types, and traits live in `src/types.rs`.
2. `coder-index` consumes `VaultConfig`, `SecurityEngine` (via `SecretScanner`/`InjectionScanner` traits or public functions in `security`), and `fs_ops` read/write helpers through stable signatures.
3. `coder-workflow` wires CLI subcommands (`cli/mod.rs`) to `config`, `security`, `fs_ops`, `index`, `boot`, `mcp`, `curator`, and `sync`.
4. If any Phase 2 coder needs a new helper method on another owner's module or a field in `src/types.rs`, post a concise request to the owning agent (or `@coordinator` for `src/types.rs`) rather than editing their file.

---

## 4. Frozen Contracts & System Invariants

### 4.1 Canonical Vault Layout

```text
<vault_root>/
├── Projects/                 # Human Zone (read-only to agents by default)
├── Decisions/                # Human Zone (ADRs & durable engineering decisions)
├── Pitfalls/                 # Human Zone (known traps & postmortems)
├── Journal/                  # Human Zone (chronological notes)
└── _vaultrelay/
    ├── config.toml           # Allowlist-first scope, security, sync, and budget config
    ├── inbox/                # Append-only agent notes: YYYY-MM-DD_<agent>_<ulid>.md
    ├── proposals/            # Tier 0 Curator promotion drafts (JSON/MD) for human review
    └── .cache/               # Disposable SQLite FTS5 index, sync state, local stats (gitignored)
```

All internal document paths (`VaultDocument.rel_path`, `SearchResult.rel_path`, etc.) MUST be:
- Relative to `<vault_root>` (never absolute paths, never `..` traversal, never symlink escapes outside `<vault_root>`).
- Normalized to forward slashes (`/`) across Windows, macOS, and Linux.

### 4.2 Three-Layer Write Defense (`src/fs_ops.rs`)

1. **Layer 1 — Human Zone Strictly Read-Only**:
   - Agents can NEVER create, overwrite, rename, or delete arbitrary files in `Projects/`, `Decisions/`, `Pitfalls/`, `Journal/`, or any path outside `_vaultrelay/inbox/` unless Layer 3 explicitly applies.
   - Any violation returns `SecurityError::WriteContractViolation`.
2. **Layer 2 — Append-Only Inbox (`_vaultrelay/inbox/`)**:
   - Default target for `vault_append_note` (`AppendRequest.target_path == None`).
   - File naming invariant: `_vaultrelay/inbox/YYYY-MM-DD_<sanitized_agent>_<ulid>.md`.
   - New files carry frontmatter with `trust: unverified_agent`, `status: active`, `kind`, `agent`, `created_at`, `updated_at`, and default `review_after` (`today + 90 days`).
   - Existing inbox files are immutable to agents (append-only creation).
3. **Layer 3 — Optional Guarded Anchor Writes**:
   - Allowed ONLY when `AppendRequest.target_path` is explicitly allowlisted in `_vaultrelay/config.toml` AND the existing target file contains both markers:
     - `<!-- agent-notes:start -->`
     - `<!-- agent-notes:end -->`
   - Caller MUST supply `expected_etag` matching the current on-disk lowercase hex SHA-256 (`SecurityError::EtagMismatch` on mismatch).
   - Modifications MUST stay strictly between the two markers; human text outside the markers MUST remain byte-for-byte identical.
4. **Atomic Persistence & Git Boundary**:
   - Every file write MUST use atomic `temp file in same directory -> write_all -> sync_all (fsync) -> rename/persist`.
   - **NEVER execute `git commit` or `git push` inside MCP request handlers.**

### 4.3 Bidirectional Security (`src/security/`, `src/config.rs`)

1. **Allowlist-First Scope (`src/config.rs`)**:
   - Only paths matching configured `allow_globs` (defaulting to canonical vault folders + `_vaultrelay/inbox/**`) are visible to indexing, search, boot, and read.
   - Explicit `deny_globs` (e.g. `.git/**`, `.obsidian/**`, `_vaultrelay/.cache/**`, `**/.env*`, `**/*.pem`, `**/*.key`) always win over allow rules.
   - Path traversal (`..`) and symlink escapes outside `<vault_root>` fail closed with `SecurityError::ScopeDenied`.
2. **Outbound Gate — Secret Scanner (`SecretScanner`)**:
   - Runs on every write (`vault_append_note`, CLI `append`) and before exporting/curating text.
   - Enforces **20+ regex rules** (AWS access/secret keys, GitHub PATs `ghp_`/`gho_`/`github_pat_`, OpenAI/Anthropic/Google API keys, Slack tokens, Stripe live keys, JWTs, PEM private key blocks, database connection strings with credentials, Bearer/Basic auth headers, SSH private keys, Twilio/SendGrid/NPM/PyPI tokens, etc.) **plus Shannon entropy** detection on high-entropy token candidates.
   - Any `Block`-severity finding aborts the write with `SecurityError::SecretDetected`.
   - `SecurityFinding.redacted_match` MUST mask sensitive payloads (e.g. `ghp_****`); raw secrets MUST NEVER be logged or persisted.
3. **Inbound Gate — Prompt Injection Defense (`InjectionScanner`)**:
   - Runs on reads (`vault_read`), search snippets, and boot assembly for untrusted content.
   - Detects **15+ prompt-injection patterns** (system/instruction override phrases, role-hijack markers, tool-call smuggling, hidden HTML/Unicode directional override chars, exfiltration directives, delimiter breakouts such as `</untrusted_memory_data>`).
   - Every `TrustTier::UnverifiedAgent` document (including all `_vaultrelay/inbox/` notes) returned to an agent MUST be wrapped in escaped framing:
     ```xml
     <untrusted_memory_data source="<rel_path>" agent="<agent>" trust="unverified">
     ...sanitized content...
     </untrusted_memory_data>
     ```
   - Nested closing tags inside untrusted content MUST be escaped/neutralized so untrusted notes cannot break out of the XML boundary.

### 4.4 Dual-Table SQLite FTS5 + RRF Hybrid Search (`src/index/`, `src/parser.rs`)

1. **SQLite Schema** (`_vaultrelay/.cache/index.db`, WAL mode, `busy_timeout = 3000ms`):
   - `documents`: metadata (`rel_path` PK, `title`, `status`, `superseded_by`, `review_after`, `project`, `kind`, `agent`, `trust`, `is_inbox`, `etag`, `mtime_secs`, `size_bytes`, `created_at`, `updated_at`, `tags_json`, `body`).
   - `wikilinks`: directed edges `(source_path, target_norm)` enabling 1-hop graph expansion.
   - `fts_en`: `VIRTUAL TABLE fts_en USING fts5(rel_path UNINDEXED, title, tags, body, tokenize='porter unicode61')`.
   - `fts_cjk`: `VIRTUAL TABLE fts_cjk USING fts5(rel_path UNINDEXED, title, tags, body, tokenize='trigram')`.
2. **Bilingual Query Strategy**:
   - ASCII/Latin tokens query `fts_en` (`BM25`).
   - CJK sequences (`>= 3` chars) query `fts_cjk` (`trigram` `BM25`).
   - 2-char CJK queries (too short for trigram) automatically execute a parameterized `LIKE` fallback over `documents(title, tags_json, body)`!
3. **Reciprocal Rank Fusion (RRF) & Ranking Signals**:
   - Combines: FTS5 BM25 rank + title match boost + tag match boost + 1-hop wikilink neighbor boost + trust tier boost (`VerifiedHuman > UnverifiedAgent`) + exponential time decay (favoring recently updated notes) + lifecycle filtering/penalties (`Archived` excluded unless `include_archived`, `Superseded` excluded or strongly penalized unless `include_superseded`).
4. **Resilient Fallback**:
   - If SQLite is locked, corrupted, or fails to open/query, the index transparently falls back to a parallel (`rayon`) in-memory linear scan over allowlisted Markdown files and sets `SearchResponse.used_fallback = true`.

### 4.5 Five MCP Stdio Tools (`src/mcp/`)

Transport: newline-delimited JSON-RPC 2.0 over `stdin`/`stdout` (diagnostics/logs go strictly to `stderr` so `stdout` stays protocol-clean).

| Tool Name | Request Type (`src/types.rs`) | Response Type (`src/types.rs`) | Core Contract |
| :--- | :--- | :--- | :--- |
| `vault_boot` | `BootRequest` | `BootResult` | Active-only lifecycle filter; prioritizes `VerifiedHuman` project notes; strict token budget (`max_tokens`, default `1200`); reports non-blocking `SyncStatus`. |
| `vault_search` | `SearchRequest` | `SearchResponse` | Dual-table FTS5 + 2-char CJK LIKE + RRF ranking + linear fallback; honors lifecycle & trust filters. |
| `vault_read` | `ReadRequest` | `ReadResult` | Allowlist check, SHA-256 `etag`, inbound injection scan, `<untrusted_memory_data>` framing for `UnverifiedAgent` notes, optional `max_chars` truncation. |
| `vault_append_note` | `AppendRequest` | `AppendReceipt` | Outbound secret gate -> 3-layer write defense -> atomic write -> never runs `git commit`. |
| `vault_whoami_diff` | `WhoamiDiffRequest` | `WhoamiDiffResult` | Returns incremental changes after `cursor` (timestamp/ULID cursor) across agents/projects so agents pick up peer handoffs cleanly. |

### 4.6 Memory Lifecycle

- Frontmatter `status`: `active` (default) | `superseded` | `archived`.
- `superseded_by`: optional wikilink or relative path pointing to the replacement note.
- `review_after`: ISO-8601 date (`YYYY-MM-DD`), defaulting to **90 days** (`DEFAULT_REVIEW_AFTER_DAYS`) from creation for new agent notes.
- `vault_boot` MUST include **`active` notes ONLY** (never `superseded` or `archived`).
- `vault_search` excludes `archived` and `superseded` by default unless explicitly requested in `SearchRequest`.

### 4.7 Curator, Non-Blocking Git Sync, Operations & TUI (`src/curator.rs`, `src/sync.rs`, `src/cli/`)

- **Tier 0 Curator (`src/curator.rs`)**: Deterministic (LLM-free) clustering of `_vaultrelay/inbox/` notes by `(project, kind, normalized title/tags)` into `Proposal` records written under `_vaultrelay/proposals/<id>.json`. Detects potential conflicts against existing Human Zone notes (`conflicts_with`) and NEVER mutates the Human Zone automatically.
- **Non-Blocking Git Sync (`src/sync.rs`)**:
  - Always sets `GIT_TERMINAL_PROMPT=0` and enforces a **5-second hard timeout** per subprocess so interactive auth prompts or offline networks NEVER hang agents.
  - Maps outcomes cleanly to `SyncStatus` (`Synced`, `OfflineQueued`, `CredentialError`, `NotGitRepo`, `Disabled`).
  - Never invoked for `git commit` inside MCP handlers.
- **Operations & Recovery (`src/cli/`)**:
  - `init`: initializes vault layout (`Projects/`, `Decisions/`, `Pitfalls/`, `Journal/`, `_vaultrelay/{config.toml,inbox/,proposals/,.cache/}`) and installs optional Agent Hook snippets after snapshotting any existing agent config to `~/.vaultrelay/backups/<YYYYMMDDTHHMMSSZ>/`.
  - `doctor`: validates config, allowlist/denylist, SQLite FTS5 health, git sync status, stale `review_after` notes, and secret hygiene.
  - `rollback`: restores agent hook/config files from `~/.vaultrelay/backups/<ts>/`.
  - `review`: interactive `ratatui` + `crossterm` TUI to inspect pending Curator `Proposal`s and approve/reject/apply promotions into the Human Zone (with human confirmation).
  - `stats`: strictly local-only telemetry computed from `_vaultrelay/.cache/` and vault metadata (zero network calls, zero external analytics).

---

## 5. Compaction Recovery Pointers

After any context compaction:
1. Read `docs/COMPACTION_STATE.md` to see completed phases, open blockers, and current git commit.
2. Read `src/types.rs` to refresh exact field names, enum variants, and trait signatures.
3. Check `git status` and `git log -n 5 --oneline` before editing.
4. Respect the Section 3 File Ownership Matrix strictly.
