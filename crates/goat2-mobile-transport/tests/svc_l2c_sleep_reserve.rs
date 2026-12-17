//! L2-C-wire: drain reservations, enqueue withdrawal and delivery release by operation token, so a result the services
//! switch retires as stale (N1) never loses, duplicates or disturbs the work of a newer operation.

mod svc_l2cd_common;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use goat2_mobile_transport::pen::identity::PenIdentity;
use goat2_mobile_transport::svc::sleep::{
    RelayBinding, RelayEnvelope, SleepError, SleepIngressQueue,
    seal_sleep_envelope_signed_with_entropy, seal_sleep_envelope_with_entropy,
};
use svc_l2cd_common::*;

const NOW: i64 = 1_800_000_000_000;

fn queue(depth: usize) -> SleepIngressQueue {
    SleepIngressQueue::generate_with_entropy(depth, 0, &mut SeededEntropy::new("reserve"))
        .expect("queue")
}

fn sender() -> PenIdentity {
    PenIdentity::from_seeds([7; 32], [8; 32]).expect("sender")
}

fn v2(q: &SleepIngressQueue, pt: &str) -> Vec<u8> {
    seal_sleep_envelope_signed_with_entropy(
        &q.public_key().expect("key"),
        &sender(),
        pt.as_bytes(),
        &mut SeededEntropy::new(pt),
    )
    .expect("seal v2")
}

fn pinned(depth: usize) -> SleepIngressQueue {
    let q = queue(depth);
    let s = sender();
    q.pin_sender(&s.node_id(), s.sign_pub()).expect("pin");
    q
}

fn texts(q: &SleepIngressQueue) -> Vec<String> {
    q.drain()
        .expect("drain")
        .items
        .iter()
        .map(|i| String::from_utf8(i.payload.to_vec()).expect("utf8"))
        .collect()
}

#[test]
fn a_rolled_back_drain_returns_its_envelopes_in_order_ahead_of_newer_ones() {
    let q = pinned(0);
    q.enqueue_encrypted(&v2(&q, "a")).expect("a");
    q.enqueue_encrypted(&v2(&q, "b")).expect("b");
    let (token, res) = q.drain_reserved().expect("reserve");
    assert_eq!(res.items.len(), 2);
    assert_eq!(q.pending_count(), 0);
    q.enqueue_encrypted(&v2(&q, "c")).expect("c");
    assert!(q.settle_drain(token, false).expect("rollback"));
    assert_eq!(texts(&q), ["a", "b", "c"]);
}

#[test]
fn overlapping_drains_rolled_back_out_of_order_keep_the_enqueue_order() {
    let q = pinned(0);
    q.enqueue_encrypted(&v2(&q, "a")).expect("a");
    let (first, _) = q.drain_reserved().expect("first");
    q.enqueue_encrypted(&v2(&q, "b")).expect("b");
    let (second, _) = q.drain_reserved().expect("second");
    q.enqueue_encrypted(&v2(&q, "c")).expect("c");
    assert!(q.settle_drain(first, false).expect("first back"));
    assert!(q.settle_drain(second, false).expect("second back"));
    assert_eq!(texts(&q), ["a", "b", "c"]);
}

#[test]
fn a_committed_drain_is_gone_and_a_token_settles_once() {
    let q = pinned(0);
    q.enqueue_encrypted(&v2(&q, "a")).expect("a");
    let (token, _) = q.drain_reserved().expect("reserve");
    assert!(q.settle_drain(token, true).expect("commit"));
    assert!(!q.settle_drain(token, false).expect("second settle"));
    assert!(texts(&q).is_empty());
}

#[test]
fn reserved_envelopes_count_against_the_queue_depth() {
    let q = pinned(2);
    q.enqueue_encrypted(&v2(&q, "a")).expect("a");
    q.enqueue_encrypted(&v2(&q, "b")).expect("b");
    let (token, _) = q.drain_reserved().expect("reserve");
    assert_eq!(
        q.enqueue_encrypted(&v2(&q, "c")),
        Err(SleepError::QueueFull)
    );
    assert!(q.settle_drain(token, true).expect("commit"));
    q.enqueue_encrypted(&v2(&q, "c")).expect("c after commit");
}

