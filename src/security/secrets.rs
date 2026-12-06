//! Outbound secret scanner: 24 distinct regex rules + Shannon entropy detector.
//!
//! Raw secret values MUST NEVER appear in `SecurityFinding.redacted_match`.

use std::sync::OnceLock;

use regex::Regex;

use crate::types::{SecurityFinding, SecurityFindingKind, SecuritySeverity};

struct SecretRule {
    id: &'static str,
    message: &'static str,
    regex: Regex,
    severity: SecuritySeverity,
    is_assignment: bool,
    is_connection_url: bool,
    is_pem: bool,
}

static SECRET_RULES: OnceLock<Vec<SecretRule>> = OnceLock::new();
static UUID_REGEX: OnceLock<Regex> = OnceLock::new();

fn compiled_rules() -> &'static [SecretRule] {
    SECRET_RULES.get_or_init(|| {
        let defs: &[(&str, &str, &str, SecuritySeverity, bool, bool, bool)] = &[
            (
                "SEC-001",
                "AWS access key ID detected",
                r"\b(?:AKIA|ASIA|ABIA|ACCA)[0-9A-Z]{16}\b",
                SecuritySeverity::Block,
                false,
                false,
                false,
            ),
            (
                "SEC-002",
                "AWS secret access key assignment detected",
                r#"(?i)\baws[_-]?secret[_-]?(?:access[_-]?)?key\s*[:=]\s*["']?[A-Za-z0-9/+=]{40}["']?"#,
                SecuritySeverity::Block,
                true,
                false,
                false,
            ),
            (
                "SEC-003",
                "GitHub token (ghp_/gho_/ghu_/ghs_/ghr_) detected",
                r"\bgh[pousr]_[A-Za-z0-9_]{36,255}\b",
                SecuritySeverity::Block,
                false,
                false,
                false,
            ),
            (
                "SEC-004",
                "GitHub fine-grained personal access token detected",
                r"\bgithub_pat_[A-Za-z0-9_]{22,255}\b",
                SecuritySeverity::Block,
                false,
                false,
                false,
            ),
            (
                "SEC-005",
                "OpenAI API key detected",
                r"\bsk-(?:proj-|svcacct-)[A-Za-z0-9_-]{20,}\b|\bsk-[A-Za-z0-9]{20,}\b",
                SecuritySeverity::Block,
                false,
                false,
                false,
            ),
            (
                "SEC-006",
                "Anthropic API key detected",
                r"\bsk-ant-(?:api\d{2}-)?[A-Za-z0-9_-]{20,}\b",
                SecuritySeverity::Block,
                false,
                false,
                false,
            ),
            (
                "SEC-007",
                "Google API key detected",
                r"\bAIza[0-9A-Za-z_-]{35}\b",
                SecuritySeverity::Block,
                false,
                false,
                false,
            ),
            (
                "SEC-008",
                "Slack API token detected",
                r"\bxox[baprs]-[0-9A-Za-z-]{10,}\b",
                SecuritySeverity::Block,
                false,
                false,
                false,
            ),
            (
                "SEC-009",
                "Stripe live/restricted key detected",
                r"\b[sr]k_live_[0-9A-Za-z]{20,}\b",
                SecuritySeverity::Block,
                false,
                false,
                false,
            ),
            (
                "SEC-010",
                "JSON Web Token (JWT) detected",
                r"\beyJ[A-Za-z0-9_-]{10,}\.eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\b",
                SecuritySeverity::Block,
                false,
                false,
                false,
            ),
            (
                "SEC-011",
                "PEM or SSH private key header detected",
                r"-----BEGIN (?:RSA |EC |DSA |OPENSSH |PGP |ENCRYPTED )?PRIVATE KEY-----",
                SecuritySeverity::Block,
                false,
                false,
                true,
            ),
            (
                "SEC-012",
                "Database connection URL with embedded credentials detected",
                r#"\b(?:postgres(?:ql)?|mysql|mariadb|mongodb(?:\+srv)?|redis|rediss|amqp|amqps)://[^:\s/@"']+:[^@\s"']{4,}@[^\s"']+"#,
                SecuritySeverity::Block,
                false,
                true,
                false,
            ),
            (
                "SEC-013",
                "HTTP Authorization Bearer or Basic secret detected",
                r"(?i)\bAuthorization\s*:\s*(?:Bearer\s+[A-Za-z0-9._~+/=-]{20,}|Basic\s+[A-Za-z0-9+/=]{16,})",
                SecuritySeverity::Block,
                true,
                false,
                false,
            ),
            (
                "SEC-014",
                "Twilio API key detected",
                r"\bSK[0-9a-fA-F]{32}\b",
                SecuritySeverity::Block,
                false,
                false,
                false,
            ),
            (
                "SEC-015",
                "SendGrid API key detected",
                r"\bSG\.[A-Za-z0-9_-]{16,}\.[A-Za-z0-9_-]{16,}\b",
                SecuritySeverity::Block,
                false,
                false,
                false,
            ),
            (
                "SEC-016",
                "NPM access token detected",
                r"\bnpm_[A-Za-z0-9]{30,}\b",
                SecuritySeverity::Block,
                false,
                false,
                false,
            ),
            (
                "SEC-017",
                "PyPI API token detected",
                r"\bpypi-[A-Za-z0-9_-]{32,}\b",
                SecuritySeverity::Block,
                false,
                false,
                false,
            ),
            (
                "SEC-018",
                "GCP / service account private_key JSON field detected",
                r#""private_key"\s*:\s*"-----BEGIN"#,
                SecuritySeverity::Block,
                true,
                false,
                false,
            ),
            (
                "SEC-019",
                "Azure storage account key detected",
                r"(?i)\bAccountKey=[A-Za-z0-9+/]{40,}={0,2}",
                SecuritySeverity::Block,
                true,
                false,
                false,
            ),
            (
                "SEC-020",
                "Discord bot token detected",
                r"\b[MN][A-Za-z\d_-]{23,32}\.[A-Za-z\d_-]{6}\.[A-Za-z\d_-]{27,38}\b",
                SecuritySeverity::Block,
                false,
                false,
                false,
            ),
            (
                "SEC-021",
                "Telegram bot token detected",
                r"\b\d{8,11}:[A-Za-z0-9_-]{35}\b",
                SecuritySeverity::Block,
                false,
                false,
                false,
            ),
            (
                "SEC-022",
                "Sensitive environment/config secret assignment detected",
                r#"(?i)\b[A-Z0-9_]*?(?:API[_-]?KEY|SECRET(?:[_-]?KEY)?|PASSWORD|PASSWD|ACCESS[_-]?TOKEN|AUTH[_-]?TOKEN|CLIENT[_-]?SECRET|PRIVATE[_-]?KEY)\s*[:=]\s*["']?([^\s"']{12,})["']?"#,
                SecuritySeverity::Block,
                true,
                false,
                false,
            ),
            (
                "SEC-023",
                "HuggingFace access token detected",
                r"\bhf_[A-Za-z0-9]{30,}\b",
                SecuritySeverity::Block,
                false,
                false,
                false,
            ),
            (
                "SEC-024",
                "GitLab personal access token detected",
                r"\bglpat-[A-Za-z0-9_-]{20,}\b",
                SecuritySeverity::Block,
                false,
                false,
                false,
            ),
        ];

        defs.iter()
            .map(
                |(id, message, pat, severity, is_assignment, is_connection_url, is_pem)| {
                    SecretRule {
                        id,
                        message,
                        regex: Regex::new(pat).expect("valid built-in secret regex"),
                        severity: *severity,
                        is_assignment: *is_assignment,
                        is_connection_url: *is_connection_url,
                        is_pem: *is_pem,
                    }
                },
            )
            .collect()
    })
}

