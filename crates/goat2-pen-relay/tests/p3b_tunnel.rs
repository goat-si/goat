//! Lane P3-B: the tunnel paths (`goat2_pen_relay::tunnel`) through a room that behaves as Go's
//! (`p3b_support::ModelRoom`), scenario by scenario as `pen/internal/relayserver/quota_tunnel_scale_internal_test.go`
//! drives the Go relay, plus each branch of `tunnel.go` and the tunnel branches of `relayserver.go`. Every step also
//! checks the room's reservation invariants (one CLOSE reserved per open stream on the tunnel and on the uplink, none
//! once closed), Go's `Queued() == 0` after teardown.

mod p3b_support;

use std::path::Path;
use std::time::Duration;

use goat2_pen_proto::wire::MuxFrame;
use goat2_pen_proto::wire::close_code::{
    CAPS, NOT_ADMITTED, OFFLINE, OVER_CAP, RELAY_AUTH, RELAY_PROTOCOL, TIMEOUT,
};
use goat2_pen_relay::contract::{RELAY_HEADROOM, SOCKET_WINDOW};
use goat2_pen_relay::hooks::Role;
use goat2_pen_relay::room::RoomConfig;
use goat2_pen_relay::tunnel::{self, EndedBy, Inbound, TunnelConfig, frame};
use p3b_support::{Ev, ModelRoom};

fn cfg() -> TunnelConfig {
    TunnelConfig {
        enable_v2: true,
        ..TunnelConfig::default()
    }
}

fn data(sid: u32, b: &[u8]) -> Ev {
    Ev::Data(sid, b.to_vec())
}

/// `TestV2TunnelMultiplexingLifecycleAndTeardown`.
#[test]
fn p3b_lifecycle_maps_sids_both_ways_and_tears_down_without_leaks() {
    let mut rm = ModelRoom::new(cfg(), RoomConfig::default());
    let t = rm.open_tunnel("10.0.0.1");
    assert!(rm.tunnels[t].registered && rm.tunnels[t].armed);
    for csid in [10, 20, 30] {
        rm.open(t, csid);
    }
    assert_eq!(rm.take_uplink(), [Ev::Open(1), Ev::Open(2), Ev::Open(3)]);
    assert!(rm.take_tunnel(t).is_empty());

    for (csid, rsid) in [(10, 1), (20, 2), (30, 3)] {
        rm.node_data(rsid, format!("hello-{csid}").as_bytes());
    }
    assert_eq!(
        rm.take_tunnel(t),
        [
            data(10, b"hello-10"),
            data(20, b"hello-20"),
            data(30, b"hello-30")
        ]
    );
    assert_eq!(rm.tunnels[t].sent, 3 * (5 + 8));

    rm.data(t, 10, b"from-10");
    rm.data(t, 20, b"from-20");
    assert_eq!(rm.take_uplink(), [data(1, b"from-10"), data(2, b"from-20")]);

    // The client closes only stream 10: the uplink hears 4000 for its room SID, nothing goes back to the tunnel.
    rm.close(t, 10, 4000);
    assert_eq!(rm.take_uplink(), [Ev::Close(1, 4000)]);
    assert!(rm.take_tunnel(t).is_empty());
    assert_eq!(rm.session(1).ended, Some((EndedBy::Client, 4000)));

    // The node closes only stream 20: the tunnel hears 4001 for its client SID, the uplink hears nothing back.
    rm.node_close(2, 4001);
    assert_eq!(rm.take_tunnel(t), [Ev::Close(20, 4001)]);
    assert!(rm.take_uplink().is_empty());
    assert_eq!(rm.session(2).ended, Some((EndedBy::Node, 4001)));

    rm.data(t, 30, b"still-alive");
    assert_eq!(rm.take_uplink(), [data(3, b"still-alive")]);

    // The client closes the tunnel: its last stream closes toward the uplink with the client's code.
    rm.take_ends();
    rm.tunnel_gone(t, 1000);
    assert_eq!(rm.take_uplink(), [Ev::Close(3, 1000)]);
    assert_eq!(rm.take_tunnel(t), [Ev::Closed(1000)]);
    assert_eq!(rm.session(3).ended, Some((EndedBy::Client, 1000)));
    assert_eq!(rm.take_ends(), [(Role::Client, 1000), (Role::Tunnel, 1000)]);

    // A second tunnel with two streams, then the uplink drops: the tunnel closes 4404 and nothing more is queued.
    let t2 = rm.open_tunnel("10.0.0.1");
    rm.open(t2, 100);
    rm.open(t2, 200);
    assert_eq!(rm.take_uplink(), [Ev::Open(4), Ev::Open(5)]);
    rm.drop_uplink();
    assert_eq!(rm.take_tunnel(t2), [Ev::Closed(OFFLINE)]);
    assert!(rm.take_uplink().is_empty());
    assert_eq!(rm.session(4).ended, Some((EndedBy::Uplink, OFFLINE)));
    assert_eq!(rm.session(5).ended, Some((EndedBy::Uplink, OFFLINE)));
    assert_eq!(rm.live_sessions(), 0);
    assert!(rm.sessions.iter().all(|s| s.tally_finished));
}

