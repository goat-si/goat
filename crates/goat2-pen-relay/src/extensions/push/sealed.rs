//! Sealed pushes (pen-push/3): the host encrypted the whole alert for one phone, and the relay carries it. The relay
//! learns the device, a key id, a counter, whether it is an alert or a clear and an opaque collapse token; it cannot
//! read, change or re-address the rest. Go: `push_sealed.go`. The host builds the same bytes in
//! `goat2-contracts::sealed_push`; the shared vector is `sealed_push_vectors_v1.json`.

use goat2_pen_proto::strictjson::{self, Fields, Value};
use sha2::{Digest, Sha256};

use super::service::valid::valid_push_device_id;

/// `maxPushEnvelopes`: one per device of an account.
pub const MAX_PUSH_ENVELOPES: usize = super::service::DEFAULT_PUSH_MAX_DEVICES_PER_ACCOUNT;
/// `maxPushWithheld`.
pub const MAX_PUSH_WITHHELD: usize = 64;
/// `maxPushSealedTTL`: the longest a gateway may hold a sealed push.
pub const MAX_PUSH_SEALED_TTL_SECS: i64 = 3600;
/// `maxPushCiphertext`: base64url of 2048 bytes and the tag.
const MAX_CIPHERTEXT: usize = 2752;
/// base64url of an empty ciphertext is just the tag; a plaintext has at least one byte.
const MIN_CIPHERTEXT: usize = 23;
/// Sequence numbers stay exact in every JSON reader.
const MAX_SEQ: i64 = (1 << 53) - 1;

pub const PUSH_SEAL_ALERT: &str = "alert";
pub const PUSH_SEAL_CLEAR: &str = "clear";

/// The only words a phone shows when it cannot open a sealed alert (`pushSealedTitle`, `pushSealedBody`).
pub const PUSH_SEALED_TITLE: &str = "GOAT";
pub const PUSH_SEALED_BODY: &str = "New notification";

/// One device's envelope (`PushSealedEnvelope`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SealedEnvelope {
    pub device_id: String,
    pub v: i64,
    pub kid: String,
    pub ep: i64,
    pub seq: i64,
    pub op: String,
    pub collapse_token: String,
    pub ct: String,
}

const FIELDS: [&str; 8] = [
    "deviceId",
    "v",
    "kid",
    "ep",
    "seq",
    "op",
    "collapseToken",
    "ct",
];

static NOT_AN_ENVELOPE: Value = Value::Null;

fn b64url(s: &str) -> bool {
    s.bytes()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

impl SealedEnvelope {
    /// Exactly the eight members, each of its type.
    pub(super) fn from_value(v: &Value) -> Result<Self, strictjson::Error> {
        let exact = matches!(v, Value::Object(members) if members.len() == FIELDS.len()
            && FIELDS.iter().all(|f| members.iter().any(|(k, _)| k == f)));
        // Not an envelope: null is the decoder's own error for a value that is no object.
        let f = Fields::of(if exact { v } else { &NOT_AN_ENVELOPE }, &FIELDS)?;
        Ok(Self {
            device_id: f.string("deviceId")?,
            v: f.i64("v")?,
            kid: f.string("kid")?,
            ep: f.i64("ep")?,
            seq: f.i64("seq")?,
            op: f.string("op")?,
            collapse_token: f.string("collapseToken")?,
            ct: f.string("ct")?,
        })
    }

    pub(super) fn to_value(&self) -> Value {
        Value::Object(vec![
            ("deviceId".into(), Value::str(&self.device_id)),
            ("v".into(), Value::int(self.v)),
            ("kid".into(), Value::str(&self.kid)),
            ("ep".into(), Value::int(self.ep)),
            ("seq".into(), Value::int(self.seq)),
            ("op".into(), Value::str(&self.op)),
            ("collapseToken".into(), Value::str(&self.collapse_token)),
            ("ct".into(), Value::str(&self.ct)),
        ])
    }

    /// `validPushEnvelope`: sizes and alphabets only; what is inside is the phone's business.
    pub fn is_valid(&self) -> bool {
        valid_push_device_id(&self.device_id)
            && self.v == 1
            && self.kid.len() == 22
            && b64url(&self.kid)
            && (1..=i64::from(u32::MAX)).contains(&self.ep)
            && (1..=MAX_SEQ).contains(&self.seq)
            && (self.op == PUSH_SEAL_ALERT || self.op == PUSH_SEAL_CLEAR)
            && self.collapse_token.len() == 32
            && self
                .collapse_token
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
            && (MIN_CIPHERTEXT..=MAX_CIPHERTEXT).contains(&self.ct.len())
            && b64url(&self.ct)
    }

    pub fn is_clear(&self) -> bool {
        self.op == PUSH_SEAL_CLEAR
    }
}

/// `PushNotifyMessageV3`: what a host signs for a sealed notify: the domain "pen-push/3 notify", then account id, event
/// id, ttlSec, badgeHint (empty when absent), tsMs, the withheld device ids joined by "," and the hex SHA-256 of the
/// envelopes (their eight fields in order, each followed by a NUL byte), each preceded by a NUL byte.
pub fn push_notify_message_v3(
    account_id: &str,
    event_id: &str,
    ttl_sec: i64,
    badge_hint: Option<i64>,
    ts_ms: i64,
    withheld: &[String],
    envelopes: &[SealedEnvelope],
) -> Vec<u8> {
    let mut h = Sha256::new();
    for e in envelopes {
        let (v, ep, seq) = (e.v.to_string(), e.ep.to_string(), e.seq.to_string());
        for f in [
            e.device_id.as_str(),
            &v,
            &e.kid,
            &ep,
            &seq,
            &e.op,
            &e.collapse_token,
            &e.ct,
        ] {
            h.update(f.as_bytes());
            h.update([0u8]);
        }
    }
    let mut b = b"pen-push/3 notify".to_vec();
    for f in [
        account_id.to_string(),
        event_id.to_string(),
        ttl_sec.to_string(),
        badge_hint.map(|n| n.to_string()).unwrap_or_default(),
        ts_ms.to_string(),
        withheld.join(","),
        hex::encode(h.finalize()),
    ] {
        b.push(0);
        b.extend_from_slice(f.as_bytes());
    }
    b
}
