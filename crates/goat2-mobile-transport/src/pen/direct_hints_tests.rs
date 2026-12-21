use super::*;
use std::sync::{atomic::AtomicI64, mpsc};

const N: &str = "eeeeeeeeeeeeeeeeeeeeeeeeee";
const KEY: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
const PHONE: &str = "AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE";
const NOW: i64 = 1_800_000_000_000;
const RELAY: &str = "https://goat2-pen-relay.pos090001.workers.dev";
fn config(path: Option<PathBuf>) -> (DirectHintStoreConfig, Arc<AtomicI64>) {
    let now = Arc::new(AtomicI64::new(NOW));
    let clock = now.clone();
    (
        DirectHintStoreConfig {
            path,
            channel: ChannelTag::Release,
            allow_loopback: false,
            now_ms: Arc::new(move || clock.load(Ordering::SeqCst)),
        },
        now,
    )
}
fn ask(s: &DirectHintStore, key: &str) -> (String, String) {
    let t = s.dial_token(N);
    let r = s.observe_shared(&t, N, key, PHONE, "relay", "", false);
    (t, r)
}
fn answer(s: &DirectHintStore, d: &str, r: &str) {
    let (t, a) = ask(s, KEY);
    assert!(!a.is_empty());
    s.complete_shared(&a, &t, N, KEY, PHONE, true, d, r);
}
/// A hint file in a fresh folder of its own. CI builds with a `CARGO_TARGET_DIR` outside the checkout, so the
/// checkout's `target/` may not exist, and a fixed shared path would let parallel runs overwrite each other.
fn hint_file() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("direct-addrs.json");
    (dir, path)
}

#[test]
fn incarnation_generation_and_phone_fence() {
    let (cfg, clock) = config(None);
    let s = DirectHintStore::open(cfg);
    let other = DirectHintStore::open(config(None).0);
    let (old, old_r) = ask(&other, KEY);
    let (t, r) = ask(&s, KEY);
    assert!(
        s.0.lock()
            .issued(s.0.inc, &t.replacen("v1.", "v1.+", 1), N)
            .is_none()
    );
    s.complete_shared(&format!("+{r}"), &t, N, KEY, PHONE, true, "10.0.0.1:8", "");
    s.complete_shared(&old_r, &t, N, KEY, PHONE, true, "10.0.0.1:8", "");
    s.complete_shared(&r, &t, N, KEY, PHONE, true, "10.0.0.2:8", RELAY);
    assert_eq!(s.snapshot(&old, N, KEY).0.len(), 0);
    assert_eq!(s.snapshot(&t, N, KEY).0, ["10.0.0.2:8"]);
    for phone in ["", KEY] {
        s.observe_shared(&t, N, KEY, phone, "", "", true);
    }
    assert_eq!(s.snapshot(&t, N, KEY).1, [RELAY]);
    s.observe_shared(&t, N, KEY, PHONE, "", "", true);
    clock.fetch_add(30000, Ordering::SeqCst);
    answer(&s, "10.0.0.1:8", "");
    assert!(s.snapshot(&t, N, KEY).0.is_empty());
    let fresh = s.dial_token(N);
    for i in 0..4 * MAX_NODES {
        s.forget(&i.to_string()).unwrap();
    }
    assert!(s.snapshot(&fresh, N, KEY).0.is_empty());
    assert_eq!(s.snapshot(&s.dial_token(N), N, KEY).0, ["10.0.0.1:8"]);
}

#[test]
fn cooldown_checks_reservations_key_backoff_and_reset() {
    let (cfg, clock) = config(None);
    let s = DirectHintStore::open(cfg);
    let advance = |ms| {
        clock.fetch_add(ms, Ordering::SeqCst);
    };
    let (t, old) = ask(&s, KEY);
    advance(15000);
    s.complete_shared(&old, &t, N, KEY, PHONE, true, "", "");
    advance(15000);
    let (t, old) = ask(&s, KEY);
    assert!(!old.is_empty());
    advance(30000);
    let (new, r) = ask(&s, KEY);
    assert!(!r.is_empty());
    s.complete_shared(&old, &t, N, KEY, PHONE, true, "", "");
    s.complete_shared(&r, &new, N, KEY, PHONE, false, "", "");
    advance(30000);
    for wait in [
        600, 1200, 2400, 4800, 9600, 19200, 38400, 76800, 86400, 86400,
    ] {
        answer(&s, "", RELAY);
        advance(wait * 1000 - 1);
        assert!(ask(&s, KEY).1.is_empty());
        advance(1);
    }
    answer(&s, "", "");
    advance(30000);
    assert!(!ask(&s, PHONE).1.is_empty());
    advance(30000);
    assert!(ask(&s, KEY).1.is_empty());
    s.note_network_changed();
    answer(&s, "", "");
    advance(30000);
    s.forget(N).unwrap();
    answer(&s, "", "");
    advance(30000);
    s.clear().unwrap();
    answer(&s, "10.0.0.1:8", "");
}

