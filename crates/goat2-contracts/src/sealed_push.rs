//! Sealed phone push, `goat.push.seal.v1`: what the host, the push relay and the phone agree on.
//!
//! The host seals a whole alert for one phone; the relay and the push gateways carry the envelope and learn only the
//! device, the key id, a counter, whether it is an alert or a clear and an opaque collapse token. This module holds
//! the wire types and every byte string that goes into the key derivation, the associated data and the relay
//! signature. The AEAD itself is in `goat2-host-kit::push::seal` (seal) and `goat2-client-core` (open); the phones
//! have their own in Swift and Kotlin. All of them read `tests/fixtures/sealed_push_vectors_v1.json`.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use ts_rs::TS;
use zeroize::Zeroizing;

/// Capability in `phone_hello`: the host answers `push_seal_key` and can seal this phone's pushes.
pub const PUSH_SEAL_CAPABILITY: &str = "push_seal/1";
/// The envelope version this module describes.
pub const SEALED_PUSH_VERSION: u8 = 1;
/// Longest plaintext, checked before sealing and after opening.
pub const MAX_SEALED_PUSH_PLAINTEXT_BYTES: usize = 2048;
/// Length of the AES-GCM tag behind the ciphertext.
pub const SEALED_PUSH_TAG_BYTES: usize = 16;
/// Longest `ct`: base64url without padding of the longest plaintext and its tag.
pub const MAX_SEALED_PUSH_CT_CHARS: usize =
    ((MAX_SEALED_PUSH_PLAINTEXT_BYTES + SEALED_PUSH_TAG_BYTES) * 4).div_ceil(3);
/// Largest sequence number: exact in every JSON reader.
pub const MAX_SEALED_PUSH_SEQ: u64 = (1 << 53) - 1;
/// Most devices one notify request covers.
pub const MAX_SEALED_PUSH_ENVELOPES: usize = 16;
/// Most device ids one notify request withholds from the relay's roster answer.
pub const MAX_SEALED_PUSH_WITHHELD: usize = 64;
/// How long a gateway may hold any sealed push: one value for all, so it does not tell asks from replies.
pub const SEALED_PUSH_TTL_SEC: u32 = 3600;
/// Bounds of the preview text, in UTF-8 bytes.
pub const MAX_SEALED_PUSH_TITLE_BYTES: usize = 120;
pub const MAX_SEALED_PUSH_BODY_BYTES: usize = 240;
const MAX_STRUCTURAL_KEY_BYTES: usize = 256;
const MAX_STRUCTURAL_COMPONENT_BYTES: usize = 72;
const MAX_ID_BYTES: usize = 256;
const MAX_BADGE: u32 = 1_000_000;

const KID_DOMAIN: &[u8] = b"goat.push.seal.v1.kid\0";
const SALT_DOMAIN: &[u8] = b"goat.push.seal.v1.salt\0";
const CEK_DOMAIN: &[u8] = b"goat.push.seal.v1.cek\0";
const NONCE_DOMAIN: &[u8] = b"goat.push.seal.v1.nonce\0";
const AAD_DOMAIN: &[u8] = b"goat.push.seal.v1.aad\0";
const COLLAPSE_DOMAIN: &[u8] = b"goat.push.seal.v1.collapse\0";

/// What a sealed push asks of the phone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SealedPushOp {
    /// Show an alert.
    Alert,
    /// Remove the delivered alerts of a structural key, silently.
    Clear,
}

impl SealedPushOp {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Alert => "alert",
            Self::Clear => "clear",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "alert" => Some(Self::Alert),
            "clear" => Some(Self::Clear),
            _ => None,
        }
    }
}

/// One device's sealed push as the relay receives it (`sealedEnvelopes[]` of `POST /v1/push/notify`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SealedPushEnvelope {
    pub device_id: String,
    pub v: u8,
    /// [key_id] of the root key.
    pub kid: String,
    /// Key epoch, from 1.
    pub ep: u32,
    /// Never used twice under one `kid`.
    pub seq: u64,
    pub op: SealedPushOp,
    /// [collapse_token] of the structural key.
    pub collapse_token: String,
    /// base64url (no padding) of the ciphertext and its tag.
    pub ct: String,
}

