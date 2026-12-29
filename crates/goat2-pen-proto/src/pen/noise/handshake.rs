//! Initiator and responder Noise_IK / Noise_IKpsk2 + ML-KEM-768 hybrid handshake state machines.

use crate::pen::identity::{
    IdentityError, PenIdentity, encode_b64url, fill_random, valid_x25519_public, x25519_dh,
    x25519_public_from_private,
};
use crate::pen::wire::ChannelTag;
use ml_kem::array::Array;
use ml_kem::{B32, Decapsulate, KeyExport, MlKem768, Seed};
use zeroize::{Zeroize, Zeroizing};

use super::cipher::{CipherState, SymmetricState};
use super::kdf::{derive_hybrid_keys, prologue};
use super::payload::{
    MSG2_CLASSICAL_PAYLOAD, PqAcceptLine, RefusalLine, SessionPayload, encode_payload_line,
    encode_payload_with_offer, parse_explained_refusal, parse_pq_accept, parse_rekey_interval,
    validate_json_line,
};
use super::{
    KIND_ACCOUNT, KIND_JOIN, KIND_SESSION, MAX_FIRST_MESSAGE, MLKEM768_CT_LEN,
    NEGOTIATED_REKEY_INTERVAL, NoiseError, PQ_KEM_NAME, PqMode,
};

const PROTOCOL_IK: &[u8] = b"Noise_IK_25519_ChaChaPoly_BLAKE2s";
const PROTOCOL_IKPSK2: &[u8] = b"Noise_IKpsk2_25519_ChaChaPoly_BLAKE2s";

/// Confirmed Noise transport session (both directions encrypted with Pen rekey rules).
pub struct NoiseSession {
    pub send: CipherState,
    pub recv: CipherState,
    pub handshake_hash: [u8; 32],
    pub remote_static: [u8; 32],
    pub kind: u8,
    pub hybrid: bool,
    pub rekey_interval: u64,
}

/// Verified initiator handshake waiting for `confirm()` (used by `PathRace` so losing paths close
/// `1000` before sending KEM ciphertext or key confirmation).
pub struct PendingInitiatorSession {
    classical_send: CipherState,
    classical_recv: CipherState,
    hybrid_send: Option<CipherState>,
    hybrid_recv: Option<CipherState>,
    kem_ct: Option<Vec<u8>>,
    pub handshake_hash: [u8; 32],
    pub remote_static: [u8; 32],
    pub kind: u8,
    pub rekey_interval: u64,
    pub split_key_i2r: Zeroizing<[u8; 32]>,
    pub split_key_r2i: Zeroizing<[u8; 32]>,
    pub hybrid_key_i2r: Option<Zeroizing<[u8; 32]>>,
    pub hybrid_key_r2i: Option<Zeroizing<[u8; 32]>>,
}

impl PendingInitiatorSession {
    pub fn is_hybrid(&self) -> bool {
        self.kem_ct.is_some()
    }

    /// Produce the confirmation wire records to send (either `[confirm]` for classical or
    /// `[kem_record, hybrid_confirm]` for hybrid) and return the active `NoiseSession`.
    pub fn confirm(mut self) -> Result<(Vec<Vec<u8>>, NoiseSession), NoiseError> {
        let mut records = Vec::with_capacity(2);
        let (mut send, recv, hybrid) = if let (Some(ct), Some(h_send), Some(h_recv)) = (
            self.kem_ct.take(),
            self.hybrid_send.take(),
            self.hybrid_recv.take(),
        ) {
            records.push(self.classical_send.encrypt_record(&ct)?);
            (h_send, h_recv, true)
        } else {
            (self.classical_send, self.classical_recv, false)
        };
        records.push(send.encrypt_record(&[])?);
        Ok((
            records,
            NoiseSession {
                send,
                recv,
                handshake_hash: self.handshake_hash,
                remote_static: self.remote_static,
                kind: self.kind,
                hybrid,
                rekey_interval: self.rekey_interval,
            },
        ))
    }
}

