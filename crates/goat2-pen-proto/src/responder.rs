//! Sans-IO responder policy over `noise::ResponderHandshake`: kind dispatch (session, join, account), PSK by callback,
//! explained refusals, PQ bookkeeping, deadlines as values.
//!
//! Owner: lane P1-A (proto). Ports: `pen/internal/session/session.go:449-603` (`Respond`), `rekey.go`, and the admission
//! dispatch of `pen/internal/daemon/accept.go:46-147` ([`route`]).
//!
//! The caller owns the link and the clock. A handshake runs in three steps, each answering with bytes to send and a close
//! code exactly where Go's `respond` sends and closes:
//!
//! 1. [`read_message1`] checks message 1 and returns a [`Message1`] (kind, remote static key, payload, PQ offer, rekey
//!    interval) or a [`Close`] (4400).
//! 2. The caller decides admission ([`Admit`], usually through [`route::route`]) and calls [`Message1::answer`]: a refusal
//!    is a [`Close`] (with message 2 when Go explains it); an admission is an [`Answer`] holding message 2 and a
//!    [`Confirming`] state. Join sessions (kind 0x03) get their PSK here, after the payload named the invite: IKpsk2 mixes
//!    the PSK into message 2 only.
//! 3. [`Confirming::on_record`] takes the key confirmation: one empty classical record, or for a hybrid session the
//!    ML-KEM ciphertext as classical record 0 and then an empty hybrid record 0. Each record is checked when it arrives,
//!    as Go does (`session.go:567-595`).
//!
//! The whole handshake is bounded by [`HANDSHAKE_TIMEOUT`] from the moment the link opened; when it passes the caller
//! closes with [`timeout_close`] (4408).
//!
//! Known difference (blueprint D3, X-1; devlog P1-A-D3), a blocker for using this responder in a node: message 1's
//! payload is decoded by the phone's `SessionPayload` (serde: exact member names, an error on a repeated member, typed
//! ranges), Go's with `encoding/json` (names matched case-insensitively, the last repeated member wins). Both decode and
//! check `assertion` and `tempWebGrant` alike (X-2). Two kinds of non-canonical payload differ:
//! some close 4400 here and reach admission in Go (a case-variant `stream`, a repeated member, a port outside u16, a
//! missing or null `stream`), and some reach admission here and close 4400 in Go (a case-variant member Go reads last,
//! such as `V`); a case-variant `stream` also routes differently.
//! Go, the phone and the web client only write canonical payloads, so no canonical exchange differs, and
//! `proto-responder.json` pins every listed case. The phone facade exposes no raw line, so P1-A cannot decode the payload
//! as Go does: lane P2-D must not admit sessions through this responder until X-1 and its `SessionPayload` change give it
//! the raw, Go-decoded payload.
//! [`line::payload_line`] gives a node message 1's line again (P2-2b), so it can read a line as Go does where the
//! parsed payload cannot prove it.

pub mod line;
pub mod route;

use std::time::{Duration, Instant};

use blake2::{Blake2s256, Digest};
use zeroize::Zeroizing;

use crate::identity::{
    IdentityError, PenIdentity, fill_random, valid_x25519_public, x25519_dh,
    x25519_public_from_private,
};
use crate::noise::{
    CipherState, KIND_ACCOUNT, KIND_JOIN, KIND_SESSION, MAX_FIRST_MESSAGE, MLKEM768_CT_LEN,
    NoiseError, NoiseSession, PendingResponderSession, PqMode, ResponderHandshake, SessionPayload,
};
use crate::wire::{ChannelTag, close_code};

/// A handshake's bound from the first message to the key confirmation (`session.go:39-40`).
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// When a handshake whose link opened at `started` must have confirmed.
pub fn deadline(started: Instant) -> Instant {
    started + HANDSHAKE_TIMEOUT
}

/// The close for a handshake that reached its deadline (`session.go:477-482`).
pub fn timeout_close() -> Close {
    Close {
        code: close_code::TIMEOUT,
        reason: CloseReason::Timeout,
        message2: None,
    }
}

