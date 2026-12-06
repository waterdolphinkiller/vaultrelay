//! MCP tool definitions (JSON schemas) and dispatch handlers for the 5 frozen VaultRelay tools:
//! `vault_boot`, `vault_search`, `vault_read`, `vault_append_note`, `vault_whoami_diff`.
//!
//! Owned in Phase 2 by `coder-index`.

use std::time::UNIX_EPOCH;

use serde_json::{json, Value};

use crate::boot::{assemble_boot, compute_whoami_diff};
use crate::config::VaultConfig;
use crate::fs_ops::{append_note, read_vault_file};
use crate::index::VaultIndex;
use crate::parser::parse_markdown_document;
use crate::security::SecurityEngine;
use crate::sync::cached_sync_status;
use crate::types::{
    AppendRequest, BootRequest, ReadRequest, ReadResult, SearchBackend, SearchRequest, VaultError,
    VaultResult, WhoamiDiffRequest,
};

/// Returns the MCP `tools/list` schema definitions for the exact 5 VaultRelay tools.
pub fn tool_definitions() -> Value {
    json!([
        {
            "name": "vault_boot",
            "description": "Assemble a token-budgeted, active-only project context brief prioritizing verified engineering decisions, pitfalls, and framed recent agent inbox updates.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project": {
                        "type": "string",
                        "description": "Optional project name to filter notes."
                    },
                    "max_tokens": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "Strict upper bound on returned brief tokens (defaults to config.max_boot_tokens = 1200)."
                    },
                    "include_unverified": {
                        "type": "boolean",
                        "default": false,
                        "description": "Whether to expand unverified agent excerpts in the change feed."
                    }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "vault_search",
            "description": "Hybrid bilingual (English + CJK) search over allowlisted vault notes using dual-table SQLite FTS5, 2-char CJK LIKE fallback, RRF fusion, and 1-hop wikilink boost.",
            "inputSchema": {
                "type": "object",
                "required": ["query"],
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Search query in English, CJK, or mixed bilingual text."
                    },
                    "project": {
                        "type": "string",
                        "description": "Optional project filter."
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "default": 10,
                        "description": "Maximum number of ranked hits to return."
                    },
                    "include_superseded": {
                        "type": "boolean",
                        "default": false,
                        "description": "Include superseded notes (penalized and tagged with [SUPERSEDED])."
                    },
                    "include_archived": {
                        "type": "boolean",
                        "default": false,
                        "description": "Include archived notes."
                    },
                    "trust_filter": {
                        "type": "string",
                        "enum": ["verified_human", "unverified_agent"],
                        "description": "Optional trust provenance filter."
                    }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "vault_read",
            "description": "Read an allowlisted vault note by relative path or [[wikilink]], returning SHA-256 etag, inbound prompt-injection findings, and <untrusted_memory_data> framing for unverified notes.",
            "inputSchema": {
                "type": "object",
                "required": ["rel_path"],
                "properties": {
                    "rel_path": {
                        "type": "string",
                        "description": "Relative path (e.g. Decisions/auth.md) or [[wikilink]] / note title."
                    },
                    "max_chars": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "Optional maximum character length before truncation."
                    },
                    "include_frontmatter": {
                        "type": "boolean",
                        "default": true,
                        "description": "Whether to include raw YAML frontmatter in returned content."
                    }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "vault_append_note",
            "description": "Safely append a note into _vaultrelay/inbox/ (or an explicitly allowlisted guarded anchor with matching expected_etag) after outbound secret and prompt-injection checks. Never executes git commit.",
            "inputSchema": {
                "type": "object",
                "required": ["agent", "kind", "title", "body"],
                "properties": {
                    "agent": {
                        "type": "string",
                        "description": "Identifier of the authoring AI agent (e.g. claude, codex)."
                    },
                    "kind": {
                        "type": "string",
                        "enum": ["decision", "pitfall", "finding", "handoff"],
                        "description": "Structured category of the note."
                    },
                    "title": {
                        "type": "string",
                        "description": "Short title for the note."
                    },
                    "body": {
                        "type": "string",
                        "description": "Markdown body content (scanned for secrets and prompt injection)."
                    },
                    "project": {
                        "type": "string",
                        "description": "Optional project tag."
                    },
                    "tags": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional list of tags."
                    },
                    "target_path": {
                        "type": "string",
                        "description": "Optional allowlisted guarded-anchor file path. Omit to write to _vaultrelay/inbox/."
                    },
                    "expected_etag": {
                        "type": "string",
                        "description": "Required lowercase hex SHA-256 etag when writing to target_path."
                    }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "vault_whoami_diff",
            "description": "Return incremental vault changes newer than an RFC3339 cursor, excluding notes authored by the calling agent so agents can consume peer handoffs cleanly.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "cursor": {
                        "type": "string",
                        "description": "Optional RFC3339 timestamp cursor from a previous call."
                    },
                    "agent": {
                        "type": "string",
                        "description": "Calling agent name to exclude from returned entries."
                    },
                    "project": {
                        "type": "string",
                        "description": "Optional project filter."
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "default": 20,
                        "description": "Maximum entries to return (0 defaults to 20)."
                    }
                },
                "additionalProperties": false
            }
        }
    ])
}

