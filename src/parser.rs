//! Markdown frontmatter, wikilink (`[[...]]`), inline `#tag`, and token estimation parser.
//!
//! Owned in Phase 2 by `coder-index`.

use std::collections::HashSet;

use chrono::{DateTime, NaiveDate, TimeZone, Utc};

use crate::fs_ops::compute_etag;
use crate::types::{Frontmatter, LifecycleStatus, NoteKind, TrustTier, VaultDocument, INBOX_DIR};

/// Parses a Markdown document into a canonical `VaultDocument`.
///
/// - Computes `etag` via `crate::fs_ops::compute_etag(raw.as_bytes())`.
/// - Parses YAML-style `---` frontmatter cleanly.
/// - Infers `is_inbox`, `trust`, and `title`.
/// - Extracts `[[wikilinks]]` and inline `#tags` (ignoring code blocks and hex colors).
pub fn parse_markdown_document(
    rel_path: &str,
    raw: &str,
    mtime_secs: i64,
    size_bytes: u64,
) -> VaultDocument {
    let norm_rel = rel_path.replace('\\', "/");
    let etag = compute_etag(raw.as_bytes());
    let (frontmatter, body) = split_and_parse_frontmatter(raw);

    let inbox_prefix = format!("{INBOX_DIR}/");
    let is_inbox = norm_rel.starts_with(&inbox_prefix);
    // Inbox notes are unconditionally UnverifiedAgent; frontmatter cannot spoof VerifiedHuman.
    let trust = if is_inbox {
        TrustTier::UnverifiedAgent
    } else {
        frontmatter.trust.unwrap_or(TrustTier::VerifiedHuman)
    };

    let title = frontmatter
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| extract_first_heading(&body))
        .unwrap_or_else(|| filename_stem(&norm_rel));

    let wikilinks = extract_wikilinks(&body);
    let inline_tags = extract_inline_tags(&body);
    let tags = merge_tags(&frontmatter.tags, &inline_tags);

    VaultDocument {
        rel_path: norm_rel,
        title,
        frontmatter,
        body,
        wikilinks,
        tags,
        etag,
        mtime_secs,
        size_bytes,
        trust,
        is_inbox,
    }
}

/// Extracts unique `[[wikilink]]` targets from Markdown body text,
/// handling `[[Note|Alias]]`, `[[Note#Heading]]`, and `[[Note#Heading|Alias]]`,
/// while ignoring fenced code blocks and inline code spans.
pub fn extract_wikilinks(body: &str) -> Vec<String> {
    let cleaned = strip_code_blocks_and_spans(body);
    let mut results = Vec::new();
    let mut seen = HashSet::new();

    let bytes = cleaned.as_bytes();
    let mut i = 0;
    while i + 3 < bytes.len() {
        if bytes[i] == b'[' && bytes[i + 1] == b'[' {
            let start = i + 2;
            if let Some(rel_end) = cleaned[start..].find("]]") {
                let inner = &cleaned[start..start + rel_end];
                if !inner.contains('\n') && !inner.contains('[') {
                    let target = inner
                        .split('|')
                        .next()
                        .unwrap_or("")
                        .split('#')
                        .next()
                        .unwrap_or("")
                        .trim();
                    if !target.is_empty() {
                        let key = target.to_lowercase();
                        if seen.insert(key) {
                            results.push(target.to_string());
                        }
                    }
                }
                i = start + rel_end + 2;
                continue;
            }
        }
        i += 1;
    }

    results
}

