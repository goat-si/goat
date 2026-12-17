//! Sleep ingress v2 core: sender pinning, authentication, tamper and truncation refusal, the ACK
//! lease state machine and state restore rules.

mod svc_l2cd_common;

use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use goat2_mobile_transport::pen::identity::{PenIdentity, node_id};
use goat2_mobile_transport::svc::sleep::{
    CONSUMED_TTL_MS, RelayBinding, RelayEnvelope, SIGNED_OVERHEAD, SleepError, SleepIngressQueue,
    UNSIGNED_OVERHEAD, parse_pull_response, seal_sleep_envelope_signed_with_entropy,
    seal_sleep_envelope_with_entropy,
};
use svc_l2cd_common::*;

const NOW: i64 = 1_800_000_000_000;

fn queue() -> SleepIngressQueue {
    SleepIngressQueue::generate_with_entropy(0, 0, &mut SeededEntropy::new("queue")).expect("queue")
}

fn recipient(q: &SleepIngressQueue) -> [u8; 65] {
    q.public_key().expect("key")
}

fn v1(q: &SleepIngressQueue, pt: &str) -> Vec<u8> {
    seal_sleep_envelope_with_entropy(&recipient(q), pt.as_bytes(), &mut SeededEntropy::new(pt))
        .expect("seal v1")
}

fn v2(q: &SleepIngressQueue, sender: &PenIdentity, pt: &str) -> Vec<u8> {
    seal_sleep_envelope_signed_with_entropy(
        &recipient(q),
        sender,
        pt.as_bytes(),
        &mut SeededEntropy::new(pt),
    )
    .expect("seal v2")
}

fn pin(q: &SleepIngressQueue, sender: &PenIdentity) {
    q.pin_sender(&sender.node_id(), sender.sign_pub())
        .expect("pin");
}

fn binding(identity: &str) -> RelayBinding {
    RelayBinding {
        base: "https://relay.test".into(),
        account: "acct".into(),
        device: "dev".into(),
        identity: identity.into(),
    }
}

fn wire(id: &str, env: &[u8]) -> RelayEnvelope {
    RelayEnvelope {
        id: id.into(),
        envelope: URL_SAFE_NO_PAD.encode(env),
        received_at_ms: 0,
    }
}

/// A queue with a pinned sender and `count` signed envelopes delivered under `b` at `now`.
fn delivered(
    count: usize,
    lease_ms: i64,
    b: &RelayBinding,
    now: i64,
) -> (
    SleepIngressQueue,
    Arc<PenIdentity>,
    Vec<RelayEnvelope>,
    Vec<String>,
) {
    let q = queue();
    let sender = identity(0x21);
    pin(&q, &sender);
    q.set_lease_duration_ms(lease_ms).expect("lease");
    let wires: Vec<_> = (0..count)
        .map(|i| wire(&format!("env-{i}"), &v2(&q, &sender, &format!("item {i}"))))
        .collect();
    let batch = q.accept_relay_batch(b, &wires, now).expect("batch");
    assert_eq!(batch.items.len(), count);
    let digests = batch.items.iter().map(|i| i.digest.clone()).collect();
    (q, sender, wires, digests)
}

