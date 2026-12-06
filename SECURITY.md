# Security Policy

## Supported Versions

Security fixes and advisories are provided for the following VaultRelay release lines:

| Version | Supported |
| ------- | --------- |
| `0.1.x` | Yes       |
| `< 0.1.0` | No      |

## Security Scope

VaultRelay is designed to safely bridge local Obsidian Markdown vaults with AI coding agents (CLI, stdio MCP server, and Agent Hooks). The following security boundaries are explicitly in scope:

- **Three-layer write defense**: Enforcing read/write policy checks, safe target validation, and atomic file replacement before mutating vault Markdown or index state.
- **Outbound secret scanner**: Detecting and blocking accidental exposure of credentials, API keys, tokens, and private keys before content is synced, emitted, or relayed to agents.
- **Inbound prompt-injection framing**: Structurally delimiting untrusted vault notes and external records returned via CLI/MCP so downstream models treat vault content as untrusted data rather than executable instructions.
- **Path and symlink confinement**: Canonicalizing and verifying all file paths to prevent directory traversal or symlink escapes outside the configured vault root.
- **Reversible configuration snapshots**: Capturing reversible backups prior to modifying external agent MCP or hook configuration files.

## Reporting a Vulnerability

Please **do not** report suspected security vulnerabilities through public GitHub issues, pull requests, or discussions.

Report vulnerabilities privately using GitHub Security Advisories:

- **Private disclosure form**: <https://github.com/waterdolphinkiller/vaultrelay/security/advisories/new>

When submitting a report, please include:

- A clear description of the vulnerability and its potential impact.
- Minimal steps to reproduce (or a proof-of-concept using synthetic/redacted test data only — **never** include real API keys, tokens, or sensitive personal vault files).
- Your `vaultrelay --version`, operating system, and architecture.
- Any suggested fix or mitigation, if you have one.

## Response SLA

- **Acknowledgement**: Within **48 hours** of submission.
- **Triage & Assessment**: Within **5 business days**, including severity assessment and confirmation of whether the report is in scope.
- **Remediation & Disclosure**: We aim to release fixes for confirmed High/Critical issues as quickly as possible and coordinate public disclosure once a patched release is available.