/// Extracts unique inline `#tags` from Markdown body text,
/// ignoring fenced code blocks, inline code spans, headings, issue numbers, and hex colors.
pub fn extract_inline_tags(body: &str) -> Vec<String> {
    let cleaned = strip_code_blocks_and_spans(body);
    let mut results = Vec::new();
    let mut seen = HashSet::new();

    for line in cleaned.lines() {
        let chars: Vec<char> = line.chars().collect();
        let len = chars.len();
        let mut i = 0;
        while i < len {
            if chars[i] == '#' {
                let valid_prefix = if i == 0 {
                    true
                } else {
                    let prev = chars[i - 1];
                    prev.is_whitespace()
                        || matches!(prev, '(' | '[' | '{' | ',' | ';' | ':' | '，' | '（')
                };

                if valid_prefix && i + 1 < len {
                    let next = chars[i + 1];
                    // Exclude headings (`##`), spaces, or non-tag starters.
                    if next != '#' && !next.is_whitespace() && is_tag_start_char(next) {
                        let mut end = i + 1;
                        while end < len && is_tag_body_char(chars[end]) {
                            end += 1;
                        }
                        let raw_tag: String = chars[i + 1..end].iter().collect();
                        let tag = raw_tag.trim_end_matches(['-', '_', '/']);
                        if is_valid_inline_tag(tag) {
                            let key = tag.to_lowercase();
                            if seen.insert(key) {
                                results.push(tag.to_string());
                            }
                        }
                        i = end;
                        continue;
                    }
                }
            }
            i += 1;
        }
    }

    results
}

/// Deterministic, conservative CJK + English token counter.
///
/// Ensures `estimate_tokens(text)` provides a strict upper-bound-friendly budget
/// estimate for both Latin/ASCII text (subword chunks + punctuation) and CJK
/// characters (each CJK ideograph / kana / hangul counts as 1 token).
pub fn estimate_tokens(text: &str) -> usize {
    if text.trim().is_empty() {
        return 0;
    }

    let mut tokens: usize = 0;
    let mut ascii_word_len: usize = 0;

    let flush_word = |word_len: &mut usize, total: &mut usize| {
        if *word_len > 0 {
            *total += (*word_len).div_ceil(4);
            *word_len = 0;
        }
    };

    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            ascii_word_len += 1;
        } else {
            flush_word(&mut ascii_word_len, &mut tokens);
            if ch.is_whitespace() {
                continue;
            }
            if is_cjk_char(ch) {
                tokens += 1;
            } else if ch.is_alphabetic() {
                // Non-ASCII, non-CJK script characters: count conservatively.
                tokens += 1;
            } else {
                // Punctuation / symbols / Markdown syntax.
                tokens += 1;
            }
        }
    }
    flush_word(&mut ascii_word_len, &mut tokens);

    tokens.max(1)
}

/// Renders a `Frontmatter` + Markdown `body` into a valid YAML-frontmatter Markdown string.
pub fn render_frontmatter_markdown(fm: &Frontmatter, body: &str) -> String {
    let mut out = String::new();
    out.push_str("---\n");

    if let Some(title) = fm.title.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        out.push_str(&format!("title: {}\n", format_yaml_scalar(title)));
    }
    out.push_str(&format!("status: {}\n", fm.status.as_str()));
    if let Some(superseded_by) = fm
        .superseded_by
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        out.push_str(&format!(
            "superseded_by: {}\n",
            format_yaml_scalar(superseded_by)
        ));
    }
    if let Some(review_after) = fm.review_after {
        out.push_str(&format!(
            "review_after: {}\n",
            review_after.format("%Y-%m-%d")
        ));
    }
    if let Some(project) = fm
        .project
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        out.push_str(&format!("project: {}\n", format_yaml_scalar(project)));
    }
    if let Some(kind) = fm.kind {
        out.push_str(&format!("kind: {}\n", kind.as_str()));
    }
    if !fm.tags.is_empty() {
        let formatted: Vec<String> = fm
            .tags
            .iter()
            .map(|t| format_yaml_scalar(t.trim().trim_start_matches('#')))
            .filter(|s| !s.is_empty() && s != "\"\"")
            .collect();
        if !formatted.is_empty() {
            out.push_str(&format!("tags: [{}]\n", formatted.join(", ")));
        }
    }
    if let Some(agent) = fm.agent.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        out.push_str(&format!("agent: {}\n", format_yaml_scalar(agent)));
    }
    if let Some(created_at) = fm.created_at {
        out.push_str(&format!("created_at: {}\n", created_at.to_rfc3339()));
    }
    if let Some(updated_at) = fm.updated_at {
        out.push_str(&format!("updated_at: {}\n", updated_at.to_rfc3339()));
    }
    if let Some(trust) = fm.trust {
        out.push_str(&format!("trust: {}\n", trust.as_str()));
    }

    out.push_str("---\n");
    let trimmed_body = body.trim_start_matches('\n');
    if !trimmed_body.is_empty() {
        out.push('\n');
        out.push_str(trimmed_body);
        if !trimmed_body.ends_with('\n') {
            out.push('\n');
        }
    }
    out
}

