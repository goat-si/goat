//! Wave 17-R Lane R-17B verification tests:
//! 1. `SyncEnvironmentCards` > 2,000 cards (10,000-card 21-host fleet sync) without truncation.
//! 2. Off-Tokio `flush_dirty_shell_cards_internal` routes asynchronously, and visible streaming never waits
//!    on `conversations.sqlite` or replaces a saved thread page.
//! 3. Single-pass `RawValue` ingest parser parity with `goat2_client_core::pipeline::parse_pipeline_frame`.
//! 4. `open_managed_socket` completeness (`path`, `refusal_reason`, `ping`->`pong`, passthrough,
//!    configurable `include_schema_binary`, and live `NativeClientHandle::card_indexes()`).

use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::Duration;

use serde_json::json;

use crate::cache::{CacheReadClass, default_conversation_cache_config};
use crate::cache_shell_ffi::{FfiShellCardCountFilter, default_cache_shell_config};
use crate::native_client_ffi::{
    FfiNativeClientConfig, NativeClientHandle, default_native_client_config,
};
use crate::thread_session_ffi::FfiClientSurface;

fn test_handle(dir: &tempfile::TempDir) -> Arc<NativeClientHandle> {
    let conv = dir.path().join("conversations.sqlite");
    let mut cfg: FfiNativeClientConfig =
        default_native_client_config(conv.to_string_lossy().into_owned());
    cfg.conversation_cache = default_conversation_cache_config();
    cfg.shell_cache = default_cache_shell_config();
    NativeClientHandle::new(cfg).expect("new handle")
}

#[test]
fn r17b_sync_environment_cards_handles_10000_cards_and_prunes_stale_without_truncation() {
    let dir = tempfile::tempdir().expect("tempdir");
    let handle = test_handle(&dir);
    let epoch = handle
        .attach_socket("env-hub".into(), "sock-hub".into(), 100)
        .expect("attach hub")
        .attachment_epoch;
    let other_epoch = handle
        .attach_socket("env-other".into(), "sock-other".into(), 105)
        .expect("attach other")
        .attachment_epoch;

    // Seed an unrelated environment card and a bot card on env-hub; neither may be touched.
    handle
        .ingest_raw_frame(
            "env-other".into(),
            "sock-other".into(),
            other_epoch,
            json!({
                "type": "card_changed",
                "subId": "s-other",
                "card": {
                    "id": "thr-other-1",
                    "title": "Other Env Card",
                    "status": "idle",
                    "updatedAtMs": 500
                }
            })
            .to_string(),
            110,
        )
        .expect("seed other env");
    handle
        .ingest_raw_frame(
            "env-hub".into(),
            "sock-hub".into(),
            epoch,
            json!({
                "type": "bot_roster",
                "subId": "s-bots",
                "bots": [
                    {"botId": "bot-keep", "name": "Keep Bot", "pinned": true, "updatedAtMs": 500}
                ]
            })
            .to_string(),
            115,
        )
        .expect("seed bot");

    // Seed 50 stale thread cards on env-hub that MUST be pruned by the 10,000-card snapshot.
    let stale_cards: Vec<serde_json::Value> = (0..50u64)
        .map(|i| {
            json!({
                "id": format!("thr-stale-{i:03}"),
                "title": format!("Stale {i}"),
                "status": "idle",
                "updatedAtMs": 1_000 + i
            })
        })
        .collect();
    handle
        .ingest_raw_frame(
            "env-hub".into(),
            "sock-hub".into(),
            epoch,
            json!({
                "type": "cards",
                "subId": "s-hub",
                "cards": stale_cards
            })
            .to_string(),
            120,
        )
        .expect("seed stale");

    // Stream a realistic 21-host hub snapshot of 10,000 thread cards (> 2,000 cap).
    let live_cards: Vec<serde_json::Value> = (0..10_000u64)
        .map(|i| {
            json!({
                "id": format!("thr-fleet-{i:05}"),
                "title": format!("Fleet Thread {i}"),
                "projectId": format!("proj-{}", i % 20),
                "status": if i % 50 == 0 { "running" } else { "idle" },
                "updatedAtMs": 10_000 + i
            })
        })
        .collect();
    handle
        .ingest_raw_frame(
            "env-hub".into(),
            "sock-hub".into(),
            epoch,
            json!({
                "type": "cards",
                "subId": "s-hub",
                "cards": live_cards
            })
            .to_string(),
            200,
        )
        .expect("ingest 10k cards");

    // Drain shell_write_queue synchronously via shell_summary_counts().
    let summary = handle.shell_summary_counts().expect("shell_summary_counts");
    let conv_gen = handle.conversation_cache().generation();
    let shell_gen = handle.shell_cache().generation();
    let hub_machine = summary
        .machines
        .iter()
        .find(|m| m.machine_id == "env-hub")
        .expect("env-hub summary");

    assert_eq!(
        hub_machine.total_cards, 10_000,
        "all 10,000 cards must persist in v3 shell_store without 2,000-card truncation (summary={summary:?})"
    );
    assert_eq!(
        handle
            .conversation_cache()
            .get_shell_cards(
                conv_gen,
                CacheReadClass::Required,
                vec![crate::shell_store_ffi::FfiCacheShellCardKey {
                    machine_id: "env-hub".into(),
                    thread_id: "thr-fleet-00000".into(),
                }],
            )
            .expect("get oldest")
            .len(),
        1,
        "oldest of the 10,000 cards must not be truncated"
    );
    assert!(
        handle
            .conversation_cache()
            .get_shell_cards(
                conv_gen,
                CacheReadClass::Required,
                vec![crate::shell_store_ffi::FfiCacheShellCardKey {
                    machine_id: "env-hub".into(),
                    thread_id: "thr-stale-000".into(),
                }],
            )
            .expect("get stale")
            .is_empty(),
        "stale card absent from the 10,000-card sync must be pruned"
    );
    assert_eq!(
        handle
            .conversation_cache()
            .get_shell_cards(
                conv_gen,
                CacheReadClass::Required,
                vec![crate::shell_store_ffi::FfiCacheShellCardKey {
                    machine_id: "env-other".into(),
                    thread_id: "thr-other-1".into(),
                }],
            )
            .expect("get other env")
            .len(),
        1,
        "other environment cards must remain untouched"
    );
    assert!(
        handle
            .shell_cache()
            .cards_get(
                shell_gen,
                CacheReadClass::Required,
                "env-hub".into(),
                "bot:bot-keep".into(),
            )
            .expect("get bot")
            .is_some(),
        "bot cards must remain untouched by thread card sync"
    );
}

