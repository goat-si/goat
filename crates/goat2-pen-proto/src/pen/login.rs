//! Pen 2 login proofs and strict-JSON assertion verification (`pen/internal/login/login.go`).

use crate::pen::identity::{
    IdentityError, decode_b64url, decode_key_32, encode_b64url, verify_ed25519,
};
use data_encoding::BASE32_NOPAD;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use thiserror::Error;
use zeroize::Zeroizing;

pub const PROVIDER_GOOGLE: &str = "google";
pub const PROVIDER_GITHUB: &str = "github";
pub const PROVIDER_APPLE: &str = "apple";

pub const ASSERTION_LIFETIME_SECS: i64 = 600;
pub const ASSERTION_SKEW_SECS: i64 = 60;
pub const MAX_ASSERTION_BYTES: usize = 2048;
pub const MAX_EMAIL_BYTES: usize = 254;
pub const MAX_ACCOUNT_ID_BYTES: usize = 128;

const START_PREFIX: &[u8] = b"pen-login/1 start";
const POLL_PREFIX: &[u8] = b"pen-login/1 poll";
const FORGET_PREFIX: &[u8] = b"pen-login/1 forget";
const REGISTER_PREFIX: &[u8] = b"pen-login/1 register";
const ENTITLEMENT_REFRESH_PREFIX: &[u8] = b"pen-login/1 entitlement-refresh";
const ASSERTION_PREFIX: &[u8] = b"pen-login/1 assertion";
const APPLE_SIGNIN_PREFIX: &[u8] = b"pen-login/1 apple-signin";
const DELETE_ACCOUNT_PREFIX: &[u8] = b"pen-login/1 delete-account";
const LINK_IDENTITY_PREFIX: &[u8] = b"pen-login/1 link-identity";
const FLEET_RESET_PREFIX: &[u8] = b"pen-login/1 fleet-reset";
const REDEEM_EARLY_ACCESS_PREFIX: &[u8] = b"pen-login/1 early-access-redeem";
const MESH_VOUCH_PREFIX: &[u8] = b"pen-login/1 mesh-vouch";

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum LoginError {
    #[error("login: malformed assertion or encoding: {0}")]
    Malformed(String),
    #[error("login: unknown key id")]
    UnknownKid,
    #[error("login: bad signature")]
    BadSignature,
    #[error("login: wrong issuer")]
    WrongIssuer,
    #[error("login: wrong account or subject")]
    WrongAccount,
    #[error("login: assertion not yet valid")]
    NotYetValid,
    #[error("login: assertion expired")]
    Expired,
    #[error("login: identity error: {0}")]
    Identity(#[from] IdentityError),
}

/// Returns `true` iff `s` contains no C0 control characters (`< 0x20`) or DEL (`0x7f`).
pub fn is_printable(s: &str) -> bool {
    s.bytes().all(|b| b >= 0x20 && b != 0x7f)
}

pub fn valid_provider(p: &str) -> bool {
    matches!(p, PROVIDER_GOOGLE | PROVIDER_GITHUB | PROVIDER_APPLE)
}

pub fn valid_account_id(id: &str) -> bool {
    if id.is_empty() || id.len() > MAX_ACCOUNT_ID_BYTES || id.contains("..") {
        return false;
    }
    let bytes = id.as_bytes();
    if !bytes[0].is_ascii_alphanumeric() {
        return false;
    }
    bytes[1..]
        .iter()
        .all(|&c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-' | b':'))
}

/// Login key id: lowercase unpadded base32 of `SHA-256(pub)[0..5]` (8 chars).
pub fn login_kid(pub_key: &[u8; 32]) -> String {
    let sum = Sha256::digest(pub_key);
    BASE32_NOPAD.encode(&sum[..5]).to_ascii_lowercase()
}

pub fn start_message(sign_pub: &[u8; 32], noise_pub: &[u8; 32], name: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(START_PREFIX.len() + 64 + name.len());
    out.extend_from_slice(START_PREFIX);
    out.extend_from_slice(sign_pub);
    out.extend_from_slice(noise_pub);
    out.extend_from_slice(name.as_bytes());
    out
}

pub fn poll_message(device_code: &str) -> Vec<u8> {
    let raw = decode_b64url(device_code).unwrap_or_else(|_| device_code.as_bytes().to_vec());
    let mut out = Vec::with_capacity(POLL_PREFIX.len() + raw.len());
    out.extend_from_slice(POLL_PREFIX);
    out.extend_from_slice(&raw);
    out
}

pub fn forget_message(node_id: &str, ts_ms: u64) -> Vec<u8> {
    let mut out = Vec::with_capacity(FORGET_PREFIX.len() + node_id.len() + 8);
    out.extend_from_slice(FORGET_PREFIX);
    out.extend_from_slice(node_id.as_bytes());
    out.extend_from_slice(&ts_ms.to_be_bytes());
    out
}

pub fn register_message(assertion_body: &[u8], mesh_id: &str) -> Vec<u8> {
    let sum = Sha256::digest(assertion_body);
    let mut out = Vec::with_capacity(REGISTER_PREFIX.len() + 32 + mesh_id.len());
    out.extend_from_slice(REGISTER_PREFIX);
    out.extend_from_slice(&sum);
    out.extend_from_slice(mesh_id.as_bytes());
    out
}

/// `FleetResetMessage`: what a `POST /v1/account/fleet/reset` proof signs. `old_mesh_id` is empty when the account has no
/// registered mesh; `ts_ms` is Unix milliseconds.
pub fn fleet_reset_message(
    assertion_body: &[u8],
    account_id: &str,
    old_mesh_id: &str,
    new_mesh_id: &str,
    ts_ms: u64,
) -> Vec<u8> {
    let mut out = FLEET_RESET_PREFIX.to_vec();
    out.extend_from_slice(&Sha256::digest(assertion_body));
    out.extend_from_slice(account_id.as_bytes());
    out.push(0);
    out.extend_from_slice(old_mesh_id.as_bytes());
    out.push(0);
    out.extend_from_slice(new_mesh_id.as_bytes());
    out.extend_from_slice(&ts_ms.to_be_bytes());
    out
}

pub fn entitlement_refresh_message(account_id: &str, ts_ms: u64) -> Vec<u8> {
    let mut out = Vec::with_capacity(ENTITLEMENT_REFRESH_PREFIX.len() + account_id.len() + 8);
    out.extend_from_slice(ENTITLEMENT_REFRESH_PREFIX);
    out.extend_from_slice(account_id.as_bytes());
    out.extend_from_slice(&ts_ms.to_be_bytes());
    out
}

pub fn delete_account_message(account_id: &str, ts_ms: u64) -> Vec<u8> {
    let mut out = Vec::with_capacity(DELETE_ACCOUNT_PREFIX.len() + account_id.len() + 8);
    out.extend_from_slice(DELETE_ACCOUNT_PREFIX);
    out.extend_from_slice(account_id.as_bytes());
    out.extend_from_slice(&ts_ms.to_be_bytes());
    out
}

pub fn normalize_early_access_code(code: &str) -> String {
    code.trim().to_ascii_uppercase()
}

pub fn redeem_early_access_message(account_id: &str, code: &str, ts_ms: u64) -> Vec<u8> {
    let sum = Sha256::digest(normalize_early_access_code(code).as_bytes());
    let mut out =
        Vec::with_capacity(REDEEM_EARLY_ACCESS_PREFIX.len() + account_id.len() + 1 + 32 + 8);
    out.extend_from_slice(REDEEM_EARLY_ACCESS_PREFIX);
    out.extend_from_slice(account_id.as_bytes());
    out.push(0);
    out.extend_from_slice(&sum);
    out.extend_from_slice(&ts_ms.to_be_bytes());
    out
}

pub fn vouch_message(
    account_id: &str,
    mesh_id: &str,
    sign_pub: &[u8; 32],
    noise_pub: &[u8; 32],
    ts_ms: u64,
) -> Vec<u8> {
    let mut out = Vec::with_capacity(
        MESH_VOUCH_PREFIX.len() + account_id.len() + 1 + mesh_id.len() + 1 + 64 + 8,
    );
    out.extend_from_slice(MESH_VOUCH_PREFIX);
    out.extend_from_slice(account_id.as_bytes());
    out.push(0);
    out.extend_from_slice(mesh_id.as_bytes());
    out.push(0);
    out.extend_from_slice(sign_pub);
    out.extend_from_slice(noise_pub);
    out.extend_from_slice(&ts_ms.to_be_bytes());
    out
}

pub fn link_identity_message(
    assertion_body: &[u8],
    provider: &str,
    identity_token: &str,
) -> Vec<u8> {
    let a_sum = Sha256::digest(assertion_body);
    let t_sum = Sha256::digest(identity_token.as_bytes());
    let mut out = Vec::with_capacity(LINK_IDENTITY_PREFIX.len() + 32 + provider.len() + 1 + 32);
    out.extend_from_slice(LINK_IDENTITY_PREFIX);
    out.extend_from_slice(&a_sum);
    out.extend_from_slice(provider.as_bytes());
    out.push(0);
    out.extend_from_slice(&t_sum);
    out
}

pub fn apple_signin_message(
    sign_pub: &[u8; 32],
    noise_pub: &[u8; 32],
    name: &str,
    identity_token: &str,
    nonce: &str,
) -> Vec<u8> {
    let tok_sum = Sha256::digest(identity_token.as_bytes());
    let nonce_sum = Sha256::digest(nonce.as_bytes());
    let mut out = Vec::with_capacity(APPLE_SIGNIN_PREFIX.len() + 64 + 64 + name.len());
    out.extend_from_slice(APPLE_SIGNIN_PREFIX);
    out.extend_from_slice(sign_pub);
    out.extend_from_slice(noise_pub);
    out.extend_from_slice(&tok_sum);
    out.extend_from_slice(&nonce_sum);
    out.extend_from_slice(name.as_bytes());
    out
}

fn assertion_digest(body: &[u8]) -> Vec<u8> {
    let sum = Sha256::digest(body);
    let mut out = Vec::with_capacity(ASSERTION_PREFIX.len() + 32);
    out.extend_from_slice(ASSERTION_PREFIX);
    out.extend_from_slice(&sum);
    out
}

/// Base64url SHA-256 of the raw assertion body.
pub fn assertion_hash(body: &[u8]) -> String {
    let sum = Sha256::digest(body);
    encode_b64url(&sum)
}

#[derive(Debug, Clone)]
pub struct LoginKey {
    pub kid: String,
    pub pub_b64: String,
}

impl LoginKey {
    pub fn decode_checked(&self) -> Result<[u8; 32], LoginError> {
        let pub_key = decode_key_32(&self.pub_b64)?;
        if login_kid(&pub_key) != self.kid {
            return Err(LoginError::UnknownKid);
        }
        Ok(pub_key)
    }
}

#[derive(Debug, Clone)]
pub struct LoginBinding {
    pub login_url: String,
    pub key: LoginKey,
    pub sub: String,
    pub account_id: Option<String>,
    pub provider: Option<String>,
}

/// Go `encoding/json` stores nothing for a `null` member, so the field keeps its zero value; serde would refuse it.
fn go_null_as_zero<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

/// An assertion body as Go's `strictjson.Unmarshal` reads it (`login.go:249-261`, `strictjson.go`): exact member names,
/// no unknown or repeated member, no trailing data, while a missing or `null` member keeps its zero value.
/// [`Assertion::verify`] checks the values.
#[derive(Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct AssertionBody {
    #[serde(deserialize_with = "go_null_as_zero")]
    pub v: i64,
    #[serde(deserialize_with = "go_null_as_zero")]
    pub iss: String,
    #[serde(deserialize_with = "go_null_as_zero")]
    pub kid: String,
    #[serde(deserialize_with = "go_null_as_zero")]
    pub sub: String,
    #[serde(deserialize_with = "go_null_as_zero")]
    pub email: String,
    #[serde(rename = "signPub", deserialize_with = "go_null_as_zero")]
    pub sign_pub: String,
    #[serde(rename = "noisePub", deserialize_with = "go_null_as_zero")]
    pub noise_pub: String,
    #[serde(deserialize_with = "go_null_as_zero")]
    pub iat: i64,
    #[serde(deserialize_with = "go_null_as_zero")]
    pub exp: i64,
    #[serde(rename = "accountId", deserialize_with = "go_null_as_zero")]
    pub account_id: String,
    #[serde(deserialize_with = "go_null_as_zero")]
    pub provider: String,
}

/// A login service assertion. Its JSON form is Go's (`login.go:278-304`): `{"body":<base64url>,"sig":<base64url>}`,
/// read strictly (exactly those two members) and parsed by [`Assertion::parse_b64`].
#[derive(Clone, PartialEq, Eq)]
pub struct Assertion {
    pub body: Vec<u8>,
    pub sig: [u8; 64],
    pub claims: AssertionBody,
}

impl std::fmt::Debug for AssertionBody {
    /// The issuer, key id and times; the account's subject, email and keys stay out of logs.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AssertionBody")
            .field("v", &self.v)
            .field("iss", &self.iss)
            .field("kid", &self.kid)
            .field("iat", &self.iat)
            .field("exp", &self.exp)
            .field("provider", &self.provider)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for Assertion {
    /// The claims as [`AssertionBody`] shows them; the signed body and the signature stay out of logs.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Assertion")
            .field("claims", &self.claims)
            .finish_non_exhaustive()
    }
}

/// The assertion's wire members (Go `signedJSON`), read as `strictjson.Unmarshal` does: an object (never an array)
/// with no member but `body` and `sig`, each at most once. A missing member fails later, as an empty one does in Go.
struct SignedJsonIn {
    body: Zeroizing<String>,
    sig: Zeroizing<String>,
}

impl<'de> Deserialize<'de> for SignedJsonIn {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Members;
        impl<'de> serde::de::Visitor<'de> for Members {
            type Value = SignedJsonIn;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("an object with only body and sig")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut m: A,
            ) -> Result<SignedJsonIn, A::Error> {
                let (mut body, mut sig) = (None, None);
                while let Some(k) = m.next_key::<String>()? {
                    let slot = match k.as_str() {
                        "body" => &mut body,
                        "sig" => &mut sig,
                        _ => return Err(serde::de::Error::custom("unknown assertion member")),
                    };
                    if slot.is_some() {
                        return Err(serde::de::Error::custom("repeated assertion member"));
                    }
                    *slot = Some(Zeroizing::new(m.next_value::<String>()?));
                }
                Ok(SignedJsonIn {
                    body: body.unwrap_or_default(),
                    sig: sig.unwrap_or_default(),
                })
            }
        }
        d.deserialize_map(Members)
    }
}