/// Why a handshake ended without a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CloseReason {
    /// Message 1 or a confirmation record failed a check (size, kind, key, Noise, payload, rekey, ML-KEM): 4400.
    Crypto,
    /// This node requires the hybrid exchange and the initiator did not offer it: 4400, error `PQ_REQUIRED`
    /// (`session.go:503-508`).
    PqRequired,
    /// Admission refused with this code (4401 unless the decision named another).
    Refused,
    /// Admission refused with an explained reason; message 2 carries it (`session.go:516-525`).
    Explained(String),
    /// A join admitted without a 32-byte PSK (`session.go:535-538`): 4401.
    BadPsk,
    /// The deadline passed: 4408.
    Timeout,
}

/// The end of a handshake: send [`Close::message2`] when present, then close the link with [`Close::code`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Close {
    pub code: u16,
    pub reason: CloseReason,
    pub message2: Option<Vec<u8>>,
}

impl Close {
    fn crypto() -> Self {
        Self {
            code: close_code::CRYPTO,
            reason: CloseReason::Crypto,
            message2: None,
        }
    }
}

/// The node's half of the handshake inputs that do not change between handshakes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResponderPolicy {
    pub channel: ChannelTag,
    /// This node's id, in the prologue.
    pub node_id: String,
    pub pq: PqMode,
}

/// Step 1 (`session.go:483-508`): check message 1 in Go's order. Every failure is 4400; a classical initiator under
/// `require` is refused here, before admission, with 4400 and never 4401.
pub fn read_message1(
    policy: &ResponderPolicy,
    local: &PenIdentity,
    msg1: &[u8],
) -> Result<Message1, Close> {
    if msg1.is_empty()
        || msg1.len() > MAX_FIRST_MESSAGE
        || !matches!(msg1[0], KIND_SESSION | KIND_JOIN | KIND_ACCOUNT)
    {
        return Err(Close::crypto());
    }
    if msg1.len() >= 33 && !valid_x25519_public(&msg1[1..33]) {
        return Err(Close::crypto());
    }
    let hs =
        ResponderHandshake::read_message1(policy.channel, local, &policy.node_id, msg1, policy.pq)
            .map_err(|e| match e {
                NoiseError::PqRequired => Close {
                    code: close_code::CRYPTO,
                    reason: CloseReason::PqRequired,
                    message2: None,
                },
                _ => Close::crypto(),
            })?;
    // read_message1 accepted at least 1 + 32 + 48 + 16 bytes, so the ephemeral key is there.
    let mut remote_ephemeral = [0u8; 32];
    remote_ephemeral.copy_from_slice(&msg1[1..33]);
    Ok(Message1 {
        kind: msg1[0],
        remote_ephemeral,
        hs,
    })
}

/// Message 1 read and checked, waiting for the admission decision.
pub struct Message1 {
    kind: u8,
    remote_ephemeral: [u8; 32],
    hs: ResponderHandshake,
}

/// The admission decision (`session.AdmitFunc`, `session.go:441-447`). `Debug` never prints a PSK.
#[derive(Clone, PartialEq, Eq)]
pub enum Admit {
    /// Admit. A join session (kind 0x03) needs its 32-byte PSK; any other length, or none, closes 4401 as Go's
    /// `SetPresharedKey` failure does. Other kinds ignore `psk`.
    Accept { psk: Option<Zeroizing<Vec<u8>>> },
    /// Refuse with `code` (0 means 4401, as `relay.CodeOf` of a plain error; 4429 for a full phone slot).
    Refuse { code: u16 },
    /// Refuse with a reason an asking phone may read (`session.Refusal`): message 2 carries
    /// `{"v":1,"refused":<reason>}` only on a kind 0x01 session whose payload has `"refusal":1`; every refusal closes 4401.
    Explain { reason: String },
}

impl std::fmt::Debug for Admit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Accept { psk } => f
                .debug_struct("Accept")
                .field(
                    "psk",
                    &psk.as_ref()
                        .map(|p| format!("<{} bytes redacted>", p.len())),
                )
                .finish(),
            Self::Refuse { code } => f.debug_struct("Refuse").field("code", code).finish(),
            Self::Explain { reason } => f.debug_struct("Explain").field("reason", reason).finish(),
        }
    }
}

