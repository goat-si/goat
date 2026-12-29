use std::sync::Arc;

use goat2_client_core::pipeline::types::SHELL_SNAPSHOT_NAMESPACE;
use serde_json::json;

use crate::cache::{CacheReadClass, default_conversation_cache_config};
use crate::cache_shell_ffi::default_cache_shell_config;
use crate::native_client_ffi::{
    FfiNativeClientChange, FfiNativeClientConfig, NativeClientHandle, default_native_client_config,
};
use crate::rpc_ffi::FfiRpcRequestSpec;
use crate::thread_session_ffi::{
    FfiActivityBucket, FfiActivityFilter, FfiActivityItemInput, FfiActivityItemKey,
    FfiActivityItemKind, FfiActivityTab, FfiClientSurface,
};

pub(super) fn test_handle(dir: &tempfile::TempDir) -> Arc<NativeClientHandle> {
    let conv = dir.path().join("conversations.sqlite");
    let mut cfg: FfiNativeClientConfig =
        default_native_client_config(conv.to_string_lossy().into_owned());
    cfg.conversation_cache = default_conversation_cache_config();
    cfg.shell_cache = default_cache_shell_config();
    NativeClientHandle::new(cfg).expect("new handle")
}

#[test]
fn shell_frames_persist_atomically_per_env_and_feed_shell_cards_summary() {
    let dir = tempfile::tempdir().expect("tempdir");
    let handle = test_handle(&dir);
    let e1 = handle
        .attach_socket("env-1".into(), "sock-1".into(), 100)
        .expect("attach env-1")
        .attachment_epoch;
    let e2 = handle
        .attach_socket("env-2".into(), "sock-2".into(), 100)
        .expect("attach env-2")
        .attachment_epoch;

    // Seed offline env-2 cards first.
    handle
        .ingest_raw_frame(
            "env-2".into(),
            "sock-2".into(),
            e2,
            json!({
                "type": "cards",
                "subId": "s2",
                "cards": [
                    {"id": "off-1", "title": "Offline One", "status": "idle", "updatedAt": "2026-12-20T00:00:00Z"},
                    {"id": "off-2", "title": "Offline Two", "status": "needs_you", "openAsks": 2, "updatedAt": "2026-12-20T00:00:01Z"}
                ]
            })
            .to_string(),
            200,
        )
        .expect("ingest env-2 cards");

    // Ingest cards, card_changed, cards_changed, bot_roster, inbox, projects, fleet,
    // fleet_summary, host_status, usage, settings on env-1.
    let frames = [
        json!({
            "type": "cards",
            "subId": "s1",
            "cards": [
                {"id": "t1", "title": "Thread One", "status": "running", "updatedAt": "2026-12-20T00:01:00Z"},
                {"id": "t-stale", "title": "Stale", "status": "idle", "updatedAt": "2026-12-20T00:00:10Z"}
            ]
        }),
        json!({
            "type": "cards",
            "subId": "s1",
            "cards": [
                {"id": "t1", "title": "Thread One Updated", "status": "running", "updatedAt": "2026-12-20T00:02:00Z"}
            ]
        }),
        json!({
            "type": "card_changed",
            "subId": "s1",
            "card": {"id": "t2", "title": "Thread Two", "status": "needs_you", "openAsks": 1, "updatedAt": "2026-12-20T00:03:00Z"}
        }),
        json!({
            "type": "cards_changed",
            "subId": "s1",
            "cards": [
                {"id": "t3", "title": "Thread Three", "status": "idle", "updatedAt": "2026-12-20T00:04:00Z"}
            ]
        }),
        json!({
            "type": "bot_roster",
            "subId": "s-bot",
            "bots": [
                {"botId": "main", "name": "GOAT", "pinned": true, "unreadCount": 1}
            ]
        }),
        json!({"type": "inbox", "subId": "s-in", "items": [{"id": "ask-1"}]}),
        json!({"type": "projects", "subId": "s-pr", "projects": [{"id": "p1", "title": "Repo"}]}),
        json!({"type": "fleet", "subId": "s-fl", "snapshot": {"machines": [{"nodeId": "env-1"}]}}),
        json!({"type": "fleet_summary", "subId": "s-fs", "seq": 1, "machines": [], "alertCount": 0}),
        json!({"type": "host_status", "subId": "s-hs", "pressure": {"level": "normal"}}),
        json!({"type": "usage", "subId": "s-us", "snapshot": {"windows": []}}),
        json!({"type": "settings", "subId": "s-st", "settings": {"lanConnections": true}}),
    ];

    for (idx, frame) in frames.iter().enumerate() {
        handle
            .ingest_raw_frame(
                "env-1".into(),
                "sock-1".into(),
                e1,
                frame.to_string(),
                300 + idx as u64,
            )
            .expect("ingest frame");
    }

    // Drain async shell_write_queue synchronously via authoritative shell_cards_summary()!
    // env-2: 2 thread cards (1 needs_you); env-1: 3 thread cards (1 needs_you) + 1 bot card (unread=1) => total 6, unread 3.
    let summary = handle.shell_cards_summary().expect("shell_cards_summary");
    assert_eq!(summary.total, 6);
    assert_eq!(summary.unread_total, 3);
    assert_eq!(summary.by_environment.len(), 2);

    // Verify t-stale was pruned by env-1's second `cards` snapshot, while env-2 is untouched in v3 `conversation_cache`!
    let conv_gen = handle.conversation_cache().generation();
    let shell_gen = handle.shell_cache().generation();
    assert!(
        handle
            .conversation_cache()
            .get_shell_cards(
                conv_gen,
                CacheReadClass::Required,
                vec![crate::shell_store_ffi::FfiCacheShellCardKey {
                    machine_id: "env-1".into(),
                    thread_id: "t-stale".into(),
                }],
            )
            .expect("get_shell_cards")
            .is_empty(),
        "stale env-1 card must be pruned by atomic env sync"
    );
    assert_eq!(
        handle
            .conversation_cache()
            .get_shell_cards(
                conv_gen,
                CacheReadClass::Required,
                vec![crate::shell_store_ffi::FfiCacheShellCardKey {
                    machine_id: "env-2".into(),
                    thread_id: "off-1".into(),
                }],
            )
            .expect("get_shell_cards")
            .len(),
        1,
        "offline env-2 cards must NEVER be wiped by env-1 sync"
    );

    // Verify ALL snapshot KV keys exist in shell-store.sqlite!
    for key in [
        "inbox:env-1",
        "projects:env-1",
        "fleet:env-1",
        "fleet_summary:env-1",
        "host_status:env-1",
        "bot_roster:env-1",
        "usage:env-1",
        "settings:env-1",
    ] {
        assert!(
            handle
                .shell_cache()
                .kv_get(
                    shell_gen,
                    CacheReadClass::Required,
                    SHELL_SNAPSHOT_NAMESPACE.into(),
                    key.into(),
                    1_000,
                )
                .expect("kv_get")
                .is_some(),
            "expected persisted shell snapshot key {key}"
        );
    }

    // cards_reset on env-1 wipes env-1 thread cards ONLY, preserving env-1 bots AND offline env-2!
    handle
        .ingest_raw_frame(
            "env-1".into(),
            "sock-1".into(),
            e1,
            json!({"type": "cards_reset", "subId": "s1", "reason": "epoch_changed", "epoch": "ep-3"}).to_string(),
            500,
        )
        .expect("cards_reset env-1");

    let after_reset = handle.shell_cards_summary().expect("summary after reset");
    assert_eq!(
        after_reset.total, 3,
        "env-2 (2 thread cards) + env-1 (1 bot card) must survive env-1 thread cards_reset"
    );
}