#[derive(Serialize)]
struct SignedJsonOut<'a> {
    body: &'a str,
    sig: &'a str,
}

impl Serialize for Assertion {
    /// Go `Assertion.MarshalJSON` (`login.go:283-285`).
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let body = Zeroizing::new(encode_b64url(&self.body));
        let sig = Zeroizing::new(encode_b64url(&self.sig));
        SignedJsonOut {
            body: &body,
            sig: &sig,
        }
        .serialize(s)
    }
}

impl<'de> Deserialize<'de> for Assertion {
    /// Go `Assertion.UnmarshalJSON` (`login.go:288-304`); a JSON `null` never reaches it (an absent assertion).
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let SignedJsonIn { body, sig } = SignedJsonIn::deserialize(d)?;
        Self::parse_b64(&body, &sig).map_err(serde::de::Error::custom)
    }
}

/// A phone-signed temporary web session grant (`pen/internal/login/qr_transcript.go:143-163`), as message 1's
/// `tempWebGrant` carries it. Members are written in Go's order, `browserLabel` and `ipRegion` only when not empty.
/// Nothing here checks the grant: admission (lane P2-H, Go `admitTempWeb`) verifies it.
///
/// It is read as Go's plain `encoding/json` reads it, member by member in order: an object only, an unknown member
/// skipped whatever its value, a value of the wrong type (a negative or fractional time, a number where a string
/// belongs) an error even when a later repeat is valid, `null` leaving the member as it was, and a repeated member's
/// last value kept. Member names match exactly; Go also matches them case-insensitively, which this reader shares with
/// the rest of message 1 (devlog P1-A-D3).
#[derive(Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TempWebGrantV1 {
    pub v: i64,
    pub grant_id: String,
    pub account_id: String,
    pub mesh_id: String,
    pub target_node_id: String,
    pub session_id: String,
    pub nonce: String,
    pub origin: String,
    pub web_sign_pub: String,
    pub web_noise_pub: String,
    pub scope: String,
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
    pub idle_timeout_ms: u64,
    pub approver_phone_id: String,
    pub approver_sign_pub: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub browser_label: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub ip_region: String,
    pub sig: String,
}