#[test]
fn rejected_envelopes_are_not_reserved() {
    let q = queue(0);
    let v1 = seal_sleep_envelope_with_entropy(
        &q.public_key().expect("key"),
        b"unsigned",
        &mut SeededEntropy::new("v1"),
    )
    .expect("v1");
    q.enqueue_encrypted(&v1).expect("v1 before any pin");
    let s = sender();
    q.pin_sender(&s.node_id(), s.sign_pub()).expect("pin");
    let (token, res) = q.drain_reserved().expect("reserve");
    assert_eq!((res.items.len(), res.rejected), (0, 1));
    assert!(q.settle_drain(token, false).expect("rollback"));
    assert_eq!(q.pending_count(), 0);
}

#[test]
fn stop_drops_reservations() {
    let q = pinned(0);
    q.enqueue_encrypted(&v2(&q, "a")).expect("a");
    let (token, _) = q.drain_reserved().expect("reserve");
    q.stop();
    assert_eq!(q.settle_drain(token, false), Err(SleepError::Stopped));
    assert_eq!(q.pending_count(), 0);
}

#[test]
fn withdrawing_a_stale_enqueue_keeps_a_newer_copy_of_the_same_envelope() {
    let q = pinned(0);
    let a = v2(&q, "a");
    let stale = q.enqueue_tracked(&a).expect("stale enqueue");
    q.enqueue_encrypted(&v2(&q, "b")).expect("b");
    let retried = q.enqueue_tracked(&a).expect("retried enqueue");
    assert_ne!(stale, retried);
    assert!(q.withdraw(stale).expect("withdraw stale"));
    assert!(!q.withdraw(stale).expect("withdraw twice"));
    assert_eq!(texts(&q), ["b", "a"]);
}

#[test]
fn a_stale_enqueue_reserved_by_a_drain_is_withdrawn_from_the_reservation() {
    for commit in [false, true] {
        let q = pinned(0);
        q.enqueue_encrypted(&v2(&q, "kept")).expect("kept");
        let stale = q.enqueue_tracked(&v2(&q, "stale")).expect("stale");
        let (token, res) = q.drain_reserved().expect("reserve");
        assert_eq!(res.items.len(), 2);
        assert!(q.withdraw(stale).expect("withdraw from the reservation"));
        assert!(!q.withdraw(stale).expect("withdraw twice"));
        assert!(q.settle_drain(token, commit).expect("settle"));
        let expected: &[&str] = if commit { &[] } else { &["kept"] };
        assert_eq!(texts(&q), expected, "commit = {commit}");
    }
}

fn binding() -> RelayBinding {
    RelayBinding {
        base: "https://relay.test".into(),
        account: "acct".into(),
        device: "dev".into(),
        identity: "phone".into(),
    }
}

#[test]
fn releasing_a_stale_delivery_leaves_a_newer_lease_of_the_same_digest_alone() {
    let q = pinned(0);
    q.set_lease_duration_ms(1_000).expect("lease");
    let wire = [RelayEnvelope {
        id: "e1".into(),
        envelope: URL_SAFE_NO_PAD.encode(v2(&q, "x")),
        received_at_ms: 0,
    }];
    let stale = q
        .accept_relay_batch(&binding(), &wire, NOW)
        .expect("stale pull");
    assert_eq!(stale.items.len(), 1);
    // The stale pull's lease runs out and a pull of the resumed activation leases the item again.
    let current = q
        .accept_relay_batch(&binding(), &wire, NOW + 1_000)
        .expect("current pull");
    assert_eq!(current.items.len(), 1);
    assert_ne!(stale.delivery, current.delivery);
    assert_eq!(
        q.release_delivery(stale.delivery).expect("release stale"),
        0
    );
    let digest = current.items[0].digest.clone();
    let ticket = q
        .begin_ack(&binding(), &digest, NOW + 1_001)
        .expect("ack of the current lease")
        .expect("ticket");
    ticket.finish(true, NOW + 1_002).expect("finish");
}

#[test]
fn releasing_a_delivery_makes_its_items_redeliverable_at_once() {
    let q = pinned(0);
    let wire = [RelayEnvelope {
        id: "e1".into(),
        envelope: URL_SAFE_NO_PAD.encode(v2(&q, "x")),
        received_at_ms: 0,
    }];
    let first = q.accept_relay_batch(&binding(), &wire, NOW).expect("pull");
    assert_eq!(
        q.accept_relay_batch(&binding(), &wire, NOW + 1)
            .expect("held")
            .leased,
        1
    );
    assert_eq!(q.release_delivery(first.delivery).expect("release"), 1);
    assert_eq!(
        q.accept_relay_batch(&binding(), &wire, NOW + 2)
            .expect("again")
            .items
            .len(),
        1
    );
}