impl Admit {
    /// Admit a join or service pairing with its PSK, taken into wiped storage.
    pub fn accept_with_psk(psk: &[u8]) -> Self {
        Self::Accept {
            psk: Some(Zeroizing::new(psk.to_vec())),
        }
    }
}

impl Message1 {
    pub fn kind(&self) -> u8 {
        self.kind
    }

    /// The initiator's Noise static key (authenticated by message 1).
    pub fn remote_static(&self) -> &[u8; 32] {
        &self.hs.remote_static
    }

    pub fn payload(&self) -> &SessionPayload {
        &self.hs.payload
    }

    /// The initiator offered `mlkem768` and this node's policy is not `off`: message 2 answers with the hybrid offer.
    pub fn offered_pq(&self) -> bool {
        self.hs.offered_pq
    }

    /// 65536 when the initiator offered `"rekey":65536` (echoed in message 2), else 2^20 (`rekey.go:13-30`).
    pub fn rekey_interval(&self) -> u64 {
        self.hs.rekey_interval
    }

    /// The initiator asked for an explained refusal (`"refusal":1`, contract v1.8).
    pub fn asks_refusal(&self) -> bool {
        self.hs.payload.refusal == Some(1)
    }

    /// Step 2 with fresh randomness for the ephemeral key and the ML-KEM key pair.
    pub fn answer(self, local: &PenIdentity, decision: Admit) -> Result<Answer, Close> {
        let mut eph = Zeroizing::new([0u8; 32]);
        fill_random(eph.as_mut()).map_err(|_| Close::crypto())?;
        let mut seed = Zeroizing::new([0u8; 64]);
        fill_random(seed.as_mut()).map_err(|_| Close::crypto())?;
        let seed = self.hs.offered_pq.then_some(*seed);
        self.answer_with(local, decision, *eph, seed)
    }

    /// Step 2 with the ephemeral private key and the ML-KEM-768 seed (`d || z`) given, for vectors
    /// (`session.go:509-556`).
    pub fn answer_with(
        self,
        local: &PenIdentity,
        decision: Admit,
        eph_priv: [u8; 32],
        mlkem_seed: Option<[u8; 64]>,
    ) -> Result<Answer, Close> {
        let psk = match decision {
            Admit::Refuse { code } => {
                return Err(Close {
                    code: if code == 0 {
                        close_code::NOT_ADMITTED
                    } else {
                        code
                    },
                    reason: CloseReason::Refused,
                    message2: None,
                });
            }
            Admit::Explain { reason } => {
                // Explained only on kind 0x01 with refusal 1; the message 2 is best effort, as Go's (a reason too
                // long for one 2048-byte line goes unexplained).
                let message2 = if self.kind == KIND_SESSION && self.asks_refusal() {
                    self.hs.write_explained_refusal(&reason, eph_priv).ok()
                } else {
                    None
                };
                return Err(Close {
                    code: close_code::NOT_ADMITTED,
                    reason: CloseReason::Explained(reason),
                    message2,
                });
            }
            Admit::Accept { psk } => psk,
        };
        let psk: Option<Zeroizing<[u8; 32]>> = if self.kind == KIND_JOIN {
            match psk.as_deref().map(|p| <[u8; 32]>::try_from(p.as_slice())) {
                Some(Ok(p)) => Some(Zeroizing::new(p)),
                _ => {
                    return Err(Close {
                        code: close_code::NOT_ADMITTED,
                        reason: CloseReason::BadPsk,
                        message2: None,
                    });
                }
            }
        } else {
            None
        };
        let hybrid = self.hs.offered_pq;
        let interval = self.hs.rekey_interval;
        let remote_static = self.hs.remote_static;
        let payload = self.hs.payload.clone();
        let probe = if hybrid {
            let (k_i2r, _) = responder_split_keys(
                self.kind,
                local,
                &self.remote_ephemeral,
                &remote_static,
                &eph_priv,
                psk.as_deref(),
            )
            .map_err(|_| Close::crypto())?;
            Some(CipherState::new(*k_i2r, 0, interval))
        } else {
            None
        };
        let (message2, pending) = self
            .hs
            .write_message2(psk.as_deref().copied(), eph_priv, mlkem_seed)
            .map_err(|_| Close::crypto())?;
        Ok(Answer {
            message2,
            confirming: Confirming {
                kind: self.kind,
                payload,
                pending,
                probe,
                kem_record: None,
            },
        })
    }
}

