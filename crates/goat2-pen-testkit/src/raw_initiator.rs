//! A phone that sends any bytes as message 1's payload line: a repeated member, a case variant, trailing data. The real
//! initiator (`goat2_pen_proto::noise::InitiatorHandshake`) only writes canonical lines, and a node must judge the others too.
//!
//! It is Go's `session.InitiateHandshake` with a raw payload (the `rawPayload` of `pen/conformance-vectors/host/cmd/initiator`):
//! Noise IK or, for a join, IKpsk2, no post-quantum and no rekey offer, and no wish for an explained refusal. The handshake is
//! written here from the Noise rules, apart from the code it tests, and held against Go's vectors.

use blake2::{Blake2s256, Digest as _};
use chacha20poly1305::aead::{Aead as _, KeyInit as _, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Nonce};
use goat2_pen_proto::identity::{PenIdentity, x25519_dh, x25519_public_from_private};
use goat2_pen_proto::noise::{CipherState, KIND_JOIN, LEGACY_REKEY_INTERVAL, prologue};
use goat2_pen_proto::wire::ChannelTag;

fn blake2s(parts: &[&[u8]]) -> [u8; 32] {
    let mut h = Blake2s256::new();
    parts.iter().for_each(|p| h.update(p));
    h.finalize().into()
}

fn hmac(key: &[u8; 32], parts: &[&[u8]]) -> [u8; 32] {
    let pad = |byte: u8| {
        let mut block = [byte; 64];
        block.iter_mut().zip(key).for_each(|(b, k)| *b ^= k);
        block
    };
    let inner = blake2s(&[&[&pad(0x36)[..]], parts].concat());
    blake2s(&[&pad(0x5c), &inner])
}

/// Noise's symmetric state.
struct Symmetric {
    ck: [u8; 32],
    h: [u8; 32],
    key: [u8; 32],
    nonce: u64,
}

impl Symmetric {
    fn new(protocol: &str) -> Self {
        let h = match protocol.len() {
            0..=32 => {
                let mut h = [0; 32];
                h[..protocol.len()].copy_from_slice(protocol.as_bytes());
                h
            }
            _ => blake2s(&[protocol.as_bytes()]),
        };
        Self {
            ck: h,
            h,
            key: [0; 32],
            nonce: 0,
        }
    }

    fn mix_hash(&mut self, data: &[u8]) {
        self.h = blake2s(&[&self.h, data]);
    }

    fn hkdf<const N: usize>(&self, ikm: &[u8]) -> [[u8; 32]; N] {
        let temp = hmac(&self.ck, &[ikm]);
        let mut out = [[0; 32]; N];
        let mut last: Vec<u8> = Vec::new();
        for (i, o) in (1u8..).zip(&mut out) {
            *o = hmac(&temp, &[&last, &[i]]);
            last = o.to_vec();
        }
        out
    }

    fn mix_key(&mut self, ikm: &[u8]) {
        [self.ck, self.key] = self.hkdf(ikm);
        self.nonce = 0;
    }

    fn mix_key_and_hash(&mut self, ikm: &[u8]) {
        let [ck, hash, key] = self.hkdf(ikm);
        self.ck = ck;
        self.mix_hash(&hash);
        self.key = key;
        self.nonce = 0;
    }

    fn next_nonce(&mut self) -> Nonce {
        let mut n = [0; 12];
        n[4..].copy_from_slice(&self.nonce.to_le_bytes());
        self.nonce += 1;
        n.into()
    }

    fn seal(&mut self, msg: &[u8]) -> Vec<u8> {
        let nonce = self.next_nonce();
        let aad = &self.h;
        let sealed = ChaCha20Poly1305::new(&self.key.into())
            .encrypt(&nonce, Payload { msg, aad })
            .expect("a short message");
        self.mix_hash(&sealed);
        sealed
    }

    fn open(&mut self, msg: &[u8]) -> Option<Vec<u8>> {
        let nonce = self.next_nonce();
        let aad = &self.h;
        let plain = ChaCha20Poly1305::new(&self.key.into())
            .decrypt(&nonce, Payload { msg, aad })
            .ok()?;
        self.mix_hash(msg);
        Some(plain)
    }
}

/// Message 1 is sent; waiting for the node's answer.
pub struct RawInitiator {
    sym: Symmetric,
    static_priv: [u8; 32],
    ephemeral: [u8; 32],
    psk: Option<[u8; 32]>,
}

/// The open classical session. Send [`Self::confirm`] first.
pub struct RawSession {
    /// The key confirmation: the first record.
    pub confirm: Vec<u8>,
    pub send: CipherState,
    pub recv: CipherState,
    pub handshake_hash: [u8; 32],
    /// Message 2's payload line.
    pub answer: Vec<u8>,
}

impl RawInitiator {
    /// Message 1 of `kind` from `local` to the node, with `line` (its LF included) as the payload. `psk` is a join's.
    // discipline-allow: suppression-reason the inputs of a Noise handshake, as in InitiatorHandshake::start_with_ephemeral
    #[allow(clippy::too_many_arguments)]
    pub fn start(
        channel: ChannelTag,
        kind: u8,
        node_id: &str,
        node_noise_pub: &[u8; 32],
        local: &PenIdentity,
        psk: Option<[u8; 32]>,
        line: &[u8],
        ephemeral: [u8; 32],
    ) -> (Self, Vec<u8>) {
        assert_eq!(kind == KIND_JOIN, psk.is_some(), "a join has a PSK");
        let dh = |private: &[u8; 32]| x25519_dh(private, node_noise_pub).expect("a node key");
        let mut sym = Symmetric::new(match psk {
            Some(_) => "Noise_IKpsk2_25519_ChaChaPoly_BLAKE2s",
            None => "Noise_IK_25519_ChaChaPoly_BLAKE2s",
        });
        sym.mix_hash(&prologue(channel, node_id, kind));
        sym.mix_hash(node_noise_pub);
        // e, es, s, ss
        let e = x25519_public_from_private(&ephemeral);
        sym.mix_hash(&e);
        if psk.is_some() {
            sym.mix_key(&e);
        }
        sym.mix_key(dh(&ephemeral).as_ref());
        let s = sym.seal(local.noise_pub());
        sym.mix_key(dh(local.noise_priv()).as_ref());
        let payload = sym.seal(line);
        let message1 = [&[kind][..], &e, &s, &payload].concat();
        let this = Self {
            sym,
            static_priv: *local.noise_priv(),
            ephemeral,
            psk,
        };
        (this, message1)
    }

    /// Reads message 2; None when it is not the node's answer to message 1.
    pub fn read_message2(mut self, message2: &[u8]) -> Option<RawSession> {
        let (e, payload) = message2.split_at_checked(32)?;
        let sym = &mut self.sym;
        // e, ee, se (psk)
        sym.mix_hash(e);
        if self.psk.is_some() {
            sym.mix_key(e);
        }
        sym.mix_key(x25519_dh(&self.ephemeral, e).ok()?.as_ref());
        sym.mix_key(x25519_dh(&self.static_priv, e).ok()?.as_ref());
        if let Some(psk) = &self.psk {
            sym.mix_key_and_hash(psk);
        }
        let answer = sym.open(payload)?;
        let [to_node, from_node] = sym.hkdf(&[]);
        let mut send = CipherState::new(to_node, 0, LEGACY_REKEY_INTERVAL);
        Some(RawSession {
            confirm: send.encrypt_record(&[]).ok()?,
            send,
            recv: CipherState::new(from_node, 0, LEGACY_REKEY_INTERVAL),
            handshake_hash: sym.h,
            answer,
        })
    }
}
