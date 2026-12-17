//! Lane P1-A: every existing Go-generated vector file that covers \`goat2-pen-proto\` (\`01\`, \`02\`, \`03\`, \`05\` under
//! \`pen/conformance-vectors/\`), read through the crate's facade paths, with every responder step of \`01\` run through
//! \`goat2_pen_proto::responder\` (the host's responder) instead of the phone's raw \`ResponderHandshake\`, and the uplink
//! challenge of \`03\` through \`goat2_pen_proto::challenge\`. Derived from
//! \`crates/goat2-mobile-transport/tests/pen_conformance_vectors.rs\` (the phone's copy of the same checks); \`04\` (path
//! race) and \`06\` (direct hints) are not P1-A modules.

use goat2_pen_proto::challenge;
use goat2_pen_proto::identity::{
    PenIdentity, decode_key_32, encode_b64url, valid_node_id, valid_node_name, valid_x25519_public,
    verify_ed25519,
};
use goat2_pen_proto::login::{
    Assertion, LoginBinding, LoginKey, apple_signin_message, delete_account_message,
    entitlement_refresh_message, forget_message, link_identity_message, login_kid, poll_message,
    redeem_early_access_message, register_message, start_message, valid_account_id, vouch_message,
};
use goat2_pen_proto::noise::{
    CipherState, InitiatorHandshake, KIND_JOIN, KIND_SESSION, LEGACY_REKEY_INTERVAL,
    NEGOTIATED_REKEY_INTERVAL, NoiseError, PqMode, ResponderHandshake, SessionPayload,
    encode_payload_with_offer, invite_id, join_psk, pair_code, pair_sas, parse_pq_accept,
    parse_rekey_interval, prologue, service_invite_id, service_psk,
};
use goat2_pen_proto::responder::{
    self, Admit, Confirm, ResponderPolicy, read_message1, responder_split_keys,
};
use goat2_pen_proto::stream::{PenStreamState, StreamRecord};
use goat2_pen_proto::wire::{
    ACK_EVERY, ChannelTag, HEADER_LEN, MAX_ACK, MAX_RELAY_MESSAGE, MuxFrame, RelayAckTracker,
    TunnelMuxState, WireError, challenge_message, close_code, decode_pairing_qr,
    effective_relay_close_code, is_control_stream, parse_ack, relay_origin, websocket_url,
};
use serde::Deserialize;
use std::path::PathBuf;

fn vector_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../pen/conformance-vectors")
        .join(name)
}

fn read_vector_json<T: for<'de> Deserialize<'de>>(name: &str) -> T {
    let path = vector_path(name);
    let raw = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));
    serde_json::from_str(&raw).unwrap_or_else(|e| panic!("failed to parse {}: {e}", path.display()))
}

fn unhex(s: &str) -> Vec<u8> {
    assert_eq!(s.len() % 2, 0, "odd hex length: {s}");
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("valid hex"))
        .collect()
}

fn unhex_32(s: &str) -> [u8; 32] {
    unhex(s).try_into().expect("32 bytes")
}

fn unhex_64(s: &str) -> [u8; 64] {
    unhex(s).try_into().expect("64 bytes")
}

fn to_hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

// ---- 01-noise-handshake.json ----

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct KeyVec {
    sign_seed: String,
    noise_priv: String,
    sign_pub: String,
    noise_pub: String,
    node_id: String,
}

