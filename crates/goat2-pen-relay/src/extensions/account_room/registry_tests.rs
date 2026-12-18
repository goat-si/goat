//! Unit tests of the account-room registry (ports `caps_internal_test.go:46-77` and
//! `entitlement_internal_test.go:1408-1429`, plus the cache, charge and close rules of `accountroom.go:409-540`).

use std::sync::atomic::{AtomicI64, AtomicU64, AtomicUsize};
use std::time::{Duration, SystemTime};

use hyper::http::request::Parts;

use super::*;
use crate::extensions::EntitlementRefusal;
use crate::service::Peer;

struct G {
    account: String,
}

impl Grant for G {
    fn account_id(&self) -> &str {
        &self.account
    }
    fn node_id(&self) -> &str {
        ""
    }
    fn expires_at(&self) -> i64 {
        0
    }
    fn can_relay(&self) -> bool {
        true
    }
    fn has_scope(&self, _: &str) -> bool {
        false
    }
    fn allows_scope(&self, _: &[&str]) -> bool {
        true
    }
    fn has_uplink_scope(&self) -> bool {
        false
    }
    fn has_client_scope(&self) -> bool {
        false
    }
    fn jti(&self) -> &str {
        ""
    }
    fn cap_bytes(&self) -> u64 {
        0
    }
    fn effective_rate_bytes_per_sec(&self) -> f64 {
        0.0
    }
    fn issued_at(&self) -> i64 {
        0
    }
    fn is_unmetered(&self) -> bool {
        false
    }
    fn control_rate(&self) -> f64 {
        0.0
    }
    fn control_burst(&self) -> f64 {
        0.0
    }
}

/// A gate that reports the accounts in `revoked` as revoked; nothing else is used by the registry.
#[derive(Default)]
struct Gate {
    revoked: Vec<String>,
}

impl EntitlementGate for Gate {
    fn configured(&self) -> bool {
        true
    }
    fn token(&self, _: &Parts) -> String {
        String::new()
    }
    fn verify(&self, _: &Parts, _: Peer, _: &str) -> Result<Arc<dyn Grant>, EntitlementRefusal> {
        Err(EntitlementRefusal::Invalid)
    }
    fn multi_tenant(&self) -> bool {
        false
    }
    fn is_revoked(&self, grant: &dyn Grant) -> bool {
        self.revoked.iter().any(|a| a == grant.account_id())
    }
    fn now(&self) -> SystemTime {
        SystemTime::UNIX_EPOCH
    }
    fn skew(&self) -> Duration {
        Duration::ZERO
    }
    fn source_key(&self, _: &Parts, _: Peer) -> String {
        String::new()
    }
    fn request_origin(&self, _: &Parts, _: Peer) -> String {
        String::new()
    }
}

struct Budget {
    held: AtomicI64,
    max: i64,
}

impl QueueBudget for Budget {
    fn try_charge(&self, n: usize) -> bool {
        let n = n as i64;
        if self.held.fetch_add(n, Ordering::SeqCst) + n > self.max {
            self.held.fetch_sub(n, Ordering::SeqCst);
            return false;
        }
        true
    }
    fn release(&self, n: usize) {
        self.held.fetch_sub(n as i64, Ordering::SeqCst);
    }
}

fn budget(max: i64) -> Arc<Budget> {
    Arc::new(Budget {
        held: AtomicI64::new(0),
        max,
    })
}

fn member_with(pk: u8, account: &str, b: Arc<Budget>) -> (Arc<Member>, Queue) {
    Member::new(
        [pk; 32],
        Arc::new(G {
            account: account.to_owned(),
        }),
        b,
    )
}

fn member(pk: u8) -> (Arc<Member>, Queue) {
    member_with(pk, "acct", budget(i64::MAX))
}

fn key(tag: u8) -> RoomKey {
    RoomKey {
        account_id: "acct".into(),
        room_tag: [tag; 32],
    }
}

struct Meter {
    cap: u64,
    used: AtomicU64,
}

impl RoomMeter for Meter {
    fn charge(&self, n: u64) -> bool {
        if self.used.load(Ordering::SeqCst) + n > self.cap {
            return false;
        }
        self.used.fetch_add(n, Ordering::SeqCst);
        true
    }
}

