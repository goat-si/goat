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
            accepted: true,
            credential_header_id: None,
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

/// Headless hosts (servers, remote machines nobody opens Usage on) have no subscriber, so without a
/// warm-up a host with no persisted snapshot stayed cold until a peer's /mesh/usage asked and then
/// waited on a full disk scan. With the cold warm-up on, the idle loop scans once by itself shortly
/// after start, publishes real totals and persists them so the next restart hydrates at once.
#[tokio::test]
async fn headless_cold_boot_warms_up_once_without_subscribers_and_persists() {
    let home = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let now_ts = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
    write_codex_session(home.path(), "sess-a", &now_ts, 400, 100);

    let cfg = UsageLedgerConfig::new(home.path(), Some(data.path().to_path_buf()));
    let svc = UsageLedgerService::with_refresh_interval(cfg.clone(), Duration::from_secs(60));
    svc.set_cold_warmup(Some(Duration::from_millis(50)));
    svc.start_background();

    assert!(
        eventually(|| svc.has_scanned()).await,
        "a cold host with no subscriber scans once by itself"
    );
    assert_eq!(svc.inner.tx.receiver_count(), 0, "nobody subscribed");
    assert_eq!(svc.snapshot().all.totals.total_tokens, 500);
    let persisted = UsageLedger::read_cached_wire_snapshot_fast(&cfg)
        .expect("the warm-up scan persisted its snapshot");
    assert_eq!(persisted.all.totals.total_tokens, 500);
    svc.shutdown();
}

/// The warm-up is opt-in (production hosts turn it on): a service started without it keeps the
/// old contract and never scans while nobody subscribes or asks.
#[tokio::test]
async fn cold_warmup_is_off_unless_enabled() {
    let home = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let now_ts = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
    write_codex_session(home.path(), "sess-a", &now_ts, 400, 100);

    let cfg = UsageLedgerConfig::new(home.path(), Some(data.path().to_path_buf()));
    let svc = UsageLedgerService::with_refresh_interval(cfg, Duration::from_secs(60));
    svc.start_background();
    // discipline-allow: test-fixed-sleep negative check: nothing may scan, so no event can end the wait
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!svc.has_scanned());
    assert!(!svc.ledger_resident(), "no ledger opened");
    svc.shutdown();
}

/// A host that restarts with a persisted snapshot is already warm: the warm-up neither opens the
/// ledger nor scans while nobody asks.
#[tokio::test]
async fn cold_warmup_skips_a_host_that_hydrated_a_persisted_snapshot() {
    let home = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let now_ts = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
    write_codex_session(home.path(), "sess-a", &now_ts, 400, 100);

    let cfg = UsageLedgerConfig::new(home.path(), Some(data.path().to_path_buf()));
    {
        let first = UsageLedgerService::with_refresh_interval(cfg.clone(), Duration::from_secs(60));
        assert_eq!(first.query(true).await.all.totals.total_tokens, 500);
        first.shutdown();
    }

    let svc = UsageLedgerService::with_refresh_interval(cfg, Duration::from_secs(60));
    svc.set_cold_warmup(Some(Duration::from_millis(10)));
    svc.start_background();
    assert!(eventually(|| svc.has_persisted_snapshot()).await);
    // discipline-allow: test-fixed-sleep negative check: waits 30x the 10 ms warm-up delay; a skipped scan has no event
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!svc.has_scanned(), "a warm host does not rescan at boot");
    assert!(!svc.ledger_resident(), "no ledger opened");
    assert_eq!(svc.snapshot().all.totals.total_tokens, 500);
    svc.shutdown();
}

/// A peer's cold /mesh/usage gives up on its wait (the caller's future is dropped), but the scan it
/// started still finishes, publishes and persists, so the next read answers at once.
#[tokio::test]
async fn a_timed_out_cold_query_still_finishes_and_persists_its_scan() {
    let home = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let now_ts = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
    write_codex_session(home.path(), "sess-a", &now_ts, 400, 100);

    let cfg = UsageLedgerConfig::new(home.path(), Some(data.path().to_path_buf()));
    let svc = UsageLedgerService::with_refresh_interval(cfg.clone(), Duration::from_secs(60));
    let (read_tx, read_rx) = std::sync::mpsc::channel::<()>();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    *svc.inner
        .scan_gate
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(Box::new(move || {
        let _ = read_tx.send(());
        let _ = release_rx.recv_timeout(Duration::from_secs(10));
    }));

    let cold = tokio::spawn({
        let svc = svc.clone();
        async move { tokio::time::timeout(Duration::from_secs(30), svc.query(false)).await }
    });
    tokio::task::spawn_blocking(move || read_rx.recv_timeout(Duration::from_secs(10)))
        .await
        .unwrap()
        .expect("the cold query's scan read the disk and reached the gate");
    // The /mesh/usage handler gives up: its future is dropped mid-scan.
    cold.abort();
    assert!(cold.await.unwrap_err().is_cancelled());
    assert!(!svc.has_scanned());

    release_tx.send(()).unwrap();
    assert!(
        eventually(|| svc.has_scanned()).await,
        "the dropped query's scan still completes"
    );
    assert_eq!(
        UsageLedger::read_cached_wire_snapshot_fast(&cfg)
            .expect("the scan persisted its snapshot")
            .all
            .totals
            .total_tokens,
        500
    );
    let t0 = Instant::now();
    assert_eq!(svc.query(false).await.all.totals.total_tokens, 500);
    assert!(
        t0.elapsed() < Duration::from_millis(250),
        "the next read answers at once"
    );
    svc.shutdown();
}

