//! Red-first & regression integration tests for GOAT 2 Native streaming finish lifecycle
//! and cross-thread / cross-environment `active_markdown` isolation (`825CC3DE`).

use std::sync::Arc;

use goat2_client_ffi::CacheReadClass;
use goat2_client_ffi::cache_shell_ffi::{FfiShellCardPageQuery, default_cache_shell_config};
use goat2_client_ffi::default_conversation_cache_config;
use goat2_client_ffi::native_client_ffi::{
    FfiNativeClientChange, FfiNativeClientConfig, NativeClientHandle, default_native_client_config,
};
use goat2_client_ffi::rpc_ffi::FfiStreamTopic;
use goat2_client_ffi::thread_session_ffi::FfiClientSurface;
use goat2_client_ffi::workspace_ffi::{
    FfiOwnershipFilter, FfiThreadListFilter, FfiThreadSortMode, FfiThreadStatus,
};
use serde_json::json;

fn make_test_handle(dir: &tempfile::TempDir) -> Arc<NativeClientHandle> {
    let conv_path = dir.path().join("conversations.sqlite");
    let mut cfg: FfiNativeClientConfig =
        default_native_client_config(conv_path.to_string_lossy().into_owned());
    cfg.conversation_cache = default_conversation_cache_config();
    cfg.shell_cache = default_cache_shell_config();
    NativeClientHandle::new(cfg).expect("construct NativeClientHandle")
}

fn attach(handle: &NativeClientHandle, env_id: &str, socket_id: &str, now_ms: u64) -> u64 {
    handle
        .attach_socket(env_id.to_owned(), socket_id.to_owned(), now_ms)
        .expect("attach socket")
        .attachment_epoch
}

fn thread_event_frame(thread_id: &str, line: serde_json::Value) -> String {
    json!({
        "type": "thread_event",
        "subId": "sub-thr-1",
        "threadId": thread_id,
        "line": line
    })
    .to_string()
}

fn run_started_line(seq: u64, run_id: &str) -> serde_json::Value {
    json!({
        "v": 1,
        "seq": seq,
        "at": "2026-12-20T00:00:00Z",
        "type": "run.started",
        "runId": run_id,
        "inputIds": []
    })
}

fn item_completed_line(
    seq: u64,
    run_id: &str,
    item_id: &str,
    item_type: &str,
    text: &str,
) -> serde_json::Value {
    json!({
        "v": 1,
        "seq": seq,
        "at": "2026-12-20T00:00:01Z",
        "type": "item.completed",
        "runId": run_id,
        "item": {
            "id": item_id,
            "type": item_type,
            "text": text,
            "status": "completed"
        }
    })
}

fn run_finished_line(seq: u64, run_id: &str, outcome: &str) -> serde_json::Value {
    json!({
        "v": 1,
        "seq": seq,
        "at": "2026-12-20T00:00:02Z",
        "type": "run.finished",
        "runId": run_id,
        "outcome": outcome
    })
}

fn text_append_wire(thread_id: &str, item_id: &str, offset: u64, text: &str) -> String {
    // Real goat2-contracts HostFrame::TextAppend has NO `isFinal` field!
    json!({
        "type": "text_append",
        "subId": "sub-thr-1",
        "threadId": thread_id,
        "itemId": item_id,
        "offset": offset,
        "text": text
    })
    .to_string()
}