#[test]
fn relays_age_independently_and_cutoff_covers_dial_start() {
    let (cfg, clock) = config(None);
    let s = DirectHintStore::open(cfg);
    answer(&s, "10.0.0.1:8", RELAY);
    clock.fetch_add(30000, Ordering::SeqCst);
    let (t, r) = ask(&s, KEY);
    clock.fetch_add(10, Ordering::SeqCst);
    s.complete_shared(&r, &t, N, KEY, PHONE, true, "10.0.0.2:8", "");
    s.observe_shared(&t, N, KEY, PHONE, "relay", "10.0.0.2:8", false);
    assert_eq!(s.snapshot(&t, N, KEY).1, [RELAY]);
    clock.store(NOW + 604800000, Ordering::SeqCst);
    assert_eq!(s.snapshot(&t, N, KEY), (vec!["10.0.0.2:8".into()], vec![]));
    s.forget_stored_before(N, NOW + 29999).unwrap();
    assert_eq!(s.snapshot(&s.dial_token(N), N, KEY).0.len(), 1);
    s.forget_stored_before(N, NOW + 30000).unwrap();
    assert!(s.snapshot(&s.dial_token(N), N, KEY).0.is_empty());
}

#[test]
fn barriers_wait_for_blocked_writer_and_propagate_failure() {
    let (entered, rx) = mpsc::channel();
    let (release, gate) = mpsc::channel();
    let gate = Mutex::new(gate);
    let s = DirectHintStore::open_with_writer(
        config(Some("unused-injected".into())).0,
        Arc::new(move |_, bytes| {
            entered.send(bytes.is_some()).unwrap();
            if bytes.is_some() {
                gate.lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(10))
                    .unwrap();
            }
            Ok(())
        }),
    );
    answer(&s, "10.0.0.1:8", "");
    assert!(rx.recv_timeout(Duration::from_secs(10)).unwrap());
    let clone = s.clone();
    let forget = std::thread::spawn(move || clone.forget(N));
    // The removal is already visible in memory while the earlier
    // snapshot still holds the file lock. The barrier cannot have returned.
    let (state, _) =
        s.0.ready
            .wait_timeout_while(s.0.lock(), Duration::from_secs(10), |state| {
                state.entries.contains_key(N)
            })
            .unwrap();
    assert!(!state.entries.contains_key(N));
    assert!(!forget.is_finished());
    drop(state);
    release.send(()).unwrap();
    forget.join().unwrap().unwrap();
    assert!(!rx.recv_timeout(Duration::from_secs(10)).unwrap());
    let fail = DirectHintStore::open_with_writer(
        config(Some("unused-injected".into())).0,
        Arc::new(|_, _| Err(io::Error::other("injected"))),
    );
    assert!(fail.forget("unknown").is_err());
    assert!(fail.forget_stored_before(N, 0).is_err());
    assert!(fail.clear().is_err());
}

#[test]
fn forget_during_load_preserves_untouched_nodes_and_new_answers() {
    let (_dir, path) = hint_file();
    let other = "bbbbbbbbbbbbbbbbbbbbbbbbbb";
    let third = "cccccccccccccccccccccccccc";
    let nodes = [N, other, third].map(
        |node| serde_json::json!({"node":node,"key":KEY,"addrs":["ws://10.0.0.1:9"],"at":NOW}),
    );
    fs::write(&path, serde_json::json!({"v":1,"nodes":nodes}).to_string()).unwrap();
    let (entered, started) = mpsc::channel();
    let (release, gate) = mpsc::channel();
    let gate = Mutex::new(gate);
    let once = std::sync::atomic::AtomicBool::new(true);
    let (mut cfg, _) = config(Some(path.clone()));
    cfg.now_ms = Arc::new(move || {
        if once.swap(false, Ordering::SeqCst) {
            entered.send(()).unwrap();
            gate.lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(10))
                .unwrap();
        }
        NOW
    });
    let store = DirectHintStore::open(cfg);
    started.recv_timeout(Duration::from_secs(10)).unwrap();
    answer(&store, "10.0.0.2:9", "");
    assert_eq!(
        store.snapshot(&store.dial_token(N), N, KEY).0,
        ["10.0.0.2:9"]
    );
    let clone = store.clone();
    let (began, rx) = mpsc::sync_channel(0);
    let cleanup = std::thread::spawn(move || {
        began.send(()).unwrap();
        clone.forget(other)
    });
    rx.recv_timeout(Duration::from_secs(10)).unwrap();
    release.send(()).unwrap();
    cleanup.join().unwrap().unwrap();
    let reopened = DirectHintStore::open(config(Some(path)).0);
    for (node, want) in [
        (N, vec!["10.0.0.2:9"]),
        (other, vec![]),
        (third, vec!["10.0.0.1:9"]),
    ] {
        assert_eq!(
            reopened.snapshot(&reopened.dial_token(node), node, KEY).0,
            want
        );
    }
    reopened.clear().unwrap();
}