/// Normalizes a wikilink target or note path stem for matching in the link graph.
pub(crate) fn normalize_link_target(target: &str) -> String {
    let cleaned = target
        .trim()
        .trim_start_matches("[[")
        .trim_end_matches("]]")
        .split('|')
        .next()
        .unwrap_or("")
        .split('#')
        .next()
        .unwrap_or("")
        .trim()
        .replace('\\', "/");
    let stripped = cleaned.strip_suffix(".md").unwrap_or(&cleaned);
    stripped.to_lowercase()
}

/// Returns true if `ch` is in a CJK / East Asian script range.
pub(crate) fn is_cjk_char(ch: char) -> bool {
    let cp = ch as u32;
    matches!(
        cp,
        0x3400..=0x4DBF   // CJK Unified Ideographs Extension A
        | 0x4E00..=0x9FFF // CJK Unified Ideographs
        | 0xF900..=0xFAFF // CJK Compatibility Ideographs
        | 0x3040..=0x309F // Hiragana
        | 0x30A0..=0x30FF // Katakana
        | 0xAC00..=0xD7AF // Hangul Syllables
        | 0x20000..=0x2A6DF // CJK Extension B
    )
}

fn split_and_parse_frontmatter(raw: &str) -> (Frontmatter, String) {
    let text = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let normalized = text.replace("\r\n", "\n");

    let mut lines = normalized.lines();
    let Some(first_line) = lines.next() else {
        return (Frontmatter::default(), String::new());
    };

    if first_line.trim() != "---" {
        return (Frontmatter::default(), normalized);
    }

    let mut fm_lines = Vec::new();
    let mut found_closing = false;
    let mut body_lines = Vec::new();

    for line in lines {
        if !found_closing {
            let trimmed = line.trim();
            if trimmed == "---" || trimmed == "..." {
                found_closing = true;
            } else {
                fm_lines.push(line);
            }
        } else {
            body_lines.push(line);
        }
    }

    if !found_closing {
        // Unclosed frontmatter fence: treat the whole file as body.
        return (Frontmatter::default(), normalized);
    }

    let fm = parse_yaml_frontmatter(&fm_lines);
    let mut body = body_lines.join("\n");
    if normalized.ends_with('\n') && !body.is_empty() {
        body.push('\n');
    }
    let body = body.trim_start_matches('\n').to_string();
    (fm, body)
}

