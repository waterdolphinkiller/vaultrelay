//! Tier 0 deterministic Curator (0 LLM cost):
//! - Scans `_vaultrelay/inbox/*.md`
//! - Deduplicates identical / near-identical notes
//! - Clusters by `(project, kind, normalized topic/tags)`
//! - Pairs against existing active Human Zone notes (`conflicts_with`)
//! - Writes structured `Proposal` JSON files into `_vaultrelay/proposals/<id>.json`
//! - Never mutates Human Zone automatically; promotion happens ONLY via explicit `approve_proposal`
//!
//! Owned in Phase 2 by `coder-workflow`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use chrono::{Duration, Utc};
use sha2::{Digest, Sha256};

use crate::cli::stats::{record_proposal_approved, record_proposal_discarded};
use crate::config::VaultConfig;
use crate::fs_ops::atomic_write_str;
use crate::index::VaultIndex;
use crate::parser::{parse_markdown_document, render_frontmatter_markdown};
use crate::security::SecurityEngine;
use crate::sync::commit_promoted_files;
use crate::types::{
    Frontmatter, LifecycleStatus, NoteKind, Proposal, ProposalStatus, SecurityError, TrustTier,
    VaultDocument, VaultError, VaultResult, CACHE_DIR, INBOX_DIR, PROPOSALS_DIR,
};

const PROCESSED_INBOX_SUBDIR: &str = "processed_inbox";

/// Stopwords ignored when computing topic similarity for clustering and conflict pairing.
const STOPWORDS: &[&str] = &[
    "a", "an", "and", "are", "as", "at", "be", "by", "for", "from", "in", "is", "it", "of", "on",
    "or", "that", "the", "this", "to", "use", "using", "with", "note", "notes", "update", "new",
    "old", "v1", "v2", "v3",
];

#[derive(Debug, Clone)]
struct InboxEntry {
    doc: VaultDocument,
    norm_title: String,
    content_hash: String,
    topic_tokens: BTreeSet<String>,
    norm_tags: BTreeSet<String>,
}

#[derive(Debug, Clone)]
struct Cluster {
    project: Option<String>,
    kind: NoteKind,
    entries: Vec<InboxEntry>,
    seen_hashes: BTreeSet<String>,
    topic_tokens: BTreeSet<String>,
    norm_tags: BTreeSet<String>,
}

