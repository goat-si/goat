//! Go/Rust cross compatibility of sleep ingress v2 and the offline outbox v3, both directions.
//!
//! - Go -> Rust: `tests/fixtures/svc_l2cd/go_vectors.json` was written by the Go phone client's fixture test
//!   (deleted with it in mobile Pen L3-B; the file stays as committed); these tests open, verify and re-encode it.
//! - Rust -> Go: `rust_vectors.json` is what [rust_vectors] builds from the core with a seeded
//!   entropy source. The test rebuilds it and requires the committed file to match byte for byte
//!   (`GOAT_SVC_L2CD_WRITE=1` rewrites it); the Go fixture test verifies the same file.

mod svc_l2cd_common;

use std::sync::Arc;

use goat2_mobile_transport::pen::identity::node_id;
use goat2_mobile_transport::svc::outbox::{
    KIND_MESSAGE, KIND_UPLINK_KEY_GRANT, OfflineOutbox, OutboxError,
};
use goat2_mobile_transport::svc::sleep::{
    RelayBinding, RelayEnvelope, SleepError, SleepIngressQueue, ack_message, post_message,
    pull_message, seal_sleep_envelope_signed_with_entropy, seal_sleep_envelope_with_entropy,
};
use serde_json::{Value, json};
use svc_l2cd_common::*;

fn messages() -> Value {
    json!({
        "post": hex(&post_message("device-1", "acct_1", "q2V5", 1_800_000_000_123)),
        "pull": hex(&pull_message("device-1", "acct_1", "cursor-1", 64, 1_800_000_000_123)),
        "ack": hex(&ack_message("device-1", "acct_1", "id-1,id-2", 1_800_000_000_123)),
    })
}

#[test]
fn rust_opens_go_sleep_envelopes_with_a_hash_checked_pin() {
    let v = read_vectors("go_vectors.json");
    let q = SleepIngressQueue::from_private_key(&unhex(s(&v, "/sleep/recipientScalar")), 0, 0)
        .expect("queue");
    assert_eq!(
        hex(&q.public_key().expect("public key")),
        s(&v, "/sleep/recipientPub")
    );
    let v1 = unhex(s(&v, "/sleep/envelopeV1"));
    let v2 = unhex(s(&v, "/sleep/envelopeV2"));
    let opened = q.open_sealed(&v1).expect("v1 before any pin");
    assert_eq!(
        opened.payload.as_slice(),
        s(&v, "/sleep/plaintextV1").as_bytes()
    );
    assert!(opened.sender.is_none());

    let sender_pub = unhex(s(&v, "/sleep/senderPub"));
    let sender_node = s(&v, "/sleep/senderNodeId");
    // a nodeId that belongs to another key, and a malformed one, never pin
    let other = node_id(&[7u8; 32]);
    assert_eq!(
        q.pin_sender(&other, &sender_pub),
        Err(SleepError::PinMismatch)
    );
    assert_eq!(
        q.pin_sender("not-a-node-id", &sender_pub),
        Err(SleepError::PinMismatch)
    );
    assert!(
        q.open_sealed(&v1).is_ok(),
        "a refused pin adds no trust and turns nothing on"
    );
    q.pin_sender(sender_node, &sender_pub)
        .expect("the matching nodeId pins");

    assert!(
        matches!(q.open_sealed(&v1), Err(SleepError::Untrusted(_))),
        "v1 is refused once a sender is pinned"
    );
    let opened = q.open_sealed(&v2).expect("v2 from the pinned sender");
    assert_eq!(
        opened.payload.as_slice(),
        s(&v, "/sleep/plaintextV2").as_bytes()
    );
    let sender = opened.sender.expect("verified sender");
    assert_eq!(sender.node_id, sender_node);
    assert_eq!(sender.sign_pub.as_slice(), sender_pub.as_slice());

    assert_eq!(
        v.pointer("/sleep/messages"),
        Some(&messages()),
        "canonical relay messages differ from Go's"
    );
}

#[test]
fn rust_restores_and_reencodes_go_sleep_state_byte_for_byte() {
    let v = read_vectors("go_vectors.json");
    let now = n(&v, "/sleep/nowMs");
    for key in ["/sleep/state", "/sleep/emptyState"] {
        let go = s(&v, key);
        let q = SleepIngressQueue::from_state(go.as_bytes(), 0, 0, now).expect("restore go state");
        assert_eq!(
            hex(&q.public_key().expect("key")),
            s(&v, "/sleep/recipientPub")
        );
        let ours = q.export_state(now).expect("export");
        assert_eq!(std::str::from_utf8(&ours).expect("utf8"), go, "{key}");
    }
    // the digests Go recorded are replays for the restored queue
    let q = SleepIngressQueue::from_state(s(&v, "/sleep/state").as_bytes(), 0, 0, now)
        .expect("restore");
    q.pin_sender(
        s(&v, "/sleep/senderNodeId"),
        &unhex(s(&v, "/sleep/senderPub")),
    )
    .expect("pin");
    let binding = RelayBinding {
        base: "https://relay.test".into(),
        account: "acct".into(),
        device: "dev".into(),
        identity: "id".into(),
    };
    let wire = RelayEnvelope {
        id: "env-1".into(),
        envelope: b64url(&unhex(s(&v, "/sleep/envelopeV2"))),
        received_at_ms: 0,
    };
    let batch = q.accept_relay_batch(&binding, &[wire], now).expect("batch");
    assert_eq!((batch.items.len(), batch.rejected), (0, 1));
    assert_eq!(
        batch.last_error.as_deref(),
        Some(SleepError::Replay.to_string().as_str())
    );
}

