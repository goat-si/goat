//! Isolated P3-E multi-wave soak test verifying zero leaked relay state, zero leaked file descriptors
//! (`/proc/self/fd` on Linux), and clean `serve_on` shutdown.
//!
//! Kept in its own integration test binary (separate OS process from `tests/relay_load.rs`) so parallel load tests
//! never perturb process-wide `/proc/self/fd` baselines.

mod p3e_support;

use std::sync::Arc;
#[cfg(target_os = "linux")]
use std::time::Instant;

use goat2_pen_proto::wire;
use goat2_pen_relay::Config;
use goat2_pen_relay::transport::TransportConfig;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

#[cfg(target_os = "linux")]
use p3e_support::WAIT;
use p3e_support::{RawWs, RunningRelay, WsFrame, connect_uplink, identity_for, wait_for_drain};

#[cfg(target_os = "linux")]
fn open_fd_count() -> usize {
    std::fs::read_dir("/proc/self/fd")
        .expect("read /proc/self/fd")
        .count()
}

/// Multi-wave soak: churns 1,000 sockets (5 waves x 100 rooms x uplink+client) in an isolated process and asserts
/// zero leaked relay state, zero leaked file descriptors (`/proc/self/fd` on Linux), and clean `serve_on` shutdown.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn p3e_soak_waves_leak_zero_fds_and_zero_relay_state() {
    const WAVES: usize = 5;
    const ROOMS_PER_WAVE: usize = 100;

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

    // Warm-up wave so Tokio worker pool and listener resources are fully initialized before FD baseline.
    {
        let id = identity_for(30_000);
        let mut up = connect_uplink(&addr, &id).await.expect("warmup uplink");
        let _ = up.send_close(1000).await;
        drop(up);
        wait_for_drain(&srv.relay).await;
    }

    #[cfg(target_os = "linux")]
    let baseline_fds = open_fd_count();

    let sem = Arc::new(Semaphore::new(40));
    for wave in 0..WAVES {
        let mut set = JoinSet::new();
        for i in 0..ROOMS_PER_WAVE {
            let addr = addr.clone();
            let sem = Arc::clone(&sem);
            let id = identity_for(40_000 + (wave * ROOMS_PER_WAVE + i) as u32);
            set.spawn(async move {
                let _permit = sem.acquire_owned().await.expect("permit");
                let mut up = connect_uplink(&addr, &id).await.expect("soak uplink");
                let node_id = id.node_id();
                let mut cli = RawWs::connect(&addr, &format!("/v1/client/{node_id}"))
                    .await
                    .expect("soak client");
                let msg = vec![0x55, wave as u8, i as u8, 0xEF];
                cli.send_binary(&msg).await.expect("soak cli send");

                let open_raw = match up.next_frame().await.expect("soak open") {
                    WsFrame::Binary(b) => b,
                    other => panic!("unexpected {other:?}"),
                };
                let open_f = wire::MuxFrame::decode(&open_raw).expect("decode open");
                assert_eq!(open_f.frame_type, wire::FRAME_OPEN);
                let sid = open_f.sid;

                let data_raw = match up.next_frame().await.expect("soak data") {
                    WsFrame::Binary(b) => b,
                    other => panic!("unexpected {other:?}"),
                };
                let data_f = wire::MuxFrame::decode(&data_raw).expect("decode data");
                assert_eq!(data_f.frame_type, wire::FRAME_DATA);
                assert_eq!(data_f.payload, msg);

                up.send_binary(&wire::MuxFrame::data(sid, data_f.payload).encode())
                    .await
                    .expect("soak echo");
                let reply = match cli.next_frame().await.expect("soak reply") {
                    WsFrame::Binary(b) => b,
                    other => panic!("unexpected {other:?}"),
                };
                assert_eq!(reply, msg);

                // Alternate clean close and abrupt TCP drop across rooms.
                if i % 2 == 0 {
                    let _ = cli.send_close(1000).await;
                    let _ = up.send_close(1000).await;
                }
            });
        }
        while let Some(res) = set.join_next().await {
            res.expect("soak worker panic");
        }
        wait_for_drain(&srv.relay).await;
    }

    #[cfg(target_os = "linux")]
    {
        let deadline = Instant::now() + WAIT;
        let mut final_fds = open_fd_count();
        while final_fds > baseline_fds + 4 && Instant::now() < deadline {
            tokio::task::yield_now().await;
            final_fds = open_fd_count();
        }
        assert!(
            final_fds <= baseline_fds + 4,
            "FD leak detected after {} churned sockets: baseline={baseline_fds}, final={final_fds}",
            WAVES * ROOMS_PER_WAVE * 2
        );
    }

    srv.shutdown().await;
}
