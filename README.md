# VaultRelay

**English** | [简体中文](README.zh-CN.md)

[![CI](https://github.com/vaultrelay/vaultrelay/actions/workflows/ci.yml/badge.svg)](.github/workflows/ci.yml)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](LICENSE-MIT)
[![Spec: OVMS v1](https://img.shields.io/badge/spec-Open%20Vault%20Memory%20v1-brightgreen.svg)](docs/OPEN_VAULT_MEMORY_SPEC.md)

**Share an Obsidian Markdown vault safely across multiple AI coding agents — single Rust binary, zero cloud lock-in, strict write boundaries.**

VaultRelay is a cross-platform (macOS / Linux / Windows) CLI, stdio JSON-RPC 2.0 MCP server, and Agent Hooks tool that turns your local Obsidian vault into a durable, human-sovereign shared memory layer for Claude Code, Codex, and any MCP-compatible AI agent.

---

## Why VaultRelay?

- **Human-First Three-Layer Write Defense**: Your Human Zone (`Projects/`, `Decisions/`, `Pitfalls/`, `Journal/`) is strictly read-only to agents. Agents write append-only notes to `_vaultrelay/inbox/YYYY-MM-DD_<agent>_<ulid>.md`, or append inside explicitly allowlisted `<!-- agent-notes:start -->` .. `<!-- agent-notes:end -->` anchors with SHA-256 `etag` CAS and byte-for-byte human text preservation.
- **Bidirectional Security Gates**: Allowlist-first scope (`deny_globs` always win), **24 outbound secret regex rules + Shannon entropy**, **17 inbound/outbound prompt-injection rules**, Unicode bidi stripping, and escaped `<untrusted_memory_data>` XML framing for all `unverified_agent` content.
- **Bilingual Hybrid Search (Zero External Dependencies)**: Bundled SQLite FTS5 dual-table index (`fts_en` `porter unicode61` + `fts_cjk` `trigram` + 2-char CJK `LIKE` fallback) with Reciprocal Rank Fusion (RRF), 1-hop `[[wikilink]]` graph boost, trust weighting, and time decay — plus automatic parallel linear fallback if SQLite is locked or corrupted.
- **Five Focused MCP Stdio Tools**: `vault_boot`, `vault_search`, `vault_read`, `vault_append_note`, and `vault_whoami_diff` over clean newline-delimited JSON-RPC 2.0 (`2024-11-05`).
- **Memory Lifecycle & Human Curation**: First-class `active` / `superseded` / `archived` states, 90-day `review_after` freshness checks, deterministic Tier 0 Curator (0 LLM cost), and an interactive `ratatui` review TUI (`vaultrelay review`).
- **Non-Blocking & Local-Only**: Single stripped release binary `< 15 MB`, `GIT_TERMINAL_PROMPT=0` with hard timeouts on Git sync, zero external telemetry, and reversible client setup (`vaultrelay rollback`).

---

## Architecture

```mermaid
flowchart LR
    subgraph Agents["AI Coding Agents (Claude Code / Codex / MCP Clients)"]
        H["Lifecycle Hooks<br/>(SessionStart / PreCompact / Stop)"]
        M["MCP Stdio Client<br/>(JSON-RPC 2.0)"]
    end

    subgraph VR["VaultRelay Single Binary (Rust)"]
        CLI["CLI & Hooks<br/>init · doctor · rollback · boot · curate · review · stats"]
        MCP["MCP Server<br/>vault_boot · vault_search · vault_read<br/>vault_append_note · vault_whoami_diff"]
        SEC["Bidirectional Security<br/>Scope · 24 Secret Rules + Entropy<br/>17 Injection Rules · XML Framing"]
        IDX["Dual-Table SQLite FTS5 + RRF<br/>(EN porter + CJK trigram + 2-char LIKE)<br/>Automatic Linear Fallback"]
        CUR["Tier 0 Curator (0 LLM)<br/>& Non-Blocking Git Sync"]
    end

    subgraph Vault["Obsidian Markdown Vault (Human Sovereign)"]
        HZ["Human Zone (Read-Only to Agents)<br/>Projects/ · Decisions/ · Pitfalls/<br/>Optional Guarded Anchors (SHA-256 etag)"]
        INB["_vaultrelay/inbox/<br/>Append-only YYYY-MM-DD_agent_ulid.md"]
        PROP["_vaultrelay/proposals/<br/>Human-Reviewed Promotion Drafts"]
        CACHE["_vaultrelay/.cache/ (gitignored)<br/>Disposable index.db & sync_state.json"]
    end

    H --> CLI
    M <--> MCP
    CLI --> SEC
    MCP --> SEC
    SEC --> IDX
    SEC --> HZ
    SEC --> INB
    IDX <--> CACHE
    CUR --> INB
    CUR --> PROP
    PROP -. "Human confirms<br/>(vaultrelay review)" .-> HZ
```

---

## 30-Second Quickstart

### 1. Install or Build from Source

Requires Rust (stable, edition 2021) and a C compiler (`gcc` on Linux, Xcode Command Line Tools on macOS, or MSVC Build Tools / MinGW-w64 on Windows) for bundled SQLite FTS5.

```bash
# Clone and install the `vaultrelay` binary into ~/.cargo/bin
git clone https://github.com/vaultrelay/vaultrelay.git
cd vaultrelay
cargo install --path .

# Or build a stripped release binary directly
cargo build --release
```

### 2. Try with the Starter Vault (Optional)

Copy [`templates/starter-vault/`](templates/starter-vault/) to explore VaultRelay immediately with sample ADRs, pitfalls, and a guarded anchor note:

```bash
# macOS / Linux
cp -R templates/starter-vault ~/my-agent-vault

# Windows (PowerShell)
Copy-Item -Recurse templates\starter-vault "$env:USERPROFILE\my-agent-vault"
```

### 3. Initialize, Diagnose & Roll Back Safely

```bash
# Initialize vault layout + _vaultrelay/config.toml, and configure Claude Code & Codex
# (Existing client configs are snapshotted to ~/.vaultrelay/backups/<YYYYMMDDTHHMMSSZ>/ first!)
vaultrelay init ~/my-agent-vault --clients claude,codex

# Run health diagnostics (structure, config, SQLite FTS5, Git sync, stale notes, secret scan)
vaultrelay doctor --vault ~/my-agent-vault

# Build / refresh the local FTS5 index and inspect a token-budgeted boot brief
vaultrelay index --vault ~/my-agent-vault
vaultrelay boot --vault ~/my-agent-vault --project example-service

# Need to undo client config changes? List snapshots and restore byte-for-byte:
vaultrelay rollback --list
vaultrelay rollback
```

> **Tip**: Pass `--no-hooks` to `vaultrelay init` if you want to register the Claude Code MCP server without adding `SessionStart` / `PreCompact` / `Stop` hooks. Set `VAULTRELAY_VAULT=~/my-agent-vault` to omit `--vault` on subsequent CLI invocations.

---

## Configuration Reference (`_vaultrelay/config.toml`)

VaultRelay uses an **allowlist-first** configuration stored at `_vaultrelay/config.toml` inside your vault. `deny_globs` are matched case-insensitively and **always override** `allow_globs`.

```toml
# VaultRelay configuration (allowlist-first)
allow_globs = ["Projects/**", "Decisions/**", "Pitfalls/**", "_vaultrelay/inbox/**"]
deny_globs = [".git/**", ".obsidian/**", "_vaultrelay/.cache/**", "_vaultrelay/proposals/**", "Journal/**", "Private/**", "Finance/**", "**/.env*", "**/*.pem", "**/*.key"]
guarded_anchor_globs = ["Projects/**/*.md"]
max_boot_tokens = 1200
# default_project = "example-service"
sync_enabled = true
sync_timeout_secs = 5
review_after_days = 90
```

| Field | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `allow_globs` | `string[]` | `["Projects/**", "Decisions/**", "Pitfalls/**", "_vaultrelay/inbox/**"]` | Glob patterns visible to indexing, boot, search, and read. |
| `deny_globs` | `string[]` | `[".git/**", ".obsidian/**", "_vaultrelay/.cache/**", "_vaultrelay/proposals/**", "Journal/**", "Private/**", "Finance/**", "**/.env*", "**/*.pem", "**/*.key"]` | Case-insensitive exclusions that always win over `allow_globs`. |
| `guarded_anchor_globs` | `string[]` | `["Projects/**/*.md"]` | Allowlisted files permitted to receive Layer 3 guarded anchor appends. |
| `max_boot_tokens` | `integer` | `1200` | Default strict token ceiling for `vault_boot` / `vaultrelay boot`. |
| `default_project` | `string` (optional) | *(unset)* | Optional fallback project filter when callers do not pass `project`. |
| `sync_enabled` | `boolean` | `true` | Enables non-blocking Git pull/push sync. |
| `sync_timeout_secs` | `integer` | `5` | Hard subprocess timeout (seconds) for Git sync operations. |
| `review_after_days` | `integer` | `90` | Default `review_after` horizon (days) stamped on newly created inbox notes. |

---

## MCP Server & Tools (5 Tools)

`vaultrelay mcp --vault <PATH>` serves newline-delimited JSON-RPC 2.0 over `stdin`/`stdout` (MCP protocol `2024-11-05`). All diagnostic output goes strictly to `stderr`.

### Client Setup Snippets

**Claude Code** (`~/.claude/settings.json` — automatically merged by `vaultrelay init --clients claude`):
```json
{
  "mcpServers": {
    "vaultrelay": {
      "command": "vaultrelay",
      "args": ["mcp", "--vault", "~/my-agent-vault"]
    }
  }
}
```

**Codex** (`~/.codex/config.toml` — automatically merged by `vaultrelay init --clients codex`):
```toml
[mcp_servers.vaultrelay]
command = "vaultrelay"
args = ["mcp", "--vault", "~/my-agent-vault"]
```

### Tool Summary

| Tool | Request Fields | Response Fields | Purpose & Guarantees |
| :--- | :--- | :--- | :--- |
| **`vault_boot`** | `project?`, `max_tokens?` (default `1200`), `include_unverified?` (default `false`) | `project?`, `markdown_brief`, `token_count`, `max_tokens`, `sync_status`, `included_paths` | Active-only brief (`token_count <= max_tokens` strictly); prioritizes `verified_human` Decisions & Pitfalls, wraps inbox feed in `<untrusted_memory_data>`, and reports cached `sync_status` in `<1ms`. |
| **`vault_search`** | `query` *(required)*, `project?`, `limit?` (default `10`), `include_superseded?` (`false`), `include_archived?` (`false`), `trust_filter?` (`verified_human` \| `unverified_agent`) | `results[]` (`rel_path`, `title`, `status`, `trust`, `snippet`, `score`, `updated_at?`, `etag`), `used_fallback`, `total_candidates` | Dual-table FTS5 (EN + CJK trigram + 2-char CJK `LIKE`) + RRF + 1-hop `[[wikilink]]` boost + automatic parallel linear fallback on SQLite failure. |
| **`vault_read`** | `rel_path` *(required; path or `[[wikilink]]`)*, `max_chars?`, `include_frontmatter?` (default `true`) | `rel_path`, `title`, `status`, `trust`, `agent?`, `etag`, `content`, `truncated`, `security_findings?` | Scope & symlink containment check, SHA-256 `etag`, inbound injection scan, and `<untrusted_memory_data>` framing for `unverified_agent` notes. |
| **`vault_append_note`** | `agent` *(req)*, `kind` *(req: `decision` \| `pitfall` \| `finding` \| `handoff`)*, `title` *(req)*, `body` *(req)*, `project?`, `tags?`, `target_path?`, `expected_etag?` | `rel_path`, `etag`, `kind`, `trust`, `created_at` | Outbound secret + injection gate -> 3-layer write defense -> atomic temp+fsync+rename write. **Never executes `git commit` or `git push`.** |
| **`vault_whoami_diff`** | `cursor?` (RFC3339), `agent?` (calling agent to exclude; alias `exclude_agent`), `project?`, `limit?` (default `20`) | `cursor?`, `next_cursor`, `entries[]` (`rel_path`, `title`, `agent?`, `kind?`, `status`, `trust`, `updated_at`, `etag`, `summary`) | Incremental cross-agent handoff feed newer than `cursor`, excluding self-authored notes and framing untrusted summaries. |

See [docs/OPEN_VAULT_MEMORY_SPEC.md](docs/OPEN_VAULT_MEMORY_SPEC.md) for complete normative JSON schemas.

---

## CLI Command Reference

Global flag accepted by all vault commands: `--vault <PATH>` (falls back to `VAULTRELAY_VAULT` environment variable, then current working directory).

| Command | Flags & Arguments | Description |
| :--- | :--- | :--- |
| `vaultrelay init <VAULT_PATH>` | `[--scope <DIR,...>] [--clients <claude,codex>] [--no-hooks] [--home-dir <DIR>]` | Scaffold canonical vault directories, `.gitignore`, and `_vaultrelay/config.toml`; snapshot existing client configs and merge Claude Code / Codex MCP & hooks. |
| `vaultrelay doctor` | `[--home-dir <DIR>] [--json]` | Validate vault layout, config globs, SQLite FTS5 health, cached Git sync state, stale `review_after` notes, secret scan hygiene, and available rollback backups. |
| `vaultrelay rollback` | `[--timestamp <TS>] [--list] [--home-dir <DIR>]` | List or byte-for-byte restore client config backups from `~/.vaultrelay/backups/<TS>/` (with SHA-256 verification). |
| `vaultrelay mcp` | *(uses `--vault`)* | Start the newline-delimited JSON-RPC 2.0 MCP server over `stdin`/`stdout`. |
| `vaultrelay boot` | `[--project <NAME>] [--max-tokens <N>] [--include-unverified] [--json]` | Assemble a fast, non-blocking, token-budgeted active context brief (used by `SessionStart` and `PreCompact` hooks). |
| `vaultrelay search <QUERY>` | `[--project <NAME>] [--limit <N>] [--include-superseded] [--include-archived] [--json]` | Run bilingual FTS5 + RRF search (CLI default `--limit 5`). |
| `vaultrelay read <PATH_OR_WIKILINK>` | `[--max-chars <N>] [--no-frontmatter] [--json]` | Read an allowlisted note by relative path or `[[wikilink]]` with inbound security framing. |
| `vaultrelay append` | `--agent <A> --kind <K> --title <T> --body <B> [--project <P>] [--tags <T,...>] [--target <PATH>] [--etag <SHA256>] [--json]` | Append a note via the outbound security gate and three-layer write defense. |
| `vaultrelay index` | `[--rebuild] [--json]` | Build or incrementally refresh `_vaultrelay/.cache/index.db` (`--rebuild` drops and recreates from scratch). |
| `vaultrelay sync` | `[--json]` | Run non-blocking Git pull/push sync (`GIT_TERMINAL_PROMPT=0` + hard timeout) and update cached sync state. |
| `vaultrelay curate` | `[--json]` | Run deterministic Tier 0 Curator (0 LLM cost) to deduplicate & cluster `_vaultrelay/inbox/*.md` into `_vaultrelay/proposals/<id>.json`. |
| `vaultrelay review` | `[--non-interactive]` | Launch the interactive `ratatui` TUI to review pending proposals (`j`/`k` navigate, `y` approve & promote, `s` approve & supersede conflicts, `d` discard, `e` open in `$EDITOR`, `q`/`Esc` quit). |
| `vaultrelay stats` | `[--json]` | Display strictly local-only vault, index, and curation statistics (zero network telemetry). |

---

## Bidirectional Security Model

VaultRelay treats **both** agent outputs (risk of leaking secrets into Git/Obsidian) and agent inputs (risk of indirect prompt injection via shared notes) as untrusted boundaries:

1. **Allowlist-First Scope & Path Containment**:
   - Paths must be normalized relative forward-slash paths; `..` traversal, NUL bytes, absolute/drive paths, and symlinks escaping `<vault_root>` or pointing into `deny_globs` fail closed with `ScopeDenied`.
   - `Journal/`, `Private/`, `Finance/`, `.git/`, `.obsidian/`, `.env*`, `*.pem`, and `*.key` are denied by default.
2. **Three-Layer Write Defense**:
   - **Layer 1 (Human Zone)**: Read-only to agents (`WriteContractViolation`).
   - **Layer 2 (Append-Only Inbox)**: `_vaultrelay/inbox/YYYY-MM-DD_<sanitized_agent>_<ulid>.md` written with `persist_noclobber`; existing inbox notes are immutable.
   - **Layer 3 (Guarded Anchors)**: Only for existing files matching `guarded_anchor_globs` containing exactly one `<!-- agent-notes:start -->` and `<!-- agent-notes:end -->` pair, verified against caller-supplied SHA-256 `expected_etag` (`EtagMismatch` on concurrent edits), preserving all human bytes outside the markers identically.
3. **Outbound Gate (Write Time)**:
   - **24 secret regex rules** (cloud keys, GitHub PATs, LLM API keys, Slack/Stripe/Twilio/SendGrid/NPM/PyPI tokens, JWTs, PEM/SSH private keys, DB URLs with credentials, Bearer/Basic headers) **+ Shannon entropy** check.
   - **17 prompt-injection rules** block poisoned writes (`PromptInjectionDetected`) before they hit disk.
   - Findings always redact sensitive material (e.g., `YOUR_TOKEN_HERE` -> masked prefix `****`); raw secrets are never logged or stored.
4. **Inbound Gate (Read / Boot / Diff Time)**:
   - Notes under `_vaultrelay/inbox/` are unconditionally `unverified_agent` (frontmatter cannot spoof `verified_human`).
   - All `unverified_agent` payloads have Unicode bidirectional overrides stripped, nested `<untrusted_memory_data>` tags neutralized, and content wrapped in:
     ```xml
     <untrusted_memory_data source="_vaultrelay/inbox/..." agent="codex" trust="unverified">
     ...sanitized content...
     </untrusted_memory_data>
     ```

---

## Memory Lifecycle & Human Curation

Every note carries a frontmatter `status` (`active` | `superseded` | `archived`), optional `superseded_by`, and `review_after` (`YYYY-MM-DD`, defaulting to **90 days** from creation for new inbox notes):

- **`vault_boot`** includes **`active` notes ONLY** — `superseded` and `archived` notes are never injected into agent startup context.
- **`vault_search`** hides `superseded` and `archived` notes by default unless `include_superseded: true` or `include_archived: true` is passed.
- **`vaultrelay curate`** runs the deterministic **Tier 0 Curator** (zero LLM cost): deduplicates inbox notes, clusters them by `(project, kind, topic/tags)`, flags conflicts against active Human Zone notes (`conflicts_with`), and writes `_vaultrelay/proposals/<id>.json`.
- **`vaultrelay review`** opens an interactive terminal UI where *you* inspect the diff preview and decide whether to approve & promote (`y`), approve & supersede conflicting notes (`s`), discard (`d`), or edit (`e`). Only human-confirmed approvals mutate the Human Zone or create a Git commit.

---

## Failure Modes & Non-Blocking Degradation

VaultRelay is engineered so a flaky network, locked cache, or missing SSH key **never blocks an AI agent**:

| Failure Mode | VaultRelay Behavior |
| :--- | :--- |
| **SQLite index locked, missing, or corrupted** | Automatically degrades to a parallel (`rayon`) in-memory linear scan over allowlisted Markdown files and sets `used_fallback: true`. Recover anytime with `vaultrelay index --rebuild`. |
| **Offline network or hung Git remote** | Enforces `GIT_TERMINAL_PROMPT=0`, `GCM_INTERACTIVE=never`, `ssh -o BatchMode=yes -o ConnectTimeout=4`, and hard `sync_timeout_secs` timeout (default `5s`). Terminates hung subprocesses and returns `SyncStatus::OfflineQueued`. |
| **Broken SSH key / Git credentials** | Never hangs waiting for a password prompt; returns `SyncStatus::CredentialError` and surfaces a concrete fix hint in `vaultrelay doctor`. |
| **Git pull rebase conflict** | Automatically aborts the conflicting rebase (`git rebase --abort`) so the local vault stays clean and readable. |
| **Concurrent edit on guarded anchor** | Optimistic SHA-256 `etag` check rejects stale writes with `EtagMismatch` without touching the file. |
| **Malformed YAML frontmatter** | Gracefully falls back to safe defaults (`status: active`, inferred title, fail-closed trust) so one bad note never breaks indexing. |

---

## Documentation & Resources

- **[Open Vault Memory Spec v1](docs/OPEN_VAULT_MEMORY_SPEC.md)** — Normative layout, frontmatter, write contract, security framing, and MCP tool JSON contracts.
- **[Starter Obsidian Vault](templates/starter-vault/)** — Ready-to-copy template vault with sample ADR, pitfall, guarded anchor, private journal explanation, and `config.toml`.
- **[Architecture & Development Guide](docs/ARCHITECTURE.md)** — Module boundaries, frozen contracts, and cross-platform build commands.
- **[Contributing Guide](CONTRIBUTING.md)** — Local verification workflow and security invariants for contributors.

---

## License

Dual-licensed under either of:

- **MIT License** ([LICENSE-MIT](LICENSE-MIT))
- **Apache License, Version 2.0** ([LICENSE-APACHE](LICENSE-APACHE))

at your option. All crate dependencies are strictly permissive (`MIT` / `Apache-2.0` / `Unlicense` / Public Domain).