/// The 4402 cases of `TestV2TunnelProtocolErrorsCapsQuotasAndMetering`, and every frame `onTunnelFrame` refuses.
#[test]
fn p3b_protocol_errors_close_4402_and_tell_the_uplink() {
    let mut rm = ModelRoom::new(cfg(), RoomConfig::default());
    let t = rm.open_tunnel("10.0.0.1");
    rm.open(t, 7);
    assert_eq!(rm.take_uplink(), [Ev::Open(1)]);
    rm.open(t, 7);
    assert_eq!(rm.take_tunnel(t), [Ev::Closed(RELAY_PROTOCOL)]);
    assert_eq!(rm.take_uplink(), [Ev::Close(1, RELAY_PROTOCOL)]);
    assert_eq!(rm.session(1).ended, Some((EndedBy::Relay, RELAY_PROTOCOL)));
    // A closed tunnel reads nothing more.
    rm.open(t, 8);
    assert!(rm.take_uplink().is_empty() && rm.take_tunnel(t).is_empty());

    let bad: [&[u8]; 8] = [
        &[1, 2],
        &[1, 0, 0, 0, 0],
        &[1, 9, 0, 0, 0, 0xaa],
        &[3, 1, 0, 0, 0, 1],
        &[3, 1, 0, 0, 0, 1, 2, 3],
        &[4, 1, 0, 0, 0],
        &[7, 1, 0, 0, 0],
        &[9, 1, 0, 0, 0],
    ];
    for (i, b) in bad.into_iter().enumerate() {
        let t = rm.open_tunnel("10.0.0.1");
        rm.open(t, 1);
        let [Ev::Open(rsid)] = rm.take_uplink()[..] else {
            panic!("case {i}: one OPEN")
        };
        rm.frame(t, b);
        assert_eq!(rm.take_tunnel(t), [Ev::Closed(RELAY_PROTOCOL)], "case {i}");
        assert_eq!(
            rm.take_uplink(),
            [Ev::Close(rsid, RELAY_PROTOCOL)],
            "case {i}"
        );
    }
}

#[test]
fn p3b_data_and_close_for_unknown_sids_are_ignored() {
    let mut rm = ModelRoom::new(cfg(), RoomConfig::default());
    let t = rm.open_tunnel("10.0.0.1");
    rm.data(t, 5, b"nobody");
    rm.close(t, 5, 4000);
    rm.node_data(99, b"nobody");
    rm.node_close(99, 4000);
    assert!(rm.take_uplink().is_empty() && rm.take_tunnel(t).is_empty());
    rm.open(t, 5);
    assert_eq!(rm.take_uplink(), [Ev::Open(1)]);
    assert!(!rm.tunnels[t].closed);
}