/// An app that cleans up itself keeps a machine's saved threads through a reset, and loses them when the machine left.
#[test]
fn a_reset_keeps_saved_cards_when_the_app_asks_for_it() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut config = default_native_client_config(
        dir.path()
            .join("conversations.sqlite")
            .to_string_lossy()
            .into_owned(),
    );
    config.keep_saved_cards_on_reset = true;
    let handle = NativeClientHandle::new(config).expect("handle");
    let epoch = handle
        .attach_socket("env-1".into(), "sock-1".into(), 100)
        .expect("attach")
        .attachment_epoch;
    let total_after = |frame: serde_json::Value| {
        handle
            .ingest_raw_frame(
                "env-1".into(),
                "sock-1".into(),
                epoch,
                frame.to_string(),
                500,
            )
            .expect("frame");
        handle.shell_cards_summary().expect("summary").total
    };
    let machine = json!({"nodeId": "node-b", "name": "Laptop"});
    let cards = json!([
        {"id": "own", "title": "Own", "updatedAt": "2026-12-27T08:00:00Z"},
        {"id": "linked", "title": "Linked", "updatedAt": "2026-12-27T08:00:00Z", "machine": machine},
    ]);
    assert_eq!(
        total_after(json!({"type": "cards_changed", "subId": "s1", "cards": cards})),
        2
    );
    let hello = |capabilities: &[&str]| json!({"type": "phone_hello", "environmentId": "env-1", "label": "Mac", "phoneId": "p1", "hello": {"protocolVersion": 1, "minProtocolVersion": 1, "capabilities": capabilities}});
    let reset = |reason: &str| json!({"type": "cards_reset", "subId": "s1", "reason": reason, "epoch": "e2", "machine": machine});
    assert_eq!(
        total_after(hello(&["launch_pages/1", "zero_idle_bootstrap/1"])),
        2
    );
    assert_eq!(total_after(reset("epoch_changed")), 2);
    assert_eq!(
        total_after(
            json!({"type": "cards_reset", "subId": "s1", "reason": "epoch_changed", "epoch": "e2"})
        ),
        2
    );
    assert_eq!(total_after(reset("thread_missing")), 1);
    // Nothing would remove the saved threads of a host that does not page them, so its reset does.
    assert_eq!(total_after(hello(&["launch_pages/1"])), 1);
    assert_eq!(
        total_after(
            json!({"type": "cards_reset", "subId": "s1", "reason": "epoch_changed", "epoch": "e3"})
        ),
        0
    );
}

