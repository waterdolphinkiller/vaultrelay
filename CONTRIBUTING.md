# Contributing to VaultRelay

Thank you for your interest in contributing to **VaultRelay**! This project aims to make Obsidian Markdown vaults a safe, portable, local-first shared memory layer for AI coding agents — with zero cloud lock-in, strict write boundaries, and minimal operational overhead.

---

## Development Prerequisites

- **Rust** (stable toolchain, edition 2021) with `rustfmt` and `clippy`:
  - Install via [rustup.rs](https://rustup.rs/).
- **C Compiler & Linker** (required by `rusqlite` `bundled` SQLite + FTS5 compilation):
  - **Linux**: `build-essential` (`gcc` + `libc6-dev`).
  - **macOS**: `xcode-select --install` (`clang`).
  - **Windows**: Visual Studio Build Tools with C++ workload (`x86_64-pc-windows-msvc`), or MinGW-w64 (`x86_64-pc-windows-gnu`).

---

## Local Verification Workflow

Before opening a pull request, run the full check suite from the repository root:

```bash
# 1. Code formatting
cargo fmt --all -- --check

# 2. Linting (warnings treated as errors)
cargo clippy --all-targets -- -D warnings

# 3. Unit and integration tests
cargo test

# 4. Release build & binary size check (< 15 MB target)
cargo build --release
```

---

## Architectural & Security Invariants

Please read [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) and [docs/OPEN_VAULT_MEMORY_SPEC.md](docs/OPEN_VAULT_MEMORY_SPEC.md) before modifying core subsystems. All pull requests MUST uphold these non-negotiable invariants:

1. **Human-First Write Defense**:
   - The Human Zone (`Projects/`, `Decisions/`, `Pitfalls/`, `Journal/`, etc.) is strictly read-only to agents unless explicitly allowlisted in `guarded_anchor_globs` with matching SHA-256 `etag` and valid `<!-- agent-notes:start -->` / `<!-- agent-notes:end -->` markers.
   - Human text outside guarded anchor markers must remain byte-for-byte identical.
   - All file writes must use atomic persistence (`temp file in same directory -> write_all -> sync_all -> rename/persist`).
2. **No Git Mutation in MCP Handlers**:
   - MCP tool handlers (`vault_boot`, `vault_search`, `vault_read`, `vault_append_note`, `vault_whoami_diff`) MUST NEVER run `git commit` or `git push`.
   - `stdout` in `vaultrelay mcp` is strictly reserved for newline-delimited JSON-RPC 2.0 responses; diagnostics belong on `stderr`.
3. **Bidirectional Security & Data Hygiene**:
   - Never log or persist raw secret values (`SecurityFinding.redacted_match` must mask payloads).
   - Never allow `_vaultrelay/inbox/` notes to spoof `trust: verified_human`.
   - Never break `<untrusted_memory_data>` boundary escaping for `unverified_agent` content.
   - Never commit hardcoded local filesystem paths or real API keys/tokens into source, tests, or documentation.
4. **Non-Blocking Failure Degradation**:
   - Git sync must always set `GIT_TERMINAL_PROMPT=0` and enforce hard subprocess timeouts so agents never hang.
   - SQLite FTS5 lock or corruption must degrade cleanly to the in-memory linear fallback (`used_fallback = true`).
5. **Lean, Permissive Dependencies**:
   - Keep the release binary under `15 MB`.
   - New crate dependencies must use permissive licenses compatible with `MIT OR Apache-2.0` (no GPL/AGPL dependencies).

---

## Pull Request Guidelines

- Keep PRs focused on a single feature, bug fix, or documentation improvement.
- Add or update unit/integration tests for any behavioral or security change.
- Update `README.md`, `README.zh-CN.md`, and `docs/OPEN_VAULT_MEMORY_SPEC.md` whenever CLI flags, config fields, or MCP tool contracts change.
- Use clear, conventional commit messages (e.g. `feat:`, `fix:`, `docs:`, `test:`, `chore:`).

---

## Reporting Security Issues

If you discover a security vulnerability (such as a scope bypass, symlink escape, secret-scanner bypass, or `<untrusted_memory_data>` breakout), please report it privately via [GitHub Security Advisories](https://github.com/waterdolphinkiller/vaultrelay/security/advisories) rather than opening a public issue.

---

## Licensing

By contributing to VaultRelay, you agree that your contributions will be dual-licensed under **MIT** ([LICENSE-MIT](LICENSE-MIT)) and **Apache-2.0** ([LICENSE-APACHE](LICENSE-APACHE)), without any additional terms or conditions.