#[test]
fn a_node_id_that_is_not_the_hash_of_the_key_never_pins() {
    let q = queue();
    let sender = identity(0x21);
    let other = identity(0x22);
    let env1 = v1(&q, "unsigned");
    let refused = [
        other.node_id(),                       // a real nodeId of another key (forged claim)
        sender.node_id().to_ascii_uppercase(), // not the canonical lowercase form
        sender.node_id()[..25].to_owned(),     // truncated
        String::new(),
    ];
    for claim in &refused {
        assert_eq!(
            q.pin_sender(claim, sender.sign_pub()),
            Err(SleepError::PinMismatch),
            "{claim:?}"
        );
    }
    assert!(matches!(
        q.pin_sender(&sender.node_id(), &sender.sign_pub()[..31]),
        Err(SleepError::Argument(_))
    ));
    // the refused pins added no trust and did not switch authentication on
    assert!(q.open_sealed(&env1).is_ok());
    assert!(
        q.open_sealed(&v2(&q, &sender, "signed"))
            .expect("unpinned v2 opens while auth is off")
            .sender
            .is_some()
    );
    q.pin_sender(&node_id(sender.sign_pub()), sender.sign_pub())
        .expect("matching pin");
    assert!(matches!(
        q.open_sealed(&env1),
        Err(SleepError::Untrusted(_))
    ));
    assert!(
        matches!(
            q.open_sealed(&v2(&q, &other, "other")),
            Err(SleepError::Untrusted(_))
        ),
        "another key stays untrusted"
    );
}

#[test]
fn required_authentication_with_no_pin_refuses_everything() {
    let q = queue();
    let sender = identity(0x21);
    q.require_authenticated_sender(true).expect("require");
    assert!(matches!(
        q.open_sealed(&v1(&q, "a")),
        Err(SleepError::Untrusted(_))
    ));
    assert!(matches!(
        q.open_sealed(&v2(&q, &sender, "b")),
        Err(SleepError::Untrusted(_))
    ));
    assert!(matches!(
        q.enqueue_encrypted(&v2(&q, &sender, "c")),
        Err(SleepError::Untrusted(_))
    ));
    let b = binding("me");
    assert_eq!(
        q.accept_relay_batch(&b, &[wire("e", &v2(&q, &sender, "d"))], NOW)
            .expect_err("no pin"),
        SleepError::AuthNotConfigured
    );
}

#[test]
fn queued_envelopes_are_judged_by_the_trust_in_force_at_drain() {
    let q = queue();
    let a = identity(0x21);
    let b = identity(0x22);
    q.enqueue_encrypted(&v1(&q, "queued unsigned"))
        .expect("v1 while auth is off");
    q.enqueue_encrypted(&v2(&q, &a, "queued from a"))
        .expect("v2 from a");
    q.enqueue_encrypted(&v2(&q, &b, "queued from b"))
        .expect("v2 from b");
    pin(&q, &a);
    let out = q.drain().expect("drain");
    assert_eq!(
        out.items.len(),
        1,
        "only the pinned sender's envelope opens"
    );
    assert_eq!(out.items[0].payload.as_slice(), b"queued from a");
    assert_eq!(out.rejected, 2);
    assert!(matches!(out.last_error, Some(SleepError::Untrusted(_))));
}

#[test]
fn a_tampered_tag_or_a_truncated_envelope_is_refused() {
    let q = queue();
    let sender = identity(0x21);
    // v1: a flipped tag bit fails the AEAD
    let env1 = v1(&q, "v1 payload");
    let mut flipped = env1.clone();
    *flipped.last_mut().expect("tag") ^= 1;
    assert_eq!(
        q.open_sealed(&flipped).expect_err("v1 tag"),
        SleepError::Invalid("authentication failed")
    );
    assert_eq!(
        q.open_sealed(&env1[..env1.len() - 1])
            .expect_err("v1 cut by one"),
        SleepError::Invalid("authentication failed")
    );
    assert_eq!(
        q.open_sealed(&env1[..UNSIGNED_OVERHEAD - 1])
            .expect_err("v1 short"),
        SleepError::Invalid("envelope length out of bounds")
    );
    // v2: re-sign an edited tag so the signature holds and only the AEAD can catch it
    let env2 = v2(&q, &sender, "v2 payload");
    let mut edited = env2.clone();
    *edited.last_mut().expect("tag") ^= 1;
    assert!(
        matches!(
            q.open_sealed(&edited),
            Err(SleepError::Untrusted("invalid sender signature"))
        ),
        "an unsigned edit fails the signature"
    );
    let resigned = resign_v2(&recipient(&q), &sender, &edited);
    assert_eq!(
        q.open_sealed(&resigned).expect_err("v2 tag"),
        SleepError::Invalid("authentication failed")
    );
    assert_eq!(
        q.open_sealed(&env2[..SIGNED_OVERHEAD - 1])
            .expect_err("v2 short"),
        SleepError::Invalid("signed envelope length out of bounds")
    );
    assert!(q.open_sealed(&env2).is_ok());
}

