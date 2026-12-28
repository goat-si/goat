//! Wire types of the sealed secret answer (goat2-pen-proto secret_seal has the cryptography).
//!
//! A client sends open_secret_intake and gets a [SecretIntakeOffer]. It seals the person's answer for that offer and
//! sends the [SealedSecretEnvelope] with answer_secret_envelope. Only the machine that made the offer can open it.
//!
//! Binary fields are base64url text without padding. Their length is checked when a frame is read, and no error quotes
//! what was sent.
//!
//! Version 2 (the types that end in V2) also names what the person approved: the approval offer, the destination and how
//! the value may be used. The version 1 types and their bytes do not change.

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

/// Capability of a machine that takes version 2 envelopes. A machine that has it also takes version 1.
pub const SECRET_ENVELOPES_V2: &str = "ui_thread_control.secret_envelopes/2";

/// Where a version 2 answer goes. An unknown kind is refused, because nobody could check it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum SecretSink {
    ProviderCredential {
        instance_id: String,
        flow_id: String,
        interaction_id: String,
        field: String,
        destination_origin: String,
    },
    McpEnvSecret {
        server_id: String,
        env_key: String,
        #[serde(deserialize_with = "key")]
        executable_sha256: String,
        #[serde(deserialize_with = "key")]
        argv_sha256: String,
    },
    #[serde(rename = "oauth_callback")]
    OAuthCallback {
        flow_id: String,
        #[serde(deserialize_with = "key")]
        state_hash: String,
        redirect_uri: String,
    },
    ConnectorSecret {
        connector_id: String,
        field: String,
        destination_origin: String,
    },
    BrowserFill {
        origin: String,
        field_hint: String,
    },
}

/// How long the target may keep the value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecretDurability {
    #[default]
    Once,
    Run,
    Keep,
}

/// Who may use the value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum SecretAllowedCallers {
    /// Only work that a person started. The braces make serde refuse unknown fields here too.
    PersonStarted {},
    NamedBots {
        bot_ids: Vec<String>,
    },
}

/// What a version 2 offer or envelope is for. Both signatures, the key and the encryption cover every field.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "Self", rename_all = "camelCase", deny_unknown_fields)]
pub struct SecretEnvelopeMetaV2 {
    pub version: u16,
    pub suite: String,
    /// Node id of the machine that asks, derived from its signing key.
    pub host_id: String,
    pub offer_id: String,
    /// SHA-256 of the approval offer the person saw.
    #[serde(deserialize_with = "key")]
    pub approval_offer_hash: String,
    pub sink: SecretSink,
    pub config_revision: u64,
    #[serde(default)]
    pub durability: SecretDurability,
    pub allowed_callers: SecretAllowedCallers,
    /// 16 random bytes for each offer. It is not the nonce of the encryption.
    #[serde(deserialize_with = "key_id")]
    pub nonce: String,
    /// 16 random bytes for each start of the target host.
    #[serde(deserialize_with = "key_id")]
    pub boot_id: String,
    /// Unix milliseconds on the target's clock. Only the target judges it.
    pub expires_at_ms: i64,
    /// The machine's X25519 key for this offer.
    #[serde(deserialize_with = "key")]
    pub intake_pub: String,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "Self", rename_all = "camelCase", deny_unknown_fields)]
pub struct SecretIntakeOfferV2 {
    pub meta: SecretEnvelopeMetaV2,
    #[serde(deserialize_with = "key")]
    pub host_sign_pub: String,
    #[serde(deserialize_with = "signature")]
    pub host_sig: String,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "Self", rename_all = "camelCase", deny_unknown_fields)]
pub struct SealedSecretEnvelopeV2 {
    pub meta: SecretEnvelopeMetaV2,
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

/// serde's own errors quote what was sent, so these types have one fixed text for all of them.
macro_rules! fixed_error_text {
    ($($name:ident)*) => {$(
        impl Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                Self::serialize(self, s)
            }
        }
        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                Self::deserialize(d).map_err(|_| serde::de::Error::custom("invalid secret envelope"))
            }
        }
    )*};
}
fixed_error_text!(SecretEnvelopeMetaV2 SecretIntakeOfferV2 SealedSecretEnvelopeV2);

/// All that a sender of a version 2 envelope learns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecretEnvelopeReceipt {
    /// The value reached its destination.
    Accepted,
    /// This submission stored nothing. It says nothing about an earlier one with the same envelope that ended.
    Rejected,
    /// The value may have reached its destination. Never send it again without asking the person.
    UnknownOutcome,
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

/// Only the kind: addresses and account ids stay out of logs.
impl std::fmt::Debug for SecretSink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::ProviderCredential { .. } => "provider_credential",
            Self::McpEnvSecret { .. } => "mcp_env_secret",
            Self::OAuthCallback { .. } => "oauth_callback",
            Self::ConnectorSecret { .. } => "connector_secret",
            Self::BrowserFill { .. } => "browser_fill",
        })
    }
}

