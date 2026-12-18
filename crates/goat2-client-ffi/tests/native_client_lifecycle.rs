//! Dual-SQLite `0xdead10cc` lifecycle coordination, memory-trim & listener-containment tests (`M1-INT`).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use goat2_client_ffi::cache_shell_ffi::default_cache_shell_config;
use goat2_client_ffi::native_client_ffi::{
    FfiNativeClientChange, FfiNativeClientConfig, FfiNativeListenerError, FfiNativeWakeSignal,
    NativeClientHandle, NativeClientWakeListener, default_native_client_config,
};
use goat2_client_ffi::rpc_ffi::FfiStreamTopic;
use goat2_client_ffi::thread_session_ffi::FfiClientSurface;
use goat2_client_ffi::workspace_ffi::{
    FfiOwnershipFilter, FfiThreadListFilter, FfiThreadSessionKey, FfiThreadSortMode,
    FfiThreadStatus, FfiThreadSummary,
};
use goat2_client_ffi::{CachePhase, default_conversation_cache_config};

#[derive(Default)]
struct PanicOrRejectListener {
    wakes: AtomicU64,
    should_panic: AtomicBool,
}

impl NativeClientWakeListener for PanicOrRejectListener {
    fn on_native_changes_available(
        &self,
        _signal: FfiNativeWakeSignal,
    ) -> Result<(), FfiNativeListenerError> {
        self.wakes.fetch_add(1, Ordering::SeqCst);
        if self.should_panic.load(Ordering::SeqCst) {
            panic!("simulated foreign wake panic");
        }
        Ok(())
    }
}

struct ReentrantDrainListener {
    handle: Arc<NativeClientHandle>,
    wakes: AtomicU64,
    drained_changes: AtomicU64,
}

impl NativeClientWakeListener for ReentrantDrainListener {
    fn on_native_changes_available(
        &self,
        _signal: FfiNativeWakeSignal,
    ) -> Result<(), FfiNativeListenerError> {
        self.wakes.fetch_add(1, Ordering::SeqCst);
        let batch = self
            .handle
            .drain_changes(0)
            .map_err(|_| FfiNativeListenerError::Failed {
                reason: "reentrant drain failed".into(),
            })?;
        self.drained_changes
            .fetch_add(batch.changes.len() as u64, Ordering::SeqCst);
        Ok(())
    }
}

fn make_test_handle(dir: &tempfile::TempDir) -> Arc<NativeClientHandle> {
    let conv_path = dir.path().join("conversations.sqlite");
    let mut cfg: FfiNativeClientConfig =
        default_native_client_config(conv_path.to_string_lossy().into_owned());
    cfg.conversation_cache = default_conversation_cache_config();
    cfg.shell_cache = default_cache_shell_config();
    NativeClientHandle::new(cfg).expect("construct NativeClientHandle")
}

