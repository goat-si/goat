//! Outbound channel and connector live-secret egress hold gate.
//!
//! Scans final outbound payloads (Slack, Discord, Telegram, outbound webhooks, and email/webhook
//! connectors) against:
//! 1. Active live Vault / host secret fingerprints (`goat2_secret_redaction::live`, including raw,
//!    JSON-escaped, and percent-encoded echo forms).
//! 2. Raw private-key material markers (`-----BEGIN ... PRIVATE KEY-----`, PuTTY, age).
//! 3. High-confidence credential patterns (`goat2_secret_redaction::SecretMatchScope::HighConfidenceOnly`).
//!
//! On match, callers MUST hold before network transmission. This module logs a redacted audit
//! event (never containing raw secret bytes), records the redacted hold in a bounded in-memory
//! ledger, and produces an explicit human-review confirmation prompt.

use std::collections::VecDeque;
use std::sync::{LazyLock, Mutex};

use goat2_secret_redaction::{LiveSecretGroup, SecretMatchScope};
use sha2::{Digest, Sha256};

/// Stable non-retryable hold code emitted when an outbound payload matches a secret.
pub const ERR_OUTBOUND_SECRET_EGRESS_HELD: &str = "outbound_secret_egress_held";

const MAX_RECENT_HOLDS: usize = 256;
const MAX_AUDIT_EXCERPT_CHARS: usize = 160;

/// Raw ASCII byte markers identifying private key material even inside binary/mixed payloads.
const PRIVATE_KEY_MARKERS: &[(&str, &[u8])] = &[
    ("pem_private_key", b"-----BEGIN RSA PRIVATE KEY-----"),
    ("pem_private_key", b"-----BEGIN OPENSSH PRIVATE KEY-----"),
    ("pem_private_key", b"-----BEGIN EC PRIVATE KEY-----"),
    ("pem_private_key", b"-----BEGIN DSA PRIVATE KEY-----"),
    ("pem_private_key", b"-----BEGIN PRIVATE KEY-----"),
    ("pem_private_key", b"-----BEGIN ENCRYPTED PRIVATE KEY-----"),
    ("pem_private_key", b"-----BEGIN PGP PRIVATE KEY BLOCK-----"),
    ("putty_private_key", b"PuTTY-User-Key-File-"),
    ("age_secret_key", b"AGE-SECRET-KEY-1"),
];

/// Classification of the outbound secret hold finding (safe for logs; never carries raw secret bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EgressSecretKind {
    LiveVaultSecret,
    PrivateKeyMaterial,
    HighConfidencePattern,
}

impl EgressSecretKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LiveVaultSecret => "live_vault_secret",
            Self::PrivateKeyMaterial => "private_key_material",
            Self::HighConfidencePattern => "high_confidence_secret_pattern",
        }
    }

    const fn label(self) -> &'static str {
        match self {
            Self::LiveVaultSecret => "active live Vault secret",
            Self::PrivateKeyMaterial => "private key material",
            Self::HighConfidencePattern => "high-confidence secret pattern",
        }
    }
}

/// Structured hold emitted when an outbound message or connector payload is blocked before
/// network transmission.
///
/// Security invariant: no field ever contains raw secret bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboundEgressHold {
    pub code: &'static str,
    pub hold_id: String,
    pub surface: String,
    pub target: String,
    pub kind: EgressSecretKind,
    pub rule_id: String,
    pub byte_offset: usize,
    pub payload_sha256: String,
    pub redacted_excerpt: String,
    pub confirmation_prompt: String,
}

impl std::fmt::Display for OutboundEgressHold {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.confirmation_prompt)
    }
}

impl std::error::Error for OutboundEgressHold {}

static RECENT_HOLDS: LazyLock<Mutex<VecDeque<OutboundEgressHold>>> =
    LazyLock::new(|| Mutex::new(VecDeque::with_capacity(32)));

/// Registers an active live Vault secret value (raw, JSON-escaped, and percent-encoded variants)
/// so outbound egress scans match it until the returned guard is dropped.
pub fn register_vault_secret_fingerprint(secret: &str) -> Option<LiveSecretGroup> {
    goat2_secret_redaction::register_live_secret_variants(secret)
}

/// Fast side-effect-free check for streaming/draft pre-guards (no audit log emitted).
pub fn has_outbound_secret(payload: &[u8]) -> bool {
    detect_secret(payload).is_some()
}

