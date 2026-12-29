//! The path race runtime on the injected clock (Go `pen/internal/pathrace` tests: head starts, primary and fallback
//! relays, refusals, the winner cache, cancellation). Links are in-memory pipes and the handshake is scripted, so every
//! dial time below is exact.

use futures_util::future::BoxFuture;
use goat2_pen_net::clock::{Cancel, Clock, ManualClock};
use goat2_pen_net::conn::{BoxConn, LinkError, close_code, pipe};
use goat2_pen_net::limits::{DIRECT_HEAD_START, FALLBACK_HEAD_START, PRIMARY_HEAD_START};
use goat2_pen_net::pathrace::plan::RelayWinnerCache;
use goat2_pen_net::pathrace::runtime::{PathDialer, Pending, Race, RaceError, StartError, StartFn};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// What a path does.
#[derive(Clone, Copy)]
enum Path {
    /// Dials and answers message 2.
    Answer,
    /// Dials, and the node closes with this code before message 2.
    Close(u16),
    /// Dials, and message 2 is the node's explained refusal.
    Refuse,
    /// Dials and never answers.
    Silent,
    /// Dials and answers message 2, but the key confirmation fails.
    ConfirmFail,
    /// Dials and answers message 2, and the key confirmation never finishes.
    ConfirmHang,
    /// Never connects.
    Hang,
    /// Connects and answers once 10 ms passed on the clock.
    Late,
    /// The dial fails.
    Fail,
}

/// A scripted dialer that records when each URL was dialed on the clock.
struct Script {
    clock: Arc<ManualClock>,
    paths: HashMap<String, Path>,
    dialed: Mutex<Vec<(String, Duration)>>,
    /// The far end of each dialed link, to see how the race left it.
    peers: Mutex<HashMap<String, BoxConn>>,
}

impl Script {
    fn new(clock: &Arc<ManualClock>, paths: &[(&str, Path)]) -> Arc<Self> {
        Arc::new(Self {
            clock: clock.clone(),
            paths: paths.iter().map(|(u, p)| ((*u).to_owned(), *p)).collect(),
            dialed: Mutex::default(),
            peers: Mutex::default(),
        })
    }

    fn dialed(&self) -> Vec<(String, u128)> {
        self.dialed
            .lock()
            .expect("dialed")
            .iter()
            .map(|(u, d)| (u.clone(), d.as_millis()))
            .collect()
    }

    /// How the race left `url`'s link, seen from its far end.
    async fn peer_close(&self, url: &str) -> LinkError {
        let peer = self
            .peers
            .lock()
            .expect("peers")
            .get(url)
            .cloned()
            .expect("dialed");
        loop {
            match tokio::time::timeout(Duration::from_secs(10), peer.recv())
                .await
                .expect("the link ends")
            {
                Ok(_) => {}
                Err(e) => return e,
            }
        }
    }

    fn dial(&self, url: String) -> BoxFuture<'static, Result<BoxConn, LinkError>> {
        self.dialed
            .lock()
            .expect("dialed")
            .push((url.clone(), self.clock.elapsed()));
        let path = self.paths.get(&url).copied().unwrap_or(Path::Fail);
        let (a, b) = pipe();
        self.peers
            .lock()
            .expect("peers")
            .insert(url.clone(), b.clone());
        // discipline-allow: test-fixed-sleep a ManualClock timer: it fires only when the test advances the clock
        let late = matches!(path, Path::Late).then(|| self.clock.sleep(Duration::from_millis(10)));
        Box::pin(async move {
            match path {
                Path::Hang => std::future::pending().await,
                Path::Late => {
                    if let Some(l) = late {
                        l.await;
                    }
                    b.send(b"answer").await.expect("script");
                    Ok(a)
                }
                Path::Fail => Err(LinkError::Failed("connection refused".into())),
                p => {
                    let tag = match p {
                        Path::Answer => "answer".to_owned(),
                        Path::ConfirmFail => "confirmfail".to_owned(),
                        Path::ConfirmHang => "confirmhang".to_owned(),
                        Path::Close(c) => format!("close {c}"),
                        Path::Refuse => "refuse".to_owned(),
                        _ => "silent".to_owned(),
                    };
                    b.send(tag.as_bytes()).await.expect("script");
                    Ok(a)
                }
            }
        })
    }
}