#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
struct TranscriptVec {
    kind: u8,
    prologue: String,
    psk: Option<String>,
    initiator_ephemeral_priv: String,
    responder_ephemeral_priv: String,
    payload1: String,
    message1: String,
    payload2: String,
    message2: String,
    handshake_hash: String,
    split_key_initiator_to_responder: String,
    split_key_responder_to_initiator: String,
    key_confirmation: String,
    initiator_record_plaintext: String,
    initiator_record: String,
    responder_record_plaintext: String,
    responder_record: String,
    rekey_interval: u64,
    hybrid: bool,
    mlkem_seed: Option<String>,
    mlkem_encapsulation_random: Option<String>,
    mlkem_encapsulation_key: Option<String>,
    mlkem_ciphertext: Option<String>,
    kem_record: Option<String>,
    mlkem_shared_secret: Option<String>,
    hybrid_key_initiator_to_responder: Option<String>,
    hybrid_key_responder_to_initiator: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ServicePairVec {
    service_name: String,
    secret: String,
    invite_id: String,
    psk: String,
    transcript: TranscriptVec,
    sas: String,
    sas_text: String,
    code: String,
    boundary_codes: Vec<BoundaryCodeVec>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BoundaryCodeVec {
    sas_prefix: String,
    code: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RekeyBoundariesVec {
    initial_key: String,
    rekeyed_key: String,
    double_rekey_key: String,
    interval65536: u64,
    legacy_interval: u64,
    nonce_before_first_rekey: u64,
    cipher_before_first: String,
    nonce_after_first_rekey: u64,
    cipher_after_first: String,
    nonce_after_second_rekey: u64,
    cipher_after_second: String,
    sample_plaintext: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PayloadOverflowVec {
    max_payload_bytes: usize,
    #[serde(rename = "droppedRekeyKeptPQ")]
    dropped_rekey_kept_pq: String,
    #[serde(rename = "droppedRekeyAndPQ")]
    dropped_rekey_and_pq: String,
    require_mode_fails: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExplainedRefusalVec {
    reason: String,
    initiator_ephemeral_priv: String,
    responder_ephemeral_priv: String,
    payload1: String,
    message1: String,
    payload2: String,
    message2: String,
    close_code: u16,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NegativeCaseVec {
    name: String,
    kind: String,
    input_hex: Option<String>,
    payload: Option<String>,
    expected_code: u16,
    expected_rejected: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NoiseConformanceFile {
    schema: String,
    responder: KeyVec,
    initiator: KeyVec,
    invite_secret: String,
    invite_id: String,
    join_psk: String,
    ik_classical: TranscriptVec,
    ik_rekey65536: TranscriptVec,
    ik_hybrid_mlkem768: TranscriptVec,
    ik_hybrid_rekey65536: TranscriptVec,
    ik_hybrid_classical_fallback: TranscriptVec,
    ikpsk2_join: TranscriptVec,
    ikpsk2_service_pair: ServicePairVec,
    rekey_boundaries: RekeyBoundariesVec,
    payload_overflow: PayloadOverflowVec,
    explained_refusals: Vec<ExplainedRefusalVec>,
    negative_cases: Vec<NegativeCaseVec>,
}

// discipline-allow: suppression-reason test helper validating a full multi-parameter Noise handshake transcript
#[allow(clippy::too_many_arguments)]
fn verify_transcript(
    label: &str,
    resp: &PenIdentity,
    init: &PenIdentity,
    tr: &TranscriptVec,
    payload: &SessionPayload,
    init_pq: PqMode,
    resp_pq: PqMode,
    offer_rekey: bool,
) {
    assert_eq!(
        to_hex(&prologue(ChannelTag::Release, &resp.node_id(), tr.kind)),
        tr.prologue,
        "{label}: prologue mismatch"
    );
    let psk = tr.psk.as_deref().map(unhex_32);
    let ie = unhex_32(&tr.initiator_ephemeral_priv);
    let re = unhex_32(&tr.responder_ephemeral_priv);

    let (init_hs, msg1) = InitiatorHandshake::start_with_ephemeral(
        ChannelTag::Release,
        tr.kind,
        &resp.node_id(),
        *resp.noise_pub(),
        init,
        psk,
        payload,
        init_pq,
        offer_rekey,
        ie,
    )
    .unwrap_or_else(|e| panic!("{label}: initiator start failed: {e}"));
    assert_eq!(to_hex(&msg1), tr.message1, "{label}: message1 mismatch");

    // The host responder (goat2_pen_proto::responder) reads message 1 and answers it.
    let policy = ResponderPolicy {
        channel: ChannelTag::Release,
        node_id: resp.node_id(),
        pq: resp_pq,
    };
    let m1 = read_message1(&policy, resp, &msg1)
        .unwrap_or_else(|c| panic!("{label}: responder read_message1 closed: {c:?}"));
    assert_eq!(*m1.remote_static(), *init.noise_pub());
    assert_eq!(m1.kind(), tr.kind, "{label}: kind");
    assert_eq!(
        m1.rekey_interval(),
        tr.rekey_interval,
        "{label}: rekey interval"
    );
    assert_eq!(m1.offered_pq(), tr.hybrid, "{label}: PQ answer");
    assert_eq!(
        format!("{}\n", serde_json::to_string(m1.payload()).unwrap()),
        tr.payload1,
        "{label}: payload1"
    );
    // The split keys from the chaining key alone (what the responder uses to check a hybrid record 0 early).
    let mut eph_pub = [0u8; 32];
    eph_pub.copy_from_slice(&msg1[1..33]);
    let (k_i2r, k_r2i) =
        responder_split_keys(tr.kind, resp, &eph_pub, init.noise_pub(), &re, psk.as_ref())
            .expect("split keys");
    assert_eq!(
        to_hex(k_i2r.as_ref()),
        tr.split_key_initiator_to_responder,
        "{label}: responder split i2r key"
    );
    assert_eq!(
        to_hex(k_r2i.as_ref()),
        tr.split_key_responder_to_initiator,
        "{label}: responder split r2i key"
    );

    let mlkem_seed = tr.mlkem_seed.as_deref().map(unhex_64);
    let answer = m1
        .answer_with(
            resp,
            match psk {
                Some(p) => Admit::accept_with_psk(&p),
                None => Admit::Accept { psk: None },
            },
            re,
            mlkem_seed,
        )
        .unwrap_or_else(|c| panic!("{label}: responder answer closed: {c:?}"));
    let msg2 = answer.message2.clone();
    assert_eq!(to_hex(&msg2), tr.message2, "{label}: message2 mismatch");
    let mut confirming = answer.confirming;
    assert_eq!(confirming.hybrid(), tr.hybrid);
    assert_eq!(confirming.records_left(), if tr.hybrid { 2 } else { 1 });

    let kem_rand = tr
        .mlkem_encapsulation_random
        .as_deref()
        .map(unhex_32)
        .unwrap_or([0u8; 32]);
    let init_pending = init_hs
        .read_message2_with_kem_random(&msg2, kem_rand)
        .unwrap_or_else(|e| panic!("{label}: initiator read_message2 failed: {e}"));

    assert_eq!(
        to_hex(&init_pending.handshake_hash),
        tr.handshake_hash,
        "{label}: initiator handshakeHash mismatch"
    );
    assert_eq!(
        to_hex(init_pending.split_key_i2r.as_ref()),
        tr.split_key_initiator_to_responder,
        "{label}: split i2r key mismatch"
    );
    assert_eq!(
        to_hex(init_pending.split_key_r2i.as_ref()),
        tr.split_key_responder_to_initiator,
        "{label}: split r2i key mismatch"
    );
    assert_eq!(init_pending.is_hybrid(), tr.hybrid);
    assert_eq!(init_pending.rekey_interval, tr.rekey_interval);

    if tr.hybrid {
        assert_eq!(
            to_hex(init_pending.hybrid_key_i2r.as_ref().unwrap().as_ref()),
            tr.hybrid_key_initiator_to_responder.as_deref().unwrap(),
            "{label}: hybrid i2r key mismatch"
        );
        assert_eq!(
            to_hex(init_pending.hybrid_key_r2i.as_ref().unwrap().as_ref()),
            tr.hybrid_key_responder_to_initiator.as_deref().unwrap(),
            "{label}: hybrid r2i key mismatch"
        );
    }

    let (confirm_records, mut init_sec) = init_pending.confirm().expect("initiator confirm");
    if tr.hybrid {
        assert_eq!(confirm_records.len(), 2);
        assert_eq!(
            to_hex(&confirm_records[0]),
            tr.kem_record.as_deref().unwrap(),
            "{label}: kemRecord mismatch"
        );
        assert_eq!(
            to_hex(&confirm_records[1]),
            tr.key_confirmation,
            "{label}: hybrid keyConfirmation mismatch"
        );
    } else {
        assert_eq!(confirm_records.len(), 1);
        assert_eq!(
            to_hex(&confirm_records[0]),
            tr.key_confirmation,
            "{label}: keyConfirmation mismatch"
        );
    }

    let (last, first) = confirm_records
        .split_last()
        .expect("one confirmation record");
    for rec in first {
        confirming = match confirming.on_record(rec) {
            Confirm::More(c) => *c,
            Confirm::Established(_) => {
                panic!("{label}: established before the hybrid confirmation")
            }
            Confirm::Close(c) => panic!("{label}: record 0 closed: {c:?}"),
        };
        assert_eq!(confirming.records_left(), 1);
    }
    let established = match confirming.on_record(last) {
        Confirm::Established(e) => e,
        Confirm::More(_) => panic!("{label}: still confirming"),
        Confirm::Close(c) => panic!("{label}: confirmation closed: {c:?}"),
    };
    assert_eq!(established.kind, tr.kind);
    assert_eq!(established.raise_queue, tr.kind != responder_kind_account());
    let mut resp_sec = established.session;
    assert_eq!(resp_sec.hybrid, tr.hybrid);
    assert_eq!(
        to_hex(&resp_sec.handshake_hash),
        tr.handshake_hash,
        "{label}: responder handshakeHash mismatch"
    );

    let init_ct = init_sec
        .send
        .encrypt_record(tr.initiator_record_plaintext.as_bytes())
        .expect("encrypt initiator record");
    assert_eq!(
        to_hex(&init_ct),
        tr.initiator_record,
        "{label}: initiatorRecord mismatch"
    );
    let resp_got = resp_sec
        .recv
        .decrypt_record(&init_ct)
        .expect("decrypt initiator record");
    assert_eq!(resp_got, tr.initiator_record_plaintext.as_bytes());

    let resp_ct = resp_sec
        .send
        .encrypt_record(tr.responder_record_plaintext.as_bytes())
        .expect("encrypt responder record");
    assert_eq!(
        to_hex(&resp_ct),
        tr.responder_record,
        "{label}: responderRecord mismatch"
    );
    let init_got = init_sec
        .recv
        .decrypt_record(&resp_ct)
        .expect("decrypt responder record");
    assert_eq!(init_got, tr.responder_record_plaintext.as_bytes());

    // Sanity-check payload1/payload2 & mlkem metadata fields are non-empty where expected.
    assert!(!tr.payload1.is_empty());
    assert!(!tr.payload2.is_empty());
    if tr.hybrid {
        assert_eq!(
            unhex(tr.mlkem_encapsulation_key.as_deref().unwrap()).len(),
            1184
        );
        assert_eq!(unhex(tr.mlkem_ciphertext.as_deref().unwrap()).len(), 1088);
        assert_eq!(unhex(tr.mlkem_shared_secret.as_deref().unwrap()).len(), 32);
    }
}

#[test]
fn conformance_01_noise_handshake() {
    let f: NoiseConformanceFile = read_vector_json("01-noise-handshake.json");
    assert_eq!(f.schema, "pen-conformance/1");

    let resp = PenIdentity::from_seeds(
        unhex_32(&f.responder.sign_seed),
        unhex_32(&f.responder.noise_priv),
    )
    .unwrap();
    let init = PenIdentity::from_seeds(
        unhex_32(&f.initiator.sign_seed),
        unhex_32(&f.initiator.noise_priv),
    )
    .unwrap();
    assert_eq!(resp.sign_pub_b64(), f.responder.sign_pub);
    assert_eq!(resp.noise_pub_b64(), f.responder.noise_pub);
    assert_eq!(resp.node_id(), f.responder.node_id);
    assert_eq!(init.sign_pub_b64(), f.initiator.sign_pub);
    assert_eq!(init.noise_pub_b64(), f.initiator.noise_pub);
    assert_eq!(init.node_id(), f.initiator.node_id);

    let secret = unhex(&f.invite_secret);
    assert_eq!(invite_id(ChannelTag::Release, &secret), f.invite_id);
    assert_eq!(
        to_hex(
            join_psk(
                ChannelTag::Release,
                &secret,
                &resp.node_id(),
                resp.noise_pub()
            )
            .as_ref()
        ),
        f.join_psk
    );

    verify_transcript(
        "ikClassical",
        &resp,
        &init,
        &f.ik_classical,
        &SessionPayload::tcp(22),
        PqMode::Off,
        PqMode::Prefer,
        false,
    );
    verify_transcript(
        "ikRekey65536",
        &resp,
        &init,
        &f.ik_rekey65536,
        &SessionPayload::tcp(22),
        PqMode::Off,
        PqMode::Prefer,
        true,
    );
    verify_transcript(
        "ikHybridMlkem768",
        &resp,
        &init,
        &f.ik_hybrid_mlkem768,
        &SessionPayload::tcp(22),
        PqMode::Prefer,
        PqMode::Prefer,
        false,
    );
    verify_transcript(
        "ikHybridRekey65536",
        &resp,
        &init,
        &f.ik_hybrid_rekey65536,
        &SessionPayload::service("goat2", true),
        PqMode::Prefer,
        PqMode::Prefer,
        true,
    );
    verify_transcript(
        "ikHybridClassicalFallback",
        &resp,
        &init,
        &f.ik_hybrid_classical_fallback,
        &SessionPayload::service("goat2", true),
        PqMode::Prefer,
        PqMode::Off,
        true,
    );
    verify_transcript(
        "ikpsk2Join",
        &resp,
        &init,
        &f.ikpsk2_join,
        &SessionPayload::join(&f.invite_id, "joiner"),
        PqMode::Off,
        PqMode::Prefer,
        false,
    );

    // Service pair + SAS + 6-digit boundary codes
    let sp = &f.ikpsk2_service_pair;
    let svc_secret = unhex(&sp.secret);
    assert_eq!(
        service_invite_id(ChannelTag::Release, &svc_secret),
        sp.invite_id
    );
    assert_eq!(
        to_hex(
            service_psk(
                ChannelTag::Release,
                &svc_secret,
                &resp.node_id(),
                resp.noise_pub(),
                &sp.service_name
            )
            .as_ref()
        ),
        sp.psk
    );
    verify_transcript(
        "ikpsk2ServicePair",
        &resp,
        &init,
        &sp.transcript,
        &SessionPayload::service_pair(&sp.invite_id, &sp.service_name),
        PqMode::Off,
        PqMode::Prefer,
        false,
    );
    let h = unhex_32(&sp.transcript.handshake_hash);
    let sas = pair_sas(&h);
    assert_eq!(to_hex(&sas), sp.sas);
    assert_eq!(encode_b64url(&sas), sp.sas_text);
    assert_eq!(pair_code(&sas), sp.code);
    for bc in &sp.boundary_codes {
        let mut full = unhex(&bc.sas_prefix);
        full.resize(32, 0);
        assert_eq!(pair_code(&full), bc.code);
    }

    // Rekey boundaries (65536, 131072, legacy 2^20) + nonce monotonic across REKEY()
    let rb = &f.rekey_boundaries;
    assert_eq!(rb.interval65536, NEGOTIATED_REKEY_INTERVAL);
    assert_eq!(rb.legacy_interval, LEGACY_REKEY_INTERVAL);
    let mut cs = CipherState::new(
        unhex_32(&rb.initial_key),
        rb.nonce_before_first_rekey,
        rb.interval65536,
    );
    let ct_before = cs.encrypt_record(rb.sample_plaintext.as_bytes()).unwrap();
    assert_eq!(to_hex(&ct_before), rb.cipher_before_first);
    assert_eq!(cs.nonce(), rb.nonce_after_first_rekey);
    assert_eq!(to_hex(cs.key_bytes()), rb.rekeyed_key);
    let ct_after1 = cs.encrypt_record(rb.sample_plaintext.as_bytes()).unwrap();
    assert_eq!(to_hex(&ct_after1), rb.cipher_after_first);

    let mut cs2 = CipherState::new(
        unhex_32(&rb.rekeyed_key),
        rb.nonce_after_second_rekey - 1,
        rb.interval65536,
    );
    let _ = cs2.encrypt_record(rb.sample_plaintext.as_bytes()).unwrap();
    assert_eq!(cs2.nonce(), rb.nonce_after_second_rekey);
    assert_eq!(to_hex(cs2.key_bytes()), rb.double_rekey_key);
    let ct_after2 = cs2.encrypt_record(rb.sample_plaintext.as_bytes()).unwrap();
    assert_eq!(to_hex(&ct_after2), rb.cipher_after_second);

    // Payload overflow (2048 B cap: drops rekey first, then pq under prefer; fails under require)
    let ov = &f.payload_overflow;
    assert_eq!(ov.max_payload_bytes, 2048);
    let (line1, pq1) = encode_payload_with_offer(
        &SessionPayload::service("a".repeat(1995), false),
        PqMode::Prefer,
        true,
    )
    .unwrap();
    assert!(pq1);
    assert_eq!(String::from_utf8(line1).unwrap(), ov.dropped_rekey_kept_pq);

    let (line2, pq2) = encode_payload_with_offer(
        &SessionPayload::service("b".repeat(2005), false),
        PqMode::Prefer,
        true,
    )
    .unwrap();
    assert!(!pq2);
    assert_eq!(String::from_utf8(line2).unwrap(), ov.dropped_rekey_and_pq);

    let req_err = encode_payload_with_offer(
        &SessionPayload::service("b".repeat(2005), false),
        PqMode::Require,
        true,
    )
    .unwrap_err();
    assert_eq!(
        matches!(req_err, NoiseError::PqRequired),
        ov.require_mode_fails
    );

    // Explained refusals (unlisted and unregistered)
    for er in &f.explained_refusals {
        let ie = unhex_32(&er.initiator_ephemeral_priv);
        let re = unhex_32(&er.responder_ephemeral_priv);
        let (init_hs, msg1) = InitiatorHandshake::start_with_ephemeral(
            ChannelTag::Release,
            KIND_SESSION,
            &resp.node_id(),
            *resp.noise_pub(),
            &init,
            None,
            &SessionPayload::service("goat2", true),
            PqMode::Prefer,
            true,
            ie,
        )
        .unwrap();
        assert_eq!(to_hex(&msg1), er.message1);
        let policy = ResponderPolicy {
            channel: ChannelTag::Release,
            node_id: resp.node_id(),
            pq: PqMode::Prefer,
        };
        let m1 = read_message1(&policy, &resp, &msg1).unwrap();
        assert!(m1.asks_refusal());
        let close = m1
            .answer_with(
                &resp,
                Admit::Explain {
                    reason: er.reason.clone(),
                },
                re,
                None,
            )
            .err()
            .expect("an explained refusal closes");
        assert_eq!(close.code, er.close_code);
        assert_eq!(
            close.reason,
            responder::CloseReason::Explained(er.reason.clone())
        );
        let msg2 = close.message2.expect("explained in message 2");
        assert_eq!(to_hex(&msg2), er.message2);
        let err = init_hs.read_message2(&msg2).err().unwrap();
        assert_eq!(
            err,
            NoiseError::ExplainedRefusal {
                reason: er.reason.clone()
            }
        );
        assert_eq!(err.close_code(), er.close_code);
        assert!(!er.payload1.is_empty() && !er.payload2.is_empty());
    }

    // Negative cases
    for nc in &f.negative_cases {
        match nc.kind.as_str() {
            "x25519_pubkey" => {
                let raw = unhex(nc.input_hex.as_deref().unwrap());
                assert_eq!(
                    !valid_x25519_public(&raw),
                    nc.expected_rejected,
                    "{}",
                    nc.name
                );
            }
            "rekey_payload" => {
                let res = parse_rekey_interval(nc.payload.as_deref().unwrap().as_bytes());
                assert_eq!(res.is_err(), nc.expected_rejected, "{}", nc.name);
            }
            "kind_byte" => {
                let k = unhex(nc.input_hex.as_deref().unwrap())[0];
                let res = InitiatorHandshake::start_with_ephemeral(
                    ChannelTag::Release,
                    k,
                    &resp.node_id(),
                    *resp.noise_pub(),
                    &init,
                    None,
                    &SessionPayload::tcp(22),
                    PqMode::Off,
                    false,
                    [0x66u8; 32],
                );
                assert_eq!(res.is_err(), nc.expected_rejected, "{}", nc.name);
                assert_eq!(res.err().unwrap().close_code(), nc.expected_code);
            }
            "mlkem_ek_payload" => {
                let res = parse_pq_accept(nc.payload.as_deref().unwrap().as_bytes());
                assert_eq!(res.is_none(), nc.expected_rejected, "{}", nc.name);
            }
            other => panic!("unexpected negative kind {other}"),
        }
    }

    // Cross-channel rejection: Dev initiator cannot complete handshake with Release responder!
    let (_dev_hs, dev_msg1) = InitiatorHandshake::start_with_ephemeral(
        ChannelTag::Dev,
        KIND_SESSION,
        &resp.node_id(),
        *resp.noise_pub(),
        &init,
        None,
        &SessionPayload::service("goat2", true),
        PqMode::Prefer,
        true,
        [0x66u8; 32],
    )
    .unwrap();
    let cross = ResponderHandshake::read_message1(
        ChannelTag::Release,
        &resp,
        &resp.node_id(),
        &dev_msg1,
        PqMode::Prefer,
    );
    assert!(cross.is_err(), "cross-channel handshake must fail");

    // PQRequire refuses classical fallback with PqRequired (4400)
    let (req_hs, _m1) = InitiatorHandshake::start_with_ephemeral(
        ChannelTag::Release,
        KIND_SESSION,
        &resp.node_id(),
        *resp.noise_pub(),
        &init,
        None,
        &SessionPayload::service("goat2", true),
        PqMode::Require,
        true,
        unhex_32(&f.ik_hybrid_classical_fallback.initiator_ephemeral_priv),
    )
    .unwrap();
    let err = req_hs
        .read_message2(&unhex(&f.ik_hybrid_classical_fallback.message2))
        .err()
        .unwrap();
    assert_eq!(err, NoiseError::PqRequired);
    assert_eq!(err.close_code(), close_code::CRYPTO);

    // Nonce boundary: ordinary encrypt rejects u64::MAX, allows u64::MAX - 1
    let mut cs_edge = CipherState::new([0x11u8; 32], u64::MAX, LEGACY_REKEY_INTERVAL);
    assert_eq!(
        cs_edge.encrypt_record(b"hi").unwrap_err(),
        NoiseError::NonceExhausted
    );
    let mut cs_max_valid = CipherState::new([0x11u8; 32], u64::MAX - 1, LEGACY_REKEY_INTERVAL);
    assert!(cs_max_valid.encrypt_record(b"hi").is_ok());
    assert_eq!(cs_max_valid.nonce(), u64::MAX);
    assert_eq!(
        cs_max_valid.encrypt_record(b"hi").unwrap_err(),
        NoiseError::NonceExhausted
    );

    // Unused KIND_JOIN sanity check
    assert_eq!(KIND_JOIN, 0x03);
}

// ---- 02-wire-frames.json ----

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireFramesFile {
    schema: String,
    header_len: usize,
    max_relay_message: usize,
    max_stream_data: usize,
    stream_window: usize,
    credit_every: usize,
    mux_frames: Vec<MuxFrameVec>,
    mux_frame_errors: Vec<MuxFrameErrVec>,
    stream_records: Vec<StreamRecordVec>,
    stream_rejects: Vec<StreamRejectVec>,
    stream_scenarios: Vec<StreamScenarioVec>,
    channels: ChannelsVec,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MuxFrameVec {
    name: String,
    #[serde(rename = "type")]
    frame_type: u8,
    sid: u32,
    payload_hex: String,
    hex: String,
    close_code: Option<u16>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MuxFrameErrVec {
    name: String,
    hex: String,
    is_reserved: bool,
}

#[derive(Deserialize)]
struct StreamRecordVec {
    meaning: String,
    hex: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StreamRejectVec {
    why: String,
    records: Vec<String>,
    #[serde(default)]
    fill: usize,
    #[serde(default)]
    fill_size: usize,
    code: u16,
}

#[derive(Deserialize)]
struct StreamScenarioVec {
    name: String,
    steps: Vec<StreamStepVec>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StreamStepVec {
    action: String,
    #[serde(default)]
    bytes: usize,
    expected_inflight: usize,
    expected_pending: usize,
    #[serde(default)]
    expected_credit: u32,
    #[serde(default)]
    expected_code: u16,
}

#[derive(Deserialize)]
struct ChannelsVec {
    release: ChannelLabelsVec,
    dev: ChannelLabelsVec,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChannelLabelsVec {
    proto: String,
    prologue_prefix: String,
    join_invite_label: String,
    join_psk_label: String,
    service_invite_label: String,
    service_psk_label: String,
    hybrid_pq_label: String,
}

#[test]
fn conformance_02_wire_frames() {
    let f: WireFramesFile = read_vector_json("02-wire-frames.json");
    assert_eq!(f.schema, "pen-conformance/1");
    assert_eq!(f.header_len, HEADER_LEN);
    assert_eq!(f.max_relay_message, MAX_RELAY_MESSAGE);
    assert_eq!(f.max_stream_data, goat2_pen_proto::stream::MAX_STREAM_DATA);
    assert_eq!(f.stream_window, goat2_pen_proto::stream::STREAM_WINDOW);
    assert_eq!(f.credit_every, goat2_pen_proto::stream::CREDIT_EVERY);

    for mf in &f.mux_frames {
        let frame = MuxFrame {
            frame_type: mf.frame_type,
            sid: mf.sid,
            payload: unhex(&mf.payload_hex),
        };
        assert_eq!(to_hex(&frame.encode()), mf.hex, "{}", mf.name);
        let dec = MuxFrame::decode(&unhex(&mf.hex)).expect("decode valid mux frame");
        assert_eq!(dec, frame, "{}", mf.name);
        if let Some(code) = mf.close_code {
            assert_eq!(dec.close_code(), Some(code), "{}", mf.name);
        }
    }

    for err_case in &f.mux_frame_errors {
        let res = MuxFrame::decode(&unhex(&err_case.hex));
        assert!(res.is_err(), "{}", err_case.name);
        if err_case.is_reserved {
            assert!(
                matches!(res.unwrap_err(), WireError::ReservedFrameType(_)),
                "{}",
                err_case.name
            );
        }
    }

    for sr in &f.stream_records {
        let raw = unhex(&sr.hex);
        let rec = StreamRecord::decode(&raw).unwrap_or_else(|e| panic!("{}: {e}", sr.meaning));
        assert_eq!(to_hex(&rec.encode().unwrap()), sr.hex, "{}", sr.meaning);
    }

    for rej in &f.stream_rejects {
        let mut st = PenStreamState::default();
        let mut closed_code = None;
        for _ in 0..rej.fill {
            let mut rec = vec![0u8; 1 + rej.fill_size];
            rec[0] = goat2_pen_proto::stream::TYPE_DATA;
            if let Err(e) = st.on_recv_record(&rec) {
                closed_code = Some(e.close_code());
                break;
            }
        }
        if closed_code.is_none() {
            for r_hex in &rej.records {
                if let Err(e) = st.on_recv_record(&unhex(r_hex)) {
                    closed_code = Some(e.close_code());
                    break;
                }
            }
        }
        assert_eq!(closed_code, Some(rej.code), "reject case: {}", rej.why);
    }

    for sc in &f.stream_scenarios {
        let mut st = PenStreamState::default();
        for step in &sc.steps {
            let mut credit = 0u32;
            let mut code = 0u16;
            match step.action.as_str() {
                "recv_data" => {
                    let rec = StreamRecord::Data(vec![0u8; step.bytes]).encode().unwrap();
                    let out = st.on_recv_record(&rec).unwrap();
                    if let Some(c) = out.credit_to_send {
                        credit = c;
                    }
                }
                "consume" => {
                    if let Some(c) = st.on_consumed(step.bytes) {
                        credit = c;
                    }
                }
                "recv_fin" => {
                    let rec = StreamRecord::Fin.encode().unwrap();
                    let out = st.on_recv_record(&rec).unwrap();
                    if let Some(c) = out.credit_to_send {
                        credit = c;
                    }
                    if out.clean_close {
                        code = close_code::NORMAL;
                    }
                }
                "send_data" => {
                    st.on_send_data(step.bytes).unwrap();
                }
                "send_fin" => {
                    if st.on_send_fin() {
                        code = close_code::NORMAL;
                    }
                }
                "recv_credit" => {
                    let rec = StreamRecord::Credit(step.bytes as u32).encode().unwrap();
                    st.on_recv_record(&rec).unwrap();
                }
                other => panic!("unknown action {other}"),
            }
            assert_eq!(st.inflight(), step.expected_inflight, "{}", sc.name);
            assert_eq!(st.pending(), step.expected_pending, "{}", sc.name);
            assert_eq!(credit, step.expected_credit, "{}", sc.name);
            assert_eq!(code, step.expected_code, "{}", sc.name);
        }
    }

    for (tag, want) in [
        (ChannelTag::Release, &f.channels.release),
        (ChannelTag::Dev, &f.channels.dev),
    ] {
        assert_eq!(tag.proto(), want.proto);
        assert_eq!(tag.prologue_prefix(), want.prologue_prefix);
        assert_eq!(tag.join_invite_label(), want.join_invite_label);
        assert_eq!(tag.join_psk_label(), want.join_psk_label);
        assert_eq!(tag.service_invite_label(), want.service_invite_label);
        assert_eq!(tag.service_psk_label(), want.service_psk_label);
        assert_eq!(tag.hybrid_pq_label(), want.hybrid_pq_label);
    }
}

// ---- 03-relay-protocol.json ----

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RelayProtocolFile {
    schema: String,
    ack_every: u64,
    max_ack: u64,
    timeouts_ms: std::collections::BTreeMap<String, u64>,
    close_codes: std::collections::BTreeMap<String, u16>,
    uplink_challenge: UplinkChallengeVec,
    origins: Vec<OriginVec>,
    acks: Vec<AckVec>,
    control_streams: Vec<ControlStreamVec>,
    relay_reason_remap: RelayReasonRemapVec,
    compiled_relays: Vec<String>,
    #[serde(rename = "pairingQRs")]
    pairing_qrs: Vec<PairingQrVec>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UplinkChallengeVec {
    sign_seed: String,
    node_id: String,
    relay_origin: String,
    challenge: String,
    challenge_message: String,
    signature: String,
    answer: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OriginVec {
    url: String,
    origin: Option<String>,
    valid: bool,
    ws_path: Option<String>,
    ws_url: Option<String>,
}

#[derive(Deserialize)]
struct AckVec {
    text: String,
    value: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ControlStreamVec {
    stream: String,
    #[serde(default)]
    name: String,
    is_control: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RelayReasonRemapVec {
    raw_code: u16,
    reason: String,
    effective_code: u16,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PairingQrVec {
    name: String,
    version: u8,
    payload_hex: String,
    now_seconds: u64,
    valid: bool,
    error_code: Option<String>,
    node_id: Option<String>,
    #[serde(default)]
    relays: Option<Vec<String>>,
    #[serde(default)]
    direct: Option<Vec<String>>,
}

#[test]
fn conformance_03_relay_protocol() {
    let relay_file: RelayProtocolFile = read_vector_json("03-relay-protocol.json");
    let uc = &relay_file.uplink_challenge;
    let node = PenIdentity::from_seeds(unhex_32(&uc.sign_seed), [0x02u8; 32]).unwrap();
    let answer = challenge::answer(&node, &uc.relay_origin, &unhex(&uc.challenge)).unwrap();
    assert_eq!(to_hex(&answer), uc.answer, "challenge::answer");
    assert_eq!(answer.len(), challenge::ANSWER_LEN);
    assert_eq!(unhex(&uc.challenge).len(), challenge::CHALLENGE_LEN);
    assert!(challenge::verify(
        &answer,
        &uc.relay_origin,
        &uc.node_id,
        &unhex(&uc.challenge)
    ));
    let mut forged = answer.clone();
    forged[40] ^= 1;
    assert!(!challenge::verify(
        &forged,
        &uc.relay_origin,
        &uc.node_id,
        &unhex(&uc.challenge)
    ));
    assert!(!challenge::verify(
        &answer,
        "wss://other.example",
        &uc.node_id,
        &unhex(&uc.challenge)
    ));
    assert!(!challenge::verify(
        &answer[..95],
        &uc.relay_origin,
        &uc.node_id,
        &unhex(&uc.challenge)
    ));

    let f: RelayProtocolFile = read_vector_json("03-relay-protocol.json");
    assert_eq!(f.schema, "pen-conformance/1");
    assert_eq!(f.ack_every, ACK_EVERY);
    assert_eq!(f.max_ack, MAX_ACK);
    // The responder's own deadline and timeout close, against Go's values.
    assert_eq!(
        u128::from(f.timeouts_ms["handshakeTimeoutMs"]),
        responder::HANDSHAKE_TIMEOUT.as_millis()
    );
    let opened = std::time::Instant::now();
    let bound = responder::deadline(opened) - opened;
    assert_eq!(bound, responder::HANDSHAKE_TIMEOUT);
    assert_eq!(responder::timeout_close().code, f.close_codes["timeout"]);
    assert_eq!(f.timeouts_ms["dialRaceTimeoutMs"], 15_000);
    assert_eq!(f.timeouts_ms["pingIntervalMs"], 30_000);
    assert_eq!(f.timeouts_ms["inboundSilenceWatchdogMs"], 60_000);
    assert_eq!(f.timeouts_ms["tunnelIdleCloseMs"], 30_000);
    assert_eq!(f.close_codes["overCap"], close_code::OVER_CAP);
    assert_eq!(f.close_codes["relayAuth"], close_code::RELAY_AUTH);
    assert_eq!(f.close_codes["epoch"], close_code::EPOCH);

    let uc = &f.uplink_challenge;
    let id = PenIdentity::from_seeds(unhex_32(&uc.sign_seed), [0x02u8; 32]).unwrap();
    assert_eq!(id.node_id(), uc.node_id);
    let msg = challenge_message(&uc.relay_origin, &uc.node_id, &unhex(&uc.challenge));
    assert_eq!(to_hex(&msg), uc.challenge_message);
    let sig = id.sign_ed25519(&msg).unwrap();
    assert_eq!(to_hex(&sig), uc.signature);
    let mut ans = Vec::with_capacity(96);
    ans.extend_from_slice(id.sign_pub());
    ans.extend_from_slice(&sig);
    assert_eq!(to_hex(&ans), uc.answer);

    for o in &f.origins {
        match relay_origin(&o.url) {
            Ok(got) => {
                assert!(o.valid, "{}", o.url);
                assert_eq!(got, o.origin.as_deref().unwrap());
                if let (Some(p), Some(want_ws)) = (o.ws_path.as_deref(), o.ws_url.as_deref()) {
                    assert_eq!(websocket_url(&got, p).unwrap(), want_ws);
                }
            }
            Err(_) => assert!(!o.valid, "{}", o.url),
        }
    }

    for a in &f.acks {
        assert_eq!(parse_ack(&a.text), a.value, "ack {}", a.text);
    }

    // Cumulative ACK cadence & relay-server monotonic validation (including 5-byte mux header)
    let mut tracker = RelayAckTracker::default();
    assert_eq!(tracker.on_binary_received(65_535), None);
    assert_eq!(tracker.on_binary_received(1), Some("a:65536".to_string()));
    tracker.on_binary_sent(100);
    assert_eq!(tracker.validate_peer_ack("a:50").unwrap(), 50);
    assert!(tracker.validate_peer_ack("a:49").is_err());
    assert!(tracker.validate_peer_ack("a:101").is_err());

    // v2 tunnel SID lifecycle & duplicate/zero SID rejection
    let mut tun = TunnelMuxState::default();
    let s1 = tun.allocate_sid().unwrap();
    let s2 = tun.allocate_sid().unwrap();
    assert_eq!((s1, s2), (1, 2));
    assert!(tun.accept_open(0).is_err());
    assert!(tun.accept_open(1).is_err());
    assert!(tun.close_stream(1));
    assert_eq!(tun.live_count(), 1);
    tun.retire();
    assert!(tun.allocate_sid().is_err());

    for cs in &f.control_streams {
        assert_eq!(
            is_control_stream(&cs.stream, &cs.name),
            cs.is_control,
            "{}/{}",
            cs.stream,
            cs.name
        );
    }

    assert_eq!(
        effective_relay_close_code(f.relay_reason_remap.raw_code, &f.relay_reason_remap.reason),
        f.relay_reason_remap.effective_code
    );
    assert_eq!(
        effective_relay_close_code(close_code::NOT_ADMITTED, ""),
        close_code::NOT_ADMITTED
    );

    let compiled: Vec<&str> = f.compiled_relays.iter().map(String::as_str).collect();
    for qr in &f.pairing_qrs {
        let res = decode_pairing_qr(&unhex(&qr.payload_hex), &compiled, qr.now_seconds);
        if qr.valid {
            let parsed = res.unwrap_or_else(|e| panic!("QR {} failed: {e}", qr.name));
            assert_eq!(parsed.version, qr.version, "{}", qr.name);
            assert_eq!(
                parsed.node_id,
                qr.node_id.as_deref().unwrap(),
                "{}",
                qr.name
            );
            assert_eq!(
                parsed.relays,
                qr.relays.clone().unwrap_or_default(),
                "{}",
                qr.name
            );
            assert_eq!(
                parsed.direct,
                qr.direct.clone().unwrap_or_default(),
                "{}",
                qr.name
            );
        } else {
            let err = res.expect_err(&format!("QR {} should fail", qr.name));
            let goat2_pen_proto::wire::PairingQrError::Rejected { code, .. } = err;
            assert_eq!(code, qr.error_code.as_deref().unwrap(), "{}", qr.name);
        }
    }
}

// ---- 05-identity-login.json ----

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct IdentityLoginFile {
    schema: String,
    node: NodeIdentityVec,
    phone_from_noise_key: PhoneIdentityVec,
    login_key: LoginKeyVec,
    valid_node_ids: Vec<ValCase>,
    valid_names: Vec<ValCase>,
    valid_account_ids: Vec<ValCase>,
    proofs: Vec<ProofVec>,
    assertion_hash: String,
    assertion_checks: Vec<AssertionCheckVec>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NodeIdentityVec {
    sign_seed: String,
    noise_priv: String,
    sign_pub_hex: String,
    sign_pub_b64: String,
    noise_pub_hex: String,
    noise_pub_b64: String,
    node_id: String,
    fingerprint: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PhoneIdentityVec {
    noise_priv_hex: String,
    sign_seed_hex: String,
    sign_pub_b64: String,
    noise_pub_b64: String,
    node_id: String,
    fingerprint: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LoginKeyVec {
    seed_hex: String,
    pub_b64: String,
    kid: String,
}

#[derive(Deserialize)]
struct ValCase {
    value: String,
    valid: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProofVec {
    name: String,
    message_hex: String,
    proof_b64: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AssertionCheckVec {
    name: String,
    body_b64: String,
    sig_b64: String,
    iss: String,
    sub: String,
    account_id: Option<String>,
    provider: Option<String>,
    sign_pub: String,
    noise_pub: String,
    now_unix: i64,
    expected_ok: bool,
}

#[test]
fn conformance_05_identity_login() {
    let f: IdentityLoginFile = read_vector_json("05-identity-login.json");
    assert_eq!(f.schema, "pen-conformance/1");

    let node =
        PenIdentity::from_seeds(unhex_32(&f.node.sign_seed), unhex_32(&f.node.noise_priv)).unwrap();
    assert_eq!(to_hex(node.sign_pub()), f.node.sign_pub_hex);
    assert_eq!(node.sign_pub_b64(), f.node.sign_pub_b64);
    assert_eq!(to_hex(node.noise_pub()), f.node.noise_pub_hex);
    assert_eq!(node.noise_pub_b64(), f.node.noise_pub_b64);
    assert_eq!(node.node_id(), f.node.node_id);
    assert_eq!(node.fingerprint(), f.node.fingerprint);

    let phone = PenIdentity::from_phone_noise_key(unhex_32(&f.phone_from_noise_key.noise_priv_hex))
        .unwrap();
    assert_eq!(
        to_hex(phone.sign_seed()),
        f.phone_from_noise_key.sign_seed_hex
    );
    assert_eq!(phone.sign_pub_b64(), f.phone_from_noise_key.sign_pub_b64);
    assert_eq!(phone.noise_pub_b64(), f.phone_from_noise_key.noise_pub_b64);
    assert_eq!(phone.node_id(), f.phone_from_noise_key.node_id);
    assert_eq!(phone.fingerprint(), f.phone_from_noise_key.fingerprint);

    let lk_id = PenIdentity::from_seeds(unhex_32(&f.login_key.seed_hex), [0x01u8; 32]).unwrap();
    assert_eq!(lk_id.sign_pub_b64(), f.login_key.pub_b64);
    assert_eq!(login_kid(lk_id.sign_pub()), f.login_key.kid);

    for v in &f.valid_node_ids {
        assert_eq!(valid_node_id(&v.value), v.valid, "nodeId {}", v.value);
    }
    for v in &f.valid_names {
        assert_eq!(valid_node_name(&v.value), v.valid, "name {}", v.value);
    }
    for v in &f.valid_account_ids {
        assert_eq!(valid_account_id(&v.value), v.valid, "accountId {}", v.value);
    }

    // Reconstruct every login proof message and verify Ed25519 signature identically to Go.
    let first_assertion = Assertion::parse_b64(
        &f.assertion_checks[0].body_b64,
        &f.assertion_checks[0].sig_b64,
    )
    .unwrap();
    assert_eq!(first_assertion.hash(), f.assertion_hash);

    let device_code_raw: Vec<u8> = (0..32u8).map(|i| 0xa0 + i).collect();
    let device_code_b64 = encode_b64url(&device_code_raw);
    const TS_MS: u64 = 1794300000123;
    const ACCT_ID: &str = "acct_01JSTAGE4TEST";
    const MESH_ID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaa";

    for p in &f.proofs {
        let msg = match p.name.as_str() {
            "start" => start_message(node.sign_pub(), node.noise_pub(), "box-1"),
            "poll" => poll_message(&device_code_b64),
            "forget" => forget_message(&node.node_id(), TS_MS),
            "register" => register_message(&first_assertion.body, MESH_ID),
            "entitlement_refresh" => entitlement_refresh_message(ACCT_ID, TS_MS),
            "delete_account" => delete_account_message(ACCT_ID, TS_MS),
            "early_access_redeem" => {
                redeem_early_access_message(ACCT_ID, " goat-ab12-cd34 ", TS_MS)
            }
            "mesh_vouch" => {
                vouch_message(ACCT_ID, MESH_ID, node.sign_pub(), node.noise_pub(), TS_MS)
            }
            "link_identity" => {
                link_identity_message(&first_assertion.body, "google", "id-token-sample")
            }
            "apple_signin" => apple_signin_message(
                node.sign_pub(),
                node.noise_pub(),
                "iphone-1",
                "apple-jwt-sample",
                "nonce-123",
            ),
            other => panic!("unexpected proof {other}"),
        };
        assert_eq!(to_hex(&msg), p.message_hex, "proof {} msg", p.name);
        let sig = node.sign_ed25519(&msg).unwrap();
        assert_eq!(encode_b64url(&sig), p.proof_b64, "proof {} sig", p.name);
        verify_ed25519(node.sign_pub(), &msg, &sig).unwrap();
    }

    let login_key = LoginKey {
        kid: f.login_key.kid.clone(),
        pub_b64: f.login_key.pub_b64.clone(),
    };
    for ac in &f.assertion_checks {
        let res = Assertion::parse_b64(&ac.body_b64, &ac.sig_b64).and_then(|a| {
            let binding = LoginBinding {
                login_url: ac.iss.clone(),
                key: login_key.clone(),
                sub: ac.sub.clone(),
                account_id: ac.account_id.clone(),
                provider: ac.provider.clone(),
            };
            a.check(&binding, ac.now_unix)?;
            let sp = decode_key_32(&ac.sign_pub)?;
            let np = decode_key_32(&ac.noise_pub)?;
            assert!(a.for_keys(&sp, &np));
            Ok(())
        });
        assert_eq!(
            res.is_ok(),
            ac.expected_ok,
            "assertion check {}: {:?}",
            ac.name,
            res
        );
    }
}

fn responder_kind_account() -> u8 {
    goat2_pen_proto::noise::KIND_ACCOUNT
}

/// The recorded PSK mutation of the P1-A gate: flipping one byte of the join PSK the responder uses makes the
/// \`ikpsk2Join\` vector check fail (message 2 differs), and the initiator rejects the mutated message 2 as Go's does
/// with a wrong but well-formed PSK (\`session.go:399-409\`, close 4400 on the initiator side).
#[test]
fn psk_mutation_is_caught_by_the_join_vector() {
    let f: NoiseConformanceFile = read_vector_json("01-noise-handshake.json");
    let resp = PenIdentity::from_seeds(
        unhex_32(&f.responder.sign_seed),
        unhex_32(&f.responder.noise_priv),
    )
    .unwrap();
    let init = PenIdentity::from_seeds(
        unhex_32(&f.initiator.sign_seed),
        unhex_32(&f.initiator.noise_priv),
    )
    .unwrap();
    let mut mutated = f.ikpsk2_join.clone();
    let mut psk = unhex(mutated.psk.as_deref().unwrap());
    psk[0] ^= 0x01;
    mutated.psk = Some(to_hex(&psk));
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        verify_transcript(
            "ikpsk2Join (PSK byte 0 flipped)",
            &resp,
            &init,
            &mutated,
            &SessionPayload::join(&f.invite_id, "joiner"),
            PqMode::Off,
            PqMode::Prefer,
            false,
        )
    }));
    let message = caught
        .err()
        .and_then(|p| p.downcast_ref::<String>().cloned())
        .expect("the mutated PSK must fail the vector check");
    // The first check that sees the flipped byte is the responder's split key; message 2 would differ next.
    assert!(
        message.starts_with("assertion `left == right` failed: ikpsk2Join (PSK byte 0 flipped): responder split i2r key"),
        "{message}"
    );

    // The initiator (with the right PSK) rejects the message 2 a responder wrote with the flipped PSK.
    let tr = &f.ikpsk2_join;
    let (init_hs, msg1) = InitiatorHandshake::start_with_ephemeral(
        ChannelTag::Release,
        KIND_JOIN,
        &resp.node_id(),
        *resp.noise_pub(),
        &init,
        Some(unhex_32(tr.psk.as_deref().unwrap())),
        &SessionPayload::join(&f.invite_id, "joiner"),
        PqMode::Off,
        false,
        unhex_32(&tr.initiator_ephemeral_priv),
    )
    .unwrap();
    let policy = ResponderPolicy {
        channel: ChannelTag::Release,
        node_id: resp.node_id(),
        pq: PqMode::Prefer,
    };
    let answer = read_message1(&policy, &resp, &msg1)
        .unwrap()
        .answer_with(
            &resp,
            Admit::accept_with_psk(&psk),
            unhex_32(&tr.responder_ephemeral_priv),
            None,
        )
        .unwrap_or_else(|c| panic!("closed: {c:?}"));
    let err = init_hs
        .read_message2(&answer.message2)
        .err()
        .expect("bad message 2");
    assert_eq!(err, NoiseError::BadMessage2);
    assert_eq!(err.close_code(), close_code::CRYPTO);
}

/// A hybrid session's classical record 0 is checked when it arrives (\`session.go:567-579\`): a bad tag or a plaintext
/// other than 1088 bytes closes 4400 at once, without waiting for the hybrid confirmation.
#[test]
fn hybrid_record_zero_is_checked_on_arrival() {
    let f: NoiseConformanceFile = read_vector_json("01-noise-handshake.json");
    let resp = PenIdentity::from_seeds(
        unhex_32(&f.responder.sign_seed),
        unhex_32(&f.responder.noise_priv),
    )
    .unwrap();
    let tr = &f.ik_hybrid_mlkem768;
    let policy = ResponderPolicy {
        channel: ChannelTag::Release,
        node_id: resp.node_id(),
        pq: PqMode::Prefer,
    };
    let start = || {
        read_message1(&policy, &resp, &unhex(&tr.message1))
            .unwrap()
            .answer_with(
                &resp,
                Admit::Accept { psk: None },
                unhex_32(&tr.responder_ephemeral_priv),
                tr.mlkem_seed.as_deref().map(unhex_64),
            )
            .unwrap_or_else(|c| panic!("closed: {c:?}"))
            .confirming
    };
    // Tampered tag.
    let mut kem = unhex(tr.kem_record.as_deref().unwrap());
    let last = kem.len() - 1;
    kem[last] ^= 0x80;
    match start().on_record(&kem) {
        Confirm::Close(c) => assert_eq!(c.code, close_code::CRYPTO),
        _ => panic!("a tampered record 0 must close at once"),
    }
    // Valid tag, wrong length: 1087 bytes under the classical i2r key.
    let mut cs = CipherState::new(
        unhex_32(&tr.split_key_initiator_to_responder),
        0,
        tr.rekey_interval,
    );
    let short = cs.encrypt_record(&[7u8; 1087]).unwrap();
    match start().on_record(&short) {
        Confirm::Close(c) => assert_eq!(c.code, close_code::CRYPTO),
        _ => panic!("a short ciphertext must close at once"),
    }
    // An empty classical record 0 (a classical confirmation where the ciphertext belongs).
    let mut cs = CipherState::new(
        unhex_32(&tr.split_key_initiator_to_responder),
        0,
        tr.rekey_interval,
    );
    let empty = cs.encrypt_record(&[]).unwrap();
    match start().on_record(&empty) {
        Confirm::Close(c) => assert_eq!(c.code, close_code::CRYPTO),
        _ => panic!("an empty record 0 must close at once"),
    }
    // A valid record 0, then a non-empty hybrid record.
    let c = match start().on_record(&unhex(tr.kem_record.as_deref().unwrap())) {
        Confirm::More(c) => *c,
        _ => panic!("a valid record 0 waits for the confirmation"),
    };
    let mut hybrid = CipherState::new(
        unhex_32(tr.hybrid_key_initiator_to_responder.as_deref().unwrap()),
        0,
        tr.rekey_interval,
    );
    let not_empty = hybrid.encrypt_record(b"x").unwrap();
    match c.on_record(&not_empty) {
        Confirm::Close(c) => assert_eq!(c.code, close_code::CRYPTO),
        _ => panic!("a non-empty confirmation closes"),
    }
}
