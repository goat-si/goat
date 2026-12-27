//! Service delivery (`pen/internal/daemon/services.go`) and the non-member identity lines
//! (`pen/internal/daemon/identityline.go`).

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use zeroize::Zeroizing;

/// Decodes a canonical 32-byte service key, `pen/internal/daemon/services.go:77-86`. The decoder's scratch copy is
/// wiped; for a secret (a PSK, a registration key) use [`decode_secret32`], whose result is wiped too.
pub fn decode_key32(s: &str) -> Option<[u8; 32]> {
    decode_secret32(s).map(|k| *k)
}

/// [`decode_key32`] for a secret: the result is wiped when dropped, and so is every intermediate copy.
pub fn decode_secret32(s: &str) -> Option<Zeroizing<[u8; 32]>> {
    if s.len() != 43 {
        return None;
    }
    let mut out = Zeroizing::new([0u8; 32]);
    // 43 characters decode to at most 33 bytes (the decoder's bound); a canonical key fills exactly 32.
    let mut scratch = Zeroizing::new([0u8; 33]);
    let n = URL_SAFE_NO_PAD
        .decode_slice(s, scratch.as_mut_slice())
        .ok()?;
    if n != 32 {
        return None;
    }
    out.copy_from_slice(&scratch[..32]);
    Some(out)
}

/// Checks a service invite ID, `pen/internal/daemon/identityline.go:136-142`.
pub fn valid_invite_id(s: &str) -> bool {
    s.len() == 16 && URL_SAFE_NO_PAD.decode(s).is_ok_and(|b| b.len() == 12)
}

/// Checks a lowercase base32 node or mesh ID, `pen/internal/daemon/services.go:482-492`.
pub fn valid_id(s: &str) -> bool {
    s.len() == 26
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || (b'2'..=b'7').contains(&c))
}