impl PathDialer for Script {
    fn dial_relay(
        &self,
        url: String,
        _node: String,
    ) -> BoxFuture<'static, Result<BoxConn, LinkError>> {
        self.dial(url)
    }

    fn dial_direct(
        &self,
        url: String,
        _node: String,
    ) -> BoxFuture<'static, Result<BoxConn, LinkError>> {
        self.dial(url)
    }
}

/// A handshake at message 2.
struct Answered {
    conn: BoxConn,
    log: Arc<Mutex<Vec<String>>>,
    fail: bool,
    /// The confirmation never finishes.
    hang: Option<Arc<Probe>>,
    /// Cancelled during the confirmation (the caller gives up right after it).
    owner: Option<Cancel>,
}

impl Pending for Answered {
    type Secure = BoxConn;

    fn confirm(self) -> BoxFuture<'static, Result<BoxConn, StartError>> {
        Box::pin(async move {
            self.log.lock().expect("log").push("confirm".into());
            if let Some(o) = &self.owner {
                o.cancel();
            }
            if let Some(p) = &self.hang {
                p.confirming
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                p.changed.notify_waiters();
                std::future::pending::<()>().await;
            }
            if self.fail {
                return Err(StartError::Other("key confirmation failed".into()));
            }
            Ok(self.conn)
        })
    }

    fn abort(self, code: u16) -> BoxFuture<'static, ()> {
        Box::pin(async move {
            self.log.lock().expect("log").push(format!("abort {code}"));
            self.conn.close(code).await;
        })
    }

    fn close_secure(sec: BoxConn, code: u16) -> BoxFuture<'static, ()> {
        Box::pin(async move { sec.close(code).await })
    }
}

fn start(log: Arc<Mutex<Vec<String>>>) -> StartFn<Answered> {
    start_with(log, None, None)
}

/// What the scripted handshakes report: how many reached a silent wait, and how many of those were dropped.
#[derive(Default)]
struct Probe {
    silent: std::sync::atomic::AtomicUsize,
    confirming: std::sync::atomic::AtomicUsize,
    dropped: std::sync::atomic::AtomicUsize,
    changed: tokio::sync::Notify,
}

impl Probe {
    fn get(n: &std::sync::atomic::AtomicUsize) -> usize {
        n.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Waits for `what`, event driven, failing after 10 s.
    async fn wait(&self, what: impl Fn(&Self) -> bool) {
        let settled = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let n = self.changed.notified();
                if what(self) {
                    return;
                }
                n.await;
            }
        })
        .await;
        assert!(
            settled.is_ok(),
            "the scripted handshakes did not reach the expected state within 10 s"
        );
    }
}

/// Marks a silent handshake dropped when its future goes away.
struct SilentGuard(Arc<Probe>);

impl Drop for SilentGuard {
    fn drop(&mut self) {
        self.0
            .dropped
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.0.changed.notify_waiters();
    }
}

/// The scripted handshake; `owner` is cancelled during confirmation, `dropped` counts abandoned handshakes.
fn start_with(
    log: Arc<Mutex<Vec<String>>>,
    owner: Option<Cancel>,
    probe: Option<Arc<Probe>>,
) -> StartFn<Answered> {
    Arc::new(move |c: BoxConn| {
        let (log, owner, probe) = (log.clone(), owner.clone(), probe.clone());
        Box::pin(async move {
            let first = c.recv().await.map_err(StartError::Link)?;
            match std::str::from_utf8(&first).unwrap_or_default() {
                "answer" => Ok(Answered {
                    conn: c,
                    log,
                    fail: false,
                    hang: None,
                    owner,
                }),
                "confirmfail" => Ok(Answered {
                    conn: c,
                    log,
                    fail: true,
                    hang: None,
                    owner,
                }),
                "confirmhang" => Ok(Answered {
                    conn: c,
                    log,
                    fail: false,
                    hang: probe,
                    owner,
                }),
                "refuse" => Err(StartError::Refused("unlisted".into())),
                "silent" => {
                    let _guard = probe.map(|p| {
                        p.silent.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        p.changed.notify_waiters();
                        SilentGuard(p)
                    });
                    std::future::pending().await
                }
                close => Err(StartError::Link(LinkError::closed(
                    close.trim_start_matches("close ").parse().expect("code"),
                ))),
            }
        })
    })
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| (*x).to_owned()).collect()
}