/// Runs the deterministic Tier 0 Curator over `_vaultrelay/inbox/*.md`.
///
/// Never mutates Human Zone files. Writes pending `Proposal` JSON files atomically
/// into `_vaultrelay/proposals/<id>.json`.
pub fn run_tier0_curator(config: &VaultConfig, index: &VaultIndex) -> VaultResult<Vec<Proposal>> {
    let inbox_dir = config.vault_root.join(INBOX_DIR);
    if !inbox_dir.exists() {
        return Ok(Vec::new());
    }

    // Collect inbox markdown files in deterministic sorted order.
    let mut inbox_files: Vec<PathBuf> = std::fs::read_dir(&inbox_dir)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .map(|ext| ext.eq_ignore_ascii_case("md"))
                    .unwrap_or(false)
        })
        .collect();
    inbox_files.sort();

    if inbox_files.is_empty() {
        return Ok(Vec::new());
    }

    // Parse all inbox entries.
    let mut entries = Vec::with_capacity(inbox_files.len());
    for abs_path in inbox_files {
        let file_name = match abs_path.file_name().and_then(|n| n.to_str()) {
            Some(n) => n,
            None => continue,
        };
        let rel_path = format!("{INBOX_DIR}/{file_name}");
        let raw = std::fs::read_to_string(&abs_path)?;
        let meta = std::fs::metadata(&abs_path)?;
        let mtime_secs = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let doc = parse_markdown_document(&rel_path, &raw, mtime_secs, meta.len());

        let norm_title = normalize_text(&doc.title);
        let norm_body = normalize_text(&doc.body);
        let content_hash = hash_normalized(&norm_title, &norm_body);
        let topic_tokens = extract_topic_tokens(&doc.title);
        let norm_tags: BTreeSet<String> = doc
            .tags
            .iter()
            .chain(doc.frontmatter.tags.iter())
            .map(|t| t.trim().trim_start_matches('#').to_ascii_lowercase())
            .filter(|t| !t.is_empty())
            .collect();

        entries.push(InboxEntry {
            doc,
            norm_title,
            content_hash,
            topic_tokens,
            norm_tags,
        });
    }

    // Group by `(normalized_project, kind)` first, then cluster by topic/tag/title similarity.
    let mut grouped: BTreeMap<(String, String), Vec<InboxEntry>> = BTreeMap::new();
    for entry in entries {
        let project_key = entry
            .doc
            .frontmatter
            .project
            .as_deref()
            .map(|p| p.trim().to_ascii_lowercase())
            .unwrap_or_default();
        let kind = entry.doc.frontmatter.kind.unwrap_or(NoteKind::Finding);
        grouped
            .entry((project_key, kind.as_str().to_string()))
            .or_default()
            .push(entry);
    }

    let mut clusters: Vec<Cluster> = Vec::new();
    for ((_project_key, _kind_key), group_entries) in grouped {
        let mut local_clusters: Vec<Cluster> = Vec::new();
        for entry in group_entries {
            let mut matched_idx: Option<usize> = None;
            for (idx, cluster) in local_clusters.iter().enumerate() {
                if should_merge_into_cluster(&entry, cluster) {
                    matched_idx = Some(idx);
                    break;
                }
            }

            if let Some(idx) = matched_idx {
                let cluster = &mut local_clusters[idx];
                cluster.seen_hashes.insert(entry.content_hash.clone());
                cluster
                    .topic_tokens
                    .extend(entry.topic_tokens.iter().cloned());
                cluster.norm_tags.extend(entry.norm_tags.iter().cloned());
                cluster.entries.push(entry);
            } else {
                let kind = entry.doc.frontmatter.kind.unwrap_or(NoteKind::Finding);
                let project = entry.doc.frontmatter.project.clone();
                let mut seen_hashes = BTreeSet::new();
                seen_hashes.insert(entry.content_hash.clone());
                local_clusters.push(Cluster {
                    project,
                    kind,
                    topic_tokens: entry.topic_tokens.clone(),
                    norm_tags: entry.norm_tags.clone(),
                    entries: vec![entry],
                    seen_hashes,
                });
            }
        }
        clusters.extend(local_clusters);
    }

    // Refresh index best-effort so conflict detection sees recent Human Zone files.
    let _ = index.sync_incremental();
    let all_docs = index.load_all_documents().unwrap_or_default();
    let active_human_docs: Vec<VaultDocument> = all_docs
        .into_iter()
        .filter(|doc| {
            !doc.is_inbox
                && doc.frontmatter.status == LifecycleStatus::Active
                && is_human_zone_curatable_path(&doc.rel_path)
        })
        .collect();

    // Load existing pending proposals to avoid creating duplicate pending proposals for the exact same sources.
    let existing_proposals = list_proposals(config).unwrap_or_default();
    let security = SecurityEngine::new();
    let proposals_dir = config.vault_root.join(PROPOSALS_DIR);
    std::fs::create_dir_all(&proposals_dir)?;

    let mut generated = Vec::new();
    let mut reserved_targets: BTreeSet<String> = BTreeSet::new();

    for cluster in clusters {
        let mut source_inbox_files: Vec<String> = cluster
            .entries
            .iter()
            .map(|e| e.doc.rel_path.clone())
            .collect();
        source_inbox_files.sort();
        source_inbox_files.dedup();

        // Reuse existing pending proposal if exact same source set is already pending.
        if let Some(existing) = existing_proposals.iter().find(|p| {
            p.status == ProposalStatus::Pending
                && sorted_vec(&p.source_inbox_files) == source_inbox_files
        }) {
            generated.push(existing.clone());
            continue;
        }

        let representative = select_representative(&cluster.entries);
        let title = representative.doc.title.trim().to_string();
        let summary = build_deduplicated_summary(&cluster.entries);

        // Security invariant: never curate raw secrets into proposals.
        security.enforce_outbound_secrets(&summary)?;
        security.enforce_outbound_secrets(&title)?;

        let conflicts_with = detect_conflicts(&cluster, &title, &active_human_docs);
        let target_path = choose_target_path(
            &config.vault_root,
            cluster.kind,
            &title,
            &conflicts_with,
            &mut reserved_targets,
        );

        let proposal = Proposal {
            id: ulid::Ulid::new().to_string(),
            project: cluster.project.clone(),
            kind: cluster.kind,
            title,
            summary,
            source_inbox_files,
            target_path,
            conflicts_with,
            status: ProposalStatus::Pending,
            created_at: Utc::now(),
        };

        save_proposal(config, &proposal)?;
        generated.push(proposal);
    }

    Ok(generated)
}

