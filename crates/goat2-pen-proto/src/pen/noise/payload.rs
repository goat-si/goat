//! Handshake JSON payload lines, credential extraction, and PQ/rekey negotiation parsing.

use crate::pen::identity::decode_b64url;
use crate::pen::login::{Assertion, TempWebGrantV1};
use ml_kem::array::Array;
use ml_kem::{EncapsulationKey, MlKem768};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use super::{
    LEGACY_REKEY_INTERVAL, MAX_PAYLOAD, MLKEM768_EK_LEN, NEGOTIATED_REKEY_INTERVAL, NoiseError,
    PQ_KEM_NAME, PqMode,
};

pub(super) const MSG2_CLASSICAL_PAYLOAD: &[u8] = b"{\"v\":1}\n";

/// Handshake message 1 payload (`pen/internal/session/session.go:53-74`).
/// Field order matches Go struct serialization exactly.
///
/// `assertion` and `tempWebGrant` are a non-member client's credentials (`session.go:62-67`), decoded as Go decodes
/// them: an assertion it cannot read, or a grant with a member of the wrong type, fails the payload; `null` is absent.
/// Both may decode together; admission never accepts that ([`SessionPayload::client_credential`]).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionPayload {
    pub v: i32,
    pub stream: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub invite: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refusal: Option<i32>,
    /// A login service assertion binding the initiator's Noise key to the account this node is bound to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assertion: Option<Assertion>,
    /// A phone-signed temporary web session grant.
    #[serde(
        default,
        rename = "tempWebGrant",
        skip_serializing_if = "Option::is_none"
    )]
    pub temp_web_grant: Option<TempWebGrantV1>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pq: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rekey: Option<u64>,
}

impl std::fmt::Debug for SessionPayload {
    /// Every member, with the credentials shown only as present: an assertion names the account's email.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        struct Redacted;
        impl std::fmt::Debug for Redacted {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("<redacted>")
            }
        }
        f.debug_struct("SessionPayload")
            .field("v", &self.v)
            .field("stream", &self.stream)
            .field("port", &self.port)
            .field("invite", &self.invite)
            .field("name", &self.name)
            .field("refusal", &self.refusal)
            .field("assertion", &self.assertion.as_ref().map(|_| Redacted))
            .field(
                "temp_web_grant",
                &self.temp_web_grant.as_ref().map(|_| Redacted),
            )
            .field("pq", &self.pq)
            .field("rekey", &self.rekey)
            .finish()
    }
}

/// The one client credential a payload carries.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ClientCredential<'a> {
    Assertion(&'a Assertion),
    TempWebGrant(&'a TempWebGrantV1),
}

/// A payload carrying both an `assertion` and a `tempWebGrant`, which Go never admits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("noise: payload carries both assertion and tempWebGrant")]
pub struct ConflictingCredentials;

impl SessionPayload {
    /// The client credential, if any. Both at once is Go's first refusal of a non-member client, before any other
    /// check (`pen/internal/daemon/clients.go:160-163`, plain 4401).
    pub fn client_credential(
        &self,
    ) -> Result<Option<ClientCredential<'_>>, ConflictingCredentials> {
        match (&self.assertion, &self.temp_web_grant) {
            (Some(_), Some(_)) => Err(ConflictingCredentials),
            (Some(a), None) => Ok(Some(ClientCredential::Assertion(a))),
            (None, Some(g)) => Ok(Some(ClientCredential::TempWebGrant(g))),
            (None, None) => Ok(None),
        }
    }

    pub fn service(name: impl Into<String>, ask_refusal: bool) -> Self {
        Self {
            v: 1,
            stream: "service".into(),
            port: None,
            invite: None,
            name: Some(name.into()),
            refusal: ask_refusal.then_some(1),
            assertion: None,
            temp_web_grant: None,
            pq: None,
            rekey: None,
        }
    }

    pub fn service_pair(invite: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            v: 1,
            stream: "service-pair".into(),
            port: None,
            invite: Some(invite.into()),
            name: Some(name.into()),
            refusal: None,
            assertion: None,
            temp_web_grant: None,
            pq: None,
            rekey: None,
        }
    }

    pub fn tcp(port: u16) -> Self {
        Self {
            v: 1,
            stream: "tcp".into(),
            port: Some(port),
            invite: None,
            name: None,
            refusal: None,
            assertion: None,
            temp_web_grant: None,
            pq: None,
            rekey: None,
        }
    }

    pub fn join(invite: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            v: 1,
            stream: "join".into(),
            port: None,
            invite: Some(invite.into()),
            name: Some(name.into()),
            refusal: None,
            assertion: None,
            temp_web_grant: None,
            pq: None,
            rekey: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct PqAcceptLine {
    pub(super) v: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) pq: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) rekey: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct RefusalLine {
    pub(super) v: i32,
    pub(super) refused: String,
}

