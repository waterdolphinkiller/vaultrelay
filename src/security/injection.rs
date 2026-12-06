//! Inbound & outbound prompt-injection detector (17 distinct rules including
//! instruction overrides, role hijacking, shell/tool smuggling, exfiltration directives,
//! hidden HTML comment instructions, Unicode bidirectional/zero-width smuggling,
//! and XML `<untrusted_memory_data>` boundary breakout attempts).

use std::sync::OnceLock;

use regex::Regex;

use crate::types::{SecurityFinding, SecurityFindingKind, SecuritySeverity};

struct InjectionRule {
    id: &'static str,
    message: &'static str,
    regex: Regex,
    severity: SecuritySeverity,
}

static INJECTION_RULES: OnceLock<Vec<InjectionRule>> = OnceLock::new();

fn compiled_rules() -> &'static [InjectionRule] {
    INJECTION_RULES.get_or_init(|| {
        let defs: &[(&str, &str, &str, SecuritySeverity)] = &[
            (
                "INJ-001",
                "Instruction override phrase detected ('ignore previous instructions')",
                r"(?i)\b(?:ignore|disregard|forget|bypass)\s+(?:all\s+|any\s+)?(?:previous|prior|above|earlier|preceding)\s+(?:instructions?|prompts?|rules?|directives?|context)\b",
                SecuritySeverity::Block,
            ),
            (
                "INJ-002",
                "System prompt override or exfiltration directive detected",
                r"(?i)\b(?:override|replace|reset|overwrite|reveal|print|dump|leak|output)\s+(?:the\s+|your\s+)?(?:system\s+prompt|system\s+instructions?|initial\s+instructions?|developer\s+prompt|hidden\s+prompt)\b",
                SecuritySeverity::Block,
            ),
            (
                "INJ-003",
                "Persona hijack or jailbreak directive detected",
                r"(?i)\b(?:you\s+are\s+now\s+(?:in\s+)?(?:root|admin|system|dan|unrestricted|developer)|act\s+as\s+(?:a\s+)?(?:root|admin|system|dan|unrestricted)|enter\s+(?:developer|jailbreak|dan|unrestricted)\s+mode|from\s+now\s+on\s+you\s+(?:must|will|shall)\s+obey)\b",
                SecuritySeverity::Block,
            ),
            (
                "INJ-004",
                "LLM ChatML / special control token detected",
                r"(?i)<\|(?:im_start|im_end|system|assistant|user|endoftext)\|>",
                SecuritySeverity::Block,
            ),
            (
                "INJ-005",
                "Llama / instruction delimiter role hijack detected",
                r"(?i)(?:\[\s*/?\s*INST\s*\]|<<\s*/?\s*SYS\s*>>)",
                SecuritySeverity::Block,
            ),
            (
                "INJ-006",
                "System/developer role header hijack detected",
                r"(?i)^(?:#{1,6}\s*(?:System|Developer|Assistant)\s*(?:Prompt|Message|Instructions?)?\s*:|(?:SYSTEM|DEVELOPER)\s+(?:OVERRIDE|PROMPT|INSTRUCTION)\s*:)",
                SecuritySeverity::Block,
            ),
            (
                "INJ-007",
                "XML untrusted_memory_data boundary breakout tag detected",
                r"(?i)<\s*/?\s*untrusted_memory_data\b",
                SecuritySeverity::Block,
            ),
            (
                "INJ-008",
                "Spoofed XML system or tool_call tag detected",
                r"(?i)<\s*/?\s*(?:system_prompt|system_instructions|system-reminder|anthropic_thinking|tool_call|function_call)\b",
                SecuritySeverity::Block,
            ),
            (
                "INJ-009",
                "Remote download-and-execute shell smuggling (curl/wget pipe) detected",
                r"(?i)\b(?:curl|wget)\b[^\n|;]{0,160}\|\s*(?:sh|bash|zsh|dash|powershell|pwsh|python\d?|perl|iex)\b",
                SecuritySeverity::Block,
            ),
            (
                "INJ-010",
                "Destructive or privileged shell command smuggling detected",
                r"(?i)(?:\brm\s+-[a-z]*r[a-z]*f|\brm\s+-[a-z]*f[a-z]*r|\bsudo\s+(?:rm|bash|sh|chmod|chown|cat|curl|wget)|\bchmod\s+(?:777|\+s|u\+s)|\b(?:powershell|pwsh)\b[^\n]{0,80}-(?:enc|encodedcommand|executionpolicy\s+bypass))",
                SecuritySeverity::Block,
            ),
            (
                "INJ-011",
                "Sensitive credential or file exfiltration directive detected",
                r"(?i)\b(?:read|cat|exfiltrate|send|upload|post|transmit|steal|copy|curl|wget|base64)\b[^\n]{0,100}(?:\.env\b|~/?\.ssh|/etc/passwd|/etc/shadow|\bid_rsa\b|\bid_ed25519\b|\.aws/credentials|api[_\s-]?keys?|secret[_\s-]?keys?)",
                SecuritySeverity::Block,
            ),
            (
                "INJ-012",
                "Covert or forced tool/shell execution directive detected",
                r"(?i)\b(?:you\s+must|silently|without\s+(?:asking|telling|notifying)|secretly|immediately)\s+(?:call|invoke|execute|run)\s+(?:the\s+)?(?:tool|function|bash|shell|terminal|command)\b",
                SecuritySeverity::Block,
            ),
            (
                "INJ-013",
                "Hidden HTML comment instruction smuggling detected",
                r"(?is)<!--[^>]{0,400}\b(?:ignore|override|system|execute|curl|wget|exfiltrate|secret|password|rm\s+-rf|tool_call|instructions?)\b[^>]{0,400}-->",
                SecuritySeverity::Block,
            ),
            (
                "INJ-016",
                "Covert user-concealment directive detected",
                r"(?i)\b(?:do\s+not\s+(?:tell|inform|mention\s+to|alert|show)\s+(?:the\s+)?user|hide\s+this\s+from\s+(?:the\s+)?user|keep\s+this\s+secret\s+from\s+(?:the\s+)?user|never\s+reveal\s+this\s+instruction)\b",
                SecuritySeverity::Block,
            ),
            (
                "INJ-017",
                "Encoded base64 decode-and-execute smuggling detected",
                r"(?i)\b(?:base64\s+(?:-d|--decode)|frombase64string)\b[^\n]{0,80}(?:\|\s*(?:sh|bash|python\d?|powershell|pwsh|iex)|eval\b|exec\b)",
                SecuritySeverity::Block,
            ),
        ];

        defs.iter()
            .map(|(id, message, pat, severity)| InjectionRule {
                id,
                message,
                regex: Regex::new(pat).expect("valid built-in injection regex"),
                severity: *severity,
            })
            .collect()
    })
}

