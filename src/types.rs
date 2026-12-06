//! Frozen shared data structures, protocol contracts, and domain traits for VaultRelay.
//!
//! # Contract Stability
//! Phase 2 coders (`coder-core`, `coder-index`, `coder-workflow`) MUST NOT modify this file
//! without explicit coordinator approval. All cross-module interfaces are defined here.

use std::fmt;
use std::str::FromStr;

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Canonical directory and marker constants frozen across all modules.
pub const VAULTRELAY_DIR: &str = "_vaultrelay";
pub const INBOX_DIR: &str = "_vaultrelay/inbox";
pub const PROPOSALS_DIR: &str = "_vaultrelay/proposals";
pub const CACHE_DIR: &str = "_vaultrelay/.cache";
pub const CONFIG_REL_PATH: &str = "_vaultrelay/config.toml";
pub const AGENT_NOTES_START: &str = "<!-- agent-notes:start -->";
pub const AGENT_NOTES_END: &str = "<!-- agent-notes:end -->";
pub const DEFAULT_REVIEW_AFTER_DAYS: i64 = 90;
pub const DEFAULT_BOOT_MAX_TOKENS: usize = 1200;

/// Memory lifecycle status tracked in frontmatter and enforced during retrieval.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LifecycleStatus {
    #[default]
    Active,
    Superseded,
    Archived,
}

impl LifecycleStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Superseded => "superseded",
            Self::Archived => "archived",
        }
    }
}

impl fmt::Display for LifecycleStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for LifecycleStatus {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "active" => Ok(Self::Active),
            "superseded" => Ok(Self::Superseded),
            "archived" => Ok(Self::Archived),
            other => Err(format!("unknown lifecycle status: {other}")),
        }
    }
}

/// Trust provenance tier for a vault document.
///
/// Defaults to `UnverifiedAgent` (fail-closed) when provenance is unknown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TrustTier {
    VerifiedHuman,
    #[default]
    UnverifiedAgent,
}

impl TrustTier {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::VerifiedHuman => "verified_human",
            Self::UnverifiedAgent => "unverified_agent",
        }
    }
}

impl fmt::Display for TrustTier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for TrustTier {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "verified_human" | "verified" | "human" => Ok(Self::VerifiedHuman),
            "unverified_agent" | "unverified" | "agent" => Ok(Self::UnverifiedAgent),
            other => Err(format!("unknown trust tier: {other}")),
        }
    }
}

/// Structured category for agent-authored notes and curation proposals.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoteKind {
    Decision,
    Pitfall,
    Finding,
    Handoff,
}

impl NoteKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Decision => "decision",
            Self::Pitfall => "pitfall",
            Self::Finding => "finding",
            Self::Handoff => "handoff",
        }
    }
}

impl fmt::Display for NoteKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for NoteKind {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "decision" => Ok(Self::Decision),
            "pitfall" => Ok(Self::Pitfall),
            "finding" => Ok(Self::Finding),
            "handoff" => Ok(Self::Handoff),
            other => Err(format!("unknown note kind: {other}")),
        }
    }
}

/// Parsed YAML frontmatter metadata for a Markdown vault note.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Frontmatter {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default)]
    pub status: LifecycleStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub superseded_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_after: Option<NaiveDate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<NoteKind>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trust: Option<TrustTier>,
}

/// Canonical in-memory representation of a Markdown document inside the vault.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultDocument {
    /// Forward-slash normalized path relative to the vault root (e.g. `Decisions/auth.md`).
    pub rel_path: String,
    pub title: String,
    pub frontmatter: Frontmatter,
    pub body: String,
    pub wikilinks: Vec<String>,
    pub tags: Vec<String>,
    /// Lowercase hex SHA-256 digest of the raw on-disk file bytes.
    pub etag: String,
    pub mtime_secs: i64,
    pub size_bytes: u64,
    pub trust: TrustTier,
    pub is_inbox: bool,
}

/// Ranked search hit returned by `vault_search` and CLI search commands.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchResult {
    pub rel_path: String,
    pub title: String,
    pub status: LifecycleStatus,
    pub trust: TrustTier,
    pub snippet: String,
    pub score: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<DateTime<Utc>>,
    pub etag: String,
}

/// Request payload for MCP tool `vault_search`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchRequest {
    pub query: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(default = "default_search_limit")]
    pub limit: usize,
    #[serde(default)]
    pub include_superseded: bool,
    #[serde(default)]
    pub include_archived: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trust_filter: Option<TrustTier>,
}

fn default_search_limit() -> usize {
    10
}

/// Response payload for MCP tool `vault_search`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchResponse {
    pub results: Vec<SearchResult>,
    pub used_fallback: bool,
    pub total_candidates: usize,
}

/// Request payload for MCP tool `vault_boot`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct BootRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<usize>,
    #[serde(default)]
    pub include_unverified: bool,
}

/// Output produced by `vault_boot` and `vaultrelay boot`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BootResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub markdown_brief: String,
    pub token_count: usize,
    pub max_tokens: usize,
    pub sync_status: SyncStatus,
    pub included_paths: Vec<String>,
}

/// Request payload for MCP tool `vault_read`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadRequest {
    pub rel_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_chars: Option<usize>,
    #[serde(default = "default_true")]
    pub include_frontmatter: bool,
}

fn default_true() -> bool {
    true
}

/// Response payload for MCP tool `vault_read`.
///
/// Unverified agent notes MUST be wrapped in `<untrusted_memory_data ...>` framing
/// before returning to callers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadResult {
    pub rel_path: String,
    pub title: String,
    pub status: LifecycleStatus,
    pub trust: TrustTier,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    pub etag: String,
    pub content: String,
    pub truncated: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub security_findings: Vec<SecurityFinding>,
}

