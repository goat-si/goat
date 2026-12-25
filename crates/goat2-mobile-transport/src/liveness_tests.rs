//! Links over in-memory streams and a paused clock.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio::io::DuplexStream;
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::Role;

use super::*;
use crate::pen::wire::close_code;
use crate::svc::tunnel_v2::{TunnelConfig, test_link};

/// The monotonic clock of tokio, and a wall clock that a test moves ahead: the device slept.
struct FakeClock {
    origin: Instant,
    slept_ms: AtomicU64,
}

impl SvcClock for FakeClock {
    fn now(&self) -> ClockReading {
        let mono = self.origin.elapsed();
        ClockReading {
            mono,
            wall: mono + Duration::from_millis(self.slept_ms.load(Ordering::Relaxed)),
        }
    }
}

fn clock() -> Arc<FakeClock> {
    Arc::new(FakeClock {
        origin: Instant::now(),
        slept_ms: AtomicU64::new(0),
    })
}

/// Lets paused time go by. Nothing waits for real: tokio moves its clock to the next timer when every task is idle.
pub(crate) async fn pass(time: Duration) {
    // discipline-allow: test-fixed-sleep every caller runs under start_paused, so this is virtual time and no race
    tokio::time::sleep(time).await;
}

/// The other end: it counts pings and answers them after `delay` while `answers` is set.
struct Peer {
    answers: Arc<AtomicBool>,
    pings: mpsc::UnboundedReceiver<Instant>,
    say: mpsc::UnboundedSender<Message>,
}

async fn pair(delay: Duration) -> (WebSocketStream<DuplexStream>, Peer) {
    let (near, far) = tokio::io::duplex(4 << 20);
    let near = WebSocketStream::from_raw_socket(near, Role::Client, None).await;
    let mut far = WebSocketStream::from_raw_socket(far, Role::Server, None).await;
    let answers = Arc::new(AtomicBool::new(true));
    let (ping_tx, pings) = mpsc::unbounded_channel();
    let (say, mut said) = mpsc::unbounded_channel::<Message>();
    let on = Arc::clone(&answers);
    tokio::spawn(async move {
        loop {
            tokio::select! {
                m = said.recv() => match m {
                    Some(m) => { let _ = far.send(m).await; }
                    None => return,
                },
                m = far.next() => match m {
                    Some(Ok(Message::Text(t))) if t.as_str() == "ping" => {
                        let _ = ping_tx.send(Instant::now());
                        if on.load(Ordering::Relaxed) {
                            pass(delay).await;
                            let _ = far.send(Message::Text("pong".into())).await;
                        }
                    }
                    Some(Ok(_)) => {}
                    _ => return,
                },
            }
        }
    });
    (
        near,
        Peer {
            answers,
            pings,
            say,
        },
    )
}

struct Running {
    link: crate::svc::tunnel_v2::TestLink,
    end: oneshot::Receiver<u16>,
    peer: Peer,
    began: Instant,
}

async fn running(liveness: &Liveness, delay: Duration) -> Running {
    let (ws, peer) = pair(delay).await;
    let cfg = TunnelConfig {
        liveness: liveness.clone(),
        ..TunnelConfig::default()
    };
    let (link, end) = test_link(ws, &cfg);
    Running {
        link,
        end,
        peer,
        began: Instant::now(),
    }
}

impl Running {
    /// When and how the link ended, or None while it still runs at `until`.
    async fn ends_before(&mut self, until: Duration) -> Option<(Duration, u16)> {
        tokio::time::timeout_at(self.began + until, &mut self.end)
            .await
            .ok()
            .map(|code| {
                (
                    self.began.elapsed(),
                    code.expect("the reader reports its end"),
                )
            })
    }

    fn pings(&mut self) -> Vec<u64> {
        let mut at = Vec::new();
        while let Ok(ping) = self.peer.pings.try_recv() {
            at.push(ping.duration_since(self.began).as_secs());
        }
        at
    }
}

const NO_DELAY: Duration = Duration::ZERO;

fn secs(s: u64) -> Duration {
    Duration::from_secs(s)
}