/// Checks a service name, `pen/internal/daemon/services.go:59-74`.
pub fn valid_service_name(s: &str) -> bool {
    (1..=32).contains(&s.len())
        && s != "pen"
        && s.as_bytes()[0].is_ascii_lowercase()
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

/// The service streams a relay carries as control (contract "Relay metering"): GOAT 2's own link and its Raft group. A
/// host serves these names, and a Pen node dials them as control sessions, so they are never charged as metered bytes.
pub const CONTROL_SERVICES: &[&str] = &["goat2", "goat2-raft"];

/// Encodes delivery line one, `pen/internal/daemon/services.go:366-367`.
pub fn service_challenge_line(nonce: &[u8; 32]) -> String {
    format!("PENSVC/1 {}\n", URL_SAFE_NO_PAD.encode(nonce))
}

/// Parses delivery line two, `pen/internal/daemon/services.go:427-437`.
pub fn parse_answer(line: &[u8]) -> Option<([u8; 32], [u8; 32])> {
    if line.len() != 88 || line[43] != b' ' || line[87] != b'\n' {
        return None;
    }
    Some((
        decode_key32(std::str::from_utf8(&line[..43]).ok()?)?,
        decode_key32(std::str::from_utf8(&line[44..87]).ok()?)?,
    ))
}

/// Computes the delivery proof, `pen/internal/daemon/services.go:440-448`. The padded key and both pads are wiped.
pub fn service_mac(key: &[u8], label: &str, parts: &[&[u8]]) -> [u8; 32] {
    use sha2::{Digest, Sha256, digest::generic_array::GenericArray};
    // HMAC-SHA256 (RFC 2104): a key longer than the 64-byte block is hashed first, a shorter one is zero-padded.
    let mut block = Zeroizing::new([0u8; 64]);
    if key.len() > 64 {
        let mut hashed = Sha256::new();
        hashed.update(key);
        hashed.finalize_into(GenericArray::from_mut_slice(&mut block[..32]));
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let mut pad = Zeroizing::new([0u8; 64]);
    xor_into(&mut pad, &block, 0x36);
    let mut inner = Sha256::new();
    inner.update(pad.as_slice());
    inner.update(label.as_bytes());
    for part in parts {
        inner.update(part);
    }
    let inner = inner.finalize();
    xor_into(&mut pad, &block, 0x5c);
    let mut outer = Sha256::new();
    outer.update(pad.as_slice());
    outer.update(inner);
    outer.finalize().into()
}

/// Writes the block XOR the pad byte into the pad in place, so no unwiped pad copy is made.
fn xor_into(pad: &mut [u8; 64], block: &[u8; 64], with: u8) {
    for (p, k) in pad.iter_mut().zip(block) {
        *p = k ^ with;
    }
}

/// Encodes delivery line three, `pen/internal/daemon/services.go:396-397`.
pub fn service_identity_line(identity: &[u8], mac: &[u8; 32]) -> Vec<u8> {
    let mut line = identity.to_vec();
    line.push(b' ');
    line.extend_from_slice(URL_SAFE_NO_PAD.encode(mac).as_bytes());
    line.push(b'\n');
    line
}

/// Renders the pairing caller identity, `pen/internal/daemon/identityline.go:48-61`.
pub fn pairing_identity_line(
    mesh: &str,
    node: &str,
    invite: &str,
    noise: &str,
    sas: &str,
    service: &str,
) -> Option<String> {
    if !valid_id(mesh)
        || !valid_id(node)
        || !valid_service_name(service)
        || !valid_invite_id(invite)
        || decode_key32(noise).is_none()
        || decode_key32(sas).is_none()
    {
        return None;
    }
    Some(format!(
        r#"{{"v":1,"mesh":"{mesh}","self":"{node}","pairing":{{"invite":"{invite}","noisePub":"{noise}","sas":"{sas}"}},"stream":"{service}"}}"#
    ))
}

/// Renders the client caller identity, `pen/internal/daemon/identityline.go:31-45`.
pub fn client_identity_line(
    mesh: &str,
    node: &str,
    id: &str,
    noise: &str,
    service: &str,
    account_verified: bool,
) -> Option<String> {
    let valid_client = if account_verified {
        id.strip_prefix("web-acct:").is_some_and(|suffix| {
            suffix.len() == 16
                && suffix
                    .bytes()
                    .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        })
    } else {
        valid_id(id)
    };
    if !valid_id(mesh)
        || !valid_id(node)
        || !valid_service_name(service)
        || !valid_client
        || decode_key32(noise).is_none()
    {
        return None;
    }
    let verified = if account_verified {
        ",\"accountVerified\":true"
    } else {
        ""
    };
    Some(format!(
        r#"{{"v":1,"mesh":"{mesh}","self":"{node}","client":{{"id":"{id}","noisePub":"{noise}"{verified}}},"stream":"{service}"}}"#
    ))
}

/// The caller fields in a member identity, `pen/internal/daemon/services.go:465-477`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MemberIdentity<'a> {
    /// Caller's node ID, `pen/internal/daemon/services.go:466`.
    pub node_id: &'a str,
    /// Caller's signing key, `pen/internal/daemon/services.go:471`.
    pub sign_pub: &'a str,
    /// Caller's Noise key, `pen/internal/daemon/services.go:471`.
    pub noise_pub: &'a str,
    /// Caller's node name, `pen/internal/daemon/services.go:476`.
    pub name: &'a str,
}

/// Renders the member identity, `pen/internal/daemon/services.go:464-479`.
pub fn member_identity_line(
    mesh: &str,
    node: &str,
    caller: &MemberIdentity<'_>,
    service: &str,
) -> Option<String> {
    if !valid_id(mesh)
        || !valid_id(node)
        || !valid_id(caller.node_id)
        || decode_key32(caller.sign_pub).is_none()
        || decode_key32(caller.noise_pub).is_none()
        || !crate::identity::valid_node_name(caller.name)
        || !valid_service_name(service)
    {
        return None;
    }
    Some(format!(
        r#"{{"v":1,"mesh":"{mesh}","self":"{node}","caller":{{"nodeId":"{}","signPub":"{}","noisePub":"{}","name":"{}"}},"stream":"{service}"}}"#,
        caller.node_id, caller.sign_pub, caller.noise_pub, caller.name
    ))
}
