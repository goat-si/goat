//! Account rooms over real WebSockets (lane P3-D): a loopback hyper server routes to `serve_account_room` with fake
//! entitlement and host ports, and tokio-tungstenite clients answer the `pen-account-room-v1` challenge. Ports the
//! session cases of `pen/internal/relayserver`'s account-room tests (`entitlement_internal_test.go:603,819,1408`,
//! `multitenant_security_internal_test.go:934,1001`) and adds the closes, kicks, expiry and caps the Go handler
//! implements (`accountroom.go`).

mod p3d_account_room_support;

use std::collections::HashSet;
use std::sync::atomic::Ordering;
use std::time::Duration;

use bytes::Bytes;
use futures_util::SinkExt;
use goat2_pen_relay::extensions::account_room::{
    ACCOUNT_ROOM_MESSAGE_MAX, ACCOUNT_ROOM_READ_LIMIT,
};
use p3d_account_room_support::*;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::frame::Frame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::{Data, OpCode};

const ACCT: &str = "acct_room_01";

/// Builds an answer from a challenge.
type AnswerFn<'a> = Box<dyn Fn(&[u8]) -> Message + 'a>;

fn gate_with(tokens: &[(&str, FakeGrant)]) -> FakeGate {
    let gate = FakeGate::new();
    for (t, g) in tokens {
        gate.grant(t, g.clone());
    }
    gate
}

fn bin(b: &[u8]) -> Message {
    Message::Binary(Bytes::copy_from_slice(b))
}