fn b64url(b: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b)
}

#[test]
fn rust_opens_go_outbox_downlinks_and_rotates_like_go() {
    let v = read_vectors("go_vectors.json");
    let t0 = n(&v, "/outbox/t0");
    let mut box_ = OfflineOutbox::new(
        s(&v, "/outbox/deviceId"),
        s(&v, "/outbox/hostNodeId"),
        &unhex(s(&v, "/outbox/phoneScalar")),
        identity(7),
        &unhex(s(&v, "/outbox/hostPub")),
        0,
        0,
    )
    .expect("outbox");
    // the host crate's own fixtures (offline_trust::envelope::seal_downlink)
    let msg = box_
        .open_downlink(&unhex(s(&v, "/outbox/hostCrateMessage")), t0 + 1)
        .expect("host crate message");
    assert_eq!(
        (msg.kind, msg.request_id.as_str(), msg.seq),
        (KIND_MESSAGE, "msg-interop", 1)
    );
    assert_eq!(
        msg.payload.as_deref().map(Vec::as_slice),
        Some(&b"hello from host"[..])
    );
    box_.open_downlink(&unhex(s(&v, "/outbox/hostCrateGrant")), t0 + 1)
        .expect("host crate grant");
    assert_eq!(box_.uplink_epoch(), 1);

    let go_msg = unhex(s(&v, "/outbox/downlinkMessage"));
    let d = box_.open_downlink(&go_msg, t0 + 2).expect("go downlink");
    assert_eq!(d.request_id, s(&v, "/outbox/downlinkRequestId"));
    assert_eq!(d.seq, n(&v, "/outbox/downlinkSeq"));
    assert_eq!(
        d.payload.as_deref().map(Vec::as_slice),
        Some(s(&v, "/outbox/downlinkPayload").as_bytes())
    );
    box_.commit_downlink(d.seq).expect("commit");
    assert_eq!(
        box_.open_downlink(&go_msg, t0 + 2).expect_err("replay"),
        OutboxError::Replay
    );

    let g = box_
        .open_downlink(&unhex(s(&v, "/outbox/downlinkGrant")), t0 + 3)
        .expect("go grant");
    assert_eq!(
        (g.kind, box_.uplink_epoch() as i64),
        (KIND_UPLINK_KEY_GRANT, n(&v, "/outbox/grantEpoch"))
    );
}

#[test]
fn rust_verifies_go_approval_as_the_host_would() {
    let v = read_vectors("go_vectors.json");
    let phone = identity(7);
    let (request, seq, device, host, pt) = open_uplink(
        phone.sign_pub(),
        &unhex(s(&v, "/outbox/uplinkKey")),
        &unhex(s(&v, "/outbox/approval")),
    )
    .expect("open go approval");
    assert_eq!(request, s(&v, "/outbox/approvalRequestId"));
    assert_eq!(seq as i64, n(&v, "/outbox/approvalSeq"));
    assert_eq!(
        (device.as_str(), host.as_str()),
        (s(&v, "/outbox/deviceId"), s(&v, "/outbox/hostNodeId"))
    );
    assert_eq!(pt, s(&v, "/outbox/approvalPayload").as_bytes());
}

#[test]
fn rust_restores_go_sealed_state_and_reencodes_it_byte_for_byte() {
    let v = read_vectors("go_vectors.json");
    let sealed = unhex(s(&v, "/outbox/sealedState"));
    let dek = unhex(s(&v, "/outbox/dek"));
    let go_plain = s(&v, "/outbox/statePlain");
    assert_eq!(open_state(&sealed, &dek), go_plain.as_bytes());
    let mut restored =
        OfflineOutbox::restore(&sealed, &dek, identity(7)).expect("restore go state");
    let ours = restored
        .export_sealed_state_with_entropy(&dek, &mut SeededEntropy::new("reseal"))
        .expect("export");
    assert_eq!(
        std::str::from_utf8(&open_state(&ours, &dek)).expect("utf8"),
        go_plain
    );
    assert_eq!(restored.uplink_epoch(), 2);
    assert_eq!(restored.pending_count(), 2);
    assert_eq!(
        OfflineOutbox::restore(&sealed, &[1u8; 32], identity(7)).expect_err("wrong dek"),
        OutboxError::SealedKeyLost
    );
    assert_eq!(
        restored.revoke(
            s(&v, "/outbox/tombstoneReason"),
            n(&v, "/outbox/tombstoneAtMs")
        ),
        s(&v, "/outbox/tombstone")
    );
}