/// An admitted handshake: send [`Answer::message2`], then feed the initiator's records to [`Answer::confirming`].
pub struct Answer {
    pub message2: Vec<u8>,
    pub confirming: Confirming,
}

/// Waiting for the key confirmation.
pub struct Confirming {
    kind: u8,
    payload: SessionPayload,
    pending: PendingResponderSession,
    /// The classical receive cipher, for a hybrid session only: record 0 (the ML-KEM ciphertext) is authenticated with it
    /// the moment it arrives, as Go does before waiting for the hybrid confirmation.
    probe: Option<CipherState>,
    kem_record: Option<Vec<u8>>,
}

/// What one confirmation record led to.
pub enum Confirm {
    /// A hybrid session's valid record 0: wait for the hybrid confirmation.
    More(Box<Confirming>),
    /// The session is open.
    Established(Box<Established>),
    /// Close the link with this code (4400).
    Close(Close),
}

/// An open responder session.
pub struct Established {
    pub session: NoiseSession,
    pub kind: u8,
    pub payload: SessionPayload,
    /// Lift the link's receive cap now (`raiseQueue`): every kind but 0x04, whose initiator may be any key
    /// (`session.go:597-601`).
    pub raise_queue: bool,
}

impl Confirming {
    /// The records the session still needs: 1 classical, or 2 then 1 for a hybrid session.
    pub fn records_left(&self) -> usize {
        match (&self.probe, &self.kem_record) {
            (None, _) => 1,
            (Some(_), None) => 2,
            (Some(_), Some(_)) => 1,
        }
    }

    pub fn hybrid(&self) -> bool {
        self.probe.is_some()
    }

    /// Take the next record (`session.go:557-603`).
    pub fn on_record(mut self, record: &[u8]) -> Confirm {
        if let Some(probe) = self.probe.as_mut()
            && self.kem_record.is_none()
        {
            // Classical record 0 must decrypt and hold exactly the 1088-byte ciphertext.
            return match probe.decrypt_record(record) {
                Ok(ct) if ct.len() == MLKEM768_CT_LEN => {
                    self.kem_record = Some(record.to_vec());
                    Confirm::More(Box::new(self))
                }
                _ => Confirm::Close(Close::crypto()),
            };
        }
        let result = match self.kem_record.take() {
            Some(kem) => self.pending.confirm(&[&kem, record]),
            None => self.pending.confirm(&[record]),
        };
        match result {
            Ok(session) => Confirm::Established(Box::new(Established {
                session,
                kind: self.kind,
                payload: self.payload,
                raise_queue: self.kind != KIND_ACCOUNT,
            })),
            Err(_) => Confirm::Close(Close::crypto()),
        }
    }
}

/// The two Noise split keys, `(k_i2r, k_r2i)`.
pub type SplitKeys = (Zeroizing<[u8; 32]>, Zeroizing<[u8; 32]>);

const PROTOCOL_IK: &[u8] = b"Noise_IK_25519_ChaChaPoly_BLAKE2s";
const PROTOCOL_IKPSK2: &[u8] = b"Noise_IKpsk2_25519_ChaChaPoly_BLAKE2s";

