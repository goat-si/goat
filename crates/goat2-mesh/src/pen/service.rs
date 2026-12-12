//! The program side of a Pen 2 local delivery, line by line: line 1 in, line 2 out, line 3 in
//! (pen/protocol/CONTRACT.md "Local delivery"). Ported from v1 `packages/pen-protocol/src/service.ts:6-152`
//! @ 916b5ccc1b2. v1 read only the member form of line 3 (service.test.ts, servicePair.test.ts:223-224); this
//! reads all three forms of CONTRACT.md "Identity line forms" (member, listed client, pairing), each exactly as
//! the Go node renders it (pen/internal/daemon/identityline.go), so a phone's stream can reach the host (R-D phone
//! design, docs/design/mesh-phones.md). The MAC labels carry the channel's protocol tag (`goat2-pen-svc/1` or
//! `goat2-dev-pen-svc/1`, pen/internal/daemon/services.go:333,347).

use hmac::{Hmac, Mac as _};
use sha2::Sha256;

use super::home::PenChannel;
use super::key::{ServiceKey, decode_key32, encode_key32, valid_service_name};

/// Line 1 is read with this cap, LF included (service.ts:6).
pub const SERVICE_LINE1_CAP: usize = 128;
/// Line 3 is read with this cap, LF included (service.ts:7).
pub const SERVICE_LINE3_CAP: usize = 2200;

/// The calling member as the node's view holds it (service.ts:9-14).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceCaller {
    pub node_id: String,
    pub sign_pub: String,
    pub noise_pub: String,
    pub name: String,
}

/// A listed client (a phone) or a same-account verified browser client admitted by local Pen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceClient {
    pub id: String,
    pub noise_pub: String,
    pub account_verified: bool,
}

/// A pairing handshake on one of this registration's service invites: the initiator's static key and the
/// handshake's sas (the six-digit code both screens show is derived from it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServicePairing {
    pub invite: String,
    pub noise_pub: String,
    pub sas: String,
}

/// An ephemeral QR-approved temporary web session (`v: 2` `"tempWeb"` identity line).
/// Mutually exclusive with `ServiceClient` so older `v: 1` hosts fail closed and a temporary web
/// session can never downgrade to `Owner` or `AccountVerifiedBrowser`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceTempWeb {
    pub session_id: String,
    pub noise_pub: String,
    pub origin: String,
    pub expires_at_ms: u64,
    pub idle_timeout_ms: u64,
    pub approver_phone_id: String,
}

/// Who a delivery comes from: exactly one of the four mutually exclusive forms of line 3.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServiceFrom {
    Member(ServiceCaller),
    Client(ServiceClient),
    Pairing(ServicePairing),
    TemporaryWeb(ServiceTempWeb),
}

/// A verified line 3 (service.ts:16-21).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceIdentity {
    pub mesh: String,
    pub self_id: String,
    pub from: ServiceFrom,
    pub stream: String,
}

impl ServiceIdentity {
    /// The calling member, when the delivery is a member's (never a phone's or a pairing's).
    pub fn caller(&self) -> Option<&ServiceCaller> {
        match &self.from {
            ServiceFrom::Member(c) => Some(c),
            _ => None,
        }
    }

    /// The key the live caps count under: one per member node, listed client or pairing key, never shared
    /// between two forms (a client id is 26 base32 characters like a node id).
    pub fn cap_key(&self) -> String {
        match &self.from {
            ServiceFrom::Member(c) => c.node_id.clone(),
            ServiceFrom::Client(c) => format!("client:{}", c.id),
            ServiceFrom::Pairing(p) => format!("pairing:{}", p.noise_pub),
            ServiceFrom::TemporaryWeb(t) => format!("tempweb:{}", t.session_id),
        }
    }
}

/// What a program checks line 3 against (service.ts:82-90).
pub struct ServicePin<'a> {
    pub channel: PenChannel,
    pub key: &'a ServiceKey,
    pub name: &'a str,
    pub nd: [u8; 32],
    pub ng: [u8; 32],
    /// The mesh id and node id this program pinned for its machine.
    pub mesh: &'a str,
    pub self_id: &'a str,
}

