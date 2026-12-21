use std::sync::Arc;

use serde_json::json;

use crate::cache::default_conversation_cache_config;
use crate::cache_shell_ffi::default_cache_shell_config;
use crate::native_client_ffi::{
    FfiNativeClientChange, FfiNativeClientConfig, NativeClientHandle, default_native_client_config,
};
use crate::rpc_ffi::FfiRpcRequestSpec;
use crate::thread_session_ffi::{
    FfiActivityBucket, FfiActivityFilter, FfiActivityItemInput, FfiActivityItemKey,
    FfiActivityItemKind, FfiActivityTab, FfiNeedsYouReason,
};

fn test_handle(dir: &tempfile::TempDir) -> Arc<NativeClientHandle> {
    let conv = dir.path().join("conversations.sqlite");
    let mut cfg: FfiNativeClientConfig =
        default_native_client_config(conv.to_string_lossy().into_owned());
    cfg.conversation_cache = default_conversation_cache_config();
    cfg.shell_cache = default_cache_shell_config();
    NativeClientHandle::new(cfg).expect("new handle")
}

#[test]
fn merge_preserved_activity_input_preserves_all_user_metadata_and_plan_flag_without_full_scan() {
    let dir = tempfile::tempdir().expect("tempdir");
    let handle = test_handle(&dir);
    let epoch = handle
        .attach_socket("env-1".into(), "sock-1".into(), 100)
        .expect("attach")
        .attachment_epoch;

    // 1. Seed a snoozed, pinned, archived, read, explicitly titled thread.
    handle
        .thread_session()
        .upsert_activity_item(
            FfiActivityItemInput {
                key: FfiActivityItemKey {
                    environment_id: "env-1".into(),
                    item_id: "thr-snoozed".into(),
                },
                kind: FfiActivityItemKind::Thread,
                tab: FfiActivityTab::Threads,
                title: "Pinned Snoozed Title".into(),
                owned_by_current_user: true,
                has_pending_approvals: false,
                has_pending_user_input: false,
                pending_user_input_at_ms: None,
                has_pending_subagent_request: false,
                pending_guest_message_count: 0,
                has_actionable_proposed_plan: false,
                is_running: false,
                is_failed: false,
                failed_at_ms: None,
                has_runtime_error: false,
                is_settled: true,
                is_archived: true,
                is_pinned: true,
                snoozed_at_ms: Some(90),
                snoozed_until_ms: Some(50_000),
                last_activity_at_ms: 95,
                last_read_at_ms: Some(95),
            },
            100,
        )
        .expect("seed snoozed");

    // 2. Seed a settled, non-snoozed thread AND a thread with ActionableProposedPlan.
    handle
        .thread_session()
        .upsert_activity_item(
            FfiActivityItemInput {
                key: FfiActivityItemKey {
                    environment_id: "env-1".into(),
                    item_id: "thr-settled".into(),
                },
                kind: FfiActivityItemKind::Thread,
                tab: FfiActivityTab::Threads,
                title: "Settled Explicit".into(),
                owned_by_current_user: false,
                has_pending_approvals: false,
                has_pending_user_input: false,
                pending_user_input_at_ms: None,
                has_pending_subagent_request: false,
                pending_guest_message_count: 0,
                has_actionable_proposed_plan: false,
                is_running: false,
                is_failed: false,
                failed_at_ms: None,
                has_runtime_error: false,
                is_settled: true,
                is_archived: false,
                is_pinned: true,
                snoozed_at_ms: None,
                snoozed_until_ms: None,
                last_activity_at_ms: 95,
                last_read_at_ms: Some(95),
            },
            100,
        )
        .expect("seed settled");

    handle
        .thread_session()
        .upsert_activity_item(
            FfiActivityItemInput {
                key: FfiActivityItemKey {
                    environment_id: "env-1".into(),
                    item_id: "thr-plan".into(),
                },
                kind: FfiActivityItemKind::Thread,
                tab: FfiActivityTab::Threads,
                title: "Plan Thread".into(),
                owned_by_current_user: true,
                has_pending_approvals: false,
                has_pending_user_input: false,
                pending_user_input_at_ms: None,
                has_pending_subagent_request: false,
                pending_guest_message_count: 0,
                has_actionable_proposed_plan: true,
                is_running: false,
                is_failed: false,
                failed_at_ms: None,
                has_runtime_error: false,
                is_settled: false,
                is_archived: false,
                is_pinned: false,
                snoozed_at_ms: None,
                snoozed_until_ms: None,
                last_activity_at_ms: 95,
                last_read_at_ms: Some(80),
            },
            100,
        )
        .expect("seed plan");

    // Trigger live metadata updates without explicit title on all three threads.
    for (thr, extra) in [
        (
            "thr-snoozed",
            json!({"isRunning": false, "needsYou": false}),
        ),
        (
            "thr-settled",
            json!({"isRunning": false, "needsYou": false}),
        ),
        ("thr-plan", json!({"isRunning": false, "needsYou": true})),
    ] {
        let mut frame = json!({
            "type": "thread_status",
            "threadId": thr,
            "preview": "updated preview"
        });
        frame
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        handle
            .ingest_raw_frame(
                "env-1".into(),
                "sock-1".into(),
                epoch,
                frame.to_string(),
                200,
            )
            .expect("ingest thread_status");
    }

    let items = handle
        .thread_session()
        .list_activity_items(
            FfiActivityFilter {
                tab: FfiActivityTab::All,
                owned_agents_only: false,
                include_snoozed: true,
                include_settled: true,
                include_archived: true,
                environment_id: Some("env-1".into()),
            },
            250,
        )
        .expect("list");
    let find = |id: &str| {
        items
            .iter()
            .find(|it| it.key.item_id == id)
            .expect("item present")
    };

    let snoozed = find("thr-snoozed");
    assert!(snoozed.is_pinned);
    assert!(snoozed.is_archived);
    assert_eq!(snoozed.title, "Pinned Snoozed Title");
    assert_eq!(snoozed.last_read_at_ms, Some(95));
    assert_eq!(
        snoozed.snooze.as_ref().map(|s| (
            s.snoozed_at_ms,
            s.snoozed_until_ms,
            s.previous_is_settled
        )),
        Some((Some(90), 50_000, true))
    );

    let settled = find("thr-settled");
    assert!(settled.is_pinned);
    assert!(!settled.is_archived);
    assert!(!settled.owned_by_current_user);
    assert_eq!(settled.title, "Settled Explicit");
    assert_eq!(settled.last_read_at_ms, Some(95));
    assert_eq!(settled.bucket, FfiActivityBucket::Settled);

    let plan = find("thr-plan");
    assert_eq!(plan.title, "Plan Thread");
    assert_eq!(plan.last_read_at_ms, Some(80));
    assert!(
        plan.needs_you_reasons
            .contains(&FfiNeedsYouReason::ActionableProposedPlan),
        "ActionableProposedPlan must be preserved across thread_status updates"
    );
}

