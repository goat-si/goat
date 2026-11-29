//! The program side of a Pen 2 local delivery, line by line: line 1 in, line 2 out, line 3 in
//! (pen/protocol/CONTRACT.md "Local delivery"). Ported from v1 `packages/pen-protocol/src/service.ts:6-152`
//! @ 916b5ccc1b2. Like v1 it reads only the member form of line 3 (v1 service.test.ts and
//! servicePair.test.ts:223-224 refuse the client and pairing forms); the MAC labels carry the channel's
//! protocol tag (`goat2-pen-svc/1` or `goat2-dev-pen-svc/1`, pen/internal/daemon/services.go:333,347).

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

/// A verified line 3 (service.ts:16-21).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceIdentity {
    pub mesh: String,
    pub self_id: String,
    pub caller: ServiceCaller,
    pub stream: String,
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
    let mut h = <Hmac<Sha256>>::new_from_slice(key.bytes()).expect("HMAC takes any key length");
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
    Ok(std::str::from_utf8(body).expect("printable ASCII is UTF-8"))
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

/// The one rendering a node writes (service.ts:92-101). Every value comes from an alphabet that needs
/// no JSON escaping, so the text is built directly.
fn canonical(i: &ServiceIdentity) -> String {
    let c = &i.caller;
    format!(
        r#"{{"v":1,"mesh":"{}","self":"{}","caller":{{"nodeId":"{}","signPub":"{}","noisePub":"{}","name":"{}"}},"stream":"{}"}}"#,
        i.mesh, i.self_id, c.node_id, c.sign_pub, c.noise_pub, c.name, i.stream
    )
}

/// Line 3, `J SP B` LF: B verified in constant time over J's exact bytes, then J must be exactly the
/// canonical rendering of valid values (no unknown, missing, duplicate or reordered member and no
/// whitespace) and name the pinned mesh, node and this service (service.ts:108-152).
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
    let caller = v
        .get("caller")
        .filter(|c| c.is_object())
        .ok_or(ServiceLineError::NotCanonical)?;
    let identity = ServiceIdentity {
        mesh: s(&v, "mesh")?,
        self_id: s(&v, "self")?,
        caller: ServiceCaller {
            node_id: s(caller, "nodeId")?,
            sign_pub: s(caller, "signPub")?,
            noise_pub: s(caller, "noisePub")?,
            name: s(caller, "name")?,
        },
        stream: s(&v, "stream")?,
    };
    let valid = is_id(&identity.mesh)
        && is_id(&identity.self_id)
        && is_id(&identity.caller.node_id)
        && decode_key32(&identity.caller.sign_pub).is_some()
        && decode_key32(&identity.caller.noise_pub).is_some()
        && is_node_name(&identity.caller.name)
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