#[test]
fn a_forget_during_a_stalled_load_fences_at_once_and_persists_after_the_load() {
    stalled_load_cleanup(false);
}

#[test]
fn batch_cutoff_fences_both_nodes_before_a_stalled_load_and_rejects_a_late_answer() {
    stalled_load_cleanup(true);
}

fn stalled_load_cleanup(batch: bool) {
    let (_dir, path) = hint_file();
    let other = "bbbbbbbbbbbbbbbbbbbbbbbbbb";
    let second = "cccccccccccccccccccccccccc";
    let mut forget = vec![N.to_owned()];
    if batch {
        forget.push(second.to_owned());
    }
    let nodes: Vec<_> = forget
        .iter()
        .map(String::as_str)
        .chain([other])
        .map(|node| serde_json::json!({"node":node,"key":KEY,"addrs":["ws://10.0.0.1:9"],"at":NOW}))
        .collect();
    fs::write(&path, serde_json::json!({"v":1,"nodes":nodes}).to_string()).unwrap();
    let (entered, started) = mpsc::channel();
    let (release, gate) = mpsc::channel();
    let gate = Mutex::new(gate);
    let once = std::sync::atomic::AtomicBool::new(true);
    let (mut cfg, _) = config(Some(path.clone()));
    cfg.now_ms = Arc::new(move || {
        if once.swap(false, Ordering::SeqCst) {
            entered.send(()).unwrap();
            gate.lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(10))
                .unwrap();
        }
        NOW
    });
    let (wrote, writes) = mpsc::channel();
    let store = DirectHintStore::open_inner(
        cfg,
        Arc::new(move |p: &Path, b: Option<&[u8]>| {
            let r = write_file(p, b);
            let _ = wrote.send(());
            r
        }),
        Duration::from_millis(50),
    );
    // The loader is stalled past the barrier bound (and any caller's own bound, e.g. the JS sign-out queue).
    started.recv_timeout(Duration::from_secs(10)).unwrap();
    let tokens: Vec<_> = forget.iter().map(|node| store.dial_token(node)).collect();
    let last = forget.last().unwrap();
    let token = tokens.last().unwrap();
    let reservation = store.observe_shared(token, last, KEY, PHONE, "relay", "", false);
    assert!(!reservation.is_empty());
    let err = if batch {
        store.forget_nodes_stored_before(&forget, NOW)
    } else {
        store.forget(N)
    }
    .unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::TimedOut);
    store.complete_shared(
        &reservation,
        token,
        last,
        KEY,
        PHONE,
        true,
        "10.0.0.2:9",
        "",
    );
    for (node, old) in forget.iter().zip(&tokens) {
        assert!(
            store.0.lock().issued(store.0.inc, old, node).is_none(),
            "{node} still current"
        );
        assert!(!store.0.lock().entries.contains_key(node));
    }
    assert!(!store.wait_loaded(Duration::ZERO));
    release.send(()).unwrap();
    assert!(store.wait_loaded(Duration::from_secs(10)));
    assert!(store.0.lock().entries.contains_key(other));
    // The pending removal reaches the file without another call.
    writes.recv_timeout(Duration::from_secs(10)).unwrap();
    let written = fs::read_to_string(&path).unwrap();
    assert!(written.contains(other), "{written}");
    let reopened = DirectHintStore::open(config(Some(path.clone())).0);
    assert!(reopened.wait_loaded(Duration::from_secs(10)));
    for node in &forget {
        assert!(!store.0.lock().entries.contains_key(node));
        assert!(!written.contains(node), "{written}");
        assert!(
            reopened
                .snapshot(&reopened.dial_token(node), node, KEY)
                .0
                .is_empty()
        );
    }
    assert_eq!(
        reopened.snapshot(&reopened.dial_token(other), other, KEY).0,
        ["10.0.0.1:9"]
    );
    reopened.clear().unwrap();
    assert!(!path.exists());
}