#[test]
fn r_p0_1_preserves_activity_user_metadata_and_suppresses_unchanged_inbox_wakes() {
    let dir = tempfile::tempdir().expect("tempdir");
    let handle = test_handle(&dir);
    let epoch = handle
        .attach_socket("env-1".into(), "sock-1".into(), 100)
        .expect("attach")
        .attachment_epoch;

    // Pre-seed a pinned, snoozed, read Priority Inbox item.
    handle
        .thread_session()
        .upsert_activity_item(
            FfiActivityItemInput {
                key: FfiActivityItemKey {
                    environment_id: "env-1".into(),
                    item_id: "thr-bg".into(),
                },
                kind: FfiActivityItemKind::Thread,
                tab: FfiActivityTab::Threads,
                title: "Pinned Custom Title".into(),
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
                snoozed_until_ms: Some(9_000),
                last_activity_at_ms: 95,
                last_read_at_ms: Some(95),
            },
            100,
        )
        .expect("seed activity");
    let _ = handle.drain_changes(0).expect("drain setup");

    // Stream 10 rapid offscreen tokens within 100ms; user metadata MUST be preserved and
    // unchanged summary must NOT spam InboxSummaryUpdated wakes!
    for i in 0..10u64 {
        handle
            .ingest_raw_frame(
                "env-1".into(),
                "sock-1".into(),
                epoch,
                json!({
                    "type": "text_append",
                    "threadId": "thr-bg",
                    "itemId": "i1",
                    "offset": i,
                    "text": "x"
                })
                .to_string(),
                200 + i * 10,
            )
            .expect("ingest offscreen");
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
            300,
        )
        .expect("list");
    let item = items
        .iter()
        .find(|it| it.key.item_id == "thr-bg")
        .expect("thr-bg present");
    assert!(item.is_pinned, "is_pinned must be preserved");
    assert!(item.is_archived, "is_archived must be preserved");
    assert_eq!(
        item.title, "Pinned Custom Title",
        "explicit user title must be preserved"
    );
    assert_eq!(
        item.last_read_at_ms,
        Some(95),
        "last_read_at_ms must be preserved"
    );
    assert_eq!(
        item.snooze
            .as_ref()
            .map(|s| (s.snoozed_until_ms, s.previous_is_settled)),
        Some((9_000, true)),
        "snooze & settled metadata must be preserved"
    );
    assert_ne!(item.bucket, FfiActivityBucket::NeedsYou);

    // Drain first summary, then send another offscreen token at >= 500ms with SAME summary -> 0 changes!
    let _ = handle.drain_changes(0).expect("drain first");
    handle
        .ingest_raw_frame(
            "env-1".into(),
            "sock-1".into(),
            epoch,
            json!({
                "type": "text_append",
                "threadId": "thr-bg",
                "itemId": "i1",
                "offset": 10,
                "text": "y"
            })
            .to_string(),
            1_000,
        )
        .expect("ingest later");
    let second_batch = handle.drain_changes(0).expect("drain second");
    assert!(
        second_batch.changes.is_empty(),
        "unchanged inbox summary must emit zero InboxSummaryUpdated changes: {:?}",
        second_batch.changes
    );
}