/// Why a line was refused. It never carries line bytes, so no proof or key reaches a log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ServiceLineError {
    #[error("line over its cap")]
    OverCap,
    #[error("line does not end in LF")]
    NoLf,
    #[error("line holds a byte outside printable ASCII")]
    NotAscii,
    #[error("line 1 is not PENSVC/1 <Nd>")]
    BadHello,
    #[error("line 3 is not <J> <B>")]
    BadShape,
    #[error("line 3 does not prove the registered key")]
    WrongProof,
    #[error("J is not the exact identity line")]
    NotCanonical,
    #[error("J names another mesh or node")]
    OtherNode,
    #[error("J names another service")]
    OtherService,
}

fn mac(key: &ServiceKey, label: &str, parts: &[&[u8]]) -> Hmac<Sha256> {
    // HMAC zero-pads a key shorter than the 64-byte SHA-256 block (RFC 2104): same output.
    let mut padded_key = [0u8; 64];
    padded_key[..32].copy_from_slice(key.bytes());
    let mut h = <Hmac<Sha256> as hmac::digest::KeyInit>::new(&padded_key.into());
    h.update(label.as_bytes());
    for p in parts {
        h.update(p);
    }
    h
}

/// The line without its LF, after the cap, LF and printable-ASCII checks (service.ts:51-61).
fn ascii(line: &[u8], cap: usize) -> Result<&str, ServiceLineError> {
    if line.len() > cap {
        return Err(ServiceLineError::OverCap);
    }
    let Some((&b'\n', body)) = line.split_last() else {
        return Err(ServiceLineError::NoLf);
    };
    if !body.iter().all(|c| (32..=126).contains(c)) {
        return Err(ServiceLineError::NotAscii);
    }
    std::str::from_utf8(body).map_err(|_| ServiceLineError::NotAscii)
}

/// Line 1, `PENSVC/1 Nd` LF: returns Nd (service.ts:63-69).
pub fn parse_service_hello(line: &[u8]) -> Result<[u8; 32], ServiceLineError> {
    let text = ascii(line, SERVICE_LINE1_CAP)?;
    text.strip_prefix("PENSVC/1 ")
        .and_then(decode_key32)
        .ok_or(ServiceLineError::BadHello)
}

/// Line 2, `Ng SP A` LF, for a fresh Ng (service.ts:71-80).
pub fn service_answer(
    channel: PenChannel,
    key: &ServiceKey,
    name: &str,
    nd: &[u8; 32],
    ng: &[u8; 32],
) -> Vec<u8> {
    let label = format!("{}-svc/1 {name}", channel.proto());
    let a: [u8; 32] = mac(key, &label, &[nd, ng]).finalize().into_bytes().into();
    format!("{} {}\n", encode_key32(ng), encode_key32(&a)).into_bytes()
}

fn is_id(s: &str) -> bool {
    s.len() == 26
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || (b'2'..=b'7').contains(&c))
}

/// `"web-acct:"` followed by 16 lowercase hex characters: derived id for an account-verified browser client.
fn is_web_acct_id(s: &str) -> bool {
    let Some(hex) = s.strip_prefix("web-acct:") else {
        return false;
    };
    hex.len() == 16
        && hex
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

/// 1 to 32 of `a-z 0-9 _ . -`, starting with a letter or digit (service.ts:25).
fn is_node_name(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 32
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter().all(|c| {
            c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'_' | b'.' | b'-')
        })
}

/// 16 canonical base64url characters that decode to 12 bytes: a service invite id (identityline.go validInviteID).
fn is_invite_id(s: &str) -> bool {
    use base64::Engine as _;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    s.len() == 16
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
        && URL_SAFE_NO_PAD
            .decode(s)
            .is_ok_and(|b| b.len() == 12 && URL_SAFE_NO_PAD.encode(&b) == s)
}

/// 12 to 64 base64url characters: an ephemeral temporary web session id.
fn is_temp_web_session_id(s: &str) -> bool {
    (12..=64).contains(&s.len())
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}

