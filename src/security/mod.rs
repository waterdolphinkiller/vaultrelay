//! Bidirectional security gates:
//! - Outbound secret scanner (20+ regex rules + Shannon entropy)
//! - Inbound prompt-injection detector (15+ patterns) and `<untrusted_memory_data>` framing
//!
//! Owned in Phase 2 by `coder-core`.

use crate::types::{InjectionScanner, SecretScanner, SecurityFinding};

/// Default bidirectional security engine (Phase 1 stub).
#[derive(Debug, Default, Clone)]
pub struct SecurityEngine;

impl SecretScanner for SecurityEngine {
    fn scan_secrets(&self, _content: &str) -> Vec<SecurityFinding> {
        Vec::new()
    }
}

impl InjectionScanner for SecurityEngine {
    fn scan_injection(&self, _content: &str) -> Vec<SecurityFinding> {
        Vec::new()
    }
}