#[test]
fn dual_sqlite_0xdead10cc_quiesce_resume_and_memory_trim_coordinates_both_pools() {
    let dir = tempfile::tempdir().expect("tempdir");
    let handle = make_test_handle(&dir);

    let env_id = "env-life".to_owned();
    let socket_id = "sock-life".to_owned();
    let attach = handle
        .attach_socket(env_id.clone(), socket_id.clone(), 100)
        .expect("attach socket");

    let sub_frame = handle
        .rpc()
        .subscribe(
            "scope-life".into(),
            socket_id.clone(),
            attach.attachment_epoch,
            FfiStreamTopic {
                environment_id: env_id.clone(),
                topic: "thread_stream".into(),
                cursor: None,
            },
            None,
        )
        .expect("subscribe");
    let rpc_sub_id = sub_frame.subscription_id.expect("sub id");

    handle
        .set_active_surface(
            FfiClientSurface::Thread {
                environment_id: env_id.clone(),
                thread_id: "thr-active".into(),
            },
            110,
        )
        .expect("focus active thread");

    // Ingest a frame so BOTH conversations.sqlite and shell-store.sqlite open real WAL connections.
    let frame = serde_json::json!({
        "type": "text_append",
        "subId": rpc_sub_id,
        "threadId": "thr-active",
        "itemId": "item-1",
        "offset": 0,
        "text": "hello persistent world",
        "streamKind": "assistant",
        "isFinal": true,
        "title": "Active Thread"
    })
    .to_string();
    handle
        .ingest_raw_frame(
            env_id.clone(),
            socket_id.clone(),
            attach.attachment_epoch,
            frame,
            120,
        )
        .expect("ingest frame");

    assert!(
        handle.conversation_cache().open_connection_count() > 0,
        "conversations.sqlite must be open after active write"
    );
    assert!(
        handle.shell_cache().open_connection_count() > 0,
        "shell-store.sqlite must be open after shell card write"
    );

    // 1. willResignActive -> Quiescing across both caches + supervisor.
    let resign = handle.will_resign_active(200).expect("will_resign_active");
    assert_eq!(resign.conversations_phase, CachePhase::Quiescing);
    assert_eq!(resign.shell_store_phase, CachePhase::Quiescing);

    // 2. quiesce_and_close (didEnterBackground) -> BOTH SQLite pools close to 0 open connections!
    let quiesce = handle
        .quiesce_and_close(20, 210)
        .expect("quiesce_and_close");
    assert!(
        quiesce.safe_to_suspend,
        "both SQLite pools must close completely for 0xdead10cc safety: {quiesce:?}"
    );
    assert_eq!(quiesce.total_open_connections_after, 0);
    assert_eq!(quiesce.total_active_transactions_after, 0);
    assert_eq!(handle.conversation_cache().open_connection_count(), 0);
    assert_eq!(handle.shell_cache().open_connection_count(), 0);

    // 3. Background frame arrival while quiescent MUST NOT reopen either SQLite pool!
    let bg_frame = serde_json::json!({
        "type": "text_append",
        "subId": rpc_sub_id,
        "threadId": "thr-bg",
        "itemId": "item-bg",
        "offset": 0,
        "text": "arrived while suspended",
        "streamKind": "assistant",
        "isFinal": true,
        "title": "BG Thread"
    })
    .to_string();
    handle
        .ingest_raw_frame(
            env_id.clone(),
            socket_id.clone(),
            attach.attachment_epoch,
            bg_frame,
            220,
        )
        .expect("bg ingest must not fail or reopen SQLite");
    assert_eq!(handle.conversation_cache().open_connection_count(), 0);
    assert_eq!(handle.shell_cache().open_connection_count(), 0);

    // 4. resume_writes -> advances generation on BOTH pools and re-enables lazy persistence!
    let resumed = handle.resume_writes(300).expect("resume_writes");
    assert!(resumed.lifecycle_generation >= 2);
    assert_eq!(resumed.conversations_phase, CachePhase::Resuming);
    assert_eq!(resumed.shell_store_phase, CachePhase::Resuming);

    // Ingest again after resume -> both pools reopen cleanly on the new generation.
    let post_resume_frame = serde_json::json!({
        "type": "text_append",
        "subId": rpc_sub_id,
        "threadId": "thr-active",
        "itemId": "item-2",
        "offset": 0,
        "text": "after foreground resume",
        "streamKind": "assistant",
        "isFinal": true,
        "title": "Active Thread"
    })
    .to_string();
    handle
        .ingest_raw_frame(
            env_id.clone(),
            socket_id.clone(),
            attach.attachment_epoch,
            post_resume_frame,
            310,
        )
        .expect("post-resume ingest");
    assert!(handle.conversation_cache().open_connection_count() > 0);
    assert!(handle.shell_cache().open_connection_count() > 0);

    // 5. trim_memory coordinates all stores cleanly without deadlock.
    let trim = handle.trim_memory(true).expect("trim_memory");
    assert!(trim.conversations_trimmed);

    // 6. shutdown closes both pools permanently.
    let shut = handle.shutdown(400).expect("shutdown");
    assert!(shut.safe_to_suspend);
    assert_eq!(shut.total_open_connections_after, 0);
}

