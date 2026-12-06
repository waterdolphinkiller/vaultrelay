//! Reciprocal Rank Fusion (RRF), bilingual query decomposition, 1-hop wikilink graph
//! expansion, trust/recency/lifecycle scoring, and linear fallback ranking.
//!
//! Owned in Phase 2 by `coder-index`.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, TimeZone, Utc};

use crate::parser::{is_cjk_char, normalize_link_target};
use crate::types::{LifecycleStatus, SearchRequest, SearchResult, TrustTier, VaultDocument};

/// Standard RRF dampening constant.
const RRF_K: f64 = 60.0;

/// Decomposed bilingual search query separating English/Latin tokens, 3+ char CJK trigram
/// terms, and 1-2 char CJK terms that require parameterized SQLite `LIKE` search.
#[derive(Debug, Clone, Default)]
pub struct QueryTokens {
    pub raw_trimmed: String,
    pub en_terms: Vec<String>,
    pub cjk_trigram_terms: Vec<String>,
    pub cjk_like_terms: Vec<String>,
    pub all_terms: Vec<String>,
}

impl QueryTokens {
    /// Decomposes an arbitrary user query string into sanitized, FTS5-safe term buckets.
    pub fn parse(raw: &str) -> Self {
        let raw_trimmed = raw.trim().to_string();
        if raw_trimmed.is_empty() {
            return Self::default();
        }

        let mut en_terms = Vec::new();
        let mut cjk_trigram_terms = Vec::new();
        let mut cjk_like_terms = Vec::new();
        let mut seen_en = HashSet::new();
        let mut seen_cjk_tri = HashSet::new();
        let mut seen_cjk_like = HashSet::new();

        let chars: Vec<char> = raw_trimmed.chars().collect();
        let len = chars.len();
        let mut i = 0;

        while i < len {
            let ch = chars[i];
            if is_cjk_char(ch) {
                let start = i;
                while i < len && is_cjk_char(chars[i]) {
                    i += 1;
                }
                let run: String = chars[start..i].iter().collect();
                let char_count = i - start;
                if char_count >= 3 {
                    if seen_cjk_tri.insert(run.clone()) {
                        cjk_trigram_terms.push(run);
                    }
                } else if seen_cjk_like.insert(run.clone()) {
                    cjk_like_terms.push(run);
                }
            } else if ch.is_alphanumeric() {
                let start = i;
                while i < len && chars[i].is_alphanumeric() && !is_cjk_char(chars[i]) {
                    i += 1;
                }
                let run: String = chars[start..i].iter().collect();
                let lower = run.to_lowercase();
                if seen_en.insert(lower.clone()) {
                    en_terms.push(lower);
                }
            } else {
                i += 1;
            }
        }

        let mut all_terms = Vec::new();
        let mut seen_all = HashSet::new();
        for term in en_terms
            .iter()
            .chain(cjk_trigram_terms.iter())
            .chain(cjk_like_terms.iter())
        {
            if seen_all.insert(term.clone()) {
                all_terms.push(term.clone());
            }
        }

        Self {
            raw_trimmed,
            en_terms,
            cjk_trigram_terms,
            cjk_like_terms,
            all_terms,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.raw_trimmed.is_empty()
    }

    /// Formats sanitized FTS5 `MATCH` expression for `fts_en` (`porter unicode61`).
    /// Every term is quoted so punctuation or FTS operators never trigger syntax errors.
    pub fn fts_en_match_expr(&self) -> Option<String> {
        if self.en_terms.is_empty() {
            return None;
        }
        let quoted: Vec<String> = self
            .en_terms
            .iter()
            .map(|t| format!("\"{}\"", t.replace('"', "\"\"")))
            .collect();
        Some(quoted.join(" OR "))
    }

    /// Formats sanitized FTS5 `MATCH` expression for `fts_cjk` (`trigram`).
    pub fn fts_cjk_match_expr(&self) -> Option<String> {
        if self.cjk_trigram_terms.is_empty() {
            return None;
        }
        let quoted: Vec<String> = self
            .cjk_trigram_terms
            .iter()
            .map(|t| format!("\"{}\"", t.replace('"', "\"\"")))
            .collect();
        Some(quoted.join(" OR "))
    }
}

/// Rank-ordered retrieval lists fed into Reciprocal Rank Fusion.
#[derive(Debug, Default)]
pub struct RetrievalLists {
    /// Ordered `rel_path` hits from `fts_en` (best BM25 first).
    pub fts_en_paths: Vec<String>,
    /// Ordered `rel_path` hits from `fts_cjk` (best BM25 first).
    pub fts_cjk_paths: Vec<String>,
    /// Ordered `rel_path` hits from parameterized 1-2 char CJK `LIKE` search.
    pub cjk_like_paths: Vec<String>,
}

/// Checks whether a document passes lifecycle, project, and trust filters.
pub fn document_matches_filters(doc: &VaultDocument, request: &SearchRequest) -> bool {
    match doc.frontmatter.status {
        LifecycleStatus::Active => {}
        LifecycleStatus::Superseded => {
            if !request.include_superseded {
                return false;
            }
        }
        LifecycleStatus::Archived => {
            if !request.include_archived {
                return false;
            }
        }
    }

    if let Some(trust_filter) = request.trust_filter {
        if doc.trust != trust_filter {
            return false;
        }
    }

    if let Some(proj) = request
        .project
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if !document_matches_project(doc, proj) {
            return false;
        }
    }