/// Lists all Curator proposals from `_vaultrelay/proposals/*.json`, ordered deterministically.
pub fn list_proposals(config: &VaultConfig) -> VaultResult<Vec<Proposal>> {
    let dir = config.vault_root.join(PROPOSALS_DIR);
    if !dir.exists() {
        return Ok(Vec::new());
    }

    let mut proposals = Vec::new();
    for entry in std::fs::read_dir(&dir)? {
        let entry = entry?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let is_json = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("json"))
            .unwrap_or(false);
        if !is_json {
            continue;
        }
        let raw = std::fs::read_to_string(&path)?;
        let proposal: Proposal = serde_json::from_str(&raw).map_err(|e| {
            VaultError::Curator(format!(
                "failed to parse proposal '{}': {e}",
                path.display()
            ))
        })?;
        proposals.push(proposal);
    }

    proposals.sort_by(|a, b| {
        a.created_at
            .cmp(&b.created_at)
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(proposals)
}

/// Loads a single proposal by ID from `_vaultrelay/proposals/<id>.json`.
pub fn load_proposal(config: &VaultConfig, proposal_id: &str) -> VaultResult<Proposal> {
    let path = proposal_file_path(&config.vault_root, proposal_id)?;
    if !path.exists() {
        return Err(VaultError::NotFound(format!(
            "proposal not found: {proposal_id}"
        )));
    }
    let raw = std::fs::read_to_string(&path)?;
    serde_json::from_str(&raw)
        .map_err(|e| VaultError::Curator(format!("invalid proposal JSON '{proposal_id}': {e}")))
}

/// Promotes an approved proposal into the Human Zone atomically.
///
/// - Writes the promoted note with `status: active`, `trust: verified_human`,
///   and `review_after: today + config.review_after_days`.
/// - When `supersede_conflicts == true`, atomically updates each conflicting note's
///   frontmatter to `status: superseded` and `superseded_by: [[<NewTitle>]]`.
/// - Archives consumed inbox source files to `_vaultrelay/.cache/processed_inbox/`.
/// - Records local acceptance metrics in `_vaultrelay/.cache/stats.json`.
/// - When `auto_commit == true` and vault is a Git repo, commits promoted/superseded files.
pub fn approve_proposal(
    config: &VaultConfig,
    proposal_id: &str,
    supersede_conflicts: bool,
    auto_commit: bool,
) -> VaultResult<Proposal> {
    let mut proposal = load_proposal(config, proposal_id)?;
    if proposal.status == ProposalStatus::Applied {
        return Err(VaultError::Curator(format!(
            "proposal '{proposal_id}' has already been applied"
        )));
    }
    if proposal.status == ProposalStatus::Rejected {
        return Err(VaultError::Curator(format!(
            "proposal '{proposal_id}' was already discarded"
        )));
    }

    let (target_rel, target_abs) = config.resolve_safe_path(&proposal.target_path)?;
    if !is_human_zone_curatable_path(&target_rel) {
        return Err(VaultError::Security(
            SecurityError::WriteContractViolation {
                path: target_rel,
                reason:
                    "proposal target_path must reside under Decisions/, Pitfalls/, or Projects/"
                        .to_string(),
            },
        ));
    }

    // Pre-validate all `conflicts_with` paths before mutating any file on disk.
    let mut validated_conflicts: Vec<(String, PathBuf)> = Vec::new();
    if supersede_conflicts {
        for conflict in &proposal.conflicts_with {
            let (conflict_rel, conflict_abs) = config.resolve_safe_path(conflict)?;
            if !is_human_zone_curatable_path(&conflict_rel) {
                return Err(VaultError::Security(SecurityError::WriteContractViolation {
                    path: conflict_rel,
                    reason:
                        "proposal conflicts_with path must reside under Decisions/, Pitfalls/, or Projects/"
                            .to_string(),
                }));
            }
            if conflict_rel != target_rel && conflict_abs.exists() {
                validated_conflicts.push((conflict_rel, conflict_abs));
            }
        }
    }

    // Collect merged tags from source inbox files (best-effort if sources exist).
    let merged_tags = collect_tags_from_sources(config, &proposal.source_inbox_files);
    let now = Utc::now();
    let review_after = now.date_naive() + Duration::days(config.review_after_days.max(1));

    let fm = Frontmatter {
        title: Some(proposal.title.clone()),
        status: LifecycleStatus::Active,
        superseded_by: None,
        review_after: Some(review_after),
        project: proposal.project.clone(),
        kind: Some(proposal.kind),
        tags: merged_tags,
        agent: None,
        created_at: Some(now),
        updated_at: Some(now),
        trust: Some(TrustTier::VerifiedHuman),
    };

    let body = format!(
        "# {}\n\n{}\n",
        proposal.title.trim(),
        proposal.summary.trim()
    );
    let rendered = render_frontmatter_markdown(&fm, &body);

    // Outbound secret gate before writing into Human Zone.
    let security = SecurityEngine::new();
    security.enforce_outbound_secrets(&rendered)?;

    // Atomically write the promoted Human Zone note.
    atomic_write_str(&target_abs, &rendered)?;

    let mut committed_paths = vec![target_rel.clone()];

    // Optionally supersede conflicting active Human Zone notes atomically.
    for (conflict_rel, conflict_abs) in validated_conflicts {
        let raw = std::fs::read_to_string(&conflict_abs)?;
        let meta = std::fs::metadata(&conflict_abs)?;
        let mtime_secs = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let doc = parse_markdown_document(&conflict_rel, &raw, mtime_secs, meta.len());
        let mut updated_fm = doc.frontmatter.clone();
        if updated_fm.title.is_none() {
            updated_fm.title = Some(doc.title.clone());
        }
        updated_fm.status = LifecycleStatus::Superseded;
        updated_fm.superseded_by = Some(format!("[[{}]]", proposal.title.trim()));
        updated_fm.updated_at = Some(now);
        if updated_fm.trust.is_none() {
            updated_fm.trust = Some(doc.trust);
        }
        let updated_md = render_frontmatter_markdown(&updated_fm, &doc.body);
        atomic_write_str(&conflict_abs, &updated_md)?;
        committed_paths.push(conflict_rel);
    }

    // Archive consumed inbox files into `_vaultrelay/.cache/processed_inbox/`.
    archive_inbox_sources(config, &proposal.source_inbox_files)?;

    // Mark proposal applied and persist atomically.
    proposal.status = ProposalStatus::Applied;
    save_proposal(config, &proposal)?;

    // Record local-only acceptance metric.
    let _ = record_proposal_approved(&config.vault_root);

    // Commit promoted & superseded files if requested and repo is Git-backed.
    if auto_commit && config.vault_root.join(".git").exists() {
        let msg = format!("vaultrelay: promote {}", proposal.title.trim());
        commit_promoted_files(&config.vault_root, &committed_paths, &msg)?;
    }

    Ok(proposal)
}

/// Marks a proposal as `ProposalStatus::Rejected` and records a local discard metric.
pub fn discard_proposal(config: &VaultConfig, proposal_id: &str) -> VaultResult<Proposal> {
    let mut proposal = load_proposal(config, proposal_id)?;
    if proposal.status == ProposalStatus::Applied {
        return Err(VaultError::Curator(format!(
            "cannot discard proposal '{proposal_id}': already applied"
        )));
    }
    proposal.status = ProposalStatus::Rejected;
    save_proposal(config, &proposal)?;
    let _ = record_proposal_discarded(&config.vault_root);
    Ok(proposal)
}

/// Returns the filesystem path to `_vaultrelay/proposals/<proposal_id>.json` after safety checks.
pub fn proposal_file_path(vault_root: &Path, proposal_id: &str) -> VaultResult<PathBuf> {
    let trimmed = proposal_id.trim();
    if trimmed.is_empty()
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains("..")
        || trimmed.contains('\0')
    {
        return Err(VaultError::InvalidPath(format!(
            "invalid proposal id: '{proposal_id}'"
        )));
    }
    Ok(vault_root
        .join(PROPOSALS_DIR)
        .join(format!("{trimmed}.json")))
}

fn save_proposal(config: &VaultConfig, proposal: &Proposal) -> VaultResult<()> {
    let path = proposal_file_path(&config.vault_root, &proposal.id)?;
    let json = serde_json::to_string_pretty(proposal)
        .map_err(|e| VaultError::Serialization(format!("serialize proposal: {e}")))?;
    atomic_write_str(&path, &json)
}

fn archive_inbox_sources(config: &VaultConfig, sources: &[String]) -> VaultResult<()> {
    let archive_dir = config
        .vault_root
        .join(CACHE_DIR)
        .join(PROCESSED_INBOX_SUBDIR);
    std::fs::create_dir_all(&archive_dir)?;

    for rel in sources {
        let (norm, src_abs) = match config.resolve_safe_path(rel) {
            Ok(pair) => pair,
            Err(_) => continue,
        };
        if !norm.starts_with(&format!("{INBOX_DIR}/")) {
            continue;
        }
        if !src_abs.exists() {
            continue;
        }
        let file_name = match src_abs.file_name() {
            Some(n) => n,
            None => continue,
        };
        let dst_abs = archive_dir.join(file_name);
        if std::fs::rename(&src_abs, &dst_abs).is_err() {
            // Cross-device or Windows overwrite fallback.
            std::fs::copy(&src_abs, &dst_abs)?;
            std::fs::remove_file(&src_abs)?;
        }
    }
    Ok(())
}

fn collect_tags_from_sources(config: &VaultConfig, sources: &[String]) -> Vec<String> {
    let mut tags = BTreeSet::new();
    for rel in sources {
        let (norm, abs) = match config.resolve_safe_path(rel) {
            Ok(pair) => pair,
            Err(_) => continue,
        };
        if let Ok(raw) = std::fs::read_to_string(&abs) {
            let doc = parse_markdown_document(&norm, &raw, 0, raw.len() as u64);
            for t in doc.tags.iter().chain(doc.frontmatter.tags.iter()) {
                let clean = t.trim().trim_start_matches('#').to_string();
                if !clean.is_empty() {
                    tags.insert(clean);
                }
            }
        }
    }
    tags.into_iter().collect()
}

fn is_human_zone_curatable_path(rel_path: &str) -> bool {
    rel_path.starts_with("Decisions/")
        || rel_path.starts_with("Pitfalls/")
        || rel_path.starts_with("Projects/")
}

fn should_merge_into_cluster(entry: &InboxEntry, cluster: &Cluster) -> bool {
    // Exact duplicate content hash always merges into same cluster.
    if cluster.seen_hashes.contains(&entry.content_hash) {
        return true;
    }

    // Exact normalized title match always merges.
    if cluster
        .entries
        .iter()
        .any(|existing| !existing.norm_title.is_empty() && existing.norm_title == entry.norm_title)
    {
        return true;
    }

    // High title token overlap (Jaccard >= 0.5).
    if jaccard(&entry.topic_tokens, &cluster.topic_tokens) >= 0.5 {
        return true;
    }

    // Shared tags (>= 2) or (1 shared tag + at least 1 shared title token).
    let shared_tags = intersection_count(&entry.norm_tags, &cluster.norm_tags);
    let shared_tokens = intersection_count(&entry.topic_tokens, &cluster.topic_tokens);
    shared_tags >= 2 || (shared_tags >= 1 && shared_tokens >= 1)
}

fn detect_conflicts(
    cluster: &Cluster,
    proposal_title: &str,
    active_human_docs: &[VaultDocument],
) -> Vec<String> {
    let cluster_project = cluster
        .project
        .as_deref()
        .map(|p| p.trim().to_ascii_lowercase());
    let proposal_norm_title = normalize_text(proposal_title);
    let expected_folder = folder_for_kind(cluster.kind);

    let mut conflicts = BTreeSet::new();
    for doc in active_human_docs {
        // If both specify a project, require project match.
        if let (Some(cp), Some(dp)) = (
            cluster_project.as_deref(),
            doc.frontmatter
                .project
                .as_deref()
                .map(|p| p.trim().to_ascii_lowercase()),
        ) {
            if !cp.is_empty() && !dp.is_empty() && cp != dp {
                continue;
            }
        }

        let doc_norm_title = normalize_text(&doc.title);
        let doc_tokens = extract_topic_tokens(&doc.title);
        let doc_tags: BTreeSet<String> = doc
            .tags
            .iter()
            .chain(doc.frontmatter.tags.iter())
            .map(|t| t.trim().trim_start_matches('#').to_ascii_lowercase())
            .filter(|t| !t.is_empty())
            .collect();

        let title_exact = !proposal_norm_title.is_empty() && proposal_norm_title == doc_norm_title;
        let title_jaccard = jaccard(&cluster.topic_tokens, &doc_tokens);
        let shared_tokens = intersection_count(&cluster.topic_tokens, &doc_tokens);
        let shared_tags = intersection_count(&cluster.norm_tags, &doc_tags);
        let same_folder = doc.rel_path.starts_with(expected_folder);

        let is_conflict = title_exact
            || title_jaccard >= 0.4
            || (shared_tokens >= 1 && shared_tags >= 1)
            || (same_folder && shared_tags >= 2)
            || (same_folder && shared_tags >= 1 && shared_tokens >= 1);

        if is_conflict {
            conflicts.insert(doc.rel_path.clone());
        }
    }

    conflicts.into_iter().collect()
}

fn select_representative(entries: &[InboxEntry]) -> &InboxEntry {
    // Prefer the most recently updated/modified entry with a non-empty title.
    entries
        .iter()
        .max_by_key(|e| (e.doc.mtime_secs, e.doc.body.len()))
        .expect("cluster always has at least one entry")
}

fn build_deduplicated_summary(entries: &[InboxEntry]) -> String {
    let mut seen_bodies: BTreeSet<String> = BTreeSet::new();
    let mut sections: Vec<String> = Vec::new();

    for entry in entries {
        let norm_body = normalize_text(&entry.doc.body);
        if norm_body.is_empty() || !seen_bodies.insert(norm_body) {
            continue;
        }
        let body_trimmed = entry.doc.body.trim();
        if entries.len() == 1 || seen_bodies.len() == 1 {
            sections.push(body_trimmed.to_string());
        } else {
            let agent = entry.doc.frontmatter.agent.as_deref().unwrap_or("agent");
            sections.push(format!(
                "### From {} ({})\n\n{}",
                entry.doc.title, agent, body_trimmed
            ));
        }
    }

    if sections.is_empty() {
        entries
            .first()
            .map(|e| e.doc.title.clone())
            .unwrap_or_default()
    } else {
        sections.join("\n\n---\n\n")
    }
}

fn folder_for_kind(kind: NoteKind) -> &'static str {
    match kind {
        NoteKind::Decision => "Decisions/",
        NoteKind::Pitfall => "Pitfalls/",
        NoteKind::Finding | NoteKind::Handoff => "Projects/",
    }
}