impl<'de> Deserialize<'de> for TempWebGrantV1 {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Members;
        impl<'de> serde::de::Visitor<'de> for Members {
            type Value = TempWebGrantV1;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a temporary web grant object")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut m: A,
            ) -> Result<TempWebGrantV1, A::Error> {
                /// One member's value; `null` keeps what the member holds.
                fn set<'de, A: serde::de::MapAccess<'de>, T: Deserialize<'de>>(
                    m: &mut A,
                    slot: &mut T,
                ) -> Result<(), A::Error> {
                    if let Some(v) = m.next_value::<Option<T>>()? {
                        *slot = v;
                    }
                    Ok(())
                }
                let mut g = TempWebGrantV1::default();
                while let Some(k) = m.next_key::<String>()? {
                    match k.as_str() {
                        "v" => set(&mut m, &mut g.v)?,
                        "grantId" => set(&mut m, &mut g.grant_id)?,
                        "accountId" => set(&mut m, &mut g.account_id)?,
                        "meshId" => set(&mut m, &mut g.mesh_id)?,
                        "targetNodeId" => set(&mut m, &mut g.target_node_id)?,
                        "sessionId" => set(&mut m, &mut g.session_id)?,
                        "nonce" => set(&mut m, &mut g.nonce)?,
                        "origin" => set(&mut m, &mut g.origin)?,
                        "webSignPub" => set(&mut m, &mut g.web_sign_pub)?,
                        "webNoisePub" => set(&mut m, &mut g.web_noise_pub)?,
                        "scope" => set(&mut m, &mut g.scope)?,
                        "issuedAtMs" => set(&mut m, &mut g.issued_at_ms)?,
                        "expiresAtMs" => set(&mut m, &mut g.expires_at_ms)?,
                        "idleTimeoutMs" => set(&mut m, &mut g.idle_timeout_ms)?,
                        "approverPhoneId" => set(&mut m, &mut g.approver_phone_id)?,
                        "approverSignPub" => set(&mut m, &mut g.approver_sign_pub)?,
                        "browserLabel" => set(&mut m, &mut g.browser_label)?,
                        "ipRegion" => set(&mut m, &mut g.ip_region)?,
                        "sig" => set(&mut m, &mut g.sig)?,
                        _ => {
                            m.next_value::<serde::de::IgnoredAny>()?;
                        }
                    }
                }
                Ok(g)
            }
        }
        d.deserialize_map(Members)
    }
}

