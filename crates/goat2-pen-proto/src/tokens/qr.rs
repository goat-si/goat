//! The pairing QR writer (pen/protocol/CONTRACT.md "Pairing QR"): the program's half of the codec whose reader is the
//! facade's [`crate::wire::decode_pairing_qr`]. It never writes a code that reader refuses: after laying out the
//! bytes it runs the reader on them (expiry aside) and returns the reader's refusal unchanged.

use crate::wire::{
    PAIR_QR_MAX_DIRECT, PAIR_QR_VERSION_V1, PAIR_QR_VERSION_V2, PairingQrError, decode_pairing_qr,
    is_allowed_qr_direct_ip,
};
use data_encoding::BASE32_NOPAD;
use std::net::{IpAddr, SocketAddr};
use zeroize::{Zeroize as _, Zeroizing};

/// What a pairing QR carries. The secret is borrowed, never copied into the fields, and `Debug` leaves it out.
#[derive(Clone, Eq, PartialEq)]
pub struct PairingQrFields<'a> {
    /// 1, or 2 (CONTRACT v1.7) for direct addresses or no relay; see [`pairing_qr_version`].
    pub version: u8,
    /// The node id: 26 lowercase base32 characters.
    pub node_id: &'a str,
    /// The node's Noise key (never all zero).
    pub server_noise_pub: [u8; 32],
    /// The invite secret `S`.
    pub secret: &'a [u8; 32],
    /// The invite's expiry, Unix seconds.
    pub expires_at: u32,
    /// 0 to 2 relay URLs, written as given (https or wss, port 443 or none, on the allowlist).
    pub relays: &'a [&'a str],
    /// 0 to 4 direct addresses (version 2 only).
    pub direct: &'a [SocketAddr],
}

impl std::fmt::Debug for PairingQrFields<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PairingQrFields")
            .field("version", &self.version)
            .field("node_id", &self.node_id)
            .field("server_noise_pub", &self.server_noise_pub)
            .field("secret", &"<redacted>")
            .field("expires_at", &self.expires_at)
            .field("relays", &self.relays)
            .field("direct", &self.direct)
            .finish()
    }
}

fn refused(code: &'static str, message: &'static str) -> PairingQrError {
    PairingQrError::Rejected { code, message }
}

/// The version a program writes (CONTRACT "Pairing QR"): 1 when it has no address to give, so a phone that reads only
/// version 1 still pairs, else 2.
pub fn pairing_qr_version(direct: &[SocketAddr]) -> u8 {
    if direct.is_empty() {
        PAIR_QR_VERSION_V1
    } else {
        PAIR_QR_VERSION_V2
    }
}

/// The direct addresses a program puts in a code (CONTRACT "Pairing QR"): the ones a reader accepts (private or
/// Tailscale, port 1 to 65535, each once), Tailscale IPv4 (`100.64.0.0/10`) first, then Tailscale IPv6
/// (`fd7a:115c:a1e0::/48`), then the other IPv4 and the other IPv6 addresses, each group in the given order; at most 4.
pub fn pairing_qr_direct(addrs: &[SocketAddr]) -> Vec<SocketAddr> {
    let group = |a: &SocketAddr| match a.ip() {
        IpAddr::V4(v4) if v4.octets()[0] == 100 && (64..=127).contains(&v4.octets()[1]) => 0,
        IpAddr::V6(v6) if v6.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0] => 1,
        IpAddr::V4(_) => 2,
        IpAddr::V6(_) => 3,
    };
    let mut seen = std::collections::HashSet::new();
    let mut usable: Vec<SocketAddr> = addrs
        .iter()
        .map(|a| SocketAddr::new(a.ip(), a.port()))
        .filter(|a| a.port() != 0 && is_allowed_qr_direct_ip(a.ip()) && seen.insert(*a))
        .collect();
    usable.sort_by_key(group);
    usable.truncate(PAIR_QR_MAX_DIRECT);
    usable
}