/// Initiator handshake state machine (one message 1 out, one message 2 in).
pub struct InitiatorHandshake {
    channel: ChannelTag,
    kind: u8,
    has_psk: bool,
    psk: Option<Zeroizing<[u8; 32]>>,
    local_static_priv: Zeroizing<[u8; 32]>,
    local_eph_priv: Zeroizing<[u8; 32]>,
    remote_static: [u8; 32],
    sym: SymmetricState,
    asks_refusal: bool,
    offered_pq: bool,
    offered_rekey: bool,
    pq_mode: PqMode,
}

impl InitiatorHandshake {
    /// Start an initiator handshake using the OS CSPRNG for the ephemeral key.
    // discipline-allow: suppression-reason mirrors Go session.Initiate handshake parameter set 1:1
    #[allow(clippy::too_many_arguments)]
    pub fn start(
        channel: ChannelTag,
        kind: u8,
        responder_node_id: &str,
        remote_noise_pub: [u8; 32],
        local: &PenIdentity,
        psk: Option<[u8; 32]>,
        payload: &SessionPayload,
        pq_mode: PqMode,
        offer_rekey: bool,
    ) -> Result<(Self, Vec<u8>), NoiseError> {
        let mut eph_priv = Zeroizing::new([0u8; 32]);
        fill_random(eph_priv.as_mut())?;
        Self::start_with_ephemeral(
            channel,
            kind,
            responder_node_id,
            remote_noise_pub,
            local,
            psk,
            payload,
            pq_mode,
            offer_rekey,
            *eph_priv,
        )
    }

    /// Start an initiator handshake with an explicit 32-byte ephemeral private key (for golden vector tests).
    // discipline-allow: suppression-reason deterministic test entrypoint mirroring start() plus explicit ephemeral key
    #[allow(clippy::too_many_arguments)]
    pub fn start_with_ephemeral(
        channel: ChannelTag,
        kind: u8,
        responder_node_id: &str,
        remote_noise_pub: [u8; 32],
        local: &PenIdentity,
        psk: Option<[u8; 32]>,
        payload: &SessionPayload,
        pq_mode: PqMode,
        offer_rekey: bool,
        eph_priv: [u8; 32],
    ) -> Result<(Self, Vec<u8>), NoiseError> {
        if !matches!(kind, KIND_SESSION | KIND_JOIN | KIND_ACCOUNT) {
            return Err(NoiseError::InvalidKind(kind));
        }
        if !valid_x25519_public(&remote_noise_pub) {
            return Err(NoiseError::Identity(IdentityError::InvalidX25519Public));
        }
        let has_psk = kind == KIND_JOIN;
        let psk_val = if has_psk {
            Some(Zeroizing::new(psk.ok_or(NoiseError::Crypto)?))
        } else {
            None
        };
        let (line, offered_pq) = encode_payload_with_offer(payload, pq_mode, offer_rekey)?;
        let offered_rekey = parse_rekey_interval(&line)? == NEGOTIATED_REKEY_INTERVAL;

        let proto = if has_psk {
            PROTOCOL_IKPSK2
        } else {
            PROTOCOL_IK
        };
        let mut sym = SymmetricState::new(proto);
        sym.mix_hash(&prologue(channel, responder_node_id, kind));
        sym.mix_hash(&remote_noise_pub);

        let eph_pub = x25519_public_from_private(&eph_priv);
        sym.mix_hash(&eph_pub);
        if has_psk {
            sym.mix_key(&eph_pub);
        }
        let es = x25519_dh(&eph_priv, &remote_noise_pub)?;
        sym.mix_key(es.as_ref());
        let enc_s = sym.encrypt_and_hash(local.noise_pub())?;
        let ss = x25519_dh(local.noise_priv(), &remote_noise_pub)?;
        sym.mix_key(ss.as_ref());
        let enc_payload = sym.encrypt_and_hash(&line)?;

        let mut msg1 = Vec::with_capacity(1 + 32 + enc_s.len() + enc_payload.len());
        msg1.push(kind);
        msg1.extend_from_slice(&eph_pub);
        msg1.extend_from_slice(&enc_s);
        msg1.extend_from_slice(&enc_payload);
        if msg1.len() > MAX_FIRST_MESSAGE {
            return Err(NoiseError::Message1TooLarge);
        }

        let state = Self {
            channel,
            kind,
            has_psk,
            psk: psk_val,
            local_static_priv: Zeroizing::new(*local.noise_priv()),
            local_eph_priv: Zeroizing::new(eph_priv),
            remote_static: remote_noise_pub,
            sym,
            asks_refusal: payload.refusal == Some(1),
            offered_pq,
            offered_rekey,
            pq_mode,
        };
        Ok((state, msg1))
    }