fn parse_yaml_frontmatter(lines: &[&str]) -> Frontmatter {
    let mut fm = Frontmatter::default();
    let mut i = 0;

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            i += 1;
            continue;
        }

        let Some((raw_key, raw_val)) = line.split_once(':') else {
            i += 1;
            continue;
        };

        let key = raw_key.trim().to_ascii_lowercase();
        let val = raw_val.trim();

        match key.as_str() {
            "title" => {
                let s = unquote_yaml_value(val);
                if !s.is_empty() {
                    fm.title = Some(s);
                }
            }
            "status" => {
                if let Ok(status) = unquote_yaml_value(val).parse::<LifecycleStatus>() {
                    fm.status = status;
                }
            }
            "superseded_by" => {
                let s = unquote_yaml_value(val);
                if !s.is_empty() {
                    fm.superseded_by = Some(s);
                }
            }
            "review_after" => {
                let s = unquote_yaml_value(val);
                if let Ok(date) = NaiveDate::parse_from_str(&s, "%Y-%m-%d") {
                    fm.review_after = Some(date);
                }
            }
            "project" => {
                let s = unquote_yaml_value(val);
                if !s.is_empty() {
                    fm.project = Some(s);
                }
            }
            "kind" => {
                if let Ok(kind) = unquote_yaml_value(val).parse::<NoteKind>() {
                    fm.kind = Some(kind);
                }
            }
            "agent" => {
                let s = unquote_yaml_value(val);
                if !s.is_empty() {
                    fm.agent = Some(s);
                }
            }
            "created_at" => {
                fm.created_at = parse_datetime_value(&unquote_yaml_value(val));
            }
            "updated_at" => {
                fm.updated_at = parse_datetime_value(&unquote_yaml_value(val));
            }
            "trust" => {
                if let Ok(trust) = unquote_yaml_value(val).parse::<TrustTier>() {
                    fm.trust = Some(trust);
                }
            }
            "tags" => {
                let mut parsed_tags = Vec::new();
                if val.is_empty() {
                    // Parse multi-line YAML sequence items (`- tag`).
                    let mut j = i + 1;
                    while j < lines.len() {
                        let next_trimmed = lines[j].trim();
                        if next_trimmed.is_empty() {
                            j += 1;
                            continue;
                        }
                        if let Some(item) = next_trimmed.strip_prefix('-') {
                            let tag = normalize_tag(item);
                            if !tag.is_empty() {
                                parsed_tags.push(tag);
                            }
                            j += 1;
                        } else {
                            break;
                        }
                    }
                    i = j;
                    fm.tags = merge_tags(&fm.tags, &parsed_tags);
                    continue;
                } else {
                    parsed_tags.extend(parse_inline_yaml_list(val));
                    fm.tags = merge_tags(&fm.tags, &parsed_tags);
                }
            }
            _ => {}
        }

        i += 1;
    }

    fm
}

fn parse_inline_yaml_list(val: &str) -> Vec<String> {
    let trimmed = val.trim();
    let inner = if trimmed.starts_with('[') && trimmed.ends_with(']') && trimmed.len() >= 2 {
        &trimmed[1..trimmed.len() - 1]
    } else {
        trimmed
    };

    let mut out = Vec::new();
    for part in inner.split(',') {
        let tag = normalize_tag(part);
        if !tag.is_empty() {
            out.push(tag);
        }
    }
    out
}

fn normalize_tag(raw: &str) -> String {
    let unquoted = unquote_yaml_value(raw);
    unquoted.trim().trim_start_matches('#').trim().to_string()
}

fn unquote_yaml_value(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() >= 2 {
        if trimmed.starts_with('"') && trimmed.ends_with('"') {
            return trimmed[1..trimmed.len() - 1]
                .replace("\\\"", "\"")
                .replace("\\\\", "\\");
        }
        if trimmed.starts_with('\'') && trimmed.ends_with('\'') {
            return trimmed[1..trimmed.len() - 1].replace("''", "'");
        }
    }
    // Strip trailing inline YAML comment if preceded by whitespace.
    if let Some(idx) = trimmed.find(" #") {
        return trimmed[..idx].trim().to_string();
    }
    trimmed.to_string()
}