impl std::fmt::Debug for SecretEnvelopeMetaV2 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SecretEnvelopeMetaV2")
            .field("offer_id", &self.offer_id)
            .field("sink", &self.sink)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for SecretIntakeOfferV2 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SecretIntakeOfferV2")
            .field("meta", &self.meta)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for SealedSecretEnvelopeV2 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SealedSecretEnvelopeV2")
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

    fn envelope_v2() -> Value {
        json!({
            "meta": {
                "version": 2, "suite": "s", "hostId": "h", "offerId": "offer_1",
                "approvalOfferHash": "A".repeat(43),
                "sink": {
                    "type": "mcp_env_secret", "serverId": "github", "envKey": "GITHUB_TOKEN",
                    "executableSha256": "A".repeat(43), "argvSha256": "A".repeat(43),
                },
                "configRevision": 41, "durability": "run",
                "allowedCallers": {"type": "named_bots", "botIds": ["bot_1"]},
                "nonce": "A".repeat(22), "bootId": "A".repeat(22), "expiresAtMs": 1,
                "intakePub": "A".repeat(43),
            },
            "deviceId": "phone_1", "deviceKeyId": "A".repeat(22), "ephemeralPub": "A".repeat(43),
            "nonce": "A".repeat(16), "ciphertext": "AAAA", "deviceSig": "A".repeat(86),
        })
    }

    /// The JSON of version 1 as clients in use send it, field by field.
    #[test]
    fn version_1_json_did_not_change() {
        let text = r#"{"meta":{"version":1,"suite":"s","hostId":"h","threadId":"t","requestId":"r","kind":"login","delivery":"file","canonicalOrigin":"https://example.com","expiresAt":1,"intakePub":"KEY"},"hostSignPub":"KEY","hostSig":"SIG"}"#
            .replace("KEY", &"A".repeat(43))
            .replace("SIG", &"A".repeat(86));
        let offer: SecretIntakeOffer = serde_json::from_str(&text).unwrap();
        assert_eq!(serde_json::to_string(&offer).unwrap(), text);
    }

    #[test]
    fn every_version_2_sink_keeps_its_json() {
        let hash = "A".repeat(43);
        for sink in [
            json!({
                "type": "provider_credential", "instanceId": "i", "flowId": "f", "interactionId": "n",
                "field": "api_key", "destinationOrigin": "https://example.com",
            }),
            json!({
                "type": "mcp_env_secret", "serverId": "s", "envKey": "K", "executableSha256": hash,
                "argvSha256": hash,
            }),
            json!({
                "type": "oauth_callback", "flowId": "f", "stateHash": hash,
                "redirectUri": "https://example.com/cb",
            }),
            json!({
                "type": "connector_secret", "connectorId": "c", "field": "f",
                "destinationOrigin": "https://example.com",
            }),
            json!({"type": "browser_fill", "origin": "https://example.com", "fieldHint": "password"}),
        ] {
            let mut value = envelope_v2();
            value["meta"]["sink"] = sink;
            let read: SealedSecretEnvelopeV2 = serde_json::from_value(value.clone()).unwrap();
            assert_eq!(serde_json::to_value(read).unwrap(), value);
        }
        let mut value = envelope_v2();
        value["meta"].as_object_mut().unwrap().remove("durability");
        let read: SealedSecretEnvelopeV2 = serde_json::from_value(value).unwrap();
        assert_eq!(read.meta.durability, SecretDurability::Once);
    }

    #[test]
    fn version_2_refuses_what_it_does_not_know_and_never_quotes_it() {
        let mut cases = vec![json!(CANARY), json!([CANARY])];
        for path in [
            "/meta/version",
            "/meta/approvalOfferHash",
            "/meta/sink/type",
            "/meta/sink/executableSha256",
            "/meta/configRevision",
            "/meta/durability",
            "/meta/allowedCallers/type",
            "/meta/nonce",
            "/ciphertext",
        ] {
            let mut value = envelope_v2();
            *value.pointer_mut(path).unwrap() = json!(format!("{CANARY}="));
            cases.push(value);
        }
        for path in ["", "/meta", "/meta/sink", "/meta/allowedCallers"] {
            let mut value = envelope_v2();
            value.pointer_mut(path).unwrap()[CANARY] = json!(CANARY);
            cases.push(value);
        }
        let mut value = envelope_v2();
        value["meta"]["allowedCallers"] = json!({"type": "person_started", "botIds": ["bot_1"]});
        cases.push(value);
        for path in ["approvalOfferHash", "sink", "allowedCallers", "bootId"] {
            let mut value = envelope_v2();
            value["meta"].as_object_mut().unwrap().remove(path);
            cases.push(value);
        }
        for case in cases {
            let error = serde_json::from_value::<SealedSecretEnvelopeV2>(case)
                .unwrap_err()
                .to_string();
            assert_eq!(error, "invalid secret envelope");
        }
    }

    #[test]
    fn version_2_debug_shows_ids_and_the_kind_only() {
        let mut value = envelope_v2();
        for path in [
            "/meta/suite",
            "/meta/hostId",
            "/meta/sink/serverId",
            "/ciphertext",
        ] {
            *value.pointer_mut(path).unwrap() = json!(CANARY);
        }
        let sealed: SealedSecretEnvelopeV2 = serde_json::from_value(value).unwrap();
        let printed = format!("{sealed:?}");
        assert!(printed.contains("offer_1") && printed.contains("mcp_env_secret"));
        assert!(
            !printed.contains(CANARY) && !printed.contains("AAAA"),
            "{printed}"
        );
    }

    #[test]
    fn a_receipt_is_one_of_three_words() {
        for (receipt, text) in [
            (SecretEnvelopeReceipt::Accepted, "\"accepted\""),
            (SecretEnvelopeReceipt::Rejected, "\"rejected\""),
            (SecretEnvelopeReceipt::UnknownOutcome, "\"unknown_outcome\""),
        ] {
            assert_eq!(serde_json::to_string(&receipt).unwrap(), text);
        }
    }
}