/// The stream cap of `TestV2TunnelProtocolErrorsCapsQuotasAndMetering`: a third stream past `MaxTunnelStreams=2`
/// is refused alone with a logical CLOSE 4429 while the tunnel stays up.
#[test]
fn p3b_stream_cap_refuses_one_stream_and_keeps_the_tunnel() {
    let mut rm = ModelRoom::new(
        TunnelConfig {
            max_streams: 2,
            ..cfg()
        },
        RoomConfig::default(),
    );
    let t = rm.open_tunnel("10.0.0.1");
    rm.open(t, 1);
    rm.open(t, 2);
    assert_eq!(rm.take_uplink(), [Ev::Open(1), Ev::Open(2)]);
    rm.take_ends();
    rm.open(t, 3);
    assert_eq!(rm.take_tunnel(t), [Ev::Close(3, CAPS)]);
    assert!(rm.take_uplink().is_empty());
    assert_eq!(rm.take_ends(), [(Role::Client, CAPS)]);
    assert!(!rm.tunnels[t].closed);
    // The refused SID was never a stream: it may open once a slot is free.
    rm.close(t, 1, 1000);
    rm.open(t, 3);
    assert_eq!(rm.take_uplink(), [Ev::Close(1, 1000), Ev::Open(3)]);
}

/// `TestV2TunnelRejectBucketDecaysAndSparesNodePromotionRejections`, step by step.
#[test]
fn p3b_reject_bucket_decays_and_spares_node_promotion_rejections() {
    let mut rm = ModelRoom::new(
        TunnelConfig {
            max_streams: 2,
            max_rejected_opens: 3,
            ..cfg()
        },
        RoomConfig {
            max_active_per_node: 1,
            ..RoomConfig::default()
        },
    );
    let t = rm.open_tunnel("10.0.0.1");
    rm.open(t, 1);
    assert_eq!(rm.take_uplink(), [Ev::Open(1)]);
    rm.node_data(1, &[0; 16]);
    assert_eq!(rm.take_tunnel(t), [data(1, &[0; 16])]);

    // Ten node-side promotion refusals, far past the reject burst, never touch the tunnel's bucket.
    for csid in 10..20 {
        rm.open(t, csid);
        let [Ev::Open(up)] = rm.take_uplink()[..] else {
            panic!("an OPEN for {csid}")
        };
        rm.node_data(up, &[0; 8]);
        assert_eq!(rm.take_tunnel(t), [Ev::Close(csid, CAPS)], "{csid}");
        assert_eq!(rm.take_uplink(), [Ev::Close(up, CAPS)], "{csid}");
    }
    rm.data(t, 1, b"alive");
    assert_eq!(rm.take_uplink(), [data(1, b"alive")]);

    // A second (pending) stream fills MaxTunnelStreams; three refusals drain the burst of three.
    rm.open(t, 2);
    let [Ev::Open(up2)] = rm.take_uplink()[..] else {
        panic!("an OPEN for 2")
    };
    for csid in 30..33 {
        rm.open(t, csid);
        assert_eq!(rm.take_tunnel(t), [Ev::Close(csid, CAPS)], "{csid}");
    }
    assert_eq!(rm.tunnels[t].state.reject_tokens(), 0.0);

    // Five seconds refill the bucket to its burst (1/s, at most 3): three more spread-out refusals pass.
    rm.now += Duration::from_secs(5);
    for csid in 40..43 {
        rm.open(t, csid);
        assert_eq!(rm.take_tunnel(t), [Ev::Close(csid, CAPS)], "{csid}");
    }
    // One more at once closes the tunnel 4429, and the uplink hears 4429 for both open streams.
    rm.open(t, 43);
    assert_eq!(rm.take_tunnel(t), [Ev::Closed(CAPS)]);
    assert_eq!(rm.take_uplink(), [Ev::Close(1, CAPS), Ev::Close(up2, CAPS)]);
    assert_eq!(rm.session(1).ended, Some((EndedBy::Relay, CAPS)));
}

