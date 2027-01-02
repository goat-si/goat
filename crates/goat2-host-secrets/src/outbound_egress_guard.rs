//! Outbound channel and connector live-secret egress hold gate.
//!
//! Scans final outbound payloads (Slack, Discord, Telegram, outbound webhooks, declarative
//! connectors, and hosted MCP tool calls) against:
//! 1. Active live Vault / host secret fingerprints (`goat2_secret_redaction::live`, persisted in a
//!    process-wide per-vault-directory registry so short-lived `ManagedSecretsVault` handles keep
//!    unlocked secrets protected until locked/revoked).
//! 2. Raw private-key material markers (`-----BEGIN ... PRIVATE KEY-----`, PuTTY, age).
//! 3. High-confidence credential patterns (`goat2_secret_redaction::SecretMatchScope::HighConfidenceOnly`).
//!
//! Security invariants:
//! - On match, callers MUST hold before network transmission unless a single-use human-review
//!   confirmation receipt bound to `(surface, target, payload_hmac)` is consumed.
//! - Audit logs and [`OutboundEgressHold`] NEVER carry raw or partially-redacted payload excerpts
//!   (preventing unredacted age/PuTTY key leakage) and use a process-random keyed HMAC-SHA256
//!   instead of an unsalted hash.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use goat2_secret_redaction::{LiveSecretGroup, SecretMatchScope};
use hmac::{Hmac, Mac};
use sha2::Sha256;

/// Stable non-retryable hold code emitted when an outbound payload matches a secret.
pub const ERR_OUTBOUND_SECRET_EGRESS_HELD: &str = "outbound_secret_egress_held";

const MAX_RECENT_HOLDS: usize = 256;
const MAX_PENDING_RECEIPTS: usize = 256;
const CONFIRMATION_RECEIPT_TTL: Duration = Duration::from_secs(5 * 60);
const MIN_STREAM_HOLD_BACK_BYTES: usize = 64;

type HmacSha256 = Hmac<Sha256>;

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

/// Classification of the outbound secret hold finding (strictly value-free).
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

/// Human-review lifecycle status for a held outbound payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EgressHoldStatus {
    PendingHumanReview,
    ApprovedOnce,
    Discarded,
}

/// Structured hold emitted when an outbound message or connector payload is blocked before
/// network transmission.
///
/// Security invariant: no field ever carries raw or excerpted payload/secret bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboundEgressHold {
    pub code: &'static str,
    pub hold_id: String,
    pub surface: String,
    pub target: String,
    pub kind: EgressSecretKind,
    pub rule_id: String,
    pub byte_offset: usize,
    /// Keyed HMAC-SHA256 fingerprint of the held payload (process-random key; prevents offline guessing).
    pub payload_hmac: String,
    pub status: EgressHoldStatus,
    pub confirmation_prompt: String,
}

impl std::fmt::Display for OutboundEgressHold {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.confirmation_prompt)
    }
}

impl std::error::Error for OutboundEgressHold {}

struct ConfirmationReceipt {
    surface: String,
    target: String,
    payload_hmac: String,
    expires_at: Instant,
}

#[derive(Default)]
struct HoldLedger {
    recent: VecDeque<OutboundEgressHold>,
    receipts: VecDeque<ConfirmationReceipt>,
}

type EgressHoldObserver = Arc<dyn Fn(&OutboundEgressHold) + Send + Sync>;
type VaultFingerprintMap = HashMap<PathBuf, HashMap<String, Vec<LiveSecretGroup>>>;

static HMAC_KEY: LazyLock<[u8; 32]> = LazyLock::new(rand::random);
static HOLD_LEDGER: LazyLock<Mutex<HoldLedger>> =
    LazyLock::new(|| Mutex::new(HoldLedger::default()));
static HOLD_OBSERVERS: LazyLock<Mutex<Vec<(u64, EgressHoldObserver)>>> =
    LazyLock::new(|| Mutex::new(Vec::new()));