#[tokio::test]
async fn p3d_fanout_replay_squatter_isolation_and_leave() {
    let relay = start(
        gate_with(&[("tok", FakeGrant::account(ACCT))]),
        FakeHost::new().with_meter(1 << 20),
    )
    .await;
    let real = tag(0x01);

    // A first joiner with a bogus tag cannot squat on the real (account, tag) room.
    let mut squatter = join(&relay, ACCT, "tok", &tag(0xee)).await;
    let mut p1 = join(&relay, ACCT, "tok", &real).await;
    let mut p2 = join(&relay, ACCT, "tok", &real).await;
    assert_eq!(relay.rooms.room_count(), 2);
    assert_eq!(relay.rooms.member_count(ACCT, &real), 2);
    assert_eq!(relay.rooms.member_count(ACCT, &tag(0xee)), 1);

    // p1's frame reaches p2, is metered once per target, and never reaches the squatter.
    let payload = b"opaque-encrypted-presence-payload-v1";
    p1.send(bin(payload)).await.unwrap();
    assert_eq!(next(&mut p2).await, Some(bin(payload)));
    let meter = relay.host.meter.clone().unwrap();
    assert_eq!(meter.used.load(Ordering::SeqCst), payload.len() as u64);
    ping(&mut squatter).await;

    // A late joiner gets the cached frame first, charged to its own meter.
    let mut p3 = join_with(&relay, ACCT, "tok", &new_key(), &real).await;
    assert_eq!(next(&mut p3).await, Some(bin(payload)));
    assert_eq!(meter.used.load(Ordering::SeqCst), 2 * payload.len() as u64);
    assert_eq!(relay.rooms.cached_frame_count(ACCT, &real), 1);

    // When p1 leaves, its cached frame goes with it: p4 sees no stale presence.
    p1.close(None).await.unwrap();
    assert!(matches!(ended(&mut p1).await, Ended::Close(..)));
    relay
        .eventually("p1's frame to leave the cache", |r| {
            r.rooms.cached_frame_count(ACCT, &real) == 0
        })
        .await;
    let p4 = join(&relay, ACCT, "tok", &real).await;
    assert_eq!(relay.rooms.member_count(ACCT, &real), 3);

    drop((squatter, p2, p3, p4));
    relay.settled().await;
    assert_eq!(meter.attached.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn p3d_replay_of_40_snapshots_reaches_a_late_joiner_whole() {
    let relay = start(
        gate_with(&[("tok", FakeGrant::account("acct_replay_40"))]),
        FakeHost::new(),
    )
    .await;
    let t = tag(0x42);
    let mut pubs = Vec::new();
    for i in 0..40u8 {
        // As Go's publishers, no ping: each would first read the frames replayed to it.
        let mut ws = join_with(&relay, "acct_replay_40", "tok", &new_key(), &t).await;
        ws.send(bin(&[i, 0xaa, 0xbb])).await.unwrap();
        pubs.push(ws);
    }
    relay
        .eventually("40 cached frames", |r| {
            r.rooms.cached_frame_count("acct_replay_40", &t) == 40
        })
        .await;
    let mut joiner = join_with(&relay, "acct_replay_40", "tok", &new_key(), &t).await;
    let mut seen = HashSet::new();
    for n in 0..40 {
        match next(&mut joiner).await {
            Some(Message::Binary(b)) => {
                assert_eq!(&b[1..], &[0xaa, 0xbb]);
                seen.insert(b[0]);
            }
            other => panic!("replay {n}: {other:?}"),
        }
    }
    assert_eq!(seen.len(), 40);
    ping(&mut joiner).await;
    drop((pubs, joiner));
    relay.settled().await;
}

#[tokio::test]
async fn p3d_text_empty_and_oversize_messages_close_with_go_codes() {
    let relay = start(
        gate_with(&[("tok", FakeGrant::account(ACCT))]),
        FakeHost::new(),
    )
    .await;
    let t = tag(7);
    let mut listener = join(&relay, ACCT, "tok", &t).await;

    let cases: Vec<(Message, Ended)> = vec![
        (Message::text("hello"), Ended::Close(1003, String::new())),
        (
            Message::Frame(Frame::message(
                vec![0xff, 0xfe],
                OpCode::Data(Data::Text),
                true,
            )),
            Ended::Close(1003, String::new()),
        ),
        (bin(&[]), Ended::Close(1009, String::new())),
        (
            bin(&vec![1; ACCOUNT_ROOM_MESSAGE_MAX + 1]),
            Ended::Close(1009, String::new()),
        ),
        (
            bin(&vec![1; ACCOUNT_ROOM_READ_LIMIT]),
            Ended::Close(1009, String::new()),
        ),
        (
            bin(&vec![1; ACCOUNT_ROOM_READ_LIMIT + 1]),
            Ended::Close(
                1009,
                format!("read limited at {} bytes", ACCOUNT_ROOM_READ_LIMIT + 1),
            ),
        ),
    ];
    for (i, (msg, want)) in cases.into_iter().enumerate() {
        let mut ws = join(&relay, ACCT, "tok", &t).await;
        ws.send(msg).await.unwrap();
        assert_eq!(ended(&mut ws).await, want, "case {i}");
    }

    // The largest frame the contract allows is forwarded whole.
    let mut sender = join(&relay, ACCT, "tok", &t).await;
    let big = vec![9u8; ACCOUNT_ROOM_MESSAGE_MAX];
    sender.send(bin(&big)).await.unwrap();
    assert_eq!(next(&mut listener).await, Some(bin(&big)));
    drop((listener, sender));
    relay.settled().await;
}

#[tokio::test]
async fn p3d_bad_answers_close_4403_and_node_scoped_grants_bind_the_key() {
    let host_key = new_key();
    let mut node_grant = FakeGrant::account("acct_node_bind_p0");
    node_grant.node = key_node_id(&host_key);
    let relay = start(
        gate_with(&[
            ("node", node_grant),
            ("wide", FakeGrant::account("acct_node_bind_p0")),
        ]),
        FakeHost::new(),
    )
    .await;
    let acct = "acct_node_bind_p0";
    let origin = relay.origin();
    let t = tag(0x77);

    // Signed over another origin, another account, a text answer, a short answer: 4403 with no reason.
    let key = new_key();
    let bad_answers: Vec<AnswerFn> = vec![
        Box::new(|ch| bin(&answer(&key, "ws://evil.example", acct, ch, &t))),
        Box::new(|ch| bin(&answer(&key, &origin, "acct_other", ch, &t))),
        Box::new(|ch| {
            Message::text(
                String::from_utf8_lossy(&answer(&key, &origin, acct, ch, &t)).into_owned(),
            )
        }),
        Box::new(|ch| bin(&answer(&key, &origin, acct, ch, &t)[..96])),
        Box::new(|ch| {
            let mut a = answer(&key, &origin, acct, ch, &t);
            a.push(0);
            bin(&a)
        }),
    ];
    for (i, make) in bad_answers.iter().enumerate() {
        let mut ws = dial(&relay, acct, Some("wide")).await.unwrap();
        let ch = read_challenge(&mut ws).await;
        ws.send(make(&ch)).await.unwrap();
        assert_eq!(
            ended(&mut ws).await,
            Ended::Close(4403, String::new()),
            "bad answer {i}"
        );
    }

    // A node-scoped grant with another key: 4403 "entitlement node mismatch".
    let mut spoof = join_with(&relay, acct, "node", &new_key(), &t).await;
    assert_eq!(
        ended(&mut spoof).await,
        Ended::Close(4403, "entitlement node mismatch".into())
    );
    assert_eq!(relay.rooms.member_count(acct, &t), 0);

    // The matching key joins; an account-wide grant joins with any key.
    let mut host = join_with(&relay, acct, "node", &host_key, &t).await;
    ping(&mut host).await;
    let phone = join(&relay, acct, "wide", &t).await;
    assert_eq!(relay.rooms.member_count(acct, &t), 2);
    drop((host, phone));
    relay.settled().await;
}

#[tokio::test]
async fn p3d_auth_timeout_drops_the_socket_without_a_close_frame() {
    let mut host = FakeHost::new();
    host.limits.auth_timeout = Duration::from_millis(200);
    let relay = start(gate_with(&[("tok", FakeGrant::account(ACCT))]), host).await;
    let mut ws = dial(&relay, ACCT, Some("tok")).await.unwrap();
    let started = tokio::time::Instant::now();
    let _ = read_challenge(&mut ws).await;
    assert_eq!(ended(&mut ws).await, Ended::Dropped);
    assert!(
        started.elapsed() >= Duration::from_millis(150),
        "dropped after {:?}",
        started.elapsed()
    );
    relay.settled().await;
}

#[tokio::test]
async fn p3d_idle_timeout_drops_a_silent_member() {
    let mut host = FakeHost::new();
    host.limits.idle_timeout = Duration::from_millis(300);
    let relay = start(gate_with(&[("tok", FakeGrant::account(ACCT))]), host).await;
    let mut ws = join(&relay, ACCT, "tok", &tag(1)).await;
    assert_eq!(ended(&mut ws).await, Ended::Dropped);
    relay.settled().await;
}

#[tokio::test]
async fn p3d_kick_closes_matching_members_4403_and_close_ends_every_room() {
    let relay = start(
        gate_with(&[
            ("a", FakeGrant::account("acct_kick_a")),
            ("b", FakeGrant::account("acct_kick_b")),
        ]),
        FakeHost::new(),
    )
    .await;
    let mut a1 = join(&relay, "acct_kick_a", "a", &tag(0x55)).await;
    let mut a2 = join(&relay, "acct_kick_a", "a", &tag(0x56)).await;
    let mut b1 = join(&relay, "acct_kick_b", "b", &tag(0x55)).await;

    assert_eq!(relay.rooms.kick(|g| g.account_id() == "acct_kick_a"), 2);
    assert_eq!(ended(&mut a1).await, Ended::Close(4403, String::new()));
    assert_eq!(ended(&mut a2).await, Ended::Close(4403, String::new()));
    ping(&mut b1).await;
    assert_eq!(relay.rooms.kick(|g| g.account_id() == "acct_nobody"), 0);

    // Close aborts every member and refuses later joins with 1001 going away.
    relay.rooms.close();
    assert_eq!(ended(&mut b1).await, Ended::Dropped);
    let mut late = join_with(&relay, "acct_kick_b", "b", &new_key(), &tag(0x55)).await;
    assert_eq!(ended(&mut late).await, Ended::Close(1001, String::new()));
    relay.settled().await;
}

#[tokio::test]
async fn p3d_entitlement_expiry_closes_live_and_refuses_expired_joins() {
    let gate = FakeGate {
        skew: Duration::from_millis(300),
        ..FakeGate::new()
    };
    let mut live = FakeGrant::account("acct_expiry");
    live.expires_at = NOW_SECS as i64; // expires 300 ms (the skew) after the fake clock's now
    let mut gone = FakeGrant::account("acct_expiry");
    gone.expires_at = NOW_SECS as i64 - 1;
    gate.grant("live", live);
    gate.grant("gone", gone);
    let relay = start(gate, FakeHost::new()).await;

    let mut ws = join(&relay, "acct_expiry", "live", &tag(1)).await;
    let started = tokio::time::Instant::now();
    assert_eq!(ended(&mut ws).await, Ended::Close(4403, String::new()));
    assert!(started.elapsed() < Duration::from_secs(2));

    let mut late = join_with(&relay, "acct_expiry", "gone", &new_key(), &tag(1)).await;
    assert_eq!(ended(&mut late).await, Ended::Close(4403, String::new()));
    relay.settled().await;
}

#[tokio::test]
async fn p3d_quota_refusal_closes_4429() {
    // TestAccountRoomBroadcastEnforcesQuotaForUltraTier: a burst of 2 frames, the third closes 4429.
    let relay = start(
        gate_with(&[("tok", FakeGrant::account("acct_ultra"))]),
        FakeHost::new().with_quota(2),
    )
    .await;
    let mut ws = join(&relay, "acct_ultra", "tok", &tag(0x42)).await;
    for _ in 0..3 {
        if ws.send(bin(&[1, 2, 3, 4, 5, 6, 7, 8])).await.is_err() {
            break;
        }
    }
    assert_eq!(ended(&mut ws).await, Ended::Close(4429, String::new()));
    let quota = relay.host.quota.as_ref().unwrap();
    assert_eq!(quota.rejects.load(Ordering::SeqCst), 1);
    relay.settled().await;
    assert_eq!(quota.attached.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn p3d_meter_cap_closes_4430_on_broadcast_and_on_replay() {
    let relay = start(
        gate_with(&[("tok", FakeGrant::account("acct_cap"))]),
        FakeHost::new().with_meter(100),
    )
    .await;
    let t = tag(3);
    let mut p1 = join(&relay, "acct_cap", "tok", &t).await;
    // Alone in the room, a frame is still charged once (len * max(1, targets)).
    p1.send(bin(&[0; 80])).await.unwrap();
    ping(&mut p1).await;
    let meter = relay.host.meter.clone().unwrap();
    assert_eq!(meter.used.load(Ordering::SeqCst), 80);

    // The replay to a joiner would pass the cap: the joiner closes 4430.
    let mut joiner = join_with(&relay, "acct_cap", "tok", &new_key(), &t).await;
    assert_eq!(ended(&mut joiner).await, Ended::Close(4430, String::new()));

    // A broadcast that would pass the cap closes its sender 4430.
    p1.send(bin(&[0; 30])).await.unwrap();
    assert_eq!(ended(&mut p1).await, Ended::Close(4430, String::new()));
    assert_eq!(meter.used.load(Ordering::SeqCst), 80);
    relay.settled().await;
}

#[tokio::test]
async fn p3d_revocation_between_verification_and_join_closes_4403() {
    // TestRevocationBetweenVerificationAndAccountRoomRegistration over a real socket.
    let relay = start(
        gate_with(&[("tok", FakeGrant::account("acct_race"))]),
        FakeHost::new(),
    )
    .await;
    relay.gate.revoke("acct_race");
    let mut ws = join_with(&relay, "acct_race", "tok", &new_key(), &tag(1)).await;
    assert_eq!(ended(&mut ws).await, Ended::Close(4403, String::new()));
    assert_eq!(relay.rooms.member_count("acct_race", &tag(1)), 0);
    relay.settled().await;
}

#[tokio::test]
async fn p3d_a_member_whose_queue_budget_is_spent_is_dropped() {
    // The budget fits a pong (4 + 128 bytes) but not a 1000-byte frame: the receiver is aborted, the sender stays.
    let mut host = FakeHost::new();
    host.budget = std::sync::Arc::new(FakeBudget {
        queued: Default::default(),
        max: 500,
        refused: Default::default(),
    });
    let relay = start(gate_with(&[("tok", FakeGrant::account(ACCT))]), host).await;
    let mut slow = join(&relay, ACCT, "tok", &tag(9)).await;
    let mut sender = join(&relay, ACCT, "tok", &tag(9)).await;
    sender.send(bin(&[5; 1000])).await.unwrap();
    assert_eq!(ended(&mut slow).await, Ended::Dropped);
    ping(&mut sender).await;
    assert!(relay.host.budget.refused.load(Ordering::SeqCst) >= 1);
    drop(sender);
    relay.settled().await;
}

#[tokio::test]
async fn p3d_peer_close_is_answered_and_releases_everything() {
    let relay = start(
        gate_with(&[("tok", FakeGrant::account(ACCT))]),
        FakeHost::new().with_meter(1 << 20).with_quota(10),
    )
    .await;
    let mut ws = join(&relay, ACCT, "tok", &tag(2)).await;
    ws.send(Message::Close(Some(
        tokio_tungstenite::tungstenite::protocol::CloseFrame {
            code: 1000.into(),
            reason: "bye".into(),
        },
    )))
    .await
    .unwrap();
    assert_eq!(ended(&mut ws).await, Ended::Close(1000, "bye".into()));
    relay.settled().await;
    assert_eq!(
        relay
            .host
            .meter
            .as_ref()
            .unwrap()
            .attached
            .load(Ordering::SeqCst),
        0
    );
    assert_eq!(
        relay
            .host
            .quota
            .as_ref()
            .unwrap()
            .attached
            .load(Ordering::SeqCst),
        0
    );
}

/// The core's meter and quota ports and the revocation kick see every policy field of the member's entitlement
/// (jti, cap, rate, issue time, unmetered, control allowance), so P3-A and P3-C can apply Go's rules
/// (`accountroom.go:206-231`, `relayserver.go:1113-1145`) through them.
#[tokio::test]
async fn p3d_the_grant_reaches_the_meter_quota_and_kick_whole() {
    let mut g = FakeGrant::account("acct_policy");
    g.policy = GrantPolicy {
        jti: "jti-1".into(),
        cap_bytes: 7 << 20,
        rate: 1234.0,
        issued_at: 1_899_999_000,
        unmetered: true,
        control_rate: 64.0,
        control_burst: 4096.0,
    };
    let relay = start(gate_with(&[("p", g.clone())]), FakeHost::new()).await;
    let mut m = join(&relay, "acct_policy", "p", &tag(0x11)).await;
    ping(&mut m).await;
    let seen = relay.host.attached.lock().unwrap().clone();
    assert_eq!(
        seen,
        vec![
            ("meter", "acct_policy".to_owned(), g.policy.clone()),
            ("quota", "acct_policy".to_owned(), g.policy.clone()),
        ]
    );
    assert_eq!(relay.rooms.kick(|x| x.jti() == "jti-2"), 0);
    assert_eq!(
        relay
            .rooms
            .kick(|x| x.jti() == "jti-1" && x.issued_at() < 1_900_000_000),
        1
    );
    assert_eq!(ended(&mut m).await, Ended::Close(4403, String::new()));
    relay.settled().await;
}