/// The Rust vectors, built from the core with seeded entropy (deterministic).
fn rust_vectors() -> Value {
    let go = read_vectors("go_vectors.json");
    let mut ent = SeededEntropy::new("svc-l2cd-rust-vectors");

    // sleep ingress v2
    let scalar = [0x0a_u8; 32];
    let q = SleepIngressQueue::from_private_key(&scalar, 0, 0).expect("queue");
    let recipient = q.public_key().expect("key");
    let sender = identity(0x33);
    let (pt1, pt2) = ("sleep v1 from rust", "sleep v2 from rust <&>");
    let v1 = seal_sleep_envelope_with_entropy(&recipient, pt1.as_bytes(), &mut ent).expect("v1");
    let v2 = seal_sleep_envelope_signed_with_entropy(&recipient, &sender, pt2.as_bytes(), &mut ent)
        .expect("v2");
    let empty_state = q.export_state(0).expect("empty export");
    // consume three envelopes through the relay path; a far-future time so Go's wall-clock restore keeps them
    let now = 4_000_000_000_000_i64;
    q.pin_sender(&sender.node_id(), sender.sign_pub())
        .expect("pin");
    let extra: Vec<Vec<u8>> = (0..2)
        .map(|i| {
            seal_sleep_envelope_signed_with_entropy(
                &recipient,
                &sender,
                format!("consumed {i}").as_bytes(),
                &mut ent,
            )
            .expect("seal")
        })
        .collect();
    let wire: Vec<RelayEnvelope> = [&v2, &extra[0], &extra[1]]
        .iter()
        .enumerate()
        .map(|(i, e)| RelayEnvelope {
            id: format!("env-{i}"),
            envelope: b64url(e),
            received_at_ms: 0,
        })
        .collect();
    let binding = RelayBinding {
        base: "https://relay.test".into(),
        account: "acct".into(),
        device: "dev".into(),
        identity: sender.sign_pub_b64(),
    };
    let batch = q.accept_relay_batch(&binding, &wire, now).expect("batch");
    let digests: Vec<String> = batch.items.iter().map(|i| i.digest.clone()).collect();
    assert_eq!(digests.len(), 3);
    q.begin_ack(&binding, &digests.join(","), now)
        .expect("ack")
        .expect("ticket")
        .finish(true, now)
        .expect("finish");
    let state = q.export_state(now).expect("export");

    // offline outbox v3
    let host = identity(9);
    let mut box_ = OfflineOutbox::new(
        "phone-a",
        "host-1",
        &unhex(PHONE_SCALAR),
        identity(7),
        host.sign_pub(),
        0,
        0,
    )
    .expect("outbox");
    let recipient_pub = box_.recipient_public_key().expect("recipient");
    box_.open_downlink(&unhex(s(&go, "/outbox/hostCrateGrant")), T0 + 1)
        .expect("grant epoch 1");
    let msg = seal_downlink(
        &host,
        &recipient_pub,
        &Hdr {
            kind: 1,
            seq: 5,
            issued: T0,
            expires: T0 + HOUR,
            epoch: 0,
            device: "phone-a",
            host: "host-1",
            request: ESCAPED_ID,
        },
        b"hello from rust",
        &mut ent,
    );
    box_.open_downlink(&msg, T0 + 2).expect("own downlink");
    box_.commit_downlink(5).expect("commit");
    let approval_payload = r#"{"decision":"deny"}"#;
    let approval_seq = box_
        .enqueue_approval_with_entropy(
            "approve-r1",
            approval_payload.as_bytes(),
            HOUR,
            T0 + 10,
            &mut ent,
        )
        .expect("approval");
    let lease = box_
        .lease_with_entropy(1, HOUR, T0 + 11, &mut ent)
        .expect("lease");
    let approval = lease.entries[0].envelope.clone();
    box_.enqueue_approval_with_entropy(ESCAPED_ID, b"old epoch", HOUR, T0 + 12, &mut ent)
        .expect("approval 2");
    let grant_key = [0x44_u8; 32];
    let grant = seal_downlink(
        &host,
        &recipient_pub,
        &Hdr {
            kind: 2,
            seq: 6,
            issued: T0,
            expires: T0 + HOUR,
            epoch: 3,
            device: "phone-a",
            host: "host-1",
            request: "uplink-key-3",
        },
        &[&3u32.to_be_bytes()[..], &grant_key].concat(),
        &mut ent,
    );
    box_.open_downlink(&grant, T0 + 13).expect("rotation");
    assert_eq!(
        box_.pending_count(),
        0,
        "rotation drops old-epoch approvals"
    );
    box_.enqueue_approval_with_entropy("approve-r2", b"epoch three", HOUR, T0 + 14, &mut ent)
        .expect("approval 3");
    box_.enqueue_approval_with_entropy(
        "approve-r3",
        b"epoch three, leased",
        HOUR,
        T0 + 15,
        &mut ent,
    )
    .expect("approval 4");
    box_.lease_with_entropy(1, HOUR, T0 + 16, &mut ent)
        .expect("lease 2");
    let dek = [0x6b_u8; 32];
    let sealed = box_
        .export_sealed_state_with_entropy(&dek, &mut ent)
        .expect("export");
    let plain = String::from_utf8(open_state(&sealed, &dek)).expect("utf8");
    let (reason, at) = ("close 4401 <host refused>", T0 + 20);
    let tombstone = box_.revoke(reason, at);

    json!({
        "sleep": {
            "recipientScalar": hex(&scalar),
            "recipientPub": hex(&recipient),
            "senderSeed": hex(sender.sign_seed()),
            "senderPub": hex(sender.sign_pub()),
            "senderNodeId": sender.node_id(),
            "plaintextV1": pt1,
            "envelopeV1": hex(&v1),
            "plaintextV2": pt2,
            "envelopeV2": hex(&v2),
            "nowMs": now,
            "state": std::str::from_utf8(&state).expect("utf8"),
            "stateConsumed": digests,
            "emptyState": std::str::from_utf8(&empty_state).expect("utf8"),
            "messages": messages(),
        },
        "outbox": {
            "phoneScalar": PHONE_SCALAR,
            "phoneSeed": hex(&[7u8; 32]),
            "hostSeed": hex(&[9u8; 32]),
            "hostPub": hex(host.sign_pub()),
            "deviceId": "phone-a",
            "hostNodeId": "host-1",
            "t0": T0,
            "hostCrateGrant": s(&go, "/outbox/hostCrateGrant"),
            "downlinkMessage": hex(&msg),
            "downlinkRequestId": ESCAPED_ID,
            "downlinkSeq": 5,
            "downlinkPayload": "hello from rust",
            "downlinkGrant": hex(&grant),
            "grantEpoch": 3,
            "grantKey": hex(&grant_key),
            "approval": hex(&approval),
            "approvalRequestId": "approve-r1",
            "approvalPayload": approval_payload,
            "approvalSeq": approval_seq,
            "uplinkKey": hex(&[0x42u8; 32]),
            "dek": hex(&dek),
            "sealedState": hex(&sealed),
            "statePlain": plain,
            "tombstoneReason": reason,
            "tombstoneAtMs": at,
            "tombstone": tombstone,
        },
    })
}

