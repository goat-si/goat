//! P3-E high-concurrency load, reconnect-storm, and backpressure harness for the Rust Pen relay (`goat2-pen-relay`
//! served through `serve_on` + `Relay`).
//!
//! Proves deterministically on loopback (no external services, no fixed sleeps):
//! 1. 1,000 concurrent rooms simultaneously online + concurrent client sessions exchanging framed traffic, then
//!    draining cleanly back to 0 rooms / 0 sockets / 0 sources / 0 queued / 0 reading.
//! 2. Reconnect storms (concurrent `4409` duplicate-uplink replacements, forced `drop_uplink`, and racing client
//!    opens/aborts) with zero deadlocks, strict disconnect deadlines, healthy final rooms, and clean drain to 0.
//! 3. Slow-reader backpressure & tight memory/budget caps: a stalled slow reader is evicted with close code `4408`
//!    (verified strictly on the uplink's `FRAME_CLOSE` payload through a dedicated persistent reader) while
//!    concurrent healthy sessions deliver 100% of frames under the configured budget ceiling.
//!
//! Process-wide FD-leak soak testing lives in its own isolated integration binary (`tests/relay_soak.rs`) so
//! parallel tests in this binary never perturb `/proc/self/fd` baselines.

mod p3e_support;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::wire;
use goat2_pen_relay::Config;
use goat2_pen_relay::budget::BudgetConfig;
use goat2_pen_relay::contract::Limits;
use goat2_pen_relay::transport::TransportConfig;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use p3e_support::{
    CODE_REPLACED, CODE_SLOW_READER, RawWs, RunningRelay, WAIT, WsFrame, connect_uplink,
    identity_for, wait_for_drain,
};