#[test]
fn burst_1000_card_and_status_frames_plus_rpc_completes_without_on2_scan() {
    let dir = tempfile::tempdir().expect("tempdir");
    let handle = test_handle(&dir);
    let epoch = handle
        .attach_socket("env-burst".into(), "sock-burst".into(), 100)
        .expect("attach")
        .attachment_epoch;

    let rpc_out = handle
        .send_rpc_request(
            FfiRpcRequestSpec {
                environment_id: "env-burst".into(),
                method: "read_page".into(),
                params_json: "{}".into(),
                timeout_ms: Some(5_000),
            },
            "sock-burst".into(),
            epoch,
            Some("cid-burst-rpc".into()),
            false,
            110,
        )
        .expect("send rpc");
    let req_id = rpc_out.request_id.expect("request_id");
    let _ = handle.drain_changes(0).expect("drain setup");

    // Ingest 1,000 thread_status + card_changed frames followed by an RPC response inside a
    // Tokio `spawn_blocking` context (matching real Pen socket callback delivery on `"goat-pen-rs"`).
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("tokio runtime");
    let h = Arc::clone(&handle);
    let req_id_c = req_id.clone();
    let in_tokio_context = rt.block_on(async move {
        tokio::task::spawn_blocking(move || {
            let has_rt = tokio::runtime::Handle::try_current().is_ok();
            for i in 0..1_000u64 {
                let card_frame = json!({
                    "type": "card_changed",
                    "subId": "s1",
                    "card": {
                        "id": format!("thr-card-{i}"),
                        "title": format!("Card {i}"),
                        "status": "idle",
                        "updatedAt": "2026-12-20T00:00:00Z"
                    }
                })
                .to_string();
                h.ingest_raw_frame(
                    "env-burst".into(),
                    "sock-burst".into(),
                    epoch,
                    card_frame,
                    200 + i,
                )
                .expect("ingest card_changed");

                let status_frame = json!({
                    "type": "thread_status",
                    "threadId": format!("thr-burst-{i}"),
                    "title": format!("Thread {i}"),
                    "isRunning": i % 10 == 0,
                    "needsYou": i % 25 == 0
                })
                .to_string();
                h.ingest_raw_frame(
                    "env-burst".into(),
                    "sock-burst".into(),
                    epoch,
                    status_frame,
                    200 + i,
                )
                .expect("ingest status");

                if i == 500 {
                    let rpc_resp = json!({
                        "type": "command_result",
                        "reqId": req_id_c,
                        "ok": true,
                        "result": {"items": []}
                    })
                    .to_string();
                    h.ingest_raw_frame(
                        "env-burst".into(),
                        "sock-burst".into(),
                        epoch,
                        rpc_resp,
                        200 + i,
                    )
                    .expect("ingest rpc response");
                }
            }
            has_rt
        })
        .await
        .expect("spawn_blocking burst")
    });
    assert!(
        in_tokio_context,
        "spawn_blocking callback must enter Tokio context so SQLite writes offload off-thread"
    );

    let batch = handle.drain_changes(0).expect("drain");
    assert!(
        batch.changes.iter().any(|c| matches!(
            c,
            FfiNativeClientChange::RpcResponseReceived { request_id, ok: true, .. }
                if request_id == &req_id
        )),
        "RPC response must be delivered cleanly during 1,000-card + 1,000-status burst"
    );

    // Proof: 1,000 thread_status + 1,000 card_changed ingests perform ZERO full list_activity_items scans.
    assert_eq!(
        handle.thread_session().debug_list_items_calls(),
        0,
        "merge_preserved_activity_input must NEVER call list_activity_items"
    );
    // Verify shell cards summary still drains queued writes cleanly.
    let summary = handle.shell_cards_summary().expect("shell_cards_summary");
    assert!(
        summary.total > 0,
        "offloaded shell card writes must commit cleanly"
    );
}