#[tokio::test(start_paused = true)]
async fn quiet_keeps_thirty_and_sixty_seconds() {
    let mut l = running(&Liveness::new(clock()), NO_DELAY).await;
    assert_eq!(l.ends_before(secs(95)).await, None);
    assert_eq!(l.pings(), vec![30, 60, 90]);
    l.peer.answers.store(false, Ordering::Relaxed);
    assert_eq!(
        l.ends_before(secs(200)).await,
        Some((secs(150), close_code::TIMEOUT)),
        "60 s after the last pong"
    );
}

#[tokio::test(start_paused = true)]
async fn the_foreground_pings_every_ten_and_gives_up_after_twenty_seconds() {
    let liveness = Liveness::new(clock());
    liveness.set_mode(LivenessMode::Foreground);
    let mut l = running(&liveness, NO_DELAY).await;
    assert_eq!(l.ends_before(secs(35)).await, None);
    assert_eq!(l.pings(), vec![10, 20, 30]);
    l.peer.answers.store(false, Ordering::Relaxed);
    assert_eq!(
        l.ends_before(secs(100)).await,
        Some((secs(50), close_code::TIMEOUT))
    );
}

#[tokio::test(start_paused = true)]
async fn a_check_ends_a_dead_link_after_three_and_a_half_seconds() {
    let liveness = Liveness::new(clock());
    liveness.set_mode(LivenessMode::Foreground);
    let mut l = running(&liveness, NO_DELAY).await;
    l.peer.answers.store(false, Ordering::Relaxed);
    pass(secs(2)).await;
    assert_eq!(liveness.probe(PROBE_ANSWER_MIN), 1);
    assert_eq!(
        l.ends_before(secs(60)).await,
        Some((Duration::from_millis(5_500), close_code::TIMEOUT))
    );
    assert_eq!(l.pings(), vec![2], "asked at once");
    tokio::task::yield_now().await;
    assert_eq!(liveness.links(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_check_leaves_a_link_that_answers_alone_and_measures_it() {
    let liveness = Liveness::new(clock());
    liveness.set_mode(LivenessMode::Foreground);
    let mut l = running(&liveness, Duration::from_millis(400)).await;
    liveness.probe(PROBE_ANSWER_MIN);
    pass(Duration::from_millis(100)).await;
    assert!(l.link.stats().probing_ms.is_some());
    assert_eq!(l.ends_before(secs(9)).await, None);
    let stats = l.link.stats();
    assert_eq!(stats.probing_ms, None);
    assert_eq!(stats.smoothed_rtt_ms, Some(400));
    assert_eq!(stats.idle_ms, 8_600);
}

#[tokio::test(start_paused = true)]
async fn quiet_is_never_checked() {
    let liveness = Liveness::new(clock());
    let mut l = running(&liveness, NO_DELAY).await;
    l.peer.answers.store(false, Ordering::Relaxed);
    assert_eq!(liveness.probe(PROBE_ANSWER_MIN), 0);
    assert_eq!(l.ends_before(secs(29)).await, None);
    assert_eq!(l.pings(), Vec::<u64>::new());
}

#[tokio::test(start_paused = true)]
async fn entering_the_foreground_asks_first_and_does_not_end_a_quiet_link() {
    let liveness = Liveness::new(clock());
    let mut l = running(&liveness, NO_DELAY).await;
    pass(secs(25)).await;
    liveness.set_mode(LivenessMode::Foreground);
    assert_eq!(l.ends_before(secs(40)).await, None);
    assert_eq!(l.pings(), vec![25, 35]);
}

#[tokio::test(start_paused = true)]
async fn messages_move_the_deadline_of_a_check_and_only_a_pong_ends_it() {
    let liveness = Liveness::new(clock());
    liveness.set_mode(LivenessMode::Foreground);
    let mut l = running(&liveness, NO_DELAY).await;
    l.peer.answers.store(false, Ordering::Relaxed);
    liveness.probe(PROBE_ANSWER_MIN);
    for _ in 0..4 {
        pass(secs(2)).await;
        l.peer.say.send(Message::Text("a:1".into())).expect("peer");
    }
    pass(Duration::from_millis(1)).await;
    assert!(l.link.stats().probing_ms.is_some(), "still asking");
    let (at, code) = l.ends_before(secs(60)).await.expect("ends");
    assert_eq!((at.as_millis(), code), (11_500, close_code::TIMEOUT));
}

#[tokio::test(start_paused = true)]
async fn an_upload_in_flight_gets_thirty_seconds_and_an_answer_ends_its_grace() {
    let liveness = Liveness::new(clock());
    liveness.set_mode(LivenessMode::Foreground);
    let mut l = running(&liveness, NO_DELAY).await;
    l.peer.answers.store(false, Ordering::Relaxed);
    l.link.write(vec![0; 70 * 1024]).await;
    pass(Duration::from_millis(1)).await;
    assert!(l.link.stats().uplink_busy);
    liveness.probe(PROBE_ANSWER_MIN);
    let (at, _) = l.ends_before(secs(120)).await.expect("ends");
    assert_eq!(at.as_secs(), 30);

    let mut l = running(&liveness, NO_DELAY).await;
    l.link.write(vec![0; 70 * 1024]).await;
    assert_eq!(l.ends_before(secs(11)).await, None);
    assert!(!l.link.stats().uplink_busy, "the ping of 10 s was answered");
}

#[tokio::test(start_paused = true)]
async fn a_sleep_nobody_reported_is_found_at_the_next_ping_in_the_foreground_only() {
    for (mode, ends_at) in [
        (LivenessMode::Foreground, Some(13_500)),
        (LivenessMode::Quiet, None),
    ] {
        let clock = clock();
        let liveness = Liveness::new(Arc::clone(&clock) as Arc<dyn SvcClock>);
        liveness.set_mode(mode);
        let mut l = running(&liveness, NO_DELAY).await;
        l.peer.answers.store(false, Ordering::Relaxed);
        clock.slept_ms.store(60_000, Ordering::Relaxed);
        let ended = l.ends_before(secs(19)).await.map(|(at, _)| at.as_millis());
        assert_eq!(ended, ends_at, "{mode:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn links_that_die_together_count_once_and_the_next_check_waits_twice_as_long() {
    let liveness = Liveness::new(clock());
    liveness.set_mode(LivenessMode::Foreground);
    let mut dead = Vec::new();
    for _ in 0..3 {
        let l = running(&liveness, NO_DELAY).await;
        l.peer.answers.store(false, Ordering::Relaxed);
        dead.push(l);
    }
    liveness.probe(PROBE_ANSWER_MIN);
    for l in &mut dead {
        assert!(l.ends_before(secs(4)).await.is_some());
    }
    for (forget, wait) in [(false, 7_000), (true, 3_500)] {
        if forget {
            liveness.forget_silence();
        }
        let mut l = running(&liveness, NO_DELAY).await;
        l.peer.answers.store(false, Ordering::Relaxed);
        liveness.probe(PROBE_ANSWER_MIN);
        let (at, _) = l.ends_before(secs(60)).await.expect("ends");
        assert_eq!(at.as_millis(), wait);
    }
}

#[tokio::test(start_paused = true)]
async fn of_two_checks_at_the_same_time_the_shorter_wait_holds() {
    let liveness = Liveness::new(clock());
    liveness.set_mode(LivenessMode::Foreground);
    let mut l = running(&liveness, NO_DELAY).await;
    l.peer.answers.store(false, Ordering::Relaxed);
    liveness.probe(PROBE_ANSWER_MIN);
    liveness.probe(PROBE_ANSWER_CAUTIOUS);
    let (at, _) = l.ends_before(secs(60)).await.expect("ends");
    assert_eq!(at.as_millis(), 3_500);

    liveness.forget_silence();
    pass(secs(5)).await;
    let mut l = running(&liveness, NO_DELAY).await;
    l.peer.answers.store(false, Ordering::Relaxed);
    liveness.probe(PROBE_ANSWER_CAUTIOUS);
    let (at, _) = l.ends_before(secs(60)).await.expect("ends");
    assert_eq!(at.as_millis(), 10_000);
}

/// A pong that waited in the socket while the app was suspended answers the ping before the check.
#[tokio::test(start_paused = true)]
async fn the_answer_to_an_older_ping_does_not_end_a_check() {
    for answered in [false, true] {
        let liveness = Liveness::new(clock());
        liveness.set_mode(LivenessMode::Foreground);
        let mut l = running(&liveness, NO_DELAY).await;
        l.peer.answers.store(false, Ordering::Relaxed);
        pass(secs(12)).await;
        liveness.probe(PROBE_ANSWER_MIN);
        pass(Duration::from_millis(100)).await;
        // From here on the peer answers, or it is gone.
        l.peer.answers.store(answered, Ordering::Relaxed);
        l.peer.say.send(Message::Text("pong".into())).expect("peer");
        let ended = l.ends_before(secs(19)).await;
        if answered {
            assert_eq!(ended, None, "the extra ping was answered");
            assert_eq!(l.link.stats().probing_ms, None);
        } else {
            let (at, code) = ended.expect("nothing answered the check");
            assert_eq!((at.as_millis(), code), (15_600, close_code::TIMEOUT));
        }
        assert_eq!(l.pings(), vec![10, 12, 12], "one more ping");
    }
}

/// A second check, as a path change right after a wake makes one: the answer to the first ping came over the old path.
#[tokio::test(start_paused = true)]
async fn a_check_during_a_check_waits_for_an_answer_to_its_own_ping() {
    for healthy in [false, true] {
        let liveness = Liveness::new(clock());
        liveness.set_mode(LivenessMode::Foreground);
        let mut l = running(&liveness, NO_DELAY).await;
        l.peer.answers.store(false, Ordering::Relaxed);
        pass(secs(2)).await;
        liveness.probe(PROBE_ANSWER_MIN);
        pass(Duration::from_millis(80)).await;
        liveness.probe(PROBE_ANSWER_MIN);
        pass(Duration::from_millis(5)).await;
        l.peer.answers.store(healthy, Ordering::Relaxed);
        l.peer.say.send(Message::Text("pong".into())).expect("peer");
        let ended = l.ends_before(secs(15)).await;
        if healthy {
            assert_eq!(ended, None);
            assert_eq!(l.link.stats().probing_ms, None, "the check is over");
        } else {
            let (at, code) = ended.expect("nothing answered on the new path");
            assert_eq!((at.as_millis(), code), (5_585, close_code::TIMEOUT));
        }
    }
}

/// One slow host asked every link with a long wait, then a wake asks with a short one: that one counts from its own ping.
#[tokio::test(start_paused = true)]
async fn a_short_check_that_joins_a_long_one_gets_its_whole_time() {
    for (recovers, ends_at) in [(true, None), (false, Some(7_500))] {
        let liveness = Liveness::new(clock());
        liveness.set_mode(LivenessMode::Foreground);
        let mut l = running(&liveness, NO_DELAY).await;
        l.peer.answers.store(false, Ordering::Relaxed);
        liveness.probe(PROBE_ANSWER_CAUTIOUS);
        pass(secs(4)).await;
        // The network comes back right when the second check starts.
        l.peer.answers.store(recovers, Ordering::Relaxed);
        liveness.probe(PROBE_ANSWER_MIN);
        let ended = l.ends_before(secs(9)).await.map(|(at, _)| at.as_millis());
        assert_eq!(ended, ends_at, "recovers: {recovers}");
    }
    // The long one keeps its end.
    let liveness = Liveness::new(clock());
    liveness.set_mode(LivenessMode::Foreground);
    let mut l = running(&liveness, NO_DELAY).await;
    l.peer.answers.store(false, Ordering::Relaxed);
    liveness.probe(PROBE_ANSWER_CAUTIOUS);
    pass(secs(9)).await;
    liveness.probe(PROBE_ANSWER_MIN);
    let (at, _) = l.ends_before(secs(60)).await.expect("ends");
    assert_eq!(at.as_secs(), 10);
}

/// The writer may still hold the signal of a check when the app already left the front.
#[tokio::test(start_paused = true)]
async fn no_check_begins_once_the_app_left_the_front() {
    let liveness = Liveness::new(clock());
    let stats = LinkStats::new();
    stats.follow_check(&liveness, 1, PROBE_ANSWER_MIN, 0);
    stats.check_after_sleep(&liveness);
    assert_eq!(stats.snapshot().probing_ms, None);
    liveness.set_mode(LivenessMode::Foreground);
    stats.follow_check(&liveness, 1, PROBE_ANSWER_MIN, 0);
    assert_eq!(stats.snapshot().probing_ms, Some(0));
}