#[test]
fn run_started_text_append_item_completed_and_run_finished_clear_active_markdown() {
    let dir = tempfile::tempdir().expect("tempdir");
    let handle = make_test_handle(&dir);
    let env_id = "env-mac";
    let sock = "sock-1";
    let epoch = attach(&handle, env_id, sock, 1_000);

    handle
        .set_active_surface(
            FfiClientSurface::Thread {
                environment_id: env_id.into(),
                thread_id: "thr-1".into(),
            },
            1_010,
        )
        .expect("focus thr-1");
    let _ = handle.drain_changes(0).expect("drain setup");

    // 1. run.started arrives.
    handle
        .ingest_raw_frame(
            env_id.into(),
            sock.into(),
            epoch,
            thread_event_frame("thr-1", run_started_line(1, "run-1")),
            1_020,
        )
        .expect("ingest run.started");

    // 2. First text_append (NO isFinal wire field) + flush after 48ms coalescing window.
    handle
        .ingest_raw_frame(
            env_id.into(),
            sock.into(),
            epoch,
            text_append_wire("thr-1", "item-a1", 0, "Hello "),
            1_030,
        )
        .expect("ingest chunk 1");
    handle.flush_coalesced(1_100).expect("flush chunk 1");

    // Active markdown MUST be live and unfinished while streaming.
    let live_snap = handle
        .active_markdown_snapshot()
        .expect("snapshot while streaming")
        .expect("active markdown must exist while streaming");
    assert!(!live_snap.finished, "must still be streaming before finish");

    // 3. Second text_append arrives inside 48ms OPT-7 coalescing window (NOT flushed manually yet).
    handle
        .ingest_raw_frame(
            env_id.into(),
            sock.into(),
            epoch,
            text_append_wire("thr-1", "item-a1", 6, "world!"),
            1_110,
        )
        .expect("ingest chunk 2");

    // 4. item.completed (assistant_message) arrives at t=1_120 (within 48ms of chunk 2!).
    handle
        .ingest_raw_frame(
            env_id.into(),
            sock.into(),
            epoch,
            thread_event_frame(
                "thr-1",
                item_completed_line(2, "run-1", "item-a1", "assistant_message", "Hello world!"),
            ),
            1_120,
        )
        .expect("ingest item.completed");

    // active_markdown MUST be cleared immediately on assistant item.completed!
    assert!(
        handle
            .active_markdown_snapshot()
            .expect("snapshot after item.completed")
            .is_none(),
        "active_markdown must be cleared on assistant item.completed"
    );

    // Drained VisibleThreadDelta MUST carry the complete flushed text AND is_final: true!
    let batch = handle.drain_changes(0).expect("drain after item.completed");
    let deltas: Vec<_> = batch
        .changes
        .iter()
        .filter_map(|c| match c {
            FfiNativeClientChange::VisibleThreadDelta {
                thread_id,
                text,
                is_final,
                ..
            } => Some((thread_id.clone(), text.clone(), *is_final)),
            _ => None,
        })
        .collect();
    assert_eq!(
        deltas,
        vec![("thr-1".to_owned(), "Hello world!".to_owned(), true)],
        "item.completed must flush buffered coalesced text and mark final"
    );

    // 5. run.finished arrives -> thread status transitions to Ready and shell card flushes!
    handle
        .ingest_raw_frame(
            env_id.into(),
            sock.into(),
            epoch,
            thread_event_frame("thr-1", run_finished_line(3, "run-1", "completed")),
            1_130,
        )
        .expect("ingest run.finished");

    assert!(
        handle
            .active_markdown_snapshot()
            .expect("snapshot after run.finished")
            .is_none(),
        "active_markdown must remain cleared after run.finished"
    );

    let list = handle
        .workspace()
        .query_threads(FfiThreadListFilter {
            environment_id: Some(env_id.into()),
            project_id: None,
            folder_key: None,
            search_query: None,
            ownership: FfiOwnershipFilter::All,
            owner_account_id: None,
            machine_id: None,
            statuses: Vec::new(),
            include_archived: false,
            include_snoozed: true,
            pinned_only: false,
            sort_mode: FfiThreadSortMode::UpdatedDesc,
            limit: Some(10),
            now_ms: Some(1_200),
        })
        .expect("query threads");
    assert_eq!(list.threads.len(), 1);
    assert_eq!(
        list.threads[0].status,
        FfiThreadStatus::Ready,
        "workspace thread status must transition from Working to Ready on run.finished"
    );

    let summary = handle
        .thread_session()
        .activity_summary(false, 1_200)
        .expect("activity summary");
    assert_eq!(summary.running_count, 0, "running_count must drop to 0");

    let _ = handle.shell_cards_summary().expect("drain shell queue");
    let shell_gen = handle.shell_cache().generation();
    let cards = handle
        .shell_cache()
        .cards_query_page(
            shell_gen,
            CacheReadClass::Required,
            FfiShellCardPageQuery {
                environment_id: Some(env_id.into()),
                kind: None,
                status: None,
                owned_only: false,
                cursor: None,
                limit: Some(10),
            },
        )
        .expect("query shell cards");
    assert_eq!(cards.items.len(), 1);
    assert_eq!(
        cards.items[0].status, "ready",
        "shell card status must flush to ready on run.finished"
    );
}

#[test]
fn run_finished_without_item_completed_flushes_and_clears_active_markdown() {
    let dir = tempfile::tempdir().expect("tempdir");
    let handle = make_test_handle(&dir);
    let env_id = "env-mac";
    let sock = "sock-1";
    let epoch = attach(&handle, env_id, sock, 2_000);

    handle
        .set_active_surface(
            FfiClientSurface::Thread {
                environment_id: env_id.into(),
                thread_id: "thr-int".into(),
            },
            2_010,
        )
        .expect("focus");
    let _ = handle.drain_changes(0).expect("drain setup");

    handle
        .ingest_raw_frame(
            env_id.into(),
            sock.into(),
            epoch,
            thread_event_frame("thr-int", run_started_line(1, "run-int")),
            2_020,
        )
        .expect("run.started");
    handle
        .ingest_raw_frame(
            env_id.into(),
            sock.into(),
            epoch,
            text_append_wire("thr-int", "a-int", 0, "Partial answer before stop"),
            2_030,
        )
        .expect("text_append");
    handle.flush_coalesced(2_100).expect("flush");
    let _ = handle.drain_changes(0).expect("drain partial");

    assert!(
        handle
            .active_markdown_snapshot()
            .expect("snap")
            .is_some_and(|s| !s.finished),
        "active markdown must be live prior to run.finished"
    );

    // Interrupted run ends with run.finished ONLY (no item.completed).
    handle
        .ingest_raw_frame(
            env_id.into(),
            sock.into(),
            epoch,
            thread_event_frame("thr-int", run_finished_line(2, "run-int", "interrupted")),
            2_110,
        )
        .expect("run.finished");

    assert!(
        handle
            .active_markdown_snapshot()
            .expect("snap after run.finished")
            .is_none(),
        "run.finished without item.completed MUST clear active_markdown"
    );

    let batch = handle.drain_changes(0).expect("drain final");
    assert!(
        batch.changes.iter().any(|c| matches!(
            c,
            FfiNativeClientChange::VisibleThreadDelta {
                thread_id,
                is_final: true,
                ..
            } if thread_id == "thr-int"
        )),
        "run.finished must emit final VisibleThreadDelta when active stream was open"
    );
}