#[test]
fn r17b_off_tokio_flush_dirty_cards_and_visible_stream_never_block_on_sqlite() {
    let dir = tempfile::tempdir().expect("tempdir");
    let handle = test_handle(&dir);
    let epoch = handle
        .attach_socket("env-async".into(), "sock-async".into(), 100)
        .expect("attach")
        .attachment_epoch;
    handle
        .set_active_surface(
            FfiClientSurface::Thread {
                environment_id: "env-async".into(),
                thread_id: "thr-vis".into(),
            },
            110,
        )
        .expect("focus visible thread");
    let _ = handle.drain_changes(0).expect("drain setup");

    // Part A: Block `goat-shell-writer` with a barrier job holding `serial`, then call
    // `ingest_raw_frame` (isFinal: true -> calls `flush_dirty_shell_cards_internal`) AND
    // `flush_coalesced` from a plain `std::thread::spawn` (off-Tokio). Neither may block!
    let shell_gate = Arc::new((Mutex::new((false, false)), Condvar::new()));
    let g_worker = Arc::clone(&shell_gate);
    handle.shell_cache().shell_write_queue().enqueue(move || {
        let (lock, cv) = &*g_worker;
        let mut st = lock.lock().expect("gate lock");
        st.0 = true;
        cv.notify_all();
        while !st.1 {
            let (next, _) = cv.wait_timeout(st, Duration::from_secs(5)).expect("wait");
            st = next;
        }
    });
    {
        let (lock, cv) = &*shell_gate;
        let mut st = lock.lock().expect("gate lock");
        while !st.0 {
            st = cv.wait(st).expect("wait started");
        }
    }

    let (shell_tx, shell_rx) = mpsc::channel();
    let h_shell = Arc::clone(&handle);
    let t_shell = std::thread::spawn(move || {
        assert!(tokio::runtime::Handle::try_current().is_err());
        h_shell
            .ingest_raw_frame(
                "env-async".into(),
                "sock-async".into(),
                epoch,
                json!({
                    "type": "text_append",
                    "threadId": "thr-offscreen-flush",
                    "itemId": "a1",
                    "offset": 0,
                    "text": "final dirty flush off-tokio",
                    "isFinal": true
                })
                .to_string(),
                200,
            )
            .expect("ingest final text_append off-tokio");
        h_shell.flush_coalesced(300).expect("flush_coalesced");
        let _ = shell_tx.send(());
    });

    let shell_nonblocking = shell_rx.recv_timeout(Duration::from_millis(250)).is_ok();
    {
        let (lock, cv) = &*shell_gate;
        let mut st = lock.lock().expect("gate lock");
        st.1 = true;
        cv.notify_all();
    }
    t_shell.join().expect("join shell thread");
    assert!(
        shell_nonblocking,
        "off-Tokio flush_dirty_shell_cards_internal must enqueue asynchronously without blocking on shell_write_queue::serial"
    );

    // Part B: Save a real page for the visible thread, then hold an external SQLite EXCLUSIVE lock on
    // `conversations.sqlite` so any synchronous write there would stall on `busy_timeout_ms`.
    let conv_path = dir.path().join("conversations.sqlite");
    let cache = handle.conversation_cache();
    let page = br#"{"lines":[{"seq":7,"event":{"type":"item.completed","itemId":"m-7","text":"saved"}}],"hasMore":false}"#;
    cache
        .save_thread_baseline(
            cache.generation(),
            crate::cache::CacheWriteClass::Essential,
            "env-async".into(),
            "thr-vis".into(),
            7,
            page.to_vec(),
        )
        .expect("save page");
    let locker = rusqlite::Connection::open(&conv_path).expect("open locker");
    locker
        .execute_batch("BEGIN EXCLUSIVE;")
        .expect("begin exclusive");

    let (conv_tx, conv_rx) = mpsc::channel();
    let h_conv = Arc::clone(&handle);
    let t_conv = std::thread::spawn(move || {
        assert!(tokio::runtime::Handle::try_current().is_err());
        h_conv
            .ingest_raw_frame(
                "env-async".into(),
                "sock-async".into(),
                epoch,
                json!({
                    "type": "text_append",
                    "threadId": "thr-vis",
                    "itemId": "vis-1",
                    "offset": 0,
                    "text": "visible checkpoint off-tokio",
                    "isFinal": true
                })
                .to_string(),
                400,
            )
            .expect("ingest visible thread off-tokio");
        let _ = conv_tx.send(());
    });

    let conv_nonblocking = conv_rx.recv_timeout(Duration::from_millis(150)).is_ok();
    let _ = locker.execute_batch("ROLLBACK;");
    drop(locker);
    t_conv.join().expect("join conv thread");
    assert!(
        conv_nonblocking,
        "off-Tokio visible streaming must not block on the conversations.sqlite lock"
    );

    // After every background write finishes, the saved page is still the stored one.
    let quiesced = handle.quiesce_and_close(4_000, 500).expect("quiesce");
    assert!(quiesced.safe_to_suspend, "{quiesced:?}");
    let _ = handle.resume_writes(510).expect("resume");
    let stored = cache
        .load_thread_baseline(
            cache.generation(),
            CacheReadClass::Required,
            "env-async".into(),
            "thr-vis".into(),
        )
        .expect("load page")
        .expect("page still stored");
    assert_eq!(
        (stored.baseline_seq, stored.baseline.as_slice()),
        (7, page.as_slice())
    );
}