fn choose_target_path(
    vault_root: &Path,
    kind: NoteKind,
    title: &str,
    conflicts_with: &[String],
    reserved_targets: &mut BTreeSet<String>,
) -> String {
    let folder = folder_for_kind(kind);
    let slug = slugify(title);
    let base_candidate = format!("{folder}{slug}.md");

    let collides = |cand: &str| {
        reserved_targets.contains(cand)
            || conflicts_with.iter().any(|c| c == cand)
            || vault_root.join(cand).exists()
    };

    if !collides(&base_candidate) {
        reserved_targets.insert(base_candidate.clone());
        return base_candidate;
    }

    let date_tag = Utc::now().format("%Y%m%d");
    let dated_candidate = format!("{folder}{slug}-{date_tag}.md");
    if !collides(&dated_candidate) {
        reserved_targets.insert(dated_candidate.clone());
        return dated_candidate;
    }

    for n in 2..=999 {
        let numbered = format!("{folder}{slug}-{date_tag}-{n}.md");
        if !collides(&numbered) {
            reserved_targets.insert(numbered.clone());
            return numbered;
        }
    }

    let fallback = format!("{folder}{slug}-{}.md", ulid::Ulid::new());
    reserved_targets.insert(fallback.clone());
    fallback
}

fn slugify(input: &str) -> String {
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in input.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if is_cjk(ch) {
            slug.push(ch);
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
    }
    let trimmed = slug.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "untitled-note".to_string()
    } else if trimmed.chars().count() > 64 {
        trimmed
            .chars()
            .take(64)
            .collect::<String>()
            .trim_matches('-')
            .to_string()
    } else {
        trimmed
    }
}