/// The sealed plaintext. Unknown fields are refused, so a change of meaning needs a new version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SealedPushPayload {
    pub v: u8,
    pub op: SealedPushOp,
    pub event_id: String,
    /// The doorbell kind (`needs_you`, `bot_reply`, `turn_completed`, `turn_failed`); `dismiss` for a clear.
    pub kind: String,
    pub structural_key: String,
    pub environment_id: String,
    pub thread_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    /// The kind of request, or why a run ended ([crate::PhoneAlertDetail]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<crate::PhoneAlertDetail>,
    /// `body` is not the whole request: nothing on the phone may approve it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub body_cut: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge_count: Option<u32>,
    pub ts_ms: i64,
    pub ttl_sec: u32,
}

impl SealedPushPayload {
    /// Whether every field keeps its bounds and the parts agree: the structural key belongs to the environment, and
    /// a clear carries no text.
    pub fn is_valid(&self) -> bool {
        let id =
            |s: &str| !s.is_empty() && s.len() <= MAX_ID_BYTES && !s.chars().any(char::is_control);
        let text = |s: &Option<String>, max: usize| s.as_ref().is_none_or(|s| s.len() <= max);
        self.v == SEALED_PUSH_VERSION
            && id(&self.event_id)
            && id(&self.kind)
            && id(&self.environment_id)
            && id(&self.thread_id)
            && self.bot_id.as_deref().is_none_or(id)
            && self.request_id.as_deref().is_none_or(id)
            && valid_structural_key(&self.structural_key)
            && self
                .structural_key
                .starts_with(&format!("{}/", environment_part(&self.environment_id)))
            && text(&self.title, MAX_SEALED_PUSH_TITLE_BYTES)
            && text(&self.subtitle, MAX_SEALED_PUSH_TITLE_BYTES)
            && text(&self.body, MAX_SEALED_PUSH_BODY_BYTES)
            && self.detail.as_ref().is_none_or(|d| id(d.as_str()))
            && self.badge_count.is_none_or(|n| n <= MAX_BADGE)
            && self.ts_ms > 0
            && self.ttl_sec > 0
            && (self.op == SealedPushOp::Alert
                || (self.title.is_none()
                    && self.subtitle.is_none()
                    && self.body.is_none()
                    && self.detail.is_none()
                    && !self.body_cut))
    }
}

/// A phone's root key on the wire: 32 bytes, base64url without padding. Sent once, on the paired phone's own
/// end-to-end encrypted socket. Never printed by `Debug` and zeroized when dropped.
#[derive(Clone, PartialEq, Eq, TS, JsonSchema)]
#[ts(as = "String")]
#[schemars(with = "String")]
pub struct PushSealKeyMaterial(Zeroizing<String>);

impl Serialize for PushSealKeyMaterial {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.expose())
    }
}

impl<'de> Deserialize<'de> for PushSealKeyMaterial {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)
            .map(Self::new)
            .map_err(|_| serde::de::Error::custom("invalid push seal key: expected a string"))
    }
}

impl PushSealKeyMaterial {
    pub fn new(encoded: String) -> Self {
        Self(Zeroizing::new(encoded))
    }
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for PushSealKeyMaterial {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PushSealKeyMaterial([REDACTED])")
    }
}

fn sha256(parts: &[&[u8]]) -> [u8; 32] {
    let mut hash = Sha256::new();
    for part in parts {
        hash.update(part);
    }
    hash.finalize().into()
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::new(), |mut out, b| {
        let _ = write!(out, "{b:02x}");
        out
    })
}

fn hex16(parts: &[&[u8]]) -> String {
    hex(&sha256(parts)[..16])
}

/// base64url without padding.
fn b64url(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity((bytes.len() * 4).div_ceil(3));
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(chunk.get(1).copied().unwrap_or(0)) << 8)
            | u32::from(chunk.get(2).copied().unwrap_or(0));
        for i in 0..=chunk.len() {
            out.push(ALPHABET[((n >> (18 - 6 * i)) & 63) as usize] as char);
        }
    }
    out
}

/// The public name of a root key: 16 bytes of its domain-separated hash, base64url.
pub fn key_id(root: &[u8; 32]) -> String {
    b64url(&sha256(&[KID_DOMAIN, root])[..16])
}

/// The HKDF-Extract salt of one device in one account.
pub fn hkdf_salt(account_id: &str, device_id: &str) -> [u8; 32] {
    sha256(&[
        SALT_DOMAIN,
        account_id.as_bytes(),
        b"\0",
        device_id.as_bytes(),
    ])
}

fn hkdf_info(domain: &[u8], epoch: u32, seq: u64) -> Vec<u8> {
    let mut out = domain.to_vec();
    out.extend_from_slice(&epoch.to_be_bytes());
    out.extend_from_slice(&seq.to_be_bytes());
    out
}

