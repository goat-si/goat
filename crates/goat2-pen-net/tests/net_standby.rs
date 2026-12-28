//! Standby relays in both races on the injected clock: never dialed while a primary relay may still answer, dialed at
//! once when every primary failed, and left alone for a peer that was just offline there. The path race runs over
//! scripted links; the socket race over loopback WebSocket servers whose answers the test releases.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::future::BoxFuture;
use futures_util::{SinkExt as _, StreamExt as _};
use goat2_pen_net::clock::{Cancel, Clock, ManualClock};
use goat2_pen_net::conn::{BoxConn, LinkError, close_code, pipe};
use goat2_pen_net::limits::STANDBY_PRIMARY_FAILOVER_TIMEOUT;
use goat2_pen_net::pathrace::offline_memory::{OFFLINE_MAX_WAIT, OfflineMemory};
use goat2_pen_net::pathrace::plan::RelayWinnerCache;
use goat2_pen_net::pathrace::runtime::{PathDialer, Pending, Race, RaceError, StartError, StartFn};
use goat2_pen_net::pathrace::standby_backoff::{STANDBY_FIRST_WAIT, StandbyBackoff};
use goat2_pen_net::socket::{DialOptions, NetEnv, Racer};
use goat2_pen_proto::relay_roles::{RelayRole, RelayRoles};
use tokio::sync::Notify;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;

const D: &str = "ws://10.0.0.5:7000/v1/client/n";
const P: &str = "https://primary.example";
const Q: &str = "https://second.example";
const F: &str = "https://fallback.example";
const S: &str = "https://standby.example";
const ANSWER: Duration = Duration::from_millis(600);
const MS: Duration = Duration::from_millis(1);

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| (*x).to_owned()).collect()
}

fn standby(urls: &[&str]) -> Arc<RelayRoles> {
    let mut r = RelayRoles::new();
    for u in urls {
        r.set(u, RelayRole::Standby);
    }
    Arc::new(r)
}

fn backoff(clock: &Arc<ManualClock>) -> StandbyBackoff {
    let c = Arc::clone(clock);
    StandbyBackoff::new(Arc::new(move || c.wall()), None)
}

// ---- the path race ----

#[derive(Clone, Copy)]
enum Path {
    /// Answers message 2 once this much time passed on the clock.
    Answer(Duration),
    /// The dial ends with this close code.
    Code(u16),
    /// The dial fails without a code (DNS, TCP, TLS, HTTP 5xx).
    Fail,
    /// Never connects.
    Hang,
}

struct Script {
    clock: Arc<ManualClock>,
    paths: HashMap<String, Path>,
    dialed: Mutex<Vec<(String, u128)>>,
}

impl Script {
    fn new(clock: &Arc<ManualClock>, paths: &[(&str, Path)]) -> Arc<Self> {
        Arc::new(Self {
            clock: Arc::clone(clock),
            paths: paths.iter().map(|(u, p)| ((*u).to_owned(), *p)).collect(),
            dialed: Mutex::default(),
        })
    }

    fn at(&self, url: &str) -> Vec<u128> {
        let d = self.dialed.lock().unwrap();
        d.iter().filter(|(u, _)| u == url).map(|x| x.1).collect()
    }

    fn dial(&self, url: String) -> BoxFuture<'static, Result<BoxConn, LinkError>> {
        let path = self.paths[&url];
        let now = self.clock.elapsed().as_millis();
        self.dialed.lock().unwrap().push((url, now));
        let answer = match path {
            // discipline-allow: test-fixed-sleep a ManualClock timer: it fires only when the test advances the clock
            Path::Answer(d) => Some(self.clock.sleep(d)),
            _ => None,
        };
        Box::pin(async move {
            match path {
                Path::Answer(_) => {
                    if let Some(a) = answer {
                        a.await;
                    }
                    Ok(pipe().0)
                }
                Path::Code(c) => Err(LinkError::closed(c)),
                Path::Fail => Err(LinkError::Failed("connection refused".into())),
                Path::Hang => std::future::pending().await,
            }
        })
    }
}

impl PathDialer for Script {
    fn dial_relay(&self, u: String, _: String) -> BoxFuture<'static, Result<BoxConn, LinkError>> {
        self.dial(u)
    }
    fn dial_direct(&self, u: String, _: String) -> BoxFuture<'static, Result<BoxConn, LinkError>> {
        self.dial(u)
    }
}