fn resign_v2(recipient: &[u8], sender: &PenIdentity, env: &[u8]) -> Vec<u8> {
    let (eph, nonce, ct) = (&env[97..162], &env[162..174], &env[174..]);
    let msg = [
        b"pen-sleep-ingress-sig-v2\0".as_slice(),
        recipient,
        &[2],
        sender.sign_pub(),
        eph,
        nonce,
        ct,
    ]
    .concat();
    let sig = sender.sign_ed25519(&msg).expect("sign");
    [&env[..33], &sig, &env[97..]].concat()
}

#[test]
fn an_expired_lease_refuses_the_whole_ack_and_redelivery_renews_it() {
    let b = binding("me");
    let (q, _sender, wires, digests) = delivered(1, 1000, &b, NOW);
    // a second item delivered later, so at NOW + 1000 the first lease ran out and the second holds
    let sender2 = identity(0x21);
    let late = wire("env-late", &v2(&q, &sender2, "late"));
    let late_digest = q
        .accept_relay_batch(&b, std::slice::from_ref(&late), NOW + 500)
        .expect("late")
        .items[0]
        .digest
        .clone();
    let both = format!("{},{}", digests[0], late_digest);
    assert_eq!(
        q.begin_ack(&b, &both, NOW + 1000).expect_err("expired"),
        SleepError::LeaseExpired
    );
    // the refusal changed nothing: the live lease can still be acked on its own
    let t = q
        .begin_ack(&b, &late_digest, NOW + 1000)
        .expect("live")
        .expect("ticket");
    t.finish(true, NOW + 1000).expect("finish");
    // the expired item is delivered again to the same binding, then acks
    let again = q
        .accept_relay_batch(&b, &wires, NOW + 1000)
        .expect("redeliver");
    assert_eq!(again.items.len(), 1);
    assert_eq!(again.items[0].digest, digests[0]);
    q.begin_ack(&b, &digests[0], NOW + 1001)
        .expect("ack")
        .expect("ticket")
        .finish(true, NOW + 1001)
        .expect("finish");
    let replay = q
        .accept_relay_batch(&b, &wires, NOW + 2000)
        .expect("replay batch");
    assert_eq!((replay.items.len(), replay.rejected), (0, 1));
    assert_eq!(
        replay.last_error.as_deref(),
        Some(SleepError::Replay.to_string().as_str())
    );
}

#[test]
fn a_dropped_ticket_rolls_back_and_a_live_ticket_is_exclusive() {
    let b = binding("me");
    let (q, _sender, wires, digests) = delivered(2, 1000, &b, NOW);
    let csv = digests.join(",");
    let ticket = q
        .begin_ack(&b, &csv, NOW + 1)
        .expect("ack")
        .expect("ticket");
    assert_eq!(ticket.relay_ids_csv(), "env-0,env-1");
    assert_eq!(
        q.begin_ack(&b, &digests[0], NOW + 1)
            .expect_err("second ticket"),
        SleepError::AckInFlight
    );
    assert_eq!(
        q.release_lease(&digests[0]).expect_err("acking lease"),
        SleepError::LeaseUnavailable
    );
    // while acking, the relay's redelivery is skipped, not delivered twice
    assert_eq!(
        q.accept_relay_batch(&b, &wires, NOW + 2)
            .expect("batch")
            .leased,
        2
    );
    drop(ticket); // a cancelled ACK future
    let again = q
        .accept_relay_batch(&b, &wires, NOW + 3)
        .expect("redeliver after rollback");
    assert_eq!(
        again.items.len(),
        2,
        "the rolled-back leases are redeliverable at once"
    );
    q.begin_ack(&b, &csv, NOW + 4)
        .expect("ack")
        .expect("ticket")
        .finish(true, NOW + 4)
        .expect("finish");
    assert!(
        q.begin_ack(&b, &csv, NOW + 5).expect("consumed").is_none(),
        "consumed digests are skipped"
    );
}

