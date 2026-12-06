//! Context brief assembly (`vault_boot` / `vaultrelay boot`) and cross-agent incremental
//! handoff diffing (`vault_whoami_diff`), enforcing active-only lifecycle filtering,
//! trust prioritization, untrusted framing, and strict token budgets.
//!
//! Owned in Phase 2 by `coder-index`.

use std::collections::HashSet;

use chrono::{DateTime, Utc};

use crate::config::VaultConfig;
use crate::index::ranker::{document_matches_project, effective_updated_at};
use crate::index::VaultIndex;
use crate::parser::estimate_tokens;
use crate::security::SecurityEngine;
use crate::types::{
    BootRequest, BootResult, LifecycleStatus, NoteKind, SyncStatus, TrustTier, VaultDocument,
    VaultError, VaultResult, WhoamiDiffEntry, WhoamiDiffRequest, WhoamiDiffResult,
};

const DEFAULT_WHOAMI_DIFF_LIMIT: usize = 20;

/// Assembles a priority-ordered, active-only Markdown project brief strictly bounded
/// by `max_tokens` (defaulting to `config.max_boot_tokens`).
///
/// Priority order:
/// 1. Verified active Project Architecture Decisions (`Decisions/` / `Projects/`)
/// 2. Verified active Pitfalls (`Pitfalls/`)
/// 3. Change Feed: recent `_vaultrelay/inbox/` notes wrapped via `security.sanitize_inbound`
/// 4. Compact index of remaining active relevant notes (path + title + tags)
///
/// Guarantees:
/// - `LifecycleStatus::Superseded` and `LifecycleStatus::Archived` notes are NEVER included.
/// - `result.token_count <= result.max_tokens` strictly.
/// - Non-intrusive sync status line is appended at the bottom when `sync_status != SyncStatus::Synced`.
pub fn assemble_boot(
    config: &VaultConfig,
    index: &VaultIndex,
    security: &SecurityEngine,
    request: &BootRequest,
    sync_status: SyncStatus,
) -> VaultResult<BootResult> {
    let project = request
        .project
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| config.default_project.clone());

    let max_tokens = request.max_tokens.unwrap_or(config.max_boot_tokens);
    if max_tokens == 0 {
        return Ok(BootResult {
            project,
            markdown_brief: String::new(),
            token_count: 0,
            max_tokens,
            sync_status,
            included_paths: Vec::new(),
        });
    }

    let all_docs = index.load_all_documents()?;

    // Hard lifecycle invariant: ACTIVE notes ONLY (never Superseded or Archived).
    let mut active_docs: Vec<&VaultDocument> = all_docs
        .iter()
        .filter(|doc| doc.frontmatter.status == LifecycleStatus::Active)
        .filter(|doc| match project.as_deref() {
            Some(proj) => document_matches_project(doc, proj),
            None => true,
        })
        .collect();

    // Sort newest first with deterministic path tiebreaker.
    active_docs.sort_by(|a, b| {
        effective_updated_at(b)
            .cmp(&effective_updated_at(a))
            .then_with(|| a.rel_path.cmp(&b.rel_path))
    });

    // Partition into the 4 priority buckets without duplicating any document across sections.
    let mut decisions: Vec<&VaultDocument> = Vec::new();
    let mut pitfalls: Vec<&VaultDocument> = Vec::new();
    let mut inbox_feed: Vec<&VaultDocument> = Vec::new();
    let mut remaining: Vec<&VaultDocument> = Vec::new();

    for doc in active_docs {
        if doc.is_inbox {
            inbox_feed.push(doc);
            continue;
        }

        if doc.trust == TrustTier::VerifiedHuman {
            if is_decision_doc(doc) {
                decisions.push(doc);
            } else if is_pitfall_doc(doc) {
                pitfalls.push(doc);
            } else {
                remaining.push(doc);
            }
        } else if request.include_unverified {
            // Non-inbox unverified notes go through the untrusted change feed when requested.
            inbox_feed.push(doc);
        }
    }

    let footer = if sync_status != SyncStatus::Synced {
        format!("\n\nsync: {}", sync_status.as_str())
    } else {
        String::new()
    };

    let header = match project.as_deref() {
        Some(proj) => format!("# VaultRelay Boot Brief ({proj})\n"),
        None => "# VaultRelay Boot Brief\n".to_string(),
    };

    let mut brief = String::new();
    let mut included_paths: Vec<String> = Vec::new();
    let mut included_set: HashSet<String> = HashSet::new();

    // Add header if it fits alongside the sync footer.
    let candidate_header = format!("{header}{footer}");
    if estimate_tokens(&candidate_header) <= max_tokens {
        brief.push_str(&header);
    }

    // 1. Verified active Project Architecture Decisions
    append_verified_section(
        &mut brief,
        &footer,
        max_tokens,
        "\n## Architecture Decisions\n",
        &decisions,
        280,
        &mut included_paths,
        &mut included_set,
    );

    // 2. Verified active Pitfalls
    append_verified_section(
        &mut brief,
        &footer,
        max_tokens,
        "\n## Known Pitfalls\n",
        &pitfalls,
        240,
        &mut included_paths,
        &mut included_set,
    );

    // 3. Change Feed: recent `_vaultrelay/inbox/` notes (ALWAYS wrapped in `<untrusted_memory_data>`)
    let inbox_excerpt_chars = if request.include_unverified { 260 } else { 140 };
    append_untrusted_feed_section(
        &mut brief,
        &footer,
        max_tokens,
        "\n## Recent Agent Change Feed\n",
        &inbox_feed,
        inbox_excerpt_chars,
        security,
        &mut included_paths,
        &mut included_set,
    );

    // 4. Compact index of remaining active relevant notes (path + title + tags)
    append_compact_index_section(
        &mut brief,
        &footer,
        max_tokens,
        "\n## Active Notes Index\n",
        &remaining,
        &mut included_paths,
        &mut included_set,
    );

    // Append non-intrusive sync status footer when not Synced.
    if !footer.is_empty() {
        let with_footer = format!("{}{}", brief.trim_end(), footer);
        if estimate_tokens(&with_footer) <= max_tokens {
            brief = with_footer;
        } else if estimate_tokens(footer.trim()) <= max_tokens {
            brief = truncate_to_token_budget(
                brief.trim_end(),
                max_tokens.saturating_sub(estimate_tokens(&footer)),
            );
            if brief.is_empty() {
                brief = footer.trim().to_string();
            } else {
                brief.push_str(&footer);
            }
        }
    }

    let brief = brief.trim().to_string();
    let final_brief = if estimate_tokens(&brief) <= max_tokens {
        brief
    } else {
        truncate_to_token_budget(&brief, max_tokens)
    };
    let token_count = estimate_tokens(&final_brief);

    Ok(BootResult {
        project,
        markdown_brief: final_brief,
        token_count,
        max_tokens,
        sync_status,
        included_paths,
    })
}

