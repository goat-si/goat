//! Wire types of the sealed secret answer (goat2-pen-proto secret_seal has the cryptography).
//!
//! A client sends open_secret_intake and gets a [SecretIntakeOffer]. It seals the person's answer for that offer and
//! sends the [SealedSecretEnvelope] with answer_secret_envelope. Only the machine that made the offer can open it.
//!
//! Binary fields are base64url text without padding. Their length is checked when a frame is read, and no error quotes
//! what was sent.

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};
use ts_rs::TS;

use crate::{RequestId, SecretDelivery, SecretRequestKind, ThreadId};

/// Longest ciphertext: the largest padded value (65,536 bytes) and its 16 byte tag.
const MAX_CIPHERTEXT_CHARS: usize = 87_403;

crate::open_enum! {
    pub enum SecretReceiptOutcome {
        /// The answer was opened and handed to the request.
        Accepted => "accepted",
    }
}

crate::open_enum! {
    /// How a secret typed on this device reaches the machine that asked for it.
    pub enum SecretRouteTrustKind {
        Local => "local",
        DirectEncrypted => "direct_encrypted",
        /// Direct, but the device never compared the machine's key with one it knew.
        DirectUnpinnedSas => "direct_unpinned_sas",
        PenRelaySealed => "pen_relay_sealed",
        HubForwardedSealed => "hub_forwarded_sealed",
        /// The machine in between can read the value.
        HubWebRelayed => "hub_web_relayed",
        Unverified => "unverified",
    }
}

crate::open_enum! {
    /// Why no saved item was filled in automatically.
    pub enum VaultSkipReason {
        IdpBlocked => "idp_blocked",
        OriginMismatch => "origin_mismatch",
        InsecureOrigin => "insecure_origin",
        AccountChoice => "account_choice",
        VaultLocked => "vault_locked",
        OtherMachine => "other_machine",
        NoSecret => "no_secret",
        FieldKind => "field_kind",
        AgentScript => "agent_script",
        SandboxBypass => "sandbox_bypass",
    }
}

/// The request an offer or envelope is for. Both signatures and the encryption cover every field.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SecretEnvelopeMeta {
    pub version: u16,
    pub suite: String,
    /// Node id of the machine that asks, derived from its signing key.
    pub host_id: String,
    pub thread_id: ThreadId,
    pub request_id: RequestId,
    pub kind: SecretRequestKind,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    pub delivery: Option<SecretDelivery>,
    /// The site the answer is for. A client locks its form when this differs from the request's siteOrigin.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    pub canonical_origin: Option<String>,
    /// Unix milliseconds.
    pub expires_at: i64,
    /// The machine's X25519 key for this request and device.
    #[serde(deserialize_with = "key")]
    pub intake_pub: String,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SecretIntakeOffer {
    pub meta: SecretEnvelopeMeta,
    #[serde(deserialize_with = "key")]
    pub host_sign_pub: String,
    #[serde(deserialize_with = "signature")]
    pub host_sig: String,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SealedSecretEnvelope {
    pub meta: SecretEnvelopeMeta,
    pub device_id: String,
    /// First 16 bytes of SHA-256 of the device's signing key.
    #[serde(deserialize_with = "key_id")]
    pub device_key_id: String,
    #[serde(deserialize_with = "key")]
    pub ephemeral_pub: String,
    #[serde(deserialize_with = "nonce")]
    pub nonce: String,
    #[serde(deserialize_with = "ciphertext")]
    pub ciphertext: String,
    #[serde(deserialize_with = "signature")]
    pub device_sig: String,
}

/// The answer to a sealed secret. It never holds the value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SecretReceipt {
    pub request_id: RequestId,
    pub outcome: SecretReceiptOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SecretRouteTrust {
    pub kind: SecretRouteTrustKind,
    pub target_machine: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    pub pen_lock_required: Option<bool>,
    /// Without pen lock, a client must not claim that only the target machine can decrypt.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    pub pen_lock_enabled: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    pub pq_negotiated: Option<bool>,
    /// The machine that passes the answer on.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    pub hub_name: Option<String>,
    /// How long a delivered file is kept. Absent when no limit is enforced.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    pub file_ttl_seconds: Option<u32>,
}

/// A saved item the person can choose. It never holds the value.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct VaultChoiceSummary {
    pub id: String,
    pub name: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    pub origin: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    pub username: Option<String>,
    /// local_vault or 1password.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    pub provider: Option<String>,
}

/// Result of open_secret_intake, worked out for the device that asked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SecretIntakeReply {
    /// Absent when this device cannot send a sealed answer.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    pub offer: Option<SecretIntakeOffer>,
    pub route_trust: SecretRouteTrust,
    /// Whether this device may save a new Vault item on that machine.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    pub phone_vault_create: Option<bool>,
    /// Saved items for the request's site that this person can pick. Only here and never on the request, because agents
    /// can read a thread's log.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    pub vault_choices: Option<Vec<VaultChoiceSummary>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    pub vault_skip: Option<VaultSkipReason>,
}

impl std::fmt::Debug for SecretEnvelopeMeta {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SecretEnvelopeMeta")
            .field("thread_id", &self.thread_id)
            .field("request_id", &self.request_id)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for SecretIntakeOffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SecretIntakeOffer")
            .field("meta", &self.meta)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for SealedSecretEnvelope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SealedSecretEnvelope")
            .field("meta", &self.meta)
            .field("device_id", &self.device_id)
            .finish_non_exhaustive()
    }
}