fn uuid_regex() -> &'static Regex {
    UUID_REGEX.get_or_init(|| {
        Regex::new(r"(?i)^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$")
            .expect("valid uuid regex")
    })
}

/// Scans `content` for known secret patterns and high-entropy token candidates.
pub fn scan_secrets(content: &str) -> Vec<SecurityFinding> {
    let rules = compiled_rules();
    let mut findings = Vec::new();

    for (idx, line) in content.lines().enumerate() {
        let line_no = idx + 1;
        let mut matched_ranges: Vec<(usize, usize)> = Vec::new();

        for rule in rules {
            for caps in rule.regex.captures_iter(line) {
                let full = match caps.get(0) {
                    Some(m) => m,
                    None => continue,
                };
                let matched_str = full.as_str();

                // Skip placeholder values on generic `.env` assignment or DB URL rules.
                if rule.id == "SEC-022" {
                    if let Some(val) = caps.get(1) {
                        if is_placeholder_value(val.as_str()) {
                            continue;
                        }
                    }
                }
                if rule.is_connection_url && is_placeholder_connection_url(matched_str) {
                    continue;
                }

                matched_ranges.push((full.start(), full.end()));

                let redacted = if rule.is_pem {
                    "-----BEGIN ... PRIVATE KEY-----".to_string()
                } else if rule.is_connection_url {
                    redact_connection_url(matched_str)
                } else if rule.is_assignment {
                    redact_assignment(matched_str)
                } else {
                    redact_token(matched_str)
                };

                findings.push(SecurityFinding {
                    rule_id: rule.id.to_string(),
                    kind: SecurityFindingKind::Secret,
                    severity: rule.severity,
                    message: rule.message.to_string(),
                    line: Some(line_no),
                    redacted_match: Some(redacted),
                });
            }
        }

        // Run Shannon entropy detector on tokens not already covered by a specific rule.
        scan_line_entropy(line, line_no, &matched_ranges, &mut findings);
    }

    findings
}