struct Answered(BoxConn);

impl Pending for Answered {
    type Secure = BoxConn;
    fn confirm(self) -> BoxFuture<'static, Result<BoxConn, StartError>> {
        Box::pin(async move { Ok(self.0) })
    }
    fn abort(self, code: u16) -> BoxFuture<'static, ()> {
        Box::pin(async move { self.0.close(code).await })
    }
    fn close_secure(sec: BoxConn, code: u16) -> BoxFuture<'static, ()> {
        Box::pin(async move { sec.close(code).await })
    }
}

type Running = tokio::task::JoinHandle<Result<String, RaceError>>;

fn open(
    race: &Race,
    script: &Arc<Script>,
    direct: &[&str],
    relays: &[&str],
    fb: &[&str],
) -> Running {
    let (race, script) = (race.clone(), Arc::clone(script));
    let (direct, relays, fb) = (s(direct), s(relays), s(fb));
    let start: StartFn<Answered> = Arc::new(|c| Box::pin(async move { Ok(Answered(c)) }));
    tokio::spawn(async move {
        race.open(script, &direct, &relays, &fb, "n", start, &Cancel::new())
            .await
            .map(|w| w.url)
    })
}

fn race(clock: &Arc<ManualClock>) -> Race {
    let mut r = Race::new(clock.clone(), RelayWinnerCache::new());
    r.roles = standby(&[S]);
    r
}

#[tokio::test]
async fn a_primary_that_answers_in_600_ms_leaves_the_standby_undialed() {
    let clock = ManualClock::new();
    let script = Script::new(&clock, &[(P, Path::Answer(ANSWER)), (S, Path::Answer(MS))]);
    // The standby relay is listed first: its role decides, not its place.
    let task = open(&race(&clock), &script, &[], &[S, P], &[]);
    // the race's bound, the standby wait and the primary's answer
    clock.wait_for_sleepers(3).await;
    clock.advance(ANSWER);
    assert_eq!(soon(task).await.unwrap().unwrap(), P);
    assert!(script.at(S).is_empty());
}

#[tokio::test]
async fn after_a_standby_win_the_next_dial_still_starts_with_the_primary() {
    let clock = ManualClock::new();
    let race = race(&clock);
    let outage = [
        (D, Path::Hang),
        (P, Path::Fail),
        (S, Path::Answer(Duration::ZERO)),
    ];
    let script = Script::new(&clock, &outage);
    let task = open(&race, &script, &[D], &[P, S], &[]);
    // the bound and the two relays' waits for the direct candidate
    clock.wait_for_sleepers(3).await;
    clock.advance(Duration::from_millis(100));
    assert_eq!(soon(task).await.unwrap().unwrap(), S);
    assert!(race.winners.relay_won_last("n"));

    let healthy = [
        (D, Path::Hang),
        (P, Path::Answer(ANSWER)),
        (S, Path::Answer(MS)),
    ];
    let script = Script::new(&clock, &healthy);
    let from = clock.elapsed().as_millis();
    clock.wait_for_at_most_sleepers(0).await;
    let task = open(&race, &script, &[D], &[P, S], &[]);
    clock.wait_for_sleepers(3).await;
    clock.advance(ANSWER);
    assert_eq!(soon(task).await.unwrap().unwrap(), P);
    assert_eq!(
        script.at(P),
        [from],
        "the winner cache still skips the direct head start"
    );
    assert!(script.at(S).is_empty());
}

#[tokio::test]
async fn failed_primaries_hand_over_at_once_and_a_silent_one_after_3500_ms() {
    for failure in [
        Path::Fail,
        Path::Code(1006),
        Path::Code(close_code::OFFLINE),
    ] {
        let clock = ManualClock::new();
        let script = Script::new(
            &clock,
            &[
                (P, failure),
                (Q, failure),
                (F, failure),
                (S, Path::Answer(Duration::ZERO)),
            ],
        );
        let won = soon(open(&race(&clock), &script, &[], &[P, Q, S], &[F])).await;
        assert_eq!(won.unwrap().unwrap(), S);
        assert_eq!(script.at(S), [0]);
        assert_eq!(script.at(F).len(), 1, "every primary relay was tried first");
    }

    let clock = ManualClock::new();
    let script = Script::new(
        &clock,
        &[
            (P, Path::Hang),
            (Q, Path::Fail),
            (S, Path::Answer(Duration::ZERO)),
        ],
    );
    let task = open(&race(&clock), &script, &[], &[P, Q, S], &[]);
    // the bound, the later relay's head start and the standby wait
    clock.wait_for_sleepers(3).await;
    clock.advance(Duration::from_millis(250));
    clock.wait_for_at_most_sleepers(2).await;
    let wait = STANDBY_PRIMARY_FAILOVER_TIMEOUT;
    assert_eq!(clock.next_sleep(), Some(wait - Duration::from_millis(250)));
    assert!(script.at(S).is_empty());
    clock.advance(wait - Duration::from_millis(250));
    assert_eq!(soon(task).await.unwrap().unwrap(), S);
    assert_eq!(script.at(S), [3500]);
}

