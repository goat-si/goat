//! Offline outbox v3 core: downlink refusal paths, grant rotation, commit and replay (also across
//! the sealed snapshot), lease expiry, first reply wins, revoke and snapshot restore rules.

mod svc_l2cd_common;

use std::sync::Arc;

use aes_gcm::Aes256Gcm;
use aes_gcm::aead::{Aead, KeyInit, Payload};
use goat2_mobile_transport::pen::identity::PenIdentity;
use goat2_mobile_transport::svc::outbox::{MAX_PAYLOAD, MAX_TTL_MS, OfflineOutbox, OutboxError};
use svc_l2cd_common::*;

const DEK: [u8; 32] = [0x33; 32];

fn host() -> Arc<PenIdentity> {
    identity(9)
}

fn outbox(device: &str, depth: i64) -> OfflineOutbox {
    OfflineOutbox::new(
        device,
        "host-1",
        &unhex(PHONE_SCALAR),
        identity(7),
        host().sign_pub(),
        depth,
        0,
    )
    .expect("outbox")
}

fn recipient(o: &OfflineOutbox) -> Vec<u8> {
    o.recipient_public_key().expect("recipient").to_vec()
}

fn downlink(
    o: &OfflineOutbox,
    kind: u8,
    seq: u64,
    epoch: u32,
    device: &str,
    request: &str,
    pt: &[u8],
) -> Vec<u8> {
    let h = Hdr {
        kind,
        seq,
        issued: T0,
        expires: T0 + HOUR,
        epoch,
        device,
        host: "host-1",
        request,
    };
    seal_downlink(
        &host(),
        &recipient(o),
        &h,
        pt,
        &mut SeededEntropy::new(&format!("{kind}-{seq}-{request}")),
    )
}

fn grant(o: &OfflineOutbox, seq: u64, epoch: u32, key: u8) -> Vec<u8> {
    downlink(
        o,
        2,
        seq,
        epoch,
        "phone-a",
        "grant",
        &[&epoch.to_be_bytes()[..], &[key; 32]].concat(),
    )
}

fn granted() -> OfflineOutbox {
    let mut o = outbox("phone-a", 0);
    let g = grant(&o, 100, 1, 0x42);
    o.open_downlink(&g, T0).expect("grant");
    o
}

fn reopen(o: &OfflineOutbox) -> OfflineOutbox {
    let sealed = o
        .export_sealed_state_with_entropy(&DEK, &mut SeededEntropy::new("export"))
        .expect("export");
    OfflineOutbox::restore(&sealed, &DEK, identity(7)).expect("restore")
}

#[test]
fn downlink_refuses_tampering_truncation_and_misaddressing() {
    let mut o = outbox("phone-a", 0);
    let msg = downlink(&o, 1, 1, 0, "phone-a", "m", b"payload");
    let rpub = recipient(&o);
    // an edited tag under a valid host signature reaches the AEAD
    let mut edited = msg.clone();
    let tag_byte = edited.len() - 65;
    edited[tag_byte] ^= 1;
    assert_eq!(
        o.open_downlink(&edited, T0).expect_err("unsigned edit"),
        OutboxError::Untrusted
    );
    assert_eq!(
        o.open_downlink(&resign_downlink(&host(), &rpub, &edited), T0)
            .expect_err("tag"),
        OutboxError::Tampered
    );
    // truncation: below the fixed layout, and a header cut short
    assert!(matches!(
        o.open_downlink(&msg[..msg.len() - 64 - 16 - 12 - 7], T0),
        Err(OutboxError::Invalid(_))
    ));
    assert!(matches!(
        o.open_downlink(&msg[..20], T0),
        Err(OutboxError::Invalid(_))
    ));
    // another signer, another device, expiry
    let rogue = seal_downlink(
        &identity(8),
        &rpub,
        &Hdr {
            kind: 1,
            seq: 1,
            issued: T0,
            expires: T0 + HOUR,
            epoch: 0,
            device: "phone-a",
            host: "host-1",
            request: "m",
        },
        b"x",
        &mut SeededEntropy::new("rogue"),
    );
    assert_eq!(
        o.open_downlink(&rogue, T0).expect_err("rogue"),
        OutboxError::Untrusted
    );
    let other = downlink(&o, 1, 2, 0, "phone-b", "m", b"x");
    assert_eq!(
        o.open_downlink(&other, T0).expect_err("misaddressed"),
        OutboxError::Misaddressed
    );
    assert_eq!(
        o.open_downlink(&msg, T0 + HOUR).expect_err("expired"),
        OutboxError::Expired
    );
    assert_eq!(
        o.open_downlink(&msg, -1).expect_err("negative time"),
        OutboxError::Expired
    );
    // a ciphertext over the payload cap is refused before any work
    let huge = downlink(&o, 1, 3, 0, "phone-a", "m", &vec![0u8; MAX_PAYLOAD + 1]);
    assert_eq!(
        o.open_downlink(&huge, T0).expect_err("huge"),
        OutboxError::PayloadTooLarge
    );
    assert_eq!(
        o.open_downlink(&msg, T0)
            .expect("intact")
            .payload
            .as_deref()
            .map(Vec::as_slice),
        Some(&b"payload"[..])
    );
}