    /// Process responder's message 2 using the OS CSPRNG for ML-KEM-768 encapsulation.
    pub fn read_message2(self, msg2: &[u8]) -> Result<PendingInitiatorSession, NoiseError> {
        let mut kem_rand = Zeroizing::new([0u8; 32]);
        fill_random(kem_rand.as_mut())?;
        self.read_message2_with_kem_random(msg2, *kem_rand)
    }

    fn into_classical_session(
        self,
        handshake_hash: [u8; 32],
        rekey_interval: u64,
        split_key_i2r: Zeroizing<[u8; 32]>,
        split_key_r2i: Zeroizing<[u8; 32]>,
    ) -> PendingInitiatorSession {
        PendingInitiatorSession {
            classical_send: CipherState::new(*split_key_i2r, 0, rekey_interval),
            classical_recv: CipherState::new(*split_key_r2i, 0, rekey_interval),
            hybrid_send: None,
            hybrid_recv: None,
            kem_ct: None,
            handshake_hash,
            remote_static: self.remote_static,
            kind: self.kind,
            rekey_interval,
            split_key_i2r,
            split_key_r2i,
            hybrid_key_i2r: None,
            hybrid_key_r2i: None,
        }
    }

    /// Process responder's message 2 with explicit 32-byte ML-KEM encapsulation randomness (golden vectors).
    pub fn read_message2_with_kem_random(
        mut self,
        msg2: &[u8],
        kem_random: [u8; 32],
    ) -> Result<PendingInitiatorSession, NoiseError> {
        if msg2.len() < 32 + 16 {
            return Err(NoiseError::BadMessage2);
        }
        let re = &msg2[..32];
        if !valid_x25519_public(re) {
            return Err(NoiseError::BadMessage2);
        }
        self.sym.mix_hash(re);
        if self.has_psk {
            self.sym.mix_key(re);
        }
        let ee = x25519_dh(&self.local_eph_priv, re).map_err(|_| NoiseError::BadMessage2)?;
        self.sym.mix_key(ee.as_ref());
        let se = x25519_dh(&self.local_static_priv, re).map_err(|_| NoiseError::BadMessage2)?;
        self.sym.mix_key(se.as_ref());
        if self.has_psk {
            let psk = self.psk.as_ref().ok_or(NoiseError::BadMessage2)?;
            self.sym.mix_key_and_hash(psk.as_ref());
        }
        let p2 = self
            .sym
            .decrypt_and_hash(&msg2[32..])
            .map_err(|_| NoiseError::BadMessage2)?;

        if self.asks_refusal
            && let Some(reason) = parse_explained_refusal(&p2)
        {
            return Err(NoiseError::ExplainedRefusal { reason });
        }

        let interval = parse_rekey_interval(&p2).map_err(|_| NoiseError::BadMessage2)?;
        if !self.offered_rekey && interval == NEGOTIATED_REKEY_INTERVAL {
            return Err(NoiseError::BadMessage2);
        }

        let (k_i2r, k_r2i) = self.sym.split();
        let h = self.sym.h;

        if p2 == MSG2_CLASSICAL_PAYLOAD {
            if self.offered_pq && self.pq_mode == PqMode::Require {
                return Err(NoiseError::PqRequired);
            }
            return Ok(self.into_classical_session(h, interval, k_i2r, k_r2i));
        }

        if let Some(ek) = parse_pq_accept(&p2) {
            if !self.offered_pq {
                return Err(NoiseError::BadMessage2);
            }
            let classical_send = CipherState::new(*k_i2r, 0, interval);
            let classical_recv = CipherState::new(*k_r2i, 0, interval);
            let m = Zeroizing::new(kem_random);
            let (ct_arr, mut ss_arr) = ek.encapsulate_deterministic(&B32::from(*m));
            let ct = ct_arr.as_slice().to_vec();
            if ct.len() != MLKEM768_CT_LEN {
                ss_arr.as_mut_slice().zeroize();
                return Err(NoiseError::InvalidMlKem);
            }
            let mut ss = Zeroizing::new([0u8; 32]);
            ss.copy_from_slice(ss_arr.as_slice());
            ss_arr.as_mut_slice().zeroize();
            let (h_i2r, h_r2i) = derive_hybrid_keys(self.channel, &mut ss, &k_i2r, &k_r2i, &h, &ct);
            let hybrid_send = CipherState::new(*h_i2r, 0, interval);
            let hybrid_recv = CipherState::new(*h_r2i, 0, interval);
            return Ok(PendingInitiatorSession {
                classical_send,
                classical_recv,
                hybrid_send: Some(hybrid_send),
                hybrid_recv: Some(hybrid_recv),
                kem_ct: Some(ct),
                handshake_hash: h,
                remote_static: self.remote_static,
                kind: self.kind,
                rekey_interval: interval,
                split_key_i2r: k_i2r,
                split_key_r2i: k_r2i,
                hybrid_key_i2r: Some(h_i2r),
                hybrid_key_r2i: Some(h_r2i),
            });
        }

        // Classical answer that echoes rekey:65536 without pq.
        if self.offered_pq && self.pq_mode == PqMode::Require {
            return Err(NoiseError::PqRequired);
        }
        let expected = encode_payload_line(&PqAcceptLine {
            v: 1,
            pq: None,
            rekey: Some(NEGOTIATED_REKEY_INTERVAL),
        })
        .map_err(|_| NoiseError::BadMessage2)?;
        if interval != NEGOTIATED_REKEY_INTERVAL || p2 != expected {
            return Err(NoiseError::BadMessage2);
        }
        Ok(self.into_classical_session(h, interval, k_i2r, k_r2i))
    }
}