#[test]
fn p0_08_tags_stream_kind_replace_and_remote_machine_without_leaking_to_markdown() {
    let dir = tempfile::tempdir().expect("tempdir");
    let handle = test_handle(&dir);
    let epoch = handle
        .attach_socket("env-hub".into(), "sock-hub".into(), 100)
        .expect("attach hub")
        .attachment_epoch;

    // Focus a REMOTE machine's thread relayed over hub socket `env-hub`!
    handle
        .set_active_surface(
            FfiClientSurface::Thread {
                environment_id: "node-remote".into(),
                thread_id: "thr-rem".into(),
            },
            110,
        )
        .expect("focus remote thread");
    let _ = handle.drain_changes(0).expect("drain setup");

    // 1. Non-assistant `command_output` with `replace: true` + `machine.nodeId` MUST propagate
    //    `stream_kind`, `replace = true`, and `machine_node_id` WITHOUT touching `active_markdown`!
    handle
        .ingest_raw_frame(
            "env-hub".into(),
            "sock-hub".into(),
            epoch,
            json!({
                "type": "text_append",
                "machine": {"nodeId": "node-remote", "name": "Mac Studio"},
                "threadId": "thr-rem",
                "itemId": "cmd-1",
                "offset": 0,
                "streamKind": "command_output",
                "text": "$ cargo test\n",
                "replace": true
            })
            .to_string(),
            120,
        )
        .expect("ingest remote command_output");

    assert!(
        handle.active_markdown_snapshot().expect("snap").is_none(),
        "non-assistant command_output must NEVER enter active_markdown"
    );

    // 2. Non-assistant `reasoning_text` and `widget_html` also stay out of `active_markdown`.
    handle
        .ingest_raw_frame(
            "env-hub".into(),
            "sock-hub".into(),
            epoch,
            json!({
                "type": "text_append",
                "machine": {"nodeId": "node-remote"},
                "threadId": "thr-rem",
                "itemId": "reason-1",
                "offset": 0,
                "streamKind": "reasoning_text",
                "text": "thinking...",
                "replace": false
            })
            .to_string(),
            130,
        )
        .expect("ingest reasoning");
    handle.flush_coalesced(200).expect("flush reasoning");
    assert!(
        handle.active_markdown_snapshot().expect("snap").is_none(),
        "reasoning_text must NEVER enter active_markdown"
    );

    let batch = handle.drain_changes(0).expect("drain deltas");
    let cmd_delta = batch.changes.iter().find_map(|c| match c {
        FfiNativeClientChange::VisibleThreadDelta {
            environment_id,
            item_id,
            text,
            stream_kind,
            replace,
            machine_node_id,
            ..
        } if item_id == "cmd-1" => Some((
            environment_id.clone(),
            text.clone(),
            stream_kind.clone(),
            *replace,
            machine_node_id.clone(),
        )),
        _ => None,
    });
    assert_eq!(
        cmd_delta,
        Some((
            "node-remote".to_owned(),
            "$ cargo test\n".to_owned(),
            Some("command_output".to_owned()),
            true,
            Some("node-remote".to_owned()),
        )),
        "VisibleThreadDelta must preserve stream_kind, replace=true, and remote machine_node_id"
    );

    let reason_delta = batch.changes.iter().find_map(|c| match c {
        FfiNativeClientChange::VisibleThreadDelta {
            item_id,
            stream_kind,
            replace,
            machine_node_id,
            ..
        } if item_id == "reason-1" => {
            Some((stream_kind.clone(), *replace, machine_node_id.clone()))
        }
        _ => None,
    });
    assert_eq!(
        reason_delta,
        Some((
            Some("reasoning_text".to_owned()),
            false,
            Some("node-remote".to_owned()),
        ))
    );
}

#[test]
fn p1_22_rpc_rejection_preserves_structured_host_error_code_and_message() {
    let dir = tempfile::tempdir().expect("tempdir");
    let handle = test_handle(&dir);
    let epoch = handle
        .attach_socket("env-1".into(), "sock-1".into(), 100)
        .expect("attach")
        .attachment_epoch;

    let outbound = handle
        .send_rpc_request(
            FfiRpcRequestSpec {
                environment_id: "env-1".into(),
                method: "start_thread".into(),
                params_json: "{}".into(),
                timeout_ms: Some(5_000),
            },
            "sock-1".into(),
            epoch,
            Some("cid-err-1".into()),
            false,
            110,
        )
        .expect("begin rpc");
    let req_id = outbound.request_id.expect("request_id");
    let _ = handle.drain_changes(0).expect("drain setup");

    // Real host CommandResult rejection frame with structured CommandError {code, message}.
    let rejection = json!({
        "type": "command_result",
        "reqId": req_id,
        "ok": false,
        "error": {
            "code": "forbidden",
            "message": "Not allowed to operate on this host"
        }
    })
    .to_string();
    handle
        .ingest_raw_frame("env-1".into(), "sock-1".into(), epoch, rejection, 120)
        .expect("ingest rejection");

    let batch = handle.drain_changes(0).expect("drain");
    let resp = batch.changes.iter().find_map(|c| match c {
        FfiNativeClientChange::RpcResponseReceived {
            request_id,
            ok,
            error_code,
            error_message,
            ..
        } if request_id == &req_id => Some((*ok, error_code.clone(), error_message.clone())),
        _ => None,
    });
    assert_eq!(
        resp,
        Some((
            false,
            Some("forbidden".to_owned()),
            Some("Not allowed to operate on this host".to_owned()),
        )),
        "RpcResponseReceived must preserve structured host CommandError code and message"
    );
}