    true
}

/// Returns true if a document belongs to the requested project.
pub fn document_matches_project(doc: &VaultDocument, project: &str) -> bool {
    let proj_lower = project.trim().to_lowercase();
    if proj_lower.is_empty() {
        return true;
    }

    if let Some(doc_proj) = doc
        .frontmatter
        .project
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return doc_proj.to_lowercase() == proj_lower;
    }

    let path_lower = doc.rel_path.to_lowercase();
    let project_prefix = format!("projects/{proj_lower}/");
    let project_file = format!("projects/{proj_lower}.md");
    if path_lower.starts_with(&project_prefix) || path_lower == project_file {
        return true;
    }

    doc.tags.iter().any(|t| t.to_lowercase() == proj_lower)
}

/// Fuses SQLite FTS5/LIKE ranked lists with title/tag/coverage boosts, 1-hop wikilink
/// neighbor expansion, trust tier weighting, exponential time decay, and lifecycle penalties.
pub fn fuse_and_rank(
    docs: &[VaultDocument],
    lists: &RetrievalLists,
    tokens: &QueryTokens,
    request: &SearchRequest,
    now: DateTime<Utc>,
) -> (Vec<SearchResult>, usize) {
    let link_index = build_wikilink_graph(docs);
    fuse_and_rank_with_neighbors(docs, lists, &link_index, tokens, request, now)
}

/// Fuses ranked retrieval lists using a precomputed 1-hop wikilink adjacency map (allowing
/// SQLite search to load only candidate + 1-hop neighbor documents instead of the full vault).
pub fn fuse_and_rank_with_neighbors(
    docs: &[VaultDocument],
    lists: &RetrievalLists,
    link_index: &HashMap<String, HashSet<String>>,
    tokens: &QueryTokens,
    request: &SearchRequest,
    now: DateTime<Utc>,
) -> (Vec<SearchResult>, usize) {
    let doc_map: HashMap<&str, &VaultDocument> =
        docs.iter().map(|d| (d.rel_path.as_str(), d)).collect();

    let mut rrf_scores: HashMap<String, f64> = HashMap::new();
    let mut direct_hits: Vec<(String, f64)> = Vec::new();

    add_rrf_list(&mut rrf_scores, &lists.fts_en_paths);
    add_rrf_list(&mut rrf_scores, &lists.fts_cjk_paths);
    add_rrf_list(&mut rrf_scores, &lists.cjk_like_paths);

    // Record direct lexical hits sorted by base RRF score to seed 1-hop wikilink expansion.
    for (path, score) in &rrf_scores {
        if let Some(doc) = doc_map.get(path.as_str()) {
            if document_matches_filters(doc, request) {
                direct_hits.push((path.clone(), *score));
            }
        }
    }
    direct_hits.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    let mut neighbor_boost: HashMap<String, f64> = HashMap::new();

    for (seed_idx, (seed_path, seed_rrf)) in direct_hits.iter().take(8).enumerate() {
        let seed_factor = 0.45 * (*seed_rrf) / (1.0 + 0.15 * seed_idx as f64);
        if let Some(neighbors) = link_index.get(seed_path.as_str()) {
            for neighbor_path in neighbors {
                if neighbor_path == seed_path {
                    continue;
                }
                if let Some(neighbor_doc) = doc_map.get(neighbor_path.as_str()) {
                    if document_matches_filters(neighbor_doc, request) {
                        let entry = neighbor_boost.entry(neighbor_path.clone()).or_insert(0.0);
                        *entry = (*entry + seed_factor).min(0.015);
                    }
                }
            }
        }
    }

    // Collect union of direct lexical hits and 1-hop wikilink neighbors.
    let mut candidate_paths: HashSet<String> = HashSet::new();
    for (path, _) in &direct_hits {
        candidate_paths.insert(path.clone());
    }
    for path in neighbor_boost.keys() {
        candidate_paths.insert(path.clone());
    }

    let total_candidates = candidate_paths.len();
    let mut scored: Vec<SearchResult> = Vec::with_capacity(total_candidates);

    for rel_path in candidate_paths {
        let Some(doc) = doc_map.get(rel_path.as_str()) else {
            continue;
        };
        if !document_matches_filters(doc, request) {
            continue;
        }

        let base_rrf = rrf_scores.get(&rel_path).copied().unwrap_or(0.0);
        let graph_boost = neighbor_boost.get(&rel_path).copied().unwrap_or(0.0);
        let score = compute_final_score(doc, base_rrf, graph_boost, tokens, now);
        let snippet = build_snippet(doc, tokens);

        scored.push(SearchResult {
            rel_path: doc.rel_path.clone(),
            title: doc.title.clone(),
            status: doc.frontmatter.status,
            trust: doc.trust,
            snippet,
            score,
            updated_at: effective_updated_at(doc),
            etag: doc.etag.clone(),
        });
    }

    scored.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.rel_path.cmp(&b.rel_path))
    });

    let limit = if request.limit == 0 {
        10
    } else {
        request.limit
    };
    scored.truncate(limit);

    (scored, total_candidates)
}

