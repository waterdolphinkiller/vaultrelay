//! Three-layer write defense and atomic filesystem operations:
//! 1. Human Zone strictly read-only
//! 2. Append-only `_vaultrelay/inbox/YYYY-MM-DD_<agent>_<ulid>.md`
//! 3. Guarded anchor writes with SHA-256 etag verification & atomic temp+fsync+rename
//!
//! Owned in Phase 2 by `coder-core`.

use std::io::{ErrorKind, Write};
use std::path::Path;
use std::thread;
use std::time::Duration;

use chrono::{Duration as ChronoDuration, SecondsFormat, Utc};
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;
use ulid::Ulid;

use crate::config::VaultConfig;
use crate::security::SecurityEngine;
use crate::types::{
    AppendReceipt, AppendRequest, SecurityError, TrustTier, VaultError, VaultResult,
    AGENT_NOTES_END, AGENT_NOTES_START, INBOX_DIR,
};

const MAX_AGENT_NAME_LEN: usize = 48;
const WINDOWS_PERSIST_RETRIES: usize = 5;

/// Computes lowercase hex SHA-256 etag for raw document bytes.
pub fn compute_etag(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

/// Atomically writes `bytes` to `path` via same-directory temp file -> `write_all` ->
/// `sync_all` -> `persist`. Never leaves partial writes on disk.
pub fn atomic_write_bytes(path: &Path, bytes: &[u8]) -> VaultResult<()> {
    let parent = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    std::fs::create_dir_all(parent)?;

    let mut tmp = NamedTempFile::new_in(parent)?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;

    let mut attempt = 0usize;
    loop {
        match tmp.persist(path) {
            Ok(_) => return Ok(()),
            Err(err) => {
                if cfg!(windows)
                    && err.error.kind() == ErrorKind::PermissionDenied
                    && attempt < WINDOWS_PERSIST_RETRIES
                {
                    attempt += 1;
                    tmp = err.file;
                    thread::sleep(Duration::from_millis(5 * attempt as u64));
                    continue;
                }
                return Err(VaultError::Io(err.error));
            }
        }
    }
}

/// Atomically writes UTF-8 text to `path`.
pub fn atomic_write_str(path: &Path, content: &str) -> VaultResult<()> {
    atomic_write_bytes(path, content.as_bytes())
}

/// Sanitizes an agent identifier for safe inclusion in inbox filenames.
pub fn sanitize_agent_name(agent: &str) -> String {
    let mut out = String::with_capacity(agent.len().min(MAX_AGENT_NAME_LEN));
    let mut last_dash = false;

    for ch in agent.chars() {
        if out.len() >= MAX_AGENT_NAME_LEN {
            break;
        }
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if ch == '_' {
            if !out.is_empty() {
                out.push('_');
                last_dash = false;
            }
        } else if !out.is_empty() && !last_dash {
            out.push('-');
            last_dash = true;
        }
    }

    let trimmed = out.trim_matches(|c| c == '-' || c == '_');
    if trimmed.is_empty() {
        "agent".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Reads an allowlisted vault file safely, returning `(normalized_rel_path, raw_bytes, sha256_etag)`.
pub fn read_vault_file(
    config: &VaultConfig,
    rel_path: &str,
) -> VaultResult<(String, Vec<u8>, String)> {
    let (norm_rel, abs_path) = config.resolve_safe_path(rel_path)?;
    if !abs_path.exists() {
        return Err(VaultError::NotFound(norm_rel));
    }
    if !abs_path.is_file() {
        return Err(VaultError::InvalidPath(format!(
            "target path is not a regular file: {norm_rel}"
        )));
    }
    let bytes = std::fs::read(&abs_path)?;
    let etag = compute_etag(&bytes);
    Ok((norm_rel, bytes, etag))
}

/// Enforces outbound secret & prompt-injection gates and the three-layer write defense:
/// - Layer 1: Human Zone strictly read-only (`WriteContractViolation`)
/// - Layer 2: Append-only `_vaultrelay/inbox/YYYY-MM-DD_<agent>_<ulid>.md`
/// - Layer 3: Guarded anchor writes with SHA-256 etag verification & byte-for-byte
///   preservation of human text outside `<!-- agent-notes:start -->`..`<!-- agent-notes:end -->`.
///
/// NEVER executes `git commit` or `git push`.
pub fn append_note(
    config: &VaultConfig,
    security: &SecurityEngine,
    request: &AppendRequest,
) -> VaultResult<AppendReceipt> {
    // Outbound security gate: block secrets and prompt-injection payloads before any disk I/O.
    let mut scan_payload =
        String::with_capacity(request.title.len() + request.body.len() + request.agent.len() + 64);
    scan_payload.push_str(&request.agent);
    scan_payload.push('\n');
    scan_payload.push_str(&request.title);
    scan_payload.push('\n');
    scan_payload.push_str(&request.body);
    if let Some(project) = &request.project {
        scan_payload.push('\n');
        scan_payload.push_str(project);
    }
    if !request.tags.is_empty() {
        scan_payload.push('\n');
        scan_payload.push_str(&request.tags.join(" "));
    }
    security.enforce_outbound_write(&scan_payload)?;

    match &request.target_path {
        None => append_to_inbox(config, request),
        Some(target) => append_to_guarded_anchor(config, request, target),
    }
}

fn append_to_inbox(config: &VaultConfig, request: &AppendRequest) -> VaultResult<AppendReceipt> {
    let now = Utc::now();
    let date_str = now.format("%Y-%m-%d").to_string();
    let sanitized_agent = sanitize_agent_name(&request.agent);
    let review_days = config.review_after_days.max(1);
    let review_after = now.date_naive() + ChronoDuration::days(review_days);

    let content = render_inbox_note(request, now, review_after);
    let bytes = content.as_bytes();
    let etag = compute_etag(bytes);

    // Retry with a fresh ULID if persist_noclobber ever observes a filename collision.
    for _ in 0..8 {
        let ulid = Ulid::new();
        let rel_path = format!("{INBOX_DIR}/{date_str}_{sanitized_agent}_{ulid}.md");
        let (norm_rel, abs_path) = config.resolve_safe_path(&rel_path)?;

        let parent = abs_path
            .parent()
            .ok_or_else(|| VaultError::InvalidPath(norm_rel.clone()))?;
        std::fs::create_dir_all(parent)?;

        let mut tmp = NamedTempFile::new_in(parent)?;
        tmp.write_all(bytes)?;
        tmp.as_file().sync_all()?;

        match tmp.persist_noclobber(&abs_path) {
            Ok(_) => {
                return Ok(AppendReceipt {
                    rel_path: norm_rel,
                    etag,
                    kind: request.kind,
                    trust: TrustTier::UnverifiedAgent,
                    created_at: now,
                });
            }
            Err(err) if err.error.kind() == ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(VaultError::Io(err.error)),
        }
    }

    Err(VaultError::Io(std::io::Error::new(
        ErrorKind::AlreadyExists,
        "failed to allocate unique inbox filename after retries",
    )))
}

fn append_to_guarded_anchor(
    config: &VaultConfig,
    request: &AppendRequest,
    target: &str,
) -> VaultResult<AppendReceipt> {
    let (norm_rel, abs_path) = config.resolve_safe_path(target)?;

    // Existing inbox notes are strictly append-only immutable.
    if norm_rel == INBOX_DIR || norm_rel.starts_with(&format!("{INBOX_DIR}/")) {
        return Err(write_contract_violation(
            &norm_rel,
            "existing inbox files are append-only immutable",
        ));
    }

    // Layer 1 vs Layer 3: Human Zone is read-only unless explicitly allowlisted for guarded anchors.
    if !config.is_guarded_anchor_allowed(&norm_rel)? {
        return Err(write_contract_violation(
            &norm_rel,
            "human zone is read-only; target path is not allowlisted in guarded_anchor_globs",
        ));
    }

    // Agents cannot create new files in the Human Zone.
    if !abs_path.exists() {
        return Err(write_contract_violation(
            &norm_rel,
            "guarded anchor target does not exist; agents cannot create files in the human zone",
        ));
    }
    if !abs_path.is_file() {
        return Err(write_contract_violation(
            &norm_rel,
            "guarded anchor target is not a regular file",
        ));
    }

    // Prevent marker injection inside appended payload.
    if request.agent.contains(AGENT_NOTES_START)
        || request.agent.contains(AGENT_NOTES_END)
        || request.body.contains(AGENT_NOTES_START)
        || request.body.contains(AGENT_NOTES_END)
        || request.title.contains(AGENT_NOTES_START)
        || request.title.contains(AGENT_NOTES_END)
    {
        return Err(write_contract_violation(
            &norm_rel,
            "appended content must not contain guarded anchor marker tags",
        ));
    }

    let existing_bytes = std::fs::read(&abs_path)?;
    let actual_etag = compute_etag(&existing_bytes);

    match &request.expected_etag {
        Some(expected) if expected.trim().eq_ignore_ascii_case(&actual_etag) => {}
        Some(expected) => {
            return Err(VaultError::Security(SecurityError::EtagMismatch {
                path: norm_rel,
                expected: expected.clone(),
                actual: actual_etag,
            }));
        }
        None => {
            return Err(VaultError::Security(SecurityError::EtagMismatch {
                path: norm_rel,
                expected: String::new(),
                actual: actual_etag,
            }));
        }
    }

    let start_marker = AGENT_NOTES_START.as_bytes();
    let end_marker = AGENT_NOTES_END.as_bytes();

    let start_positions = find_all_subslice(&existing_bytes, start_marker);
    let end_positions = find_all_subslice(&existing_bytes, end_marker);

    if start_positions.len() != 1 || end_positions.len() != 1 {
        return Err(write_contract_violation(
            &norm_rel,
            "target file must contain exactly one <!-- agent-notes:start --> and one <!-- agent-notes:end --> marker",
        ));
    }

    let start_idx = start_positions[0];
    let start_end = start_idx + start_marker.len();
    let end_idx = end_positions[0];

    if end_idx < start_end {
        return Err(write_contract_violation(
            &norm_rel,
            "guarded anchor markers appear in invalid order",
        ));
    }

    let prefix = &existing_bytes[..start_end];
    let inner = &existing_bytes[start_end..end_idx];
    let suffix = &existing_bytes[end_idx..];

    let newline = if existing_bytes.windows(2).any(|w| w == b"\r\n") {
        "\r\n"
    } else {
        "\n"
    };

    let now = Utc::now();
    let entry_text = render_anchor_entry(request, now, newline);

    let mut new_bytes =
        Vec::with_capacity(existing_bytes.len() + entry_text.len() + newline.len() * 3);
    new_bytes.extend_from_slice(prefix);

    let inner_trimmed_end = trim_trailing_ascii_newlines(inner);
    if inner_trimmed_end.iter().all(|b| b.is_ascii_whitespace()) {
        new_bytes.extend_from_slice(newline.as_bytes());
        new_bytes.extend_from_slice(entry_text.as_bytes());
        new_bytes.extend_from_slice(newline.as_bytes());
    } else {
        new_bytes.extend_from_slice(inner_trimmed_end);
        new_bytes.extend_from_slice(newline.as_bytes());
        new_bytes.extend_from_slice(newline.as_bytes());
        new_bytes.extend_from_slice(entry_text.as_bytes());
        new_bytes.extend_from_slice(newline.as_bytes());
    }

    new_bytes.extend_from_slice(suffix);

    debug_assert_eq!(&new_bytes[..start_end], prefix);
    debug_assert_eq!(&new_bytes[new_bytes.len() - suffix.len()..], suffix);

    atomic_write_bytes(&abs_path, &new_bytes)?;
    let new_etag = compute_etag(&new_bytes);

    Ok(AppendReceipt {
        rel_path: norm_rel,
        etag: new_etag,
        kind: request.kind,
        trust: TrustTier::UnverifiedAgent,
        created_at: now,
    })
}

fn render_inbox_note(
    request: &AppendRequest,
    now: chrono::DateTime<Utc>,
    review_after: chrono::NaiveDate,
) -> String {
    let ts = now.to_rfc3339_opts(SecondsFormat::Secs, true);
    let mut out = String::new();
    out.push_str("---\n");
    out.push_str(&format!("title: {}\n", yaml_scalar(&request.title)));
    out.push_str("status: active\n");
    out.push_str(&format!("kind: {}\n", request.kind.as_str()));
    out.push_str(&format!("agent: {}\n", yaml_scalar(&request.agent)));
    if let Some(project) = &request.project {
        if !project.trim().is_empty() {
            out.push_str(&format!("project: {}\n", yaml_scalar(project)));
        }
    }
    if !request.tags.is_empty() {
        let rendered_tags: Vec<String> = request
            .tags
            .iter()
            .map(|t| t.trim())
            .filter(|t| !t.is_empty())
            .map(yaml_scalar)
            .collect();
        if !rendered_tags.is_empty() {
            out.push_str(&format!("tags: [{}]\n", rendered_tags.join(", ")));
        }
    }
    out.push_str(&format!("trust: {}\n", TrustTier::UnverifiedAgent.as_str()));
    out.push_str(&format!("created_at: {ts}\n"));
    out.push_str(&format!("updated_at: {ts}\n"));
    out.push_str(&format!(
        "review_after: {}\n",
        review_after.format("%Y-%m-%d")
    ));
    out.push_str("---\n\n");
    out.push_str(&format!("# {}\n\n", request.title.trim()));
    out.push_str(request.body.trim_end());
    out.push('\n');
    out
}

fn render_anchor_entry(
    request: &AppendRequest,
    now: chrono::DateTime<Utc>,
    newline: &str,
) -> String {
    let ts = now.to_rfc3339_opts(SecondsFormat::Secs, true);
    let header = format!(
        "### [{}] ({} | {}) {}",
        ts,
        request.agent.trim(),
        request.kind.as_str(),
        request.title.trim()
    );
    let normalized_body = request
        .body
        .replace("\r\n", "\n")
        .trim_end()
        .replace('\n', newline);
    if normalized_body.is_empty() {
        header
    } else {
        format!("{header}{newline}{normalized_body}")
    }
}

fn yaml_scalar(raw: &str) -> String {
    let single_line = raw.replace(['\r', '\n'], " ");
    let trimmed = single_line.trim();
    let needs_quotes = trimmed.is_empty()
        || trimmed.contains(':')
        || trimmed.contains('#')
        || trimmed.contains('"')
        || trimmed.contains('\'')
        || trimmed.contains('[')
        || trimmed.contains(']')
        || trimmed.contains('{')
        || trimmed.contains('}')
        || trimmed.contains(',')
        || trimmed.starts_with(['-', '?', '!', '&', '*', '|', '>', '%', '@', '`']);

    if needs_quotes {
        let escaped = trimmed.replace('\\', "\\\\").replace('"', "\\\"");
        format!("\"{escaped}\"")
    } else {
        trimmed.to_string()
    }
}

fn find_all_subslice(haystack: &[u8], needle: &[u8]) -> Vec<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return Vec::new();
    }
    let mut positions = Vec::new();
    let mut idx = 0usize;
    while idx + needle.len() <= haystack.len() {
        if &haystack[idx..idx + needle.len()] == needle {
            positions.push(idx);
            idx += needle.len();
        } else {
            idx += 1;
        }
    }
    positions
}

fn trim_trailing_ascii_newlines(bytes: &[u8]) -> &[u8] {
    let mut end = bytes.len();
    while end > 0 && (bytes[end - 1] == b'\n' || bytes[end - 1] == b'\r') {
        end -= 1;
    }
    &bytes[..end]
}

fn write_contract_violation(path: &str, reason: impl Into<String>) -> VaultError {
    VaultError::Security(SecurityError::WriteContractViolation {
        path: path.to_string(),
        reason: reason.into(),
    })
}