/// Without the name and user name, which are personal.
impl std::fmt::Debug for VaultChoiceSummary {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VaultChoiceSummary")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

/// The envelope of a client frame, with one fixed text for every error in it.
pub(crate) fn frame_envelope<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Box<SealedSecretEnvelope>, D::Error> {
    Box::deserialize(d).map_err(|_| serde::de::Error::custom("invalid secret envelope"))
}

fn key<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    base64url(d, 43..=43)
}

fn key_id<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    base64url(d, 22..=22)
}

fn nonce<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    base64url(d, 16..=16)
}

fn signature<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    base64url(d, 86..=86)
}

fn ciphertext<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    base64url(d, 1..=MAX_CIPHERTEXT_CHARS)
}

/// Checks the alphabet and the length. The host decodes the text strictly before it uses it.
fn base64url<'de, D: Deserializer<'de>>(
    d: D,
    chars: std::ops::RangeInclusive<usize>,
) -> Result<String, D::Error> {
    String::deserialize(d)
        .ok()
        .filter(|text| {
            chars.contains(&text.len())
                && text
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        })
        .ok_or_else(|| serde::de::Error::custom("invalid binary field"))
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::ClientFrame;

    const CANARY: &str = "canary-7f3a";

    fn envelope() -> Value {
        json!({
            "meta": {
                "version": 1, "suite": "s", "hostId": "h", "threadId": "thr_1", "requestId": "req_1",
                "kind": "login", "expiresAt": 1, "intakePub": "A".repeat(43),
            },
            "deviceId": "phone_1", "deviceKeyId": "A".repeat(22), "ephemeralPub": "A".repeat(43),
            "nonce": "A".repeat(16), "ciphertext": "A".repeat(MAX_CIPHERTEXT_CHARS), "deviceSig": "A".repeat(86),
        })
    }

    fn frame_error(envelope: Value) -> String {
        serde_json::from_value::<ClientFrame>(json!({
            "type": "answer_secret_envelope", "reqId": "r", "clientRequestId": "c", "threadId": "thr_1",
            "requestId": "req_1", "envelope": envelope,
        }))
        .unwrap_err()
        .to_string()
    }

    #[test]
    fn binary_fields_have_exact_lengths_and_no_padding() {
        let good: SealedSecretEnvelope = serde_json::from_value(envelope()).unwrap();
        assert_eq!(serde_json::to_value(good).unwrap(), envelope());
        for (field, len) in [
            ("deviceKeyId", 22),
            ("ephemeralPub", 43),
            ("nonce", 16),
            ("deviceSig", 86),
        ] {
            for bad in [
                "A".repeat(len - 1),
                "A".repeat(len + 1),
                "A".repeat(len - 1) + "=",
                "A".repeat(len - 1) + "+",
            ] {
                let mut value = envelope();
                value[field] = json!(bad);
                assert!(
                    serde_json::from_value::<SealedSecretEnvelope>(value).is_err(),
                    "{field}"
                );
            }
        }
        for bad in [String::new(), "A".repeat(MAX_CIPHERTEXT_CHARS + 1)] {
            let mut value = envelope();
            value["ciphertext"] = json!(bad);
            assert!(serde_json::from_value::<SealedSecretEnvelope>(value).is_err());
        }
    }

    #[test]
    fn a_refused_frame_never_quotes_the_envelope() {
        let mut cases = vec![json!(CANARY), json!([CANARY])];
        for path in [
            "/meta/version",
            "/meta/expiresAt",
            "/meta/intakePub",
            "/nonce",
            "/ciphertext",
            "/deviceSig",
        ] {
            let mut value = envelope();
            *value.pointer_mut(path).unwrap() = json!(format!("{CANARY}="));
            cases.push(value);
        }
        for case in cases {
            let error = frame_error(case);
            assert!(
                error.contains("invalid secret envelope") && !error.contains(CANARY),
                "{error}"
            );
        }
    }

    #[test]
    fn debug_shows_ids_only() {
        let mut value = envelope();
        for path in ["/meta/suite", "/meta/hostId"] {
            *value.pointer_mut(path).unwrap() = json!(CANARY);
        }
        value["ciphertext"] = json!(CANARY);
        let sealed: SealedSecretEnvelope = serde_json::from_value(value).unwrap();
        let choice: VaultChoiceSummary =
            serde_json::from_value(json!({"id": "v1", "name": CANARY, "username": CANARY}))
                .unwrap();
        let printed = format!("{sealed:?} {choice:?}");
        assert!(printed.contains("req_1") && printed.contains("phone_1") && printed.contains("v1"));
        assert!(
            !printed.contains(CANARY) && !printed.contains("AAAA"),
            "{printed}"
        );
    }

    #[test]
    fn a_newer_value_keeps_its_text() {
        let trust = json!({"kind": "carrier_pigeon", "targetMachine": "m"});
        let read: SecretRouteTrust = serde_json::from_value(trust.clone()).unwrap();
        assert!(!read.kind.is_known());
        assert_eq!(serde_json::to_value(read).unwrap(), trust);
    }
}