/// Responder handshake state machine (used in Rust golden-vector verification and loopback tests).
pub struct ResponderHandshake {
    channel: ChannelTag,
    kind: u8,
    has_psk: bool,
    sym: SymmetricState,
    remote_eph: [u8; 32],
    pub remote_static: [u8; 32],
    pub payload: SessionPayload,
    pub rekey_interval: u64,
    pub offered_pq: bool,
}

impl ResponderHandshake {
    pub fn read_message1(
        channel: ChannelTag,
        local: &PenIdentity,
        responder_node_id: &str,
        msg1: &[u8],
        pq_mode: PqMode,
    ) -> Result<Self, NoiseError> {
        if msg1.is_empty() || msg1.len() > MAX_FIRST_MESSAGE {
            return Err(NoiseError::Message1TooLarge);
        }
        let kind = msg1[0];
        if !matches!(kind, KIND_SESSION | KIND_JOIN | KIND_ACCOUNT) {
            return Err(NoiseError::InvalidKind(kind));
        }
        if msg1.len() < 1 + 32 + 48 + 16 {
            return Err(NoiseError::Crypto);
        }
        let re_slice = &msg1[1..33];
        if !valid_x25519_public(re_slice) {
            return Err(NoiseError::Identity(IdentityError::InvalidX25519Public));
        }
        let mut remote_eph = [0u8; 32];
        remote_eph.copy_from_slice(re_slice);
        let has_psk = kind == KIND_JOIN;
        let proto = if has_psk {
            PROTOCOL_IKPSK2
        } else {
            PROTOCOL_IK
        };
        let mut sym = SymmetricState::new(proto);
        sym.mix_hash(&prologue(channel, responder_node_id, kind));
        sym.mix_hash(local.noise_pub());

        sym.mix_hash(&remote_eph);
        if has_psk {
            sym.mix_key(&remote_eph);
        }
        let es = x25519_dh(local.noise_priv(), &remote_eph)?;
        sym.mix_key(es.as_ref());
        let rs_vec = sym.decrypt_and_hash(&msg1[33..81])?;
        if !valid_x25519_public(&rs_vec) {
            return Err(NoiseError::Identity(IdentityError::InvalidX25519Public));
        }
        let remote_static: [u8; 32] = rs_vec.try_into().map_err(|_| NoiseError::Crypto)?;
        let ss = x25519_dh(local.noise_priv(), &remote_static)?;
        sym.mix_key(ss.as_ref());
        let line = sym.decrypt_and_hash(&msg1[81..])?;
        let body = validate_json_line(&line)?;
        let payload: SessionPayload =
            serde_json::from_slice(body).map_err(|_| NoiseError::MalformedPayload)?;
        if payload.v != 1 {
            return Err(NoiseError::MalformedPayload);
        }
        let rekey_interval = parse_rekey_interval(&line)?;
        let offered_pq = payload.pq.as_deref() == Some(PQ_KEM_NAME) && pq_mode != PqMode::Off;
        if pq_mode == PqMode::Require && !offered_pq {
            return Err(NoiseError::PqRequired);
        }

        Ok(Self {
            channel,
            kind,
            has_psk,
            sym,
            remote_eph,
            remote_static,
            payload,
            rekey_interval,
            offered_pq,
        })
    }