#[test]
fn p1_1_live_streaming_and_caught_up_never_clobber_authoritative_shell_cards() {
    let dir = tempfile::tempdir().expect("tempdir");
    let handle = test_handle(&dir);
    let epoch = handle
        .attach_socket("env-1".into(), "sock-1".into(), 100)
        .expect("attach")
        .attachment_epoch;

    // 1. Seed an authoritative read ThreadCard with real project_id, unread=false, pinnedAt, effectiveCwd.
    handle
        .ingest_raw_frame(
            "env-1".into(),
            "sock-1".into(),
            epoch,
            json!({
                "type": "card_changed",
                "subId": "s1",
                "card": {
                    "id": "thr-auth",
                    "title": "Authoritative Card",
                    "projectId": "proj-real",
                    "status": "idle",
                    "unread": false,
                    "pinnedAt": "2026-12-20T00:00:00Z",
                    "effectiveCwd": "/repo/real",
                    "updatedAt": "2026-12-20T00:00:00Z"
                }
            })
            .to_string(),
            150,
        )
        .expect("card_changed");

    // 2. Stream a live text_append + run.finished on thr-auth.
    handle
        .ingest_raw_frame(
            "env-1".into(),
            "sock-1".into(),
            epoch,
            json!({
                "type": "text_append",
                "threadId": "thr-auth",
                "itemId": "a1",
                "offset": 0,
                "text": "Live preview update"
            })
            .to_string(),
            200,
        )
        .expect("text_append");
    handle
        .ingest_raw_frame(
            "env-1".into(),
            "sock-1".into(),
            epoch,
            json!({
                "type": "thread_event",
                "threadId": "thr-auth",
                "line": {"seq": 2, "type": "run.finished", "runId": "r1", "outcome": "completed"}
            })
            .to_string(),
            250,
        )
        .expect("run.finished");

    let _ = handle.shell_cards_summary().expect("drain shell queue");
    let conv_gen = handle.conversation_cache().generation();
    let after_live = handle
        .conversation_cache()
        .get_shell_cards(
            conv_gen,
            CacheReadClass::Required,
            vec![crate::shell_store_ffi::FfiCacheShellCardKey {
                machine_id: "env-1".into(),
                thread_id: "thr-auth".into(),
            }],
        )
        .expect("get_shell_cards")
        .into_iter()
        .next()
        .expect("card present");
    assert_eq!(after_live.project_id, "proj-real");
    assert_eq!(after_live.status, "idle");
    let after_live_json = String::from_utf8(after_live.payload).expect("utf8 payload");
    assert!(after_live_json.contains("pinnedAt"));
    assert!(after_live_json.contains("/repo/real"));

    // 3. thread_caught_up with full card MUST NOT overwrite it with a synthetic stub in Step 6b!
    handle
        .ingest_raw_frame(
            "env-1".into(),
            "sock-1".into(),
            epoch,
            json!({
                "type": "thread_caught_up",
                "threadId": "thr-auth",
                "cursor": {"epoch": "e1", "seq": 5},
                "fold": {"activeRunId": null, "openRequests": []},
                "card": {
                    "id": "thr-auth",
                    "title": "CaughtUp Card",
                    "projectId": "proj-caught",
                    "status": "idle",
                    "unread": false,
                    "effectiveCwd": "/repo/caught",
                    "updatedAt": "2026-12-20T00:05:00Z"
                }
            })
            .to_string(),
            300,
        )
        .expect("thread_caught_up");
    let _ = handle.shell_cards_summary().expect("drain shell queue");
    let after_caught = handle
        .conversation_cache()
        .get_shell_cards(
            conv_gen,
            CacheReadClass::Required,
            vec![crate::shell_store_ffi::FfiCacheShellCardKey {
                machine_id: "env-1".into(),
                thread_id: "thr-auth".into(),
            }],
        )
        .expect("get_shell_cards")
        .into_iter()
        .next()
        .expect("card present");
    assert_eq!(after_caught.project_id, "proj-caught");
    let after_caught_json = String::from_utf8(after_caught.payload).expect("utf8 payload");
    assert!(after_caught_json.contains("/repo/caught"));
}