#[test]
fn a_panicking_load_leaves_an_empty_store_that_still_fences_and_writes() {
    let (_dir, path) = hint_file();
    fs::write(&path, b"{\"v\":1,\"nodes\":[]}").unwrap();
    let once = std::sync::atomic::AtomicBool::new(true);
    let (mut cfg, _) = config(Some(path.clone()));
    cfg.now_ms = Arc::new(move || {
        assert!(!once.swap(false, Ordering::SeqCst), "injected loader panic");
        NOW
    });
    let store = DirectHintStore::open(cfg);
    assert!(store.wait_loaded(Duration::from_secs(10)));
    answer(&store, "10.0.0.3:9", "");
    assert_eq!(
        store.snapshot(&store.dial_token(N), N, KEY).0,
        ["10.0.0.3:9"]
    );
    store.forget(N).unwrap();
    assert!(!path.exists());
    // A corrupt file loads as empty as well.
    fs::write(&path, b"{not json").unwrap();
    let corrupt = DirectHintStore::open(config(Some(path.clone())).0);
    assert!(corrupt.wait_loaded(Duration::from_secs(10)));
    assert!(
        corrupt
            .snapshot(&corrupt.dial_token(N), N, KEY)
            .0
            .is_empty()
    );
    corrupt.clear().unwrap();
}

#[test]
fn merge_fences_and_equal_age_caps() {
    let entry = |node: String| Entry {
        node,
        at: NOW,
        key: KEY.into(),
        addrs: Some(vec!["ws://10.0.0.1:9".into()]),
        ..Default::default()
    };
    let mut s = State {
        loading: true,
        ..Default::default()
    };
    s.forget(N, None);
    s.merge(vec![entry(N.into())], NOW);
    assert!(s.entries.is_empty());
    s.loading = true;
    s.clear();
    s.merge(vec![entry(N.into())], NOW);
    assert!(s.entries.is_empty());
    s.merge(
        (0..=MAX_NODES).map(|i| entry(format!("{i:03}"))).collect(),
        NOW,
    );
    assert_eq!(s.entries.len(), MAX_NODES);
    assert!(!s.entries.contains_key("000"));
    let file = s.file();
    assert_eq!(file.nodes.len(), 32);
    assert_eq!(file.nodes[0].node, "225");
    assert_eq!(file.nodes[31].node, "256");
    for i in 0..=MAX_TRACKED {
        assert!(s.reserve(&i.to_string(), NOW + i as i64).is_some());
    }
    assert_eq!(s.last_ask.len(), MAX_TRACKED);
    assert!(!s.last_ask.contains_key("0"));
    s.reserve("again", NOW + 60000);
    assert_eq!((s.last_ask.len(), s.inflight.len()), (1, 1));
}

#[test]
fn direct_win_gap_candidate_bound_and_loopback() {
    assert_eq!(
        canonical_direct_candidate("wss://[::ffff:127.0.0.1]:080", true).as_deref(),
        Some("wss://127.0.0.1:80")
    );
    assert!(canonical_direct_candidate("ws://[fd00::1%0]:9", true).is_none());
    let (cfg, clock) = config(None);
    let store = DirectHintStore::open(cfg);
    let lines = (1..=20)
        .map(|i| format!("10.0.0.1:{i}"))
        .collect::<Vec<_>>()
        .join("\n");
    answer(&store, &lines, "https://not-listed.example");
    let t = store.dial_token(N);
    let (direct, relays) = store.snapshot(&t, N, KEY);
    assert_eq!(direct.len(), MAX_CANDIDATES);
    assert!(relays.is_empty());
    assert!(store.snapshot(&t, N, PHONE).0.is_empty());
    let direct_win = || store.observe_shared(&t, N, KEY, PHONE, "direct", "", false);
    clock.store(NOW + ms(REFRESH_AGE) - 1, Ordering::SeqCst);
    assert!(direct_win().is_empty());
    clock.fetch_add(1, Ordering::SeqCst);
    let r = direct_win();
    assert!(!r.is_empty());
    store.clear().unwrap();
    store.complete_shared(&r, &t, N, KEY, PHONE, true, "10.0.0.1:9", "");
    assert!(store.snapshot(&store.dial_token(N), N, KEY).0.is_empty());
}
#[test]
fn a_network_change_fences_the_reports_and_refreshes_of_older_dials() {
    let (cfg, clock) = config(None);
    let s = DirectHintStore::open(cfg);
    answer(&s, "10.0.0.1:8", RELAY);
    clock.fetch_add(30000, Ordering::SeqCst);
    // A dial on the old path reserved a refresh.
    let (t, r) = ask(&s, KEY);
    assert!(!r.is_empty());
    s.note_network_changed();
    // Its refresh completes nothing on the new path...
    s.complete_shared(&r, &t, N, KEY, PHONE, true, "10.0.0.9:8", "");
    // ...and its relay win, which raced the stored address, drops nothing.
    s.observe_shared(&t, N, KEY, PHONE, "relay", "10.0.0.1:8", false);
    assert_eq!(s.snapshot(&s.dial_token(N), N, KEY).0, ["10.0.0.1:8"]);
    // A dial on the new path reports as before.
    let fresh = s.dial_token(N);
    s.observe_shared(&fresh, N, KEY, PHONE, "relay", "10.0.0.1:8", false);
    assert!(s.snapshot(&s.dial_token(N), N, KEY).0.is_empty());
}