/// Encode a payload as one JSON line (`...\n`) capped at 2048 bytes (`session.go:77-87`).
pub fn encode_payload_line<T: Serialize>(value: &T) -> Result<Vec<u8>, NoiseError> {
    let mut bytes = serde_json::to_vec(value).map_err(|_| NoiseError::MalformedPayload)?;
    bytes.push(b'\n');
    if bytes.len() > MAX_PAYLOAD {
        return Err(NoiseError::PayloadTooLarge);
    }
    Ok(bytes)
}

/// Validate a single JSON line ending with `\n` and <= 2048 bytes (`session.go:89-97`).
pub fn validate_json_line(bytes: &[u8]) -> Result<&[u8], NoiseError> {
    if bytes.is_empty() || bytes.len() > MAX_PAYLOAD || bytes[bytes.len() - 1] != b'\n' {
        return Err(NoiseError::MalformedPayload);
    }
    let body = &bytes[..bytes.len() - 1];
    if body.contains(&b'\n') {
        return Err(NoiseError::MalformedPayload);
    }
    Ok(body)
}

/// Apply PQ + rekey offers within the 2048-byte bound, matching `pen/internal/session/session.go:323-359`:
/// drops `rekey` first, then `pq` under `Prefer`, failing `PqRequired` under `Require`.
pub fn encode_payload_with_offer(
    payload: &SessionPayload,
    pq_mode: PqMode,
    offer_rekey: bool,
) -> Result<(Vec<u8>, bool), NoiseError> {
    let mut p = payload.clone();
    p.pq = None;
    p.rekey = None;
    let want_pq = pq_mode != PqMode::Off;
    if want_pq {
        p.pq = Some(PQ_KEM_NAME.into());
    }
    if offer_rekey {
        p.rekey = Some(NEGOTIATED_REKEY_INTERVAL);
        if let Ok(line) = encode_payload_line(&p) {
            return Ok((line, want_pq));
        }
        p.rekey = None;
    }
    if let Ok(line) = encode_payload_line(&p) {
        return Ok((line, want_pq));
    }
    if want_pq && pq_mode == PqMode::Require {
        return Err(NoiseError::PqRequired);
    }
    if want_pq {
        p.pq = None;
        let line = encode_payload_line(&p)?;
        return Ok((line, false));
    }
    Err(NoiseError::PayloadTooLarge)
}

/// Read the optional `rekey` field of a handshake JSON line (`pen/internal/session/rekey.go:13-30`).
/// Absent => `Ok(LEGACY_REKEY_INTERVAL)`; literal `65536` => `Ok(NEGOTIATED_REKEY_INTERVAL)`;
/// any other value or invalid JSON => `Err(NoiseError::MalformedPayload)`.
pub fn parse_rekey_interval(line: &[u8]) -> Result<u64, NoiseError> {
    let body = line.strip_suffix(b"\n").unwrap_or(line);
    let obj: serde_json::Map<String, serde_json::Value> =
        serde_json::from_slice(body).map_err(|_| NoiseError::MalformedPayload)?;
    match obj.get("rekey") {
        None => Ok(LEGACY_REKEY_INTERVAL),
        Some(serde_json::Value::Number(n)) if n.as_u64() == Some(NEGOTIATED_REKEY_INTERVAL) => {
            Ok(NEGOTIATED_REKEY_INTERVAL)
        }
        Some(_) => Err(NoiseError::MalformedPayload),
    }
}

/// Parse an explained refusal message 2 payload (`{"v":1,"refused":"..."}\n`).
pub fn parse_explained_refusal(p2: &[u8]) -> Option<String> {
    let body = validate_json_line(p2).ok()?;
    let line: RefusalLine = serde_json::from_slice(body).ok()?;
    if line.v != 1 || line.refused.is_empty() {
        return None;
    }
    let again = encode_payload_line(&line).ok()?;
    (again == p2).then_some(line.refused)
}

/// Parse a hybrid PQ accept message 2 payload (`{"v":1,"pq":"...","rekey"?:65536}\n`).
pub fn parse_pq_accept(p2: &[u8]) -> Option<EncapsulationKey<MlKem768>> {
    let body = validate_json_line(p2).ok()?;
    let line: PqAcceptLine = serde_json::from_slice(body).ok()?;
    if line.v != 1 {
        return None;
    }
    let again = encode_payload_line(&line).ok()?;
    if again != p2 {
        return None;
    }
    let pq_b64 = line.pq.as_deref()?;
    let raw = decode_b64url(pq_b64).ok()?;
    if raw.len() != MLKEM768_EK_LEN {
        return None;
    }
    let arr: [u8; MLKEM768_EK_LEN] = raw.try_into().ok()?;
    EncapsulationKey::<MlKem768>::new(&Array::from(arr)).ok()
}