/// `allowTunnelOpen`: past the OPEN bucket the tunnel closes 4429; the bucket refills at its rate.
#[test]
fn p3b_open_rate_past_the_burst_closes_the_tunnel_4429() {
    let mut rm = ModelRoom::new(
        TunnelConfig {
            opens_per_sec: 2.0,
            open_burst: 3.0,
            ..cfg()
        },
        RoomConfig::default(),
    );
    let t = rm.open_tunnel("10.0.0.1");
    for csid in 1..=3 {
        rm.open(t, csid);
    }
    rm.now += Duration::from_millis(500);
    rm.open(t, 4);
    assert_eq!(
        rm.take_uplink(),
        [Ev::Open(1), Ev::Open(2), Ev::Open(3), Ev::Open(4)]
    );
    rm.open(t, 5);
    assert_eq!(rm.take_tunnel(t), [Ev::Closed(CAPS)]);
    assert_eq!(
        rm.take_uplink(),
        [
            Ev::Close(1, CAPS),
            Ev::Close(2, CAPS),
            Ev::Close(3, CAPS),
            Ev::Close(4, CAPS)
        ]
    );
}

#[test]
fn p3b_default_open_burst_is_128_at_64_per_second() {
    let mut rm = ModelRoom::new(cfg(), RoomConfig::default());
    let t = rm.open_tunnel("10.0.0.1");
    for csid in 1..=128 {
        rm.open(t, csid);
        // Answer each stream so the per-node pending cap (128) is not what refuses the next.
        rm.node_data(csid, b"x");
    }
    assert!(!rm.tunnels[t].closed);
    rm.now += Duration::from_micros(15_625);
    rm.open(t, 129);
    rm.node_data(129, b"x");
    assert!(!rm.tunnels[t].closed, "1/64 s refills one OPEN");
    rm.open(t, 130);
    assert!(rm.tunnels[t].closed);
    assert_eq!(rm.tunnels[t].out.last(), Some(&Ev::Closed(CAPS)));
}

/// The CLOSE reservation check (`tunnel.go:156-159`): what the tunnel's client has not acknowledged plus the CLOSE
/// frames already owed may not pass `SocketWindow + RelayHeadroom`, and the queue's budget must take one more.
#[test]
fn p3b_close_reservation_window_and_budget_close_the_tunnel_4429() {
    let limit = (SOCKET_WINDOW + RELAY_HEADROOM) as u64;
    let mut rm = ModelRoom::new(cfg(), RoomConfig::default());
    let t = rm.open_tunnel("10.0.0.1");
    rm.open(t, 1);
    // One stream owes 7 bytes; a second fits exactly at the limit.
    rm.tunnels[t].sent = limit - 2 * 7;
    rm.open(t, 2);
    assert_eq!(rm.take_uplink(), [Ev::Open(1), Ev::Open(2)]);
    rm.tunnels[t].sent += 1;
    rm.open(t, 3);
    assert_eq!(rm.take_tunnel(t), [Ev::Closed(CAPS)]);
    assert_eq!(rm.take_uplink(), [Ev::Close(1, CAPS), Ev::Close(2, CAPS)]);

    let t = rm.open_tunnel("10.0.0.1");
    rm.tunnels[t].budget = 1;
    rm.open(t, 1);
    assert_eq!(rm.take_uplink(), [Ev::Open(3)]);
    rm.open(t, 2);
    assert_eq!(rm.take_tunnel(t), [Ev::Closed(CAPS)]);
    assert_eq!(rm.take_uplink(), [Ev::Close(3, CAPS)]);
}

/// `admit` refuses a metered stream with the account's code; a control tunnel's streams are admitted as control.
#[test]
fn p3b_admission_and_uplink_refusals_refuse_one_stream() {
    let mut rm = ModelRoom::new(cfg(), RoomConfig::default());
    let t = rm.open_tunnel("10.0.0.1");
    rm.admit = Err(OVER_CAP);
    rm.open(t, 1);
    assert_eq!(rm.take_tunnel(t), [Ev::Close(1, OVER_CAP)]);
    assert_eq!(rm.take_ends(), [(Role::Client, OVER_CAP)]);
    let (ctl, ok) = rm.add_tunnel(ModelRoom::sock("10.0.0.1", true));
    assert!(ok);
    rm.open(ctl, 1);
    assert_eq!(rm.take_uplink(), [Ev::Open(1)]);
    assert_eq!(rm.admitted_control, [false, true]);
    assert!(rm.session(1).control);

    rm.admit = Ok(());
    rm.uplink_refuses = true;
    rm.open(t, 2);
    assert_eq!(rm.take_tunnel(t), [Ev::Close(2, CAPS)]);
    assert!(rm.take_uplink().is_empty());
    assert!(!rm.tunnels[t].closed);
}

