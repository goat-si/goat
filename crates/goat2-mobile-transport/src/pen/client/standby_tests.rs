//! Whole dials on tokio's paused clock with scripted links in place of the network: when a standby relay is dialed, and
//! when it is not.

use super::outer::{NodeKeepalive, start_outer_link};
use super::*;
use crate::liveness::Liveness;
use crate::pen::dial_policy::DialPolicy;
use crate::pen::direct_hints::LOAD_WAIT;
use crate::pen::identity::PenIdentity;
use crate::pen::noise::ResponderHandshake;
use crate::pen::pathrace::{RelayWinnerCache, STANDBY_PRIMARY_FAILOVER_TIMEOUT};
use crate::pen::standby_backoff::{
    STANDBY_FIRST_WAIT, STANDBY_OUTAGE_WAIT, StandbyBackoff, StandbyEntry, StandbyFile,
    StandbyStore,
};
use crate::pen::wire::relay_key;
use futures_util::{SinkExt, StreamExt};
use std::collections::HashMap;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};
use tokio::sync::Notify;
use tokio::time::Instant;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, Role};

const D: &str = "10.0.0.5:7000";
const P: &str = "https://primary.example";
const Q: &str = "https://second.example";
const F: &str = "https://fallback.example";
const S: &str = "https://standby.example";
const NOW: Duration = Duration::ZERO;
const ANSWER: Duration = Duration::from_millis(600);

#[derive(Debug, Clone, Copy)]
enum Path {
    /// The machine answers message 1 this long after the dial.
    Answer(Duration),
    /// The same, but the socket is gone before the phone confirms.
    AnswerAndDrop(Duration),
    /// The dial fails without a code (DNS, TCP, TLS, HTTP 5xx).
    Refused,
    /// The relay opens the socket and closes it with this code after message 1.
    Close(u16),
    /// The relay opens the socket and answers with a message 2 that does not verify.
    Forged,
    /// The dial never ends.
    Hang,
    /// The relay opens the socket and says nothing.
    Silent,
}

/// A machine, the paths to it and a phone. Dials are recorded with their time since the phone's start.
struct World {
    node: Arc<PenIdentity>,
    phone: PenIdentity,
    paths: Arc<Mutex<HashMap<String, Path>>>,
    dialed: Arc<Mutex<Vec<(String, Duration)>>>,
    began: Instant,
    policy: DialPolicy,
    winners: RelayWinnerCache,
}

async fn link(path: Path, node: Arc<PenIdentity>) -> Result<OuterLink, PenClientError> {
    match path {
        Path::Answer(after) | Path::AnswerAndDrop(after) => {
            // discipline-allow: test-fixed-sleep tokio's paused clock, which moves by itself while every task waits
            tokio::time::sleep(after).await;
        }
        Path::Refused => return Err(PenClientError::Transport("tcp connect failed".into())),
        Path::Hang => std::future::pending().await,
        Path::Close(_) | Path::Forged | Path::Silent => {}
    }
    let (ours, theirs) = tokio::io::duplex(64 * 1024);
    tokio::spawn(async move {
        let mut ws = WebSocketStream::from_raw_socket(theirs, Role::Server, None).await;
        let Some(Ok(Message::Binary(msg1))) = ws.next().await else {
            return;
        };
        let answer = match path {
            Path::Answer(_) | Path::AnswerAndDrop(_) => {
                let id = node.node_id();
                let hs = ResponderHandshake::read_message1(
                    ChannelTag::Release,
                    &node,
                    &id,
                    &msg1,
                    PqMode::Off,
                )
                .expect("message 1");
                let (msg2, _) = hs.write_message2(None, [7; 32], None).expect("message 2");
                Message::Binary(msg2.into())
            }
            Path::Close(code) => Message::Close(Some(CloseFrame {
                code: code.into(),
                reason: "".into(),
            })),
            Path::Forged => Message::Binary(vec![1; 48].into()),
            _ => std::future::pending().await,
        };
        let _ = ws.send(answer).await;
        if matches!(path, Path::AnswerAndDrop(_)) {
            return;
        }
        while let Some(Ok(_)) = ws.next().await {}
    });
    let ws = WebSocketStream::from_raw_socket(ours, Role::Client, None).await;
    Ok(start_outer_link(
        ws,
        false,
        NodeKeepalive::EverySecond,
        OUTER_WRITE_TIMEOUT,
        &Liveness::process(),
        Instant::now(),
    ))
}