/// #6572: shutting down the service while a blocking usage-ledger scan is mid-flight
/// cooperatively cancels the scan before later files run, rolls back uncommitted SQLite
/// writes cleanly without corrupting persisted state, and never publishes a partial snapshot.
#[tokio::test]
async fn shutdown_cancels_in_progress_usage_ledger_scan_and_preserves_sqlite_state() {
    let home = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let now_ts = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
    write_codex_session(home.path(), "sess-0-initial", &now_ts, 400, 100);

    let cfg = UsageLedgerConfig::new(home.path(), Some(data.path().to_path_buf()));
    {
        let seed = UsageLedgerService::with_refresh_interval(cfg.clone(), Duration::from_secs(60));
        let first = seed.query(true).await;
        assert_eq!(first.all.totals.event_count, 1);
        assert_eq!(first.all.totals.total_tokens, 500);
        seed.shutdown();
    }

    // Add two new sessions after restart so the scan must visit multiple files.
    write_codex_session(home.path(), "sess-1-mid", &now_ts, 200, 50);
    write_codex_session(home.path(), "sess-2-after", &now_ts, 300, 100);

    let (entered_tx, entered_rx) = std::sync::mpsc::channel::<()>();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let release_rx = Arc::new(Mutex::new(release_rx));
    let visited_after = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let visited_after_hook = visited_after.clone();
    let hook = super::super::scanner::scan_hook::install(home.path(), move |path| {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name == "sess-1-mid.jsonl" {
            let _ = entered_tx.send(());
            let _ = release_rx
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .recv_timeout(Duration::from_secs(10));
        } else if name == "sess-2-after.jsonl" {
            visited_after_hook.fetch_add(1, Ordering::SeqCst);
        }
    });

    let svc = UsageLedgerService::with_refresh_interval(cfg.clone(), Duration::from_secs(60));
    let mut scan_done_rx = svc.inner.scan_done_tx.subscribe();
    let _rx = svc.subscribe();

    // Wait deterministically until the blocking scan is actively inside sess-1-mid.jsonl.
    tokio::task::spawn_blocking(move || entered_rx.recv_timeout(Duration::from_secs(10)))
        .await
        .unwrap()
        .expect("background scan reached sess-1-mid.jsonl");

    // Request shutdown mid-scan, then release the paused file step.
    svc.shutdown();
    release_tx.send(()).unwrap();

    // Wait deterministically for the in-flight scan to unwind.
    tokio::time::timeout(Duration::from_secs(10), scan_done_rx.changed())
        .await
        .expect("cancelled scan unwound promptly")
        .unwrap();

    assert_eq!(
        visited_after.load(Ordering::SeqCst),
        0,
        "cancelled scan must stop before scanning subsequent files"
    );
    assert!(
        !svc.has_scanned(),
        "a cancelled scan must not mark the service as scanned"
    );

    // Persisted SQLite state must stay clean and rolled back to the prior committed scan.
    let mut reopened = UsageLedger::open(cfg);
    assert_eq!(reopened.events().len(), 1);
    assert_eq!(reopened.snapshot().all.totals.total_tokens, 500);
    // A subsequent full scan completes cleanly with all three sessions intact.
    drop(hook);
    reopened.scan().unwrap();
    assert_eq!(reopened.events().len(), 3);
    assert_eq!(reopened.snapshot().all.totals.total_tokens, 1150);
}