fn normalize_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut prev_space = true;
    for ch in input.chars() {
        if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
            prev_space = false;
        } else if !prev_space {
            out.push(' ');
            prev_space = true;
        }
    }
    out.trim().to_string()
}

fn hash_normalized(norm_title: &str, norm_body: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(norm_title.as_bytes());
    hasher.update(b"\n---\n");
    hasher.update(norm_body.as_bytes());
    hex::encode(hasher.finalize())
}

fn extract_topic_tokens(title: &str) -> BTreeSet<String> {
    let mut tokens = BTreeSet::new();
    let mut ascii_buf = String::new();
    let mut cjk_buf = String::new();

    for ch in title.chars() {
        if ch.is_ascii_alphanumeric() {
            flush_cjk_tokens(&mut cjk_buf, &mut tokens);
            ascii_buf.push(ch.to_ascii_lowercase());
        } else if is_cjk(ch) {
            flush_ascii_token(&mut ascii_buf, &mut tokens);
            cjk_buf.push(ch);
        } else {
            flush_ascii_token(&mut ascii_buf, &mut tokens);
            flush_cjk_tokens(&mut cjk_buf, &mut tokens);
        }
    }
    flush_ascii_token(&mut ascii_buf, &mut tokens);
    flush_cjk_tokens(&mut cjk_buf, &mut tokens);
    tokens
}