const D: &str = "ws://10.0.0.5:7000/v1/client/n";
const P: &str = "https://primary.example";
const Q: &str = "https://second.example";
const F: &str = "https://fallback.example";

#[tokio::test]
async fn relays_wait_the_direct_head_start_and_a_relay_win_starts_the_next_race_at_once() {
    let clock = ManualClock::new();
    let winners = RelayWinnerCache::new();
    let race = Race::new(clock.clone(), winners.clone());
    let script = Script::new(&clock, &[(D, Path::Hang), (P, Path::Answer)]);
    let log = Arc::default();
    let (r, sc) = (race.clone(), script.clone());
    let task = tokio::spawn(async move {
        r.open(sc, &s(&[D]), &s(&[P]), &[], "n", start(log), &Cancel::new())
            .await
    });
    // The relay waits on the clock: only the direct candidate is dialed.
    clock.wait_for_sleepers(2).await;
    assert_eq!(clock.next_sleep(), Some(DIRECT_HEAD_START));
    assert_eq!(script.dialed(), [(D.to_owned(), 0)]);
    clock.advance(DIRECT_HEAD_START);
    let won = task.await.expect("join").expect("relay wins");
    assert_eq!((won.label.as_str(), won.url.as_str()), (P, P));
    assert_eq!(script.dialed(), [(D.to_owned(), 0), (P.to_owned(), 100)]);
    assert!(winners.relay_won_last("n"));
    // Next race: the relay starts with the direct candidate.
    let script = Script::new(&clock, &[(D, Path::Hang), (P, Path::Answer)]);
    let won = race
        .open(
            script.clone(),
            &s(&[D]),
            &s(&[P]),
            &[],
            "n",
            start(Arc::default()),
            &Cancel::new(),
        )
        .await
        .expect("relay");
    assert_eq!(won.url, P);
    let at = clock.elapsed().as_millis();
    assert!(
        script.dialed().iter().all(|(_, t)| *t == at),
        "both at once: {:?}",
        script.dialed()
    );
    // A direct win takes the node out of the cache again.
    let script = Script::new(&clock, &[(D, Path::Answer), (P, Path::Hang)]);
    let won = race
        .open(
            script,
            &s(&[D]),
            &s(&[P]),
            &[],
            "n",
            start(Arc::default()),
            &Cancel::new(),
        )
        .await
        .expect("direct");
    assert_eq!((won.label.as_str(), won.url.as_str()), ("direct", D));
    assert!(!winners.relay_won_last("n"));
}

#[tokio::test]
async fn relays_start_at_once_when_every_direct_candidate_failed() {
    let clock = ManualClock::new();
    let race = Race::new(clock.clone(), RelayWinnerCache::new());
    let script = Script::new(&clock, &[(D, Path::Fail), (P, Path::Answer)]);
    let won = race
        .open(
            script.clone(),
            &s(&[D]),
            &s(&[P]),
            &[],
            "n",
            start(Arc::default()),
            &Cancel::new(),
        )
        .await
        .expect("relay");
    assert_eq!(won.url, P);
    assert_eq!(script.dialed(), [(D.to_owned(), 0), (P.to_owned(), 0)]);
}