    /// Mix responder ephemeral key and `ee`/`se` DH outputs into `self.sym`.
    fn mix_responder_ephemeral(
        &mut self,
        eph_priv: &[u8; 32],
        mix_psk_key: bool,
    ) -> Result<[u8; 32], NoiseError> {
        let eph_pub = x25519_public_from_private(eph_priv);
        self.sym.mix_hash(&eph_pub);
        if mix_psk_key {
            self.sym.mix_key(&eph_pub);
        }
        let ee = x25519_dh(eph_priv, &self.remote_eph)?;
        self.sym.mix_key(ee.as_ref());
        let se = x25519_dh(eph_priv, &self.remote_static)?;
        self.sym.mix_key(se.as_ref());
        Ok(eph_pub)
    }

    /// Write an explained refusal message 2 (`{"v":1,"refused":reason}\n`).
    pub fn write_explained_refusal(
        mut self,
        reason: &str,
        eph_priv: [u8; 32],
    ) -> Result<Vec<u8>, NoiseError> {
        let eph_priv = Zeroizing::new(eph_priv);
        let eph_pub = self.mix_responder_ephemeral(&eph_priv, false)?;
        let line = encode_payload_line(&RefusalLine {
            v: 1,
            refused: reason.to_owned(),
        })?;
        let ct = self.sym.encrypt_and_hash(&line)?;
        let mut msg2 = Vec::with_capacity(32 + ct.len());
        msg2.extend_from_slice(&eph_pub);
        msg2.extend_from_slice(&ct);
        Ok(msg2)
    }