impl std::fmt::Debug for TempWebGrantV1 {
    /// The grant's ids and times; its session id, nonce and signature stay out of logs.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TempWebGrantV1")
            .field("v", &self.v)
            .field("grant_id", &self.grant_id)
            .field("target_node_id", &self.target_node_id)
            .field("scope", &self.scope)
            .field("issued_at_ms", &self.issued_at_ms)
            .field("expires_at_ms", &self.expires_at_ms)
            .finish_non_exhaustive()
    }
}

/// Strict JSON object duplicate-key detector (`pen/internal/strictjson/strictjson.go`).
/// Rejects duplicate keys at any object nesting level, plus trailing non-whitespace tokens.
fn check_strict_json_no_duplicate_keys(raw: &[u8]) -> Result<(), LoginError> {
    struct NoDupVisitor;

    impl<'de> serde::de::Visitor<'de> for NoDupVisitor {
        type Value = ();
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("strict JSON value with distinct object keys")
        }
        fn visit_bool<E>(self, _: bool) -> Result<(), E> {
            Ok(())
        }
        fn visit_i64<E>(self, _: i64) -> Result<(), E> {
            Ok(())
        }
        fn visit_u64<E>(self, _: u64) -> Result<(), E> {
            Ok(())
        }
        fn visit_f64<E>(self, _: f64) -> Result<(), E> {
            Ok(())
        }
        fn visit_str<E>(self, _: &str) -> Result<(), E> {
            Ok(())
        }
        fn visit_unit<E>(self) -> Result<(), E> {
            Ok(())
        }
        fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
            while seq.next_element_seed(NoDupSeed)?.is_some() {}
            Ok(())
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
            let mut seen = HashSet::new();
            while let Some(k) = map.next_key::<String>()? {
                if !seen.insert(k) {
                    return Err(serde::de::Error::custom("duplicate JSON object key"));
                }
                map.next_value_seed(NoDupSeed)?;
            }
            Ok(())
        }
    }

    struct NoDupSeed;
    impl<'de> serde::de::DeserializeSeed<'de> for NoDupSeed {
        type Value = ();
        fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
            d.deserialize_any(NoDupVisitor)
        }
    }

    let mut de = serde_json::Deserializer::from_slice(raw);
    serde::de::DeserializeSeed::deserialize(NoDupSeed, &mut de)
        .map_err(|e| LoginError::Malformed(e.to_string()))?;
    de.end().map_err(|e| LoginError::Malformed(e.to_string()))
}