/// 1,000 concurrent rooms simultaneously online + concurrent client sessions exchanging framed traffic, then
/// draining cleanly to zero across every relay counter.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn p3e_1000_concurrent_rooms_and_sessions_drain_cleanly() {
    const ROOMS: usize = 1_000;
    const ACTIVE_CLIENTS: usize = 200;

    let cfg = Config {
        transport: TransportConfig {
            max_sockets: 4096,
            max_per_ip: 4096,
            max_unauth_per_node: 64,
            ..TransportConfig::default()
        },
        ..Config::default()
    };
    let srv = RunningRelay::start(cfg).await;
    let addr = srv.addr.clone();

    let ids: Vec<Arc<PenIdentity>> = (0..ROOMS as u32)
        .map(|i| Arc::new(identity_for(i)))
        .collect();
    let sem = Arc::new(Semaphore::new(64));
    let mut join = JoinSet::new();
    for (idx, id) in ids.iter().enumerate() {
        let addr = addr.clone();
        let sem = Arc::clone(&sem);
        let id = Arc::clone(id);
        join.spawn(async move {
            let _permit = sem.acquire_owned().await.expect("permit");
            let ws = tokio::time::timeout(WAIT, connect_uplink(&addr, &id))
                .await
                .expect("uplink connect timeout")
                .expect("uplink connect");
            (idx, ws)
        });
    }
    let mut uplinks: Vec<Option<RawWs>> = (0..ROOMS).map(|_| None).collect();
    while let Some(res) = join.join_next().await {
        let (idx, ws) = res.expect("uplink task panic");
        uplinks[idx] = Some(ws);
    }

    assert_eq!(srv.relay.rooms(), ROOMS, "all 1000 rooms must be online");
    assert_eq!(
        srv.relay.sockets(),
        ROOMS,
        "all 1000 uplink sockets must be tracked"
    );

    // Drive ACTIVE_CLIENTS concurrent client<->uplink round trips while all 1,000 rooms remain live.
    let mut roundtrips = JoinSet::new();
    for idx in 0..ACTIVE_CLIENTS {
        let addr = addr.clone();
        let node_id = ids[idx].node_id();
        let mut up = uplinks[idx].take().expect("uplink present");
        let sem = Arc::clone(&sem);
        roundtrips.spawn(async move {
            let _permit = sem.acquire_owned().await.expect("permit");
            let client_task = tokio::spawn(async move {
                let mut cli = RawWs::connect(&addr, &format!("/v1/client/{node_id}"))
                    .await
                    .expect("client connect");
                let mut msg = vec![0x55u8; 64];
                msg[1..5].copy_from_slice(&(idx as u32).to_be_bytes());
                cli.send_binary(&msg).await.expect("client send");
                let reply = match cli.next_frame().await.expect("client read") {
                    WsFrame::Binary(b) => b,
                    other => panic!("expected binary reply for room {idx}, got {other:?}"),
                };
                assert_eq!(reply, msg, "echo payload mismatch on room {idx}");
                let _ = cli.send_close(1000).await;
            });

            // Uplink reads FRAME_OPEN then FRAME_DATA, echoes back FRAME_DATA, then observes FRAME_CLOSE.
            let open_raw = match up.next_frame().await.expect("uplink open") {
                WsFrame::Binary(b) => b,
                other => panic!("expected FRAME_OPEN binary on room {idx}, got {other:?}"),
            };
            let open_f = wire::MuxFrame::decode(&open_raw).expect("decode FRAME_OPEN");
            assert_eq!(open_f.frame_type, wire::FRAME_OPEN);
            let sid = open_f.sid;

            let data_raw = match up.next_frame().await.expect("uplink data") {
                WsFrame::Binary(b) => b,
                other => panic!("expected FRAME_DATA binary on room {idx}, got {other:?}"),
            };
            let data_f = wire::MuxFrame::decode(&data_raw).expect("decode FRAME_DATA");
            assert_eq!(data_f.frame_type, wire::FRAME_DATA);
            assert_eq!(data_f.sid, sid);

            let echo = wire::MuxFrame::data(sid, data_f.payload).encode();
            up.send_binary(&echo).await.expect("uplink echo");

            client_task.await.expect("client task");
            // Drain FRAME_CLOSE so uplink stays synchronized.
            let close_raw = match up.next_frame().await.expect("uplink close") {
                WsFrame::Binary(b) => b,
                other => panic!("expected FRAME_CLOSE binary on room {idx}, got {other:?}"),
            };
            let close_f = wire::MuxFrame::decode(&close_raw).expect("decode FRAME_CLOSE");
            assert_eq!(close_f.frame_type, wire::FRAME_CLOSE);
            assert_eq!(close_f.sid, sid);
            (idx, up)
        });
    }
    while let Some(res) = roundtrips.join_next().await {
        let (idx, up) = res.expect("roundtrip task panic");
        uplinks[idx] = Some(up);
    }

    // Wait briefly for the final client handler's release() to finish decrementing total sockets back to ROOMS.
    let deadline = Instant::now() + WAIT;
    while srv.relay.sockets() != ROOMS && Instant::now() < deadline {
        tokio::task::yield_now().await;
    }
    assert_eq!(srv.relay.rooms(), ROOMS);
    assert_eq!(srv.relay.sockets(), ROOMS);

    // Close all 1,000 uplinks and verify complete drain to 0.
    let mut closers = JoinSet::new();
    for up in uplinks.into_iter().flatten() {
        let mut up = up;
        closers.spawn(async move {
            let _ = up.send_close(1000).await;
            drop(up);
        });
    }
    while let Some(res) = closers.join_next().await {
        res.expect("close task");
    }

    wait_for_drain(&srv.relay).await;
    srv.shutdown().await;
}