impl World {
    fn new(paths: &[(&str, Path)]) -> Self {
        let began = Instant::now();
        let mut policy = DialPolicy::new(Arc::new(move || {
            SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000) + began.elapsed()
        }));
        policy.set_standby_relays(&[S.into()]);
        let node = Arc::new(PenIdentity::generate().expect("node"));
        let (dialed, scripted) = (Arc::default(), Arc::default());
        let me = Self {
            node: Arc::clone(&node),
            phone: PenIdentity::generate().expect("phone"),
            paths: Arc::clone(&scripted),
            dialed: Arc::clone(&dialed),
            began,
            policy: policy.clone(),
            winners: RelayWinnerCache::new(),
        };
        me.set(paths);
        policy.connect = Some(Arc::new(move |url: String| {
            let key = relay_key(&url);
            let path = scripted.lock().unwrap()[&key];
            dialed.lock().unwrap().push((key, began.elapsed()));
            Box::pin(link(path, Arc::clone(&node)))
        }));
        Self { policy, ..me }
    }

    fn set(&self, paths: &[(&str, Path)]) {
        let mut held = self.paths.lock().unwrap();
        for (url, path) in paths {
            let url = if *url == D {
                format!("ws://{D}")
            } else {
                (*url).to_owned()
            };
            held.insert(relay_key(&url), *path);
        }
    }

    /// How long after `from` each dial of `relay` started.
    fn dials(&self, relay: &str, from: Duration) -> Vec<Duration> {
        let key = relay_key(relay);
        let all = self.dialed.lock().unwrap();
        all.iter()
            .filter(|(k, at)| *k == key && *at >= from)
            .map(|(_, at)| *at - from)
            .collect()
    }

    fn now(&self) -> Duration {
        self.began.elapsed()
    }

    /// A point in time no earlier dial shares.
    async fn mark(&self) -> Duration {
        self.wait(Duration::from_millis(1)).await;
        self.now()
    }

    async fn wait(&self, d: Duration) {
        tokio::time::advance(d).await;
    }

    async fn dial_all(
        &self,
        direct: &[&str],
        relays: &[&str],
        fallback: &[&str],
    ) -> Result<PenDialed, PenClientError> {
        let list = |v: &[&str]| v.iter().map(|x| (*x).to_owned()).collect();
        let opts = PenDialOptions {
            channel: ChannelTag::Release,
            node_id: self.node.node_id(),
            remote_noise_pub: *self.node.noise_pub(),
            relays: list(relays),
            direct: list(direct),
            service: "goat2".into(),
            ws_path: "/ws".into(),
            pq_mode: PqMode::Off,
            offer_rekey: true,
            ask_refusal: true,
            timeout: Duration::from_secs(15),
            allow_loopback_direct: false,
            enforce_relay_allowlist: false,
            fallback_relays: list(fallback),
        };
        dial_session_with(
            &self.policy,
            &opts,
            &listed_session(&opts),
            &self.phone,
            &self.winners,
            &CachedHints::default(),
            &Notify::new(),
            &AtomicBool::new(false),
            DialLegs::default(),
        )
        .await
    }

    /// The relay that carried a dial over `relays`.
    async fn dial(&self, relays: &[&str]) -> Result<String, PenClientError> {
        self.dial_all(&[], relays, &[])
            .await
            .map(|d| d.relay.expect("a relay"))
    }
}

#[tokio::test(start_paused = true)]
async fn a_primary_that_answers_in_600_ms_leaves_the_standby_undialed() {
    let w = World::new(&[(P, Path::Answer(ANSWER)), (S, Path::Answer(NOW))]);
    // The standby relay is listed first: its role decides, not its place.
    assert_eq!(w.dial(&[S, P]).await.unwrap(), P);
    assert!(w.dials(S, NOW).is_empty());
    // A compiled fallback relay may stand by as well, and a primary one is no reason to dial it.
    w.set(&[(P, Path::Hang), (F, Path::Answer(ANSWER))]);
    let d = w.dial_all(&[], &[P], &[S, F]).await.unwrap();
    assert_eq!(d.relay.as_deref(), Some(F));
    assert!(w.dials(S, NOW).is_empty());
}

