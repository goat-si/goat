use super::*;
use std::path::Path;

fn write_codex_session(home: &Path, name: &str, ts: &str, input: u64, output: u64) {
    let dir = home.join(".codex").join("sessions").join("2026").join("12");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("{name}.jsonl"));
    let lines = format!(
        "{{\"type\":\"turn_context\",\"timestamp\":\"{ts}\",\"payload\":{{\"model\":\"gpt-5.4\"}}}}\n\
         {{\"type\":\"event_msg\",\"timestamp\":\"{ts}\",\"payload\":{{\"type\":\"token_count\",\"info\":{{\"last_token_usage\":{{\"input_tokens\":{input},\"cached_input_tokens\":0,\"output_tokens\":{output},\"reasoning_output_tokens\":0,\"total_tokens\":{}}}}}}}}}\n",
        input + output
    );
    std::fs::write(path, lines).unwrap();
}

#[tokio::test]
async fn service_zero_startup_stall_and_background_subscribe_and_query() {
    let home = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let now_ts = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
    write_codex_session(home.path(), "sess-a", &now_ts, 400, 100);

    let cfg = UsageLedgerConfig::new(home.path(), Some(data.path().to_path_buf()));
    let svc = UsageLedgerService::with_refresh_interval(cfg, Duration::from_secs(60));
    // Before any scan, snapshot is immediately empty and cursor file has NOT been touched.
    assert!(!svc.has_scanned());
    assert_eq!(svc.snapshot().all.totals.event_count, 0);
    assert!(!data.path().join("usage-ledger-cursor.json").exists());

    // Subscribe wakes the background task and publishes the populated snapshot.
    let mut rx = svc.subscribe();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if rx.borrow_and_update().all.totals.event_count == 1 {
                break;
            }
            rx.changed().await.unwrap();
        }
    })
    .await
    .expect("initial background scan published");
    assert!(svc.has_scanned());
    assert_eq!(rx.borrow().all.totals.total_tokens, 500);
    assert_eq!(rx.borrow().today.by_day.len(), 1);

    // Concurrent refresh queries coalesce and pick up newly appended sessions.
    write_codex_session(home.path(), "sess-b", &now_ts, 200, 50);
    let (q1, q2) = tokio::join!(svc.query(true), svc.query(true));
    assert_eq!(q1.all.totals.event_count, 2);
    assert_eq!(q2.all.totals.event_count, 2);
    assert_eq!(q1.all.totals.total_tokens, 750);

    svc.shutdown();
}

/// A fresh query must observe a session written before it was called, even when a background
/// scan that read the disk before that write is still in flight.
#[tokio::test]
async fn fresh_query_does_not_join_a_scan_that_read_the_disk_before_it() {
    let home = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let now_ts = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
    write_codex_session(home.path(), "sess-a", &now_ts, 400, 100);

    let cfg = UsageLedgerConfig::new(home.path(), Some(data.path().to_path_buf()));
    let svc = UsageLedgerService::with_refresh_interval(cfg, Duration::from_secs(60));
    let (read_tx, read_rx) = std::sync::mpsc::channel::<()>();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    *svc.inner
        .scan_gate
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(Box::new(move || {
        let _ = read_tx.send(());
        let _ = release_rx.recv_timeout(Duration::from_secs(10));
    }));

    // The background scan started by subscribe reads sess-a, then parks before publishing.
    let rx = svc.subscribe();
    tokio::task::spawn_blocking(move || read_rx.recv_timeout(Duration::from_secs(10)))
        .await
        .unwrap()
        .expect("background scan read the disk and reached the gate");

    write_codex_session(home.path(), "sess-b", &now_ts, 200, 50);
    let mut fresh = Box::pin(svc.query(true));
    let first_poll =
        std::future::poll_fn(|cx| std::task::Poll::Ready(fresh.as_mut().poll(cx).is_pending()))
            .await;
    assert!(
        first_poll,
        "fresh query waits while the earlier scan is in flight"
    );
    release_tx.send(()).unwrap();

    let snap = tokio::time::timeout(Duration::from_secs(10), fresh)
        .await
        .expect("fresh query finished");
    assert_eq!(snap.all.totals.event_count, 2);
    assert_eq!(snap.all.totals.total_tokens, 750);

    drop(rx);
    svc.shutdown();
}