#[test]
fn r17b_single_pass_raw_value_parser_matches_core_parser_across_all_frame_types() {
    use goat2_client_core::pipeline::parse_pipeline_frame;
    use goat2_client_core::pipeline::types::{
        MAX_SHELL_CARD_JSON_BYTES, ParsedPipelineFrame, ParsedShellCard,
    };

    use super::parser::parse_pipeline_frame_single_pass;

    fn normalize_card(mut c: ParsedShellCard) -> (ParsedShellCard, serde_json::Value) {
        let blob_val: serde_json::Value =
            serde_json::from_str(&c.json_blob).expect("valid card json_blob");
        c.json_blob.clear();
        (c, blob_val)
    }

    let oversized_excerpt = "x".repeat(MAX_SHELL_CARD_JSON_BYTES + 128);
    let oversized_card_frame = json!({
        "type": "card_changed",
        "subId": "s-big",
        "card": {
            "id": "thr-oversized",
            "title": "Big Card",
            "status": "running",
            "latestAnswerExcerpt": oversized_excerpt,
            "updatedAt": "2026-12-20T00:00:00Z"
        }
    })
    .to_string();

    let corpus: Vec<String> = vec![
        r#"{"type":"text_append","threadId":"t1","itemId":"i1","offset":5,"text":"hello","streamKind":"assistant_text","isFinal":true,"replace":false,"title":"T","needsYou":true,"machine":{"nodeId":"m1"}}"#.into(),
        r#"{"type":"thread_event","threadId":"t1","machine":"m2","line":{"seq":1,"type":"run.started","runId":"r1"}}"#.into(),
        r#"{"type":"thread_event","threadId":"t1","line":{"seq":2,"type":"item.completed","runId":"r1","item":{"id":"i1","type":"assistant_message"}}}"#.into(),
        r#"{"type":"thread_event_batch","threadId":"t1","lines":[{"seq":3,"type":"request.opened","requestId":"req-1","kind":"approval","summary":"Run"},{"seq":4,"type":"request.resolved","requestId":"req-1","outcome":"approved"},{"seq":5,"type":"proposed_plan","itemId":"plan-1"},{"seq":6,"type":"run.finished","runId":"r1","outcome":"completed"}]}"#.into(),
        r#"{"type":"run.finished","threadId":"t2","runId":"r2","status":"failed","seq":9}"#.into(),
        r#"{"type":"thread_reset","threadId":"t1","epoch":"ep-9","machine":{"environmentId":"env-m"}}"#.into(),
        r#"{"type":"thread_caught_up","threadId":"t1","cursor":{"epoch":"e1","seq":5},"fold":{"activeRunId":"r5","openRequests":[{"requestId":"oq-1"},"oq-2"]},"card":{"id":"t1","title":"Caught","status":"running","openAsks":1,"updatedAt":"2026-12-20T01:02:03.456+02:00"}}"#.into(),
        r#"{"type":"thread_caught_up","threadId":"t2","fold":{"openRequests":{"oq-map":{}}}}"#.into(),
        r#"{"type":"thread_status","threadId":"t1","title":"Status","preview":"prev","isRunning":false,"needsYou":true}"#.into(),
        r#"{"type":"outbox_ack","clientRequestId":"cid-42"}"#.into(),
        r#"{"type":"cards","subId":"s1","machine":{"nodeId":"m-cards"},"cards":[{"id":"c1","title":"One","projectId":"p1","status":"idle","unread":true,"owned":false,"updatedAtMs":1234},{"id":"c2","title":"Two","archivedAt":"2026-12-20T00:00:00Z","updatedAt":"2026-12-20T00:00:00Z"}]}"#.into(),
        r#"{"type":"cards_changed","subId":"s1","cards":[{"id":"c3","title":"Three","needsYou":{"kind":"approval"},"updatedAtMs":2000}]}"#.into(),
        r#"{"type":"card_removed","subId":"s1","threadId":"c1","machine":{"id":"m-rem"}}"#.into(),
        r#"{"type":"cards_reset","subId":"s1","epoch":"ep-3","cards":[{"id":"c4","title":"Four"}]}"#.into(),
        r#"{"type":"inbox","subId":"s2","part":{"snapshotId":"snap-1","index":0,"last":true},"items":[{"id":"dec-1","title":"Approve"}],"unreadable":[{"id":"bad-1"}]}"#.into(),
        r#"{"type":"projects","subId":"s3","projects":[{"id":"p1"}]}"#.into(),
        r#"{"type":"fleet","subId":"s4","snapshot":{"machines":[]}}"#.into(),
        r#"{"type":"fleet_summary","subId":"s5","machines":[]}"#.into(),
        r#"{"type":"host_status","subId":"s6","pressure":{"level":"normal"}}"#.into(),
        r#"{"type":"bot_roster","subId":"s7","bots":[{"botId":"main","name":"GOAT","purpose":"Assist","pinned":true,"unreadCount":2,"updatedAt":"2026-12-20T00:00:00Z"}]}"#.into(),
        r#"{"type":"bot_changed","subId":"s7","bot":{"botId":"bot:ops","name":"Ops","archived":true}}"#.into(),
        r#"{"type":"bot_removed","subId":"s7","botId":"ops"}"#.into(),
        r#"{"type":"usage","subId":"s8","snapshot":{"windows":[]}}"#.into(),
        r#"{"type":"settings","subId":"s9","settings":{"keepAwake":true}}"#.into(),
        r#"{"type":"phone_hello","capabilities":["push/1"]}"#.into(),
        r#"[1, 2, 3]"#.into(),
        r#"not valid json"#.into(),
        oversized_card_frame,
    ];

    for raw in &corpus {
        let expected = parse_pipeline_frame(raw);
        let actual = parse_pipeline_frame_single_pass(raw);
        match (expected, actual) {
            (
                ParsedPipelineFrame::CardsSnapshot {
                    machine_id: m1,
                    cards: c1,
                },
                ParsedPipelineFrame::CardsSnapshot {
                    machine_id: m2,
                    cards: c2,
                },
            ) => {
                assert_eq!(m1, m2);
                assert_eq!(
                    c1.into_iter().map(normalize_card).collect::<Vec<_>>(),
                    c2.into_iter().map(normalize_card).collect::<Vec<_>>(),
                    "CardsSnapshot mismatch for {raw}"
                );
            }
            (
                ParsedPipelineFrame::CardsChanged { cards: c1 },
                ParsedPipelineFrame::CardsChanged { cards: c2 },
            ) => {
                assert_eq!(
                    c1.into_iter().map(normalize_card).collect::<Vec<_>>(),
                    c2.into_iter().map(normalize_card).collect::<Vec<_>>(),
                    "CardsChanged mismatch for {raw}"
                );
            }
            (
                ParsedPipelineFrame::CardsReset {
                    machine_id: m1,
                    epoch: e1,
                    has_left: l1,
                    cards: c1,
                },
                ParsedPipelineFrame::CardsReset {
                    machine_id: m2,
                    epoch: e2,
                    has_left: l2,
                    cards: c2,
                },
            ) => {
                assert_eq!((m1, e1, l1), (m2, e2, l2));
                assert_eq!(
                    c1.into_iter().map(normalize_card).collect::<Vec<_>>(),
                    c2.into_iter().map(normalize_card).collect::<Vec<_>>(),
                    "CardsReset mismatch for {raw}"
                );
            }
            (
                ParsedPipelineFrame::BotRosterSnapshot {
                    machine_id: m1,
                    bots: b1,
                    raw_json: r1,
                },
                ParsedPipelineFrame::BotRosterSnapshot {
                    machine_id: m2,
                    bots: b2,
                    raw_json: r2,
                },
            ) => {
                assert_eq!((m1, r1), (m2, r2));
                assert_eq!(
                    b1.into_iter().map(normalize_card).collect::<Vec<_>>(),
                    b2.into_iter().map(normalize_card).collect::<Vec<_>>(),
                    "BotRosterSnapshot mismatch for {raw}"
                );
            }
            (
                ParsedPipelineFrame::BotChanged {
                    machine_id: m1,
                    bot: b1,
                    archived: a1,
                },
                ParsedPipelineFrame::BotChanged {
                    machine_id: m2,
                    bot: b2,
                    archived: a2,
                },
            ) => {
                assert_eq!((m1, a1), (m2, a2));
                assert_eq!(normalize_card(b1), normalize_card(b2));
            }
            (
                ParsedPipelineFrame::ThreadCaughtUp {
                    thread_id: t1,
                    machine_id: m1,
                    active_run_id: r1,
                    has_open_requests: h1,
                    open_request_ids: o1,
                    has_fold: f1,
                    card: c1,
                },
                ParsedPipelineFrame::ThreadCaughtUp {
                    thread_id: t2,
                    machine_id: m2,
                    active_run_id: r2,
                    has_open_requests: h2,
                    open_request_ids: o2,
                    has_fold: f2,
                    card: c2,
                },
            ) => {
                assert_eq!((t1, m1, r1, h1, o1, f1), (t2, m2, r2, h2, o2, f2));
                assert_eq!(c1.map(normalize_card), c2.map(normalize_card));
            }
            (
                ParsedPipelineFrame::InboxSnapshot {
                    sub_id: s1,
                    part: p1,
                    items_json: i1,
                    unreadable_json: u1,
                    raw_json: r1,
                },
                ParsedPipelineFrame::InboxSnapshot {
                    sub_id: s2,
                    part: p2,
                    items_json: i2,
                    unreadable_json: u2,
                    raw_json: r2,
                },
            ) => {
                assert_eq!((s1, p1, r1), (s2, p2, r2));
                let parse_vec = |v: Vec<String>| -> Vec<serde_json::Value> {
                    v.into_iter()
                        .map(|s| serde_json::from_str(&s).expect("item json"))
                        .collect()
                };
                assert_eq!(parse_vec(i1), parse_vec(i2));
                assert_eq!(
                    u1.map(|s| serde_json::from_str::<serde_json::Value>(&s).unwrap()),
                    u2.map(|s| serde_json::from_str::<serde_json::Value>(&s).unwrap())
                );
            }
            (exp, act) => assert_eq!(exp, act, "frame mismatch for {raw}"),
        }
    }
}