/// `makePendingRoomFor` evicting the opening tunnel's own pending streams spends its rejected-open bucket; once the
/// bucket is empty both reservations go back and the tunnel closes 4429.
#[test]
fn p3b_own_pending_evictions_spend_the_reject_bucket() {
    let mut rm = ModelRoom::new(
        TunnelConfig {
            max_rejected_opens: 1,
            ..cfg()
        },
        RoomConfig {
            max_pending_per_node: 2,
            ..RoomConfig::default()
        },
    );
    let t = rm.open_tunnel("10.0.0.1");
    rm.open(t, 1);
    rm.open(t, 2);
    assert_eq!(rm.take_uplink(), [Ev::Open(1), Ev::Open(2)]);
    rm.open(t, 3);
    assert_eq!(rm.take_tunnel(t), [Ev::Close(1, CAPS)]);
    assert_eq!(rm.take_uplink(), [Ev::Close(1, CAPS), Ev::Open(3)]);
    rm.open(t, 4);
    assert_eq!(rm.take_tunnel(t), [Ev::Close(2, CAPS), Ev::Closed(CAPS)]);
    assert_eq!(rm.take_uplink(), [Ev::Close(2, CAPS), Ev::Close(3, CAPS)]);
    assert_eq!(rm.live_sessions(), 0);
}

/// Evicting another source's pending stream costs the opening tunnel nothing; on a tie the opener's own source loses
/// (§makePendingRoomFor§: "ip's own on a tie"), and then its own stream is the one evicted.
#[test]
fn p3b_evicting_another_sources_stream_spends_nothing_and_a_tie_evicts_its_own() {
    let mut rm = ModelRoom::new(
        TunnelConfig {
            max_rejected_opens: 1,
            ..cfg()
        },
        RoomConfig {
            max_pending_per_node: 2,
            ..RoomConfig::default()
        },
    );
    let a = rm.open_tunnel("10.0.0.1");
    let b = rm.open_tunnel("10.0.0.2");
    rm.open(a, 1);
    rm.open(a, 2);
    // b's source holds no pending stream, a's holds the most: a's oldest goes.
    rm.open(b, 1);
    assert_eq!(rm.take_tunnel(a), [Ev::Close(1, CAPS)]);
    assert_eq!(rm.tunnels[b].state.reject_tokens(), 0.0, "never touched");
    // One pending stream each: a tie, so b's own oldest goes and its bucket (burst 1) pays for it.
    rm.open(b, 2);
    assert_eq!(rm.take_tunnel(b), [Ev::Close(1, CAPS)]);
    assert!(!rm.tunnels[b].closed);
    // Again a tie with an empty bucket: b closes 4429; a's stream stays.
    rm.open(b, 3);
    assert_eq!(rm.take_tunnel(b), [Ev::Close(2, CAPS), Ev::Closed(CAPS)]);
    assert_eq!(
        rm.take_uplink(),
        [
            Ev::Open(1),
            Ev::Open(2),
            Ev::Close(1, CAPS),
            Ev::Open(3),
            Ev::Close(3, CAPS),
            Ev::Open(4),
            Ev::Close(4, CAPS),
        ]
    );
    assert!(!rm.tunnels[a].closed);
    assert_eq!(rm.live_sessions(), 1);
}