/// A bounded fresh query that times out behind an older scan hands its refresh to the background
/// loop, which must scan again after that scan instead of joining it.
#[tokio::test]
async fn timed_out_fresh_query_still_refreshes_after_the_older_scan() {
    let home = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let now_ts = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
    write_codex_session(home.path(), "sess-a", &now_ts, 400, 100);

    let cfg = UsageLedgerConfig::new(home.path(), Some(data.path().to_path_buf()));
    let svc = UsageLedgerService::with_refresh_interval(cfg, Duration::from_secs(60));
    let (read_tx, read_rx) = std::sync::mpsc::channel::<()>();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    *svc.inner
        .scan_gate
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(Box::new(move || {
        let _ = read_tx.send(());
        let _ = release_rx.recv_timeout(Duration::from_secs(10));
    }));

    // A first-load query owns a scan that reads sess-a, then parks before publishing.
    let first_load = tokio::spawn({
        let svc = svc.clone();
        async move { svc.query(false).await }
    });
    tokio::task::spawn_blocking(move || read_rx.recv_timeout(Duration::from_secs(10)))
        .await
        .unwrap()
        .expect("first-load scan read the disk and reached the gate");

    write_codex_session(home.path(), "sess-b", &now_ts, 200, 50);
    let first_load_waiters = svc.inner.scan_done_tx.receiver_count();
    let timed_out = svc.query_bounded(true, Duration::from_millis(50)).await;
    assert_eq!(
        timed_out.all.totals.event_count, 0,
        "cached snapshot on timeout"
    );

    // The woken background loop now waits on the in-flight scan; only then let it finish.
    tokio::time::timeout(Duration::from_secs(10), async {
        while svc.inner.scan_done_tx.receiver_count() <= first_load_waiters {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("background loop waits on the in-flight scan");
    release_tx.send(()).unwrap();
    assert_eq!(first_load.await.unwrap().all.totals.event_count, 1);

    tokio::time::timeout(Duration::from_secs(10), async {
        while svc.snapshot().all.totals.event_count != 2 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("background loop scanned again and published sess-b");
    assert_eq!(svc.snapshot().all.totals.total_tokens, 750);

    svc.shutdown();
}

#[tokio::test]
async fn service_resumes_refresh_after_all_subscribers_leave_and_resubscribe() {
    let home = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let now_ts = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
    write_codex_session(home.path(), "sess-1", &now_ts, 300, 100);

    let cfg = UsageLedgerConfig::new(home.path(), Some(data.path().to_path_buf()));
    let svc = UsageLedgerService::with_refresh_interval(cfg, Duration::from_millis(100));

    // 1. First subscriber sees initial scan (1 event).
    let mut rx1 = svc.subscribe();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if rx1.borrow_and_update().all.totals.event_count == 1 {
                break;
            }
            rx1.changed().await.unwrap();
        }
    })
    .await
    .expect("initial scan published");

    // 2. Drop the only subscriber and allow the background loop to park with 0 receivers.
    drop(rx1);
    tokio::time::sleep(Duration::from_millis(250)).await;

    // 3. Append a new session while parked, then subscribe again: must wake and scan automatically.
    write_codex_session(home.path(), "sess-2", &now_ts, 500, 200);
    let mut rx2 = svc.subscribe();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if rx2.borrow_and_update().all.totals.event_count == 2 {
                break;
            }
            rx2.changed().await.unwrap();
        }
    })
    .await
    .expect("resubscribe woke parked background loop and scanned new session");
    assert_eq!(rx2.borrow().all.totals.total_tokens, 1100);

    // 4. Periodic refresh must also continue firing while rx2 stays subscribed.
    write_codex_session(home.path(), "sess-3", &now_ts, 150, 50);
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if rx2.borrow_and_update().all.totals.event_count == 3 {
                break;
            }
            rx2.changed().await.unwrap();
        }
    })
    .await
    .expect("periodic refresh continued after resubscribe");
    assert_eq!(rx2.borrow().all.totals.total_tokens, 1300);

    svc.shutdown();
}