#[test]
fn r17b_card_indexes_handle_is_shared_live_and_tracks_ingested_cards() {
    use crate::shell_store_ffi::{FfiCacheShellCardKey, FfiCardQueryFilter};

    let dir = tempfile::tempdir().expect("tempdir");
    let handle = test_handle(&dir);
    let idx_a = handle.card_indexes();
    let idx_b = handle.card_indexes();
    assert!(
        Arc::ptr_eq(&idx_a, &idx_b),
        "NativeClientHandle::card_indexes() must return the same live Arc<CardIndexes>"
    );

    let epoch = handle
        .attach_socket("env-idx".into(), "sock-idx".into(), 100)
        .expect("attach")
        .attachment_epoch;

    // 1. Ingest a `cards` snapshot and verify `card_indexes()` reflects it immediately without waiting for SQLite.
    handle
        .ingest_raw_frame(
            "env-idx".into(),
            "sock-idx".into(),
            epoch,
            json!({
                "type": "cards",
                "subId": "s-idx",
                "cards": [
                    {"id": "thr-1", "title": "First", "projectId": "p1", "status": "running", "updatedAtMs": 200},
                    {"id": "thr-2", "title": "Second", "projectId": "p2", "status": "needs_you", "openAsks": 1, "updatedAtMs": 300}
                ]
            })
            .to_string(),
            300,
        )
        .expect("ingest cards");

    let summary = idx_a.shell_summary().expect("shell_summary");
    assert_eq!(summary.total_cards, 2);
    assert_eq!(summary.total_running, 1);
    assert_eq!(summary.total_needs_you, 1);

    let page = idx_b
        .query_cards(
            FfiCardQueryFilter {
                machine_id: Some("env-idx".into()),
                ..FfiCardQueryFilter::default()
            },
            None,
            50,
        )
        .expect("query_cards");
    assert_eq!(page.cards.len(), 2);
    assert_eq!(page.cards[0].thread_id, "thr-2");
    assert_eq!(page.cards[1].thread_id, "thr-1");

    // 2. `card_removed` removes from live `CardIndexes` immediately.
    handle
        .ingest_raw_frame(
            "env-idx".into(),
            "sock-idx".into(),
            epoch,
            json!({
                "type": "card_removed",
                "subId": "s-idx",
                "threadId": "thr-1"
            })
            .to_string(),
            350,
        )
        .expect("card_removed");
    let got = idx_a
        .get_shell_cards(vec![
            FfiCacheShellCardKey {
                machine_id: "env-idx".into(),
                thread_id: "thr-1".into(),
            },
            FfiCacheShellCardKey {
                machine_id: "env-idx".into(),
                thread_id: "thr-2".into(),
            },
        ])
        .expect("get_shell_cards");
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].thread_id, "thr-2");
}