/// Reconnect storm: 64 rooms hit with rapid `4409` duplicate-uplink replacements, forced `drop_uplink`, and
/// racing client opens/aborts; every room enforces disconnect deadlines, finishes online, and drains to 0.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn p3e_reconnect_storm_replaces_uplinks_without_deadlock_or_leaks() {
    const ROOMS: usize = 64;
    const REPLACEMENT_WAVES: usize = 4;

    let cfg = Config {
        transport: TransportConfig {
            max_sockets: 4096,
            max_per_ip: 4096,
            max_unauth_per_node: 64,
            ..TransportConfig::default()
        },
        ..Config::default()
    };
    let srv = RunningRelay::start(cfg).await;
    let addr = srv.addr.clone();
    let relay = srv.relay.clone();
    let racing_clients_upgraded = Arc::new(AtomicUsize::new(0));

    let mut storm = JoinSet::new();
    for idx in 0..ROOMS as u32 {
        let addr = addr.clone();
        let relay = relay.clone();
        let racing = Arc::clone(&racing_clients_upgraded);
        let id = identity_for(10_000 + idx);
        storm.spawn(async move {
            let node_id = id.node_id();
            let mut current = connect_uplink(&addr, &id).await.expect("initial uplink");

            for wave in 0..REPLACEMENT_WAVES {
                // Spawn a racing client that connects and sends data during uplink churn.
                let cli_addr = addr.clone();
                let cli_node = node_id.clone();
                let racing_c = Arc::clone(&racing);
                let cli_task = tokio::spawn(async move {
                    let mut cli = RawWs::connect(&cli_addr, &format!("/v1/client/{cli_node}"))
                        .await
                        .expect("racing client WS upgrade");
                    racing_c.fetch_add(1, Ordering::Relaxed);
                    // Sending or closing may race with an uplink drop (4404); either clean send or peer close is valid.
                    let _ = cli.send_binary(&[0x55, wave as u8, 0xAA, 0xBB]).await;
                    let _ = cli.send_close(1000).await;
                });

                if wave % 2 == 0 {
                    // Duplicate uplink replaces current -> old uplink must see 4409.
                    let next = connect_uplink(&addr, &id)
                        .await
                        .expect("replacement uplink");
                    let old_code = tokio::time::timeout(WAIT, async {
                        loop {
                            match current.next_frame().await {
                                Ok(WsFrame::Close(code)) => return code,
                                Ok(_) => continue,
                                Err(_) => return None,
                            }
                        }
                    })
                    .await
                    .expect("old uplink close timeout");
                    assert_eq!(
                        old_code,
                        Some(CODE_REPLACED),
                        "replaced uplink on room {idx} wave {wave} must get 4409"
                    );
                    current = next;
                } else {
                    // Forced drop_uplink must actually close the dropped socket before deadline.
                    assert!(relay.drop_uplink(&node_id), "drop_uplink must find room");
                    tokio::time::timeout(WAIT, async {
                        while current.next_frame().await.is_ok() {}
                    })
                    .await
                    .expect("forced drop_uplink did not disconnect old uplink within deadline");
                    current = connect_uplink(&addr, &id)
                        .await
                        .expect("post-drop reconnect");
                }
                cli_task.await.expect("racing client task panicked");
            }

            // Prove the surviving uplink is healthy and passes a live client round trip.
            let cli_addr = addr.clone();
            let cli_node = node_id.clone();
            let verify_cli = tokio::spawn(async move {
                let mut cli = RawWs::connect(&cli_addr, &format!("/v1/client/{cli_node}"))
                    .await
                    .expect("final client");
                let payload = b"\x55storm-final-ok".to_vec();
                cli.send_binary(&payload).await.expect("final send");
                let got = match cli.next_frame().await.expect("final reply") {
                    WsFrame::Binary(b) => b,
                    other => panic!("expected binary reply, got {other:?}"),
                };
                assert_eq!(got, payload);
                let _ = cli.send_close(1000).await;
            });

            // Skip any leftover frames from earlier racing clients until we see FRAME_DATA with our marker.
            loop {
                let raw = match tokio::time::timeout(WAIT, current.next_frame())
                    .await
                    .expect("final uplink read timeout")
                    .expect("final uplink read")
                {
                    WsFrame::Binary(b) => b,
                    _ => continue,
                };
                if let Ok(f) = wire::MuxFrame::decode(&raw)
                    && f.frame_type == wire::FRAME_DATA
                    && f.payload == b"\x55storm-final-ok"
                {
                    let reply = wire::MuxFrame::data(f.sid, f.payload).encode();
                    current.send_binary(&reply).await.expect("final echo");
                    break;
                }
            }
            verify_cli.await.expect("final client join");
            let _ = current.send_close(1000).await;
        });
    }

    while let Some(res) = storm.join_next().await {
        res.expect("storm worker panic");
    }
    assert_eq!(
        racing_clients_upgraded.load(Ordering::Relaxed),
        ROOMS * REPLACEMENT_WAVES,
        "every racing client must upgrade and exercise the reconnect race"
    );

    wait_for_drain(&srv.relay).await;
    srv.shutdown().await;
}