#[tokio::test]
async fn the_primary_relay_gets_150_ms_and_a_later_relay_starts_at_once_when_it_fails() {
    let clock = ManualClock::new();
    let race = Race::new(clock.clone(), RelayWinnerCache::new());
    // The primary hangs: the second relay joins after PRIMARY_HEAD_START and wins.
    let script = Script::new(&clock, &[(P, Path::Hang), (Q, Path::Answer)]);
    let (r, sc) = (race.clone(), script.clone());
    let task = tokio::spawn(async move {
        r.open(
            sc,
            &[],
            &s(&[P, Q]),
            &[],
            "n",
            start(Arc::default()),
            &Cancel::new(),
        )
        .await
    });
    clock.wait_for_sleepers(2).await;
    assert_eq!(clock.next_sleep(), Some(PRIMARY_HEAD_START));
    clock.advance(PRIMARY_HEAD_START);
    assert_eq!(task.await.expect("join").expect("second wins").url, Q);
    assert_eq!(script.dialed(), [(P.to_owned(), 0), (Q.to_owned(), 150)]);
    // The primary fails: the second relay starts at once.
    let script = Script::new(&clock, &[(P, Path::Fail), (Q, Path::Answer)]);
    let won = race
        .open(
            script.clone(),
            &[],
            &s(&[P, Q]),
            &[],
            "n",
            start(Arc::default()),
            &Cancel::new(),
        )
        .await
        .expect("second");
    assert_eq!(won.url, Q);
    let at = clock.elapsed().as_millis();
    assert_eq!(script.dialed(), [(P.to_owned(), at), (Q.to_owned(), at)]);
}

#[tokio::test]
async fn a_fallback_joins_after_250_ms_or_once_every_relay_failed() {
    let clock = ManualClock::new();
    let race = Race::new(clock.clone(), RelayWinnerCache::new());
    let script = Script::new(&clock, &[(P, Path::Silent), (F, Path::Answer)]);
    let (r, sc) = (race.clone(), script.clone());
    let task = tokio::spawn(async move {
        r.open(
            sc,
            &[],
            &s(&[P]),
            &s(&[F]),
            "n",
            start(Arc::default()),
            &Cancel::new(),
        )
        .await
    });
    clock.wait_for_sleepers(2).await;
    assert_eq!(clock.next_sleep(), Some(FALLBACK_HEAD_START));
    clock.advance(FALLBACK_HEAD_START);
    assert_eq!(task.await.expect("join").expect("fallback wins").url, F);
    assert_eq!(script.dialed(), [(P.to_owned(), 0), (F.to_owned(), 250)]);
    // The caller's relay closes 4404 (not the node's refusal): the fallback starts at once.
    let script = Script::new(
        &clock,
        &[(P, Path::Close(close_code::OFFLINE)), (F, Path::Answer)],
    );
    let won = race
        .open(
            script.clone(),
            &[],
            &s(&[P]),
            &s(&[F]),
            "n",
            start(Arc::default()),
            &Cancel::new(),
        )
        .await
        .expect("fallback");
    assert_eq!(won.url, F);
    let at = clock.elapsed().as_millis();
    assert!(
        script.dialed().iter().all(|(_, t)| *t == at),
        "{:?}",
        script.dialed()
    );
}

#[tokio::test]
async fn the_node_s_close_on_a_relay_ends_the_race_but_a_direct_close_does_not() {
    let clock = ManualClock::new();
    let race = Race::new(clock.clone(), RelayWinnerCache::new());
    // 4401 on a relay is the node's answer: the race ends while the other relay is still silent.
    let script = Script::new(
        &clock,
        &[
            (P, Path::Close(close_code::NOT_ADMITTED)),
            (Q, Path::Silent),
        ],
    );
    let (r, sc) = (race.clone(), script.clone());
    let task = tokio::spawn(async move {
        r.open(
            sc,
            &[],
            &s(&[P, Q]),
            &[],
            "n",
            start(Arc::default()),
            &Cancel::new(),
        )
        .await
    });
    let err = task.await.expect("join").err().expect("refused");
    assert_eq!(
        err,
        RaceError::Start(StartError::Link(LinkError::closed(
            close_code::NOT_ADMITTED
        )))
    );
    // 4401 on a direct candidate is unauthenticated: the relay still wins.
    let script = Script::new(
        &clock,
        &[
            (D, Path::Close(close_code::NOT_ADMITTED)),
            (P, Path::Answer),
        ],
    );
    let won = race
        .open(
            script,
            &s(&[D]),
            &s(&[P]),
            &[],
            "n",
            start(Arc::default()),
            &Cancel::new(),
        )
        .await
        .expect("relay");
    assert_eq!(won.url, P);
    // An explained refusal (a verified message 2) ends the race on a direct path too.
    let script = Script::new(&clock, &[(D, Path::Refuse), (P, Path::Hang)]);
    let err = race
        .open(
            script,
            &s(&[D]),
            &s(&[P]),
            &[],
            "n",
            start(Arc::default()),
            &Cancel::new(),
        )
        .await
        .err()
        .expect("refused");
    assert_eq!(
        err,
        RaceError::Start(StartError::Refused("unlisted".into()))
    );
    // A 4429 on one relay leaves the race to the other.
    let script = Script::new(
        &clock,
        &[(P, Path::Close(close_code::CAPS)), (Q, Path::Answer)],
    );
    assert_eq!(
        race.open(
            script,
            &[],
            &s(&[P, Q]),
            &[],
            "n",
            start(Arc::default()),
            &Cancel::new()
        )
        .await
        .expect("second")
        .url,
        Q
    );
}