#[test]
fn r17b_r1_card_indexes_preserves_parent_thread_id_and_root_filtering() {
    use crate::shell_store_ffi::FfiCardQueryFilter;

    let dir = tempfile::tempdir().expect("tempdir");
    let handle = test_handle(&dir);
    let epoch = handle
        .attach_socket("env-lin".into(), "sock-lin".into(), 100)
        .expect("attach")
        .attachment_epoch;

    handle
        .ingest_raw_frame(
            "env-lin".into(),
            "sock-lin".into(),
            epoch,
            json!({
                "type": "cards",
                "subId": "s-lin",
                "cards": [
                    {"id": "thr-root", "title": "Root", "projectId": "p1", "status": "idle", "updatedAtMs": 500},
                    {"id": "thr-child-1", "title": "Child ParentRef", "projectId": "p1", "parent": {"threadId": "thr-root"}, "status": "running", "updatedAtMs": 400},
                    {"id": "thr-child-2", "title": "Child LaunchedBy", "projectId": "p1", "launchedBy": {"threadId": "thr-root", "environmentId": "env-lin"}, "status": "idle", "updatedAtMs": 300}
                ]
            })
            .to_string(),
            500,
        )
        .expect("ingest lineage cards");

    let idx = handle.card_indexes();
    let roots = idx
        .query_cards(
            FfiCardQueryFilter {
                machine_id: Some("env-lin".into()),
                root_only: Some(true),
                ..FfiCardQueryFilter::default()
            },
            None,
            50,
        )
        .expect("query roots");
    assert_eq!(roots.cards.len(), 1, "only thr-root must match root_only");
    assert_eq!(roots.cards[0].thread_id, "thr-root");
    assert!(roots.cards[0].is_root);

    let children = idx
        .query_cards(
            FfiCardQueryFilter {
                machine_id: Some("env-lin".into()),
                parent_thread_id: Some("thr-root".into()),
                ..FfiCardQueryFilter::default()
            },
            None,
            50,
        )
        .expect("query children");
    assert_eq!(
        children.cards.len(),
        2,
        "both parent and launchedBy children must match parent_thread_id"
    );
    assert!(children.cards.iter().all(|c| !c.is_root));
}

