//! Deterministic tests for Pen 2 DialMemory (24h TTL, bounded LRU cap, eviction on failure,
//! network fingerprint switch, and pathrace candidate ordering) using ManualClock.

use futures_util::future::BoxFuture;
use goat2_pen_net::clock::{Cancel, ManualClock};
use goat2_pen_net::conn::{BoxConn, LinkError, pipe};
use goat2_pen_net::limits::{DIAL_MEMORY_HEAD_START, DIAL_MEMORY_MAX_ENTRIES, DIAL_MEMORY_TTL};
use goat2_pen_net::pathrace::dial_memory::DialMemory;
use goat2_pen_net::pathrace::plan::RelayWinnerCache;
use goat2_pen_net::pathrace::runtime::{PathDialer, Pending, Race, StartError, StartFn};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| (*x).to_owned()).collect()
}

#[test]
fn dial_memory_ttl_eviction_network_switch_and_ordering() {
    let clock = ManualClock::new();
    let mem = DialMemory::new(clock.clone());
    let cands = s(&[
        "ws://10.0.0.1:443",
        "ws://10.0.0.2:443",
        "ws://10.0.0.3:443",
    ]);

    // Cold start preserves order and deduplicates.
    let (ordered, remembered) = mem.order_candidates(
        "peer-a",
        "wifi-home",
        &s(&[
            "ws://10.0.0.1:443",
            "ws://10.0.0.2:443",
            "ws://10.0.0.1:443",
            "ws://10.0.0.3:443",
        ]),
    );
    assert_eq!(remembered, None);
    assert_eq!(ordered, cands);

    // Empty peer or candidate is ignored.
    mem.record("", "wifi-home", &cands[2]);
    mem.record("peer-a", "wifi-home", "");
    assert!(mem.is_empty());

    // Record winner -> prioritized first without removing fallback candidates.
    mem.record("peer-a", "wifi-home", &cands[2]);
    let (ordered, remembered) = mem.order_candidates("peer-a", "wifi-home", &cands);
    assert_eq!(remembered.as_deref(), Some(cands[2].as_str()));
    assert_eq!(
        ordered,
        vec![cands[2].clone(), cands[0].clone(), cands[1].clone()]
    );

    // Unadvertised winner is never injected.
    let (ordered, remembered) = mem.order_candidates("peer-a", "wifi-home", &cands[..2]);
    assert_eq!(remembered, None);
    assert_eq!(ordered, cands[..2].to_vec());

    // Network fingerprint mismatch does NOT prioritize another network's candidate.
    let (ordered, remembered) = mem.order_candidates("peer-a", "cell-lte", &cands);
    assert_eq!(remembered, None);
    assert_eq!(ordered, cands);

    // Lookup just before 24h succeeds and does not extend TTL.
    clock.advance(DIAL_MEMORY_TTL - Duration::from_secs(1));
    assert_eq!(
        mem.lookup("peer-a", "wifi-home").as_deref(),
        Some(cands[2].as_str())
    );

    // At 24h, entry expires and is lazily removed.
    clock.advance(Duration::from_secs(1));
    assert_eq!(mem.lookup("peer-a", "wifi-home"), None);
    assert!(mem.is_empty());

    // Compare-and-evict on failure only removes matching candidate.
    mem.record("peer-a", "wifi-home", &cands[1]);
    assert!(!mem.evict_on_failure("peer-a", "wifi-home", &cands[0]));
    assert_eq!(
        mem.lookup("peer-a", "wifi-home").as_deref(),
        Some(cands[1].as_str())
    );
    assert!(mem.evict_on_failure("peer-a", "wifi-home", &cands[1]));
    assert_eq!(mem.lookup("peer-a", "wifi-home"), None);

    // OnNetworkChange evicts mismatched fingerprints immediately.
    mem.record("peer-a", "wifi-home", &cands[0]);
    mem.record("peer-b", "wifi-office", &cands[1]);
    mem.record("peer-c", "cell-lte", &cands[2]);
    assert_eq!(mem.on_network_change("cell-lte"), 2);
    assert_eq!(mem.lookup("peer-a", "wifi-home"), None);
    assert_eq!(
        mem.lookup("peer-c", "cell-lte").as_deref(),
        Some(cands[2].as_str())
    );
}