#[tokio::test]
async fn failures_are_reported_as_go_does() {
    let clock = ManualClock::new();
    let race = Race::new(clock.clone(), RelayWinnerCache::new());
    // Only direct candidates, all failed: no close among them is the node's.
    let script = Script::new(&clock, &[(D, Path::Close(close_code::NOT_ADMITTED))]);
    let err = race
        .open(
            script,
            &s(&[D]),
            &[],
            &[],
            "n",
            start(Arc::default()),
            &Cancel::new(),
        )
        .await
        .err()
        .expect("failed");
    assert_eq!(err, RaceError::DirectFailed);
    // A handshake failure beats an offline relay and a failed dial.
    let script = Script::new(
        &clock,
        &[(P, Path::Fail), (Q, Path::Close(close_code::CAPS))],
    );
    let err = race
        .open(
            script,
            &[],
            &s(&[P, Q]),
            &[],
            "n",
            start(Arc::default()),
            &Cancel::new(),
        )
        .await
        .err()
        .expect("failed");
    assert_eq!(
        err,
        RaceError::Start(StartError::Link(LinkError::closed(close_code::CAPS)))
    );
    assert_eq!(
        race.open(
            Script::new(&clock, &[]),
            &[],
            &[],
            &[],
            "n",
            start(Arc::default()),
            &Cancel::new()
        )
        .await
        .err(),
        Some(RaceError::NoPaths)
    );
}

#[tokio::test]
async fn a_cancelled_owner_never_confirms_or_records_a_winner() {
    let clock = ManualClock::new();
    let winners = RelayWinnerCache::new();
    let race = Race::new(clock.clone(), winners.clone());
    let owner = Cancel::new();
    owner.cancel();
    let script = Script::new(&clock, &[(D, Path::Answer), (P, Path::Answer)]);
    let err = race
        .open(
            script,
            &s(&[D]),
            &s(&[P]),
            &[],
            "n",
            start(Arc::default()),
            &owner,
        )
        .await
        .err();
    assert_eq!(err, Some(RaceError::Canceled));
    assert!(!winners.relay_won_last("n"));
}

#[tokio::test]
async fn a_primary_that_answers_first_wins_before_a_later_relay_is_dialed() {
    let clock = ManualClock::new();
    let race = Race::new(clock.clone(), RelayWinnerCache::new());
    let script = Script::new(&clock, &[(P, Path::Answer), (Q, Path::Answer)]);
    let won = race
        .open(
            script.clone(),
            &[],
            &s(&[P, Q]),
            &[],
            "m",
            start(Arc::default()),
            &Cancel::new(),
        )
        .await
        .expect("primary");
    assert_eq!(won.url, P);
    // The later relay's head start ends with the decision: it is never dialed, and its timer and the race's bound go
    // away (a dropped timer wakes the clock's waiters).
    let gone =
        tokio::time::timeout(Duration::from_secs(10), clock.wait_for_at_most_sleepers(0)).await;
    assert!(gone.is_ok(), "no timer outlives the race");
    assert_eq!(script.dialed(), [(P.to_owned(), 0)]);
}