/// Performs an in-memory linear scan (used as resilient fallback when SQLite is unavailable
/// or corrupted) and feeds the resulting rank lists into the exact same RRF + graph ranker.
pub fn linear_fallback_search(
    docs: &[VaultDocument],
    tokens: &QueryTokens,
    request: &SearchRequest,
    now: DateTime<Utc>,
) -> (Vec<SearchResult>, usize) {
    if tokens.is_empty() {
        return (Vec::new(), 0);
    }

    let mut en_scored: Vec<(String, f64)> = Vec::new();
    let mut cjk_tri_scored: Vec<(String, f64)> = Vec::new();
    let mut cjk_like_scored: Vec<(String, f64)> = Vec::new();

    for doc in docs {
        if !document_matches_filters(doc, request) {
            continue;
        }

        let title_lower = doc.title.to_lowercase();
        let tags_lower = doc.tags.join(" ").to_lowercase();
        let body_lower = doc.body.to_lowercase();

        if !tokens.en_terms.is_empty() {
            let mut s = 0.0;
            for term in &tokens.en_terms {
                s += score_en_term_linear(term, &title_lower, &tags_lower, &body_lower);
            }
            if s > 0.0 {
                en_scored.push((doc.rel_path.clone(), s));
            }
        }

        if !tokens.cjk_trigram_terms.is_empty() {
            let mut s = 0.0;
            for term in &tokens.cjk_trigram_terms {
                s += score_substring_linear(term, &doc.title, &tags_lower, &doc.body);
            }
            if s > 0.0 {
                cjk_tri_scored.push((doc.rel_path.clone(), s));
            }
        }

        if !tokens.cjk_like_terms.is_empty() {
            let mut s = 0.0;
            for term in &tokens.cjk_like_terms {
                s += score_substring_linear(term, &doc.title, &tags_lower, &doc.body);
            }
            if s > 0.0 {
                cjk_like_scored.push((doc.rel_path.clone(), s));
            }
        }

        // Pure punctuation query fallback
        if tokens.all_terms.is_empty() && !tokens.raw_trimmed.is_empty() {
            let needle = tokens.raw_trimmed.to_lowercase();
            let s = score_substring_linear(&needle, &title_lower, &tags_lower, &body_lower);
            if s > 0.0 {
                cjk_like_scored.push((doc.rel_path.clone(), s));
            }
        }
    }

    let sort_desc = |v: &mut Vec<(String, f64)>| {
        v.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    };
    sort_desc(&mut en_scored);
    sort_desc(&mut cjk_tri_scored);
    sort_desc(&mut cjk_like_scored);

    let lists = RetrievalLists {
        fts_en_paths: en_scored.into_iter().map(|(p, _)| p).collect(),
        fts_cjk_paths: cjk_tri_scored.into_iter().map(|(p, _)| p).collect(),
        cjk_like_paths: cjk_like_scored.into_iter().map(|(p, _)| p).collect(),
    };

    fuse_and_rank(docs, &lists, tokens, request, now)
}