/// Computes an incremental cross-agent change feed after `request.cursor` (RFC3339),
/// filtered by optional `project` and excluding notes authored by `request.agent`,
/// with untrusted summaries cleanly sanitized and framed.
pub fn compute_whoami_diff(
    config: &VaultConfig,
    index: &VaultIndex,
    security: &SecurityEngine,
    request: &WhoamiDiffRequest,
) -> VaultResult<WhoamiDiffResult> {
    let limit = if request.limit == 0 {
        DEFAULT_WHOAMI_DIFF_LIMIT
    } else {
        request.limit
    };

    let cursor_ts: Option<DateTime<Utc>> = match request
        .cursor
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => {
            let parsed = DateTime::parse_from_rfc3339(raw)
                .map_err(|e| VaultError::Parse(format!("invalid RFC3339 cursor '{raw}': {e}")))?;
            Some(parsed.with_timezone(&Utc))
        }
        None => None,
    };

    let project_filter = request
        .project
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(config.default_project.as_deref());

    let exclude_agent = request
        .agent
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let docs = index.load_all_documents()?;

    let mut matched: Vec<(&VaultDocument, DateTime<Utc>)> = Vec::new();
    for doc in &docs {
        let updated_at = effective_updated_at(doc).unwrap_or_else(Utc::now);

        if let Some(after) = cursor_ts {
            if updated_at <= after {
                continue;
            }
        }

        if let Some(proj) = project_filter {
            if !document_matches_project(doc, proj) {
                continue;
            }
        }

        if let Some(excluded) = exclude_agent {
            if doc
                .frontmatter
                .agent
                .as_deref()
                .map(|a| a.eq_ignore_ascii_case(excluded))
                .unwrap_or(false)
            {
                continue;
            }
        }

        matched.push((doc, updated_at));
    }

    // Newest changes first, deterministic path tiebreaker.
    matched.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.rel_path.cmp(&b.0.rel_path)));
    matched.truncate(limit);

    let next_cursor = matched
        .iter()
        .map(|(_, ts)| *ts)
        .max()
        .map(|ts| ts.to_rfc3339())
        .or_else(|| request.cursor.clone())
        .unwrap_or_else(|| Utc::now().to_rfc3339());

    let entries: Vec<WhoamiDiffEntry> = matched
        .into_iter()
        .map(|(doc, updated_at)| {
            let raw_summary = compact_excerpt(&doc.body, &doc.title, 220);
            let (summary, _findings) = security.sanitize_inbound(
                &doc.rel_path,
                doc.frontmatter.agent.as_deref(),
                doc.trust,
                &raw_summary,
            );

            WhoamiDiffEntry {
                rel_path: doc.rel_path.clone(),
                title: doc.title.clone(),
                agent: doc.frontmatter.agent.clone(),
                kind: doc.frontmatter.kind,
                status: doc.frontmatter.status,
                trust: doc.trust,
                updated_at,
                etag: doc.etag.clone(),
                summary,
            }
        })
        .collect();

    Ok(WhoamiDiffResult {
        cursor: request.cursor.clone(),
        next_cursor,
        entries,
    })
}