#[tokio::test]
async fn a_standby_only_node_uses_it_without_a_wait() {
    let clock = ManualClock::new();
    let script = Script::new(&clock, &[(S, Path::Answer(Duration::ZERO))]);
    let won = soon(open(&race(&clock), &script, &[], &[S], &[])).await;
    assert_eq!(won.unwrap().unwrap(), S);
    assert_eq!(script.at(S), [0]);
}

#[tokio::test]
async fn a_primary_4404_does_not_wake_a_standby_that_is_cooling_down() {
    let clock = ManualClock::new();
    let (offline, waits) = (OfflineMemory::new(clock.clone()), backoff(&clock));
    let gone = Path::Code(close_code::OFFLINE);
    let script = Script::new(&clock, &[(P, gone), (S, gone)]);
    let dial = |script: &Arc<Script>| {
        let mut r = race(&clock);
        let off = offline.dial("n", "peer", OFFLINE_MAX_WAIT, "");
        r.offline = Some(Arc::clone(&off));
        r.standby = Some(waits.dial("peer"));
        (open(&r, script, &[], &[P, S], &[]), off)
    };
    for n in 0..6 {
        let (task, off) = dial(&script);
        let err = soon(task).await.unwrap().unwrap_err();
        assert!(matches!(err, RaceError::Start(e) if e.code() == close_code::OFFLINE));
        assert_eq!(
            off.all_relays_offline(),
            n > 0,
            "a cooling standby counts as offline"
        );
        clock.advance(Duration::from_secs(9));
    }
    assert_eq!(script.at(S), [0], "54 s of dials reach the standby once");
    assert!(
        script.at(P).len() > 2,
        "the primary keeps its own, shorter wait"
    );
    clock.advance(Duration::from_secs(6));
    assert!(soon(dial(&script).0).await.unwrap().is_err());
    assert_eq!(script.at(S), [0, 60_000]);
    assert_eq!(waits.wait_left("peer"), 2 * STANDBY_FIRST_WAIT);

    // The primaries go down: the peer may be on the standby by now, so the long wait gives way.
    clock.advance(OFFLINE_MAX_WAIT);
    let outage = Script::new(
        &clock,
        &[(P, Path::Fail), (S, Path::Answer(Duration::ZERO))],
    );
    assert_eq!(soon(dial(&outage).0).await.unwrap().unwrap(), S);
    assert_eq!(
        waits.wait_left("peer"),
        Duration::ZERO,
        "reached: forgotten"
    );
}

// ---- the socket race ----

#[derive(Clone, Copy, PartialEq)]
enum Relay {
    /// Answers the ping once released.
    Pong,
    /// Closes with this code.
    Close(u16),
    /// Answers the upgrade with HTTP 503.
    Unavailable,
}

/// A loopback relay that counts its connections.
struct Server {
    url: String,
    dials: Arc<AtomicUsize>,
    pinged: Arc<Notify>,
    release: Arc<Notify>,
}

