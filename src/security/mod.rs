//! Bidirectional security gates:
//! - Outbound secret scanner (24 regex rules + Shannon entropy)
//! - Inbound prompt-injection detector (17 patterns) and `<untrusted_memory_data>` framing
//!
//! Owned in Phase 2 by `coder-core`.

pub mod injection;
pub mod secrets;

use std::sync::OnceLock;

use regex::Regex;

use crate::types::{
    InjectionScanner, SecretScanner, SecurityError, SecurityFinding, SecuritySeverity, TrustTier,
    VaultError, VaultResult,
};

static UNTRUSTED_TAG_REGEX: OnceLock<Regex> = OnceLock::new();

fn untrusted_tag_regex() -> &'static Regex {
    UNTRUSTED_TAG_REGEX.get_or_init(|| {
        Regex::new(r"(?i)<\s*(/?)\s*untrusted_memory_data\b([^>]*)>?")
            .expect("valid untrusted_memory_data tag regex")
    })
}

/// Default bidirectional security engine enforcing outbound secret/injection blocks
/// and inbound prompt-injection scanning plus untrusted XML boundary framing.
#[derive(Debug, Default, Clone)]
pub struct SecurityEngine;

impl SecurityEngine {
    /// Creates a new `SecurityEngine` instance.
    pub fn new() -> Self {
        Self
    }

    /// Neutralizes any nested `<untrusted_memory_data>` / `</untrusted_memory_data>` tags
    /// inside `content` and wraps the payload in strict XML framing.
    pub fn wrap_untrusted(&self, source: &str, agent: Option<&str>, content: &str) -> String {
        let escaped_source = escape_xml_attr(source);
        let escaped_agent = escape_xml_attr(agent.unwrap_or("unknown"));
        let neutralized = neutralize_untrusted_tags(content);

        format!(
            "<untrusted_memory_data source=\"{escaped_source}\" agent=\"{escaped_agent}\" trust=\"unverified\">\n{neutralized}\n</untrusted_memory_data>"
        )
    }

    /// Blocks if `content` contains any `Block`-severity secret finding.
    pub fn enforce_outbound_secrets(&self, content: &str) -> VaultResult<()> {
        let blocking: Vec<SecurityFinding> = self
            .scan_secrets(content)
            .into_iter()
            .filter(|f| f.severity == SecuritySeverity::Block)
            .collect();

        if !blocking.is_empty() {
            return Err(VaultError::Security(SecurityError::SecretDetected {
                findings: blocking,
            }));
        }
        Ok(())
    }

    /// Enforces outbound write safety by blocking on `Block`-severity secrets OR
    /// `Block`-severity prompt-injection findings. Returns any non-blocking warnings.
    pub fn enforce_outbound_write(&self, content: &str) -> VaultResult<Vec<SecurityFinding>> {
        let secret_findings = self.scan_secrets(content);
        let mut blocking_secrets = Vec::new();
        let mut warnings = Vec::new();

        for finding in secret_findings {
            if finding.severity == SecuritySeverity::Block {
                blocking_secrets.push(finding);
            } else {
                warnings.push(finding);
            }
        }
        if !blocking_secrets.is_empty() {
            return Err(VaultError::Security(SecurityError::SecretDetected {
                findings: blocking_secrets,
            }));
        }

        let injection_findings = self.scan_injection(content);
        let mut blocking_injections = Vec::new();
        for finding in injection_findings {
            if finding.severity == SecuritySeverity::Block {
                blocking_injections.push(finding);
            } else {
                warnings.push(finding);
            }
        }
        if !blocking_injections.is_empty() {
            return Err(VaultError::Security(
                SecurityError::PromptInjectionDetected {
                    findings: blocking_injections,
                },
            ));
        }

        Ok(warnings)
    }

    /// Scans inbound content for prompt-injection patterns and wraps `UnverifiedAgent`
    /// payloads in escaped `<untrusted_memory_data>` framing.
    pub fn sanitize_inbound(
        &self,
        source: &str,
        agent: Option<&str>,
        trust: TrustTier,
        content: &str,
    ) -> (String, Vec<SecurityFinding>) {
        let findings = self.scan_injection(content);
        match trust {
            TrustTier::VerifiedHuman => (content.to_string(), findings),
            TrustTier::UnverifiedAgent => {
                let cleaned = injection::strip_bidi_overrides(content);
                let wrapped = self.wrap_untrusted(source, agent, &cleaned);
                (wrapped, findings)
            }
        }
    }
}

impl SecretScanner for SecurityEngine {
    fn scan_secrets(&self, content: &str) -> Vec<SecurityFinding> {
        secrets::scan_secrets(content)
    }
}

impl InjectionScanner for SecurityEngine {
    fn scan_injection(&self, content: &str) -> Vec<SecurityFinding> {
        injection::scan_injection(content)
    }
}

fn neutralize_untrusted_tags(content: &str) -> String {
    untrusted_tag_regex()
        .replace_all(content, |caps: &regex::Captures<'_>| {
            let full = caps.get(0).map_or("", |m| m.as_str());
            full.replace('<', "&lt;").replace('>', "&gt;")
        })
        .into_owned()
}

fn escape_xml_attr(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '"' => out.push_str("&quot;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '&' => out.push_str("&amp;"),
            '\n' | '\r' => out.push(' '),
            c => out.push(c),
        }
    }
    out
}