struct Quota(AtomicUsize);

impl RoomQuota for Quota {
    fn allow_frame(&self, _: usize) -> bool {
        self.0
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |l| l.checked_sub(1))
            .is_ok()
    }
}

fn drain(q: &mut Queue) -> Vec<Bytes> {
    let mut out = Vec::new();
    while let Ok(m) = q.rx.try_recv() {
        q.release(m.cost);
        if let Message::Binary(b) = m.msg {
            out.push(b);
        }
    }
    out
}

#[test]
fn p3d_a_room_admits_256_members_and_refuses_the_257th_4429() {
    let rooms = AccountRooms::new();
    let gate = Gate::default();
    let mut joined = Vec::new();
    for i in 0..MAX_ACCOUNT_ROOM_PEERS {
        let (m, q) = member(i as u8);
        let (room, _) = rooms
            .join(key(1), &m, &gate)
            .unwrap_or_else(|c| panic!("peer {} refused {c}", i + 1));
        joined.push((room, m, q));
    }
    let (extra, _q) = member(0xff);
    assert_eq!(
        rooms.join(key(1), &extra, &gate).err(),
        Some(close_code::CAPS)
    );
    // Another tag of the same account is another room.
    assert!(rooms.join(key(2), &extra, &gate).is_ok());
    assert_eq!(rooms.member_count("acct", &[1; 32]), 256);
    assert_eq!(rooms.room_count(), 2);
}

#[test]
fn p3d_a_revoked_entitlement_is_refused_at_join_4403_and_leaves_no_room() {
    let rooms = AccountRooms::new();
    let gate = Gate {
        revoked: vec!["acct".into()],
    };
    let (m, _q) = member(1);
    assert_eq!(
        rooms.join(key(1), &m, &gate).err(),
        Some(close_code::RELAY_AUTH)
    );
    assert_eq!(rooms.room_count(), 0);
}

#[test]
fn p3d_after_close_joins_are_going_away_and_members_are_aborted() {
    let rooms = AccountRooms::new();
    let gate = Gate::default();
    let (a, _qa) = member(1);
    let (room, _) = rooms.join(key(1), &a, &gate).unwrap();
    rooms.close();
    assert_eq!(
        a.state(),
        CloseState {
            closed: true,
            code: 0,
            reason: "",
            aborted: true
        }
    );
    let (b, _qb) = member(2);
    assert_eq!(rooms.join(key(1), &b, &gate).err(), Some(CLOSE_GOING_AWAY));
    rooms.leave(&room, &a);
    assert_eq!(rooms.room_count(), 0);
}

#[test]
fn p3d_leave_drops_only_the_leavers_latest_frames_and_the_empty_room() {
    let rooms = AccountRooms::new();
    let gate = Gate::default();
    let (a, _qa) = member(1);
    let (b, _qb) = member(2);
    let (room, _) = rooms.join(key(1), &a, &gate).unwrap();
    rooms.join(key(1), &b, &gate).unwrap();
    rooms
        .broadcast(&room, &a, Bytes::from_static(b"a1"), None, None)
        .unwrap();
    rooms
        .broadcast(&room, &b, Bytes::from_static(b"b1"), None, None)
        .unwrap();
    assert_eq!(rooms.cached_frame_count("acct", &[1; 32]), 2);

    rooms.leave(&room, &a);
    assert_eq!(rooms.cached_frame_count("acct", &[1; 32]), 1);
    let (c, _qc) = member(3);
    let (_, snaps) = rooms.join(key(1), &c, &gate).unwrap();
    assert_eq!(snaps, vec![Bytes::from_static(b"b1")]);

    rooms.leave(&room, &b);
    rooms.leave(&room, &c);
    assert_eq!(rooms.room_count(), 0);
    assert_eq!(rooms.cached_frame_count("acct", &[1; 32]), 0);
}