fn format_yaml_scalar(value: &str) -> String {
    let needs_quotes = value.is_empty()
        || value.starts_with([
            ' ', '\t', '-', '?', ':', '[', ']', '{', '}', '#', '&', '*', '!', '|', '>', '\'', '"',
            '%', '@', '`',
        ])
        || value.ends_with([' ', '\t', ':'])
        || value.contains(": ")
        || value.contains(" #")
        || value.contains('\n')
        || value.contains('"')
        || value.contains("[[")
        || value.contains("]]");

    if needs_quotes {
        let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
        format!("\"{escaped}\"")
    } else {
        value.to_string()
    }
}

fn parse_datetime_value(raw: &str) -> Option<DateTime<Utc>> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Some(dt.with_timezone(&Utc));
    }
    if let Ok(date) = NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        return date
            .and_hms_opt(0, 0, 0)
            .map(|naive| Utc.from_utc_datetime(&naive));
    }
    None
}

fn extract_first_heading(body: &str) -> Option<String> {
    let mut in_fence = false;
    let mut fence_marker: Option<&str> = None;

    for line in body.lines() {
        let trimmed = line.trim_start();
        if let Some(marker) = fence_marker {
            if trimmed.starts_with(marker) {
                in_fence = false;
                fence_marker = None;
            }
            continue;
        }
        if trimmed.starts_with("```") {
            in_fence = true;
            fence_marker = Some("```");
            continue;
        }
        if trimmed.starts_with("~~~") {
            in_fence = true;
            fence_marker = Some("~~~");
            continue;
        }
        if !in_fence {
            if let Some(rest) = trimmed.strip_prefix("# ") {
                let heading = rest.trim().trim_end_matches('#').trim();
                if !heading.is_empty() {
                    return Some(heading.to_string());
                }
            }
        }
    }
    None
}

fn filename_stem(rel_path: &str) -> String {
    let name = rel_path.rsplit('/').next().unwrap_or(rel_path);
    name.strip_suffix(".md")
        .or_else(|| name.strip_suffix(".markdown"))
        .unwrap_or(name)
        .to_string()
}

fn merge_tags(primary: &[String], secondary: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for tag in primary.iter().chain(secondary.iter()) {
        let cleaned = tag.trim().trim_start_matches('#').trim();
        if cleaned.is_empty() {
            continue;
        }
        let key = cleaned.to_lowercase();
        if seen.insert(key) {
            out.push(cleaned.to_string());
        }
    }
    out
}

fn strip_code_blocks_and_spans(body: &str) -> String {
    let mut out = String::with_capacity(body.len());
    let mut fence_marker: Option<&str> = None;

    for line in body.lines() {
        let trimmed = line.trim_start();
        if let Some(marker) = fence_marker {
            if trimmed.starts_with(marker) {
                fence_marker = None;
            }
            out.push('\n');
            continue;
        }
        if trimmed.starts_with("```") {
            fence_marker = Some("```");
            out.push('\n');
            continue;
        }
        if trimmed.starts_with("~~~") {
            fence_marker = Some("~~~");
            out.push('\n');
            continue;
        }

        // Strip inline `...` code spans within the line.
        let mut in_inline = false;
        for ch in line.chars() {
            if ch == '`' {
                in_inline = !in_inline;
                out.push(' ');
            } else if !in_inline {
                out.push(ch);
            } else {
                out.push(' ');
            }
        }
        out.push('\n');
    }

    out
}

fn is_tag_start_char(ch: char) -> bool {
    ch.is_alphabetic() || ch == '_' || is_cjk_char(ch)
}

fn is_tag_body_char(ch: char) -> bool {
    ch.is_alphanumeric() || matches!(ch, '_' | '-' | '/') || is_cjk_char(ch)
}

fn is_valid_inline_tag(tag: &str) -> bool {
    if tag.is_empty() {
        return false;
    }
    // Reject pure numeric tags.
    if tag.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    // Reject hex colors like #fff, #1a2b3c, #deadbeef, #aabbccdd.
    if matches!(tag.len(), 3 | 4 | 6 | 8) && tag.chars().all(|c| c.is_ascii_hexdigit()) {
        return false;
    }
    true
}