static NEXT_OBSERVER_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
static VAULT_LIVE_FINGERPRINTS: LazyLock<Mutex<VaultFingerprintMap>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Guard that unregisters an egress hold observer when dropped.
pub struct EgressHoldObserverGuard(u64);

impl Drop for EgressHoldObserverGuard {
    fn drop(&mut self) {
        HOLD_OBSERVERS
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .retain(|(id, _)| *id != self.0);
    }
}

/// Registers an observer notified whenever an outbound payload is held pending explicit human
/// review (used by the host runtime to open a durable GOAT approval request bound to the hold's
/// `hold_id` / `payload_hmac`). Unregisters automatically when the returned guard is dropped.
pub fn register_egress_hold_observer(observer: EgressHoldObserver) -> EgressHoldObserverGuard {
    let id = NEXT_OBSERVER_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    HOLD_OBSERVERS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .push((id, observer));
    EgressHoldObserverGuard(id)
}

fn canonical_vault_dir(dir: &Path) -> PathBuf {
    std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf())
}

fn keyed_payload_hmac(payload: &[u8]) -> String {
    let mut mac = <HmacSha256 as Mac>::new_from_slice(&*HMAC_KEY).expect("32-byte HMAC key");
    mac.update(payload);
    let bytes = mac.finalize().into_bytes();
    let mut out = String::with_capacity(64);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// Registers an active live Vault secret value (raw, JSON-escaped, and percent-encoded variants)
/// so outbound egress scans match it until the returned guard is dropped.
pub fn register_vault_secret_fingerprint(secret: &str) -> Option<LiveSecretGroup> {
    goat2_secret_redaction::register_live_secret_variants(secret)
}

/// Syncs one or more active secret values for `(dir, entry_id)` in the process-wide Vault live
/// fingerprint registry so short-lived `ManagedSecretsVault` handles keep secrets protected across
/// handle drops until rotated, revoked, or locked.
pub fn sync_vault_entry_fingerprints(dir: &Path, entry_id: &str, secrets: &[&str]) {
    let key = canonical_vault_dir(dir);
    let groups: Vec<LiveSecretGroup> = secrets
        .iter()
        .filter_map(|s| register_vault_secret_fingerprint(s))
        .collect();
    let mut registry = VAULT_LIVE_FINGERPRINTS
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    if groups.is_empty() {
        if let Some(entries) = registry.get_mut(&key) {
            entries.remove(entry_id);
        }
    } else {
        registry
            .entry(key)
            .or_default()
            .insert(entry_id.to_owned(), groups);
    }
}

/// Removes an entry's active fingerprints from the process-wide registry (on revoke/delete).
pub fn remove_vault_entry_fingerprint(dir: &Path, entry_id: &str) {
    let key = canonical_vault_dir(dir);
    let mut registry = VAULT_LIVE_FINGERPRINTS
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    if let Some(entries) = registry.get_mut(&key) {
        entries.remove(entry_id);
    }
}

/// Clears all active fingerprints for a Vault directory (on lock).
pub fn clear_vault_dir_fingerprints(dir: &Path) {
    let key = canonical_vault_dir(dir);
    VAULT_LIVE_FINGERPRINTS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .remove(&key);
}

/// Fast side-effect-free check for streaming/draft pre-guards (no audit log emitted).
pub fn has_outbound_secret(payload: &[u8]) -> bool {
    detect_secret(payload).is_some()
}

const STREAM_SECRET_PREFIXES: &[&str] = &[
    "-----BEGIN",
    "PuTTY-User-Key-File-",
    "AGE-SECRET-KEY-1",
    "ghp_",
    "gho_",
    "ghu_",
    "ghs_",
    "ghr_",
    "github_pat_",
    "sk-",
    "sk_live_",
    "sk_test_",
    "rk_live_",
    "rk_test_",
    "xoxb-",
    "xoxp-",
    "xoxa-",
    "xoxr-",
    "xoxs-",
    "xapp-",
    "AKIA",
    "ASIA",
    "AIza",
    "ya29.",
    "glpat-",
    "npm_",
    "pypi-",
    "hf_",
    "eyJ",
    "Bearer ",
    "Basic ",
    "SG.",
    "AC",
    "SK",
    "whsec_",
];

fn trailing_secret_prefix_start(text: &str) -> Option<usize> {
    let window_start =
        floor_char_boundary(text, text.len().saturating_sub(MIN_STREAM_HOLD_BACK_BYTES));
    let tail = &text[window_start..];
    let mut best: Option<usize> = None;
    for (rel, ch) in tail.char_indices() {
        let abs = window_start + rel;
        let at_boundary = abs == 0
            || text[..abs].chars().next_back().is_some_and(|c| {
                c.is_whitespace()
                    || matches!(
                        c,
                        '=' | ':' | '"' | '\'' | '(' | '{' | '[' | '<' | ',' | ';' | '/'
                    )
            });
        if !at_boundary || ch.is_whitespace() {
            continue;
        }
        let candidate = &text[abs..];
        let could_be_secret = STREAM_SECRET_PREFIXES.iter().any(|prefix| {
            candidate.starts_with(prefix) || (candidate.len() >= 2 && prefix.starts_with(candidate))
        });
        if could_be_secret {
            best = Some(best.map_or(abs, |prev| prev.min(abs)));
            break;
        }
    }
    best
}

fn floor_char_boundary(text: &str, mut idx: usize) -> usize {
    idx = idx.min(text.len());
    while idx > 0 && !text.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

/// Returns the longest UTF-8 char-boundary prefix of `text` safe to stream before end-of-stream.
///
/// Holds back:
/// - any trailing token/suffix that could be the prefix of a high-confidence credential or
///   private-key marker (e.g. `ghp_`, `sk-`, `-----BEGIN`, `AGE-SECRET-KEY-1`, `PuTTY-...`), AND
/// - a full `max_live_secret_len()` lookbehind window whenever live Vault secrets are registered,
///   so no secret can leak across two stream flushes before `detect_secret` sees it in full.
pub fn safe_stream_prefix_len(text: &str) -> usize {
    if has_outbound_secret(text.as_bytes()) {
        return 0;
    }
    let mut end = text.len();
    let live_hold_back = goat2_secret_redaction::max_live_secret_len();
    if live_hold_back > 0 {
        end = end.min(text.len().saturating_sub(live_hold_back));
    }
    if let Some(prefix_start) = trailing_secret_prefix_start(text) {
        end = end.min(prefix_start);
    }
    floor_char_boundary(text, end)
}

/// Scans `payload` before external network transmission.
///
/// - If an unexpired single-use human-review confirmation receipt matches `(surface, target,
///   payload_hmac)`, consumes it atomically and allows that exact payload once.
/// - Otherwise, on match: logs a strictly value-free redacted audit event, records a pending
///   human-review hold in the hold ledger, and returns `Err(OutboundEgressHold)` with an explicit
///   human-review confirmation prompt.
pub fn scan_outbound_egress(
    surface: &str,
    target: &str,
    payload: &[u8],
) -> Result<(), Box<OutboundEgressHold>> {
    let Some((kind, rule_id, byte_offset)) = detect_secret(payload) else {
        return Ok(());
    };
    let safe_surface = goat2_secret_redaction::redact_text(surface);
    let safe_target = goat2_secret_redaction::redact_text(target);
    let payload_hmac = keyed_payload_hmac(payload);
    let now = Instant::now();

    {
        let mut ledger = HOLD_LEDGER.lock().unwrap_or_else(|p| p.into_inner());
        ledger.receipts.retain(|r| r.expires_at > now);
        if let Some(pos) = ledger.receipts.iter().position(|r| {
            r.surface == safe_surface && r.target == safe_target && r.payload_hmac == payload_hmac
        }) {
            ledger.receipts.remove(pos);
            tracing::warn!(
                target: "goat2.security.egress_hold",
                event = "outbound_secret_egress_confirmed_once",
                surface = %safe_surface,
                target_id = %safe_target,
                kind = kind.as_str(),
                rule_id = %rule_id,
                payload_hmac = %payload_hmac,
                "Outbound payload released once via explicit human-review confirmation receipt"
            );
            return Ok(());
        }
    }

    let short_ref = &payload_hmac[..12];
    let hold_id = format!("ehld_{}", &payload_hmac[..16]);
    let confirmation_prompt = format!(
        "Outbound {safe_surface} delivery held before transmission ({ERR_OUTBOUND_SECRET_EGRESS_HELD}: {} `{rule_id}`, hold `{hold_id}`, ref `{short_ref}`). Review the audit entry and explicitly confirm or discard in GOAT before sending.",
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
        payload_hmac,
        status: EgressHoldStatus::PendingHumanReview,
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
        payload_hmac = %hold.payload_hmac,
        "Outbound payload held before network transmission pending explicit human review"
    );
    {
        let mut ledger = HOLD_LEDGER.lock().unwrap_or_else(|p| p.into_inner());
        if ledger.recent.len() >= MAX_RECENT_HOLDS {
            ledger.recent.pop_front();
        }
        ledger.recent.push_back(hold.clone());
    }
    let observers: Vec<EgressHoldObserver> = HOLD_OBSERVERS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .iter()
        .map(|(_, obs)| obs.clone())
        .collect();
    for observer in observers {
        observer(&hold);
    }
    Err(Box::new(hold))
}

/// Returns a snapshot of recent value-free egress holds (newest last).
pub fn recent_egress_holds() -> Vec<OutboundEgressHold> {
    HOLD_LEDGER
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .recent
        .iter()
        .cloned()
        .collect()
}

/// Lists holds currently awaiting explicit human review.
pub fn list_pending_egress_holds() -> Vec<OutboundEgressHold> {
    HOLD_LEDGER
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .recent
        .iter()
        .filter(|h| h.status == EgressHoldStatus::PendingHumanReview)
        .cloned()
        .collect()
}

/// Records an explicit human review decision (`approve = true` issues a single-use receipt bound
/// to `(surface, target, payload_hmac)`; `approve = false` discards the hold).
pub fn decide_egress_hold(hold_id: &str, approve: bool) -> Option<EgressHoldStatus> {
    let mut ledger = HOLD_LEDGER.lock().unwrap_or_else(|p| p.into_inner());
    let now = Instant::now();
    ledger.receipts.retain(|r| r.expires_at > now);
    let entry = ledger
        .recent
        .iter_mut()
        .rev()
        .find(|h| h.hold_id == hold_id && h.status == EgressHoldStatus::PendingHumanReview)?;
    let (surface, target, payload_hmac) = (
        entry.surface.clone(),
        entry.target.clone(),
        entry.payload_hmac.clone(),
    );
    if approve {
        entry.status = EgressHoldStatus::ApprovedOnce;
        if ledger.receipts.len() >= MAX_PENDING_RECEIPTS {
            ledger.receipts.pop_front();
        }
        ledger.receipts.push_back(ConfirmationReceipt {
            surface,
            target,
            payload_hmac,
            expires_at: now + CONFIRMATION_RECEIPT_TTL,
        });
        Some(EgressHoldStatus::ApprovedOnce)
    } else {
        entry.status = EgressHoldStatus::Discarded;
        ledger.receipts.retain(|r| r.payload_hmac != payload_hmac);
        Some(EgressHoldStatus::Discarded)
    }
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
    use crate::keyring::VaultBackend;
    use crate::vault::{CreateManagedSecretInput, ManagedSecretsVault};
    use goat2_contracts::{HostSecret, SecretPlaintext, SecretScope};

    #[test]
    fn holds_vault_secrets_after_handle_drop_key_markers_and_supports_one_shot_human_confirm() {
        let dir = tempfile::tempdir().unwrap();
        let canary = "correct-horse-vault-canary-8899";
        let open_vault = |ts: i64| {
            ManagedSecretsVault::open_with_backend(
                dir.path(),
                Arc::new(move || ts),
                VaultBackend::EnvKey(HostSecret::new([7; 32])),
            )
            .unwrap()
        };
        let id = {
            let vault = open_vault(1_700_000_000_000);
            vault
                .create(CreateManagedSecretInput {
                    name: "prod_api_key".into(),
                    scope: SecretScope::Global,
                    domain: None,
                    description: None,
                    value: SecretPlaintext::new(canary),
                })
                .unwrap()
                .id
        };
        // Vault handle is dropped; process-wide registry must STILL hold the secret!
        let payload = format!("deploy status ok: {canary}");
        let hold = scan_outbound_egress("slack", "conn-1/obx-1", payload.as_bytes()).unwrap_err();
        assert_eq!(hold.code, ERR_OUTBOUND_SECRET_EGRESS_HELD);
        assert_eq!(hold.kind, EgressSecretKind::LiveVaultSecret);
        assert!(!format!("{hold:?}").contains(canary));
        assert!(
            hold.confirmation_prompt
                .contains("confirm or discard in GOAT")
        );
        assert!(
            list_pending_egress_holds()
                .iter()
                .any(|h| h.hold_id == hold.hold_id)
        );

        // Explicit human approval issues a single-use payload-bound receipt.
        assert_eq!(
            decide_egress_hold(&hold.hold_id, true),
            Some(EgressHoldStatus::ApprovedOnce)
        );
        assert!(scan_outbound_egress("slack", "conn-1/obx-1", payload.as_bytes()).is_ok());
        // Single-use: a second send without fresh confirmation is held again.
        assert!(scan_outbound_egress("slack", "conn-1/obx-1", payload.as_bytes()).is_err());

        // Revoking removes the live fingerprint cleanly.
        {
            let vault = open_vault(1_700_000_000_001);
            vault.revoke(&id).unwrap();
        }
        assert!(scan_outbound_egress("slack", "conn-1/obx-2", payload.as_bytes()).is_ok());

        // Raw age and PuTTY private keys must be held with ZERO key bytes in hold/ledger.
        for (marker, raw) in [
            (
                "age_secret_key",
                "AGE-SECRET-KEY-1QQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQ",
            ),
            (
                "putty_private_key",
                "PuTTY-User-Key-File-2: ssh-rsa\nPrivate-Lines: 1\nSECRETBODY12345",
            ),
            (
                "pem_private_key",
                "-----BEGIN OPENSSH PRIVATE KEY-----\nTOPSECRETKEYBYTES",
            ),
        ] {
            let h = scan_outbound_egress("discord", "c1/o1", raw.as_bytes()).unwrap_err();
            assert_eq!(
                (h.kind, h.rule_id.as_str()),
                (EgressSecretKind::PrivateKeyMaterial, marker)
            );
            assert!(
                !format!("{h:?}").contains("QQQQQQQQ")
                    && !format!("{h:?}").contains("SECRETBODY12345")
                    && !format!("{h:?}").contains("TOPSECRETKEYBYTES")
            );
        }

        // Stream lookbehind holds back trailing secret prefix until end-of-stream, while normal
        // prose streams without delay when no live Vault secret is registered.
        assert_eq!(safe_stream_prefix_len("Done"), 4);
        assert_eq!(safe_stream_prefix_len("Part one. "), 10);
        let split_gh = "Here is ghp_A1b2";
        assert_eq!(&split_gh[..safe_stream_prefix_len(split_gh)], "Here is ");
        let split_pem = "Key:\n-----BEGIN RSA";
        assert_eq!(&split_pem[..safe_stream_prefix_len(split_pem)], "Key:\n");
    }
}