#[tokio::test]
async fn a_failed_confirmation_closes_the_winner_1000_and_a_direct_one_is_a_direct_path_error() {
    let clock = ManualClock::new();
    let race = Race::new(clock.clone(), RelayWinnerCache::new());
    let script = Script::new(&clock, &[(P, Path::ConfirmFail)]);
    let err = race
        .open(
            script.clone(),
            &[],
            &s(&[P]),
            &[],
            "n",
            start(Arc::default()),
            &Cancel::new(),
        )
        .await
        .err();
    assert_eq!(
        err,
        Some(RaceError::Start(StartError::Other(
            "key confirmation failed".into()
        )))
    );
    assert_eq!(
        script.peer_close(P).await,
        LinkError::closed(close_code::NORMAL)
    );
    let script = Script::new(&clock, &[(D, Path::ConfirmFail)]);
    let err = race
        .open(
            script.clone(),
            &s(&[D]),
            &[],
            &[],
            "n",
            start(Arc::default()),
            &Cancel::new(),
        )
        .await
        .err();
    assert_eq!(
        err,
        Some(RaceError::DirectPath("key confirmation failed".into()))
    );
    assert_eq!(
        script.peer_close(D).await,
        LinkError::closed(close_code::NORMAL)
    );
}

#[tokio::test]
async fn a_losing_handshake_ends_with_the_race_and_its_link_closes_1000() {
    let clock = ManualClock::new();
    let winners = RelayWinnerCache::new();
    // A relay won last time: the relay starts with the direct candidate, and its handshake never finishes.
    winners.note_winner("n", true);
    let race = Race::new(clock.clone(), winners);
    let probe = Arc::new(Probe::default());
    // The relay's handshake is under way (silent) when the direct candidate answers, 10 ms in.
    let script = Script::new(&clock, &[(D, Path::Late), (P, Path::Silent)]);
    let (r, sc, pr) = (race.clone(), script.clone(), probe.clone());
    let task = tokio::spawn(async move {
        r.open(
            sc,
            &s(&[D]),
            &s(&[P]),
            &[],
            "n",
            start_with(Arc::default(), None, Some(pr)),
            &Cancel::new(),
        )
        .await
    });
    probe.wait(|p| Probe::get(&p.silent) == 1).await;
    assert_eq!(Probe::get(&probe.dropped), 0);
    clock.advance(Duration::from_millis(10));
    let won = task.await.expect("join").expect("direct wins");
    assert_eq!(won.url, D);
    assert_eq!(
        script.peer_close(P).await,
        LinkError::closed(close_code::NORMAL)
    );
    // The silent handshake's future was dropped: its worker ended with the race.
    probe.wait(|p| Probe::get(&p.dropped) == 1).await;
}

#[tokio::test]
async fn an_owner_that_gives_up_just_before_or_during_confirmation_gets_no_session_and_no_winner() {
    let clock = ManualClock::new();
    let winners = RelayWinnerCache::new();
    let race = Race::new(clock.clone(), winners.clone());
    // During: the confirmation goes out, then the owner is gone. The session is released 1000.
    let owner = Cancel::new();
    let log: Arc<Mutex<Vec<String>>> = Arc::default();
    let script = Script::new(&clock, &[(D, Path::Hang), (P, Path::Answer)]);
    let (r, sc, o, l) = (race.clone(), script.clone(), owner.clone(), log.clone());
    let task = tokio::spawn(async move {
        r.open(
            sc,
            &s(&[D]),
            &s(&[P]),
            &[],
            "n",
            start_with(l, Some(o.clone()), None),
            &o,
        )
        .await
        .err()
    });
    clock.wait_for_sleepers(2).await;
    clock.advance(DIRECT_HEAD_START);
    assert_eq!(task.await.expect("join"), Some(RaceError::Canceled));
    assert_eq!(
        script.peer_close(P).await,
        LinkError::closed(close_code::NORMAL)
    );
    assert!(
        !winners.relay_won_last("n"),
        "no relay win is recorded for a session the owner gave up"
    );
    assert_eq!(
        *log.lock().expect("log"),
        ["confirm"],
        "confirmed, then released (no abort)"
    );
    // Just before: the owner gives up as message 2 arrives; nothing is confirmed.
    let owner = Cancel::new();
    let log: Arc<Mutex<Vec<String>>> = Arc::default();
    let inner = start(log.clone());
    let o2 = owner.clone();
    let cancelling: StartFn<Answered> = Arc::new(move |c| {
        let (inner, o2) = (inner.clone(), o2.clone());
        Box::pin(async move {
            let r = inner(c).await;
            o2.cancel();
            r
        })
    });
    let script = Script::new(&clock, &[(D, Path::Hang), (P, Path::Answer)]);
    let (r, sc, o) = (race.clone(), script.clone(), owner.clone());
    let task = tokio::spawn(async move {
        r.open(sc, &s(&[D]), &s(&[P]), &[], "m", cancelling, &o)
            .await
            .err()
    });
    clock.wait_for_sleepers(2).await;
    clock.advance(DIRECT_HEAD_START);
    assert_eq!(task.await.expect("join"), Some(RaceError::Canceled));
    assert_eq!(
        script.peer_close(P).await,
        LinkError::closed(close_code::NORMAL)
    );
    assert!(!winners.relay_won_last("m"));
    assert_eq!(
        *log.lock().expect("log"),
        ["abort 1000"],
        "aborted, never confirmed"
    );
}