#[test]
fn p1_3_tokio_offload_serializes_dirty_flushes_and_cards_reset_without_resurrection() {
    let dir = tempfile::tempdir().expect("tempdir");
    let handle = test_handle(&dir);
    let epoch = handle
        .attach_socket("env-1".into(), "sock-1".into(), 100)
        .expect("attach")
        .attachment_epoch;

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("tokio runtime");

    for iter in 0..20u64 {
        let base_ts = 200 + iter * 100;
        let h = Arc::clone(&handle);
        let del_id = format!("thr-del-{iter}");
        let after_id = format!("thr-after-{iter}");
        rt.block_on(async move {
            // Enqueue text_append (dirty shell card) followed immediately by cards_reset on Tokio!
            h.ingest_raw_frame(
                "env-1".into(),
                "sock-1".into(),
                epoch,
                json!({
                    "type": "text_append",
                    "threadId": del_id,
                    "itemId": "a1",
                    "offset": 0,
                    "text": "soon deleted",
                    "isFinal": true
                })
                .to_string(),
                base_ts,
            )
            .expect("ingest text_append on tokio");
            h.ingest_raw_frame(
                "env-1".into(),
                "sock-1".into(),
                epoch,
                json!({
                    "type": "cards_reset",
                    "subId": "s1",
                    "reason": "epoch_changed",
                    "epoch": format!("ep-{iter}")
                })
                .to_string(),
                base_ts + 10,
            )
            .expect("ingest cards_reset on tokio");
            // A newer card arriving AFTER cards_reset must survive the queued reset!
            h.ingest_raw_frame(
                "env-1".into(),
                "sock-1".into(),
                epoch,
                json!({
                    "type": "text_append",
                    "threadId": after_id,
                    "itemId": "a2",
                    "offset": 0,
                    "text": "arrived after reset",
                    "isFinal": true
                })
                .to_string(),
                base_ts + 20,
            )
            .expect("ingest post-reset text_append on tokio");
        });

        // shell_cards_summary() drains FIFO queue synchronously -> ONLY `thr-after-{iter}` exists!
        let summary = handle.shell_cards_summary().expect("shell_cards_summary");
        assert_eq!(
            summary.total, 1,
            "FIFO shell write queue must drop thr-del-{iter} and keep thr-after-{iter}"
        );
        let conv_gen = handle.conversation_cache().generation();
        assert!(
            handle
                .conversation_cache()
                .get_shell_cards(
                    conv_gen,
                    CacheReadClass::Required,
                    vec![crate::shell_store_ffi::FfiCacheShellCardKey {
                        machine_id: "env-1".into(),
                        thread_id: format!("thr-del-{iter}"),
                    }],
                )
                .expect("get_shell_cards del")
                .is_empty(),
            "deleted card must never resurrect"
        );
        assert_eq!(
            handle
                .conversation_cache()
                .get_shell_cards(
                    conv_gen,
                    CacheReadClass::Required,
                    vec![crate::shell_store_ffi::FfiCacheShellCardKey {
                        machine_id: "env-1".into(),
                        thread_id: format!("thr-after-{iter}"),
                    }],
                )
                .expect("get_shell_cards after")
                .len(),
            1,
            "post-reset card must survive queued cards_reset"
        );
    }
}

#[test]
fn p1_7_same_item_id_with_mismatched_stream_kind_never_coalesces_into_markdown() {
    let dir = tempfile::tempdir().expect("tempdir");
    let handle = test_handle(&dir);
    let epoch = handle
        .attach_socket("env-1".into(), "sock-1".into(), 100)
        .expect("attach")
        .attachment_epoch;

    handle
        .set_active_surface(
            FfiClientSurface::Thread {
                environment_id: "env-1".into(),
                thread_id: "thr-1".into(),
            },
            110,
        )
        .expect("focus");
    let _ = handle.drain_changes(0).expect("drain setup");

    // Assistant text chunk buffered inside 48ms OPT-7 coalescing window.
    handle
        .ingest_raw_frame(
            "env-1".into(),
            "sock-1".into(),
            epoch,
            json!({
                "type": "text_append",
                "threadId": "thr-1",
                "itemId": "shared-id",
                "offset": 0,
                "streamKind": "assistant_text",
                "text": "Assistant prose"
            })
            .to_string(),
            200,
        )
        .expect("assistant chunk");

    // Non-assistant command_output with the SAME item_id 5ms later MUST split instead of
    // coalescing into the assistant buffer or leaking into active_markdown!
    handle
        .ingest_raw_frame(
            "env-1".into(),
            "sock-1".into(),
            epoch,
            json!({
                "type": "text_append",
                "threadId": "thr-1",
                "itemId": "shared-id",
                "offset": 0,
                "streamKind": "command_output",
                "text": "$ rm -rf /nope\n"
            })
            .to_string(),
            205,
        )
        .expect("cmd chunk");
    handle.flush_coalesced(300).expect("flush");

    let snap = handle
        .active_markdown_snapshot()
        .expect("snap")
        .expect("assistant markdown present");
    let joined = format!("{:?} {:?}", snap.committed_blocks, snap.tail_blocks);
    assert!(joined.contains("Assistant prose"));
    assert!(
        !joined.contains("rm -rf"),
        "command_output with colliding item_id must NEVER leak into active_markdown: {joined}"
    );
}