/// The responder's Noise split keys `(k_i2r, k_r2i)` after message 2, from the chaining key alone. In IK and IKpsk2 the
/// chaining key depends only on the DH results and the PSK (the prologue and the encrypted fields go into the handshake
/// hash, never into it), so the responder can derive the keys from its static and ephemeral keys and the initiator's
/// ephemeral (message 1) and static keys. `responder` uses `k_i2r` to authenticate a hybrid session's record 0 before the
/// hybrid confirmation arrives. `psk` is the join PSK for kind 0x03 and ignored otherwise.
pub fn responder_split_keys(
    kind: u8,
    local: &PenIdentity,
    remote_ephemeral: &[u8; 32],
    remote_static: &[u8; 32],
    eph_priv: &[u8; 32],
    psk: Option<&[u8; 32]>,
) -> Result<SplitKeys, IdentityError> {
    let has_psk = kind == KIND_JOIN;
    let name = if has_psk {
        PROTOCOL_IKPSK2
    } else {
        PROTOCOL_IK
    };
    let mut ck = Zeroizing::new(if name.len() <= 32 {
        let mut h = [0u8; 32];
        h[..name.len()].copy_from_slice(name);
        h
    } else {
        blake2s(&[name])
    });
    let mix_key = |ck: &mut Zeroizing<[u8; 32]>, ikm: &[u8]| {
        let (next, _) = hkdf2(ck, ikm);
        *ck = next;
    };
    // Message 1: e (psk: MixKey(e)), es, s, ss.
    if has_psk {
        mix_key(&mut ck, remote_ephemeral);
    }
    mix_key(
        &mut ck,
        x25519_dh(local.noise_priv(), remote_ephemeral)?.as_ref(),
    );
    mix_key(
        &mut ck,
        x25519_dh(local.noise_priv(), remote_static)?.as_ref(),
    );
    // Message 2: e (psk: MixKey(e)), ee, se, psk.
    if has_psk {
        mix_key(&mut ck, &x25519_public_from_private(eph_priv));
    }
    mix_key(&mut ck, x25519_dh(eph_priv, remote_ephemeral)?.as_ref());
    mix_key(&mut ck, x25519_dh(eph_priv, remote_static)?.as_ref());
    if has_psk {
        let psk = psk.ok_or(IdentityError::BadKeyLength)?;
        // MixKeyAndHash: the first HKDF output is the new chaining key.
        let (next, _) = hkdf2(&ck, psk);
        ck = next;
    }
    Ok(hkdf2(&ck, &[]))
}

fn blake2s(parts: &[&[u8]]) -> [u8; 32] {
    let mut h = Blake2s256::new();
    for p in parts {
        h.update(p);
    }
    h.finalize().into()
}

/// HMAC-BLAKE2s (block size 64) as Noise uses it.
fn hmac_blake2s(key: &[u8; 32], parts: &[&[u8]]) -> Zeroizing<[u8; 32]> {
    let mut ipad = Zeroizing::new([0x36u8; 64]);
    let mut opad = Zeroizing::new([0x5cu8; 64]);
    for (i, k) in key.iter().enumerate() {
        ipad[i] ^= k;
        opad[i] ^= k;
    }
    let mut inner = Blake2s256::new();
    inner.update(ipad.as_ref());
    for p in parts {
        inner.update(p);
    }
    let inner = Zeroizing::new(<[u8; 32]>::from(inner.finalize()));
    let mut outer = Blake2s256::new();
    outer.update(opad.as_ref());
    outer.update(inner.as_ref());
    Zeroizing::new(outer.finalize().into())
}

/// Noise `HKDF(ck, ikm)` with two outputs.
fn hkdf2(ck: &[u8; 32], ikm: &[u8]) -> (Zeroizing<[u8; 32]>, Zeroizing<[u8; 32]>) {
    let temp = hmac_blake2s(ck, &[ikm]);
    let out1 = hmac_blake2s(&temp, &[&[1]]);
    let out2 = hmac_blake2s(&temp, &[out1.as_ref(), &[2]]);
    (out1, out2)
}

#[cfg(test)]
mod tests {
    use super::Admit;

    #[test]
    fn debug_never_prints_the_psk() {
        let shown = format!("{:?}", Admit::accept_with_psk(&[0xab; 32]));
        assert_eq!(shown, r#"Accept { psk: Some("<32 bytes redacted>") }"#);
    }
}