#[tokio::test]
async fn a_race_dropped_during_confirmation_closes_the_winner_1000() {
    let clock = ManualClock::new();
    let race = Race::new(clock.clone(), RelayWinnerCache::new());
    let probe = Arc::new(Probe::default());
    let script = Script::new(&clock, &[(P, Path::ConfirmHang)]);
    let (r, sc, pr) = (race.clone(), script.clone(), probe.clone());
    let task = tokio::spawn(async move {
        r.open(
            sc,
            &[],
            &s(&[P]),
            &[],
            "n",
            start_with(Arc::default(), None, Some(pr)),
            &Cancel::new(),
        )
        .await
        .is_ok()
    });
    probe.wait(|p| Probe::get(&p.confirming) == 1).await;
    // The caller gives up mid-confirmation: its future is dropped.
    task.abort();
    assert!(task.await.is_err(), "the race was dropped");
    assert_eq!(
        script.peer_close(P).await,
        LinkError::closed(close_code::NORMAL)
    );
}

#[tokio::test]
async fn fallback_without_caller_relays_joins_after_direct_head_start_when_direct_hangs() {
    let clock = ManualClock::new();
    let winners = RelayWinnerCache::new();
    let race = Race::new(clock.clone(), winners.clone());
    let script = Script::new(&clock, &[(D, Path::Hang), (F, Path::Answer)]);
    let (r, sc) = (race.clone(), script.clone());
    let task = tokio::spawn(async move {
        r.open(
            sc,
            &s(&[D]),
            &[],
            &s(&[F]),
            "n",
            start(Arc::default()),
            &Cancel::new(),
        )
        .await
    });
    // Bound timer + direct head start for fallback.
    tokio::time::timeout(Duration::from_secs(2), clock.wait_for_sleepers(2))
        .await
        .expect("fallback must arm a direct-head-start timer instead of stalling indefinitely");
    assert_eq!(clock.next_sleep(), Some(DIRECT_HEAD_START));
    clock.advance(DIRECT_HEAD_START);
    let won = tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .expect("fallback must not stall behind hanging direct")
        .expect("join")
        .expect("fallback wins");
    assert_eq!(won.url, F);
    assert_eq!(script.dialed(), [(D.to_owned(), 0), (F.to_owned(), 100)]);
    assert!(winners.relay_won_last("n"));

    // Once a relay won last, fallback joins immediately alongside direct (0 ms head start).
    let script2 = Script::new(&clock, &[(D, Path::Hang), (F, Path::Answer)]);
    let at = clock.elapsed().as_millis();
    let won2 = tokio::time::timeout(
        Duration::from_secs(5),
        race.open(
            script2.clone(),
            &s(&[D]),
            &[],
            &s(&[F]),
            "n",
            start(Arc::default()),
            &Cancel::new(),
        ),
    )
    .await
    .expect("fallback joins immediately after relay win")
    .expect("fallback wins");
    assert_eq!(won2.url, F);
    assert!(
        script2.dialed().iter().all(|(_, t)| *t == at),
        "both dialed immediately: {:?}",
        script2.dialed()
    );
}

