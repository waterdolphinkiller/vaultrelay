# Open Vault Memory Specification (v1.0)

**Status**: Normative v1.0 (Reference Implementation: [VaultRelay](https://github.com/waterdolphinkiller/vaultrelay) `0.1.0`)  
**License**: Dual-licensed under MIT OR Apache-2.0

The key words **MUST**, **MUST NOT**, **REQUIRED**, **SHALL**, **SHALL NOT**, **SHOULD**, **SHOULD NOT**, **RECOMMENDED**, **MAY**, and **OPTIONAL** in this document are to be interpreted as described in [RFC 2119](https://datatracker.ietf.org/doc/html/rfc2119).

---

## 1. Purpose & Data Sovereignty Invariants

The **Open Vault Memory Specification (OVMS v1)** defines a portable, local-first, human-owned convention for sharing an Obsidian-compatible Markdown vault across multiple AI coding agents (e.g., Claude Code, Codex, Cursor, and custom MCP clients).

Conforming implementations MUST satisfy five sovereignty invariants:

1. **Plain-Text Source of Truth**: All durable memory MUST be stored as UTF-8 Markdown (`.md`) files with optional YAML frontmatter. Removing the tooling MUST leave a standard, human-readable Obsidian vault with zero proprietary binary formats in user-authored directories.
2. **Disposable Derived State**: All search indices, sync caches, and local statistics MUST reside exclusively under `_vaultrelay/.cache/` and MUST be safely deletable and fully rebuildable from the Markdown files alone.
3. **Path Normalization & Containment**: Every internal document path (`rel_path`) MUST be:
   - Relative to `<vault_root>` (never absolute, never drive-qualified such as `C:\...`, never containing NUL bytes or `..` traversal segments).
   - Normalized to forward slashes (`/`) across Windows, macOS, and Linux.
   - Contained within the canonicalized `<vault_root>`; symlinks escaping `<vault_root>` or targeting denied scopes MUST fail closed with `ScopeDenied`.
4. **Human-First Write Sovereignty**: AI agents MUST NOT overwrite, rename, or delete human-authored notes arbitrarily. Promotion of agent discoveries into human-maintained directories MUST require explicit human confirmation.
5. **Local-Only Telemetry**: Implementations MUST NOT transmit vault content, metadata, or usage telemetry to external services.

---

## 2. Canonical Directory Layout & Scope Control

### 2.1 Directory Layout

```text
<vault_root>/
├── Projects/                 # Human Zone — project briefs & optional guarded anchors
├── Decisions/                # Human Zone — Architecture Decision Records (ADRs)
├── Pitfalls/                 # Human Zone — known traps, incident postmortems, gotchas
├── Journal/                  # Private by default (excluded via deny_globs)
├── .gitignore                # MUST ignore `_vaultrelay/.cache/`
└── _vaultrelay/
    ├── config.toml           # Allowlist-first scope, security, sync, and budget config
    ├── inbox/                # Append-only agent notes: YYYY-MM-DD_<agent>_<ulid>.md
    ├── proposals/            # Tier 0 Curator promotion proposals (<id>.json)
    └── .cache/               # Disposable SQLite FTS5 index, sync_state.json, local stats
```

### 2.2 Allowlist-First Configuration (`_vaultrelay/config.toml`)

Implementations MUST enforce an **allowlist-first** scope model where `deny_globs` ALWAYS take precedence over `allow_globs`.

| Field | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `allow_globs` | `string[]` | `["Projects/**", "Decisions/**", "Pitfalls/**", "_vaultrelay/inbox/**"]` | Glob patterns visible to indexing, boot, search, and read. |
| `deny_globs` | `string[]` | `[".git/**", ".obsidian/**", "_vaultrelay/.cache/**", "_vaultrelay/proposals/**", "Journal/**", "Private/**", "Finance/**", "**/.env*", "**/*.pem", "**/*.key"]` | Case-insensitive exclusion globs. Always override `allow_globs`. |
| `guarded_anchor_globs` | `string[]` | `["Projects/**/*.md"]` | Subset of `allow_globs` eligible for Layer 3 guarded anchor writes. |
| `max_boot_tokens` | `integer` | `1200` | Default strict upper token budget for `vault_boot`. |
| `default_project` | `string` (optional) | *(omitted)* | Optional fallback project identifier when callers omit `project`. |
| `sync_enabled` | `boolean` | `true` | Enables or disables non-blocking Git sync. |
| `sync_timeout_secs` | `integer` | `5` | Hard subprocess timeout (in seconds) for Git sync commands. |
| `review_after_days` | `integer` | `90` | Default freshness horizon (days) stamped into `review_after` for new inbox notes. |

**Evaluation rule**: A normalized relative path `P` is readable if and only if:
1. `P` passes path normalization and canonical symlink containment inside `<vault_root>`; AND
2. `P` does NOT match any pattern in `deny_globs` (matched case-insensitively); AND
3. `P` matches at least one pattern in `allow_globs`.

---

## 3. Frontmatter Schema & Memory Lifecycle

### 3.1 YAML Frontmatter Schema

Vault notes MAY begin with a `---`-delimited YAML frontmatter block. Agent-created notes under `_vaultrelay/inbox/` MUST include frontmatter.

| Field | Type | Default / Required | Description |
| :--- | :--- | :--- | :--- |
| `title` | `string` | Optional (falls back to first `# Heading`, then filename stem) | Human-readable note title. |
| `status` | `enum` | `active` | Lifecycle state: `active` \| `superseded` \| `archived`. |
| `superseded_by` | `string` | Optional | Relative path or `[[wikilink]]` pointing to the replacement note when `status: superseded`. |
| `review_after` | `date` (`YYYY-MM-DD`) | Optional (defaults to `today + review_after_days` for new inbox notes) | Freshness review deadline checked by `doctor` / maintenance workflows. |
| `project` | `string` | Optional | Project identifier used for scoped boot briefs, search filtering, and curation clustering. |
| `kind` | `enum` | Optional (required for agent inbox notes) | Note category: `decision` \| `pitfall` \| `finding` \| `handoff`. |
| `tags` | `string[]` | `[]` | Frontmatter tags (merged with inline `#tags` outside code blocks/hex colors). |
| `agent` | `string` | Optional (required for agent inbox notes) | Authoring agent identifier (e.g., `claude`, `codex`). |
| `created_at` | `string` (RFC 3339 UTC) | Optional (set automatically on inbox creation) | Creation timestamp, e.g. `2026-12-06T08:00:00Z`. |
| `updated_at` | `string` (RFC 3339 UTC) | Optional (set automatically on inbox creation) | Last meaningful update timestamp. |
| `trust` | `enum` | Derived from location (see §5.1) | Trust provenance: `verified_human` \| `unverified_agent`. |

### 3.2 Lifecycle State Machine

```mermaid
stateDiagram-v2
    [*] --> active : Created (Human note or Agent inbox)
    active --> superseded : Replaced by newer ADR / note\n(sets superseded_by)
    active --> archived : Retired / no longer relevant
    superseded --> archived : Historical cleanup
    active --> active : Reviewed & review_after extended
```

### 3.3 Retrieval Enforcement Rules

1. **`vault_boot` (Active-Only Invariant)**:
   - MUST include notes with `status: active` ONLY.
   - MUST NEVER include `superseded` or `archived` notes under any parameter combination.
2. **`vault_search`**:
   - MUST exclude `superseded` notes unless `include_superseded: true`. When included, superseded notes SHOULD receive a ranking penalty and a `[SUPERSEDED]` indicator.
   - MUST exclude `archived` notes unless `include_archived: true`.
3. **Staleness Detection (`review_after`)**:
   - An `active` note whose `review_after` date is strictly earlier than the current UTC date SHOULD be surfaced as a non-fatal warning during diagnostics (`doctor`), prompting human review to either extend `review_after` or transition `status` to `superseded` / `archived`.

---

## 4. Three-Layer Write Contract

Every agent write operation (`vault_append_note` / `vaultrelay append`) MUST pass through the outbound security gate (§5.2) before any filesystem I/O, and MUST enforce the three-layer write defense:

### Layer 1 — Human Zone Strictly Read-Only

- Agents MUST NOT create, overwrite, rename, or delete arbitrary files outside `_vaultrelay/inbox/`, except as explicitly permitted by Layer 3.
- Violations MUST fail with `WriteContractViolation`.

### Layer 2 — Append-Only Agent Inbox (`_vaultrelay/inbox/`)

- Default write target when `target_path` is omitted (`null`).
- **Filename invariant**:
  ```text
  _vaultrelay/inbox/YYYY-MM-DD_<sanitized_agent>_<ulid>.md
  ```
  where `<sanitized_agent>` contains only lowercase ASCII alphanumerics, `_`, and `-` (max 48 characters, falling back to `agent`), and `<ulid>` is a 26-character Crockford Base32 ULID ensuring monotonic ordering and collision resistance.
- New inbox notes MUST be written with no-clobber semantics (`persist_noclobber`) so concurrent agents never overwrite one another.
- Existing files in `_vaultrelay/inbox/` MUST be treated as append-only immutable; targeting an existing inbox file with `target_path` MUST fail with `WriteContractViolation`.
- New inbox notes MUST stamp `status: active`, `trust: unverified_agent`, `kind`, `agent`, `created_at`, `updated_at`, and `review_after`.

### Layer 3 — Optional Guarded Anchor Writes

Allowed **ONLY** when **all** of the following conditions hold simultaneously:

1. `target_path` is an existing regular file inside `allow_globs`, NOT matched by `deny_globs`, NOT inside `_vaultrelay/inbox/`, and matched by `guarded_anchor_globs`.
2. The target file contains **exactly one** opening marker and **exactly one** closing marker in valid order:
   ```markdown
   <!-- agent-notes:start -->
   ...
   <!-- agent-notes:end -->
   ```
3. The appended payload (`agent`, `title`, `body`) does NOT contain either anchor marker tag.
4. The caller provides `expected_etag` matching (case-insensitively) the lowercase hex SHA-256 digest of the current raw bytes on disk. Any mismatch or missing `expected_etag` MUST abort with `EtagMismatch` (optimistic concurrency control / CAS).
5. **Byte-for-Byte Human Preservation**: All bytes strictly before the end of `<!-- agent-notes:start -->` and all bytes starting at `<!-- agent-notes:end -->` through EOF MUST remain **byte-for-byte identical**, preserving existing line endings (`\n` or `\r\n`).

### Atomic Persistence & Git Boundary

- Every file write MUST follow the atomic pattern:
  `NamedTempFile in target directory -> write_all -> sync_all (fsync) -> atomic rename/persist`.
- **Strict Git Boundary**: MCP request handlers (`vault_boot`, `vault_search`, `vault_read`, `vault_append_note`, `vault_whoami_diff`) MUST NEVER execute `git commit` or `git push`.

---

## 5. Trust Tiers & Bidirectional Security

### 5.1 Trust Provenance Tiers

| Tier | Enum Value | Assignment Rule |
| :--- | :--- | :--- |
| **Verified Human** | `verified_human` | Notes outside `_vaultrelay/inbox/` (unless explicitly tagged `trust: unverified_agent` in frontmatter). Prioritized in boot briefs and search ranking. |
| **Unverified Agent** | `unverified_agent` | **Unconditionally assigned** to all notes under `_vaultrelay/inbox/` (frontmatter MUST NOT be able to spoof `trust: verified_human` inside the inbox), and default fail-closed tier when provenance is unknown. |

### 5.2 Outbound Security Gate (Writes & Exports)

Before writing any agent note to disk, implementations MUST scan the combined write payload (`agent`, `title`, `body`, `project`, `tags`) with:

1. **Secret Scanner (`SecretScanner`)**:
   - At least 20 regex detectors (reference implementation enforces 24 rules `SEC-001`..`SEC-024`: AWS keys, GitHub PATs/fine-grained tokens, OpenAI/Anthropic/Google/Slack/Stripe/Twilio/SendGrid/NPM/PyPI tokens, JWTs, PEM/SSH private keys, credentialed DB URLs, Bearer/Basic auth headers, generic secret assignments) plus Shannon entropy scanning on high-entropy token candidates.
   - Any `block`-severity finding MUST abort the write with `SecretDetected`.
   - `SecurityFinding.redacted_match` MUST mask sensitive payloads (e.g., `ghp_****`); raw secrets MUST NEVER be returned in errors, written to logs, or persisted to cache.
2. **Outbound Prompt-Injection Gate (`InjectionScanner`)**:
   - Scans write payloads for `block`-severity prompt-injection patterns (`INJ-001`..`INJ-017`) and aborts with `PromptInjectionDetected` to stop cross-agent memory poisoning at write time.

### 5.3 Inbound Security Gate & `<untrusted_memory_data>` Framing

When returning `unverified_agent` content to an AI agent (in `vault_read`, `vault_boot` change feeds, or `vault_whoami_diff` summaries):

1. Implementations MUST scan content with `InjectionScanner` (17 patterns covering instruction overrides, system prompt leakage, persona hijacks, ChatML/Llama control tokens, spoofed XML tool/system tags, shell download-and-execute smuggling, hidden HTML comment instructions, Unicode directional/zero-width smuggling, and `<untrusted_memory_data>` boundary breakouts) and report any findings in `security_findings`.
2. Implementations MUST strip Unicode bidirectional override characters from `unverified_agent` payloads.
3. Implementations MUST neutralize any nested `<untrusted_memory_data ...>` or `</untrusted_memory_data>` tags inside the payload (escaping `<` to `&lt;` and `>` to `&gt;`), escape XML attribute values, and wrap the payload in:
   ```xml
   <untrusted_memory_data source="<escaped_rel_path>" agent="<escaped_agent>" trust="unverified">
   ...sanitized content...
   </untrusted_memory_data>
   ```

### 5.4 Structured Security Types

```json
{
  "SecurityFinding": {
    "rule_id": "string",
    "kind": "secret | prompt_injection | write_contract | scope_violation",
    "severity": "warning | block",
    "message": "string",
    "line": "integer (optional)",
    "redacted_match": "string (optional, NEVER raw secret material)"
  }
}
```

Typed security errors (`SecurityError`):
- `SecretDetected { findings }`
- `PromptInjectionDetected { findings }`
- `WriteContractViolation { path, reason }`
- `ScopeDenied { path, reason }`
- `EtagMismatch { path, expected, actual }`

---

## 6. MCP Stdio Protocol & Tool Contracts

### 6.1 Transport & Handshake

- **Transport**: Newline-delimited JSON-RPC 2.0 over `stdin` / `stdout`.
- **`stdout` Purity**: `stdout` MUST carry ONLY valid JSON-RPC 2.0 responses (one JSON object per line). All logs, warnings, and diagnostics MUST go to `stderr`.
- **Protocol Version**: `2024-11-05`.
- **Supported Methods**: `initialize`, `ping`, `tools/list`, `tools/call`, plus silent handling of notifications (`notifications/initialized`, `notifications/cancelled`).
- **Tool Execution Envelope**: Successful `tools/call` responses return:
  ```json
  {
    "content": [{ "type": "text", "text": "<JSON-serialized response object>" }],
    "isError": false
  }
  ```
  Domain/security errors return `isError: true` with a human-readable diagnostic message in `content[0].text`; invalid JSON-RPC/tool arguments return JSON-RPC error code `-32602`.

### 6.2 Shared Enums

- `LifecycleStatus`: `"active" | "superseded" | "archived"`
- `TrustTier`: `"verified_human" | "unverified_agent"`
- `NoteKind`: `"decision" | "pitfall" | "finding" | "handoff"`
- `SyncStatus`: `"synced" | "offline_queued" | "credential_error" | "not_git_repo" | "disabled"`

---

### 6.3 Tool 1: `vault_boot`

Assembles a priority-ordered, active-only Markdown project brief strictly bounded by `max_tokens`.

- **Priority order**:
  1. Verified active Architecture Decisions (`Decisions/`, `Projects/`, or `kind: decision`)
  2. Verified active Pitfalls (`Pitfalls/` or `kind: pitfall`)
  3. Recent Agent Change Feed (`_vaultrelay/inbox/`, always `<untrusted_memory_data>`-framed)
  4. Compact index of remaining active notes (`rel_path`, `title`, `tags`)
- **Non-blocking sync status**: Reads cached sync state (`<1ms`, zero network calls) and appends `sync: <status>` at the bottom when `sync_status != "synced"`.

**Request (`BootRequest`)**:
```json
{
  "project": "string (optional)",
  "max_tokens": "integer >= 0 (optional, defaults to config.max_boot_tokens = 1200)",
  "include_unverified": "boolean (optional, default: false)"
}
```

**Response (`BootResult`)**:
```json
{
  "project": "string (optional, omitted if null)",
  "markdown_brief": "string",
  "token_count": 420,
  "max_tokens": 1200,
  "sync_status": "synced | offline_queued | credential_error | not_git_repo | disabled",
  "included_paths": ["Decisions/ADR-001-Storage.md", "Pitfalls/Pitfall-001-Retry-Storm.md"]
}
```

**Invariant**: `token_count <= max_tokens` MUST always hold.

---

### 6.4 Tool 2: `vault_search`

Hybrid bilingual (English + CJK) search over allowlisted notes using dual-table SQLite FTS5 (`fts_en` `porter unicode61` + `fts_cjk` `trigram` + parameterized `LIKE` for 2-character CJK queries), Reciprocal Rank Fusion (RRF), 1-hop `[[wikilink]]` neighbor boost, trust boost, and time decay, with automatic in-memory linear fallback on SQLite failure.

**Request (`SearchRequest`)**:
```json
{
  "query": "string (required)",
  "project": "string (optional)",
  "limit": "integer >= 1 (optional, default: 10)",
  "include_superseded": "boolean (optional, default: false)",
  "include_archived": "boolean (optional, default: false)",
  "trust_filter": "verified_human | unverified_agent (optional)"
}
```

**Response (`SearchResponse`)**:
```json
{
  "results": [
    {
      "rel_path": "Decisions/ADR-001-Storage.md",
      "title": "ADR-001: Bundled SQLite FTS5 for Local Indexing",
      "status": "active",
      "trust": "verified_human",
      "snippet": "...",
      "score": 0.912,
      "updated_at": "2026-12-06T08:00:00Z",
      "etag": "64-char-lowercase-hex-sha256"
    }
  ],
  "used_fallback": false,
  "total_candidates": 12
}
```

---

### 6.5 Tool 3: `vault_read`

Reads an allowlisted vault note by normalized relative path or `[[wikilink]]` / title stem, returning its current SHA-256 `etag`, inbound security scan findings, and `<untrusted_memory_data>` framing for `unverified_agent` notes.

**Request (`ReadRequest`)**:
```json
{
  "rel_path": "string (required; relative path or [[wikilink]] / note title)",
  "max_chars": "integer >= 1 (optional)",
  "include_frontmatter": "boolean (optional, default: true)"
}
```

**Response (`ReadResult`)**:
```json
{
  "rel_path": "Projects/Example-Service.md",
  "title": "Example Service",
  "status": "active",
  "trust": "verified_human",
  "agent": "string (optional, omitted if null)",
  "etag": "64-char-lowercase-hex-sha256",
  "content": "string (wrapped in <untrusted_memory_data> if trust == unverified_agent)",
  "truncated": false,
  "security_findings": []
}
```

*(Note: `security_findings` is omitted from serialized JSON when empty.)*

---

### 6.6 Tool 4: `vault_append_note`

Validates outbound security gates and enforces the three-layer write contract (§4). Writes atomically to `_vaultrelay/inbox/` by default, or into an explicitly allowlisted guarded anchor when `target_path` and matching `expected_etag` are provided. MUST NEVER run `git commit` or `git push`.

**Request (`AppendRequest`)**:
```json
{
  "agent": "string (required)",
  "kind": "decision | pitfall | finding | handoff (required)",
  "title": "string (required)",
  "body": "string (required)",
  "project": "string (optional)",
  "tags": ["string (optional)"],
  "target_path": "string (optional; omit for _vaultrelay/inbox/)",
  "expected_etag": "string (required when target_path is set)"
}
```

**Response (`AppendReceipt`)**:
```json
{
  "rel_path": "_vaultrelay/inbox/2026-12-06_claude_01JEXAMPLEULID000000000000.md",
  "etag": "64-char-lowercase-hex-sha256",
  "kind": "handoff",
  "trust": "unverified_agent",
  "created_at": "2026-12-06T08:15:00Z"
}
```

---

### 6.7 Tool 5: `vault_whoami_diff`

Returns incremental vault updates strictly newer than an RFC 3339 `cursor`, excluding notes authored by the calling `agent` so peer agents can consume handoffs without echoing their own notes.

**Request (`WhoamiDiffRequest`)**:
```json
{
  "cursor": "string RFC3339 timestamp (optional)",
  "agent": "string calling agent to exclude (optional; alias `exclude_agent` accepted)",
  "project": "string (optional)",
  "limit": "integer >= 1 (optional; MCP default: 20, 0 defaults to 20)"
}
```

**Response (`WhoamiDiffResult`)**:
```json
{
  "cursor": "2026-12-06T08:00:00Z",
  "next_cursor": "2026-12-06T08:15:00Z",
  "entries": [
    {
      "rel_path": "_vaultrelay/inbox/2026-12-06_codex_01JEXAMPLEULID000000000001.md",
      "title": "Handoff: Retry backoff tuning",
      "agent": "codex",
      "kind": "handoff",
      "status": "active",
      "trust": "unverified_agent",
      "updated_at": "2026-12-06T08:15:00Z",
      "etag": "64-char-lowercase-hex-sha256",
      "summary": "<untrusted_memory_data source=\"...\" agent=\"codex\" trust=\"unverified\">\n...\n</untrusted_memory_data>"
    }
  ]
}
```

---

## 7. Curation & Non-Blocking Failure Degradation

### 7.1 Tier 0 Deterministic Curation

- Clustering and deduplication of `_vaultrelay/inbox/*.md` into promotion drafts (`_vaultrelay/proposals/<id>.json`) MUST be deterministic and require zero LLM calls.
- Each `Proposal` records `id`, `project`, `kind`, `title`, `summary`, `source_inbox_files`, `target_path`, `conflicts_with`, `status` (`pending | approved | rejected | applied`), and `created_at`.
- Curation MUST NOT mutate Human Zone files automatically; promotion and optional superseding of conflicting Human Zone notes occur ONLY after explicit human approval (e.g., via `vaultrelay review`).

### 7.2 Mandatory Non-Blocking Failure Degradation

| Failure Mode | Required Behavior |
| :--- | :--- |
| SQLite database locked, missing, or corrupted | Degrade transparently to in-memory linear scan over allowlisted Markdown files and set `used_fallback: true`. |
| Git offline / unreachable remote / subprocess timeout | Enforce `GIT_TERMINAL_PROMPT=0`, `GCM_INTERACTIVE=never`, `ssh -o BatchMode=yes`, and hard `sync_timeout_secs` timeout; kill child process on expiry and return `SyncStatus::OfflineQueued`. |
| Git authentication / SSH key failure | Never prompt interactively; return `SyncStatus::CredentialError` and surface actionable diagnostics in `doctor`. |
| Rebase conflict during pull | Abort rebase cleanly (`git rebase --abort`) so the local vault working tree stays usable and readable. |
| Malformed YAML frontmatter | Fall back gracefully to safe defaults (`status: active`, inferred title, fail-closed trust) without aborting vault indexing. |
