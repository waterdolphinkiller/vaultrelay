# VaultRelay

Single-binary Rust CLI, stdio MCP server, and Agent Hooks tool for sharing an Obsidian Markdown vault safely across multiple AI agents.

## Highlights

- **Human-First Vault Safety**: Three-layer write defense — the Human Zone is strictly read-only; agents write append-only notes under `_vaultrelay/inbox/` or to explicitly allowlisted guarded anchors (`<!-- agent-notes:start -->` .. `<!-- agent-notes:end -->`) with SHA-256 `etag` verification and atomic temp+fsync+rename writes.
- **Bidirectional Security**: Allowlist-first scope configuration, outbound secret scanning (20+ regex rules + Shannon entropy), and inbound prompt-injection detection (15+ patterns + `<untrusted_memory_data>` framing).
- **Bilingual Hybrid Search**: Bundled SQLite FTS5 dual-table index (`fts_en` `porter unicode61` + `fts_cjk` `trigram` + 2-char CJK `LIKE` fallback) with Reciprocal Rank Fusion (RRF) and automatic in-memory linear fallback on SQLite lock/corruption.
- **Standard MCP Stdio Server**: Exposes 5 focused tools (`vault_boot`, `vault_search`, `vault_read`, `vault_append_note`, `vault_whoami_diff`).
- **Memory Lifecycle & Human Curation**: `active` / `superseded` / `archived` lifecycle states, 90-day `review_after` defaults, Tier 0 Curator proposals, and an interactive `ratatui` review TUI.

## Architecture & Development

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for module boundaries, frozen contracts, and build/test instructions.

## License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE).
