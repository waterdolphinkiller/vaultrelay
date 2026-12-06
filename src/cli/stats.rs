//! Strictly local-only VaultRelay statistics (zero network calls, zero telemetry).
//!
//! Persists local event counters in `_vaultrelay/.cache/stats.json` and computes
//! live vault note / proposal counts on demand.
//!
//! Owned in Phase 2 by `coder-workflow`.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::config::VaultConfig;
use crate::curator::list_proposals;
use crate::fs_ops::atomic_write_str;
use crate::parser::parse_markdown_document;
use crate::types::{LifecycleStatus, ProposalStatus, VaultError, VaultResult, CACHE_DIR};

const STATS_FILENAME: &str = "stats.json";

/// Local-only event counters persisted in `_vaultrelay/.cache/stats.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct LocalMetrics {
    pub proposals_approved: u64,
    pub proposals_discarded: u64,
    pub boot_count: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_boot_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_review_at: Option<DateTime<Utc>>,
}

/// Complete local-only statistics snapshot returned by `vaultrelay stats`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VaultStatsReport {
    pub active_notes: usize,
    pub superseded_notes: usize,
    pub archived_notes: usize,
    pub inbox_notes: usize,
    pub pending_proposals: usize,
    pub proposals_approved: u64,
    pub proposals_discarded: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposal_acceptance_rate: Option<f64>,
    pub boot_count: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_boot_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_review_at: Option<DateTime<Utc>>,
    pub telemetry: String,
}

/// Path to `_vaultrelay/.cache/stats.json`.
pub fn stats_file_path(vault_root: &Path) -> PathBuf {
    vault_root.join(CACHE_DIR).join(STATS_FILENAME)
}

/// Loads local metrics from `_vaultrelay/.cache/stats.json`, defaulting gracefully if absent/corrupt.
pub fn load_local_metrics(vault_root: &Path) -> LocalMetrics {
    let path = stats_file_path(vault_root);
    std::fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str::<LocalMetrics>(&raw).ok())
        .unwrap_or_default()
}

/// Saves local metrics atomically into `_vaultrelay/.cache/stats.json`.
pub fn save_local_metrics(vault_root: &Path, metrics: &LocalMetrics) -> VaultResult<()> {
    let path = stats_file_path(vault_root);
    let json = serde_json::to_string_pretty(metrics)
        .map_err(|e| VaultError::Serialization(format!("serialize local stats: {e}")))?;
    atomic_write_str(&path, &json)
}

/// Increments the local proposal acceptance counter.
pub fn record_proposal_approved(vault_root: &Path) -> VaultResult<LocalMetrics> {
    let mut metrics = load_local_metrics(vault_root);
    metrics.proposals_approved = metrics.proposals_approved.saturating_add(1);
    metrics.last_review_at = Some(Utc::now());
    save_local_metrics(vault_root, &metrics)?;
    Ok(metrics)
}

/// Increments the local proposal discard counter.
pub fn record_proposal_discarded(vault_root: &Path) -> VaultResult<LocalMetrics> {
    let mut metrics = load_local_metrics(vault_root);
    metrics.proposals_discarded = metrics.proposals_discarded.saturating_add(1);
    metrics.last_review_at = Some(Utc::now());
    save_local_metrics(vault_root, &metrics)?;
    Ok(metrics)
}

/// Increments the local boot invocation counter.
pub fn record_boot_event(vault_root: &Path) -> VaultResult<LocalMetrics> {
    let mut metrics = load_local_metrics(vault_root);
    metrics.boot_count = metrics.boot_count.saturating_add(1);
    metrics.last_boot_at = Some(Utc::now());
    save_local_metrics(vault_root, &metrics)?;
    Ok(metrics)
}

/// Computes the complete local-only statistics report for a vault.
pub fn compute_stats(config: &VaultConfig) -> VaultResult<VaultStatsReport> {
    let files = config.list_allowlisted_markdown_files()?;
    let mut active_notes = 0usize;
    let mut superseded_notes = 0usize;
    let mut archived_notes = 0usize;
    let mut inbox_notes = 0usize;

    for (rel_path, abs_path) in files {
        let raw = match std::fs::read_to_string(&abs_path) {
            Ok(content) => content,
            Err(_) => continue,
        };
        let doc = parse_markdown_document(&rel_path, &raw, 0, raw.len() as u64);
        if doc.is_inbox {
            inbox_notes += 1;
        }
        match doc.frontmatter.status {
            LifecycleStatus::Active => active_notes += 1,
            LifecycleStatus::Superseded => superseded_notes += 1,
            LifecycleStatus::Archived => archived_notes += 1,
        }
    }

    let pending_proposals = list_proposals(config)
        .unwrap_or_default()
        .into_iter()
        .filter(|p| p.status == ProposalStatus::Pending)
        .count();

    let metrics = load_local_metrics(&config.vault_root);
    let total_reviewed = metrics.proposals_approved + metrics.proposals_discarded;
    let proposal_acceptance_rate = if total_reviewed == 0 {
        None
    } else {
        Some(metrics.proposals_approved as f64 / total_reviewed as f64)
    };

    Ok(VaultStatsReport {
        active_notes,
        superseded_notes,
        archived_notes,
        inbox_notes,
        pending_proposals,
        proposals_approved: metrics.proposals_approved,
        proposals_discarded: metrics.proposals_discarded,
        proposal_acceptance_rate,
        boot_count: metrics.boot_count,
        last_boot_at: metrics.last_boot_at,
        last_review_at: metrics.last_review_at,
        telemetry: "local_only".to_string(),
    })
}

/// Formats `VaultStatsReport` as concise human-readable text.
pub fn format_stats_human(report: &VaultStatsReport) -> String {
    let rate_str = match report.proposal_acceptance_rate {
        Some(rate) => format!(
            "{:.1}% ({}/{})",
            rate * 100.0,
            report.proposals_approved,
            report.proposals_approved + report.proposals_discarded
        ),
        None => "n/a (0 reviewed)".to_string(),
    };

    let mut out = String::new();
    out.push_str("VaultRelay Local Stats (telemetry: local_only)\n");
    out.push_str(&format!(
        "  Notes: active={}, superseded={}, archived={}, inbox={}\n",
        report.active_notes, report.superseded_notes, report.archived_notes, report.inbox_notes
    ));
    out.push_str(&format!(
        "  Proposals: pending={}, approved={}, discarded={}, acceptance_rate={}\n",
        report.pending_proposals, report.proposals_approved, report.proposals_discarded, rate_str
    ));
    out.push_str(&format!("  Boot count: {}\n", report.boot_count));
    if let Some(ts) = report.last_boot_at {
        out.push_str(&format!("  Last boot: {}\n", ts.to_rfc3339()));
    }
    if let Some(ts) = report.last_review_at {
        out.push_str(&format!("  Last review: {}\n", ts.to_rfc3339()));
    }
    out
}

/// Executes `vaultrelay stats [--json]`.
pub fn run_stats(config: &VaultConfig, json: bool) -> VaultResult<()> {
    let report = compute_stats(config)?;
    if json {
        let serialized = serde_json::to_string_pretty(&report)
            .map_err(|e| VaultError::Serialization(format!("serialize stats report: {e}")))?;
        println!("{serialized}");
    } else {
        print!("{}", format_stats_human(&report));
    }
    Ok(())
}