/// A client's CLOSE: the stream ends with `sendable(code)`, the uplink hears the code when it is in 1000-4999, and
/// the session records the client's own code.
#[test]
fn p3b_client_close_codes_reach_the_uplink_as_go_maps_them() {
    let mut rm = ModelRoom::new(cfg(), RoomConfig::default());
    let t = rm.open_tunnel("10.0.0.1");
    let cases = [
        (999, 1000),
        (1001, 1001),
        (1006, 1006),
        (3000, 3000),
        (4999, 4999),
        (5000, 1000),
    ];
    for (i, _) in cases.iter().enumerate() {
        rm.open(t, i as u32 + 1);
    }
    rm.take_uplink();
    rm.take_ends();
    for (i, (code, up)) in cases.into_iter().enumerate() {
        let csid = i as u32 + 1;
        rm.close(t, csid, code);
        assert_eq!(rm.take_uplink(), [Ev::Close(csid, up)], "{code}");
        assert_eq!(
            rm.take_ends(),
            [(Role::Client, frame::sendable(code))],
            "{code}"
        );
        assert_eq!(rm.session(csid).ended, Some((EndedBy::Client, code)));
    }
    assert!(rm.take_tunnel(t).is_empty());
    assert!(!rm.tunnels[t].closed);
}

/// `peerGone` for a tunnel: an aborted connection (1006) ends the streams 1000 and tells the uplink 1006.
#[test]
fn p3b_tunnel_going_away_ends_its_streams_with_the_clients_code() {
    for (code, local, up) in [(1006, 1000, 1006), (4000, 4000, 4000), (5001, 1000, 1000)] {
        let mut rm = ModelRoom::new(cfg(), RoomConfig::default());
        let t = rm.open_tunnel("10.0.0.1");
        rm.open(t, 1);
        rm.open(t, 2);
        rm.take_uplink();
        rm.take_ends();
        rm.tunnel_gone(t, code);
        assert_eq!(
            rm.take_uplink(),
            [Ev::Close(1, up), Ev::Close(2, up)],
            "{code}"
        );
        assert_eq!(rm.take_tunnel(t), [Ev::Closed(local)], "{code}");
        assert_eq!(
            rm.take_ends(),
            [
                (Role::Client, local),
                (Role::Client, local),
                (Role::Tunnel, local)
            ]
        );
        assert_eq!(rm.session(1).ended, Some((EndedBy::Client, local)));
        rm.tunnel_gone(t, code);
        assert!(rm.take_uplink().is_empty() && rm.take_ends().is_empty());
    }
}

/// The tunnel branch of `toClient`: a client that does not read (window) or a queue that refuses ends the stream
/// 4408; an account past its cap (`mayForward`) ends the stream and every metered stream 4430; a charge that reaches
/// the cap queues its frame first, then the over-cap pass ends the metered streams. Control streams are spared.
#[test]
fn p3b_forwarding_to_a_stream_follows_the_window_queue_and_meter() {
    let mut rm = ModelRoom::new(cfg(), RoomConfig::default());
    let t = rm.open_tunnel("10.0.0.1");
    let (ctl, ok) = rm.add_tunnel(ModelRoom::sock("10.0.0.1", true));
    assert!(ok);
    rm.open(t, 1);
    rm.open(t, 2);
    rm.open(ctl, 1);
    assert_eq!(rm.take_uplink(), [Ev::Open(1), Ev::Open(2), Ev::Open(3)]);
    rm.tunnels[t].sent = SOCKET_WINDOW as u64 - 8;
    rm.node_data(1, b"abc");
    assert_eq!(
        rm.take_tunnel(t),
        [data(1, b"abc")],
        "exactly at the window"
    );
    rm.node_data(1, b"d");
    assert_eq!(rm.take_tunnel(t), [Ev::Close(1, TIMEOUT)]);
    assert_eq!(rm.take_uplink(), [Ev::Close(1, TIMEOUT)]);

    rm.tunnels[t].sent = 0;
    rm.forward_allowed = false;
    rm.node_data(2, b"held");
    assert_eq!(rm.take_tunnel(t), [Ev::Close(2, OVER_CAP)]);
    assert_eq!(rm.take_uplink(), [Ev::Close(2, OVER_CAP)]);
    assert!(rm.take_tunnel(ctl).is_empty());

    rm.forward_allowed = true;
    rm.open(t, 3);
    assert_eq!(rm.take_uplink(), [Ev::Open(4)]);
    rm.reach_cap_on_offer = true;
    rm.node_data(4, b"cap");
    assert_eq!(rm.take_tunnel(t), [data(3, b"cap"), Ev::Close(3, OVER_CAP)]);
    assert_eq!(rm.take_uplink(), [Ev::Close(4, OVER_CAP)]);
    assert_eq!(rm.over_cap_finished, 1);
    rm.node_data(3, b"control");
    assert_eq!(rm.take_tunnel(ctl), [data(1, b"control")]);
    assert_eq!(rm.over_cap_finished, 2, "a control stream is spared");

    rm.reach_cap_on_offer = false;
    rm.tunnels[ctl].refuse_offers = true;
    rm.node_data(3, b"full");
    assert_eq!(rm.take_tunnel(ctl), [Ev::Close(1, TIMEOUT)]);
    assert_eq!(rm.take_uplink(), [Ev::Close(3, TIMEOUT)]);
    assert_eq!(rm.live_sessions(), 0);
}