#[test]
fn r17b_r1_sync_dedups_duplicate_ids_keeping_newest_and_rejects_mismatched_env() {
    use crate::cache_shell_ffi::FfiShellCard;
    use crate::native_client_ffi::pipeline::MegazordInner;

    let dir = tempfile::tempdir().expect("tempdir");
    let handle = test_handle(&dir);
    let epoch = handle
        .attach_socket("env-dup".into(), "sock-dup".into(), 100)
        .expect("attach")
        .attachment_epoch;

    // 2,050 unique cards + duplicate `"thr-dup"` where an OLDER card arrives AFTER a NEWER card.
    let mut cards: Vec<serde_json::Value> = (0..2_050u64)
        .map(|i| {
            json!({
                "id": format!("thr-u-{i:04}"),
                "title": format!("U {i}"),
                "status": "idle",
                "updatedAtMs": 1_000 + i
            })
        })
        .collect();
    cards.push(json!({
        "id": "thr-dup",
        "title": "Newest Duplicate",
        "status": "running",
        "updatedAtMs": 99_999
    }));
    cards.push(json!({
        "id": "thr-dup",
        "title": "Older Duplicate Should Lose",
        "status": "idle",
        "updatedAtMs": 500
    }));

    handle
        .ingest_raw_frame(
            "env-dup".into(),
            "sock-dup".into(),
            epoch,
            json!({
                "type": "cards",
                "subId": "s-dup",
                "cards": cards
            })
            .to_string(),
            200,
        )
        .expect("ingest dup snapshot");

    let _ = handle.shell_cards_summary().expect("drain");
    let conv_gen = handle.conversation_cache().generation();
    let stored = handle
        .conversation_cache()
        .get_shell_cards(
            conv_gen,
            CacheReadClass::Required,
            vec![crate::shell_store_ffi::FfiCacheShellCardKey {
                machine_id: "env-dup".into(),
                thread_id: "thr-dup".into(),
            }],
        )
        .expect("get dup")
        .into_iter()
        .next()
        .expect("dup present");
    assert_eq!(stored.title, "Newest Duplicate");
    assert_eq!(stored.updated_at_ms, 99_999);

    // Validation check: mismatched `environment_id` inside >2,000 batch must be rejected cleanly.
    let dir_val = tempfile::tempdir().expect("tempdir val");
    let conv = dir_val.path().join("val.sqlite");
    let inner = MegazordInner::new(default_native_client_config(
        conv.to_string_lossy().into_owned(),
    ))
    .expect("inner");
    let mut bad_batch: Vec<FfiShellCard> = (0..2_005u64)
        .map(|i| FfiShellCard {
            environment_id: "env-a".into(),
            thread_id: format!("t-{i}"),
            kind: "thread".into(),
            title: "ok".into(),
            subtitle: String::new(),
            project_id: String::new(),
            status: "idle".into(),
            owned: true,
            unread_count: 0,
            sort_ts_ms: 100,
            json_blob: "{}".into(),
        })
        .collect();
    bad_batch[1_500].environment_id = "env-wrong".into();
    let g = inner.shell_cache.generation();
    inner.sync_environment_cards_chunked(g, "env-a", &Some("thread".into()), bad_batch);
    let counts = inner
        .shell_cache
        .cards_counts(
            g,
            CacheReadClass::Required,
            FfiShellCardCountFilter {
                environment_id: None,
                kind: None,
                owned_only: false,
            },
        )
        .expect("counts");
    assert_eq!(
        counts.total, 0,
        "mismatched environment_id batch must be rejected without partial writes"
    );
}