#[test]
fn a_message_counts_as_applied_only_after_commit_also_across_restore() {
    let mut o = outbox("phone-a", 0);
    let msg = downlink(&o, 1, 7, 0, "phone-a", "m", b"apply me");
    assert!(o.open_downlink(&msg, T0).is_ok());
    assert!(
        o.open_downlink(&msg, T0).is_ok(),
        "redelivery before commit opens again"
    );
    let mut o = reopen(&o);
    assert!(
        o.open_downlink(&msg, T0).is_ok(),
        "still not applied after a restart"
    );
    o.commit_downlink(7).expect("commit");
    o.commit_downlink(7).expect("commit is idempotent");
    assert_eq!(
        o.open_downlink(&msg, T0).expect_err("replay"),
        OutboxError::Replay
    );
    let mut o = reopen(&o);
    assert_eq!(
        o.open_downlink(&msg, T0).expect_err("replay after restore"),
        OutboxError::Replay
    );
    assert!(matches!(o.commit_downlink(0), Err(OutboxError::Invalid(_))));
}

#[test]
fn evicting_the_oldest_applied_sequence_advances_the_floor() {
    let mut o = outbox("phone-a", 0);
    for seq in 1..=4097 {
        o.commit_downlink(seq).expect("commit");
    }
    let low = downlink(&o, 1, 1, 0, "phone-a", "m", b"old");
    let mut o = reopen(&o);
    assert_eq!(
        o.open_downlink(&low, T0).expect_err("below the floor"),
        OutboxError::Replay
    );
    let fresh = downlink(&o, 1, 5000, 0, "phone-a", "m", b"new");
    assert!(o.open_downlink(&fresh, T0).is_ok());
}