impl Assertion {
    pub fn parse_b64(body_b64: &str, sig_b64: &str) -> Result<Self, LoginError> {
        let body = decode_b64url(body_b64)?;
        let sig_vec = decode_b64url(sig_b64)?;
        if sig_vec.len() != 64 || body.len() > MAX_ASSERTION_BYTES {
            return Err(LoginError::Malformed(
                "bad assertion encoding or size".into(),
            ));
        }
        check_strict_json_no_duplicate_keys(&body)?;
        if body.trim_ascii_start().first() != Some(&b'{') {
            // Go's strictjson reads one object (`strictjson.Keys`); serde would also take a struct as an array.
            return Err(LoginError::Malformed(
                "assertion body is not an object".into(),
            ));
        }
        let claims: AssertionBody =
            serde_json::from_slice(&body).map_err(|e| LoginError::Malformed(e.to_string()))?;
        let sig: [u8; 64] = sig_vec
            .try_into()
            .map_err(|_| LoginError::Malformed("bad signature length".into()))?;
        Ok(Self { body, sig, claims })
    }

    pub fn hash(&self) -> String {
        assertion_hash(&self.body)
    }

    /// Verify signature and body structural invariants (`pen/internal/login/login.go:335-363`).
    pub fn verify(&self, key: &LoginKey) -> Result<(), LoginError> {
        let pub_key = key.decode_checked()?;
        let b = &self.claims;
        if b.v != 1 || b.kid != key.kid {
            return Err(LoginError::UnknownKid);
        }
        verify_ed25519(&pub_key, &assertion_digest(&self.body), &self.sig)
            .map_err(|_| LoginError::BadSignature)?;
        if b.sub.is_empty()
            || b.email.len() > MAX_EMAIL_BYTES
            || !is_printable(&b.sub)
            || !is_printable(&b.email)
            || b.exp.checked_sub(b.iat) != Some(ASSERTION_LIFETIME_SECS)
        {
            return Err(LoginError::Malformed("invalid assertion body".into()));
        }
        if !b.account_id.is_empty() && !valid_account_id(&b.account_id) {
            return Err(LoginError::Malformed("invalid accountId".into()));
        }
        if !b.provider.is_empty() && !valid_provider(&b.provider) {
            return Err(LoginError::Malformed("invalid provider".into()));
        }
        let _ = decode_key_32(&b.sign_pub)?;
        let _ = decode_key_32(&b.noise_pub)?;
        Ok(())
    }