#[test]
fn to_wire_snapshot_caps_sessions_at_fifty() {
    let now = Utc::now();
    let mut events = Vec::new();
    for idx in 0..75u64 {
        events.push(super::super::types::UsageEvent {
            provider: UsageProvider::Codex,
            model: "gpt-5.4".to_owned(),
            session_id: format!("sess-{idx:03}"),
            dedup_key: None,
            timestamp: Some(now),
            tokens: super::super::types::TokenCounts {
                input_tokens: 10 + idx,
                output_tokens: 5,
                ..Default::default()
            },
            reported_cost_usd: None,
        });
    }
    let internal = super::super::aggregate::build_snapshot(&events, now);
    assert_eq!(internal.all.by_session.len(), 75);
    let wire = to_wire_snapshot(&internal);
    assert_eq!(wire.all.by_session.len(), MAX_WIRE_SESSIONS);
    assert_eq!(wire.all.totals.event_count, 75);
}

/// Polls `cond` every 20 ms for up to 10 s (bounded; never a fixed sleep before reading state).
async fn eventually(mut cond: impl FnMut() -> bool) -> bool {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while tokio::time::Instant::now() < deadline {
        if cond() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    cond()
}

/// PERF-P0-02: with no subscriber, the parsed events are dropped once the ledger sat unused for
/// the release delay. The cached snapshot stays, and the next scan reopens the ledger from the
/// cursor file without losing or double-counting events.
#[tokio::test]
async fn idle_ledger_is_released_without_subscribers_and_reopens_from_the_cursor_file() {
    let home = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let now_ts = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
    write_codex_session(home.path(), "sess-a", &now_ts, 400, 100);

    let cfg = UsageLedgerConfig::new(home.path(), Some(data.path().to_path_buf()));
    let svc = UsageLedgerService::with_refresh_interval(cfg, Duration::from_millis(200));
    svc.set_release_after(Duration::from_millis(100));
    svc.start_background();

    // A subscriber keeps the ledger resident well past the release delay.
    let mut rx = svc.subscribe();
    tokio::time::timeout(Duration::from_secs(10), async {
        while rx.borrow_and_update().all.totals.event_count != 1 {
            rx.changed().await.unwrap();
        }
    })
    .await
    .expect("initial scan published");
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(svc.ledger_resident(), "a subscribed ledger stays resident");

    drop(rx);
    assert!(
        eventually(|| !svc.ledger_resident()).await,
        "with no subscriber the idle ledger is released"
    );
    assert_eq!(
        svc.snapshot().all.totals.event_count,
        1,
        "the cached snapshot survives"
    );

    // A fresh query with no subscriber (a peer's /mesh/usage) reopens the ledger from the cursor
    // file, and the idle loop releases it again afterwards.
    write_codex_session(home.path(), "sess-b", &now_ts, 200, 50);
    let snap = svc.query(true).await;
    assert_eq!(
        snap.all.totals.event_count, 2,
        "reopened from the cursor file, no double count"
    );
    assert_eq!(snap.all.totals.total_tokens, 750);
    assert!(
        eventually(|| !svc.ledger_resident()).await,
        "a ledger opened by a query with no subscriber is released again"
    );
    assert_eq!(svc.query(true).await.all.totals.total_tokens, 750);
    svc.shutdown();
}

/// A ledger that holds the only copy of its events (no cursor file) or of its prices (no pricing
/// cache or overrides file) is never released.
#[tokio::test]
async fn ledger_without_its_files_on_disk_is_never_released() {
    let home = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let now_ts = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
    write_codex_session(home.path(), "sess-a", &now_ts, 400, 100);

    let no_cursor = UsageLedgerConfig::new(home.path(), None);
    let mut no_cache = UsageLedgerConfig::new(home.path(), Some(data.path().join("a")));
    no_cache.pricing_cache_path = None;
    let mut no_overrides = UsageLedgerConfig::new(home.path(), Some(data.path().join("b")));
    no_overrides.pricing_overrides_path = None;
    for cfg in [no_cursor, no_cache, no_overrides] {
        let svc = UsageLedgerService::with_refresh_interval(cfg, Duration::from_millis(200));
        svc.set_release_after(Duration::from_millis(50));
        svc.start_background();
        assert_eq!(svc.query(true).await.all.totals.event_count, 1);
        tokio::time::sleep(Duration::from_millis(600)).await;
        assert!(svc.ledger_resident());
        svc.shutdown();
    }
}

/// A ledger whose cursor file cannot be written keeps its events in memory instead of losing them.
#[tokio::test]
async fn ledger_with_an_unsaved_cursor_is_kept() {
    let home = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let now_ts = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
    write_codex_session(home.path(), "sess-a", &now_ts, 400, 100);
    // A directory where the cursor file belongs makes every save fail.
    std::fs::create_dir_all(data.path().join("usage-ledger-cursor.json").join("blocker")).unwrap();

    let cfg = UsageLedgerConfig::new(home.path(), Some(data.path().to_path_buf()));
    let svc = UsageLedgerService::with_refresh_interval(cfg, Duration::from_millis(200));
    svc.set_release_after(Duration::from_millis(50));
    svc.start_background();
    assert_eq!(svc.query(true).await.all.totals.event_count, 1);
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(
        svc.ledger_resident(),
        "events the disk lacks stay in memory"
    );
    svc.shutdown();
}

/// Cold restart 0ms stale-while-revalidate: a fresh service instance with an existing SQLite DB
/// serves the persisted wire snapshot immediately on `query(false)` without waiting for a disk
/// scan, then tails new files in the background and pushes the delta to subscribers.
#[tokio::test]
async fn cold_restart_serves_persisted_snapshot_immediately_then_tails_in_background() {
    let home = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let now_ts = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
    write_codex_session(home.path(), "sess-initial", &now_ts, 400, 100);

    let cfg = UsageLedgerConfig::new(home.path(), Some(data.path().to_path_buf()));
    {
        let svc1 = UsageLedgerService::with_refresh_interval(cfg.clone(), Duration::from_secs(60));
        let first = svc1.query(true).await;
        assert_eq!(first.all.totals.event_count, 1);
        assert_eq!(first.all.totals.total_tokens, 500);
        svc1.shutdown();
    }

    // Write a brand-new session while the service is down.
    write_codex_session(home.path(), "sess-after-restart", &now_ts, 300, 50);

    // Cold-start a new service and block its background scan with `scan_gate`.
    let svc2 = UsageLedgerService::with_refresh_interval(cfg, Duration::from_secs(60));
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    *svc2
        .inner
        .scan_gate
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(Box::new(move || {
        let _ = release_rx.recv_timeout(Duration::from_secs(10));
    }));

    // Even with the disk scan blocked behind `scan_gate`, `query(false)` returns the persisted
    // snapshot immediately (< 100ms, never waiting on disk scan).
    let t0 = Instant::now();
    let instant_snap = tokio::time::timeout(Duration::from_secs(2), svc2.query(false))
        .await
        .expect("query(false) returned immediately from persisted SQLite cache");
    assert_eq!(instant_snap.all.totals.event_count, 1);
    assert_eq!(instant_snap.all.totals.total_tokens, 500);
    assert!(
        t0.elapsed() < Duration::from_millis(250),
        "cold persisted query took {:?}",
        t0.elapsed()
    );
    assert!(svc2.has_persisted_snapshot());
    assert!(!svc2.has_scanned(), "disk scan is still gated");

    // Subscribe gets the persisted snapshot immediately, then receives the live delta once unblocked.
    let mut rx = svc2.subscribe();
    assert_eq!(rx.borrow_and_update().all.totals.event_count, 1);
    release_tx.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if rx.borrow_and_update().all.totals.event_count == 2 {
                break;
            }
            rx.changed().await.unwrap();
        }
    })
    .await
    .expect("background incremental tail published new session delta");
    assert_eq!(rx.borrow().all.totals.total_tokens, 850);
    svc2.shutdown();
}