#[test]
fn p3d_the_cache_keeps_the_latest_frame_per_key_up_to_256_keys() {
    let rooms = AccountRooms::new();
    let gate = Gate::default();
    let (first, _q) = member(0);
    let (room, _) = rooms.join(key(1), &first, &gate).unwrap();
    let mut members = Vec::new();
    for i in 0..300u16 {
        let mut pk = [0u8; 32];
        pk[..2].copy_from_slice(&i.to_be_bytes());
        let (m, q) = Member::new(
            pk,
            Arc::new(G {
                account: "acct".into(),
            }),
            budget(i64::MAX),
        );
        if i < 200 {
            rooms.join(key(1), &m, &gate).unwrap();
        }
        // Go's broadcast does not check membership, so publishers past 200 still exercise the cache bound
        // without the member cap getting in the way.
        rooms
            .broadcast(&room, &m, Bytes::from(vec![1, i as u8]), None, None)
            .unwrap();
        members.push((m, q));
    }
    assert_eq!(
        rooms.cached_frame_count("acct", &[1; 32]),
        MAX_ACCOUNT_ROOM_SNAPSHOTS
    );
    // A key already cached is still replaced when the cache is full.
    let (m0, _) = &members[0];
    rooms
        .broadcast(&room, m0, Bytes::from_static(b"newer"), None, None)
        .unwrap();
    let (late, _ql) = member(0xfe);
    let (_, snaps) = rooms.join(key(1), &late, &gate).unwrap();
    assert_eq!(snaps.len(), MAX_ACCOUNT_ROOM_SNAPSHOTS);
    assert!(snaps.contains(&Bytes::from_static(b"newer")));
}

#[test]
fn p3d_a_new_publisher_of_a_key_takes_its_cached_frame_over() {
    let rooms = AccountRooms::new();
    let gate = Gate::default();
    let (a, _qa) = member(7);
    let (b, _qb) = member(7); // same signing key, another connection
    let (keep, _qk) = member(8);
    let (room, _) = rooms.join(key(1), &a, &gate).unwrap();
    rooms.join(key(1), &b, &gate).unwrap();
    rooms.join(key(1), &keep, &gate).unwrap();
    rooms
        .broadcast(&room, &a, Bytes::from_static(b"from-a"), None, None)
        .unwrap();
    rooms
        .broadcast(&room, &b, Bytes::from_static(b"from-b"), None, None)
        .unwrap();
    // a's leave must not drop the frame b now owns.
    rooms.leave(&room, &a);
    assert_eq!(rooms.cached_frame_count("acct", &[1; 32]), 1);
    rooms.leave(&room, &b);
    assert_eq!(rooms.cached_frame_count("acct", &[1; 32]), 0);
}

#[test]
fn p3d_broadcast_charges_len_times_targets_and_refuses_past_the_cap_4430() {
    let rooms = AccountRooms::new();
    let gate = Gate::default();
    let (a, _qa) = member(1);
    let (room, _) = rooms.join(key(1), &a, &gate).unwrap();
    let meter = Meter {
        cap: 100,
        used: AtomicU64::new(0),
    };
    // Alone: charged once.
    rooms
        .broadcast(&room, &a, Bytes::from(vec![0; 10]), Some(&meter), None)
        .unwrap();
    assert_eq!(meter.used.load(Ordering::SeqCst), 10);
    let (b, mut qb) = member(2);
    let (c, mut qc) = member(3);
    rooms.join(key(1), &b, &gate).unwrap();
    rooms.join(key(1), &c, &gate).unwrap();
    rooms
        .broadcast(&room, &a, Bytes::from(vec![0; 10]), Some(&meter), None)
        .unwrap();
    assert_eq!(meter.used.load(Ordering::SeqCst), 30);
    assert_eq!(drain(&mut qb).len(), 1);
    assert_eq!(drain(&mut qc).len(), 1);
    // 2 * 40 would pass 100: refused, nothing charged, nothing sent, the frame still cached as Go does.
    let got = rooms.broadcast(&room, &a, Bytes::from(vec![0; 40]), Some(&meter), None);
    assert_eq!(got, Err(close_code::OVER_CAP));
    assert_eq!(meter.used.load(Ordering::SeqCst), 30);
    assert!(drain(&mut qb).is_empty());
    assert!(charge(None, 5) && charge(Some(&meter), 0));
}