#[test]
fn reentrant_and_panicking_wake_listener_never_deadlocks_or_leaks_panic() {
    let dir = tempfile::tempdir().expect("tempdir");
    let handle = make_test_handle(&dir);

    let panic_listener = Arc::new(PanicOrRejectListener::default());
    panic_listener.should_panic.store(true, Ordering::SeqCst);
    let sub1 = handle
        .subscribe_wake(Arc::clone(&panic_listener) as Arc<dyn NativeClientWakeListener>)
        .expect("subscribe panic listener");

    handle
        .set_active_surface(
            FfiClientSurface::Thread {
                environment_id: "env-re".into(),
                thread_id: "thr-re".into(),
            },
            10,
        )
        .expect("set surface");
    let attach = handle
        .attach_socket("env-re".into(), "sock-re".into(), 11)
        .expect("attach");
    assert!(attach.attachment_epoch >= 1);
    assert!(handle.unsubscribe_wake(sub1).expect("unsubscribe sub1"));

    let reentrant = Arc::new(ReentrantDrainListener {
        handle: Arc::clone(&handle),
        wakes: AtomicU64::new(0),
        drained_changes: AtomicU64::new(0),
    });
    let sub2 = handle
        .subscribe_wake(Arc::clone(&reentrant) as Arc<dyn NativeClientWakeListener>)
        .expect("subscribe reentrant listener");

    assert!(reentrant.wakes.load(Ordering::SeqCst) >= 1);
    assert!(reentrant.drained_changes.load(Ordering::SeqCst) >= 1);

    let active_key = FfiThreadSessionKey {
        environment_id: "env-re".into(),
        thread_id: "thr-re".into(),
    };
    let focus = handle.workspace().focus_state().expect("focus state");
    assert_eq!(focus.active_thread, Some(active_key));
    assert!(handle.unsubscribe_wake(sub2).expect("unsubscribe sub2"));
}

#[test]
fn background_time_expiring_from_active_and_zero_deadline_quiesce_close_both_pools() {
    let dir = tempfile::tempdir().expect("tempdir");
    let handle = make_test_handle(&dir);

    let env_id = "env-exp".to_owned();
    let socket_id = "sock-exp".to_owned();
    let attach = handle
        .attach_socket(env_id.clone(), socket_id.clone(), 100)
        .expect("attach");
    handle
        .set_active_surface(
            FfiClientSurface::Thread {
                environment_id: env_id.clone(),
                thread_id: "thr-exp".into(),
            },
            105,
        )
        .expect("surface");

    let frame = serde_json::json!({
        "type": "text_append",
        "threadId": "thr-exp",
        "itemId": "item-exp",
        "offset": 0,
        "text": "open both sqlite pools",
        "isFinal": true
    })
    .to_string();
    handle
        .ingest_raw_frame(
            env_id.clone(),
            socket_id.clone(),
            attach.attachment_epoch,
            frame,
            110,
        )
        .expect("ingest");
    assert!(handle.conversation_cache().open_connection_count() > 0);
    assert!(handle.shell_cache().open_connection_count() > 0);

    // Calling background_time_expiring directly from Active MUST close both pools (never stale-ok).
    let expired = handle
        .background_time_expiring(120)
        .expect("background_time_expiring");
    assert!(expired.safe_to_suspend);
    assert_eq!(expired.total_open_connections_after, 0);
    assert_eq!(expired.conversations.phase, CachePhase::Quiescent);
    assert_eq!(expired.shell_store.phase, CachePhase::Quiescent);
    assert_eq!(handle.conversation_cache().open_connection_count(), 0);
    assert_eq!(handle.shell_cache().open_connection_count(), 0);

    // Resume, reopen, and verify quiesce_and_close(0, ...) closes immediately with 0 open FDs.
    let _ = handle.resume_writes(200).expect("resume");
    let frame2 = serde_json::json!({
        "type": "text_append",
        "threadId": "thr-exp",
        "itemId": "item-exp-2",
        "offset": 0,
        "text": "reopen both sqlite pools",
        "isFinal": true
    })
    .to_string();
    handle
        .ingest_raw_frame(env_id, socket_id, attach.attachment_epoch, frame2, 210)
        .expect("ingest2");
    assert!(handle.conversation_cache().open_connection_count() > 0);
    assert!(handle.shell_cache().open_connection_count() > 0);

    let zero_q = handle.quiesce_and_close(0, 220).expect("quiesce 0");
    assert!(zero_q.safe_to_suspend);
    assert_eq!(zero_q.total_open_connections_after, 0);
    assert_eq!(handle.conversation_cache().open_connection_count(), 0);
    assert_eq!(handle.shell_cache().open_connection_count(), 0);
}