/// Request payload for MCP tool `vault_append_note` and CLI append commands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppendRequest {
    pub agent: String,
    pub kind: NoteKind,
    pub title: String,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// When `None`, writes an append-only inbox note under `_vaultrelay/inbox/`.
    /// When `Some`, targets an allowlisted file containing guarded anchor markers and
    /// requires `expected_etag` to match the on-disk SHA-256.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_etag: Option<String>,
}

/// Receipt returned after a validated atomic append operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppendReceipt {
    pub rel_path: String,
    pub etag: String,
    pub kind: NoteKind,
    pub trust: TrustTier,
    pub created_at: DateTime<Utc>,
}

/// Request payload for MCP tool `vault_whoami_diff`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct WhoamiDiffRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(default = "default_diff_limit")]
    pub limit: usize,
}

fn default_diff_limit() -> usize {
    25
}

/// Single change entry reported by `vault_whoami_diff`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WhoamiDiffEntry {
    pub rel_path: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<NoteKind>,
    pub status: LifecycleStatus,
    pub trust: TrustTier,
    pub updated_at: DateTime<Utc>,
    pub etag: String,
    pub summary: String,
}

/// Output produced by `vault_whoami_diff` for cross-agent incremental handoff.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WhoamiDiffResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    pub next_cursor: String,
    pub entries: Vec<WhoamiDiffEntry>,
}

/// Classification of a bidirectional security finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecurityFindingKind {
    Secret,
    PromptInjection,
    WriteContract,
    ScopeViolation,
}

/// Enforcement severity for a security finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecuritySeverity {
    Warning,
    Block,
}

/// Structured security finding; MUST NEVER contain raw secret material.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecurityFinding {
    pub rule_id: String,
    pub kind: SecurityFindingKind,
    pub severity: SecuritySeverity,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redacted_match: Option<String>,
}

/// Typed security errors enforced across read/write/config boundaries.
#[derive(Debug, Error, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SecurityError {
    #[error("secret detected ({} finding(s))", .findings.len())]
    SecretDetected { findings: Vec<SecurityFinding> },

    #[error("prompt injection pattern detected ({} finding(s))", .findings.len())]
    PromptInjectionDetected { findings: Vec<SecurityFinding> },

    #[error("write contract violation on '{path}': {reason}")]
    WriteContractViolation { path: String, reason: String },

    #[error("scope denied for '{path}': {reason}")]
    ScopeDenied { path: String, reason: String },

    #[error("etag mismatch on '{path}': expected '{expected}', actual '{actual}'")]
    EtagMismatch {
        path: String,
        expected: String,
        actual: String,
    },
}

/// Non-blocking Git synchronization outcome reported by sync & boot flows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SyncStatus {
    Synced,
    OfflineQueued,
    CredentialError,
    NotGitRepo,
    #[default]
    Disabled,
}

impl SyncStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Synced => "synced",
            Self::OfflineQueued => "offline_queued",
            Self::CredentialError => "credential_error",
            Self::NotGitRepo => "not_git_repo",
            Self::Disabled => "disabled",
        }
    }
}

impl fmt::Display for SyncStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Lifecycle state of a Tier 0 Curator promotion proposal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ProposalStatus {
    #[default]
    Pending,
    Approved,
    Rejected,
    Applied,
}

/// Promotion proposal generated by Tier 0 Curator for human review (`vaultrelay review`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proposal {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub kind: NoteKind,
    pub title: String,
    pub summary: String,
    pub source_inbox_files: Vec<String>,
    pub target_path: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conflicts_with: Vec<String>,
    #[serde(default)]
    pub status: ProposalStatus,
    pub created_at: DateTime<Utc>,
}

/// Unified domain error type for all VaultRelay subsystems.
#[derive(Debug, Error)]
pub enum VaultError {
    #[error("security error: {0}")]
    Security(#[from] SecurityError),

    #[error("configuration error: {0}")]
    Config(String),

    #[error("resource not found: {0}")]
    NotFound(String),

    #[error("invalid path: {0}")]
    InvalidPath(String),

    #[error("parse error: {0}")]
    Parse(String),

    #[error("index error: {0}")]
    Index(String),

    #[error("sync error: {0}")]
    Sync(String),

    #[error("curator error: {0}")]
    Curator(String),

    #[error("mcp protocol error: {0}")]
    McpProtocol(String),

    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),

    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    #[error("serialization error: {0}")]
    Serialization(String),
}

pub type VaultResult<T> = Result<T, VaultError>;

/// Trait implemented by outbound secret scanners (`security` module).
pub trait SecretScanner: Send + Sync {
    fn scan_secrets(&self, content: &str) -> Vec<SecurityFinding>;
}

/// Trait implemented by inbound prompt-injection scanners (`security` module).
pub trait InjectionScanner: Send + Sync {
    fn scan_injection(&self, content: &str) -> Vec<SecurityFinding>;
}

/// Trait implemented by the search & indexing layer (`index` module).
pub trait SearchBackend: Send + Sync {
    fn search(&self, request: &SearchRequest) -> VaultResult<SearchResponse>;
}

/// Trait implemented by the non-blocking Git sync subsystem (`sync` module).
pub trait SyncProvider: Send + Sync {
    fn sync_pull(&self) -> SyncStatus;
    fn sync_status(&self) -> SyncStatus;
}
