# Private Journal Zone (Excluded by Default)

Files in `Journal/` are **excluded from AI agent visibility by default** via `deny_globs` in `_vaultrelay/config.toml`.

## Why?

VaultRelay follows an **allowlist-first** security model (`deny_globs` always override `allow_globs`). Personal reflections, daily logs, finance notes (`Finance/`), and private scratchpads (`Private/`) stay completely invisible to `vault_boot`, `vault_search`, `vault_read`, and `vault_whoami_diff` unless you explicitly opt them in.

## Opting In (Not Recommended for Personal Notes)

If you intentionally want agents to read a specific folder, add its glob to `allow_globs` and remove any matching entry from `deny_globs` in `_vaultrelay/config.toml`, then run `vaultrelay doctor` to verify your scope.