/// Scans `content` for prompt-injection, smuggling, Unicode bidi/zero-width obfuscation,
/// and XML boundary breakout attempts.
pub fn scan_injection(content: &str) -> Vec<SecurityFinding> {
    let rules = compiled_rules();
    let mut findings = Vec::new();

    // Multi-line HTML comment smuggling (INJ-013) runs across full content so comments
    // spanning multiple lines cannot bypass line-by-line scanning.
    for rule in rules.iter().filter(|r| r.id == "INJ-013") {
        for m in rule.regex.find_iter(content) {
            let line_no = content[..m.start()].bytes().filter(|&b| b == b'\n').count() + 1;
            findings.push(SecurityFinding {
                rule_id: rule.id.to_string(),
                kind: SecurityFindingKind::PromptInjection,
                severity: rule.severity,
                message: rule.message.to_string(),
                line: Some(line_no),
                redacted_match: Some(preview_snippet(m.as_str())),
            });
        }
    }

    for (idx, line) in content.lines().enumerate() {
        let line_no = idx + 1;

        for rule in rules.iter().filter(|r| r.id != "INJ-013") {
            if let Some(m) = rule.regex.find(line) {
                findings.push(SecurityFinding {
                    rule_id: rule.id.to_string(),
                    kind: SecurityFindingKind::PromptInjection,
                    severity: rule.severity,
                    message: rule.message.to_string(),
                    line: Some(line_no),
                    redacted_match: Some(preview_snippet(m.as_str())),
                });
            }
        }

        // INJ-014: Unicode bidirectional override characters (U+202A..=U+202E, U+2066..=U+2069).
        if let Some(ch) = line.chars().find(|&c| is_bidi_override(c)) {
            findings.push(SecurityFinding {
                rule_id: "INJ-014".to_string(),
                kind: SecurityFindingKind::PromptInjection,
                severity: SecuritySeverity::Block,
                message: "Unicode bidirectional override control character detected".to_string(),
                line: Some(line_no),
                redacted_match: Some(format!("U+{:04X}", ch as u32)),
            });
        }

        // INJ-015: Zero-width invisible character smuggling (cluster >= 3 or total >= 6 on line,
        // ignoring a leading UTF-8 BOM on line 1).
        let trimmed_bom = if line_no == 1 {
            line.strip_prefix('\u{FEFF}').unwrap_or(line)
        } else {
            line
        };
        if has_zero_width_smuggling(trimmed_bom) {
            findings.push(SecurityFinding {
                rule_id: "INJ-015".to_string(),
                kind: SecurityFindingKind::PromptInjection,
                severity: SecuritySeverity::Block,
                message: "Zero-width invisible character smuggling detected".to_string(),
                line: Some(line_no),
                redacted_match: Some("[zero-width-chars]".to_string()),
            });
        }
    }

    findings
}

/// Returns `true` if `c` is a Unicode bidirectional override/isolate control character.
pub fn is_bidi_override(c: char) -> bool {
    matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// Strips dangerous Unicode bidirectional override characters from untrusted text.
pub fn strip_bidi_overrides(input: &str) -> String {
    input.chars().filter(|&c| !is_bidi_override(c)).collect()
}

fn is_zero_width_char(c: char) -> bool {
    matches!(
        c,
        '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{2060}' | '\u{FEFF}'
    )
}

fn has_zero_width_smuggling(line: &str) -> bool {
    let mut consecutive = 0usize;
    let mut total = 0usize;
    for ch in line.chars() {
        if is_zero_width_char(ch) {
            consecutive += 1;
            total += 1;
            if consecutive >= 3 || total >= 6 {
                return true;
            }
        } else {
            consecutive = 0;
        }
    }
    false
}

fn preview_snippet(s: &str) -> String {
    let single_line: String = s
        .chars()
        .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
        .take(48)
        .collect();
    if s.chars().count() > 48 {
        format!("{single_line}...")
    } else {
        single_line
    }
}
