# VaultRelay Compaction State & Milestone Log

> Updated at every phase boundary so any swarm member can recover cleanly after context compaction.

## Current Phase
- **Phase 1 (Architect & Environment Setup)**: Complete and signed off (`5bf5c2a`, `a77edfa`, `3e66c17`).
- **Phase 2 (Parallel Core Implementation)**: Complete and signed off (`fbbd05e`) — core security & 3-layer write defense (`coder-core`), dual-table SQLite FTS5 + RRF + boot + 5-tool MCP server (`coder-index`), Tier 0 Curator + non-blocking Git sync + CLI/TUI/init/doctor/rollback/stats (`coder-workflow`).
- **Phase 3 (Open-Source Documentation, QA Evaluation Suite & v0.1 Release Audit)**: Complete and signed off (`b95a288`, `1e61311`) — 41/41 tests passing, 0 clippy warnings, 3.33 MB release binary, 100% eval recall/hit/security gates, OVMS v1 spec, CI, licenses, and starter vault.
- **Phase 4 (GitHub Launch Polish — Zero-Compile Distribution, Demo GIF & Launch READMEs)**: `release-eng` (5-target `.github/workflows/release.yml`, `scripts/install.sh`, `scripts/install.ps1`, `Formula/vaultrelay.rb`, `Cargo.toml`, real measured benchmarks), `demo-maker` (`docs/assets/demo.gif`, 960x540, 42.5s, 0.41 MB), and `docs-polish` (`README.md`, `README.zh-CN.md`, `docs/OPEN_VAULT_MEMORY_SPEC.md`, `CONTRIBUTING.md`, `docs/COMPACTION_STATE.md` with zero-404 `waterdolphinkiller/vaultrelay` links, hero GIF, zero-compile quickstart, real benchmarks table, and verification/red-team section) complete; awaiting `release-reviewer` final audit and Phase 4 commit.

## Phase Checklist

### Phase 1 — Architect & Environment Setup (`architect` -> `reviewer`)
- [x] Initialize git repository at project root (`main` branch).
- [x] Install Rustup (`rustc 1.100.1`, `cargo 1.100.1`, `cargo-clippy`, `rustfmt`).
- [x] Install Windows C compiler/linker (`BrechtSanders.WinLibs.POSIX.MSVCRT` GCC 16.2.0) and activate `stable-x86_64-pc-windows-gnu`.
- [x] Run one-time `cargo fetch` to populate local crate cache (`Cargo.lock` committed) for offline sandboxed builds.
- [x] Freeze `Cargo.toml` (lean MIT/Apache-2.0 deps, `<15MB` release profile) and `.gitignore`.
- [x] Freeze `src/types.rs` (all domain structs, enums, 5 MCP tool contracts, security errors, and cross-module traits).
- [x] Create disjoint module stubs (`src/lib.rs`, `src/main.rs`, `config.rs`, `security/mod.rs`, `fs_ops.rs`, `parser.rs`, `index/mod.rs`, `boot.rs`, `mcp/mod.rs`, `curator.rs`, `sync.rs`, `cli/mod.rs`) plus FTS5 + serde unit tests in `src/lib.rs`.
- [x] Author `docs/ARCHITECTURE.md` (Compaction Anchor) and `docs/COMPACTION_STATE.md`.
- [x] Verify `cargo check --all-targets --offline`, `cargo test --offline`, and `cargo clippy --all-targets --offline -- -D warnings` pass with 0 warnings.
- [x] Create clean git commits on `main`.

### Phase 2 — Parallel Core Implementation (Disjoint Ownership)
- [x] `coder-core`: `src/config.rs`, `src/security/` (24 secret regex rules + Shannon entropy, 17 prompt-injection rules, `<untrusted_memory_data>` framing), `src/fs_ops.rs` (3-layer write defense, SHA-256 `etag` CAS, atomic write), `tests/core_security_fs.rs`.
- [x] `coder-index`: `src/parser.rs`, `src/index/` (dual-table SQLite FTS5 `fts_en` + `fts_cjk` + 2-char CJK `LIKE` + RRF + 1-hop wikilink boost + parallel linear fallback), `src/boot.rs`, `src/mcp/` (5 JSON-RPC 2.0 stdio tools), `tests/index_boot_mcp.rs`.
- [x] `coder-workflow`: `src/curator.rs` (Tier 0 deterministic clustering & conflict pairing), `src/sync.rs` (non-blocking Git sync with `GIT_TERMINAL_PROMPT=0` & hard timeout), `src/cli/` (all 13 subcommands, `ratatui` review TUI, client config backup/rollback, local stats), `src/main.rs`, `tests/workflow_cli_sync.rs`.
- [x] `reviewer`: Audited Phase 2 implementation, security invariants, `cargo fmt`, `cargo clippy`, and `cargo test`; landed cleanly in `fbbd05e`.

