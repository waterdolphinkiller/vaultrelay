//! Stdio JSON-RPC 2.0 MCP server exposing the 5 frozen VaultRelay tools:
//! `vault_boot`, `vault_search`, `vault_read`, `vault_append_note`, `vault_whoami_diff`.
//!
//! Owned in Phase 2 by `coder-index`.

pub mod tools;

use std::io::{self, BufRead, Write};

use serde_json::{json, Value};

use crate::config::VaultConfig;
use crate::index::VaultIndex;
use crate::security::SecurityEngine;
use crate::types::{VaultError, VaultResult};

/// MCP protocol version implemented by VaultRelay.
pub const MCP_PROTOCOL_VERSION: &str = "2024-11-05";

/// Canonical MCP tool names exposed over stdio.
pub const MCP_TOOLS: [&str; 5] = [
    "vault_boot",
    "vault_search",
    "vault_read",
    "vault_append_note",
    "vault_whoami_diff",
];

/// Stateful stdio JSON-RPC 2.0 MCP server handle.
#[derive(Debug, Clone)]
pub struct McpServer {
    config: VaultConfig,
    index: VaultIndex,
    security: SecurityEngine,
}

impl McpServer {
    /// Creates a new `McpServer` bound to `config`.
    pub fn new(config: VaultConfig) -> VaultResult<Self> {
        let index = VaultIndex::open(config.clone())?;
        let security = SecurityEngine::new();
        Ok(Self {
            config,
            index,
            security,
        })
    }

    /// Processes a single newline-delimited JSON-RPC 2.0 message.
    ///
    /// Returns `None` for blank lines and JSON-RPC notifications (such as
    /// `notifications/initialized`). Never writes to `stdout`.
    pub fn handle_json_rpc_line(&self, line: &str) -> Option<String> {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return None;
        }

        let payload: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(e) => {
                return Some(json_rpc_error(
                    Value::Null,
                    -32700,
                    &format!("Parse error: {e}"),
                ));
            }
        };

        let Some(obj) = payload.as_object() else {
            return Some(json_rpc_error(
                Value::Null,
                -32600,
                "Invalid Request: expected JSON object",
            ));
        };

        let id = obj.get("id").cloned();
        let is_notification = id.is_none();

        if obj.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
            return Some(json_rpc_error(
                id.unwrap_or(Value::Null),
                -32600,
                "Invalid Request: jsonrpc must be \"2.0\"",
            ));
        }

        let Some(method) = obj.get("method").and_then(Value::as_str) else {
            return Some(json_rpc_error(
                id.unwrap_or(Value::Null),
                -32600,
                "Invalid Request: missing method",
            ));
        };

        let params = obj.get("params").cloned().unwrap_or_else(|| json!({}));

        match method {
            "notifications/initialized" | "notifications/cancelled" => None,
            "initialize" => {
                let req_id = id?;
                let result = json!({
                    "protocolVersion": MCP_PROTOCOL_VERSION,
                    "capabilities": {
                        "tools": {
                            "listChanged": false
                        }
                    },
                    "serverInfo": {
                        "name": "vaultrelay",
                        "version": env!("CARGO_PKG_VERSION")
                    }
                });
                Some(json_rpc_result(req_id, result))
            }
            "ping" => {
                let req_id = id?;
                Some(json_rpc_result(req_id, json!({})))
            }
            "tools/list" => {
                let req_id = id?;
                Some(json_rpc_result(
                    req_id,
                    json!({
                        "tools": tools::tool_definitions()
                    }),
                ))
            }
            "tools/call" => {
                let req_id = id?;
                let Some(tool_name) = params.get("name").and_then(Value::as_str) else {
                    return Some(json_rpc_error(
                        req_id,
                        -32602,
                        "Invalid params: missing tool name",
                    ));
                };

                if !MCP_TOOLS.contains(&tool_name) {
                    return Some(json_rpc_error(
                        req_id,
                        -32602,
                        &format!("Invalid params: unknown tool '{tool_name}'"),
                    ));
                }

                let arguments = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));

                match tools::dispatch_tool(
                    &self.config,
                    &self.index,
                    &self.security,
                    tool_name,
                    arguments,
                ) {
                    Ok(value) => {
                        let text =
                            serde_json::to_string(&value).unwrap_or_else(|_| "{}".to_string());
                        let result = json!({
                            "content": [
                                {
                                    "type": "text",
                                    "text": text
                                }
                            ],
                            "isError": false
                        });
                        Some(json_rpc_result(req_id, result))
                    }
                    Err(VaultError::McpProtocol(msg)) => Some(json_rpc_error(req_id, -32602, &msg)),
                    Err(err) => {
                        let result = json!({
                            "content": [
                                {
                                    "type": "text",
                                    "text": err.to_string()
                                }
                            ],
                            "isError": true
                        });
                        Some(json_rpc_result(req_id, result))
                    }
                }
            }
            other => {
                if is_notification || other.starts_with("notifications/") {
                    None
                } else {
                    Some(json_rpc_error(
                        id.unwrap_or(Value::Null),
                        -32601,
                        &format!("Method not found: {other}"),
                    ))
                }
            }
        }
    }

    /// Runs the blocking newline-delimited JSON-RPC 2.0 loop over `stdin` / `stdout`.
    ///
    /// Strictly reserves `stdout` for JSON-RPC responses only.
    pub fn run_stdio(&self) -> VaultResult<()> {
        let stdin = io::stdin();
        let stdout = io::stdout();
        let mut out = stdout.lock();

        for line_result in stdin.lock().lines() {
            let line = line_result?;
            if let Some(response) = self.handle_json_rpc_line(&line) {
                writeln!(out, "{response}")?;
                out.flush()?;
            }
        }

        Ok(())
    }
}

fn json_rpc_result(id: Value, result: Value) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result
    })
    .to_string()
}

fn json_rpc_error(id: Value, code: i64, message: &str) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message
        }
    })
    .to_string()
}