#[test]
fn r17b_r1_single_pass_parser_accepts_duplicate_json_keys_last_key_wins() {
    use crate::native_client_ffi::FfiNativeClientChange;
    use crate::rpc_ffi::FfiRpcRequestSpec;
    use goat2_client_core::pipeline::parse_pipeline_frame;

    use super::parser::parse_pipeline_frame_single_pass;

    // 1. Pipeline frame parity with duplicate known keys (last key wins, matching serde_json::Value).
    let dup_text = r#"{"type":"other","type":"text_append","threadId":"old","threadId":"t-win","itemId":"i1","offset":0,"text":"first","text":"winner"}"#;
    assert_eq!(
        parse_pipeline_frame_single_pass(dup_text),
        parse_pipeline_frame(dup_text)
    );
    let dup_card = r#"{"type":"card_changed","card":{"id":"c1","title":"old","title":"new-title","status":"idle","status":"running"}}"#;
    let parsed_card = parse_pipeline_frame_single_pass(dup_card);
    match parsed_card {
        goat2_client_core::pipeline::types::ParsedPipelineFrame::CardsChanged { cards } => {
            assert_eq!(cards.len(), 1);
            assert_eq!(cards[0].title, "new-title");
            assert_eq!(cards[0].status, "running");
        }
        other => panic!("expected CardsChanged, got {other:?}"),
    }

    // 2. Duplicate-key RPC response MUST still route into HostRpcClientHandle and settle!
    let dir = tempfile::tempdir().expect("tempdir");
    let handle = test_handle(&dir);
    let epoch = handle
        .attach_socket("env-r".into(), "sock-r".into(), 100)
        .expect("attach")
        .attachment_epoch;
    let out = handle
        .send_rpc_request(
            FfiRpcRequestSpec {
                environment_id: "env-r".into(),
                method: "read_page".into(),
                params_json: "{}".into(),
                timeout_ms: Some(5_000),
            },
            "sock-r".into(),
            epoch,
            None,
            false,
            110,
        )
        .expect("send rpc");
    let req_id = out.request_id.expect("req_id");
    let _ = handle.drain_changes(0).expect("drain setup");

    let dup_rpc = format!(
        r#"{{"type":"command_result","reqId":"stale","reqId":"{req_id}","ok":false,"ok":true,"value":{{"items":[]}}}}"#
    );
    handle
        .ingest_raw_frame("env-r".into(), "sock-r".into(), epoch, dup_rpc, 120)
        .expect("ingest dup rpc");
    let batch = handle.drain_changes(0).expect("drain");
    assert!(
        batch.changes.iter().any(|c| matches!(
            c,
            FfiNativeClientChange::RpcResponseReceived { request_id, ok: true, .. }
                if request_id == &req_id
        )),
        "duplicate-key command_result must settle RPC request cleanly: {batch:?}"
    );
}