### Phase 3 — Open-Source Docs, QA Eval Suite & Release Audit
- [x] `coder-docs`: Polished `README.md` and `README.zh-CN.md` (100% aligned with `src/cli/mod.rs`, `src/config.rs`, `src/types.rs`, `src/mcp/tools.rs`).
- [x] `coder-docs`: Authored normative `docs/OPEN_VAULT_MEMORY_SPEC.md` (Open Vault Memory Spec v1).
- [x] `coder-docs`: Authored `CONTRIBUTING.md`, `LICENSE-MIT`, `LICENSE-APACHE`, and cross-platform `.github/workflows/ci.yml` (with `< 15 MB` release binary check).
- [x] `coder-docs`: Created ready-to-use `templates/starter-vault/` (`Projects/Example-Service.md`, `Decisions/ADR-001-Storage.md`, `Pitfalls/Pitfall-001-Retry-Storm.md`, `Journal/README.md`, `_vaultrelay/config.toml`, `_vaultrelay/inbox/.gitkeep`, `_vaultrelay/proposals/.gitkeep`, `.gitignore`).
- [x] `coder-qa`: End-to-end QA & benchmark evaluation suite (`tests/eval_suite.rs`, `tests/integration_cli.rs`, commit `b95a288`: 41/41 tests, 100% pitfall hit / bilingual Top-5 recall / security red-team, 92.2%–93.1% token savings, < 15ms P99 search, < 1000ms 5k-note rebuild, 3.33 MB stripped release binary).
- [x] `reviewer`: Signed off Phase 3 & v0.1 release at HEAD `1e61311`.

### Phase 4 — GitHub Launch Polish (`waterdolphinkiller/vaultrelay`)
- [x] `release-eng`: Added 5-target `.github/workflows/release.yml` (`SHA256SUMS.txt` + `< 15 MB` gate), zero-compile `scripts/install.sh` and `scripts/install.ps1`, `Formula/vaultrelay.rb`, updated `Cargo.toml` repo URLs, and measured real release benchmarks (3.33 MB binary, 16.84 ms median cold start, 12.22–23.62 MB peak RSS, 816.28 ms 5k rebuild, 100% Top-5 recall at 0.57/4.76/10.16 ms P50/P95/P99, 93.0% token savings vs full vault).
- [x] `demo-maker`: Recorded real CLI outputs and rendered `docs/assets/demo.gif` (`960x540`, `42.5s`, `0.41 MB`, visually inspected across all scenes).
- [x] `docs-polish`: Revamped `README.md` and `README.zh-CN.md` (hero Demo GIF, zero-compile 30s quickstart at top, Build from Source at bottom, Real Measured Benchmarks table, Verification & Security Red-Team section, CI & Release badges), polished `docs/OPEN_VAULT_MEMORY_SPEC.md`, `CONTRIBUTING.md`, and `docs/COMPACTION_STATE.md` with zero placeholder URLs or hardcoded local paths.
- [ ] `release-reviewer`: Final Phase 4 audit (`release.yml`, installers, `demo.gif` visual inspection, READMEs, 0-placeholder repo grep, offline `fmt`/`clippy`/`test`, and single clean Phase 4 git commit).

## Milestone Log
- **2026-12-06 (Phase 1)**: Initialized repo, installed Rustup (`rustc 1.100.1` / `cargo 1.100.1`) + WinLibs GCC 16.2.0 (`stable-x86_64-pc-windows-gnu`), froze `Cargo.toml`, `Cargo.lock`, `src/types.rs`, all 10 disjoint module stubs, `docs/ARCHITECTURE.md`, and `docs/COMPACTION_STATE.md`.
- **2026-12-06 (Phase 2 — `fbbd05e`)**: Completed and verified all core Rust subsystems (`config`, `security`, `fs_ops`, `parser`, `index`, `boot`, `mcp`, `curator`, `sync`, `cli`) with unit and integration tests passing offline with zero warnings.
- **2026-12-06 (Phase 3 — `b95a288`, `1e61311`)**: Delivered `tests/eval_suite.rs`, `tests/integration_cli.rs`, open-source documentation (`README.md`, `README.zh-CN.md`, `docs/OPEN_VAULT_MEMORY_SPEC.md`, `CONTRIBUTING.md`), dual licenses, cross-platform CI, and `templates/starter-vault/`; signed off for v0.1 release.
- **2026-12-06 (Phase 4)**: Delivered zero-compile release automation & installers (`release-eng`), 0.41 MB real-output hero demo GIF (`demo-maker`), and GitHub launch READMEs with real measured benchmarks & security red-team verification (`docs-polish`) targeting `https://github.com/waterdolphinkiller/vaultrelay`.