#[test]
fn non_assistant_item_completed_and_older_run_finished_do_not_clear_active_stream() {
    let dir = tempfile::tempdir().expect("tempdir");
    let handle = make_test_handle(&dir);
    let env_id = "env-mac";
    let sock = "sock-1";
    let epoch = attach(&handle, env_id, sock, 3_000);

    handle
        .set_active_surface(
            FfiClientSurface::Thread {
                environment_id: env_id.into(),
                thread_id: "thr-guard".into(),
            },
            3_010,
        )
        .expect("focus");
    let _ = handle.drain_changes(0).expect("drain");

    // Start run-1, then run-2 supersedes it.
    handle
        .ingest_raw_frame(
            env_id.into(),
            sock.into(),
            epoch,
            thread_event_frame("thr-guard", run_started_line(1, "run-1")),
            3_020,
        )
        .expect("run-1 start");
    handle
        .ingest_raw_frame(
            env_id.into(),
            sock.into(),
            epoch,
            thread_event_frame("thr-guard", run_started_line(2, "run-2")),
            3_030,
        )
        .expect("run-2 start");
    handle
        .ingest_raw_frame(
            env_id.into(),
            sock.into(),
            epoch,
            text_append_wire("thr-guard", "item-a2", 0, "Streaming run 2"),
            3_040,
        )
        .expect("chunk");
    handle.flush_coalesced(3_100).expect("flush");

    // Non-assistant item.completed (different item_id) must NOT kill assistant stream.
    handle
        .ingest_raw_frame(
            env_id.into(),
            sock.into(),
            epoch,
            thread_event_frame(
                "thr-guard",
                item_completed_line(3, "run-2", "cmd-1", "command_execution", "ok"),
            ),
            3_110,
        )
        .expect("cmd completed");
    assert!(
        handle
            .active_markdown_snapshot()
            .expect("snap")
            .is_some_and(|s| !s.finished),
        "unrelated command_execution item.completed must not clear assistant markdown"
    );

    // Late run.finished from older run-1 must NOT kill run-2!
    handle
        .ingest_raw_frame(
            env_id.into(),
            sock.into(),
            epoch,
            thread_event_frame("thr-guard", run_finished_line(4, "run-1", "completed")),
            3_120,
        )
        .expect("late run-1 finished");
    assert!(
        handle
            .active_markdown_snapshot()
            .expect("snap")
            .is_some_and(|s| !s.finished),
        "late run.finished from older run-1 must not clear run-2 active markdown"
    );

    // Current run-2 finishes -> MUST clear.
    handle
        .ingest_raw_frame(
            env_id.into(),
            sock.into(),
            epoch,
            thread_event_frame("thr-guard", run_finished_line(5, "run-2", "completed")),
            3_130,
        )
        .expect("run-2 finished");
    assert!(
        handle
            .active_markdown_snapshot()
            .expect("snap after run-2 finished")
            .is_none()
    );
}

#[test]
fn multi_environment_and_multi_thread_active_markdown_never_bleeds() {
    let dir = tempfile::tempdir().expect("tempdir");
    let handle = make_test_handle(&dir);
    let epoch_a = attach(&handle, "env-a", "sock-a", 4_000);
    let epoch_b = attach(&handle, "env-b", "sock-b", 4_001);

    // Focus (env-a, thr-shared) and stream text.
    handle
        .set_active_surface(
            FfiClientSurface::Thread {
                environment_id: "env-a".into(),
                thread_id: "thr-shared".into(),
            },
            4_010,
        )
        .expect("focus env-a/thr-shared");
    handle
        .ingest_raw_frame(
            "env-a".into(),
            "sock-a".into(),
            epoch_a,
            text_append_wire("thr-shared", "item-a", 0, "Env-A secret stream"),
            4_020,
        )
        .expect("ingest env-a");
    handle.flush_coalesced(4_100).expect("flush env-a");
    assert!(
        handle
            .active_markdown_snapshot()
            .expect("snap env-a")
            .is_some_and(|s| !s.committed_blocks.is_empty() || !s.tail_blocks.is_empty()),
        "env-a/thr-shared must have active markdown"
    );

    // Switch to (env-b, thr-shared) — SAME thread_id, DIFFERENT environment_id!
    handle
        .set_active_surface(
            FfiClientSurface::Thread {
                environment_id: "env-b".into(),
                thread_id: "thr-shared".into(),
            },
            4_110,
        )
        .expect("focus env-b/thr-shared");
    assert!(
        handle
            .active_markdown_snapshot()
            .expect("snap env-b before stream")
            .is_none(),
        "switching to (env-b, thr-shared) must NEVER bleed (env-a, thr-shared) markdown"
    );

    // Stream on (env-b, thr-shared).
    handle
        .ingest_raw_frame(
            "env-b".into(),
            "sock-b".into(),
            epoch_b,
            text_append_wire("thr-shared", "item-b", 0, "Env-B reply"),
            4_120,
        )
        .expect("ingest env-b");
    handle.flush_coalesced(4_200).expect("flush env-b");

    // Offscreen activity and run.finished on (env-a, thr-shared) must NOT touch (env-b, thr-shared)!
    handle
        .ingest_raw_frame(
            "env-a".into(),
            "sock-a".into(),
            epoch_a,
            text_append_wire("thr-shared", "item-a", 19, " offscreen"),
            4_210,
        )
        .expect("offscreen env-a delta");
    handle
        .ingest_raw_frame(
            "env-a".into(),
            "sock-a".into(),
            epoch_a,
            thread_event_frame("thr-shared", run_finished_line(9, "run-a", "completed")),
            4_220,
        )
        .expect("offscreen env-a finished");

    let snap_b = handle
        .active_markdown_snapshot()
        .expect("snap env-b")
        .expect("env-b active markdown must survive env-a finish");
    assert!(!snap_b.finished);
    assert!(
        handle
            .active_markdown_snapshot_for_thread("env-a".into(), "thr-shared".into())
            .expect("keyed env-a")
            .is_none(),
        "keyed lookup for env-a/thr-shared must be None"
    );
    assert!(
        handle
            .active_markdown_snapshot_for_thread("env-b".into(), "thr-shared".into())
            .expect("keyed env-b")
            .is_some(),
        "keyed lookup for env-b/thr-shared must return its own slot"
    );

    // Switching to another thread on env-b must isolate cleanly too.
    handle
        .set_active_surface(
            FfiClientSurface::Thread {
                environment_id: "env-b".into(),
                thread_id: "thr-other".into(),
            },
            4_230,
        )
        .expect("focus env-b/thr-other");
    assert!(
        handle
            .active_markdown_snapshot()
            .expect("snap thr-other")
            .is_none(),
        "switching to thr-other must never show thr-shared markdown"
    );
}