/// Computes the effective timestamp for recency decay and diff ordering.
pub fn effective_updated_at(doc: &VaultDocument) -> Option<DateTime<Utc>> {
    doc.frontmatter
        .updated_at
        .or(doc.frontmatter.created_at)
        .or_else(|| {
            if doc.mtime_secs > 0 {
                Utc.timestamp_opt(doc.mtime_secs, 0).single()
            } else {
                None
            }
        })
}

fn add_rrf_list(scores: &mut HashMap<String, f64>, ranked_paths: &[String]) {
    for (idx, path) in ranked_paths.iter().enumerate() {
        let rank = (idx + 1) as f64;
        *scores.entry(path.clone()).or_insert(0.0) += 1.0 / (RRF_K + rank);
    }
}

fn compute_final_score(
    doc: &VaultDocument,
    base_rrf: f64,
    graph_boost: f64,
    tokens: &QueryTokens,
    now: DateTime<Utc>,
) -> f64 {
    let title_lower = doc.title.to_lowercase();
    let tags_lower: Vec<String> = doc.tags.iter().map(|t| t.to_lowercase()).collect();
    let body_lower = doc.body.to_lowercase();

    let total_terms = tokens.all_terms.len().max(1) as f64;
    let mut title_hits = 0usize;
    let mut tag_hits = 0usize;
    let mut any_hits = 0usize;

    for term in &tokens.all_terms {
        let in_title = term_matches_text(term, &title_lower);
        let in_tag = tags_lower.iter().any(|t| term_matches_text(term, t));
        let in_body = term_matches_text(term, &body_lower);

        if in_title {
            title_hits += 1;
        }
        if in_tag {
            tag_hits += 1;
        }
        if in_title || in_tag || in_body {
            any_hits += 1;
        }
    }

    let title_boost = 0.020 * (title_hits as f64 / total_terms);
    let tag_boost = 0.012 * (tag_hits as f64 / total_terms);
    let coverage_boost = if tokens.all_terms.len() > 1 {
        0.015 * (any_hits as f64 / total_terms)
    } else {
        0.0
    };

    let raw_score = base_rrf + graph_boost + title_boost + tag_boost + coverage_boost;

    // Trust tier multiplier: VerifiedHuman > UnverifiedAgent.
    let trust_multiplier = match doc.trust {
        TrustTier::VerifiedHuman => 1.20,
        TrustTier::UnverifiedAgent => 1.00,
    };

    // Exponential recency decay favoring fresher notes without discarding durable ADRs.
    let recency_multiplier = match effective_updated_at(doc) {
        Some(ts) => {
            let age_days = ((now - ts).num_seconds().max(0) as f64) / 86_400.0;
            0.85 + 0.15 * (-age_days / 90.0).exp()
        }
        None => 0.90,
    };

    // Lifecycle penalty.
    let lifecycle_multiplier = match doc.frontmatter.status {
        LifecycleStatus::Active => 1.0,
        LifecycleStatus::Superseded => 0.35,
        LifecycleStatus::Archived => 0.25,
    };

    raw_score * trust_multiplier * recency_multiplier * lifecycle_multiplier
}

fn build_wikilink_graph(docs: &[VaultDocument]) -> HashMap<String, HashSet<String>> {
    // Map normalized lookup keys (full path w/o .md, filename stem, lowercase title) -> rel_path
    let mut key_to_paths: HashMap<String, Vec<String>> = HashMap::new();
    for doc in docs {
        let norm_path = normalize_link_target(&doc.rel_path);
        key_to_paths
            .entry(norm_path.clone())
            .or_default()
            .push(doc.rel_path.clone());

        if let Some(stem) = norm_path.rsplit('/').next() {
            key_to_paths
                .entry(stem.to_string())
                .or_default()
                .push(doc.rel_path.clone());
        }

        let norm_title = normalize_link_target(&doc.title);
        if !norm_title.is_empty() {
            key_to_paths
                .entry(norm_title)
                .or_default()
                .push(doc.rel_path.clone());
        }
    }

    let mut adjacency: HashMap<String, HashSet<String>> = HashMap::new();
    for doc in docs {
        for link in &doc.wikilinks {
            let norm_target = normalize_link_target(link);
            if let Some(targets) = key_to_paths.get(&norm_target) {
                for target_path in targets {
                    if target_path != &doc.rel_path {
                        adjacency
                            .entry(doc.rel_path.clone())
                            .or_default()
                            .insert(target_path.clone());
                        adjacency
                            .entry(target_path.clone())
                            .or_default()
                            .insert(doc.rel_path.clone());
                    }
                }
            }
        }
    }

    adjacency
}