#[test]
fn visible_delta_preserves_utf16_offsets_empty_is_final_metadata_and_130_thread_switches() {
    let dir = tempfile::tempdir().expect("tempdir");
    let handle = make_test_handle(&dir);

    let env_id = "env-stream".to_owned();
    let socket_id = "sock-stream".to_owned();
    let attach = handle
        .attach_socket(env_id.clone(), socket_id.clone(), 100)
        .expect("attach");
    let epoch = attach.attachment_epoch;

    handle
        .workspace()
        .upsert_thread(FfiThreadSummary {
            environment_id: env_id.clone(),
            thread_id: "thr-meta".into(),
            project_id: "proj-custom".into(),
            machine_id: Some("mac-1".into()),
            folder_key: Some("folder-work".into()),
            title: "Custom Pinned Thread".into(),
            status: FfiThreadStatus::Ready,
            pinned: true,
            pinned_at_ms: Some(50),
            pin_order_key: Some("001".into()),
            archived: false,
            archived_at_ms: None,
            snoozed_until_ms: None,
            settled: false,
            unread: false,
            has_pending_approvals: false,
            has_pending_user_input: false,
            pending_approval_count: 0,
            pending_ask_count: 0,
            is_owned_agent: true,
            owner_agent_id: None,
            owner_account_id: None,
            parent_thread_id: None,
            created_at_ms: 42,
            updated_at_ms: 50,
            last_prompt_at_ms: Some(50),
        })
        .expect("seed thread");

    handle
        .set_active_surface(
            FfiClientSurface::Thread {
                environment_id: env_id.clone(),
                thread_id: "thr-meta".into(),
            },
            105,
        )
        .expect("focus thr-meta");
    let _ = handle.drain_changes(0).expect("drain setup");
    handle.reset_ffi_metrics();

    let f1 = serde_json::json!({
        "type": "text_append",
        "threadId": "thr-meta",
        "itemId": "item-1",
        "offset": 0,
        "text": "hel",
        "isFinal": false
    })
    .to_string();
    let f2 = serde_json::json!({
        "type": "text_append",
        "threadId": "thr-meta",
        "itemId": "item-1",
        "offset": 3,
        "text": "lo",
        "isFinal": false
    })
    .to_string();
    handle
        .ingest_raw_batch(env_id.clone(), socket_id.clone(), epoch, vec![f1, f2], 110)
        .expect("ingest batch");
    handle.flush_coalesced(170).expect("flush1");

    let f3 = serde_json::json!({
        "type": "text_append",
        "threadId": "thr-meta",
        "itemId": "item-1",
        "offset": 5,
        "text": "",
        "isFinal": true
    })
    .to_string();
    handle
        .ingest_raw_frame(env_id.clone(), socket_id.clone(), epoch, f3, 180)
        .expect("ingest empty final");

    let batch = handle.drain_changes(0).expect("drain");
    let visible: Vec<_> = batch
        .changes
        .iter()
        .filter_map(|c| match c {
            FfiNativeClientChange::VisibleThreadDelta {
                offset_utf16,
                text,
                is_final,
                ..
            } => Some((*offset_utf16, text.clone(), *is_final)),
            _ => None,
        })
        .collect();
    assert_eq!(visible, vec![(0, "hello".to_owned(), true)]);

    let md = handle
        .active_markdown_snapshot()
        .expect("md")
        .expect("md some");
    assert!(md.finished, "empty is_final must finish active markdown");

    let list = handle
        .workspace()
        .query_threads(FfiThreadListFilter {
            environment_id: Some(env_id.clone()),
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
            now_ms: Some(200),
        })
        .expect("query");
    let preserved = &list.threads[0];
    assert_eq!(preserved.project_id, "proj-custom");
    assert_eq!(preserved.folder_key.as_deref(), Some("folder-work"));
    assert_eq!(preserved.title, "Custom Pinned Thread");
    assert!(preserved.pinned);
    assert_eq!(preserved.created_at_ms, 42);

    let m = handle.ffi_metrics();
    assert!(m.ffi_calls_total >= 4);

    for i in 0..130u64 {
        let thr = format!("thr-switch-{i}");
        handle
            .set_active_surface(
                FfiClientSurface::Thread {
                    environment_id: env_id.clone(),
                    thread_id: thr.clone(),
                },
                300 + i,
            )
            .expect("switch surface");
        let f = serde_json::json!({
            "type": "text_append",
            "threadId": thr,
            "itemId": "i0",
            "offset": 0,
            "text": "ok",
            "isFinal": true
        })
        .to_string();
        handle
            .ingest_raw_frame(env_id.clone(), socket_id.clone(), epoch, f, 300 + i)
            .expect("ingest switch");
    }
    let switch_batch = handle.drain_changes(1024 * 1024).expect("drain switches");
    assert!(switch_batch.changes.iter().any(|c| matches!(
        c,
        FfiNativeClientChange::VisibleThreadDelta { thread_id, text, is_final: true, .. }
            if thread_id == "thr-switch-129" && text == "ok"
    )));

    // Regression: empty terminal is_final arriving within 48ms of buffered text (NO manual flush)
    // MUST propagate is_final: true and finish active StreamingMarkdownSession!
    handle
        .set_active_surface(
            FfiClientSurface::Thread {
                environment_id: env_id.clone(),
                thread_id: "thr-fast-final".into(),
            },
            500,
        )
        .expect("focus fast-final");
    let _ = handle.drain_changes(0).expect("drain");
    let tok = serde_json::json!({
        "type": "text_append",
        "threadId": "thr-fast-final",
        "itemId": "item-ff",
        "offset": 0,
        "text": "buffered-chunk",
        "isFinal": false
    })
    .to_string();
    let fin = serde_json::json!({
        "type": "text_append",
        "threadId": "thr-fast-final",
        "itemId": "item-ff",
        "offset": 14,
        "text": "",
        "isFinal": true
    })
    .to_string();
    handle
        .ingest_raw_frame(env_id.clone(), socket_id.clone(), epoch, tok, 510)
        .expect("ingest tok");
    handle
        .ingest_raw_frame(env_id, socket_id, epoch, fin, 520)
        .expect("ingest empty fin within 48ms");
    let ff_batch = handle.drain_changes(0).expect("drain ff");
    let ff_deltas: Vec<_> = ff_batch
        .changes
        .iter()
        .filter_map(|c| match c {
            FfiNativeClientChange::VisibleThreadDelta {
                offset_utf16,
                text,
                is_final,
                ..
            } => Some((*offset_utf16, text.clone(), *is_final)),
            _ => None,
        })
        .collect();
    assert_eq!(ff_deltas, vec![(0, "buffered-chunk".to_owned(), true)]);
    let ff_md = handle
        .active_markdown_snapshot()
        .expect("ff md")
        .expect("ff md some");
    assert!(
        ff_md.finished,
        "buffered chunk + empty is_final within 48ms must finish markdown"
    );
}