/// HKDF-Expand info of the 32-byte content key.
pub fn content_key_info(epoch: u32, seq: u64) -> Vec<u8> {
    hkdf_info(CEK_DOMAIN, epoch, seq)
}

/// HKDF-Expand info of the 12-byte nonce.
pub fn nonce_info(epoch: u32, seq: u64) -> Vec<u8> {
    hkdf_info(NONCE_DOMAIN, epoch, seq)
}

/// The associated data: who the push is for, its place in the counter, what it does and its collapse slot.
pub fn associated_data(
    account_id: &str,
    device_id: &str,
    epoch: u32,
    seq: u64,
    op: SealedPushOp,
    collapse_token: &str,
) -> Vec<u8> {
    let mut out = AAD_DOMAIN.to_vec();
    for field in [
        account_id,
        device_id,
        &epoch.to_string(),
        &seq.to_string(),
        op.as_str(),
    ] {
        out.extend_from_slice(field.as_bytes());
        out.push(0);
    }
    out.extend_from_slice(collapse_token.as_bytes());
    out
}

/// An opaque, stable name for a structural key under one root key: 32 hex characters.
pub fn collapse_token(root: &[u8; 32], structural_key: &str) -> String {
    hex16(&[COLLAPSE_DOMAIN, root, b"\0", structural_key.as_bytes()])
}

/// The phone's notification id or tag for a structural key.
pub fn notification_tag(structural_key: &str) -> String {
    format!("goat.sk.{}", hex16(&[structural_key.as_bytes()]))
}

/// One component of a structural key: the id itself when it fits the grammar, else a hash of it.
fn component(id: &str) -> String {
    let fits = !id.is_empty()
        && id.len() <= MAX_STRUCTURAL_COMPONENT_BYTES
        && !id.starts_with("h.")
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'));
    if fits {
        id.to_owned()
    } else {
        format!("h.{}", hex16(&[id.as_bytes()]))
    }
}

fn environment_part(environment_id: &str) -> String {
    format!("env:{}", component(environment_id))
}

/// The structural key of a thread's alerts. Clearing it clears every alert of the thread.
pub fn thread_structural_key(environment_id: &str, thread_id: &str) -> String {
    format!(
        "{}/thr:{}",
        environment_part(environment_id),
        component(thread_id)
    )
}

/// The structural key of one ask.
pub fn request_structural_key(environment_id: &str, thread_id: &str, request_id: &str) -> String {
    format!(
        "{}/req:{}",
        thread_structural_key(environment_id, thread_id),
        component(request_id)
    )
}

/// The structural key of a bot's reply in a thread.
pub fn bot_structural_key(environment_id: &str, bot_id: &str, thread_id: &str) -> String {
    format!(
        "{}/bot:{}/thr:{}",
        environment_part(environment_id),
        component(bot_id),
        component(thread_id)
    )
}

pub fn valid_structural_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= MAX_STRUCTURAL_KEY_BYTES
        && key
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b':' | b'/' | b'.' | b'_' | b'-'))
}

/// The thread-level key an alert's key belongs to; the key itself when it already is one.
pub fn thread_level_key(key: &str) -> String {
    let part = |prefix: &str| key.split('/').find(|p| p.starts_with(prefix));
    match (part("env:"), part("thr:")) {
        (Some(env), Some(thread)) => format!("{env}/{thread}"),
        _ => key.to_owned(),
    }
}

/// Whether clearing `cleared` removes an alert whose key is `alert`: the same key, or the alert's whole thread.
pub fn clear_covers(cleared: &str, alert: &str) -> bool {
    cleared == alert || cleared == thread_level_key(alert)
}

/// A device id as the relay accepts it: 1 to 128 of `[A-Za-z0-9._-]`, no `..`.
pub fn valid_push_device_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && !id.contains("..")
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
}

/// Lowercase hex SHA-256 over the envelopes: eight fields each, every field followed by a NUL byte (no field can hold
/// one). The relay signature covers this digest.
pub fn envelopes_digest(envelopes: &[SealedPushEnvelope]) -> String {
    let mut hash = Sha256::new();
    for e in envelopes {
        for field in [
            e.device_id.as_str(),
            &e.v.to_string(),
            &e.kid,
            &e.ep.to_string(),
            &e.seq.to_string(),
            e.op.as_str(),
            &e.collapse_token,
            &e.ct,
        ] {
            hash.update(field.as_bytes());
            hash.update([0]);
        }
    }
    hex(&hash.finalize())
}