/// `acceptTunnel`: offline 4404, a cross-tenant 4404 from `checkClientAccount`, an expired entitlement 4403.
#[test]
fn p3b_accept_closes_offline_foreign_and_expired_tunnels() {
    let mut rm = ModelRoom::new(cfg(), RoomConfig::default());
    rm.uplink = false;
    let (t, ok) = rm.add_tunnel(ModelRoom::sock("10.0.0.1", false));
    assert!(!ok && rm.tunnels[t].closed && !rm.tunnels[t].registered);
    assert_eq!(rm.take_tunnel(t), [Ev::Closed(OFFLINE)]);
    assert_eq!(rm.take_ends(), [(Role::Tunnel, OFFLINE)]);
    rm.uplink = true;

    let mut foreign = ModelRoom::sock("10.0.0.1", false);
    foreign.account_ok = false;
    let (t, ok) = rm.add_tunnel(foreign);
    assert!(!ok && !rm.tunnels[t].registered);
    assert_eq!(rm.take_tunnel(t), [Ev::Closed(OFFLINE)]);

    let mut expired = ModelRoom::sock("10.0.0.1", false);
    expired.entitlement_ok = false;
    let (t, ok) = rm.add_tunnel(expired);
    assert!(!ok && rm.tunnels[t].closed && !rm.tunnels[t].registered);
    assert_eq!(rm.take_tunnel(t), [Ev::Closed(RELAY_AUTH)]);

    let mut closed = ModelRoom::sock("10.0.0.1", false);
    closed.closed = true;
    let (t, ok) = rm.add_tunnel(closed);
    assert!(!ok && rm.take_tunnel(t).is_empty() && !rm.tunnels[t].registered);
}

/// `openTunnelStream` when the uplink is gone (the room cleared it but this tunnel was not closed yet): 4404, by the
/// uplink, and nothing toward it.
#[test]
fn p3b_open_without_an_uplink_closes_4404() {
    let mut rm = ModelRoom::new(cfg(), RoomConfig::default());
    let t = rm.open_tunnel("10.0.0.1");
    rm.open(t, 1);
    rm.take_uplink();
    rm.uplink = false;
    rm.open(t, 2);
    assert_eq!(rm.take_tunnel(t), [Ev::Closed(OFFLINE)]);
    assert!(rm.take_uplink().is_empty());
    assert_eq!(rm.session(1).ended, Some((EndedBy::Uplink, OFFLINE)));
}

/// A stream's DATA with no uplink ends it as `closeAs(c, 4404, "uplink")` through `onClientData`, telling the tunnel.
#[test]
fn p3b_stream_data_without_an_uplink_ends_the_stream_4404() {
    let mut rm = ModelRoom::new(cfg(), RoomConfig::default());
    let t = rm.open_tunnel("10.0.0.1");
    rm.open(t, 1);
    rm.take_uplink();
    rm.uplink = false;
    rm.data(t, 1, b"late");
    assert_eq!(rm.take_tunnel(t), [Ev::Close(1, OFFLINE)]);
    assert_eq!(rm.session(1).ended, Some((EndedBy::Uplink, OFFLINE)));
    assert!(!rm.tunnels[t].closed);
}

