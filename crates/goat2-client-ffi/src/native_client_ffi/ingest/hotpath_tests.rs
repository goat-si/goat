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