#[test]
fn a_grant_rotates_the_key_and_drops_old_approvals_but_not_their_answers() {
    let mut o = outbox("phone-a", 0);
    assert_eq!(
        o.enqueue_approval("r", b"x", HOUR, T0).expect_err("no key"),
        OutboxError::NoUplinkKey
    );
    let g1 = grant(&o, 1, 1, 0x42);
    o.open_downlink(&g1, T0).expect("grant 1");
    assert_eq!(
        o.open_downlink(&g1, T0).expect_err("grant replay"),
        OutboxError::Replay
    );
    o.enqueue_approval("answered-under-1", b"yes", HOUR, T0)
        .expect("approval");
    let same = grant(&o, 2, 1, 0x43);
    assert_eq!(
        o.open_downlink(&same, T0).expect_err("equal epoch"),
        OutboxError::StaleKey
    );
    let lying = downlink(
        &o,
        2,
        3,
        2,
        "phone-a",
        "grant",
        &[&5u32.to_be_bytes()[..], &[1u8; 32]].concat(),
    );
    assert_eq!(
        o.open_downlink(&lying, T0).expect_err("epoch mismatch"),
        OutboxError::Invalid("bad key grant")
    );
    let short = downlink(
        &o,
        2,
        4,
        2,
        "phone-a",
        "grant",
        &[&2u32.to_be_bytes()[..], &[1u8; 31]].concat(),
    );
    assert_eq!(
        o.open_downlink(&short, T0).expect_err("short grant"),
        OutboxError::Invalid("bad key grant")
    );
    let g2 = grant(&o, 5, 2, 0x44);
    let mut o = reopen(&o);
    assert!(
        o.open_downlink(&g2, T0).expect("grant 2").payload.is_none(),
        "the outbox keeps the key"
    );
    assert_eq!(
        (o.uplink_epoch(), o.pending_count()),
        (2, 0),
        "old-epoch approvals dropped"
    );
    let mut o = reopen(&o);
    assert_eq!(
        o.enqueue_approval("answered-under-1", b"again", HOUR, T0 + 1)
            .expect_err("first reply wins"),
        OutboxError::AlreadyAnswered
    );
    let seq = o
        .enqueue_approval("new", b"under 2", HOUR, T0 + 1)
        .expect("approval");
    let lease = o.lease(8, HOUR, T0 + 1).expect("lease");
    let (request, got_seq, _, _, pt) = open_uplink(
        identity(7).sign_pub(),
        &[0x44; 32],
        &lease.entries[0].envelope,
    )
    .expect("sealed under the new key");
    assert_eq!(
        (request.as_str(), got_seq as i64, pt.as_slice()),
        ("new", seq, &b"under 2"[..])
    );
    // answers are forgotten after 7 days
    let mut o = reopen(&o);
    o.purge(T0 + MAX_TTL_MS);
    assert!(
        o.enqueue_approval("answered-under-1", b"later", HOUR, T0 + MAX_TTL_MS)
            .is_ok()
    );
}

#[test]
fn an_ack_needs_a_live_lease() {
    let mut o = granted();
    let a = o.enqueue_approval("a", b"1", HOUR, T0).expect("a");
    let b = o.enqueue_approval("b", b"2", HOUR, T0).expect("b");
    let lease = o.lease(8, 1000, T0).expect("lease");
    assert_eq!(lease.entries.len(), 2);
    assert_eq!(
        o.lease(8, 1000, T0 + 1)
            .expect("second lease")
            .entries
            .len(),
        0,
        "live leases are skipped"
    );
    assert_eq!(
        o.ack(&lease.token, &a.to_string(), T0 + 1000)
            .expect_err("expired"),
        OutboxError::UnknownLease
    );
    assert_eq!(
        o.ack("other-token", &b.to_string(), T0 + 999)
            .expect_err("other token"),
        OutboxError::UnknownLease
    );
    assert_eq!(
        o.ack(&lease.token, &format!(" {b} ,"), T0 + 999)
            .expect("live"),
        1
    );
    assert!(matches!(
        o.ack(&lease.token, "x", T0),
        Err(OutboxError::Invalid(_))
    ));
    let again = o
        .lease(8, 1000, T0 + 1000)
        .expect("expired lease is handed out again");
    assert_eq!(
        again.entries.iter().map(|e| e.seq).collect::<Vec<_>>(),
        vec![a]
    );
    assert_eq!(o.release(&again.token), 1);
    assert_eq!(o.release(""), 0);
    assert_eq!(
        o.ack(&again.token, &a.to_string(), T0 + 1001)
            .expect_err("released"),
        OutboxError::UnknownLease
    );
}

#[test]
fn caps_and_first_reply_wins() {
    let mut o = OfflineOutbox::new(
        "phone-a",
        "host-1",
        &unhex(PHONE_SCALAR),
        identity(7),
        host().sign_pub(),
        2,
        8,
    )
    .expect("outbox");
    let g = grant(&o, 1, 1, 0x42);
    o.open_downlink(&g, T0).expect("grant");
    assert_eq!(
        o.enqueue_approval("big", &[0u8; 9], HOUR, T0)
            .expect_err("payload"),
        OutboxError::PayloadTooLarge
    );
    o.enqueue_approval("one", b"1", HOUR, T0).expect("one");
    assert_eq!(
        o.enqueue_approval("one", b"1", HOUR, T0)
            .expect_err("twice"),
        OutboxError::AlreadyAnswered
    );
    o.enqueue_approval("two", b"2", HOUR, T0).expect("two");
    assert_eq!(
        o.enqueue_approval("three", b"3", HOUR, T0)
            .expect_err("full"),
        OutboxError::QueueFull
    );
    for (id, ttl, now) in [
        ("", HOUR, T0),
        ("x", 0, T0),
        ("x", MAX_TTL_MS + 1, T0),
        ("x", HOUR, -1),
    ] {
        assert!(
            matches!(
                o.enqueue_approval(id, b"", ttl, now),
                Err(OutboxError::Invalid(_))
            ),
            "{id:?} {ttl} {now}"
        );
    }
    assert_eq!(o.purge(T0 + HOUR), 2, "expired approvals drop");
}