#[tokio::test(start_paused = true)]
async fn after_a_standby_win_the_next_dial_still_starts_with_the_primary() {
    let w = World::new(&[(D, Path::Hang), (P, Path::Refused), (S, Path::Answer(NOW))]);
    let d = w.dial_all(&[D], &[S, P], &[]).await.unwrap();
    assert_eq!(d.relay.as_deref(), Some(S));
    assert_eq!(d.primary.as_deref(), Some(P), "where failback moves it");
    assert!(w.winners.relay_won_last(&w.node.node_id()));

    w.set(&[(P, Path::Answer(ANSWER))]);
    let from = w.mark().await;
    let d = w.dial_all(&[D], &[S, P], &[]).await.unwrap();
    assert_eq!(d.relay.as_deref(), Some(P));
    assert_eq!(w.dials(P, from), [NOW], "no direct head start");
    assert!(w.dials(S, from).is_empty());
}

#[tokio::test(start_paused = true)]
async fn the_standby_is_dialed_at_once_when_every_primary_failed() {
    for failed in [
        Path::Refused,
        Path::Close(close_code::OFFLINE),
        Path::Close(close_code::CAPS),
        Path::Forged,
    ] {
        let w = World::new(&[(P, failed), (Q, failed), (S, Path::Answer(NOW))]);
        assert_eq!(w.dial(&[P, Q, S]).await.unwrap(), S, "{failed:?}");
        assert_eq!(w.dials(S, NOW), [NOW], "{failed:?}");
    }
    // One primary that may still answer holds it back.
    let w = World::new(&[
        (P, Path::Refused),
        (Q, Path::Answer(ANSWER)),
        (S, Path::Answer(NOW)),
    ]);
    assert_eq!(w.dial(&[P, Q, S]).await.unwrap(), Q);
    assert!(w.dials(S, NOW).is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_silent_primary_gives_way_after_3_5_s() {
    assert_eq!(STANDBY_PRIMARY_FAILOVER_TIMEOUT.as_millis(), 3500);
    for silent in [Path::Hang, Path::Silent] {
        let w = World::new(&[(P, silent), (F, silent), (S, Path::Answer(NOW))]);
        let d = w.dial_all(&[], &[P, S], &[F]).await.unwrap();
        assert_eq!(d.relay.as_deref(), Some(S), "{silent:?}");
        assert_eq!(w.dials(S, NOW), [STANDBY_PRIMARY_FAILOVER_TIMEOUT]);
    }
}

#[tokio::test(start_paused = true)]
async fn standby_relays_alone_are_dialed_like_any_relay() {
    let w = World::new(&[(S, Path::Answer(NOW))]);
    let d = w.dial_all(&[], &[S], &[]).await.unwrap();
    assert_eq!(d.primary.as_deref(), Some(S));
    assert_eq!(w.dials(S, NOW), [NOW]);
}

#[tokio::test(start_paused = true)]
async fn a_primary_4404_does_not_wake_the_standby_during_its_wait_even_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let keep = |b: &StandbyBackoff| {
        b.attach(Arc::new(StandbyFile::new(dir.path().join("standby.json"))));
    };
    let off = Path::Close(close_code::OFFLINE);
    let mut w = World::new(&[(P, off), (S, off)]);
    keep(w.policy.standby());
    let started = w.now();
    for _ in 0..3 {
        let err = w.dial(&[P, S]).await.unwrap_err();
        assert!(matches!(err, PenClientError::Offline), "{err}");
    }
    assert_eq!(w.dials(S, started), [NOW]);
    assert_eq!(w.dials(P, started).len(), 2, "then its 4404 is remembered");

    // The app starts again: only the file is left.
    let mut policy = DialPolicy::new(Arc::new({
        let began = w.began;
        move || SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000) + began.elapsed()
    }));
    policy.set_standby_relays(&[S.into()]);
    policy.connect = w.policy.connect.clone();
    w.policy = policy;
    keep(w.policy.standby());
    w.wait(STANDBY_FIRST_WAIT - Duration::from_secs(1)).await;
    let from = w.mark().await;
    w.dial(&[P, S]).await.unwrap_err();
    assert_eq!(w.dials(P, from).len(), 1);
    assert!(w.dials(S, from).is_empty(), "59 s of the 60 passed");

    // The wait over, one dial goes there again, and the next wait is twice as long.
    w.wait(Duration::from_secs(1)).await;
    w.dial(&[P, S]).await.unwrap_err();
    assert_eq!(w.dials(S, from).len(), 1);
    let node = w.node.node_id();
    assert_eq!(w.policy.standby().wait_left(&node), 2 * STANDBY_FIRST_WAIT);

    // Reaching the machine on any path ends the wait at once.
    w.set(&[(D, Path::Answer(NOW))]);
    w.dial_all(&[D], &[P, S], &[]).await.unwrap();
    assert_eq!(w.policy.standby().wait_left(&node), NOW);
    let from = w.mark().await;
    w.dial(&[P, S]).await.unwrap_err();
    assert_eq!(w.dials(S, from).len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_dial_right_after_the_start_waits_for_the_saved_waits() {
    let dir = tempfile::tempdir().unwrap();
    let file = || Arc::new(StandbyFile::new(dir.path().join("standby.json")));
    let off = Path::Close(close_code::OFFLINE);
    let w = World::new(&[(P, off), (S, off)]);
    let node = w.node.node_id();
    let entry = StandbyEntry {
        peer: node,
        wait_secs: 3600,
        next_allowed_unix_secs: 1_003_600,
    };
    assert!(file().save(&[entry]));
    w.policy.standby().expect_store();
    let load = async {
        // discipline-allow: test-fixed-sleep tokio's paused clock, which moves by itself while every task waits
        tokio::time::sleep(Duration::from_millis(100)).await;
        w.policy.standby().attach(file());
    };
    let relays = [P, S];
    let (dialed, ()) = tokio::join!(w.dial(&relays), load);
    assert!(matches!(dialed, Err(PenClientError::Offline)));
    assert!(w.dials(S, NOW).is_empty());

    // A file that never arrives holds a standby dial for a moment only.
    let w = World::new(&[(P, off), (S, Path::Answer(NOW))]);
    w.policy.standby().expect_store();
    assert_eq!(w.dial(&relays).await.unwrap(), S);
    assert_eq!(w.dials(S, NOW), [LOAD_WAIT]);
}

#[tokio::test(start_paused = true)]
async fn the_retry_after_a_lost_direct_path_keeps_the_wait_its_first_race_started() {
    let off = Path::Close(close_code::OFFLINE);
    let w = World::new(&[(D, Path::AnswerAndDrop(ANSWER)), (P, off), (S, off)]);
    let err = w.dial_all(&[D], &[P, S], &[]).await.err().expect("off");
    assert!(matches!(err, PenClientError::Offline), "{err}");
    assert_eq!(w.dials(P, NOW).len(), 2, "both races asked the primary");
    assert_eq!(w.dials(S, NOW).len(), 1);
}

#[tokio::test(start_paused = true)]
async fn during_a_primary_outage_only_30_s_of_the_wait_hold() {
    for (outage, turn) in [
        (Path::Refused, NOW),
        (Path::Hang, STANDBY_PRIMARY_FAILOVER_TIMEOUT),
    ] {
        let off = Path::Close(close_code::OFFLINE);
        let w = World::new(&[(P, outage), (S, off)]);
        let _ = w.dial(&[P, S]).await;
        // the machine opens its own standby uplink within the same outage
        w.set(&[(S, Path::Answer(NOW))]);
        let ended = w.now();
        let from = w.dials(S, NOW)[0] + STANDBY_OUTAGE_WAIT + Duration::from_secs(1);
        w.wait(from - ended).await;
        assert_eq!(w.dial(&[P, S]).await.unwrap(), S, "{outage:?}");
        assert_eq!(w.dials(S, from), [turn], "{outage:?}");
    }
}