#[test]
fn off_tokio_ingest_dispatches_shell_persist_async_preserving_fifo_and_quiesce_durability() {
    use std::sync::{Condvar, Mutex, mpsc};
    use std::time::Duration;

    use crate::cache::CacheReadClass;
    use goat2_client_core::pipeline::types::SHELL_SNAPSHOT_NAMESPACE;

    let dir = tempfile::tempdir().expect("tempdir");
    let handle = test_handle(&dir);
    let epoch = handle
        .attach_socket("env-off".into(), "sock-off".into(), 100)
        .expect("attach")
        .attachment_epoch;

    // 1. Block `goat-shell-writer` inside a gate job so any synchronous `run_serialized_sync`
    //    caller would block on `serial` until the gate releases.
    let gate = Arc::new((Mutex::new((false, false)), Condvar::new()));
    let g_worker = Arc::clone(&gate);
    handle.shell_cache().shell_write_queue().enqueue(move || {
        let (lock, cv) = &*g_worker;
        let mut st = lock.lock().expect("gate lock");
        st.0 = true; // started
        cv.notify_all();
        while !st.1 {
            let (next, _) = cv.wait_timeout(st, Duration::from_secs(5)).expect("wait");
            st = next;
        }
    });
    // Wait until gate job is strictly in-flight (holding `serial`).
    {
        let (lock, cv) = &*gate;
        let mut st = lock.lock().expect("gate lock");
        while !st.0 {
            st = cv.wait(st).expect("wait started");
        }
    }

    // 2. Call `ingest_raw_frame` with a `cards` frame from a plain `std::thread::spawn` (NO Tokio
    //    runtime!). It MUST return asynchronously without blocking behind the held `serial` lock.
    let (done_tx, done_rx) = mpsc::channel();
    let h_ingest = Arc::clone(&handle);
    let ingest_thread = std::thread::spawn(move || {
        assert!(
            tokio::runtime::Handle::try_current().is_err(),
            "test thread must be off-Tokio"
        );
        let cards_frame = json!({
            "type": "cards",
            "subId": "s-off",
            "cards": [
                {"id": "thr-async-1", "title": "Async Card", "status": "idle", "updatedAt": "2026-12-20T00:00:00Z"}
            ]
        })
        .to_string();
        h_ingest
            .ingest_raw_frame("env-off".into(), "sock-off".into(), epoch, cards_frame, 200)
            .expect("off-tokio cards ingest");
        let _ = done_tx.send(());
    });

    let returned_async = done_rx.recv_timeout(Duration::from_millis(250)).is_ok();

    // Always release the gate before asserting so the test never hangs on failure.
    {
        let (lock, cv) = &*gate;
        let mut st = lock.lock().expect("gate lock");
        st.1 = true;
        cv.notify_all();
    }
    ingest_thread.join().expect("join ingest thread");
    assert!(
        returned_async,
        "off-Tokio ingest_raw_frame must dispatch apply_shell_persist_actions asynchronously onto shell_write_queue without blocking on serial"
    );

    // 3. Verify strict FIFO ordering on plain `std::thread::spawn` (off-Tokio):
    //    text_append -> cards_reset -> post-reset text_append must NEVER resurrect deleted cards.
    let h_fifo = Arc::clone(&handle);
    std::thread::spawn(move || {
        assert!(tokio::runtime::Handle::try_current().is_err());
        for iter in 0..10u64 {
            let ts = 300 + iter * 50;
            h_fifo
                .ingest_raw_frame(
                    "env-off".into(),
                    "sock-off".into(),
                    epoch,
                    json!({
                        "type": "text_append",
                        "threadId": format!("thr-del-{iter}"),
                        "itemId": "a1",
                        "offset": 0,
                        "text": "will be reset",
                        "isFinal": true
                    })
                    .to_string(),
                    ts,
                )
                .expect("pre-reset text_append");
            h_fifo
                .ingest_raw_frame(
                    "env-off".into(),
                    "sock-off".into(),
                    epoch,
                    json!({
                        "type": "cards_reset",
                        "subId": "s-off",
                        "reason": "epoch_changed",
                        "epoch": format!("ep-off-{iter}")
                    })
                    .to_string(),
                    ts + 10,
                )
                .expect("off-tokio cards_reset");
            h_fifo
                .ingest_raw_frame(
                    "env-off".into(),
                    "sock-off".into(),
                    epoch,
                    json!({
                        "type": "text_append",
                        "threadId": format!("thr-keep-{iter}"),
                        "itemId": "a2",
                        "offset": 0,
                        "text": "survives reset",
                        "isFinal": true
                    })
                    .to_string(),
                    ts + 20,
                )
                .expect("post-reset text_append");
        }
    })
    .join()
    .expect("join fifo thread");

    let summary = handle.shell_cards_summary().expect("shell_cards_summary");
    assert_eq!(
        summary.total, 1,
        "only the final post-reset card must exist after off-Tokio FIFO sequence"
    );
    let conv_gen = handle.conversation_cache().generation();
    assert!(
        handle
            .conversation_cache()
            .get_shell_cards(
                conv_gen,
                CacheReadClass::Required,
                vec![crate::shell_store_ffi::FfiCacheShellCardKey {
                    machine_id: "env-off".into(),
                    thread_id: "thr-del-9".into(),
                }],
            )
            .expect("get_shell_cards del")
            .is_empty(),
        "deleted card must not resurrect"
    );
    assert_eq!(
        handle
            .conversation_cache()
            .get_shell_cards(
                conv_gen,
                CacheReadClass::Required,
                vec![crate::shell_store_ffi::FfiCacheShellCardKey {
                    machine_id: "env-off".into(),
                    thread_id: "thr-keep-9".into(),
                }],
            )
            .expect("get_shell_cards keep")
            .len(),
        1,
        "post-reset card must survive"
    );

    // 4. Verify `quiesce_and_close` flush durability for queued off-Tokio `apply_shell_persist_actions`:
    //    hold the queue briefly with a barrier, enqueue `card_changed` + `inbox` off-Tokio, release
    //    the barrier concurrently right as `quiesce_and_close(500, ...)` starts, and assert both
    //    `safe_to_suspend == true` (0 open FDs) AND durable persistence across resume!
    let q_gate = Arc::new((Mutex::new((false, false)), Condvar::new()));
    let q_worker = Arc::clone(&q_gate);
    handle.shell_cache().shell_write_queue().enqueue(move || {
        let (lock, cv) = &*q_worker;
        let mut st = lock.lock().expect("q_gate lock");
        st.0 = true;
        cv.notify_all();
        while !st.1 {
            let (next, _) = cv.wait_timeout(st, Duration::from_secs(5)).expect("wait");
            st = next;
        }
    });
    {
        let (lock, cv) = &*q_gate;
        let mut st = lock.lock().expect("q_gate lock");
        while !st.0 {
            st = cv.wait(st).expect("wait q_gate started");
        }
    }

    let h_dur = Arc::clone(&handle);
    std::thread::spawn(move || {
        assert!(tokio::runtime::Handle::try_current().is_err());
        h_dur
            .ingest_raw_frame(
                "env-off".into(),
                "sock-off".into(),
                epoch,
                json!({
                    "type": "card_changed",
                    "subId": "s-off",
                    "card": {
                        "id": "thr-durable",
                        "title": "Durable Card Before Quiesce",
                        "status": "idle",
                        "updatedAt": "2026-12-20T01:00:00Z"
                    }
                })
                .to_string(),
                900,
            )
            .expect("ingest durable card");
        h_dur
            .ingest_raw_frame(
                "env-off".into(),
                "sock-off".into(),
                epoch,
                json!({
                    "type": "inbox",
                    "subId": "s-in",
                    "items": [{"id": "ask-durable"}]
                })
                .to_string(),
                910,
            )
            .expect("ingest durable inbox");
    })
    .join()
    .expect("join dur thread");

    // Release the barrier shortly after `quiesce_and_close` begins so queued jobs are guaranteed
    // to be pending in `shell_write_queue` when `quiesce_and_close` is entered.
    let q_rel = Arc::clone(&q_gate);
    let releaser = std::thread::spawn(move || {
        // discipline-allow: test-fixed-sleep deterministic 15ms overlap so quiesce_and_close enters while shell_write_queue still holds queued jobs
        std::thread::sleep(Duration::from_millis(15));
        let (lock, cv) = &*q_rel;
        let mut st = lock.lock().expect("q_rel lock");
        st.1 = true;
        cv.notify_all();
    });

    let q_rep = handle
        .quiesce_and_close(500, 950)
        .expect("quiesce_and_close");
    releaser.join().expect("join releaser");
    assert!(
        q_rep.safe_to_suspend,
        "quiesce_and_close must close cleanly with 0 open FDs: {q_rep:?}"
    );
    assert_eq!(q_rep.total_open_connections_after, 0);

    let _ = handle.resume_writes(1_000).expect("resume_writes");
    let conv_gen_after = handle.conversation_cache().generation();
    let shell_gen_after = handle.shell_cache().generation();
    let durable_card = handle
        .conversation_cache()
        .get_shell_cards(
            conv_gen_after,
            CacheReadClass::Required,
            vec![crate::shell_store_ffi::FfiCacheShellCardKey {
                machine_id: "env-off".into(),
                thread_id: "thr-durable".into(),
            }],
        )
        .expect("get_shell_cards durable");
    assert_eq!(
        durable_card.len(),
        1,
        "queued off-Tokio card_changed must be durably flushed to v3 shell_store on quiesce_and_close"
    );
    let durable_kv = handle
        .shell_cache()
        .kv_get(
            shell_gen_after,
            CacheReadClass::Required,
            SHELL_SNAPSHOT_NAMESPACE.into(),
            "inbox:env-off".into(),
            1_100,
        )
        .expect("kv_get durable");
    assert!(
        durable_kv.is_some(),
        "queued off-Tokio inbox KV must be durably flushed on quiesce_and_close"
    );
}