/// #6572: `shutdown_and_wait` cancels an in-progress blocking scan, waits asynchronously via
/// `Notify` until the blocking worker exits, and drops the resident SQLite ledger cleanly.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shutdown_and_wait_cancels_scan_and_releases_ledger_cleanly() {
    let home = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let now_ts = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
    write_codex_session(home.path(), "sess-0-initial", &now_ts, 400, 100);

    let cfg = UsageLedgerConfig::new(home.path(), Some(data.path().to_path_buf()));
    {
        let seed = UsageLedgerService::with_refresh_interval(cfg.clone(), Duration::from_secs(60));
        assert_eq!(seed.query(true).await.all.totals.total_tokens, 500);
        seed.shutdown_and_wait().await;
    }

    write_codex_session(home.path(), "sess-1-mid", &now_ts, 200, 50);
    write_codex_session(home.path(), "sess-2-after", &now_ts, 300, 100);

    let (entered_tx, entered_rx) = std::sync::mpsc::channel::<()>();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let release_rx = Arc::new(Mutex::new(release_rx));
    let visited_after = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let visited_after_hook = visited_after.clone();
    let hook = super::super::scanner::scan_hook::install(home.path(), move |path| {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name == "sess-1-mid.jsonl" {
            let _ = entered_tx.send(());
            let _ = release_rx
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .recv_timeout(Duration::from_secs(10));
        } else if name == "sess-2-after.jsonl" {
            visited_after_hook.fetch_add(1, Ordering::SeqCst);
        }
    });

    let svc = UsageLedgerService::with_refresh_interval(cfg.clone(), Duration::from_secs(60));
    let _rx = svc.subscribe();

    tokio::task::spawn_blocking(move || entered_rx.recv_timeout(Duration::from_secs(10)))
        .await
        .unwrap()
        .expect("background scan reached sess-1-mid.jsonl");

    // Start `shutdown_and_wait` concurrently with releasing the paused scan step.
    let shutdown_task = tokio::spawn({
        let svc = svc.clone();
        async move { svc.shutdown_and_wait().await }
    });
    // Wait until `shutdown_and_wait` has set the cancellation flag before releasing the file hook.
    tokio::time::timeout(Duration::from_secs(10), async {
        while !svc.is_shutting_down() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("shutdown_and_wait signalled cancellation");
    release_tx.send(()).unwrap();

    tokio::time::timeout(Duration::from_secs(10), shutdown_task)
        .await
        .expect("shutdown_and_wait returned promptly")
        .unwrap();

    assert_eq!(
        svc.inner.active_blocking.load(Ordering::SeqCst),
        0,
        "all blocking workers unwound before shutdown_and_wait returned"
    );
    assert!(
        !svc.ledger_resident(),
        "resident SQLite ledger was cleanly released during shutdown"
    );
    assert_eq!(visited_after.load(Ordering::SeqCst), 0);
    assert!(!svc.has_scanned());

    drop(hook);
    let mut reopened = UsageLedger::open(cfg);
    assert_eq!(reopened.events().len(), 1);
    assert_eq!(reopened.snapshot().all.totals.total_tokens, 500);
    reopened.scan().unwrap();
    assert_eq!(reopened.events().len(), 3);
    assert_eq!(reopened.snapshot().all.totals.total_tokens, 1150);
}

#[tokio::test]
async fn prescan_pricing_invalidation_after_hydration_still_repersists_wire_snapshot() {
    let home = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let now_ts = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
    write_codex_session(home.path(), "sess-a", &now_ts, 400, 100);

    let cfg = UsageLedgerConfig::new(home.path(), Some(data.path().to_path_buf()));

    // First run populates SQLite and persists the wire snapshot.
    let svc1 = UsageLedgerService::with_refresh_interval(cfg.clone(), Duration::from_secs(60));
    let initial = svc1.query(true).await;
    assert_eq!(initial.all.totals.total_tokens, 500);
    svc1.shutdown_and_wait().await;
    assert!(UsageLedger::read_cached_wire_snapshot_fast(&cfg).is_some());

    // Cold service hydrates from SQLite, then applies a pricing override for an unused model
    // BEFORE its first scan (which invalidates `cached_wire_snapshot` in SQLite while leaving
    // totals unchanged). The subsequent first scan must still re-persist `cached_wire_snapshot`.
    let svc2 = UsageLedgerService::with_refresh_interval(cfg.clone(), Duration::from_secs(60));
    let hydrated = svc2.hydrate_persisted_if_cold().await;
    assert!(hydrated.is_some());
    assert!(!svc2.has_scanned());

    let mut overrides = std::collections::BTreeMap::new();
    overrides.insert(
        "unused-model-override".to_owned(),
        super::super::ModelPriceOverride {
            input_per_million: 1.0,
            output_per_million: 2.0,
            cache_read_per_million: None,
            cache_write_per_million: None,
            cache_write_1h_per_million: None,
            reasoning_per_million: None,
        },
    );
    svc2.set_pricing_overrides(overrides).unwrap();
    assert!(
        UsageLedger::read_cached_wire_snapshot_fast(&cfg).is_none(),
        "pre-scan pricing override invalidated persisted wire snapshot"
    );

    let after_scan = svc2.query(true).await;
    assert_eq!(after_scan.all.totals.total_tokens, 500);
    assert!(
        UsageLedger::read_cached_wire_snapshot_fast(&cfg).is_some(),
        "first scan after pre-scan invalidation must re-persist wire snapshot even when totals match"
    );
    svc2.shutdown_and_wait().await;
}