/// Strict canonical ASCII origin (`https://host[:port]` or loopback `http://127.0.0.1[:port]` /
/// `http://localhost[:port]` for tests), with zero JSON-escaping characters.
fn is_temp_web_origin(s: &str) -> bool {
    let rest = if let Some(r) = s.strip_prefix("https://") {
        r
    } else if let Some(r) = s.strip_prefix("http://127.0.0.1") {
        if r.is_empty() || r.starts_with(':') {
            return s.len() <= 64 && r.bytes().all(|b| b.is_ascii_digit() || b == b':');
        }
        return false;
    } else if let Some(r) = s.strip_prefix("http://localhost") {
        if r.is_empty() || r.starts_with(':') {
            return s.len() <= 64 && r.bytes().all(|b| b.is_ascii_digit() || b == b':');
        }
        return false;
    } else {
        return false;
    };
    !rest.is_empty()
        && s.len() <= 256
        && rest.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'-' | b':')
        })
}

/// The one rendering a node writes for each form (service.ts:92-101, identityline.go). Every value comes from an
/// alphabet that needs no JSON escaping, so the text is built directly.
fn canonical(i: &ServiceIdentity) -> String {
    match &i.from {
        ServiceFrom::Member(c) => format!(
            r#"{{"v":1,"mesh":"{}","self":"{}","caller":{{"nodeId":"{}","signPub":"{}","noisePub":"{}","name":"{}"}},"stream":"{}"}}"#,
            i.mesh, i.self_id, c.node_id, c.sign_pub, c.noise_pub, c.name, i.stream
        ),
        ServiceFrom::Client(c) => {
            if c.account_verified {
                format!(
                    r#"{{"v":1,"mesh":"{}","self":"{}","client":{{"id":"{}","noisePub":"{}","accountVerified":true}},"stream":"{}"}}"#,
                    i.mesh, i.self_id, c.id, c.noise_pub, i.stream
                )
            } else {
                format!(
                    r#"{{"v":1,"mesh":"{}","self":"{}","client":{{"id":"{}","noisePub":"{}"}},"stream":"{}"}}"#,
                    i.mesh, i.self_id, c.id, c.noise_pub, i.stream
                )
            }
        }
        ServiceFrom::Pairing(p) => format!(
            r#"{{"v":1,"mesh":"{}","self":"{}","pairing":{{"invite":"{}","noisePub":"{}","sas":"{}"}},"stream":"{}"}}"#,
            i.mesh, i.self_id, p.invite, p.noise_pub, p.sas, i.stream
        ),
        ServiceFrom::TemporaryWeb(t) => format!(
            r#"{{"v":2,"mesh":"{}","self":"{}","tempWeb":{{"sessionId":"{}","noisePub":"{}","origin":"{}","expiresAtMs":{},"idleTimeoutMs":{},"approverPhoneId":"{}"}},"stream":"{}"}}"#,
            i.mesh,
            i.self_id,
            t.session_id,
            t.noise_pub,
            t.origin,
            t.expires_at_ms,
            t.idle_timeout_ms,
            t.approver_phone_id,
            i.stream
        ),
    }
}

/// Each value of a form inside its alphabet.
fn valid_from(from: &ServiceFrom) -> bool {
    match from {
        ServiceFrom::Member(c) => {
            is_id(&c.node_id)
                && decode_key32(&c.sign_pub).is_some()
                && decode_key32(&c.noise_pub).is_some()
                && is_node_name(&c.name)
        }
        ServiceFrom::Client(c) => {
            let id_ok = if c.account_verified {
                is_web_acct_id(&c.id)
            } else {
                is_id(&c.id)
            };
            id_ok && decode_key32(&c.noise_pub).is_some()
        }
        ServiceFrom::Pairing(p) => {
            is_invite_id(&p.invite)
                && decode_key32(&p.noise_pub).is_some()
                && decode_key32(&p.sas).is_some()
        }
        ServiceFrom::TemporaryWeb(t) => {
            is_temp_web_session_id(&t.session_id)
                && decode_key32(&t.noise_pub).is_some()
                && is_temp_web_origin(&t.origin)
                && t.expires_at_ms > 0
                && t.idle_timeout_ms > 0
                && is_id(&t.approver_phone_id)
        }
    }
}