#[test]
fn dial_memory_enforces_strict_cap_with_lru_eviction() {
    let clock = ManualClock::new();
    let mem = DialMemory::with_limits(clock.clone(), DIAL_MEMORY_TTL, 3);

    mem.record("p1", "fp", "ws://10.0.0.1:443");
    mem.record("p2", "fp", "ws://10.0.0.2:443");
    mem.record("p3", "fp", "ws://10.0.0.3:443");

    // In-place update does not evict other entries.
    mem.record("p1", "fp", "ws://10.0.0.11:443");
    assert_eq!(mem.len(), 3);
    // Lookup p2 promotes it to MRU so p3 is LRU.
    assert_eq!(mem.lookup("p2", "fp").as_deref(), Some("ws://10.0.0.2:443"));
    // Inserting p4 evicts p3.
    mem.record("p4", "fp", "ws://10.0.0.4:443");
    assert_eq!(mem.len(), 3);
    assert_eq!(mem.lookup("p3", "fp"), None);
    assert_eq!(
        mem.lookup("p1", "fp").as_deref(),
        Some("ws://10.0.0.11:443")
    );
    assert_eq!(mem.lookup("p4", "fp").as_deref(), Some("ws://10.0.0.4:443"));

    // Default cap DIAL_MEMORY_MAX_ENTRIES is strictly enforced.
    let full = DialMemory::new(clock);
    for i in 0..DIAL_MEMORY_MAX_ENTRIES + 25 {
        full.record(
            &format!("peer-{i}"),
            "fp",
            &format!("ws://10.0.0.{}:443", i % 250 + 1),
        );
    }
    assert_eq!(full.len(), DIAL_MEMORY_MAX_ENTRIES);
}

#[derive(Clone, Copy)]
enum Mode {
    Answer,
    Fail,
    Hang,
}

struct ScriptDialer {
    clock: Arc<ManualClock>,
    modes: Mutex<HashMap<String, Mode>>,
    dialed: Mutex<Vec<(String, u128)>>,
}

impl ScriptDialer {
    fn new(clock: &Arc<ManualClock>, entries: &[(&str, Mode)]) -> Arc<Self> {
        Arc::new(Self {
            clock: clock.clone(),
            modes: Mutex::new(entries.iter().map(|(u, m)| ((*u).to_owned(), *m)).collect()),
            dialed: Mutex::new(Vec::new()),
        })
    }

    fn set(&self, url: &str, mode: Mode) {
        self.modes
            .lock()
            .expect("modes")
            .insert(url.to_owned(), mode);
    }

    fn take_dialed(&self) -> Vec<(String, u128)> {
        std::mem::take(&mut *self.dialed.lock().expect("dialed"))
    }

    fn dial_one(&self, url: String) -> BoxFuture<'static, Result<BoxConn, LinkError>> {
        self.dialed
            .lock()
            .expect("dialed")
            .push((url.clone(), self.clock.elapsed().as_millis()));
        let mode = self
            .modes
            .lock()
            .expect("modes")
            .get(&url)
            .copied()
            .unwrap_or(Mode::Fail);
        Box::pin(async move {
            match mode {
                Mode::Answer => {
                    let (a, b) = pipe();
                    b.send(b"ok").await.expect("send");
                    Ok(a)
                }
                Mode::Fail => Err(LinkError::Failed("refused".into())),
                Mode::Hang => std::future::pending().await,
            }
        })
    }
}

impl PathDialer for ScriptDialer {
    fn dial_relay(
        &self,
        url: String,
        _node_id: String,
    ) -> BoxFuture<'static, Result<BoxConn, LinkError>> {
        self.dial_one(url)
    }

    fn dial_direct(
        &self,
        url: String,
        _node_id: String,
    ) -> BoxFuture<'static, Result<BoxConn, LinkError>> {
        self.dial_one(url)
    }
}

struct OkPending(BoxConn);

impl Pending for OkPending {
    type Secure = BoxConn;

    fn confirm(self) -> BoxFuture<'static, Result<BoxConn, StartError>> {
        Box::pin(async move { Ok(self.0) })
    }

    fn abort(self, _code: u16) -> BoxFuture<'static, ()> {
        Box::pin(async {})
    }

    fn close_secure(_sec: BoxConn, _code: u16) -> BoxFuture<'static, ()> {
        Box::pin(async {})
    }
}

fn ok_start() -> StartFn<OkPending> {
    Arc::new(|c| {
        Box::pin(async move {
            let _ = c.recv().await.map_err(StartError::Link)?;
            Ok(OkPending(c))
        })
    })
}