#[test]
fn committed_rust_vectors_are_what_the_core_emits() {
    let built = serde_json::to_string_pretty(&rust_vectors()).expect("json") + "\n";
    let path = fixture_dir().join("rust_vectors.json");
    if std::env::var("GOAT_SVC_L2CD_WRITE").as_deref() == Ok("1") {
        std::fs::write(&path, &built).expect("write rust vectors");
    }
    let committed = std::fs::read_to_string(&path)
        .expect("rust_vectors.json (GOAT_SVC_L2CD_WRITE=1 writes it)");
    assert!(
        committed == built,
        "rust_vectors.json is stale: rerun with GOAT_SVC_L2CD_WRITE=1 and rerun the Go fixture test"
    );
}

#[test]
fn rust_vectors_open_in_rust_too() {
    let v = read_vectors("rust_vectors.json");
    let mut box_ = OfflineOutbox::new(
        "phone-a",
        "host-1",
        &unhex(PHONE_SCALAR),
        identity(7),
        &unhex(s(&v, "/outbox/hostPub")),
        0,
        0,
    )
    .expect("outbox");
    let d = box_
        .open_downlink(&unhex(s(&v, "/outbox/downlinkMessage")), T0 + 1)
        .expect("downlink");
    assert_eq!(d.request_id, ESCAPED_ID);
    let restored = OfflineOutbox::restore(
        &unhex(s(&v, "/outbox/sealedState")),
        &unhex(s(&v, "/outbox/dek")),
        Arc::clone(&identity(7)),
    )
    .expect("restore");
    assert_eq!(restored.uplink_epoch(), 3);
    assert_eq!(
        open_uplink(
            identity(7).sign_pub(),
            &[0x42; 32],
            &unhex(s(&v, "/outbox/approval"))
        )
        .expect("approval")
        .4,
        br#"{"decision":"deny"}"#
    );
}