#[test]
fn p3d_a_quota_refusal_is_4429_before_anything_is_cached() {
    let rooms = AccountRooms::new();
    let gate = Gate::default();
    let (a, _qa) = member(1);
    let (room, _) = rooms.join(key(1), &a, &gate).unwrap();
    let quota = Quota(AtomicUsize::new(1));
    rooms
        .broadcast(&room, &a, Bytes::from_static(b"x"), None, Some(&quota))
        .unwrap();
    rooms.leave(&room, &a);
    let (a2, _q2) = member(1);
    let (room, _) = rooms.join(key(1), &a2, &gate).unwrap();
    let got = rooms.broadcast(&room, &a2, Bytes::from_static(b"y"), None, Some(&quota));
    assert_eq!(got, Err(close_code::CAPS));
    assert_eq!(rooms.cached_frame_count("acct", &[1; 32]), 0);
}

#[test]
fn p3d_a_member_that_cannot_take_a_frame_is_dropped_and_the_budget_balances() {
    let rooms = AccountRooms::new();
    let gate = Gate::default();
    let shared = budget(10_000);
    let (a, _qa) = member_with(1, "acct", shared.clone());
    let (slow, mut qslow) = member_with(2, "acct", shared.clone());
    let (room, _) = rooms.join(key(1), &a, &gate).unwrap();
    rooms.join(key(1), &slow, &gate).unwrap();
    // 1000 + 128 bytes per frame: the ninth does not fit 10 000.
    for _ in 0..9 {
        rooms
            .broadcast(&room, &a, Bytes::from(vec![0; 1000]), None, None)
            .unwrap();
    }
    assert_eq!(
        slow.state(),
        CloseState {
            closed: true,
            code: 0,
            reason: "",
            aborted: true
        }
    );
    assert_eq!(shared.held.load(Ordering::SeqCst), 8 * 1128);
    // A closed member takes nothing more, and its queue gives back what it held when dropped.
    assert!(!slow.send(Message::Binary(Bytes::from_static(b"z"))));
    assert_eq!(drain(&mut qslow).len(), 8);
    assert_eq!(shared.held.load(Ordering::SeqCst), 0);

    // A full queue refuses without keeping the charge.
    let roomy = budget(1 << 20);
    let (full, qfull) = member_with(3, "acct", roomy.clone());
    for _ in 0..ACCOUNT_ROOM_PEER_QUEUE {
        assert!(full.send(Message::Binary(Bytes::from_static(b"q"))));
    }
    assert!(!full.send(Message::Binary(Bytes::from_static(b"q"))));
    assert_eq!(
        roomy.held.load(Ordering::SeqCst),
        (ACCOUNT_ROOM_PEER_QUEUE * 129) as i64
    );
    drop(qfull);
    assert_eq!(roomy.held.load(Ordering::SeqCst), 0);
}

#[test]
fn p3d_kick_closes_matching_members_4403_and_counts_them() {
    let rooms = AccountRooms::new();
    let gate = Gate::default();
    let (a, _qa) = member_with(1, "acct_a", budget(i64::MAX));
    let (b, _qb) = member_with(2, "acct_b", budget(i64::MAX));
    rooms.join(key(1), &a, &gate).unwrap();
    rooms.join(key(2), &b, &gate).unwrap();
    assert_eq!(rooms.kick(|g| g.account_id() == "acct_a"), 1);
    assert_eq!(
        a.state(),
        CloseState {
            closed: true,
            code: close_code::RELAY_AUTH,
            reason: "",
            aborted: false
        }
    );
    assert!(!b.state().closed);
    // A graceful close is not replaced by a later one, but an abort still drops the connection.
    a.close_with(close_code::TIMEOUT, "");
    a.close_now();
    assert_eq!(
        a.state(),
        CloseState {
            closed: true,
            code: close_code::RELAY_AUTH,
            reason: "",
            aborted: true
        }
    );
}

#[test]
fn p3d_counts_for_a_malformed_tag_are_zero() {
    let rooms = AccountRooms::new();
    assert_eq!(rooms.member_count("acct", &[1; 31]), 0);
    assert_eq!(rooms.cached_frame_count("acct", &[]), 0);
}