/// Slow-reader backpressure & tight budget caps: a stalled slow client is evicted with `4408` (asserted strictly
/// from the uplink's `FRAME_CLOSE` payload over a persistent reader task with zero read cancellation) while a
/// concurrent healthy session delivers 100% of frames under the configured budget ceiling.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn p3e_slow_reader_backpressure_and_budget_caps_isolate_healthy_sessions() {
    const MAX_QUEUED: usize = 512 * 1024;
    const MAX_PER_SOURCE: usize = 256 * 1024;

    let cfg = Config {
        limits: Limits {
            write_timeout: Duration::from_secs(2),
            ..Limits::default()
        },
        budget: BudgetConfig {
            max_queued: MAX_QUEUED,
            max_queued_per_source: MAX_PER_SOURCE,
            max_reading: 256 * 1024,
        },
        ..Config::default()
    };
    let srv = RunningRelay::start(cfg).await;
    let addr = srv.addr.clone();

    // 1. Bring up a healthy room and a slow-reader room.
    let slow_id = identity_for(20_001);
    let healthy_id = identity_for(20_002);
    let mut slow_up = connect_uplink(&addr, &slow_id).await.expect("slow uplink");
    let mut healthy_up = connect_uplink(&addr, &healthy_id)
        .await
        .expect("healthy uplink");

    let mut slow_cli = RawWs::connect(&addr, &format!("/v1/client/{}", slow_id.node_id()))
        .await
        .expect("slow client");
    slow_cli
        .send_binary(&[0x55, 1, 2, 3])
        .await
        .expect("slow open");

    let mut healthy_cli = RawWs::connect(&addr, &format!("/v1/client/{}", healthy_id.node_id()))
        .await
        .expect("healthy client");
    healthy_cli
        .send_binary(&[0x55, 9, 8, 7])
        .await
        .expect("healthy open");

    // Read FRAME_OPEN + FRAME_DATA on both uplinks to obtain session IDs.
    let slow_sid = {
        let open = match slow_up.next_frame().await.expect("slow open") {
            WsFrame::Binary(b) => b,
            other => panic!("unexpected {other:?}"),
        };
        let f = wire::MuxFrame::decode(&open).expect("decode");
        assert_eq!(f.frame_type, wire::FRAME_OPEN);
        let _ = slow_up.next_frame().await.expect("slow data");
        f.sid
    };
    let healthy_sid = {
        let open = match healthy_up.next_frame().await.expect("healthy open") {
            WsFrame::Binary(b) => b,
            other => panic!("unexpected {other:?}"),
        };
        let f = wire::MuxFrame::decode(&open).expect("decode");
        assert_eq!(f.frame_type, wire::FRAME_OPEN);
        let _ = healthy_up.next_frame().await.expect("healthy data");
        f.sid
    };

    // 2. Split `slow_up` into persistent read/write halves so `FRAME_CLOSE` is read without ever cancelling a
    //    partially parsed WebSocket frame.
    let (mut slow_up_read, mut slow_up_write) = slow_up.into_split();
    let close_reader = tokio::spawn(async move {
        loop {
            match slow_up_read.next_frame().await.expect("slow_up read") {
                WsFrame::Binary(raw) => {
                    if let Ok(f) = wire::MuxFrame::decode(&raw)
                        && f.frame_type == wire::FRAME_CLOSE
                        && f.sid == slow_sid
                    {
                        assert_eq!(
                            f.payload.len(),
                            2,
                            "FRAME_CLOSE payload must be 2-byte close code"
                        );
                        return u16::from_le_bytes([f.payload[0], f.payload[1]]);
                    }
                }
                _ => continue,
            }
        }
    });

    // 3. Concurrently stream 64 messages on the healthy room while flooding the stalled slow_cli.
    let relay_watch = srv.relay.clone();
    let healthy_task = tokio::spawn(async move {
        for seq in 0u32..64 {
            let mut body = vec![0x66u8; 1024];
            body[1..5].copy_from_slice(&seq.to_be_bytes());
            let frame = wire::MuxFrame::data(healthy_sid, body.clone()).encode();
            healthy_up.send_binary(&frame).await.expect("healthy send");
            let got = match tokio::time::timeout(WAIT, healthy_cli.next_frame())
                .await
                .expect("healthy read timeout")
                .expect("healthy read")
            {
                WsFrame::Binary(b) => b,
                other => panic!("healthy client unexpected frame {other:?}"),
            };
            assert_eq!(got, body, "healthy payload mismatch at seq {seq}");
        }
        (healthy_up, healthy_cli)
    });

    let chunk = vec![0x77u8; 16 * 1024];
    let flood_frame = wire::MuxFrame::data(slow_sid, chunk).encode();
    let mut peak_queued: i64 = 0;
    for _ in 0..512 {
        peak_queued = peak_queued.max(relay_watch.queued());
        assert!(
            relay_watch.queued() <= MAX_QUEUED as i64,
            "queued {} exceeded MAX_QUEUED {}",
            relay_watch.queued(),
            MAX_QUEUED
        );
        if close_reader.is_finished() {
            break;
        }
        if slow_up_write.send_binary(&flood_frame).await.is_err() {
            break;
        }
        tokio::task::yield_now().await;
    }

    let uplink_close_code = tokio::time::timeout(WAIT, close_reader)
        .await
        .expect("slow client must be evicted and report FRAME_CLOSE to uplink")
        .expect("close reader panicked");
    assert_eq!(
        uplink_close_code, CODE_SLOW_READER,
        "uplink FRAME_CLOSE code for stalled slow reader must strictly equal 4408"
    );

    // Drain slow_cli's buffered TCP stream: either an explicit 4408 close frame arrives or the server reset the
    // stalled TCP socket after `write_timeout` / queue eviction (if a close frame arrived, it MUST be 4408).
    let slow_close_code = tokio::time::timeout(WAIT, async {
        loop {
            match slow_cli.next_frame().await {
                Ok(WsFrame::Close(code)) => return code,
                Ok(_) => continue,
                Err(_) => return None,
            }
        }
    })
    .await
    .expect("slow_cli close drain");
    if let Some(code) = slow_close_code {
        assert_eq!(
            code, CODE_SLOW_READER,
            "slow reader close code must be 4408 when close frame arrives"
        );
    }
    assert!(
        peak_queued <= MAX_QUEUED as i64,
        "peak queued {peak_queued} exceeded MAX_QUEUED {MAX_QUEUED}"
    );

    let (mut healthy_up, mut healthy_cli) = healthy_task.await.expect("healthy session task");
    let _ = healthy_cli.send_close(1000).await;
    let _ = healthy_up.send_close(1000).await;
    let _ = slow_up_write.send_close(1000).await;
    drop(slow_cli);
    drop(healthy_cli);
    drop(healthy_up);
    drop(slow_up_write);

    wait_for_drain(&srv.relay).await;
    assert_eq!(srv.relay.queued(), 0);
    assert_eq!(srv.relay.reading(), 0);
    srv.shutdown().await;
}