#[test]
fn r17b_r1_failed_dirty_upsert_never_resurrects_card_removed_in_newer_epoch() {
    use crate::cache_shell_ffi::FfiShellCard;
    use crate::native_client_ffi::pipeline::MegazordInner;

    let dir = tempfile::tempdir().expect("tempdir");
    let conv = dir.path().join("resurrect.sqlite");
    let mut cfg = default_native_client_config(conv.to_string_lossy().into_owned());
    cfg.shell_cache.busy_timeout_ms = 20;
    let inner = MegazordInner::new(cfg).expect("inner");

    // Seed conversations.sqlite v3 shell_store so the file exists, then pause writes
    // (`will_resign_active`) while keeping `cache_writes_enabled = true` to deterministically fail
    // `upsert_shell_cards` (Paused) after `shell_flush_epoch` advances via `card_removed`!
    let conv_gen = inner.conversation_cache.generation();
    let card = FfiShellCard {
        environment_id: "env-res".into(),
        thread_id: "thr-dead".into(),
        kind: "thread".into(),
        title: "Soon Deleted".into(),
        subtitle: String::new(),
        project_id: "default".into(),
        status: "running".into(),
        owned: true,
        unread_count: 0,
        sort_ts_ms: 100,
        json_blob: r#"{"totalUtf16Len":1}"#.into(),
    };
    let _ = inner
        .conversation_cache
        .upsert_shell_cards(
            conv_gen,
            crate::cache::CacheWriteClass::Essential,
            vec![super::v3_store::v2_card_to_v3_record(&card)],
        )
        .expect("seed v3 card");

    // Pause conversation_cache so `CacheWriteClass::Optional` upsert returns `Err(Paused)`, and
    // put `thr-dead` in `dirty_shell_cards` at epoch 0 while bumping `shell_flush_epoch` to 1
    // (simulating a concurrent `card_removed` advancing the epoch while flush runs!).
    let resign_prep = inner.conversation_cache.begin_resign();
    let _ = inner.conversation_cache.finish_resign(resign_prep);
    {
        let mut guard = inner.lock_runtime().expect("runtime");
        guard.insert_dirty_shell_card_with_epoch(("env-res".into(), "thr-dead".into()), 0, card);
        guard.shell_flush_epoch = 1;
    }

    // Flush for max_epoch=Some(0): `cards_upsert` fails (Paused), and MUST drop the epoch-0 card
    // instead of re-queueing it because `shell_flush_epoch (1) > 0`!
    let _ = inner
        .flush_dirty_shell_cards_for_epoch_locked(Some(0))
        .expect("flush epoch 0");

    let remaining = {
        let guard = inner.lock_runtime().expect("runtime");
        guard.dirty_shell_cards.len()
    };
    assert_eq!(
        remaining, 0,
        "failed dirty upsert from superseded epoch 0 must NOT re-queue into dirty_shell_cards"
    );
}

#[test]
fn silent_bot_subtitle_is_filtered_on_both_mobile_decode_paths() {
    use goat2_client_core::pipeline::{parse_pipeline_frame, types::ParsedPipelineFrame};
    let raw = r#"{"type":"card_changed","card":{"id":"b","kind":"bot","latestAnswerExcerpt":"`HEARTBEAT_OK`","unread":true}}"#;
    for frame in [
        parse_pipeline_frame(raw),
        super::parser::parse_pipeline_frame_single_pass(raw),
    ] {
        let ParsedPipelineFrame::CardsChanged { cards } = frame else {
            panic!("missing cards")
        };
        assert_eq!(cards[0].subtitle, "");
        assert_eq!(cards[0].unread_count, 0);
    }
}
