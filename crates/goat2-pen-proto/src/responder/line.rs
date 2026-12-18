//! Message 1's payload line exactly as the initiator wrote it, for a node that must read it as Go does.
//!
//! [`read_message1`](super::read_message1) keeps only the payload the phone's `SessionPayload` decoded (exact member
//! names, an error on a repeated member); Go's `respond` hands the line to `decodeLine` (`encoding/json`: names matched
//! case-insensitively, the last repeated member wins) and to `rekeyOf` (`session.go:498-508`). [`payload_line`]
//! decrypts the line again from message 1 so admission can read it as Go does (P1-A-D3, devlog X-2 decision 8): Noise
//! `IK` (`IKpsk2` for a join) up to message 1's payload, the same steps as `ResponderHandshake::read_message1`, with
//! this module's BLAKE2s and HKDF. It is only called after `read_message1` accepted the message, so every check that
//! fails here failed there too; a failure closes 4400 all the same.
//!
//! Owner: lane P2-2b (wire). Ports the message 1 half of `pen/internal/session/session.go:483-508`.

use chacha20poly1305::{AeadInOut, ChaCha20Poly1305, KeyInit, Nonce};
use zeroize::Zeroizing;

use super::{Close, PROTOCOL_IK, PROTOCOL_IKPSK2, ResponderPolicy, blake2s, hkdf2};
use crate::identity::{PenIdentity, x25519_dh};
use crate::noise::{KIND_JOIN, prologue};

/// Message 1's bytes before its payload: kind, ephemeral key and encrypted static key.
const BEFORE_PAYLOAD: usize = 1 + 32 + 48;

/// ChaCha20-Poly1305 open with Noise's nonce (counter 0, little endian after four zero bytes) and `ad`.
fn open(key: &[u8; 32], ad: &[u8], ciphertext: &[u8]) -> Result<Zeroizing<Vec<u8>>, Close> {
    if ciphertext.len() < 16 {
        return Err(Close::crypto());
    }
    let mut buf = Zeroizing::new(ciphertext.to_vec());
    ChaCha20Poly1305::new(key.into())
        .decrypt_in_place(&Nonce::from([0u8; 12]), ad, &mut *buf)
        .map_err(|_| Close::crypto())?;
    Ok(buf)
}

fn mix_hash(h: &mut [u8; 32], data: &[u8]) {
    *h = blake2s(&[h.as_slice(), data]);
}

/// The plaintext of message 1's payload (the JSON line and its newline), as `session.go:498`'s `hs.ReadMessage` returns
/// it. The line holds the initiator's credentials, so it is wiped when dropped.
pub fn payload_line(
    policy: &ResponderPolicy,
    local: &PenIdentity,
    msg1: &[u8],
) -> Result<Zeroizing<Vec<u8>>, Close> {
    if msg1.len() < BEFORE_PAYLOAD + 16 {
        return Err(Close::crypto());
    }
    let kind = msg1[0];
    let has_psk = kind == KIND_JOIN;
    let name = if has_psk {
        PROTOCOL_IKPSK2
    } else {
        PROTOCOL_IK
    };
    let mut h = if name.len() <= 32 {
        let mut h = [0u8; 32];
        h[..name.len()].copy_from_slice(name);
        h
    } else {
        blake2s(&[name])
    };
    let mut ck = Zeroizing::new(h);
    mix_hash(&mut h, &prologue(policy.channel, &policy.node_id, kind));
    mix_hash(&mut h, local.noise_pub());
    // e (psk: MixKey(e)), es, s, ss, then the payload.
    let remote_ephemeral = &msg1[1..33];
    mix_hash(&mut h, remote_ephemeral);
    if has_psk {
        ck = hkdf2(&ck, remote_ephemeral).0;
    }
    let es = x25519_dh(local.noise_priv(), remote_ephemeral).map_err(|_| Close::crypto())?;
    let (next, k) = hkdf2(&ck, es.as_ref());
    ck = next;
    let encrypted_static = &msg1[33..BEFORE_PAYLOAD];
    let remote_static = open(&k, &h, encrypted_static)?;
    mix_hash(&mut h, encrypted_static);
    let ss = x25519_dh(local.noise_priv(), &remote_static).map_err(|_| Close::crypto())?;
    let (_, k) = hkdf2(&ck, ss.as_ref());
    open(&k, &h, &msg1[BEFORE_PAYLOAD..])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::noise::{
        InitiatorHandshake, KIND_SESSION, PqMode, SessionPayload, encode_payload_with_offer,
    };
    use crate::responder::read_message1;
    use crate::wire::ChannelTag;

    fn policy() -> ResponderPolicy {
        ResponderPolicy {
            channel: ChannelTag::Release,
            node_id: "n".repeat(26),
            pq: PqMode::Prefer,
        }
    }

    /// The line is the initiator's own bytes, for a session (`IK`) and a join (`IKpsk2`), and agrees with
    /// `read_message1`; a message 1 with one payload byte changed has no line.
    #[test]
    fn the_line_is_what_the_initiator_encrypted() {
        let node = PenIdentity::generate().unwrap();
        let phone = PenIdentity::generate().unwrap();
        let p = policy();
        for (kind, psk, payload) in [
            (KIND_SESSION, None, SessionPayload::service("goat2", true)),
            (
                KIND_JOIN,
                Some([7u8; 32]),
                SessionPayload::join("invite-id", "phone"),
            ),
        ] {
            let (_, m1) = InitiatorHandshake::start(
                p.channel,
                kind,
                &p.node_id,
                *node.noise_pub(),
                &phone,
                psk,
                &payload,
                PqMode::Prefer,
                true,
            )
            .unwrap();
            let line = payload_line(&p, &node, &m1).unwrap();
            let (want, _) = encode_payload_with_offer(&payload, PqMode::Prefer, true).unwrap();
            assert_eq!(*line, want);
            let read = read_message1(&p, &node, &m1).unwrap();
            assert_eq!(
                &serde_json::from_slice::<SessionPayload>(&line).unwrap(),
                read.payload()
            );
            let mut bad = m1.clone();
            let last = bad.len() - 1;
            bad[last] ^= 1;
            assert_eq!(payload_line(&p, &node, &bad).unwrap_err().code, 4400);
            let other = PenIdentity::generate().unwrap();
            assert!(payload_line(&p, &other, &m1).is_err(), "another node's key");
        }
    }
}