impl Server {
    async fn start(kind: Relay) -> Self {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let me = Self {
            url: format!("http://{}", l.local_addr().unwrap()),
            dials: Arc::default(),
            pinged: Arc::default(),
            release: Arc::default(),
        };
        let (dials, pinged, release) = (me.dials.clone(), me.pinged.clone(), me.release.clone());
        tokio::spawn(async move {
            while let Ok((mut tcp, _)) = l.accept().await {
                dials.fetch_add(1, Ordering::SeqCst);
                let (pinged, release) = (pinged.clone(), release.clone());
                tokio::spawn(async move {
                    if kind == Relay::Unavailable {
                        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
                        let _ = tcp.read(&mut [0u8; 2048]).await;
                        let no = "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\n\r\n";
                        let _ = tcp.write_all(no.as_bytes()).await;
                        return;
                    }
                    let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
                    if let Relay::Close(code) = kind {
                        let frame = CloseFrame {
                            code: code.into(),
                            reason: "".into(),
                        };
                        let _ = ws.close(Some(frame)).await;
                        while let Some(Ok(_)) = ws.next().await {}
                        return;
                    }
                    while let Some(Ok(m)) = ws.next().await {
                        if m == Message::text("ping") {
                            pinged.notify_one();
                            release.notified().await;
                            let _ = ws.send(Message::text("pong")).await;
                        }
                    }
                });
            }
        });
        me
    }

    fn dials(&self) -> usize {
        self.dials.load(Ordering::SeqCst)
    }
}

type Dialing = tokio::task::JoinHandle<Result<String, LinkError>>;

fn dial(
    clock: &Arc<ManualClock>,
    primary: &Server,
    second: &Server,
    waits: &StandbyBackoff,
) -> Dialing {
    let env = NetEnv {
        clock: clock.clone(),
        ..NetEnv::system()
    };
    let racer = Racer {
        roles: standby(&[&second.url]),
        standby: Some(waits.dial("peer")),
        ..Racer::default()
    };
    let relays = vec![second.url.clone(), primary.url.clone()];
    tokio::spawn(async move {
        racer
            .dial(&env, &relays, &"a".repeat(52), &DialOptions::default())
            .await
            .map(|(_, won)| won)
    })
}

/// Bounds a wait, so a race that never ends fails; nothing asserts how long it took.
async fn soon<T>(f: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(10), f)
        .await
        .expect("the race and its relays settle")
}

#[tokio::test]
async fn the_socket_race_leaves_the_standby_undialed_while_the_primary_answers() {
    let (p, st) = (
        Server::start(Relay::Pong).await,
        Server::start(Relay::Pong).await,
    );
    let clock = ManualClock::new();
    st.release.notify_one();
    let task = dial(&clock, &p, &st, &backoff(&clock));
    soon(p.pinged.notified()).await;
    clock.advance(ANSWER);
    p.release.notify_one();
    assert_eq!(soon(task).await.unwrap().unwrap(), p.url);
    assert_eq!(st.dials(), 0);
}

#[tokio::test]
async fn the_socket_race_fails_over_at_once_or_after_3500_ms_of_silence() {
    for failure in [
        Relay::Unavailable,
        Relay::Close(1011),
        Relay::Close(close_code::OFFLINE),
    ] {
        let (p, st) = (
            Server::start(failure).await,
            Server::start(Relay::Pong).await,
        );
        let clock = ManualClock::new();
        st.release.notify_one();
        let won = soon(dial(&clock, &p, &st, &backoff(&clock))).await;
        assert_eq!(won.unwrap().unwrap(), st.url);
        assert_eq!(
            clock.elapsed(),
            Duration::ZERO,
            "no wait for the hang timer"
        );
    }

    let (p, st) = (
        Server::start(Relay::Pong).await,
        Server::start(Relay::Pong).await,
    );
    let clock = ManualClock::new();
    st.release.notify_one();
    let task = dial(&clock, &p, &st, &backoff(&clock));
    soon(p.pinged.notified()).await;
    clock.advance(STANDBY_PRIMARY_FAILOVER_TIMEOUT - MS);
    assert_eq!(clock.next_sleep(), Some(MS), "the standby still waits");
    assert_eq!(st.dials(), 0);
    clock.advance(MS);
    assert_eq!(soon(task).await.unwrap().unwrap(), st.url);
}

#[tokio::test]
async fn the_socket_race_keeps_the_standby_cooldown() {
    let gone = Relay::Close(close_code::OFFLINE);
    let (p, st) = (Server::start(gone).await, Server::start(gone).await);
    let clock = ManualClock::new();
    let waits = backoff(&clock);
    for _ in 0..3 {
        let err = soon(dial(&clock, &p, &st, &waits)).await.unwrap();
        assert_eq!(err.unwrap_err().code(), close_code::OFFLINE);
    }
    assert_eq!((p.dials(), st.dials()), (3, 1));
    assert_eq!(waits.wait_left("peer"), STANDBY_FIRST_WAIT);
}