    /// Write message 2 and return `(msg2, PendingResponderSession)`.
    pub fn write_message2(
        mut self,
        psk: Option<[u8; 32]>,
        eph_priv: [u8; 32],
        mlkem_seed: Option<[u8; 64]>,
    ) -> Result<(Vec<u8>, PendingResponderSession), NoiseError> {
        let eph_priv = Zeroizing::new(eph_priv);
        let eph_pub = self.mix_responder_ephemeral(&eph_priv, self.has_psk)?;
        if self.has_psk {
            let psk_bytes = Zeroizing::new(psk.ok_or(NoiseError::Crypto)?);
            self.sym.mix_key_and_hash(psk_bytes.as_ref());
        }

        let rekey_echo =
            (self.rekey_interval == NEGOTIATED_REKEY_INTERVAL).then_some(NEGOTIATED_REKEY_INTERVAL);
        let mut dk_opt = None;
        let answer = if self.offered_pq {
            let seed_bytes = match mlkem_seed {
                Some(s) => Zeroizing::new(s),
                None => {
                    let mut s = Zeroizing::new([0u8; 64]);
                    fill_random(s.as_mut())?;
                    s
                }
            };
            let dk = ml_kem::DecapsulationKey::<MlKem768>::from_seed(Seed::from(*seed_bytes));
            let ek_bytes = dk.encapsulation_key().to_bytes();
            let line = encode_payload_line(&PqAcceptLine {
                v: 1,
                pq: Some(encode_b64url(ek_bytes.as_slice())),
                rekey: rekey_echo,
            })?;
            dk_opt = Some(dk);
            line
        } else if let Some(rekey) = rekey_echo {
            encode_payload_line(&PqAcceptLine {
                v: 1,
                pq: None,
                rekey: Some(rekey),
            })?
        } else {
            MSG2_CLASSICAL_PAYLOAD.to_vec()
        };

        let ct = self.sym.encrypt_and_hash(&answer)?;
        let mut msg2 = Vec::with_capacity(32 + ct.len());
        msg2.extend_from_slice(&eph_pub);
        msg2.extend_from_slice(&ct);

        let (k_i2r, k_r2i) = self.sym.split();
        let h = self.sym.h;
        let pending = PendingResponderSession {
            channel: self.channel,
            send: CipherState::new(*k_r2i, 0, self.rekey_interval),
            recv: CipherState::new(*k_i2r, 0, self.rekey_interval),
            dk: dk_opt,
            handshake_hash: h,
            remote_static: self.remote_static,
            kind: self.kind,
            rekey_interval: self.rekey_interval,
        };
        Ok((msg2, pending))
    }
}

pub struct PendingResponderSession {
    channel: ChannelTag,
    send: CipherState,
    recv: CipherState,
    dk: Option<ml_kem::DecapsulationKey<MlKem768>>,
    pub handshake_hash: [u8; 32],
    pub remote_static: [u8; 32],
    pub kind: u8,
    pub rekey_interval: u64,
}

impl PendingResponderSession {
    /// Complete responder confirmation from the 1 (classical) or 2 (hybrid) confirmation records.
    pub fn confirm(mut self, confirm_records: &[&[u8]]) -> Result<NoiseSession, NoiseError> {
        let (send, mut recv, hybrid) = if let Some(dk) = self.dk.take() {
            if confirm_records.len() != 2 {
                return Err(NoiseError::Crypto);
            }
            let ct = self.recv.decrypt_record(confirm_records[0])?;
            if ct.len() != MLKEM768_CT_LEN {
                return Err(NoiseError::InvalidMlKem);
            }
            let ct_arr: [u8; MLKEM768_CT_LEN] = ct
                .as_slice()
                .try_into()
                .map_err(|_| NoiseError::InvalidMlKem)?;
            let mut ss_arr = dk.decapsulate(&Array::from(ct_arr));
            let mut ss = Zeroizing::new([0u8; 32]);
            ss.copy_from_slice(ss_arr.as_slice());
            ss_arr.as_mut_slice().zeroize();
            let k_i2r = *self.recv.key_bytes();
            let k_r2i = *self.send.key_bytes();
            let (h_i2r, h_r2i) = derive_hybrid_keys(
                self.channel,
                &mut ss,
                &k_i2r,
                &k_r2i,
                &self.handshake_hash,
                &ct,
            );
            let mut h_recv = CipherState::new(*h_i2r, 0, self.rekey_interval);
            let confirm = h_recv.decrypt_record(confirm_records[1])?;
            if !confirm.is_empty() {
                return Err(NoiseError::NonEmptyConfirmation);
            }
            (
                CipherState::new(*h_r2i, 0, self.rekey_interval),
                h_recv,
                true,
            )
        } else {
            if confirm_records.len() != 1 {
                return Err(NoiseError::Crypto);
            }
            let confirm = self.recv.decrypt_record(confirm_records[0])?;
            if !confirm.is_empty() {
                return Err(NoiseError::NonEmptyConfirmation);
            }
            (self.send, self.recv, false)
        };
        let _ = &mut recv;
        Ok(NoiseSession {
            send,
            recv,
            handshake_hash: self.handshake_hash,
            remote_static: self.remote_static,
            kind: self.kind,
            hybrid,
            rekey_interval: self.rekey_interval,
        })
    }
}