/// Reads and sanitizes a vault document by relative path or `[[wikilink]]`.
pub fn read_note(
    config: &VaultConfig,
    index: &VaultIndex,
    security: &SecurityEngine,
    request: &ReadRequest,
) -> VaultResult<ReadResult> {
    let resolved_rel = index.resolve_wikilink(&request.rel_path)?;
    let (norm_rel, raw_bytes, etag) = read_vault_file(config, &resolved_rel)?;
    let raw_text = String::from_utf8_lossy(&raw_bytes).into_owned();

    let abs_path = config.vault_root.join(&norm_rel);
    let mtime_secs = std::fs::metadata(&abs_path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    let doc = parse_markdown_document(&norm_rel, &raw_text, mtime_secs, raw_bytes.len() as u64);

    let selected = if request.include_frontmatter {
        raw_text
    } else {
        doc.body.clone()
    };

    let (body_for_framing, truncated) = match request.max_chars {
        Some(max_chars) => truncate_chars(&selected, max_chars),
        None => (selected, false),
    };

    let (content, security_findings) = security.sanitize_inbound(
        &doc.rel_path,
        doc.frontmatter.agent.as_deref(),
        doc.trust,
        &body_for_framing,
    );

    Ok(ReadResult {
        rel_path: doc.rel_path,
        title: doc.title,
        status: doc.frontmatter.status,
        trust: doc.trust,
        agent: doc.frontmatter.agent,
        etag,
        content,
        truncated,
        security_findings,
    })
}

/// Dispatches an MCP `tools/call` invocation to the matching VaultRelay handler.
pub fn dispatch_tool(
    config: &VaultConfig,
    index: &VaultIndex,
    security: &SecurityEngine,
    tool_name: &str,
    arguments: Value,
) -> VaultResult<Value> {
    match tool_name {
        "vault_boot" => {
            let req: BootRequest = serde_json::from_value(arguments).map_err(|e| {
                VaultError::McpProtocol(format!("invalid vault_boot arguments: {e}"))
            })?;
            let sync_status = cached_sync_status(config);
            let result = assemble_boot(config, index, security, &req, sync_status)?;
            serde_json::to_value(result).map_err(|e| {
                VaultError::Serialization(format!("failed to serialize BootResult: {e}"))
            })
        }
        "vault_search" => {
            let req: SearchRequest = serde_json::from_value(arguments).map_err(|e| {
                VaultError::McpProtocol(format!("invalid vault_search arguments: {e}"))
            })?;
            let result = index.search(&req)?;
            serde_json::to_value(result).map_err(|e| {
                VaultError::Serialization(format!("failed to serialize SearchResponse: {e}"))
            })
        }
        "vault_read" => {
            let req: ReadRequest = serde_json::from_value(arguments).map_err(|e| {
                VaultError::McpProtocol(format!("invalid vault_read arguments: {e}"))
            })?;
            let result = read_note(config, index, security, &req)?;
            serde_json::to_value(result).map_err(|e| {
                VaultError::Serialization(format!("failed to serialize ReadResult: {e}"))
            })
        }
        "vault_append_note" => {
            let req: AppendRequest = serde_json::from_value(arguments).map_err(|e| {
                VaultError::McpProtocol(format!("invalid vault_append_note arguments: {e}"))
            })?;
            // Outbound security + 3-layer write defense (NEVER runs git commit).
            let receipt = append_note(config, security, &req)?;
            // Best-effort incremental index refresh so subsequent searches see the new note.
            let _ = index.sync_incremental();
            serde_json::to_value(receipt).map_err(|e| {
                VaultError::Serialization(format!("failed to serialize AppendReceipt: {e}"))
            })
        }
        "vault_whoami_diff" => {
            let mut args = arguments;
            // Accept `exclude_agent` as a friendly alias for `agent` when `agent` is omitted.
            if let Some(obj) = args.as_object_mut() {
                if !obj.contains_key("agent") {
                    if let Some(excl) = obj.remove("exclude_agent") {
                        obj.insert("agent".to_string(), excl);
                    }
                }
            }
            let req: WhoamiDiffRequest = serde_json::from_value(args).map_err(|e| {
                VaultError::McpProtocol(format!("invalid vault_whoami_diff arguments: {e}"))
            })?;
            let result = compute_whoami_diff(config, index, security, &req)?;
            serde_json::to_value(result).map_err(|e| {
                VaultError::Serialization(format!("failed to serialize WhoamiDiffResult: {e}"))
            })
        }
        other => Err(VaultError::McpProtocol(format!(
            "unknown MCP tool: {other}"
        ))),
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> (String, bool) {
    let mut iter = text.char_indices();
    match iter.nth(max_chars) {
        Some((byte_idx, _)) => (text[..byte_idx].to_string(), true),
        None => (text.to_string(), false),
    }
}