#[test]
fn p1_6_fencing_fails_closed_on_empty_ids_detached_direct_rpc_and_poisoned_rpc() {
    let dir = tempfile::tempdir().expect("tempdir");
    let handle = test_handle(&dir);
    let epoch = handle
        .attach_socket("env-1".into(), "sock-1".into(), 100)
        .expect("attach")
        .attachment_epoch;
    let _ = handle.drain_changes(0).expect("drain setup");

    // 1. Empty environment_id or socket_id MUST fail closed (suppressed, zero card/SQLite mutation).
    for (env_id, sock_id) in [
        ("", "sock-1"),
        ("env-1", ""),
        ("   ", "sock-1"),
        ("env-1", "  "),
    ] {
        let outcome = handle
            .ingest_raw_frame(
                env_id.into(),
                sock_id.into(),
                epoch,
                json!({
                    "type": "card_changed",
                    "card": {"id": "empty-bypass", "title": "Bypass", "status": "idle", "updatedAtMs": 1_000}
                })
                .to_string(),
                150,
            )
            .expect("empty id suppressed");
        assert!(
            outcome.suppressed_offscreen,
            "empty env/socket ({env_id:?}, {sock_id:?}) must fail closed as suppressed"
        );
    }
    assert_eq!(handle.shell_cards_summary().expect("summary").total, 0);

    // 2. Direct `handle.rpc().on_socket_closed(...)` (bypassing `handle.on_socket_closed`) MUST
    //    immediately invalidate fencing for Skip, CursorOnly, and invalid frames.
    handle
        .rpc()
        .on_socket_closed("env-1".into(), "sock-1".into(), epoch, None)
        .expect("direct rpc close");
    for frame in [
        json!({
            "type": "card_changed",
            "card": {"id": "stale-skip", "title": "Stale Skip", "status": "idle", "updatedAtMs": 2_000}
        })
        .to_string(),
        json!({
            "type": "card_changed",
            "subId": "s1",
            "cursor": "c1",
            "card": {"id": "stale-cursor", "title": "Stale Cursor", "status": "idle", "updatedAtMs": 2_001}
        })
        .to_string(),
        "not-json".to_owned(),
    ] {
        let outcome = handle
            .ingest_raw_frame("env-1".into(), "sock-1".into(), epoch, frame, 200)
            .expect("detached frame suppressed");
        assert!(
            outcome.suppressed_offscreen,
            "frame after direct rpc().on_socket_closed must fail closed"
        );
    }
    assert_eq!(handle.shell_cards_summary().expect("summary").total, 0);

    // 3. Reattach via handle, then poison `handle.rpc()` so `snapshot()` returns Err(Poisoned).
    //    Fencing MUST fail closed (NOT return true on Err)!
    let epoch2 = handle
        .attach_socket("env-1".into(), "sock-2".into(), 250)
        .expect("reattach")
        .attachment_epoch;
    handle.rpc().poison_for_test();
    assert!(
        handle.rpc().snapshot().is_err(),
        "rpc snapshot must be Err after poison"
    );
    let poisoned_outcome = handle
        .ingest_raw_frame(
            "env-1".into(),
            "sock-2".into(),
            epoch2,
            json!({
                "type": "card_changed",
                "card": {"id": "poison-bypass", "title": "Poison Bypass", "status": "idle", "updatedAtMs": 3_000}
            })
            .to_string(),
            300,
        )
        .expect("poisoned fencing suppressed");
    assert!(
        poisoned_outcome.suppressed_offscreen,
        "poisoned RPC handle must fail closed as suppressed"
    );
    assert_eq!(
        handle.shell_cards_summary().expect("summary").total,
        0,
        "zero cards may persist when RPC fencing fails closed"
    );
}