#[test]
fn a_failed_ack_expires_the_leases_and_a_delivered_ack_consumes_after_expiry() {
    let b = binding("me");
    let (q, _sender, wires, digests) = delivered(1, 1000, &b, NOW);
    q.begin_ack(&b, &digests[0], NOW + 1)
        .expect("ack")
        .expect("ticket")
        .finish(false, NOW + 2)
        .expect("failed");
    assert_eq!(
        q.accept_relay_batch(&b, &wires, NOW + 3)
            .expect("redeliver")
            .items
            .len(),
        1
    );
    let ticket = q
        .begin_ack(&b, &digests[0], NOW + 4)
        .expect("ack")
        .expect("ticket");
    // the relay answered after the lease ran out: the ACK still counts
    ticket.finish(true, NOW + 10_000).expect("late success");
    assert_eq!(
        q.accept_relay_batch(&b, &wires, NOW + 10_001)
            .expect("replay")
            .rejected,
        1
    );
    let state =
        String::from_utf8(q.export_state(NOW + 10_001).expect("export").to_vec()).expect("utf8");
    assert!(state.contains(&digests[0]), "{state}");
}

#[test]
fn leases_are_bound_to_their_queue_binding() {
    let b = binding("me");
    let other = binding("someone-else");
    let (q, _sender, wires, digests) = delivered(1, 1000, &b, NOW);
    assert_eq!(
        q.begin_ack(&other, &digests[0], NOW + 1)
            .expect_err("other binding"),
        SleepError::LeaseConflict
    );
    let stolen = q
        .accept_relay_batch(&other, &wires, NOW + 2000)
        .expect("batch");
    assert_eq!((stolen.items.len(), stolen.rejected), (0, 1));
    assert_eq!(
        q.begin_ack(&b, "unknown-digest-unknown-digest-unknown-dige", NOW)
            .expect_err("bad digest"),
        SleepError::Argument("invalid sleep ingress digest")
    );
    let unknown = URL_SAFE_NO_PAD.encode([9u8; 32]);
    assert_eq!(
        q.begin_ack(&b, &unknown, NOW).expect_err("unknown"),
        SleepError::LeaseUnknown
    );
}

#[test]
fn stop_wipes_the_queue_and_outstanding_tickets_change_nothing() {
    let b = binding("me");
    let (q, sender, _wires, digests) = delivered(1, 1000, &b, NOW);
    q.enqueue_encrypted(&v2(&q, &sender, "buffered"))
        .expect("enqueue");
    let ticket = q
        .begin_ack(&b, &digests[0], NOW + 1)
        .expect("ack")
        .expect("ticket");
    q.stop();
    assert_eq!(
        ticket.finish(true, NOW + 2).expect_err("stopped"),
        SleepError::Stopped
    );
    assert!(q.public_key().is_none() && q.private_key().is_none());
    assert_eq!(q.pending_count(), 0);
    assert_eq!(
        q.export_state(NOW).expect_err("stopped"),
        SleepError::Stopped
    );
    assert_eq!(
        q.pin_sender(&sender.node_id(), sender.sign_pub())
            .expect_err("stopped"),
        SleepError::Stopped
    );
}