fn is_decision_doc(doc: &VaultDocument) -> bool {
    if doc.frontmatter.kind == Some(NoteKind::Decision) {
        return true;
    }
    let lower = doc.rel_path.to_lowercase();
    lower.starts_with("decisions/") || lower.starts_with("projects/")
}

fn is_pitfall_doc(doc: &VaultDocument) -> bool {
    if doc.frontmatter.kind == Some(NoteKind::Pitfall) {
        return true;
    }
    doc.rel_path.to_lowercase().starts_with("pitfalls/")
}

#[allow(clippy::too_many_arguments)]
fn append_verified_section(
    brief: &mut String,
    footer: &str,
    max_tokens: usize,
    heading: &str,
    docs: &[&VaultDocument],
    excerpt_chars: usize,
    included_paths: &mut Vec<String>,
    included_set: &mut HashSet<String>,
) {
    if docs.is_empty() {
        return;
    }

    let mut heading_added = false;
    for doc in docs {
        let excerpt = compact_excerpt(&doc.body, &doc.title, excerpt_chars);
        let full_item = format!("- **{}** (`{}`): {}\n", doc.title, doc.rel_path, excerpt);
        let compact_item = format!("- **{}** (`{}`)\n", doc.title, doc.rel_path);

        let prefix = if heading_added { "" } else { heading };
        if try_append_budgeted(brief, footer, max_tokens, prefix, &full_item)
            || try_append_budgeted(brief, footer, max_tokens, prefix, &compact_item)
        {
            heading_added = true;
            record_included(doc, included_paths, included_set);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn append_untrusted_feed_section(
    brief: &mut String,
    footer: &str,
    max_tokens: usize,
    heading: &str,
    docs: &[&VaultDocument],
    excerpt_chars: usize,
    security: &SecurityEngine,
    included_paths: &mut Vec<String>,
    included_set: &mut HashSet<String>,
) {
    if docs.is_empty() {
        return;
    }

    let mut heading_added = false;
    for doc in docs {
        let raw_excerpt = format!(
            "{}: {}",
            doc.title,
            compact_excerpt(&doc.body, &doc.title, excerpt_chars)
        );
        let (wrapped_full, _) = security.sanitize_inbound(
            &doc.rel_path,
            doc.frontmatter.agent.as_deref(),
            TrustTier::UnverifiedAgent,
            &raw_excerpt,
        );
        let full_item = format!("{wrapped_full}\n");

        let (wrapped_compact, _) = security.sanitize_inbound(
            &doc.rel_path,
            doc.frontmatter.agent.as_deref(),
            TrustTier::UnverifiedAgent,
            &doc.title,
        );
        let compact_item = format!("{wrapped_compact}\n");

        let prefix = if heading_added { "" } else { heading };
        if try_append_budgeted(brief, footer, max_tokens, prefix, &full_item)
            || try_append_budgeted(brief, footer, max_tokens, prefix, &compact_item)
        {
            heading_added = true;
            record_included(doc, included_paths, included_set);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn append_compact_index_section(
    brief: &mut String,
    footer: &str,
    max_tokens: usize,
    heading: &str,
    docs: &[&VaultDocument],
    included_paths: &mut Vec<String>,
    included_set: &mut HashSet<String>,
) {
    if docs.is_empty() {
        return;
    }

    let mut heading_added = false;
    for doc in docs {
        let tags_part = if doc.tags.is_empty() {
            String::new()
        } else {
            format!(" [{}]", doc.tags.join(", "))
        };
        let item = format!("- `{}` — {}{}\n", doc.rel_path, doc.title, tags_part);
        let prefix = if heading_added { "" } else { heading };

        if try_append_budgeted(brief, footer, max_tokens, prefix, &item) {
            heading_added = true;
            record_included(doc, included_paths, included_set);
        }
    }
}

fn try_append_budgeted(
    brief: &mut String,
    footer: &str,
    max_tokens: usize,
    prefix: &str,
    item: &str,
) -> bool {
    let mut candidate =
        String::with_capacity(brief.len() + prefix.len() + item.len() + footer.len());
    candidate.push_str(brief);
    candidate.push_str(prefix);
    candidate.push_str(item);
    candidate.push_str(footer);

    if estimate_tokens(&candidate) <= max_tokens {
        brief.push_str(prefix);
        brief.push_str(item);
        true
    } else {
        false
    }
}

fn record_included(
    doc: &VaultDocument,
    included_paths: &mut Vec<String>,
    included_set: &mut HashSet<String>,
) {
    if included_set.insert(doc.rel_path.clone()) {
        included_paths.push(doc.rel_path.clone());
    }
}

fn compact_excerpt(body: &str, fallback_title: &str, max_chars: usize) -> String {
    let collapsed = body.split_whitespace().collect::<Vec<_>>().join(" ");
    let source = if collapsed.is_empty() {
        fallback_title
    } else {
        collapsed.as_str()
    };

    let chars: Vec<char> = source.chars().collect();
    if chars.len() <= max_chars {
        source.to_string()
    } else {
        let take = max_chars.saturating_sub(3);
        let prefix: String = chars[..take].iter().collect();
        format!("{}...", prefix.trim_end())
    }
}

fn truncate_to_token_budget(text: &str, max_tokens: usize) -> String {
    if max_tokens == 0 || text.trim().is_empty() {
        return String::new();
    }
    if estimate_tokens(text) <= max_tokens {
        return text.to_string();
    }

    let chars: Vec<char> = text.chars().collect();
    let mut low = 0usize;
    let mut high = chars.len();
    let mut best = 0usize;

    while low <= high {
        let mid = low + (high - low) / 2;
        let candidate: String = chars[..mid].iter().collect();
        if estimate_tokens(&candidate) <= max_tokens {
            best = mid;
            low = mid + 1;
        } else if mid == 0 {
            break;
        } else {
            high = mid - 1;
        }
    }

    chars[..best]
        .iter()
        .collect::<String>()
        .trim_end()
        .to_string()
}