fn flush_ascii_token(buf: &mut String, tokens: &mut BTreeSet<String>) {
    if !buf.is_empty() {
        if buf.len() >= 2 && !STOPWORDS.contains(&buf.as_str()) {
            tokens.insert(buf.clone());
        }
        buf.clear();
    }
}

fn flush_cjk_tokens(buf: &mut String, tokens: &mut BTreeSet<String>) {
    if !buf.is_empty() {
        let chars: Vec<char> = buf.chars().collect();
        if chars.len() <= 2 {
            tokens.insert(buf.clone());
        } else {
            // Emit overlapping bigrams so CJK phrases like "缓存策略" & "缓存架构" match on "缓存".
            for win in chars.windows(2) {
                let bg: String = win.iter().collect();
                tokens.insert(bg);
            }
        }
        buf.clear();
    }
}

fn is_cjk(ch: char) -> bool {
    matches!(
        ch as u32,
        0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0x3040..=0x30FF | 0xAC00..=0xD7AF
    )
}

fn intersection_count(a: &BTreeSet<String>, b: &BTreeSet<String>) -> usize {
    a.intersection(b).count()
}

fn jaccard(a: &BTreeSet<String>, b: &BTreeSet<String>) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let inter = a.intersection(b).count() as f64;
    let union = a.union(b).count() as f64;
    if union == 0.0 {
        0.0
    } else {
        inter / union
    }
}

fn sorted_vec(items: &[String]) -> Vec<String> {
    let mut v = items.to_vec();
    v.sort();
    v
}