/// Scans `payload` before external network transmission. On match, logs a redacted audit event,
/// records the hold in the bounded in-memory audit ring, and returns an [`OutboundEgressHold`]
/// carrying an explicit human-review confirmation prompt.
pub fn scan_outbound_egress(
    surface: &str,
    target: &str,
    payload: &[u8],
) -> Result<(), OutboundEgressHold> {
    let Some((kind, rule_id, byte_offset)) = detect_secret(payload) else {
        return Ok(());
    };
    let digest = Sha256::digest(payload);
    let mut payload_sha256 = String::with_capacity(64);
    for byte in digest {
        payload_sha256.push_str(&format!("{byte:02x}"));
    }
    let short_ref = &payload_sha256[..12];
    let hold_id = format!("ehld_{}", &payload_sha256[..16]);
    let safe_surface = goat2_secret_redaction::redact_text(surface);
    let safe_target = goat2_secret_redaction::redact_text(target);
    let lossy = String::from_utf8_lossy(payload);
    let redacted_full = goat2_secret_redaction::redact_text(lossy.trim());
    let mut redacted_excerpt: String = redacted_full
        .chars()
        .take(MAX_AUDIT_EXCERPT_CHARS)
        .collect();
    if redacted_full.chars().count() > MAX_AUDIT_EXCERPT_CHARS {
        redacted_excerpt.push('…');
    }
    let confirmation_prompt = format!(
        "Outbound {safe_surface} delivery held before transmission ({ERR_OUTBOUND_SECRET_EGRESS_HELD}: {} `{rule_id}`, ref `{short_ref}`). Review the redacted audit entry and explicitly confirm in GOAT before sending.",
        kind.label()
    );
    let hold = OutboundEgressHold {
        code: ERR_OUTBOUND_SECRET_EGRESS_HELD,
        hold_id,
        surface: safe_surface,
        target: safe_target,
        kind,
        rule_id: rule_id.to_owned(),
        byte_offset,
        payload_sha256,
        redacted_excerpt,
        confirmation_prompt,
    };
    tracing::warn!(
        target: "goat2.security.egress_hold",
        event = ERR_OUTBOUND_SECRET_EGRESS_HELD,
        hold_id = %hold.hold_id,
        surface = %hold.surface,
        target_id = %hold.target,
        kind = hold.kind.as_str(),
        rule_id = %hold.rule_id,
        byte_offset = hold.byte_offset,
        payload_sha256 = %hold.payload_sha256,
        redacted_excerpt = %hold.redacted_excerpt,
        "Outbound payload held before network transmission pending explicit human review"
    );
    let mut ring = RECENT_HOLDS.lock().unwrap_or_else(|p| p.into_inner());
    if ring.len() >= MAX_RECENT_HOLDS {
        ring.pop_front();
    }
    ring.push_back(hold.clone());
    Err(hold)
}

/// Returns a snapshot of recent redacted egress holds (newest last).
pub fn recent_egress_holds() -> Vec<OutboundEgressHold> {
    RECENT_HOLDS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .iter()
        .cloned()
        .collect()
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn detect_secret(payload: &[u8]) -> Option<(EgressSecretKind, &'static str, usize)> {
    if payload.is_empty() {
        return None;
    }
    if let Some(off) = goat2_secret_redaction::find_first_live_secret_offset(payload) {
        return Some((EgressSecretKind::LiveVaultSecret, "live_vault_secret", off));
    }
    for &(pattern, marker) in PRIVATE_KEY_MARKERS {
        if let Some(off) = find_subslice(payload, marker) {
            return Some((EgressSecretKind::PrivateKeyMaterial, pattern, off));
        }
    }
    let lossy = String::from_utf8_lossy(payload);
    if let Some(hit) = goat2_secret_redaction::find_first_secret_match(
        &lossy,
        SecretMatchScope::HighConfidenceOnly,
    ) {
        return Some((
            EgressSecretKind::HighConfidencePattern,
            hit.rule_id,
            hit.start,
        ));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holds_live_vault_secrets_and_high_confidence_patterns_without_echoing_secret_bytes() {
        let canary = "vault-egress-canary-9a8b7c6d";
        let _guard = register_vault_secret_fingerprint(canary).unwrap();
        let payload = format!("deploy status ok: token={canary} end");
        let hold = scan_outbound_egress("slack", "conn-1/outbox-1", payload.as_bytes())
            .expect_err("live vault secret must be held");
        assert_eq!(hold.code, ERR_OUTBOUND_SECRET_EGRESS_HELD);
        assert_eq!(hold.kind, EgressSecretKind::LiveVaultSecret);
        assert!(!hold.confirmation_prompt.contains(canary));
        assert!(!hold.redacted_excerpt.contains(canary));
        assert!(hold.confirmation_prompt.contains("confirm in GOAT"));
        assert!(
            recent_egress_holds()
                .iter()
                .any(|h| h.hold_id == hold.hold_id && !h.redacted_excerpt.contains(canary))
        );

        let gh_token = format!("ghp_{}", "A1b2C3d4E5".repeat(4));
        let hold_pat = scan_outbound_egress("outbound_webhook", "dlv_1", gh_token.as_bytes())
            .expect_err("high-confidence pattern must be held");
        assert_eq!(hold_pat.kind, EgressSecretKind::HighConfidencePattern);
        assert!(!hold_pat.confirmation_prompt.contains(&gh_token));
        assert!(!hold_pat.redacted_excerpt.contains(&gh_token));

        assert!(
            scan_outbound_egress(
                "discord",
                "conn-2/outbox-2",
                b"Build passed on commit 926123a41db899da8841f7dc9f732b7680381e9d."
            )
            .is_ok(),
            "benign messages and git SHAs must pass"
        );
    }
}