fn term_matches_text(term: &str, text_lower: &str) -> bool {
    if text_lower.contains(term) {
        return true;
    }
    // Lightweight English stem prefix match for linear fallback and coverage scoring.
    if term.is_ascii() && term.len() >= 4 {
        let stem = light_en_stem(term);
        if stem.len() >= 3 && text_lower.contains(stem) {
            return true;
        }
    }
    false
}

fn light_en_stem(word: &str) -> &str {
    for suffix in ["ingly", "ation", "ment", "ness", "ing", "ed", "es", "s"] {
        if let Some(base) = word.strip_suffix(suffix) {
            if base.len() >= 3 {
                // Handle doubled final consonant (e.g., "running" -> "runn" -> "run").
                if suffix == "ing" || suffix == "ed" {
                    let bytes = base.as_bytes();
                    if bytes.len() >= 2 && bytes[bytes.len() - 1] == bytes[bytes.len() - 2] {
                        return &base[..base.len() - 1];
                    }
                }
                return base;
            }
        }
    }
    word
}

fn score_en_term_linear(term: &str, title_lower: &str, tags_lower: &str, body_lower: &str) -> f64 {
    let mut s = score_substring_linear(term, title_lower, tags_lower, body_lower);
    if s == 0.0 && term.len() >= 4 {
        let stem = light_en_stem(term);
        if stem != term && stem.len() >= 3 {
            s = score_substring_linear(stem, title_lower, tags_lower, body_lower) * 0.8;
        }
    }
    s
}

fn score_substring_linear(needle: &str, title: &str, tags: &str, body: &str) -> f64 {
    if needle.is_empty() {
        return 0.0;
    }
    let title_hits = title.matches(needle).count() as f64;
    let tag_hits = tags.matches(needle).count() as f64;
    let body_hits = body.matches(needle).count().min(10) as f64;
    title_hits * 5.0 + tag_hits * 3.0 + body_hits * 1.0
}

/// Extracts a concise UTF-8-safe snippet around the first matching query term and annotates
/// superseded/archived notes cleanly.
pub fn build_snippet(doc: &VaultDocument, tokens: &QueryTokens) -> String {
    let collapsed = collapse_whitespace(&doc.body);
    let max_len = 180usize;

    let snippet_body = if collapsed.is_empty() {
        doc.title.clone()
    } else {
        let lower = collapsed.to_lowercase();
        let match_byte_pos = tokens
            .all_terms
            .iter()
            .filter_map(|t| lower.find(t).or_else(|| collapsed.find(t)))
            .min();

        extract_char_window(&collapsed, match_byte_pos, max_len)
    };

    match doc.frontmatter.status {
        LifecycleStatus::Superseded => {
            if let Some(ref replacement) = doc.frontmatter.superseded_by {
                format!("[SUPERSEDED -> {replacement}] {snippet_body}")
            } else {
                format!("[SUPERSEDED] {snippet_body}")
            }
        }
        LifecycleStatus::Archived => format!("[ARCHIVED] {snippet_body}"),
        LifecycleStatus::Active => snippet_body,
    }
}

fn collapse_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn extract_char_window(text: &str, match_byte_pos: Option<usize>, max_chars: usize) -> String {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let total_chars = chars.len();
    if total_chars <= max_chars {
        return text.to_string();
    }

    let match_char_idx = match_byte_pos
        .and_then(|bp| chars.iter().position(|(idx, _)| *idx >= bp))
        .unwrap_or(0);

    let start_char = match_char_idx.saturating_sub(max_chars / 3);
    let end_char = (start_char + max_chars).min(total_chars);
    let adjusted_start = if end_char == total_chars {
        total_chars.saturating_sub(max_chars)
    } else {
        start_char
    };

    let slice: String = chars[adjusted_start..end_char]
        .iter()
        .map(|(_, c)| *c)
        .collect();

    let mut out = String::new();
    if adjusted_start > 0 {
        out.push_str("...");
    }
    out.push_str(slice.trim());
    if end_char < total_chars {
        out.push_str("...");
    }
    out
}