/// Writes a pairing QR payload (the bytes a `<scheme>://pair?pen=` link carries, see
/// [`crate::wire::format_pairing_link`]). Refuses, with the reader's error codes, anything the reader would refuse
/// against `compiled_relays` except expiry, plus a node id that is not canonical (`node-id`), a version 1 code with
/// direct addresses (`direct-count`) and an IPv6 address with a scope or flow label (`direct-address`).
///
/// The payload carries the secret, so it is returned in a buffer wiped on drop; a refused one is wiped too, and so is
/// the secret in the reader's own copy.
pub fn encode_pairing_qr(
    fields: &PairingQrFields<'_>,
    compiled_relays: &[&str],
) -> Result<Zeroizing<Vec<u8>>, PairingQrError> {
    let version = fields.version;
    if version != PAIR_QR_VERSION_V1 && version != PAIR_QR_VERSION_V2 {
        return Err(refused("version", "unknown pairing QR version"));
    }
    let node_id = (fields.node_id.len() == 26
        && fields
            .node_id
            .bytes()
            .all(|c| c.is_ascii_lowercase() || (b'2'..=b'7').contains(&c)))
    .then(|| {
        BASE32_NOPAD
            .decode(fields.node_id.to_ascii_uppercase().as_bytes())
            .ok()
    })
    .flatten()
    .filter(|id| id.len() == 16 && BASE32_NOPAD.encode(id).to_ascii_lowercase() == fields.node_id)
    .ok_or_else(|| refused("node-id", "node id is not 26 canonical base32 characters"))?;
    if version == PAIR_QR_VERSION_V1 && !fields.direct.is_empty() {
        return Err(refused(
            "direct-count",
            "a version 1 pairing QR names no direct address",
        ));
    }
    // As packages/pen-protocol/src/client/pairing.ts encodePairQr: count and length first, so a code too short for
    // the reader's length rule still gets the reason that applies.
    if fields.relays.len() > 2
        || (version == PAIR_QR_VERSION_V1 && fields.relays.is_empty())
        || (fields.relays.is_empty() && fields.direct.is_empty())
    {
        return Err(refused(
            "relay-count",
            "a pairing QR names one or two relays, or none beside a direct address",
        ));
    }
    if fields.relays.iter().any(|r| !(1..=64).contains(&r.len())) {
        return Err(refused("relay-length", "a relay URL is 1 to 64 bytes"));
    }
    if fields.direct.len() > PAIR_QR_MAX_DIRECT {
        return Err(refused("direct-count", "at most four direct addresses"));
    }
    // The largest code: 86 fixed bytes, two 64-byte relays with their lengths, the count and four IPv6 addresses.
    // Nothing outgrows it, so the buffer is never reallocated (a reallocation would leave a copy of the secret).
    let mut out = Zeroizing::new(Vec::with_capacity(
        86 + 2 * 65 + 1 + PAIR_QR_MAX_DIRECT * 19,
    ));
    out.push(version);
    out.extend_from_slice(&node_id);
    out.extend_from_slice(&fields.server_noise_pub);
    out.extend_from_slice(fields.secret);
    out.extend_from_slice(&fields.expires_at.to_be_bytes());
    out.push(fields.relays.len() as u8); // reason: at most 2, checked above
    for relay in fields.relays {
        out.push(relay.len() as u8); // reason: 1 to 64, checked above
        out.extend_from_slice(relay.as_bytes());
    }
    if version == PAIR_QR_VERSION_V2 {
        out.push(fields.direct.len() as u8); // reason: at most 4, checked above
        for addr in fields.direct {
            match addr {
                SocketAddr::V4(v4) => {
                    out.push(4);
                    out.extend_from_slice(&v4.ip().octets());
                }
                SocketAddr::V6(v6) if v6.scope_id() == 0 && v6.flowinfo() == 0 => {
                    out.push(6);
                    out.extend_from_slice(&v6.ip().octets());
                }
                SocketAddr::V6(_) => {
                    return Err(refused(
                        "direct-address",
                        "direct address must be private or Tailscale",
                    ));
                }
            }
            out.extend_from_slice(&addr.port().to_be_bytes());
        }
    }
    // The reader at time 0 checks every rule but expiry.
    let mut read = decode_pairing_qr(&out, compiled_relays, 0)?;
    read.secret.zeroize();
    let direct: Vec<String> = fields.direct.iter().map(ToString::to_string).collect();
    if read.direct != direct || read.relays.len() != fields.relays.len() {
        return Err(refused(
            "direct-address",
            "direct address is not in canonical form",
        ));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_order_and_refusals() {
        let addrs: Vec<SocketAddr> = [
            "192.168.1.5:1",
            "[fd7a:115c:a1e0::9]:2",
            "8.8.8.8:3",
            "100.64.0.1:4",
            "[fc00::1]:5",
            "10.0.0.1:6",
            "100.64.0.1:4",
            "10.0.0.2:0",
        ]
        .iter()
        .map(|s| s.parse().unwrap())
        .collect();
        let picked: Vec<String> = pairing_qr_direct(&addrs)
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(
            picked,
            [
                "100.64.0.1:4",
                "[fd7a:115c:a1e0::9]:2",
                "192.168.1.5:1",
                "10.0.0.1:6"
            ]
        );
        let fields = PairingQrFields {
            version: 1,
            node_id: "aaaaaaaaaaaaaaaaaaaaaaaaaa",
            server_noise_pub: [1; 32],
            secret: &[2; 32],
            expires_at: 10,
            relays: &["https://relay.example"],
            direct: &[],
        };
        let shown = format!("{fields:?}");
        assert!(
            shown.contains("<redacted>") && !shown.contains("2, 2"),
            "the secret leaked: {shown}"
        );
        let allow = ["https://relay.example"];
        let bytes = encode_pairing_qr(&fields, &allow).unwrap();
        assert_eq!(bytes.len(), 86 + 1 + 21);
        let code = |r: Result<Zeroizing<Vec<u8>>, PairingQrError>| match r {
            Err(PairingQrError::Rejected { code, .. }) => code,
            Ok(_) => "ok",
        };
        // The last base32 character carries two padding bits that must be zero.
        assert_eq!(
            code(encode_pairing_qr(
                &PairingQrFields {
                    node_id: "aaaaaaaaaaaaaaaaaaaaaaaaab",
                    ..fields.clone()
                },
                &allow
            )),
            "node-id"
        );
        assert_eq!(
            code(encode_pairing_qr(
                &PairingQrFields {
                    relays: &[],
                    ..fields.clone()
                },
                &allow
            )),
            "relay-count"
        );
        assert_eq!(
            code(encode_pairing_qr(
                &PairingQrFields {
                    server_noise_pub: [0; 32],
                    ..fields.clone()
                },
                &allow
            )),
            "server-key"
        );
        assert_eq!(code(encode_pairing_qr(&fields, &[])), "relay-not-allowed");
    }
}