#[test]
fn state_restore_clamps_forgets_and_refuses_like_go() {
    let q = queue();
    let private = q.private_key().expect("key");
    let key_b64 = base64::engine::general_purpose::STANDARD.encode(private.as_ref());
    let d = |b: u8| URL_SAFE_NO_PAD.encode([b; 32]);
    let state = |consumed: &str| {
        format!(r#"{{"version":2,"privateKey":"{key_b64}","consumed":[{consumed}]}}"#)
    };
    let future = state(&format!(
        r#"{{"digest":"{}","at":{}}},{{"digest":"{}","at":{}}}"#,
        d(1),
        NOW + 5,
        d(2),
        NOW - CONSUMED_TTL_MS
    ));
    let restored = SleepIngressQueue::from_state(future.as_bytes(), 0, 0, NOW).expect("restore");
    let out =
        String::from_utf8(restored.export_state(NOW).expect("export").to_vec()).expect("utf8");
    assert_eq!(
        out,
        state(&format!(r#"{{"digest":"{}","at":{NOW}}}"#, d(1))),
        "future clamped to now, 30-day-old forgotten"
    );

    for bad in [
        state(&format!(r#"{{"digest":"{}","at":0}}"#, d(1))),
        state(&format!(
            r#"{{"digest":"{}","at":{}}},{{"digest":"{}","at":{}}}"#,
            d(1),
            NOW - 2,
            d(1),
            NOW - 1
        )),
        state(r#"{"digest":"short","at":5}"#),
        state(&format!(r#"{{"digest":"{}","at":5,"extra":1}}"#, d(1))),
        format!(r#"{{"version":2,"privateKey":"{key_b64}","consumed":[],"Version":2}}"#),
        format!(r#"{{"version":2,"version":2,"privateKey":"{key_b64}"}}"#),
        format!(r#"{{"version":3,"privateKey":"{key_b64}"}}"#),
        format!(r#"{{"version":2,"privateKey":"{key_b64}"}} {{}}"#),
        r#"{"version":2,"privateKey":"AAAA"}"#.to_owned(),
        " ".repeat((1 << 20) + 1),
    ] {
        assert!(
            SleepIngressQueue::from_state(bad.as_bytes(), 0, 0, NOW).is_err(),
            "{}",
            &bad[..bad.len().min(120)]
        );
    }
    let omitted = format!(r#"{{"version":2,"privateKey":"{key_b64}"}}"#);
    assert!(
        SleepIngressQueue::from_state(omitted.as_bytes(), 0, 0, NOW).is_ok(),
        "Go accepts an omitted consumed list"
    );
    let legacy = SleepIngressQueue::from_state(private.as_ref(), 0, 0, NOW).expect("legacy scalar");
    assert_eq!(legacy.public_key(), q.public_key());
}

#[test]
fn local_queue_bounds_and_drain_isolation() {
    let q = SleepIngressQueue::generate_with_entropy(2, 64, &mut SeededEntropy::new("small"))
        .expect("queue");
    let sender = identity(0x21);
    q.enqueue_encrypted(&v1(&q, "one")).expect("one");
    q.enqueue_encrypted(&v1(&q, "two")).expect("two");
    assert_eq!(
        q.enqueue_encrypted(&v1(&q, "three")).expect_err("full"),
        SleepError::QueueFull
    );
    let big = seal_sleep_envelope_signed_with_entropy(
        &recipient(&q),
        &sender,
        &[0u8; 65],
        &mut SeededEntropy::new("big"),
    )
    .expect("seal");
    assert!(
        matches!(q.open_sealed(&big), Err(SleepError::Invalid(_))),
        "over the queue's payload cap"
    );
    assert!(matches!(
        q.open_sealed_b64(&"A".repeat(400)),
        Err(SleepError::Invalid("base64url envelope exceeds its cap"))
    ));
    assert_eq!(q.drain().expect("drain").items.len(), 2);
    assert!(q.drain_next().expect("empty").is_none());
}

#[test]
fn pull_responses_are_parsed_strictly() {
    let ok = br#"{"envelopes":[{"id":"a","envelope":"AQ"}],"nextCursor":"c","hasMore":true}"#;
    let parsed = parse_pull_response(ok, 1).expect("parse");
    assert_eq!(parsed.envelopes.len(), 1);
    for bad in [
        &br#"{"envelopes":[{"id":"a","envelope":"AQ"},{"id":"b","envelope":"AQ"}]}"#[..],
        br#"{"envelopes":[],"other":1}"#,
        br#"{"envelopes":[{"id":"a","envelope":"AQ","x":1}]}"#,
        br#"{"hasMore":true,"hasMore":false}"#,
        br#"{} []"#,
    ] {
        assert!(
            parse_pull_response(bad, 1).is_err(),
            "{}",
            String::from_utf8_lossy(bad)
        );
    }
}

#[test]
fn positional_arrays_are_refused_and_a_missing_item_field_rejects_only_that_item() {
    // the same values as an object parse; as positional arrays they are refused (Go refuses them too)
    let object = br#"{"envelopes":[{"id":"ok","envelope":"AQ","receivedAtMs":0}],"nextCursor":"","hasMore":false}"#;
    assert_eq!(
        parse_pull_response(object, 4)
            .expect("object")
            .envelopes
            .len(),
        1
    );
    for bad in [
        &br#"[[{"id":"ok","envelope":"AQ","receivedAtMs":0}],"",false]"#[..],
        br#"{"envelopes":[["ok","AQ",0]],"nextCursor":"","hasMore":false}"#,
    ] {
        assert!(
            parse_pull_response(bad, 4).is_err(),
            "{}",
            String::from_utf8_lossy(bad)
        );
    }
    // a body of many tiny items is refused while decoding, past the hard batch bound
    let many = format!(r#"{{"envelopes":[{}]}}"#, vec!["{}"; 257].join(","));
    assert!(parse_pull_response(many.as_bytes(), usize::MAX).is_err());

    let b = binding("me");
    let (q, sender, _wires, _digests) = delivered(0, 1000, &b, NOW);
    let good = URL_SAFE_NO_PAD.encode(v2(&q, &sender, "good"));
    let body =
        format!(r#"{{"envelopes":[{{"envelope":"{good}"}},{{"id":"ok","envelope":"{good}"}}]}}"#);
    let parsed =
        parse_pull_response(body.as_bytes(), 4).expect("a missing id is the item's problem");
    let batch = q
        .accept_relay_batch(&b, &parsed.envelopes, NOW)
        .expect("batch");
    assert_eq!((batch.items.len(), batch.rejected), (1, 1));
    assert_eq!(batch.items[0].id, "ok");

    let key =
        base64::engine::general_purpose::STANDARD.encode(q.private_key().expect("key").as_ref());
    let d = URL_SAFE_NO_PAD.encode([1u8; 32]);
    let at = NOW - 1;
    let object = format!(
        r#"{{"version":2,"privateKey":"{key}","consumed":[{{"digest":"{d}","at":{at}}}]}}"#
    );
    assert!(SleepIngressQueue::from_state(object.as_bytes(), 0, 0, NOW).is_ok());
    for bad in [
        format!(r#"[2,"{key}",[{{"digest":"{d}","at":{at}}}]]"#),
        format!(r#"{{"version":2,"privateKey":"{key}","consumed":[["{d}",{at}]]}}"#),
    ] {
        assert!(
            SleepIngressQueue::from_state(bad.as_bytes(), 0, 0, NOW).is_err(),
            "{bad}"
        );
    }
}

#[test]
fn a_digest_consumed_at_time_zero_stays_restorable() {
    let b = binding("me");
    let (q, _sender, _wires, digests) = delivered(1, 1000, &b, 0);
    q.begin_ack(&b, &digests[0], 0)
        .expect("ack")
        .expect("ticket")
        .finish(true, 0)
        .expect("finish");
    let state = q.export_state(1).expect("export");
    let restored = SleepIngressQueue::from_state(&state, 0, 0, 1).expect("restorable");
    assert_eq!(
        restored.export_state(1).expect("export").as_slice(),
        state.as_slice()
    );
}