#[test]
fn thread_reset_thread_status_socket_close_and_replace_clean_streaming_state() {
    let dir = tempfile::tempdir().expect("tempdir");
    let handle = make_test_handle(&dir);
    let env_id = "env-edge";
    let sock = "sock-edge";
    let epoch = attach(&handle, env_id, sock, 6_000);

    handle
        .set_active_surface(
            FfiClientSurface::Thread {
                environment_id: env_id.into(),
                thread_id: "thr-edge".into(),
            },
            6_010,
        )
        .expect("focus");

    // 1. Non-assistant streamKind (`command_output`) must not pollute active_markdown, while
    //    assistant `replace: true` replaces active_markdown text cleanly.
    let cmd_chunk = json!({
        "type": "text_append",
        "subId": "s1",
        "threadId": "thr-edge",
        "itemId": "cmd-1",
        "offset": 0,
        "streamKind": "command_output",
        "text": "$ cargo test\n"
    })
    .to_string();
    handle
        .ingest_raw_frame(env_id.into(), sock.into(), epoch, cmd_chunk, 6_020)
        .expect("cmd chunk");
    handle.flush_coalesced(6_100).expect("flush cmd");
    assert!(
        handle
            .active_markdown_snapshot()
            .expect("snap after cmd")
            .is_none(),
        "command_output stream must not populate active assistant markdown"
    );

    // Stream assistant text, then supersede with replace: true.
    handle
        .ingest_raw_frame(
            env_id.into(),
            sock.into(),
            epoch,
            text_append_wire("thr-edge", "a1", 0, "Old prefix"),
            6_110,
        )
        .expect("assistant chunk");
    handle.flush_coalesced(6_200).expect("flush assistant");
    let replace_frame = json!({
        "type": "text_append",
        "subId": "s1",
        "threadId": "thr-edge",
        "itemId": "a1",
        "offset": 0,
        "text": "Fresh replaced body",
        "replace": true
    })
    .to_string();
    handle
        .ingest_raw_frame(env_id.into(), sock.into(), epoch, replace_frame, 6_210)
        .expect("replace chunk");
    let rep_snap = handle
        .active_markdown_snapshot()
        .expect("snap after replace")
        .expect("must exist after replace");
    assert!(!rep_snap.finished);

    // 2. thread_reset clears active_markdown.
    let reset = json!({
        "type": "thread_reset",
        "subId": "s1",
        "threadId": "thr-edge",
        "reason": "epoch_changed",
        "epoch": "ep-2"
    })
    .to_string();
    handle
        .ingest_raw_frame(env_id.into(), sock.into(), epoch, reset, 6_220)
        .expect("thread_reset");
    assert!(
        handle
            .active_markdown_snapshot()
            .expect("snap after reset")
            .is_none(),
        "thread_reset must clear active_markdown"
    );

    // 3. thread_status with isRunning: false clears active_markdown.
    handle
        .ingest_raw_frame(
            env_id.into(),
            sock.into(),
            epoch,
            text_append_wire("thr-edge", "a2", 0, "Before status stop"),
            6_230,
        )
        .expect("chunk a2");
    handle.flush_coalesced(6_300).expect("flush a2");
    assert!(
        handle
            .active_markdown_snapshot()
            .expect("snap a2")
            .is_some()
    );
    let status_done = json!({
        "type": "thread_status",
        "threadId": "thr-edge",
        "isRunning": false,
        "needsYou": false
    })
    .to_string();
    handle
        .ingest_raw_frame(env_id.into(), sock.into(), epoch, status_done, 6_310)
        .expect("thread_status stop");
    assert!(
        handle
            .active_markdown_snapshot()
            .expect("snap after status stop")
            .is_none(),
        "thread_status(isRunning=false) must clear active_markdown"
    );

    // 4. Active socket close clears active_markdown for that environment.
    handle
        .ingest_raw_frame(
            env_id.into(),
            sock.into(),
            epoch,
            text_append_wire("thr-edge", "a3", 0, "Before disconnect"),
            6_320,
        )
        .expect("chunk a3");
    handle.flush_coalesced(6_400).expect("flush a3");
    assert!(
        handle
            .active_markdown_snapshot()
            .expect("snap a3")
            .is_some()
    );
    handle
        .on_socket_closed(
            env_id.into(),
            sock.into(),
            epoch,
            Some(1006),
            "network lost".into(),
            6_410,
        )
        .expect("socket close");
    assert!(
        handle
            .active_markdown_snapshot()
            .expect("snap after socket close")
            .is_none(),
        "active socket close must clear active_markdown for that environment"
    );
}