/// Line 3, `J SP B` LF: B verified in constant time over J's exact bytes, then J must be exactly the
/// canonical rendering of valid values in one of the three forms (no unknown, missing, duplicate or reordered
/// member, no second form and no whitespace) and name the pinned mesh, node and this service (service.ts:108-152).
pub fn verify_service_identity(
    line: &[u8],
    pin: &ServicePin<'_>,
) -> Result<ServiceIdentity, ServiceLineError> {
    let text = ascii(line, SERVICE_LINE3_CAP)?;
    let (j, b) = match text.rfind(' ') {
        Some(sp) if sp > 0 => (&text[..sp], &text[sp + 1..]),
        _ => return Err(ServiceLineError::BadShape),
    };
    let b = decode_key32(b).ok_or(ServiceLineError::BadShape)?;
    let label = format!("{}-svc/1 pen", pin.channel.proto());
    mac(pin.key, &label, &[&pin.nd, &pin.ng, j.as_bytes()])
        .verify_slice(&b)
        .map_err(|_| ServiceLineError::WrongProof)?;
    let v: serde_json::Value =
        serde_json::from_str(j).map_err(|_| ServiceLineError::NotCanonical)?;
    let s = |o: &serde_json::Value, k: &str| -> Result<String, ServiceLineError> {
        o.get(k)
            .and_then(|x| x.as_str())
            .map(str::to_owned)
            .ok_or(ServiceLineError::NotCanonical)
    };
    let object = |k: &str| v.get(k).filter(|c| c.is_object());
    let u = |o: &serde_json::Value, k: &str| -> Result<u64, ServiceLineError> {
        o.get(k)
            .and_then(|x| x.as_u64())
            .ok_or(ServiceLineError::NotCanonical)
    };
    let ver = v
        .get("v")
        .and_then(|x| x.as_u64())
        .ok_or(ServiceLineError::NotCanonical)?;
    // Mutually exclusive versioned forms: v=1 carries caller|client|pairing, v=2 carries tempWeb only.
    let from = match ver {
        1 => {
            if let Some(c) = object("caller") {
                ServiceFrom::Member(ServiceCaller {
                    node_id: s(c, "nodeId")?,
                    sign_pub: s(c, "signPub")?,
                    noise_pub: s(c, "noisePub")?,
                    name: s(c, "name")?,
                })
            } else if let Some(c) = object("client") {
                let account_verified = match c.get("accountVerified") {
                    None => false,
                    Some(flag) => match flag.as_bool() {
                        Some(true) => true,
                        _ => return Err(ServiceLineError::NotCanonical),
                    },
                };
                ServiceFrom::Client(ServiceClient {
                    id: s(c, "id")?,
                    noise_pub: s(c, "noisePub")?,
                    account_verified,
                })
            } else if let Some(p) = object("pairing") {
                ServiceFrom::Pairing(ServicePairing {
                    invite: s(p, "invite")?,
                    noise_pub: s(p, "noisePub")?,
                    sas: s(p, "sas")?,
                })
            } else {
                return Err(ServiceLineError::NotCanonical);
            }
        }
        2 => {
            let Some(t) = object("tempWeb") else {
                return Err(ServiceLineError::NotCanonical);
            };
            ServiceFrom::TemporaryWeb(ServiceTempWeb {
                session_id: s(t, "sessionId")?,
                noise_pub: s(t, "noisePub")?,
                origin: s(t, "origin")?,
                expires_at_ms: u(t, "expiresAtMs")?,
                idle_timeout_ms: u(t, "idleTimeoutMs")?,
                approver_phone_id: s(t, "approverPhoneId")?,
            })
        }
        _ => return Err(ServiceLineError::NotCanonical),
    };
    let identity = ServiceIdentity {
        mesh: s(&v, "mesh")?,
        self_id: s(&v, "self")?,
        from,
        stream: s(&v, "stream")?,
    };
    let valid = is_id(&identity.mesh)
        && is_id(&identity.self_id)
        && valid_from(&identity.from)
        && valid_service_name(&identity.stream);
    if !valid || canonical(&identity) != j {
        return Err(ServiceLineError::NotCanonical);
    }
    if identity.mesh != pin.mesh || identity.self_id != pin.self_id {
        return Err(ServiceLineError::OtherNode);
    }
    if identity.stream != pin.name {
        return Err(ServiceLineError::OtherService);
    }
    Ok(identity)
}

#[cfg(test)]
#[path = "service_tests.rs"]
pub(crate) mod tests;