    /// Full check against a mesh binding and wall-clock `now_unix` (`pen/internal/login/login.go:369-400`).
    pub fn check(&self, binding: &LoginBinding, now_unix: i64) -> Result<(), LoginError> {
        self.verify(&binding.key)?;
        if self.claims.iss != binding.login_url {
            return Err(LoginError::WrongIssuer);
        }
        if let Some(ref bound_acct) = binding.account_id
            && !bound_acct.is_empty()
        {
            if self.claims.account_id.is_empty() || self.claims.account_id != *bound_acct {
                return Err(LoginError::WrongAccount);
            }
        } else {
            let a_prov = if self.claims.provider.is_empty() {
                PROVIDER_GOOGLE
            } else {
                self.claims.provider.as_str()
            };
            let b_prov = binding
                .provider
                .as_deref()
                .filter(|p| !p.is_empty())
                .unwrap_or(PROVIDER_GOOGLE);
            if self.claims.sub != binding.sub || a_prov != b_prov {
                return Err(LoginError::WrongAccount);
            }
        }
        if self.claims.iat > now_unix.saturating_add(ASSERTION_SKEW_SECS) {
            return Err(LoginError::NotYetValid);
        }
        if now_unix >= self.claims.exp.saturating_add(ASSERTION_SKEW_SECS) {
            return Err(LoginError::Expired);
        }
        Ok(())
    }

    pub fn for_keys(&self, sign_pub: &[u8; 32], noise_pub: &[u8; 32]) -> bool {
        self.claims.sign_pub == encode_b64url(sign_pub)
            && self.claims.noise_pub == encode_b64url(noise_pub)
    }
}