#[test]
fn revoke_is_idempotent_and_leaves_only_the_tombstone() {
    let mut o = granted();
    o.enqueue_approval("a", b"1", HOUR, T0).expect("a");
    let first = o.revoke("close 4401 <refused>", T0 + 5);
    assert_eq!(
        first,
        r#"{"reason":"close 4401 \u003crefused\u003e","atMs":1800000000005}"#
    );
    assert_eq!(
        o.revoke("again", T0 + 6),
        first,
        "the first tombstone stays"
    );
    assert_eq!(o.tombstone(), Some(first.as_str()));
    assert!(o.recipient_public_key().is_none());
    assert_eq!(
        (
            o.pending_count(),
            o.uplink_epoch(),
            o.release("t"),
            o.purge(T0)
        ),
        (0, 0, 0, 0)
    );
    assert_eq!(
        o.enqueue_approval("b", b"2", HOUR, T0)
            .expect_err("revoked"),
        OutboxError::Revoked
    );
    assert_eq!(
        o.open_downlink(&[3u8; 10], T0).expect_err("revoked"),
        OutboxError::Revoked
    );
    assert_eq!(
        o.commit_downlink(1).expect_err("revoked"),
        OutboxError::Revoked
    );
    assert_eq!(
        o.lease(1, 1, T0).expect_err("revoked").to_string(),
        OutboxError::Revoked.to_string()
    );
    assert_eq!(
        o.ack("t", "1", T0).expect_err("revoked"),
        OutboxError::Revoked
    );
    assert_eq!(
        o.export_sealed_state(&DEK).expect_err("revoked"),
        OutboxError::Revoked
    );
    let mut fresh = outbox("phone-a", 0);
    assert_eq!(fresh.revoke("", 1), r#"{"reason":"revoked","atMs":1}"#);
}

fn seal_state(json: &str) -> Vec<u8> {
    let nonce = [7u8; 12];
    let ct = Aes256Gcm::new_from_slice(&DEK)
        .expect("dek")
        .encrypt(
            (&nonce).into(),
            Payload {
                msg: json.as_bytes(),
                aad: b"goat-offline-outbox-state-v1",
            },
        )
        .expect("seal");
    [&nonce[..], &ct].concat()
}

#[test]
fn the_sealed_snapshot_needs_its_key_and_a_sane_state() {
    let o = granted();
    let sealed = o
        .export_sealed_state_with_entropy(&DEK, &mut SeededEntropy::new("x"))
        .expect("export");
    assert_eq!(
        o.export_sealed_state(&[0u8; 31]).expect_err("short dek"),
        OutboxError::SealedKeyLost
    );
    for (bytes, dek) in [
        (&sealed[..], &[0u8; 32][..]),
        (&sealed[..], &DEK[..16]),
        (&sealed[..27], &DEK[..]),
        (&sealed[..sealed.len() - 1], &DEK[..]),
    ] {
        assert_eq!(
            OfflineOutbox::restore(bytes, dek, identity(7)).expect_err("lost"),
            OutboxError::SealedKeyLost
        );
    }
    let plain = String::from_utf8(open_state(&sealed, &DEK)).expect("utf8");
    let restored = OfflineOutbox::restore(&seal_state(&plain), &DEK, identity(7))
        .expect("same state resealed");
    assert_eq!(restored.uplink_epoch(), 1);
    let with_unknown = plain.replacen('{', r#"{"futureField":1,"#, 1);
    assert!(
        OfflineOutbox::restore(&seal_state(&with_unknown), &DEK, identity(7)).is_ok(),
        "unknown members are ignored, as Go does"
    );
    for (from, to) in [
        (r#""v":1"#, r#""v":2"#),
        (r#""seenDown":[100]"#, r#""seenDown":[100,100]"#),
        (r#""seenDown":[100]"#, r#""seenDown":[100,5]"#),
        (r#""nextSeq":1"#, r#""nextSeq":0"#),
        (
            r#""uplinkKey":"QkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkI=""#,
            r#""uplinkKey":"QkJC""#,
        ),
        (
            r#""maxDepth":256"#,
            r#""maxDepth":1,"entries":[{"seq":1},{"seq":2}]"#,
        ),
    ] {
        assert!(plain.contains(from), "fixture state lacks {from}: {plain}");
        let bad = plain.replacen(from, to, 1);
        assert!(
            matches!(
                OfflineOutbox::restore(&seal_state(&bad), &DEK, identity(7)),
                Err(OutboxError::Invalid(_))
            ),
            "{to}"
        );
    }
}

#[test]
fn hostile_times_and_an_empty_token_neither_panic_nor_remove_anything() {
    let mut o = granted();
    let a = o.enqueue_approval("a", b"1", HOUR, T0).expect("a");
    assert!(
        matches!(
            o.enqueue_approval("b", b"2", HOUR, i64::MAX - 10),
            Err(OutboxError::Invalid(_))
        ),
        "no overflow"
    );
    assert_eq!(
        o.ack("", &a.to_string(), -5).expect_err("empty token"),
        OutboxError::UnknownLease
    );
    assert_eq!(o.pending_count(), 1);
    // a live entry leased for the longest possible time: the lease end saturates
    let lease = o.lease(1, i64::MAX, T0).expect("lease");
    assert_eq!(lease.entries.len(), 1);
    assert_eq!(
        o.lease(1, 1, T0 + 2).expect("still leased").entries.len(),
        0
    );
    assert_eq!(o.ack(&lease.token, &a.to_string(), T0 + 1).expect("ack"), 1);
}

#[test]
fn revoke_drops_the_signing_identity_and_restore_wants_objects() {
    let signer = identity(7);
    let mut o = OfflineOutbox::new(
        "phone-a",
        "host-1",
        &unhex(PHONE_SCALAR),
        Arc::clone(&signer),
        host().sign_pub(),
        0,
        0,
    )
    .expect("outbox");
    assert_eq!(Arc::strong_count(&signer), 2);
    o.revoke("gone", T0);
    assert_eq!(
        Arc::strong_count(&signer),
        1,
        "the outbox no longer holds the phone key"
    );

    let mut o = granted();
    o.enqueue_approval("a", b"1", HOUR, T0).expect("a");
    let plain = String::from_utf8(open_state(
        &o.export_sealed_state(&DEK).expect("export"),
        &DEK,
    ))
    .expect("utf8");
    assert!(
        OfflineOutbox::restore(&seal_state(&plain), &DEK, identity(7)).is_ok(),
        "the object form restores"
    );
    // the same values with the entry, then the whole state, written as positional arrays
    // field order of the Go structs (serde_json's map here is sorted, so name the order)
    let positional = |v: &serde_json::Value, order: &[&str]| {
        serde_json::Value::Array(order.iter().map(|k| v[*k].clone()).collect())
    };
    let entry_order = ["seq", "epoch", "requestId", "envelope", "expiresMs"];
    let state_order = [
        "v",
        "deviceId",
        "hostNodeId",
        "recipientPriv",
        "hostSignPub",
        "uplinkEpoch",
        "uplinkKey",
        "nextSeq",
        "seenDown",
        "downFloor",
        "answered",
        "entries",
        "maxDepth",
        "maxPayload",
    ];
    let original: serde_json::Value = serde_json::from_str(&plain).expect("json");
    let mut state = original.clone();
    state["entries"][0] = positional(&original["entries"][0], &entry_order);
    let whole = positional(&original, &state_order);
    for bad in [state.to_string(), whole.to_string()] {
        assert!(
            matches!(
                OfflineOutbox::restore(&seal_state(&bad), &DEK, identity(7)),
                Err(OutboxError::Invalid(_))
            ),
            "{bad}"
        );
    }
}