/// Computes Shannon entropy (bits per byte) of an ASCII byte slice.
pub fn shannon_entropy(data: &str) -> f64 {
    if data.is_empty() {
        return 0.0;
    }
    let mut counts = [0usize; 256];
    let bytes = data.as_bytes();
    for &b in bytes {
        counts[b as usize] += 1;
    }
    let len = bytes.len() as f64;
    let mut entropy = 0.0;
    for &c in &counts {
        if c > 0 {
            let p = c as f64 / len;
            entropy -= p * p.log2();
        }
    }
    entropy
}

fn scan_line_entropy(
    line: &str,
    line_no: usize,
    matched_ranges: &[(usize, usize)],
    findings: &mut Vec<SecurityFinding>,
) {
    let line_base = line.as_ptr() as usize;
    for raw_piece in line.split(|c: char| {
        c.is_whitespace() || matches!(c, ',' | ';' | '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>')
    }) {
        let piece_len = raw_piece.len();
        if piece_len < 24 || !raw_piece.is_ascii() {
            continue;
        }
        let piece_start = raw_piece.as_ptr() as usize - line_base;
        let piece_end = piece_start + piece_len;
        if overlaps_any(piece_start, piece_end, matched_ranges) {
            continue;
        }

        // Inspect either the right-hand side of `key=val`/`key:val` or the token itself.
        let candidate_raw = match raw_piece.find(['=', ':']) {
            Some(pos)
                if !raw_piece.starts_with("http://") && !raw_piece.starts_with("https://") =>
            {
                &raw_piece[pos + 1..]
            }
            _ => raw_piece,
        };
        let candidate = candidate_raw.trim_matches(|c: char| {
            matches!(c, '"' | '\'' | '`' | '.' | ',' | ';' | ':' | '!' | '?')
        });

        if is_high_entropy_secret_candidate(candidate) {
            findings.push(SecurityFinding {
                rule_id: "SEC-025".to_string(),
                kind: SecurityFindingKind::Secret,
                severity: SecuritySeverity::Block,
                message: "High-entropy secret token candidate detected".to_string(),
                line: Some(line_no),
                redacted_match: Some(redact_token(candidate)),
            });
        }
    }
}