/// A pending stream's deadline, `fail` (a timer or a bad ACK) and `closeSock` on a tunnel.
#[test]
fn p3b_deadline_fail_and_close_sock() {
    let mut rm = ModelRoom::new(cfg(), RoomConfig::default());
    let t = rm.open_tunnel("10.0.0.1");
    rm.open(t, 1);
    rm.open(t, 2);
    rm.take_uplink();
    rm.pending_timeout(1);
    assert_eq!(rm.take_tunnel(t), [Ev::Close(1, TIMEOUT)]);
    assert_eq!(rm.take_uplink(), [Ev::Close(1, TIMEOUT)]);
    tunnel::fail(&mut rm, t, RELAY_PROTOCOL);
    rm.check();
    assert_eq!(rm.take_tunnel(t), [Ev::Closed(RELAY_PROTOCOL)]);
    assert_eq!(rm.take_uplink(), [Ev::Close(2, RELAY_PROTOCOL)]);

    let t = rm.open_tunnel("10.0.0.1");
    rm.open(t, 1);
    rm.take_uplink();
    tunnel::close_sock(&mut rm, t, NOT_ADMITTED);
    rm.check();
    assert_eq!(rm.take_tunnel(t), [Ev::Closed(NOT_ADMITTED)]);
    assert_eq!(rm.take_uplink(), [Ev::Close(3, NOT_ADMITTED)]);
}

/// `Close` with a traffic log marks every open stream ended by the relay with 1001 before the abort; a later code does
/// not replace it.
#[test]
fn p3b_going_away_marks_open_streams_once() {
    let mut rm = ModelRoom::new(cfg(), RoomConfig::default());
    let t = rm.open_tunnel("10.0.0.1");
    rm.open(t, 1);
    rm.open(t, 2);
    rm.close(t, 2, 4000);
    tunnel::note_going_away(&mut rm, t);
    rm.tunnel_gone(t, 1006);
    assert_eq!(
        rm.session(1).ended,
        Some((EndedBy::Relay, tunnel::GOING_AWAY))
    );
    assert_eq!(rm.session(2).ended, Some((EndedBy::Client, 4000)));
}

/// The mux frame vectors the Go and Rust wire codecs share (`pen/conformance-vectors/02-wire-frames.json`): the
/// tunnel decoder agrees with them and with `MuxFrame::decode`.
#[test]
fn p3b_tunnel_decoder_matches_the_conformance_vectors() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../pen/conformance-vectors/02-wire-frames.json");
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let frames = v["muxFrames"].as_array().unwrap();
    let errors = v["muxFrameErrors"].as_array().unwrap();
    assert!(frames.len() >= 5 && errors.len() >= 13);
    for f in frames {
        let b = hex::decode(f["hex"].as_str().unwrap()).unwrap();
        let sid = f["sid"].as_u64().unwrap() as u32;
        let payload = hex::decode(f["payloadHex"].as_str().unwrap()).unwrap();
        let want = match f["type"].as_u64().unwrap() {
            1 => Inbound::Open { client_sid: sid },
            2 => Inbound::Data {
                client_sid: sid,
                payload: &payload,
            },
            3 => Inbound::Close {
                client_sid: sid,
                code: f["closeCode"].as_u64().unwrap() as u16,
            },
            t => panic!("type {t}"),
        };
        assert_eq!(frame::decode(&b), want, "{}", f["name"]);
        assert!(MuxFrame::decode(&b).is_ok());
    }
    for e in errors {
        let b = hex::decode(e["hex"].as_str().unwrap()).unwrap();
        assert_eq!(frame::decode(&b), Inbound::Malformed, "{}", e["name"]);
        assert!(MuxFrame::decode(&b).is_err(), "{}", e["name"]);
    }
}