#[test]
fn p1_6_rpc_ingress_error_propagates_without_mutating_state_or_sqlite() {
    let dir = tempfile::tempdir().expect("tempdir");
    let handle = test_handle(&dir);
    let epoch = handle
        .attach_socket("env-1".into(), "sock-1".into(), 100)
        .expect("attach")
        .attachment_epoch;
    let _ = handle.drain_changes(0).expect("drain setup");

    // Malformed `reqId` (integer instead of string) routes to `RpcPeekRoute::FullFrame` and fails
    // `rpc.handle_ingress_frame` with `MalformedFrame`, while ALSO embedding a valid `card_changed`
    // payload that would mutate CardIndexes + SQLite if the error were swallowed into `Ok(None)`.
    let malformed_full = json!({
        "type": "card_changed",
        "reqId": 12345,
        "card": {"id": "smuggled-card", "title": "Smuggled", "status": "needs_you", "openAsks": 1, "updatedAtMs": 5_000}
    })
    .to_string();
    let err = handle
        .ingest_raw_frame("env-1".into(), "sock-1".into(), epoch, malformed_full, 200)
        .expect_err(
            "malformed RPC ingress frame must propagate error, never swallow into Ok(None)",
        );
    assert!(
        err.to_string().contains("rpc") || err.to_string().contains("malformed"),
        "unexpected error: {err}"
    );

    // Malformed `cursor` (integer instead of string/object) on `CursorOnly` route MUST ALSO propagate!
    let malformed_cursor = json!({
        "type": "card_changed",
        "subId": "s1",
        "cursor": 99999,
        "card": {"id": "smuggled-cursor-card", "title": "Smuggled Cursor", "status": "idle", "updatedAtMs": 5_001}
    })
    .to_string();
    assert!(
        handle
            .ingest_raw_frame(
                "env-1".into(),
                "sock-1".into(),
                epoch,
                malformed_cursor,
                210
            )
            .is_err(),
        "malformed CursorOnly frame must propagate error"
    );

    // Zero runtime changes, zero CardIndexes entries, zero SQLite rows!
    let summary = handle.shell_cards_summary().expect("summary");
    assert_eq!(
        summary.total, 0,
        "smuggled cards must not enter CardIndexes"
    );
    let conv_gen = handle.conversation_cache().generation();
    let rows = handle
        .conversation_cache()
        .get_shell_cards(
            conv_gen,
            CacheReadClass::Required,
            vec![
                crate::shell_store_ffi::FfiCacheShellCardKey {
                    machine_id: "env-1".into(),
                    thread_id: "smuggled-card".into(),
                },
                crate::shell_store_ffi::FfiCacheShellCardKey {
                    machine_id: "env-1".into(),
                    thread_id: "smuggled-cursor-card".into(),
                },
            ],
        )
        .expect("get_shell_cards");
    assert!(rows.is_empty(), "smuggled cards must not enter SQLite");
    assert!(
        handle.drain_changes(0).expect("drain").changes.is_empty(),
        "errored RPC ingress must emit zero runtime changes"
    );
}

#[test]
fn p1_6_oversized_skip_and_cursor_only_frames_rejected_pre_peek_without_mutation() {
    use goat2_client_core::rpc::MAX_RPC_FRAME_BYTES;

    let dir = tempfile::tempdir().expect("tempdir");
    let handle = test_handle(&dir);
    let epoch = handle
        .attach_socket("env-1".into(), "sock-1".into(), 100)
        .expect("attach")
        .attachment_epoch;
    let _ = handle.drain_changes(0).expect("drain setup");
    handle.reset_ffi_metrics();

    let pad = "x".repeat(MAX_RPC_FRAME_BYTES + 128);
    let oversized_skip = format!(
        r#"{{"type":"card_changed","card":{{"id":"big-skip","title":"Big","status":"idle","updatedAtMs":1000}},"pad":"{pad}"}}"#
    );
    let oversized_cursor = format!(
        r#"{{"type":"card_changed","subId":"s1","cursor":"c1","card":{{"id":"big-cursor","title":"BigC","status":"idle","updatedAtMs":1001}},"pad":"{pad}"}}"#
    );

    for (label, frame) in [("Skip", oversized_skip), ("CursorOnly", oversized_cursor)] {
        let err = handle
            .ingest_raw_frame("env-1".into(), "sock-1".into(), epoch, frame, 200)
            .expect_err(&format!(
                "oversized {label} frame must be rejected pre-peek"
            ));
        assert!(
            matches!(
                err,
                crate::native_client_ffi::FfiNativeClientError::InvalidInput { ref field, .. }
                    if field == "raw_json"
            ),
            "expected InvalidInput(raw_json) for oversized {label}, got {err:?}"
        );
    }

    assert_eq!(
        handle.ffi_metrics().rust_internal_events_total,
        0,
        "oversized frames must be rejected BEFORE peek / internal event processing"
    );
    assert_eq!(handle.shell_cards_summary().expect("summary").total, 0);
    assert!(handle.drain_changes(0).expect("drain").changes.is_empty());
}