fn is_high_entropy_secret_candidate(token: &str) -> bool {
    let len = token.len();
    if !(24..=256).contains(&len) || !token.is_ascii() {
        return false;
    }

    // Ignore URLs, file paths, Markdown links, and placeholder templates.
    let lower = token.to_ascii_lowercase();
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("file://")
        || lower.starts_with("mailto:")
        || lower.starts_with("ssh://")
        || lower.starts_with("git@")
    {
        return false;
    }
    if is_likely_file_path(token) || is_placeholder_value(token) {
        return false;
    }

    // Ignore standard hex digests (MD5/SHA-1/SHA-256/SHA-512), UUIDs, and ULIDs.
    if is_hex_digest(token) || uuid_regex().is_match(token) || is_ulid(token) {
        return false;
    }

    // Require mixed character classes (uppercase + lowercase + digit) to avoid flagging
    // long camelCase/snake_case/kebab-case identifiers or English/Chinese prose.
    let mut has_upper = false;
    let mut has_lower = false;
    let mut has_digit = false;
    for b in token.bytes() {
        if b.is_ascii_uppercase() {
            has_upper = true;
        } else if b.is_ascii_lowercase() {
            has_lower = true;
        } else if b.is_ascii_digit() {
            has_digit = true;
        } else if !matches!(b, b'_' | b'-' | b'+' | b'/' | b'=' | b'.' | b'~') {
            return false;
        }
    }
    if !(has_upper && has_lower && has_digit) {
        return false;
    }

    let entropy = shannon_entropy(token);
    if len >= 32 {
        entropy >= 4.4
    } else {
        entropy >= 4.6
    }
}

fn is_hex_digest(s: &str) -> bool {
    matches!(s.len(), 32 | 40 | 56 | 64 | 96 | 128) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn is_ulid(s: &str) -> bool {
    if s.len() != 26 {
        return false;
    }
    // Standard Crockford base32 uppercase/digit ULID alphabet (excludes I, L, O, U).
    s.bytes().all(|b| {
        b.is_ascii_digit() || (b.is_ascii_uppercase() && !matches!(b, b'I' | b'L' | b'O' | b'U'))
    })
}

fn is_likely_file_path(s: &str) -> bool {
    let slash_count = s.bytes().filter(|&b| b == b'/' || b == b'\\').count();
    if slash_count >= 2 {
        let lower = s.to_ascii_lowercase();
        let has_common_ext = [
            ".md", ".rs", ".ts", ".tsx", ".js", ".jsx", ".py", ".go", ".json", ".toml", ".yaml",
            ".yml", ".txt", ".html", ".css", ".svg", ".png", ".jpg", ".pdf", ".sql", ".sh", ".ps1",
        ]
        .iter()
        .any(|ext| lower.ends_with(ext));
        if has_common_ext || s.starts_with("./") || s.starts_with("../") || s.starts_with('/') {
            return true;
        }
    }
    false
}

fn is_placeholder_value(val: &str) -> bool {
    let trimmed = val.trim_matches(|c: char| matches!(c, '"' | '\'' | '`'));
    if trimmed.starts_with('<') && trimmed.ends_with('>') {
        return true;
    }
    if trimmed.starts_with("${") && trimmed.ends_with('}') {
        return true;
    }
    if trimmed
        .chars()
        .all(|c| c == '*' || c == 'x' || c == 'X' || c == '.')
    {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    [
        "placeholder",
        "changeme",
        "example",
        "your_api_key",
        "your-api-key",
        "your_secret",
        "your-secret",
        "your_token",
        "replace_me",
        "replace-me",
        "dummy",
        "redacted",
        "not_a_secret",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
}

fn is_placeholder_connection_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.contains(":<password>@")
        || lower.contains(":${")
        || lower.contains(":changeme@")
        || lower.contains(":placeholder@")
}

fn overlaps_any(start: usize, end: usize, ranges: &[(usize, usize)]) -> bool {
    ranges.iter().any(|&(rs, re)| start < re && rs < end)
}

fn redact_token(raw: &str) -> String {
    let prefix_len = if raw.len() >= 12 { 4 } else { 0 };
    let prefix: String = raw.chars().take(prefix_len).collect();
    if prefix.is_empty() {
        "****".to_string()
    } else {
        format!("{prefix}****")
    }
}

fn redact_assignment(raw: &str) -> String {
    if let Some(pos) = raw.find(['=', ':']) {
        let key_part = &raw[..=pos];
        format!("{key_part}****")
    } else {
        "****".to_string()
    }
}

fn redact_connection_url(raw: &str) -> String {
    if let Some(scheme_end) = raw.find("://") {
        let scheme = &raw[..scheme_end];
        format!("{scheme}://****@****")
    } else {
        "db://****@****".to_string()
    }
}