#[tokio::test]
async fn race_prioritizes_remembered_direct_and_evicts_on_failure_and_relay_win() {
    let clock = ManualClock::new();
    let mut race = Race::new(clock.clone(), RelayWinnerCache::new());
    race.network_fingerprint = "wifi-a".to_owned();
    assert_eq!(race.dial_memory_head_start, DIAL_MEMORY_HEAD_START);

    let d1 = "ws://10.0.0.1:443";
    let d2 = "ws://10.0.0.2:443";
    let r1 = "https://relay.example";
    let dialer = ScriptDialer::new(
        &clock,
        &[(d1, Mode::Hang), (d2, Mode::Answer), (r1, Mode::Answer)],
    );
    let owner = Cancel::new();

    // Race 1: cold start dials both direct candidates; d2 wins and is remembered.
    let win = race
        .open(
            dialer.clone(),
            &s(&[d1, d2]),
            &s(&[r1]),
            &[],
            "node-1",
            ok_start(),
            &owner,
        )
        .await
        .expect("race 1");
    assert_eq!(win.url, d2);
    assert_eq!(
        race.dial_memory.lookup("node-1", "wifi-a").as_deref(),
        Some(d2)
    );
    let _ = dialer.take_dialed();

    // Race 2: d2 is remembered -> d2 wins immediately without dialing stale d1!
    let win = race
        .open(
            dialer.clone(),
            &s(&[d1, d2]),
            &s(&[r1]),
            &[],
            "node-1",
            ok_start(),
            &owner,
        )
        .await
        .expect("race 2");
    assert_eq!(win.url, d2);
    let dialed = dialer.take_dialed();
    assert_eq!(
        dialed.len(),
        1,
        "only remembered winner should be dialed: {dialed:?}"
    );
    assert_eq!(dialed[0].0, d2);

    // Race 3: remembered d2 now fails -> immediately evicted and fallback d1 starts at t=0 without waiting 25ms!
    dialer.set(d2, Mode::Fail);
    dialer.set(d1, Mode::Answer);
    let win = race
        .open(
            dialer.clone(),
            &s(&[d1, d2]),
            &s(&[r1]),
            &[],
            "node-1",
            ok_start(),
            &owner,
        )
        .await
        .expect("race 3");
    assert_eq!(win.url, d1);
    assert_eq!(
        race.dial_memory.lookup("node-1", "wifi-a").as_deref(),
        Some(d1)
    );
    let dialed = dialer.take_dialed();
    assert_eq!(dialed[0].0, d2);
    assert_eq!(dialed[1].0, d1);
    assert_eq!(
        dialed[1].1, 0,
        "fallback direct must wake immediately on remembered failure"
    );

    // Race 4: remembered d1 hangs and relay wins -> compare-and-evict removes d1 on wifi-a, keeping wifi-b.
    race.dial_memory.record("node-1", "wifi-b", d2);
    dialer.set(d1, Mode::Hang);
    let d1_only = s(&[d1]);
    let r1_only = s(&[r1]);
    let mut fut = Box::pin(race.open(
        dialer.clone(),
        &d1_only,
        &r1_only,
        &[],
        "node-1",
        ok_start(),
        &owner,
    ));
    tokio::select! {
        _ = &mut fut => panic!("should wait for direct head start"),
        () = clock.wait_for_sleepers(2) => {} // race timeout + direct head start
    }
    clock.advance(race.head_starts.direct);
    let win = fut.await.expect("race 4 relay win");
    assert_eq!(win.url, r1);
    assert_eq!(race.dial_memory.lookup("node-1", "wifi-a"), None);
    assert_eq!(
        race.dial_memory.lookup("node-1", "wifi-b").as_deref(),
        Some(d2)
    );

    // Race 5: caller cancellation while remembered candidate hangs does NOT evict healthy entry.
    race.dial_memory.record("node-2", "wifi-a", d1);
    let cancel_owner = Cancel::new();
    let mut fut = Box::pin(race.open(
        dialer.clone(),
        &d1_only,
        &[],
        &[],
        "node-2",
        ok_start(),
        &cancel_owner,
    ));
    tokio::select! {
        _ = &mut fut => panic!("should hang until cancelled"),
        () = clock.wait_for_sleepers(1) => {}
    }
    cancel_owner.cancel();
    let Err(err) = fut.await else {
        panic!("expected cancelled race");
    };
    assert_eq!(err, goat2_pen_net::pathrace::runtime::RaceError::Canceled);
    assert_eq!(
        race.dial_memory.lookup("node-2", "wifi-a").as_deref(),
        Some(d1),
        "caller cancellation must not evict remembered candidate"
    );
}
