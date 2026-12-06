---
title: "ADR-001: Bundled SQLite FTS5 for Local Indexing"
status: active
kind: decision
project: example-service
tags: [adr, storage, sqlite, fts5]
trust: verified_human
review_after: 2027-06-01
---

# ADR-001: Bundled SQLite FTS5 for Local Indexing

## Context

[[Example-Service]] requires fast, offline-first search over plain-text Markdown knowledge across macOS, Linux, and Windows without running external database daemons or embedding cloud API keys.

## Decision

Store all durable knowledge as UTF-8 Markdown files with YAML frontmatter and build a **disposable** bundled SQLite FTS5 index inside `_vaultrelay/.cache/` (gitignored).

- Use `porter unicode61` tokenization for Latin/English terms.
- Use `trigram` tokenization plus a parameterized `LIKE` fallback for 2-character CJK queries.
- Degrade transparently to an in-memory linear scan if the cache database is locked or corrupted.

## Consequences

- Zero runtime dependencies and instant single-binary portability.
- Deleting `_vaultrelay/.cache/` never loses user data; `vaultrelay index --rebuild` restores the index cleanly.
- Related operational pitfall to avoid during cache warmups: [[Pitfall-001-Retry-Storm]].