/// What the host signs for a sealed notify (`pen-push/3 notify`), each field after a NUL byte.
pub fn sealed_notify_message(
    account_id: &str,
    event_id: &str,
    ttl_sec: u32,
    badge_hint: Option<u32>,
    ts_ms: i64,
    withheld: &[String],
    envelopes: &[SealedPushEnvelope],
) -> Vec<u8> {
    let mut out = b"pen-push/3 notify".to_vec();
    for field in [
        account_id,
        event_id,
        &ttl_sec.to_string(),
        &badge_hint.map(|n| n.to_string()).unwrap_or_default(),
        &ts_ms.to_string(),
        &withheld.join(","),
        &envelopes_digest(envelopes),
    ] {
        out.push(0);
        out.extend_from_slice(field.as_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn components_that_do_not_fit_are_hashed_and_keys_stay_bounded() {
        let odd = "call/1:a b";
        let key = request_structural_key("env_1", "thr_abc", odd);
        assert!(key.starts_with("env:env_1/thr:thr_abc/req:h."), "{key}");
        assert!(valid_structural_key(&key));
        assert_eq!(key, request_structural_key("env_1", "thr_abc", odd));
        assert_ne!(
            component("h.0123"),
            "h.0123",
            "an id cannot pass for another id's hash"
        );
        let long = "x".repeat(300);
        assert!(valid_structural_key(&request_structural_key(
            &long, &long, &long
        )));
        assert!(valid_structural_key(&bot_structural_key(
            &"e".repeat(72),
            &"b".repeat(72),
            &"t".repeat(72)
        )));
    }

    #[test]
    fn a_thread_clear_covers_its_asks_and_bot_replies_only() {
        let thread = thread_structural_key("e", "t");
        let ask = request_structural_key("e", "t", "r");
        let bot = bot_structural_key("e", "b", "t");
        for alert in [&thread, &ask, &bot] {
            assert!(clear_covers(&thread, alert), "{alert}");
        }
        assert!(clear_covers(&ask, &ask));
        assert!(!clear_covers(&ask, &thread));
        assert!(!clear_covers(&ask, &request_structural_key("e", "t", "r2")));
        assert!(!clear_covers(&thread, &thread_structural_key("e", "t2")));
        assert!(!clear_covers(&thread, &thread_structural_key("e2", "t")));
    }

    #[test]
    fn a_key_never_prints() {
        let key = PushSealKeyMaterial::new("c2VjcmV0".into());
        assert_eq!(format!("{key:?}"), "PushSealKeyMaterial([REDACTED])");
    }

    #[test]
    fn a_clear_carries_no_text_and_a_key_stays_in_its_environment() {
        let mut p = SealedPushPayload {
            v: 1,
            op: SealedPushOp::Clear,
            event_id: "e".into(),
            kind: "dismiss".into(),
            structural_key: thread_structural_key("env_1", "t"),
            environment_id: "env_1".into(),
            thread_id: "t".into(),
            bot_id: None,
            request_id: None,
            title: None,
            subtitle: None,
            body: None,
            detail: None,
            body_cut: false,
            badge_count: Some(0),
            ts_ms: 1,
            ttl_sec: 1,
        };
        assert!(p.is_valid());
        p.body = Some("x".into());
        assert!(!p.is_valid());
        p.body = None;
        p.environment_id = "env_2".into();
        assert!(!p.is_valid());
    }

    #[test]
    fn a_sealed_notify_signs_the_shared_bytes() {
        let f: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/fixtures/sealed_push_vectors_v1.json"
        ))
        .unwrap();
        let n = &f["notify"];
        let envelopes: Vec<SealedPushEnvelope> =
            serde_json::from_value(n["sealedEnvelopes"].clone()).unwrap();
        let withheld: Vec<String> = serde_json::from_value(n["withheldDeviceIds"].clone()).unwrap();
        let sign = |badge, withheld: &[String], envelopes: &[SealedPushEnvelope]| {
            hex(&sealed_notify_message(
                n["accountId"].as_str().unwrap(),
                n["eventId"].as_str().unwrap(),
                n["ttlSec"].as_u64().unwrap() as u32,
                badge,
                n["tsMs"].as_i64().unwrap(),
                withheld,
                envelopes,
            ))
        };
        assert_eq!(sign(Some(2), &withheld, &envelopes), n["messageHex"]);
        assert_eq!(sign(None, &[], &[]), n["emptyMessageHex"]);
    }
}