#[tokio::test]
async fn hanging_handshake_is_bounded_by_race_timeout() {
    let clock = ManualClock::new();
    let race = Race::new(clock.clone(), RelayWinnerCache::new());
    let probe = Arc::new(Probe::default());
    let script = Script::new(&clock, &[(P, Path::Silent)]);
    let (r, sc, pr) = (race.clone(), script.clone(), probe.clone());
    let task = tokio::spawn(async move {
        r.open(
            sc,
            &[],
            &s(&[P]),
            &[],
            "n",
            start_with(Arc::default(), None, Some(pr)),
            &Cancel::new(),
        )
        .await
    });
    probe.wait(|p| Probe::get(&p.silent) == 1).await;
    clock.advance(race.timeout);
    let res = tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .expect("race must not stall forever when handshake hangs past race.timeout")
        .expect("join");
    assert!(res.is_err());
    assert_eq!(
        script.peer_close(P).await,
        LinkError::closed(close_code::NORMAL)
    );
}

#[tokio::test]
async fn cancelled_during_direct_head_start_does_not_dial_relays() {
    let clock = ManualClock::new();
    let race = Race::new(clock.clone(), RelayWinnerCache::new());
    let owner = Cancel::new();
    let script = Script::new(&clock, &[(D, Path::Hang), (P, Path::Answer)]);
    let (r, sc, o) = (race.clone(), script.clone(), owner.clone());
    let task = tokio::spawn(async move {
        r.open(sc, &s(&[D]), &s(&[P]), &[], "n", start(Arc::default()), &o)
            .await
    });
    clock.wait_for_sleepers(2).await;
    owner.cancel();
    let err = tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .expect("cancelled race finishes")
        .expect("join")
        .err()
        .expect("cancelled");
    assert_eq!(err, RaceError::Canceled);
    assert_eq!(
        script.dialed(),
        [(D.to_owned(), 0)],
        "relay waiting on direct head start must not be dialed after cancellation"
    );
}

#[tokio::test]
async fn dropped_race_does_not_clear_offline_memory() {
    use goat2_pen_net::pathrace::offline_memory::{OFFLINE_MAX_WAIT, OfflineMemory};

    let clock = ManualClock::new();
    let mem = OfflineMemory::new(clock.clone());
    // Seed 1 consecutive 4404 for P (not yet cached offline; a 2nd 4404 will cache it).
    let d1 = mem.dial("n", "peer-n", OFFLINE_MAX_WAIT, "b1");
    assert!(!d1.is_offline(P));
    d1.ended(P, close_code::OFFLINE);
    d1.end();

    // Start a race with P hanging, then drop the race future without cancelling owner.
    let mut race = Race::new(clock.clone(), RelayWinnerCache::new());
    let off = mem.dial("n", "peer-n", OFFLINE_MAX_WAIT, "b1");
    race.offline = Some(Arc::clone(&off));
    let script = Script::new(&clock, &[(P, Path::Hang)]);
    let owner = Cancel::new();
    let task = tokio::spawn({
        let (r, sc, o) = (race.clone(), script.clone(), owner.clone());
        async move {
            r.open(sc, &[], &s(&[P]), &[], "n", start(Arc::default()), &o)
                .await
        }
    });
    clock.wait_for_sleepers(1).await;
    // Ensure P's worker actually entered dialer.dial_relay(P) before dropping the race.
    tokio::time::timeout(Duration::from_secs(2), async {
        while script.dialed().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("P started dialing before drop");
    task.abort();
    let _ = task.await;
    // Allow spawned worker to react to DropGuard's caller cancellation.
    tokio::task::yield_now().await;
    tokio::task::yield_now().await;
    off.end();

    // A 2nd 4404 must still reach streak=2 (meaning the dropped race did NOT wipe streak=1 via ended(P, 0)).
    let d2 = mem.dial("n", "peer-n", OFFLINE_MAX_WAIT, "b1");
    assert!(!d2.is_offline(P));
    d2.ended(P, close_code::OFFLINE);
    assert!(
        d2.all_relays_offline(),
        "dropped race must not clear prior 4404 streak in OfflineMemory"
    );
    d2.end();
}