#[test]
fn subscribe_cards_preserves_include_remote_flag_in_host_ws_frame() {
    let dir = tempfile::tempdir().expect("tempdir");
    let handle = make_test_handle(&dir);
    let epoch = attach(&handle, "env-hub", "sock-hub", 5_000);

    let with_remote = handle
        .rpc()
        .subscribe(
            "scope-cards-remote".into(),
            "sock-hub".into(),
            epoch,
            FfiStreamTopic {
                environment_id: "env-hub".into(),
                topic: "subscribe_cards".into(),
                cursor: None,
            },
            Some(r#"{"includeRemote":true}"#.into()),
        )
        .expect("subscribe_cards with includeRemote");
    let frame: serde_json::Value =
        serde_json::from_str(&with_remote.payload_json).expect("valid json");
    assert_eq!(frame["type"], "subscribe_cards");
    assert_eq!(frame["includeRemote"], true);
    assert!(frame["after"].is_null());
}

#[test]
fn replace_true_preserves_other_buffered_item_and_handles_empty_replace() {
    let dir = tempfile::tempdir().expect("tempdir");
    let handle = make_test_handle(&dir);
    let env_id = "env-rep";
    let sock = "sock-rep";
    let epoch = attach(&handle, env_id, sock, 7_000);

    handle
        .set_active_surface(
            FfiClientSurface::Thread {
                environment_id: env_id.into(),
                thread_id: "thr-rep".into(),
            },
            7_010,
        )
        .expect("focus");
    let _ = handle.drain_changes(0).expect("drain");

    // Buffer item-a1 (assistant) inside the 48ms OPT-7 coalescing window.
    handle
        .ingest_raw_frame(
            env_id.into(),
            sock.into(),
            epoch,
            text_append_wire("thr-rep", "item-a1", 0, "Keep me"),
            7_020,
        )
        .expect("chunk a1");

    // Different item (cmd-1) arrives with replace: true -> MUST flush item-a1 first, NOT drop it!
    let cmd_replace = json!({
        "type": "text_append",
        "subId": "s1",
        "threadId": "thr-rep",
        "itemId": "cmd-1",
        "offset": 0,
        "streamKind": "command_output",
        "text": "tail output",
        "replace": true
    })
    .to_string();
    handle
        .ingest_raw_frame(env_id.into(), sock.into(), epoch, cmd_replace, 7_025)
        .expect("cmd replace");

    let batch = handle.drain_changes(0).expect("drain");
    let deltas: Vec<_> = batch
        .changes
        .iter()
        .filter_map(|c| match c {
            FfiNativeClientChange::VisibleThreadDelta { item_id, text, .. } => {
                Some((item_id.clone(), text.clone()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        deltas,
        vec![
            ("item-a1".to_owned(), "Keep me".to_owned()),
            ("cmd-1".to_owned(), "tail output".to_owned()),
        ],
        "replace: true on cmd-1 must flush buffered item-a1 instead of dropping it"
    );

    // Active markdown holds item-a1; an empty replace: true on item-a1 MUST reset it to empty!
    let empty_replace = json!({
        "type": "text_append",
        "subId": "s1",
        "threadId": "thr-rep",
        "itemId": "item-a1",
        "offset": 0,
        "text": "",
        "replace": true
    })
    .to_string();
    handle
        .ingest_raw_frame(env_id.into(), sock.into(), epoch, empty_replace, 7_030)
        .expect("empty replace");

    let snap = handle
        .active_markdown_snapshot()
        .expect("snap")
        .expect("slot exists after empty replace");
    assert!(
        snap.committed_blocks.is_empty() && snap.tail_blocks.is_empty(),
        "empty replace: true must reset active_markdown blocks to empty"
    );
}

#[test]
fn finish_run_with_buffered_command_output_also_finalizes_active_assistant_slot() {
    let dir = tempfile::tempdir().expect("tempdir");
    let handle = make_test_handle(&dir);
    let env_id = "env-mix";
    let sock = "sock-mix";
    let epoch = attach(&handle, env_id, sock, 8_000);

    handle
        .set_active_surface(
            FfiClientSurface::Thread {
                environment_id: env_id.into(),
                thread_id: "thr-mix".into(),
            },
            8_010,
        )
        .expect("focus");
    let _ = handle.drain_changes(0).expect("drain");

    handle
        .ingest_raw_frame(
            env_id.into(),
            sock.into(),
            epoch,
            thread_event_frame("thr-mix", run_started_line(1, "run-mix")),
            8_020,
        )
        .expect("run.started");
    // Stream assistant text and flush it into active_markdown.
    handle
        .ingest_raw_frame(
            env_id.into(),
            sock.into(),
            epoch,
            text_append_wire("thr-mix", "item-a1", 0, "Working on it..."),
            8_030,
        )
        .expect("assistant chunk");
    handle.flush_coalesced(8_100).expect("flush assistant");
    let _ = handle.drain_changes(0).expect("drain assistant");

    // Buffer command_output in OPT-7 (not flushed yet).
    let cmd_chunk = json!({
        "type": "text_append",
        "subId": "s1",
        "threadId": "thr-mix",
        "itemId": "cmd-1",
        "offset": 0,
        "streamKind": "command_output",
        "text": "$ echo ok\n"
    })
    .to_string();
    handle
        .ingest_raw_frame(env_id.into(), sock.into(), epoch, cmd_chunk, 8_110)
        .expect("cmd chunk");

    // run.finished arrives while cmd-1 is buffered AND item-a1 is unfinished in active_markdown.
    handle
        .ingest_raw_frame(
            env_id.into(),
            sock.into(),
            epoch,
            thread_event_frame("thr-mix", run_finished_line(2, "run-mix", "completed")),
            8_120,
        )
        .expect("run.finished");

    assert!(
        handle.active_markdown_snapshot().expect("snap").is_none(),
        "active_markdown must be cleared on run.finished"
    );

    let batch = handle.drain_changes(0).expect("drain final");
    let final_items: Vec<_> = batch
        .changes
        .iter()
        .filter_map(|c| match c {
            FfiNativeClientChange::VisibleThreadDelta {
                item_id,
                is_final: true,
                ..
            } => Some(item_id.clone()),
            _ => None,
        })
        .collect();
    assert!(
        final_items.contains(&"cmd-1".to_owned()),
        "buffered cmd-1 must emit final delta: {final_items:?}"
    );
    assert!(
        final_items.contains(&"item-a1".to_owned()),
        "unfinished assistant item-a1 must ALSO emit final delta: {final_items:?}"
    );
}

#[test]
fn metadata_only_thread_status_and_reconnect_after_socket_close_behave_cleanly() {
    let dir = tempfile::tempdir().expect("tempdir");
    let handle = make_test_handle(&dir);
    let env_id = "env-rec";
    let sock1 = "sock-rec-1";
    let epoch1 = attach(&handle, env_id, sock1, 9_000);

    handle
        .set_active_surface(
            FfiClientSurface::Thread {
                environment_id: env_id.into(),
                thread_id: "thr-rec".into(),
            },
            9_010,
        )
        .expect("focus");
    handle
        .ingest_raw_frame(
            env_id.into(),
            sock1.into(),
            epoch1,
            thread_event_frame("thr-rec", run_started_line(5, "run-old")),
            9_020,
        )
        .expect("run.started");
    handle
        .ingest_raw_frame(
            env_id.into(),
            sock1.into(),
            epoch1,
            text_append_wire("thr-rec", "a-old", 0, "Still streaming"),
            9_030,
        )
        .expect("chunk");
    handle.flush_coalesced(9_100).expect("flush");

    // Metadata-only activity_upsert without isRunning must NOT kill active_markdown!
    let title_only = json!({
        "type": "activity_upsert",
        "threadId": "thr-rec",
        "title": "Updated Title"
    })
    .to_string();
    handle
        .ingest_raw_frame(env_id.into(), sock1.into(), epoch1, title_only, 9_110)
        .expect("title only");
    assert!(
        handle
            .active_markdown_snapshot()
            .expect("snap")
            .is_some_and(|s| !s.finished),
        "metadata-only activity_upsert omitting isRunning must keep active_markdown alive"
    );

    // Close socket -> clears active_markdown AND resets runtime run-lifecycle guards.
    handle
        .on_socket_closed(
            env_id.into(),
            sock1.into(),
            epoch1,
            Some(1006),
            "dropped".into(),
            9_120,
        )
        .expect("close");
    assert!(handle.active_markdown_snapshot().expect("snap").is_none());

    // Reconnect on new socket with fresh run starting at seq 1 -> must NOT be rejected by old seq 5!
    let sock2 = "sock-rec-2";
    let epoch2 = attach(&handle, env_id, sock2, 9_200);
    handle
        .ingest_raw_frame(
            env_id.into(),
            sock2.into(),
            epoch2,
            thread_event_frame("thr-rec", run_started_line(1, "run-new")),
            9_210,
        )
        .expect("new run.started");
    handle
        .ingest_raw_frame(
            env_id.into(),
            sock2.into(),
            epoch2,
            text_append_wire("thr-rec", "a-new", 0, "Fresh after reconnect"),
            9_220,
        )
        .expect("new chunk");
    handle.flush_coalesced(9_300).expect("flush new");
    assert!(
        handle
            .active_markdown_snapshot()
            .expect("snap new")
            .is_some_and(|s| !s.finished)
    );
    handle
        .ingest_raw_frame(
            env_id.into(),
            sock2.into(),
            epoch2,
            thread_event_frame("thr-rec", run_finished_line(2, "run-new", "completed")),
            9_310,
        )
        .expect("new run.finished");
    assert!(
        handle
            .active_markdown_snapshot()
            .expect("snap done")
            .is_none()
    );
}

#[test]
fn concurrent_flush_coalesced_and_run_finished_never_resurrect_active_markdown() {
    use std::sync::Barrier;

    let dir = tempfile::tempdir().expect("tempdir");
    let handle = make_test_handle(&dir);
    let env_id = "env-race";
    let sock = "sock-race";
    let epoch = attach(&handle, env_id, sock, 10_000);

    handle
        .set_active_surface(
            FfiClientSurface::Thread {
                environment_id: env_id.into(),
                thread_id: "thr-race".into(),
            },
            10_010,
        )
        .expect("focus");

    for round in 0..40u64 {
        let base_t = 20_000 + round * 1_000;
        let run_id = format!("run-race-{round}");
        let item_id = format!("item-race-{round}");
        let seq_start = round * 2 + 1;
        let seq_fin = round * 2 + 2;

        handle
            .ingest_raw_frame(
                env_id.into(),
                sock.into(),
                epoch,
                thread_event_frame("thr-race", run_started_line(seq_start, &run_id)),
                base_t,
            )
            .expect("run.started");
        handle
            .ingest_raw_frame(
                env_id.into(),
                sock.into(),
                epoch,
                text_append_wire("thr-race", &item_id, 0, "Racing tokens"),
                base_t + 5,
            )
            .expect("text_append");

        let barrier = Arc::new(Barrier::new(2));
        let h_flush = Arc::clone(&handle);
        let b_flush = Arc::clone(&barrier);
        let t_flush = std::thread::spawn(move || {
            b_flush.wait();
            let _ = h_flush.flush_coalesced(base_t + 100);
        });

        let h_fin = Arc::clone(&handle);
        let b_fin = Arc::clone(&barrier);
        let fin_frame =
            thread_event_frame("thr-race", run_finished_line(seq_fin, &run_id, "completed"));
        let t_fin = std::thread::spawn(move || {
            b_fin.wait();
            let _ =
                h_fin.ingest_raw_frame(env_id.into(), sock.into(), epoch, fin_frame, base_t + 100);
        });

        t_flush.join().expect("join flush");
        t_fin.join().expect("join finish");

        assert!(
            handle
                .active_markdown_snapshot()
                .expect("snap after race")
                .is_none(),
            "round {round}: concurrent flush_coalesced must NEVER resurrect active_markdown after run.finished"
        );
    }
}

#[test]
fn item_scoped_finish_item_preserves_sibling_buffered_and_live_streams() {
    let dir = tempfile::tempdir().expect("tempdir");
    let handle = make_test_handle(&dir);
    let env_id = "env-item-scope";
    let sock = "sock-item-scope";
    let epoch = attach(&handle, env_id, sock, 30_000);

    handle
        .set_active_surface(
            FfiClientSurface::Thread {
                environment_id: env_id.into(),
                thread_id: "thr-scope".into(),
            },
            30_010,
        )
        .expect("focus");
    let _ = handle.drain_changes(0).expect("drain");

    handle
        .ingest_raw_frame(
            env_id.into(),
            sock.into(),
            epoch,
            thread_event_frame("thr-scope", run_started_line(1, "run-scope")),
            30_020,
        )
        .expect("run.started");

    // Case A: Assistant item-a1 is live in active_markdown while cmd-1 (command_output) is
    // buffered in OPT-7. Assistant item.completed for item-a1 must clear active_markdown WITHOUT
    // dropping buffered cmd-1 or leaking cmd-1 into active_markdown!
    handle
        .ingest_raw_frame(
            env_id.into(),
            sock.into(),
            epoch,
            text_append_wire("thr-scope", "item-a1", 0, "Assistant part"),
            30_030,
        )
        .expect("chunk a1");
    handle.flush_coalesced(30_100).expect("flush a1");
    let _ = handle.drain_changes(0).expect("drain a1");

    let cmd1_chunk = json!({
        "type": "text_append",
        "subId": "s1",
        "threadId": "thr-scope",
        "itemId": "cmd-1",
        "offset": 0,
        "streamKind": "command_output",
        "text": "$ cargo test\n"
    })
    .to_string();
    handle
        .ingest_raw_frame(env_id.into(), sock.into(), epoch, cmd1_chunk, 30_110)
        .expect("cmd1 chunk");

    handle
        .ingest_raw_frame(
            env_id.into(),
            sock.into(),
            epoch,
            thread_event_frame(
                "thr-scope",
                item_completed_line(
                    2,
                    "run-scope",
                    "item-a1",
                    "assistant_message",
                    "Assistant part",
                ),
            ),
            30_120,
        )
        .expect("a1 completed");
    assert!(
        handle.active_markdown_snapshot().expect("snap").is_none(),
        "assistant item.completed must clear active_markdown"
    );

    // Flushing coalescer after a1 completed MUST still deliver preserved cmd-1 (not dropped!)
    // and MUST NOT populate active_markdown with command_output!
    handle.flush_coalesced(30_200).expect("flush cmd1");
    assert!(
        handle
            .active_markdown_snapshot()
            .expect("snap after cmd1 flush")
            .is_none(),
        "flushed command_output must never leak into active_markdown"
    );
    let batch_a = handle.drain_changes(0).expect("drain batch A");
    assert!(
        batch_a.changes.iter().any(|c| matches!(
            c,
            FfiNativeClientChange::VisibleThreadDelta { item_id, text, .. }
                if item_id == "cmd-1" && text == "$ cargo test\n"
        )),
        "assistant item.completed must NOT drop sibling buffered command_output"
    );

    // Case B: Assistant item-a2 streams "Part 1 " into active_markdown, then cmd-2 buffers and
    // completes (command_execution). Next chunk "Part 2" for item-a2 MUST append to "Part 1 "
    // instead of wiping active_markdown!
    handle
        .ingest_raw_frame(
            env_id.into(),
            sock.into(),
            epoch,
            text_append_wire("thr-scope", "item-a2", 0, "Part 1 "),
            30_210,
        )
        .expect("a2 part 1");
    handle.flush_coalesced(30_300).expect("flush a2 part 1");
    let _ = handle.drain_changes(0).expect("drain");

    let cmd2_chunk = json!({
        "type": "text_append",
        "subId": "s1",
        "threadId": "thr-scope",
        "itemId": "cmd-2",
        "offset": 0,
        "streamKind": "command_output",
        "text": "cmd2 out"
    })
    .to_string();
    handle
        .ingest_raw_frame(env_id.into(), sock.into(), epoch, cmd2_chunk, 30_310)
        .expect("cmd2 chunk");
    handle
        .ingest_raw_frame(
            env_id.into(),
            sock.into(),
            epoch,
            thread_event_frame(
                "thr-scope",
                item_completed_line(3, "run-scope", "cmd-2", "command_execution", "cmd2 out"),
            ),
            30_315,
        )
        .expect("cmd2 completed");

    // Append Part 2 to item-a2 and flush.
    handle
        .ingest_raw_frame(
            env_id.into(),
            sock.into(),
            epoch,
            text_append_wire("thr-scope", "item-a2", 7, "Part 2"),
            30_320,
        )
        .expect("a2 part 2");
    handle.flush_coalesced(30_400).expect("flush a2 part 2");

    let snap = handle
        .active_markdown_snapshot()
        .expect("snap a2")
        .expect("item-a2 active markdown must stay alive");
    let rendered = format!("{:?}", snap.tail_blocks);
    assert!(
        rendered.contains("Part 1 Part 2"),
        "non-assistant item.completed must NOT wipe live assistant StreamingMarkdownSession; got {rendered}"
    );
}

#[test]
fn concurrent_flush_coalesced_and_item_completed_never_reorder_stale_delta_after_final() {
    use std::sync::Barrier;

    let dir = tempfile::tempdir().expect("tempdir");
    let handle = make_test_handle(&dir);
    let env_id = "env-item-race";
    let sock = "sock-item-race";
    let epoch = attach(&handle, env_id, sock, 40_000);

    handle
        .set_active_surface(
            FfiClientSurface::Thread {
                environment_id: env_id.into(),
                thread_id: "thr-item-race".into(),
            },
            40_010,
        )
        .expect("focus");

    for round in 0..40u64 {
        let base_t = 50_000 + round * 1_000;
        let run_id = format!("run-ir-{round}");
        let item_id = format!("item-ir-{round}");
        let seq_start = round * 3 + 1;
        let seq_item = round * 3 + 2;

        handle
            .ingest_raw_frame(
                env_id.into(),
                sock.into(),
                epoch,
                thread_event_frame("thr-item-race", run_started_line(seq_start, &run_id)),
                base_t,
            )
            .expect("run.started");
        handle
            .ingest_raw_frame(
                env_id.into(),
                sock.into(),
                epoch,
                text_append_wire("thr-item-race", &item_id, 0, "# Heading\n\n"),
                base_t + 5,
            )
            .expect("text_append chunk 1");
        handle
            .flush_coalesced(base_t + 60)
            .expect("flush chunk 1 into active_markdown");
        handle
            .ingest_raw_frame(
                env_id.into(),
                sock.into(),
                epoch,
                text_append_wire(
                    "thr-item-race",
                    &item_id,
                    11,
                    "Paragraph with **markdown** and `code` tokens",
                ),
                base_t + 65,
            )
            .expect("text_append chunk 2");
        let _ = handle.drain_changes(0).expect("drain pre-race");

        let barrier = Arc::new(Barrier::new(2));
        let h_flush = Arc::clone(&handle);
        let b_flush = Arc::clone(&barrier);
        let t_flush = std::thread::spawn(move || {
            b_flush.wait();
            let _ = h_flush.flush_coalesced(base_t + 200);
        });

        let h_item = Arc::clone(&handle);
        let b_item = Arc::clone(&barrier);
        let item_frame = thread_event_frame(
            "thr-item-race",
            item_completed_line(
                seq_item,
                &run_id,
                &item_id,
                "assistant_message",
                "# Heading\n\nParagraph with **markdown** and `code` tokens",
            ),
        );
        let t_item = std::thread::spawn(move || {
            b_item.wait();
            let _ = h_item.ingest_raw_frame(
                env_id.into(),
                sock.into(),
                epoch,
                item_frame,
                base_t + 200,
            );
        });

        t_flush.join().expect("join flush");
        t_item.join().expect("join item.completed");

        assert!(
            handle
                .active_markdown_snapshot()
                .expect("snap after race")
                .is_none(),
            "round {round}: active_markdown must be cleared after item.completed"
        );

        let batch = handle.drain_changes(0).expect("drain post-race");
        let mut saw_final = false;
        for change in &batch.changes {
            if let FfiNativeClientChange::VisibleThreadDelta {
                item_id: delta_item,
                is_final,
                ..
            } = change
                && delta_item == &item_id
            {
                assert!(
                    !saw_final,
                    "round {round}: stale VisibleThreadDelta for {item_id} arrived AFTER is_final=true"
                );
                if *is_final {
                    saw_final = true;
                }
            }
        }
        assert!(
            saw_final,
            "round {round}: item.completed must always emit a final VisibleThreadDelta"
        );
    }
}

#[test]
fn send_rpc_request_reaps_expired_deadlines_and_cancel_rpc_request_frees_slots() {
    let dir = tempfile::tempdir().expect("tempdir");
    let handle = make_test_handle(&dir);
    let env_id = "env-rpc-cap";
    let sock = "sock-rpc-cap";
    let epoch = attach(&handle, env_id, sock, 1_000);

    // 1. Sending >256 requests whose deadlines have elapsed MUST NOT fail with rpc_pending_requests (limit 256).
    for i in 0..300u64 {
        let now_ms = 2_000 + (i / 100) * 5_000;
        let outbound = handle
            .send_rpc_request(
                goat2_client_ffi::rpc_ffi::FfiRpcRequestSpec {
                    environment_id: env_id.into(),
                    method: "list_bots".into(),
                    params_json: "{}".into(),
                    timeout_ms: Some(1_000),
                },
                sock.into(),
                epoch,
                None,
                false,
                now_ms,
            )
            .unwrap_or_else(|e| panic!("request {i} at {now_ms}ms unexpectedly failed: {e:?}"));
        assert!(outbound.request_id.is_some());
    }

    // 2. Explicit cancellation frees pending slots immediately even before timeout expires.
    for i in 0..300u64 {
        let outbound = handle
            .send_rpc_request(
                goat2_client_ffi::rpc_ffi::FfiRpcRequestSpec {
                    environment_id: env_id.into(),
                    method: "list_bots".into(),
                    params_json: "{}".into(),
                    timeout_ms: Some(60_000),
                },
                sock.into(),
                epoch,
                None,
                false,
                20_000,
            )
            .unwrap_or_else(|e| panic!("cancelled request {i} unexpectedly failed: {e:?}"));
        let req_id = outbound.request_id.expect("request id");
        assert!(
            handle.cancel_rpc_request(req_id.clone()).expect("cancel"),
            "cancel_rpc_request must return true for pending request {req_id}"
        );
        assert!(
            !handle.cancel_rpc_request(req_id).expect("second cancel"),
            "second cancel_rpc_request must return false"
        );
    }
}
