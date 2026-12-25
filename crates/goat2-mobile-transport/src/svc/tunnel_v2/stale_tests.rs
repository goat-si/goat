//! Tunnels that went stale, and the sessions of a tunnel whose socket is dead.

use super::*;
use crate::liveness::tests::pass;
use crate::liveness::{LivenessMode, PROBE_ANSWER_MIN};
use std::sync::atomic::AtomicU64;
use tokio_tungstenite::tungstenite::protocol::Role;

/// Both clocks of tokio's paused time; the wall clock can be moved ahead.
struct FakeClock(tokio::time::Instant, AtomicU64);

impl SvcClock for FakeClock {
    fn now(&self) -> ClockReading {
        let mono = self.0.elapsed();
        ClockReading {
            mono,
            wall: mono + Duration::from_millis(self.1.load(Ordering::Relaxed)),
        }
    }
}

fn set() -> (Tunnels, Arc<FakeClock>, Liveness) {
    let clock = Arc::new(FakeClock(tokio::time::Instant::now(), AtomicU64::new(0)));
    let liveness = Liveness::new(Arc::clone(&clock) as Arc<dyn SvcClock>);
    let cfg = TunnelConfig {
        liveness: liveness.clone(),
        ..TunnelConfig::default()
    };
    let tunnels = Tunnels::new(cfg, Arc::clone(&clock) as Arc<dyn SvcClock>);
    (tunnels, clock, liveness)
}

/// A tunnel that is up, on a socket whose other end never answers.
async fn tunnel(tunnels: &Tunnels, key: &str) -> (Arc<TunnelSock>, DuplexStream) {
    let sock = TunnelSock::new(&tunnels.inner, key.into(), "wss://relay".into());
    lock(&tunnels.inner.state)
        .socks
        .insert(key.into(), Arc::clone(&sock));
    let (near, far) = tokio::io::duplex(1 << 20);
    let ws = WebSocketStream::from_raw_socket(near, Role::Client, None).await;
    let me = Arc::clone(&sock);
    let link = Link::start(ws, &sock.cfg, move |ev| me.on_event(ev));
    assert!(sock.link.set(link).is_ok());
    sock.set_ready(Ok(()));
    (sock, far)
}

#[tokio::test(start_paused = true)]
async fn only_stale_tunnels_are_taken_out_of_use() {
    let (tunnels, clock, liveness) = set();
    let (old, _far) = tunnel(&tunnels, "old").await;
    let _busy = old.open_stream().await.expect("session");
    pass(Duration::from_secs(16)).await;
    let (_young, _far2) = tunnel(&tunnels, "young").await;
    assert_eq!(tunnels.retire_stale(), 0, "45 s in Quiet");
    liveness.set_mode(LivenessMode::Foreground);
    assert_eq!(tunnels.retire_stale(), 1, "15 s in the foreground");
    assert_eq!(tunnels.open_tunnels(), 1);
    assert!(old.open_stream().await.is_none(), "takes no new session");
    clock.1.store(5_000, Ordering::Relaxed);
    assert_eq!(tunnels.retire_stale(), 1, "the device slept");
}

#[tokio::test(start_paused = true)]
async fn a_check_ends_every_session_of_a_dead_retired_tunnel_at_once() {
    let (tunnels, _clock, liveness) = set();
    liveness.set_mode(LivenessMode::Foreground);
    let (sock, _far) = tunnel(&tunnels, "t").await;
    let mut a = sock.open_stream().await.expect("session");
    let mut b = sock.open_stream().await.expect("session");
    tunnels.retire();
    let began = tokio::time::Instant::now();
    liveness.probe(PROBE_ANSWER_MIN);
    for session in [&mut a, &mut b] {
        assert_eq!(
            session.recv().await,
            Err(TunnelError::Closed(close_code::TIMEOUT))
        );
        assert_eq!(began.elapsed(), PROBE_ANSWER_MIN);
    }
}
