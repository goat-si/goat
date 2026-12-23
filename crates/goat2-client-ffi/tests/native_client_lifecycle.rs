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

fn wait_both_pools_committed(
    handle: &NativeClientHandle,
    min_conv_writes: u64,
    min_shell_writes: u64,
) -> bool {
    wait_until(std::time::Duration::from_secs(2), || {
        let conv = handle.conversation_cache().stats();
        let shell = handle.shell_cache().stats();
        conv.opened
            && conv.open_connections > 0
            && conv.active_transactions == 0
            && conv.committed_writes >= min_conv_writes
            && shell.opened
            && shell.open_connections > 0
            && shell.active_transactions == 0
            && shell.committed_writes >= min_shell_writes
    })
}

/// Wait until a conversation write has been stuck behind an external SQLite lock for 100 ms.
///
/// The active count rises just before SQLite runs `BEGIN IMMEDIATE`. An interrupt that lands while SQLite
/// starts that statement can end the write at once and really close the pool. Once SQLite waits for the lock,
/// interrupts have no effect until the busy timeout ends, which is the unfinished drain these tests need.
fn wait_conversation_write_stuck(handle: &NativeClientHandle) -> bool {
    use std::time::{Duration, Instant};

    let mut active_since: Option<Instant> = None;
    wait_until(Duration::from_secs(2), || {
        if handle.conversation_cache().active_transaction_count() == 0 {
            active_since = None;
            return false;
        }
        active_since.get_or_insert_with(Instant::now).elapsed() >= Duration::from_millis(100)
    })
}

fn make_test_handle(dir: &tempfile::TempDir) -> Arc<NativeClientHandle> {
    let conv_path = dir.path().join("conversations.sqlite");
    let mut cfg: FfiNativeClientConfig =
        default_native_client_config(conv_path.to_string_lossy().into_owned());
    cfg.conversation_cache = default_conversation_cache_config();
    cfg.shell_cache = default_cache_shell_config();
    NativeClientHandle::new(cfg).expect("construct NativeClientHandle")
}

/// The `thread.read_page` JSON shape both native apps save and later parse as a whole page.
fn thread_page_json(seq: u64, text: &str) -> Vec<u8> {
    serde_json::json!({
        "lines": [
            { "seq": seq, "event": { "type": "item.completed", "itemId": format!("m-{seq}"), "text": text } }
        ],
        "hasMore": true
    })
    .to_string()
    .into_bytes()
}

/// Save a page the way the native apps do, returning the exact stored bytes.
fn save_thread_page(
    handle: &NativeClientHandle,
    environment_id: &str,
    thread_id: &str,
    seq: u64,
    text: &str,
) -> Vec<u8> {
    let page = thread_page_json(seq, text);
    let cache = handle.conversation_cache();
    cache
        .save_thread_baseline(
            cache.generation(),
            goat2_client_ffi::CacheWriteClass::Essential,
            environment_id.to_owned(),
            thread_id.to_owned(),
            seq,
            page.clone(),
        )
        .expect("save thread page");
    page
}

#[track_caller]
fn assert_stored_thread_page(
    handle: &NativeClientHandle,
    environment_id: &str,
    thread_id: &str,
    seq: u64,
    page: &[u8],
) {
    let cache = handle.conversation_cache();
    let stored = cache
        .load_thread_baseline(
            cache.generation(),
            goat2_client_ffi::CacheReadClass::Required,
            environment_id.to_owned(),
            thread_id.to_owned(),
        )
        .expect("load thread page")
        .expect("thread page still stored");
    assert_eq!(
        String::from_utf8_lossy(&stored.baseline),
        String::from_utf8_lossy(page),
        "the saved thread page must be the last page saved, never streamed text"
    );
    assert_eq!(stored.baseline_seq, seq);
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

    // Save a page and ingest a frame so BOTH conversations.sqlite and shell-store.sqlite open real WAL connections.
    let page = save_thread_page(&handle, &env_id, "thr-active", 1, "before suspend");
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
        wait_both_pools_committed(&handle, 1, 1),
        "both conversations.sqlite and shell-store.sqlite must open and commit after a page save and an async card write"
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
    let cache = handle.conversation_cache();
    assert!(
        cache
            .save_thread_baseline(
                cache.generation(),
                goat2_client_ffi::CacheWriteClass::Essential,
                env_id.clone(),
                "thr-active".into(),
                2,
                thread_page_json(2, "saved while suspended"),
            )
            .is_err(),
        "a page save while suspended must be refused"
    );
    assert_eq!(handle.conversation_cache().open_connection_count(), 0);
    assert_eq!(handle.shell_cache().open_connection_count(), 0);

    // 4. resume_writes -> advances generation on BOTH pools and re-enables lazy persistence!
    let resumed = handle.resume_writes(300).expect("resume_writes");
    assert!(resumed.lifecycle_generation >= 2);
    assert_eq!(resumed.conversations_phase, CachePhase::Resuming);
    assert_eq!(resumed.shell_store_phase, CachePhase::Resuming);

    // The page saved before suspension is intact, and both pools reopen cleanly on the new generation.
    assert_stored_thread_page(&handle, &env_id, "thr-active", 1, &page);
    let page = save_thread_page(&handle, &env_id, "thr-active", 3, "after resume");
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
    assert!(wait_both_pools_committed(&handle, 2, 2));

    // 5. trim_memory coordinates all stores cleanly without deadlock.
    let trim = handle.trim_memory(true).expect("trim_memory");
    assert!(trim.conversations_trimmed);

    // 6. shutdown closes both pools permanently.
    let shut = handle.shutdown(400).expect("shutdown");
    assert!(shut.safe_to_suspend);
    assert_eq!(shut.total_open_connections_after, 0);

    // The last page saved before shutdown is what the next launch reads.
    drop(cache);
    drop(handle);
    let relaunched = make_test_handle(&dir);
    assert_stored_thread_page(&relaunched, &env_id, "thr-active", 3, &page);
    let _ = relaunched.shutdown(500);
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

    save_thread_page(&handle, &env_id, "thr-exp", 1, "open");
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
    assert!(wait_both_pools_committed(&handle, 1, 1));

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
    save_thread_page(&handle, &env_id, "thr-exp", 2, "reopen");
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
    assert!(wait_both_pools_committed(&handle, 2, 2));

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

#[test]
fn reentrant_shutdown_from_supervisor_listener_does_not_deadlock() {
    use goat2_client_ffi::supervisor_ffi::{
        FfiSupervisorChangeSignal, FfiSupervisorListenerError, SupervisorChangeListener,
    };
    use std::sync::mpsc;
    use std::time::Duration;

    struct ReentrantShutdownListener {
        handle: Arc<NativeClientHandle>,
        entered: AtomicBool,
    }
    impl SupervisorChangeListener for ReentrantShutdownListener {
        fn on_changes_available(
            &self,
            _signal: FfiSupervisorChangeSignal,
        ) -> Result<(), FfiSupervisorListenerError> {
            if !self.entered.swap(true, Ordering::SeqCst) {
                // Re-entrantly invoke lifecycle method from inside foreign callback fired during
                // shutdown()/quiesce() — must NEVER deadlock on MegazordInner.lifecycle!
                let _ = self.handle.will_resign_active(501);
            }
            Ok(())
        }
    }

    let dir = tempfile::tempdir().expect("tempdir");
    let handle = make_test_handle(&dir);
    let listener = Arc::new(ReentrantShutdownListener {
        handle: Arc::clone(&handle),
        entered: AtomicBool::new(false),
    });
    let _sub = handle
        .supervisor()
        .subscribe(Arc::clone(&listener) as Arc<dyn SupervisorChangeListener>)
        .expect("subscribe supervisor");

    // Seed a connected host so shutdown() -> supervisor lifecycle transition emits an event and
    // synchronously wakes our foreign listener.
    let _ = handle.attach_socket("env-reent".into(), "sock-reent".into(), 100);
    let _ = handle.supervisor().drain_events(0);

    let (tx, rx) = mpsc::channel();
    let h = Arc::clone(&handle);
    std::thread::spawn(move || {
        let res = h.will_resign_active(500);
        let _ = tx.send(res);
    });

    let res = rx
        .recv_timeout(Duration::from_secs(2))
        .expect("reentrant lifecycle callback during will_resign_active must NOT deadlock");
    assert!(res.is_ok());
    assert!(listener.entered.load(Ordering::SeqCst));
}

#[test]
fn background_time_expiring_does_not_block_behind_quiesce_lifecycle_lock() {
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    let dir = tempfile::tempdir().expect("tempdir");
    let handle = make_test_handle(&dir);
    let conv_path = dir.path().join("conversations.sqlite");

    // Open conversations.sqlite via a page save.
    save_thread_page(&handle, "env-bg", "thr-bg", 1, "open");
    let attach = handle
        .attach_socket("env-bg".into(), "sock-bg".into(), 100)
        .expect("attach");
    handle
        .set_active_surface(
            FfiClientSurface::Thread {
                environment_id: "env-bg".into(),
                thread_id: "thr-bg".into(),
            },
            105,
        )
        .expect("surface");
    let frame = serde_json::json!({
        "type": "text_append",
        "threadId": "thr-bg",
        "itemId": "item-bg",
        "offset": 0,
        "text": "open sqlite before quiesce",
        "isFinal": true
    })
    .to_string();
    handle
        .ingest_raw_frame(
            "env-bg".into(),
            "sock-bg".into(),
            attach.attachment_epoch,
            frame,
            110,
        )
        .expect("ingest");
    assert!(wait_until(std::time::Duration::from_secs(2), || {
        let conv = handle.conversation_cache().stats();
        conv.opened
            && conv.open_connections > 0
            && conv.active_transactions == 0
            && conv.committed_writes >= 1
    }));

    // Hold an external SQLite write transaction so a concurrent write blocks inside SQLite,
    // causing quiesce_and_close(1500, ...) to drain for up to 1500ms.
    let blocker = rusqlite::Connection::open(&conv_path).expect("open external sqlite");
    blocker
        .execute_batch("BEGIN IMMEDIATE;")
        .expect("begin immediate");

    let h_writer = Arc::clone(&handle);
    let writer_started = Arc::new(AtomicBool::new(false));
    let ws = Arc::clone(&writer_started);
    let writer_thread = std::thread::spawn(move || {
        ws.store(true, Ordering::Release);
        let cache_gen = h_writer.conversation_cache().generation();
        let _ = h_writer.conversation_cache().write(
            cache_gen,
            goat2_client_ffi::CacheWriteClass::Essential,
            goat2_client_ffi::CacheWriteOp::ReplaceBaseline {
                scope: "env-bg::thr-bg".into(),
                seq: 99,
                payload: b"{\"blocked\":true}".to_vec(),
            },
        );
    });
    while !writer_started.load(Ordering::Acquire) {
        std::thread::yield_now();
    }
    assert!(
        wait_until(Duration::from_secs(2), || {
            handle.conversation_cache().active_transaction_count() > 0
        }),
        "writer thread never entered active SQLite transaction"
    );

    // Start a long-deadline quiesce on Thread A (1500ms) and wait deterministically until it
    // enters `Draining` before firing iOS BGTask expiration on Thread B.
    let (q_tx, q_rx) = mpsc::channel();
    let h_quiesce = Arc::clone(&handle);
    std::thread::spawn(move || {
        let rep = h_quiesce.quiesce_and_close(1_500, 200);
        let _ = q_tx.send(rep);
    });
    assert!(
        wait_until(Duration::from_secs(2), || {
            handle.conversation_cache().phase() == CachePhase::Draining
        }),
        "quiesce_and_close never entered Draining phase"
    );

    // Fire iOS BGTask expiration on Thread B: must NOT stall behind Thread A's 1500ms quiesce!
    let exp_start = Instant::now();
    let exp_res = handle.background_time_expiring(250);
    let exp_elapsed = exp_start.elapsed();

    let _ = blocker.execute_batch("ROLLBACK;");
    let _ = writer_thread.join();
    let _ = q_rx.recv_timeout(Duration::from_secs(5));

    assert!(
        exp_res.is_ok(),
        "background_time_expiring failed: {exp_res:?}"
    );
    assert!(
        exp_elapsed < Duration::from_millis(500),
        "background_time_expiring stalled for {exp_elapsed:?} behind quiesce lifecycle mutex (0xdead10cc risk!)"
    );
}

#[test]
fn ingest_from_tokio_worker_offloads_sqlite_writes_without_stalling_runtime() {
    use std::time::{Duration, Instant};

    let dir = tempfile::tempdir().expect("tempdir");
    let handle = make_test_handle(&dir);
    let conv_path = dir.path().join("conversations.sqlite");
    let shell_path = dir.path().join("shell-store.sqlite");

    // Seed both DBs so WAL files exist.
    let attach = handle
        .attach_socket("env-off".into(), "sock-off".into(), 100)
        .expect("attach");
    handle
        .set_active_surface(
            FfiClientSurface::Thread {
                environment_id: "env-off".into(),
                thread_id: "thr-off".into(),
            },
            105,
        )
        .expect("surface");
    save_thread_page(&handle, "env-off", "thr-off", 1, "seed");
    let seed = serde_json::json!({
        "type": "text_append",
        "threadId": "thr-off",
        "itemId": "item-seed",
        "offset": 0,
        "text": "seed",
        "isFinal": true,
        "title": "Offload Test"
    })
    .to_string();
    handle
        .ingest_raw_frame(
            "env-off".into(),
            "sock-off".into(),
            attach.attachment_epoch,
            seed,
            110,
        )
        .expect("seed ingest");

    // Lock BOTH SQLite databases from external connections so any synchronous write on the Tokio
    // worker thread would stall for at least SQLite's 50ms busy timeout per DB (>= 100ms total).
    let lock_conv = rusqlite::Connection::open(&conv_path).expect("open conv");
    let lock_shell = rusqlite::Connection::open(&shell_path).expect("open shell");
    lock_conv
        .execute_batch("BEGIN IMMEDIATE;")
        .expect("lock conv");
    lock_shell
        .execute_batch("BEGIN IMMEDIATE;")
        .expect("lock shell");

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .expect("tokio rt");

    let h = Arc::clone(&handle);
    let epoch = attach.attachment_epoch;
    let elapsed = rt.block_on(async move {
        let start = Instant::now();
        let frame = serde_json::json!({
            "type": "text_append",
            "threadId": "thr-off",
            "itemId": "item-offloaded",
            "offset": 0,
            "text": "must not block tokio worker",
            "isFinal": true,
            "title": "Offload Updated"
        })
        .to_string();
        h.ingest_raw_frame("env-off".into(), "sock-off".into(), epoch, frame, 120)
            .expect("ingest inside tokio worker");
        start.elapsed()
    });

    let _ = lock_conv.execute_batch("ROLLBACK;");
    let _ = lock_shell.execute_batch("ROLLBACK;");

    assert!(
        elapsed < Duration::from_millis(45),
        "ingest inside Tokio worker blocked for {elapsed:?} instead of offloading SQLite writes!"
    );
    let _ = handle.shutdown(200);
}

#[test]
fn background_quiesce_pumps_close_socket_and_pauses_failback_until_resume() {
    use goat2_client_ffi::supervisor_ffi::{
        FfiSupervisorCommand, FfiSupervisorConnectionKind, FfiSupervisorConnectionStatus,
        FfiSupervisorDrainState, FfiSupervisorHostInput, FfiSupervisorHostRole,
        FfiSupervisorPeerReachability, FfiSupervisorRouteCandidate, FfiSupervisorRouteKind,
        FfiSupervisorRoutePreference,
    };

    let dir = tempfile::tempdir().expect("tempdir");
    let handle = make_test_handle(&dir);

    // Register a host and start a pending dial (`DialSocket`), then calling `quiesce_and_close`
    // must pause failback, transition Supervisor to Background (pausing reconnects & emitting
    // `CloseSocket`), and pump the emitted `CloseSocket` command so none remain unpumped.
    handle
        .supervisor()
        .apply_catalog_snapshot(vec![FfiSupervisorHostInput {
            environment_id: "env-q".into(),
            display_name: "Machine Q".into(),
            role: FfiSupervisorHostRole::Linked,
            connection_kind: FfiSupervisorConnectionKind::Pen,
            is_hub: false,
            enabled: true,
            reachability: FfiSupervisorPeerReachability::Reachable,
            server_version: Some("0.2.0".into()),
            drain_state: FfiSupervisorDrainState::Active,
            route_preference: FfiSupervisorRoutePreference::Auto,
            direct_addresses: vec![],
            last_seen_ms: Some(100),
        }])
        .expect("apply catalog snapshot");
    let dialed = handle
        .supervisor()
        .request_connect(
            "env-q".into(),
            vec![FfiSupervisorRouteCandidate {
                route_id: "r1".into(),
                route_kind: FfiSupervisorRouteKind::PenRelay,
                endpoint: "wss://relay.goat.si".into(),
                rtt_estimate_ms: Some(50),
            }],
            105,
        )
        .expect("request connect");
    assert_eq!(dialed.len(), 1);
    let cmds = handle
        .pump_supervisor_commands(105)
        .expect("pump initial dial");
    assert!(
        cmds.iter()
            .any(|c| matches!(c, FfiSupervisorCommand::DialSocket { .. })),
        "expected pending dial before background quiesce: {cmds:?}"
    );

    assert!(!handle.pen_transport().is_failback_paused());
    let q = handle.quiesce_and_close(20, 200).expect("quiesce");
    assert!(q.safe_to_suspend);
    assert!(
        handle.pen_transport().is_failback_paused(),
        "background quiesce must pause Pen failback loops"
    );
    assert_eq!(
        handle
            .supervisor()
            .connection_status("env-q".into())
            .expect("status"),
        FfiSupervisorConnectionStatus::Suspended,
        "background quiesce must suspend supervisor reconnect loops"
    );

    // CloseSocket emitted by Background transition must ALREADY have been pumped during quiesce.
    let leftover = handle.supervisor().take_commands().expect("take commands");
    assert!(
        !leftover
            .iter()
            .any(|c| matches!(c, FfiSupervisorCommand::CloseSocket { .. })),
        "CloseSocket commands must be pumped during background quiesce, found leftover: {leftover:?}"
    );

    // Resuming foreground writes must unpause failback.
    let _ = handle.resume_writes(300).expect("resume_writes");
    assert!(
        !handle.pen_transport().is_failback_paused(),
        "resume_writes must unpause Pen failback loops"
    );
}

#[test]
fn reentrant_shutdown_from_wake_listener_during_shutdown_does_not_deadlock() {
    use std::sync::mpsc;
    use std::time::Duration;

    struct ReentrantWakeShutdown {
        handle: Arc<NativeClientHandle>,
        entered: AtomicBool,
    }
    impl NativeClientWakeListener for ReentrantWakeShutdown {
        fn on_native_changes_available(
            &self,
            _signal: FfiNativeWakeSignal,
        ) -> Result<(), FfiNativeListenerError> {
            if !self.entered.swap(true, Ordering::SeqCst) {
                let _ = self.handle.shutdown(999);
            }
            Ok(())
        }
    }

    let dir = tempfile::tempdir().expect("tempdir");
    let handle = make_test_handle(&dir);
    let listener = Arc::new(ReentrantWakeShutdown {
        handle: Arc::clone(&handle),
        entered: AtomicBool::new(false),
    });
    let _sub = handle
        .subscribe_wake(Arc::clone(&listener) as Arc<dyn NativeClientWakeListener>)
        .expect("subscribe wake");

    // Open a managed socket to a non-responding local TCP port so `handle.shutdown()` ->
    // `pen.shutdown()` fires `InternalPenSocketBridge::on_close` -> `deliver_wake` synchronously.
    let tcp = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = tcp.local_addr().expect("addr");
    let keys = goat2_client_ffi::pen_new_identity().expect("keys");
    let remote = goat2_client_ffi::pen_new_identity().expect("remote");
    let mut cfg = default_native_client_config(
        dir.path()
            .join("reent_pen.sqlite")
            .to_string_lossy()
            .into_owned(),
    );
    cfg.pen_transport.allow_loopback_direct = true;
    cfg.pen_transport.enforce_relay_allowlist = false;
    let handle2 = NativeClientHandle::new(cfg).expect("handle2");
    let listener2 = Arc::new(ReentrantWakeShutdown {
        handle: Arc::clone(&handle2),
        entered: AtomicBool::new(false),
    });
    let _sub2 = handle2
        .subscribe_wake(Arc::clone(&listener2) as Arc<dyn NativeClientWakeListener>)
        .expect("subscribe wake2");
    handle2
        .open_managed_socket(
            "env-reent-pen".into(),
            goat2_client_ffi::PenOpenOptions {
                socket_id: "sock-reent-pen".into(),
                generation: 1,
                node_id: remote.node_id,
                remote_noise_pub_b64: remote.noise_pub_b64,
                local_noise_key_b64: keys.noise_key_b64,
                local_sign_key_b64: keys.sign_key_b64,
                relays: vec![format!("http://{addr}")],
                fallback_relays: Vec::new(),
                direct: Vec::new(),
                service: "goat2".into(),
                ws_path: "/ws".into(),
                timeout_ms: 10_000,
            },
            100,
        )
        .expect("open_managed_socket");

    let (tx, rx) = mpsc::channel();
    let h2 = Arc::clone(&handle2);
    std::thread::spawn(move || {
        let res = h2.shutdown(900);
        let _ = tx.send(res);
    });
    let res = rx
        .recv_timeout(Duration::from_secs(3))
        .expect("reentrant shutdown from wake callback during pen.shutdown() must NOT deadlock");
    assert!(res.is_ok());
    assert!(listener2.entered.load(Ordering::SeqCst));
    drop(tcp);
}

#[test]
fn reentrant_resume_during_quiesce_returns_unsafe_and_preserves_resumed_state() {
    use goat2_client_ffi::supervisor_ffi::{
        FfiSupervisorChangeSignal, FfiSupervisorListenerError, SupervisorChangeListener,
    };

    struct ResumeOnceListener {
        handle: Arc<NativeClientHandle>,
        fired: AtomicBool,
    }
    impl SupervisorChangeListener for ResumeOnceListener {
        fn on_changes_available(
            &self,
            _signal: FfiSupervisorChangeSignal,
        ) -> Result<(), FfiSupervisorListenerError> {
            if !self.fired.swap(true, Ordering::SeqCst) {
                let _ = self.handle.resume_writes(30);
            }
            Ok(())
        }
    }

    let dir = tempfile::tempdir().expect("tempdir");
    let handle = make_test_handle(&dir);
    let _ = handle.attach_socket("env-r".into(), "sock-r".into(), 10);
    let _ = handle.supervisor().drain_events(0);

    let listener = Arc::new(ResumeOnceListener {
        handle: Arc::clone(&handle),
        fired: AtomicBool::new(false),
    });
    let _sub = handle
        .supervisor()
        .subscribe(Arc::clone(&listener) as Arc<dyn SupervisorChangeListener>)
        .expect("subscribe");

    let q = handle.quiesce_and_close(20, 20).expect("quiesce");
    assert!(listener.fired.load(Ordering::SeqCst));
    assert!(
        !q.safe_to_suspend,
        "quiesce superseded by re-entrant resume_writes must NEVER return safe_to_suspend=true: {q:?}"
    );
    assert!(
        !handle.pen_transport().is_failback_paused(),
        "re-entrant resume_writes must leave failback unpaused"
    );
    assert!(
        matches!(
            handle.conversation_cache().phase(),
            CachePhase::Active | CachePhase::Resuming
        ),
        "conversations cache must remain active/resuming after re-entrant resume"
    );
    assert!(
        matches!(
            handle.shell_cache().phase(),
            CachePhase::Active | CachePhase::Resuming
        ),
        "shell cache must remain active/resuming after re-entrant resume"
    );
}

#[test]
fn background_time_expiring_with_long_busy_timeout_bounds_wait_and_returns_unsafe() {
    use std::time::{Duration, Instant};

    let dir = tempfile::tempdir().expect("tempdir");
    let conv_path = dir.path().join("conversations.sqlite");
    let mut cfg = default_native_client_config(conv_path.to_string_lossy().into_owned());
    cfg.conversation_cache = default_conversation_cache_config();
    cfg.conversation_cache.busy_timeout_ms = 1_000;
    cfg.shell_cache = default_cache_shell_config();
    let handle = NativeClientHandle::new(cfg).expect("handle");

    let attach = handle
        .attach_socket("env-bt".into(), "sock-bt".into(), 100)
        .expect("attach");
    handle
        .set_active_surface(
            FfiClientSurface::Thread {
                environment_id: "env-bt".into(),
                thread_id: "thr-bt".into(),
            },
            105,
        )
        .expect("surface");
    save_thread_page(&handle, "env-bt", "thr-bt", 1, "seed");
    let seed = serde_json::json!({
        "type": "text_append",
        "threadId": "thr-bt",
        "itemId": "item-bt",
        "offset": 0,
        "text": "seed",
        "isFinal": true
    })
    .to_string();
    handle
        .ingest_raw_frame(
            "env-bt".into(),
            "sock-bt".into(),
            attach.attachment_epoch,
            seed,
            110,
        )
        .expect("seed");

    let blocker = rusqlite::Connection::open(&conv_path).expect("open external sqlite");
    blocker
        .execute_batch("BEGIN IMMEDIATE;")
        .expect("lock conv");

    let h_writer = Arc::clone(&handle);
    let writer = std::thread::spawn(move || {
        let g = h_writer.conversation_cache().generation();
        let _ = h_writer.conversation_cache().write(
            g,
            goat2_client_ffi::CacheWriteClass::Essential,
            goat2_client_ffi::CacheWriteOp::ReplaceBaseline {
                scope: "env-bt::thr-bt".into(),
                seq: 7,
                payload: b"{\"stuck\":true}".to_vec(),
            },
        );
    });
    assert!(
        wait_conversation_write_stuck(&handle),
        "writer never entered active transaction"
    );

    let start = Instant::now();
    let rep = handle
        .background_time_expiring(200)
        .expect("background_time_expiring");
    let elapsed = start.elapsed();

    let _ = blocker.execute_batch("ROLLBACK;");
    let _ = writer.join();

    assert!(
        elapsed < Duration::from_millis(350),
        "background_time_expiring must bound wait instead of blocking for 1000ms busy_timeout (took {elapsed:?})"
    );
    assert!(
        !rep.safe_to_suspend,
        "unfinished drain under external SQLite lock must honestly return safe_to_suspend=false"
    );
}

/// SN-R1: a saved thread page must survive live streaming into the same visible thread, so the
/// next cold open can show it before the network answers.
#[test]
fn streaming_text_append_never_overwrites_saved_thread_page() {
    let dir = tempfile::tempdir().expect("tempdir");
    let env_id = "env-page".to_owned();
    let thread_id = "thr-page".to_owned();
    let handle = make_test_handle(&dir);
    let saved_page = save_thread_page(&handle, &env_id, &thread_id, 42, "saved answer");

    let epoch = handle
        .attach_socket(env_id.clone(), "sock-page".into(), 100)
        .expect("attach")
        .attachment_epoch;
    handle
        .set_active_surface(
            FfiClientSurface::Thread {
                environment_id: env_id.clone(),
                thread_id: thread_id.clone(),
            },
            105,
        )
        .expect("focus thread");
    let _ = handle.drain_changes(0).expect("drain setup");

    for (offset, text, is_final, now_ms) in [
        (0, "live ", false, 110),
        (5, "reply", false, 120),
        (10, "", true, 130),
    ] {
        let frame = serde_json::json!({
            "type": "text_append",
            "threadId": thread_id,
            "itemId": "m-43",
            "offset": offset,
            "text": text,
            "isFinal": is_final
        })
        .to_string();
        handle
            .ingest_raw_frame(env_id.clone(), "sock-page".into(), epoch, frame, now_ms)
            .expect("stream text_append");
    }

    // The live path still delivers every streamed character to the visible thread.
    handle.flush_coalesced(300).expect("flush");
    let streamed: String = handle
        .drain_changes(0)
        .expect("drain stream")
        .changes
        .iter()
        .filter_map(|change| match change {
            FfiNativeClientChange::VisibleThreadDelta { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(streamed, "live reply");

    // Finish all background writes, close the database, then open it again as a cold start does.
    let quiesced = handle.quiesce_and_close(4_000, 400).expect("quiesce");
    assert!(quiesced.safe_to_suspend, "{quiesced:?}");
    let _ = handle.shutdown(410).expect("shutdown");
    drop(handle);

    let reopened = make_test_handle(&dir);
    assert_stored_thread_page(&reopened, &env_id, &thread_id, 42, &saved_page);
    let _ = reopened.shutdown(500);
}

#[test]
fn delayed_offloaded_writes_never_regress_newer_saved_page_or_card() {
    use std::time::Duration;

    let dir = tempfile::tempdir().expect("tempdir");
    let mut cfg = default_native_client_config(
        dir.path()
            .join("conversations.sqlite")
            .to_string_lossy()
            .into_owned(),
    );
    cfg.conversation_cache = default_conversation_cache_config();
    cfg.shell_cache = default_cache_shell_config();
    // Long enough for the offloaded card write to still be pending when the newer writes arrive.
    cfg.shell_cache.busy_timeout_ms = 1_000;
    let handle = NativeClientHandle::new(cfg).expect("handle");

    let epoch = handle
        .attach_socket("env-ord".into(), "sock-ord".into(), 100)
        .expect("attach")
        .attachment_epoch;
    handle
        .set_active_surface(
            FfiClientSurface::Thread {
                environment_id: "env-ord".into(),
                thread_id: "thr-ord".into(),
            },
            105,
        )
        .expect("surface");
    let frame = |offset: u64, text: &str, title: &str| {
        serde_json::json!({
            "type": "text_append",
            "threadId": "thr-ord",
            "itemId": "item-ord",
            "offset": offset,
            "text": text,
            "isFinal": true,
            "title": title
        })
        .to_string()
    };

    // Seed so both SQLite DBs exist.
    save_thread_page(&handle, "env-ord", "thr-ord", 1, "page v1");
    handle
        .ingest_raw_frame(
            "env-ord".into(),
            "sock-ord".into(),
            epoch,
            frame(0, "v1", "v1"),
            110,
        )
        .expect("seed frame");
    assert!(
        wait_both_pools_committed(&handle, 1, 1),
        "seed writes must initialize both SQLite files before external lock"
    );

    // Lock shell-store.sqlite so the offloaded card write from Tokio is held inside SQLite.
    let lock_shell =
        rusqlite::Connection::open(dir.path().join("shell-store.sqlite")).expect("open shell");
    lock_shell
        .execute_batch("BEGIN IMMEDIATE;")
        .expect("lock shell");
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .expect("rt");
    let h = Arc::clone(&handle);
    let stale = frame(2, "v2-stale", "v2");
    rt.block_on(async move {
        h.ingest_raw_frame("env-ord".into(), "sock-ord".into(), epoch, stale, 120)
            .expect("tokio frame");
    });
    assert!(
        wait_until(Duration::from_secs(2), || {
            handle.shell_cache().active_transaction_count() > 0
        }),
        "offloaded card write never entered the blocked shell SQLite transaction"
    );

    // While it is held, save a newer page and ingest a newer frame.
    let newest_page = save_thread_page(&handle, "env-ord", "thr-ord", 3, "page v3-newest");
    handle
        .ingest_raw_frame(
            "env-ord".into(),
            "sock-ord".into(),
            epoch,
            frame(10, "v3-newest", "v3"),
            130,
        )
        .expect("newer frame");

    // Release the lock, drain every offloaded write in order, then read back.
    lock_shell.execute_batch("ROLLBACK;").expect("unlock shell");
    let drained = handle.quiesce_and_close(8_000, 140).expect("drain writes");
    assert!(drained.safe_to_suspend, "{drained:?}");
    let _ = handle.resume_writes(150).expect("resume after drain");

    assert_stored_thread_page(&handle, "env-ord", "thr-ord", 3, &newest_page);
    let shell = handle.shell_cache();
    let card = shell
        .cards_get(
            shell.generation(),
            goat2_client_ffi::CacheReadClass::Required,
            "env-ord".into(),
            "thr-ord".into(),
        )
        .expect("load card")
        .expect("card present");
    assert_eq!(
        card.title, "v3",
        "the delayed offloaded card write must land before the newer one"
    );
    let _ = handle.shutdown(200);
}

#[test]
fn background_time_expiring_during_blocked_shutdown_reports_unsafe_until_closed() {
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    let dir = tempfile::tempdir().expect("tempdir");
    let conv_path = dir.path().join("conversations.sqlite");
    let mut cfg = default_native_client_config(conv_path.to_string_lossy().into_owned());
    cfg.conversation_cache = default_conversation_cache_config();
    cfg.conversation_cache.busy_timeout_ms = 1_000;
    cfg.shell_cache = default_cache_shell_config();
    let handle = NativeClientHandle::new(cfg).expect("handle");

    let attach = handle
        .attach_socket("env-sd".into(), "sock-sd".into(), 100)
        .expect("attach");
    handle
        .set_active_surface(
            FfiClientSurface::Thread {
                environment_id: "env-sd".into(),
                thread_id: "thr-sd".into(),
            },
            105,
        )
        .expect("surface");
    save_thread_page(&handle, "env-sd", "thr-sd", 1, "seed");
    let seed = serde_json::json!({
        "type": "text_append",
        "threadId": "thr-sd",
        "itemId": "item-sd",
        "offset": 0,
        "text": "seed",
        "isFinal": true
    })
    .to_string();
    handle
        .ingest_raw_frame(
            "env-sd".into(),
            "sock-sd".into(),
            attach.attachment_epoch,
            seed,
            110,
        )
        .expect("seed");

    let blocker = rusqlite::Connection::open(&conv_path).expect("open external sqlite");
    blocker
        .execute_batch("BEGIN IMMEDIATE;")
        .expect("lock conv");

    let h_writer = Arc::clone(&handle);
    let writer = std::thread::spawn(move || {
        let g = h_writer.conversation_cache().generation();
        let _ = h_writer.conversation_cache().write(
            g,
            goat2_client_ffi::CacheWriteClass::Essential,
            goat2_client_ffi::CacheWriteOp::ReplaceBaseline {
                scope: "env-sd::thr-sd".into(),
                seq: 11,
                payload: b"{\"blocking_shutdown\":true}".to_vec(),
            },
        );
    });
    assert!(
        wait_conversation_write_stuck(&handle),
        "writer never entered active transaction before shutdown"
    );

    let (sd_tx, sd_rx) = mpsc::channel();
    let h_sd = Arc::clone(&handle);
    std::thread::spawn(move || {
        let _ = sd_tx.send(h_sd.shutdown(200));
    });
    assert!(
        wait_until(Duration::from_secs(2), || {
            handle.conversation_cache().phase() == CachePhase::Closed
        }),
        "conversation_cache never transitioned to Closed during shutdown"
    );

    let exp_start = Instant::now();
    let exp = handle
        .background_time_expiring(250)
        .expect("background_time_expiring");
    let exp_elapsed = exp_start.elapsed();

    let _ = blocker.execute_batch("ROLLBACK;");
    let _ = writer.join();
    let _ = sd_rx.recv_timeout(Duration::from_secs(5));

    assert!(
        exp_elapsed < Duration::from_millis(350),
        "background_time_expiring during blocked shutdown took too long: {exp_elapsed:?}"
    );
    assert!(
        !exp.safe_to_suspend,
        "background_time_expiring while shutdown still drains blocked SQLite MUST NOT return safe_to_suspend=true: {exp:?}"
    );
    assert!(
        exp.total_open_connections_after > 0 || exp.total_active_transactions_after > 0,
        "open/active SQLite state must remain observable during shutdown drain: {exp:?}"
    );
}

#[test]
fn background_time_expiring_does_not_block_behind_first_open_under_exclusive_lock() {
    use std::time::{Duration, Instant};

    let dir = tempfile::tempdir().expect("tempdir");
    let conv_path = dir.path().join("conversations.sqlite");
    // Pre-create and hold BEGIN EXCLUSIVE before NativeClientHandle ever opens the file.
    let blocker = rusqlite::Connection::open(&conv_path).expect("open external sqlite");
    blocker
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS prelock (id INTEGER PRIMARY KEY); BEGIN EXCLUSIVE;",
        )
        .expect("begin exclusive");

    let mut cfg = default_native_client_config(conv_path.to_string_lossy().into_owned());
    cfg.conversation_cache = default_conversation_cache_config();
    cfg.conversation_cache.busy_timeout_ms = 1_000;
    cfg.shell_cache = default_cache_shell_config();
    let handle = NativeClientHandle::new(cfg).expect("handle");

    let h_writer = Arc::clone(&handle);
    let writer = std::thread::spawn(move || {
        let g = h_writer.conversation_cache().generation();
        let _ = h_writer.conversation_cache().write(
            g,
            goat2_client_ffi::CacheWriteClass::Essential,
            goat2_client_ffi::CacheWriteOp::ReplaceBaseline {
                scope: "env-ex::thr-ex".into(),
                seq: 1,
                payload: b"{\"open_blocked\":true}".to_vec(),
            },
        );
    });

    // Wait deterministically until cache_for() increments opening_count and enters ClientCache::open.
    assert!(
        wait_until(Duration::from_secs(2), || {
            handle.conversation_cache().open_connection_count() > 0
        }),
        "writer never entered blocked ClientCache::open"
    );

    let exp_start = Instant::now();
    let exp = handle
        .background_time_expiring(250)
        .expect("background_time_expiring");
    let exp_elapsed = exp_start.elapsed();

    let _ = blocker.execute_batch("ROLLBACK;");
    let _ = writer.join();

    assert!(
        exp_elapsed < Duration::from_millis(350),
        "background_time_expiring must NOT block behind first ClientCache::open busy_timeout (took {exp_elapsed:?})"
    );
    assert!(
        !exp.safe_to_suspend,
        "in-flight SQLite open must keep safe_to_suspend=false: {exp:?}"
    );
    let _ = handle.shutdown(300);
}

#[test]
fn quiesce_shares_single_deadline_across_shell_writer_and_pool_drain() {
    use std::time::{Duration, Instant};

    let dir = tempfile::tempdir().expect("tempdir");
    let conv_path = dir.path().join("conversations.sqlite");
    let shell_path = dir.path().join("shell-store.sqlite");
    let mut cfg = default_native_client_config(conv_path.to_string_lossy().into_owned());
    cfg.conversation_cache = default_conversation_cache_config();
    cfg.shell_cache = default_cache_shell_config();
    cfg.shell_cache.busy_timeout_ms = 1_000;
    let handle = NativeClientHandle::new(cfg).expect("handle");

    let attach = handle
        .attach_socket("env-dl".into(), "sock-dl".into(), 100)
        .expect("attach");
    handle
        .set_active_surface(
            FfiClientSurface::Thread {
                environment_id: "env-dl".into(),
                thread_id: "thr-dl".into(),
            },
            105,
        )
        .expect("surface");
    save_thread_page(&handle, "env-dl", "thr-dl", 1, "seed");
    let seed = serde_json::json!({
        "type": "text_append",
        "threadId": "thr-dl",
        "itemId": "item-dl",
        "offset": 0,
        "text": "seed",
        "isFinal": true,
        "title": "seed"
    })
    .to_string();
    handle
        .ingest_raw_frame(
            "env-dl".into(),
            "sock-dl".into(),
            attach.attachment_epoch,
            seed,
            110,
        )
        .expect("seed");
    assert!(
        wait_both_pools_committed(&handle, 1, 1),
        "seed writes must initialize both SQLite files before external lock"
    );

    let lock_shell = rusqlite::Connection::open(&shell_path).expect("open shell");
    lock_shell
        .execute_batch("BEGIN IMMEDIATE;")
        .expect("lock shell");

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .expect("rt");
    let h = Arc::clone(&handle);
    let epoch = attach.attachment_epoch;
    rt.block_on(async move {
        let f2 = serde_json::json!({
            "type": "text_append",
            "threadId": "thr-dl",
            "itemId": "item-dl",
            "offset": 4,
            "text": "blocked-worker",
            "isFinal": true,
            "title": "blocked-worker"
        })
        .to_string();
        h.ingest_raw_frame("env-dl".into(), "sock-dl".into(), epoch, f2, 120)
            .expect("tokio ingest");
    });

    // Wait deterministically until the offloaded shell writer enters the blocked shell SQLite tx.
    assert!(
        wait_until(Duration::from_secs(2), || {
            handle.shell_cache().active_transaction_count() > 0
        }),
        "offloaded shell writer never entered blocked shell SQLite transaction"
    );

    let start = Instant::now();
    let rep = handle.quiesce_and_close(150, 200).expect("quiesce");
    let elapsed = start.elapsed();

    let _ = lock_shell.execute_batch("ROLLBACK;");
    assert!(
        elapsed < Duration::from_millis(300),
        "quiesce(150) must share ONE deadline across shell writer + pool drains (took {elapsed:?}, expected ~200ms not 350ms+)"
    );
    assert!(
        !rep.safe_to_suspend,
        "unfinished blocked worker drain must return safe_to_suspend=false"
    );
    let _ = handle.shutdown(300);
}

#[test]
fn reentrant_resume_during_shutdown_never_resurrects_supervisor_or_failback() {
    use goat2_client_ffi::supervisor_ffi::{
        FfiSupervisorChangeSignal, FfiSupervisorCommand, FfiSupervisorListenerError,
        SupervisorChangeListener,
    };

    struct ResumeDuringShutdownListener {
        handle: Arc<NativeClientHandle>,
        fired: AtomicBool,
    }
    impl SupervisorChangeListener for ResumeDuringShutdownListener {
        fn on_changes_available(
            &self,
            _signal: FfiSupervisorChangeSignal,
        ) -> Result<(), FfiSupervisorListenerError> {
            if !self.fired.swap(true, Ordering::SeqCst) {
                let _ = self.handle.resume_writes(300);
            }
            Ok(())
        }
    }

    let dir = tempfile::tempdir().expect("tempdir");
    let handle = make_test_handle(&dir);
    let _ = handle.attach_socket("env-rs".into(), "sock-rs".into(), 10);
    let _ = handle.supervisor().drain_events(0);
    let _ = handle.supervisor().take_commands();

    let listener = Arc::new(ResumeDuringShutdownListener {
        handle: Arc::clone(&handle),
        fired: AtomicBool::new(false),
    });
    let _sub = handle
        .supervisor()
        .subscribe(Arc::clone(&listener) as Arc<dyn SupervisorChangeListener>)
        .expect("subscribe");

    let _ = handle.shutdown(200).expect("shutdown");
    assert!(listener.fired.load(Ordering::SeqCst));
    assert_eq!(handle.conversation_cache().phase(), CachePhase::Closed);
    assert_eq!(handle.shell_cache().phase(), CachePhase::Closed);
    assert!(
        handle.pen_transport().is_failback_paused(),
        "re-entrant resume_writes during shutdown must NOT unpause Pen failback"
    );
    let cmds = handle.supervisor().take_commands().expect("take commands");
    assert!(
        !cmds
            .iter()
            .any(|c| matches!(c, FfiSupervisorCommand::UnfreezeSubscriptions)),
        "re-entrant resume_writes during shutdown must NOT emit UnfreezeSubscriptions: {cmds:?}"
    );
}

#[test]
fn background_time_expiring_does_not_block_behind_shell_first_open_under_exclusive_lock() {
    use std::time::{Duration, Instant};

    let dir = tempfile::tempdir().expect("tempdir");
    let conv_path = dir.path().join("conversations.sqlite");
    let shell_path = dir.path().join("shell-store.sqlite");
    let blocker = rusqlite::Connection::open(&shell_path).expect("open external shell");
    blocker
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS prelock (id INTEGER PRIMARY KEY); BEGIN EXCLUSIVE;",
        )
        .expect("begin exclusive");

    let mut cfg = default_native_client_config(conv_path.to_string_lossy().into_owned());
    cfg.conversation_cache = default_conversation_cache_config();
    cfg.shell_cache = default_cache_shell_config();
    cfg.shell_cache.busy_timeout_ms = 1_000;
    let handle = NativeClientHandle::new(cfg).expect("handle");

    let h_writer = Arc::clone(&handle);
    let writer = std::thread::spawn(move || {
        let g = h_writer.shell_cache().generation();
        let _ = h_writer.shell_cache().cards_delete(
            g,
            goat2_client_ffi::CacheWriteClass::Essential,
            "env-shell".into(),
            "missing-card".into(),
        );
    });
    // Wait deterministically until CountedSiblingConn::open opens the writer FD under BEGIN EXCLUSIVE.
    assert!(
        wait_until(Duration::from_secs(2), || {
            handle.shell_cache().open_connection_count() > 0
        }),
        "shell writer never entered blocked CountedSiblingConn::open"
    );

    let start = Instant::now();
    let rep = handle
        .background_time_expiring(250)
        .expect("background_time_expiring");
    let elapsed = start.elapsed();

    let _ = blocker.execute_batch("ROLLBACK;");
    let _ = writer.join();

    assert!(
        elapsed < Duration::from_millis(300),
        "background_time_expiring must NOT block behind shell writer open busy_timeout (took {elapsed:?})"
    );
    assert!(
        !rep.safe_to_suspend,
        "timed-out shell open drain must conservatively return safe_to_suspend=false: {rep:?}"
    );
    assert_eq!(rep.shell_store.phase, CachePhase::Draining);
    let _ = handle.shutdown(300);
}

#[test]
fn background_time_expiring_does_not_block_behind_conversation_reopen_under_exclusive_lock() {
    use std::time::{Duration, Instant};

    let dir = tempfile::tempdir().expect("tempdir");
    let conv_path = dir.path().join("conversations.sqlite");
    let mut cfg = default_native_client_config(conv_path.to_string_lossy().into_owned());
    cfg.conversation_cache = default_conversation_cache_config();
    cfg.conversation_cache.busy_timeout_ms = 1_000;
    cfg.shell_cache = default_cache_shell_config();
    let handle = NativeClientHandle::new(cfg).expect("handle");

    // Seed conversations.sqlite, quiesce to close all handles, then resume so next write triggers
    // a core-mutex writer reopen inside goat2-client-cache.
    let g1 = handle.conversation_cache().generation();
    handle
        .conversation_cache()
        .write(
            g1,
            goat2_client_ffi::CacheWriteClass::Essential,
            goat2_client_ffi::CacheWriteOp::ReplaceBaseline {
                scope: "env-reopen::thr".into(),
                seq: 1,
                payload: b"{\"v\":1}".to_vec(),
            },
        )
        .expect("seed write");
    let q = handle.quiesce_and_close(200, 150).expect("quiesce");
    assert!(q.safe_to_suspend);
    let _ = handle.resume_writes(200).expect("resume");

    let blocker = rusqlite::Connection::open(&conv_path).expect("open external conv");
    blocker
        .execute_batch("PRAGMA locking_mode = EXCLUSIVE; BEGIN EXCLUSIVE;")
        .expect("begin exclusive");

    let h_writer = Arc::clone(&handle);
    let writer = std::thread::spawn(move || {
        let g = h_writer.conversation_cache().generation();
        let _ = h_writer.conversation_cache().write(
            g,
            goat2_client_ffi::CacheWriteClass::Essential,
            goat2_client_ffi::CacheWriteOp::ReplaceBaseline {
                scope: "env-reopen::thr".into(),
                seq: 2,
                payload: b"{\"v\":2}".to_vec(),
            },
        );
    });
    assert!(
        wait_until(Duration::from_secs(2), || {
            handle.conversation_cache().open_connection_count() > 0
        }),
        "conversation reopen writer never opened FD under BEGIN EXCLUSIVE"
    );

    let start = Instant::now();
    let rep = handle
        .background_time_expiring(250)
        .expect("background_time_expiring");
    let elapsed = start.elapsed();

    let _ = blocker.execute_batch("ROLLBACK;");
    drop(blocker);
    let _ = writer.join();

    assert!(
        elapsed < Duration::from_millis(300),
        "background_time_expiring must NOT block behind conversation reopen busy_timeout (took {elapsed:?})"
    );
    assert!(
        !rep.safe_to_suspend,
        "timed-out conversation reopen drain must conservatively return safe_to_suspend=false: {rep:?}"
    );
    assert_eq!(rep.conversations.phase, CachePhase::Draining);
    let _ = handle.shutdown(300);
}

#[test]
fn background_time_expiring_recovers_to_safe_after_initial_open_during_shutdown_finishes() {
    use std::time::Duration;

    let dir = tempfile::tempdir().expect("tempdir");
    let conv_path = dir.path().join("conversations.sqlite");
    let blocker = rusqlite::Connection::open(&conv_path).expect("open external sqlite");
    blocker
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS prelock (id INTEGER PRIMARY KEY); BEGIN EXCLUSIVE;",
        )
        .expect("begin exclusive");

    let mut cfg = default_native_client_config(conv_path.to_string_lossy().into_owned());
    cfg.conversation_cache = default_conversation_cache_config();
    cfg.conversation_cache.busy_timeout_ms = 1_000;
    cfg.shell_cache = default_cache_shell_config();
    let handle = NativeClientHandle::new(cfg).expect("handle");

    let h_writer = Arc::clone(&handle);
    let writer = std::thread::spawn(move || {
        let g = h_writer.conversation_cache().generation();
        let _ = h_writer.conversation_cache().write(
            g,
            goat2_client_ffi::CacheWriteClass::Essential,
            goat2_client_ffi::CacheWriteOp::ReplaceBaseline {
                scope: "env-sd2::thr".into(),
                seq: 1,
                payload: b"{\"v\":1}".to_vec(),
            },
        );
    });
    assert!(
        wait_until(Duration::from_secs(2), || {
            handle.conversation_cache().open_connection_count() > 0
        }),
        "writer never entered blocked initial open before shutdown"
    );

    // Shutdown while initial open is blocked returns unsafe (`opening_count == 1`).
    let sd = handle.shutdown(200).expect("shutdown");
    assert!(!sd.safe_to_suspend);

    // Release external lock and join writer so its extra handle closes cleanly.
    let _ = blocker.execute_batch("ROLLBACK;");
    drop(blocker);
    let _ = writer.join();

    // A fresh expiration now sees Closed/Closed with 0 open connections & 0 tx and recovers to safe.
    let exp = handle
        .background_time_expiring(300)
        .expect("background_time_expiring after shutdown completes");
    assert!(
        exp.safe_to_suspend,
        "after blocked initial open closes post-shutdown, fresh expiration must return safe_to_suspend=true: {exp:?}"
    );
    assert_eq!(exp.conversations.phase, CachePhase::Closed);
    assert_eq!(exp.shell_store.phase, CachePhase::Closed);
    assert_eq!(exp.total_open_connections_after, 0);
    assert_eq!(exp.total_active_transactions_after, 0);
}

#[test]
fn background_time_expiring_ignores_concurrent_phase_and_preceding_resign_under_exclusive_lock() {
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    // Part A: Shell first open blocked under BEGIN EXCLUSIVE + concurrent `shell_cache().phase()`
    // AND preceding `will_resign_active()` — expiration must still return in ~50ms (< 300ms)!
    {
        let dir = tempfile::tempdir().expect("tempdir");
        let conv_path = dir.path().join("conversations.sqlite");
        let shell_path = dir.path().join("shell-store.sqlite");
        let blocker = rusqlite::Connection::open(&shell_path).expect("open shell");
        blocker
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS prelock (id INTEGER PRIMARY KEY); BEGIN EXCLUSIVE;",
            )
            .expect("begin exclusive");

        let mut cfg = default_native_client_config(conv_path.to_string_lossy().into_owned());
        cfg.conversation_cache = default_conversation_cache_config();
        cfg.shell_cache = default_cache_shell_config();
        cfg.shell_cache.busy_timeout_ms = 1_000;
        let handle = NativeClientHandle::new(cfg).expect("handle");

        let h_writer = Arc::clone(&handle);
        let writer = std::thread::spawn(move || {
            let g = h_writer.shell_cache().generation();
            let _ = h_writer.shell_cache().cards_delete(
                g,
                goat2_client_ffi::CacheWriteClass::Essential,
                "env-r4".into(),
                "missing".into(),
            );
        });
        assert!(
            wait_until(Duration::from_secs(2), || {
                handle.shell_cache().open_connection_count() > 0
            }),
            "shell writer never entered blocked CountedSiblingConn::open"
        );

        // Preceding `will_resign_active` AND concurrent `phase()` must NOT hold facade or
        // lifecycle mutexes across the blocked core open!
        let (resign_tx, resign_rx) = mpsc::channel();
        let h_resign = Arc::clone(&handle);
        let resign_t = std::thread::spawn(move || {
            let _ = resign_tx.send(());
            let _ = h_resign.will_resign_active(210);
        });
        let (phase_tx, phase_rx) = mpsc::channel();
        let h_phase = Arc::clone(&handle);
        let phase_t = std::thread::spawn(move || {
            let _ = phase_tx.send(());
            let _ = h_phase.shell_cache().phase();
        });
        resign_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("resign thread started");
        phase_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("phase thread started");
        for _ in 0..64 {
            std::thread::yield_now();
        }

        let start = Instant::now();
        let rep = handle
            .background_time_expiring(250)
            .expect("background_time_expiring");
        let elapsed = start.elapsed();

        let _ = blocker.execute_batch("ROLLBACK;");
        drop(blocker);
        let _ = writer.join();
        let _ = resign_t.join();
        let _ = phase_t.join();

        assert!(
            elapsed < Duration::from_millis(300),
            "shell concurrent phase()+will_resign_active() stalled expiration for {elapsed:?}!"
        );
        assert!(!rep.safe_to_suspend);
        assert_eq!(rep.shell_store.phase, CachePhase::Draining);
        let _ = handle.shutdown(300);
    }

    // Part B: Conversation reopen blocked under BEGIN EXCLUSIVE + concurrent `conversation_cache().phase()`
    // AND preceding `will_resign_active()` — expiration must still return in ~50ms (< 300ms)!
    {
        let dir = tempfile::tempdir().expect("tempdir");
        let conv_path = dir.path().join("conversations.sqlite");
        let mut cfg = default_native_client_config(conv_path.to_string_lossy().into_owned());
        cfg.conversation_cache = default_conversation_cache_config();
        cfg.conversation_cache.busy_timeout_ms = 1_000;
        cfg.shell_cache = default_cache_shell_config();
        let handle = NativeClientHandle::new(cfg).expect("handle");

        let g1 = handle.conversation_cache().generation();
        handle
            .conversation_cache()
            .write(
                g1,
                goat2_client_ffi::CacheWriteClass::Essential,
                goat2_client_ffi::CacheWriteOp::ReplaceBaseline {
                    scope: "env-r4c::thr".into(),
                    seq: 1,
                    payload: b"{\"v\":1}".to_vec(),
                },
            )
            .expect("seed");
        assert!(
            handle
                .quiesce_and_close(200, 150)
                .expect("q")
                .safe_to_suspend
        );
        let _ = handle.resume_writes(200).expect("resume");

        let blocker = rusqlite::Connection::open(&conv_path).expect("open conv");
        blocker
            .execute_batch("PRAGMA locking_mode = EXCLUSIVE; BEGIN EXCLUSIVE;")
            .expect("begin exclusive");

        let h_writer = Arc::clone(&handle);
        let writer = std::thread::spawn(move || {
            let g = h_writer.conversation_cache().generation();
            let _ = h_writer.conversation_cache().write(
                g,
                goat2_client_ffi::CacheWriteClass::Essential,
                goat2_client_ffi::CacheWriteOp::ReplaceBaseline {
                    scope: "env-r4c::thr".into(),
                    seq: 2,
                    payload: b"{\"v\":2}".to_vec(),
                },
            );
        });
        assert!(
            wait_until(Duration::from_secs(2), || {
                handle.conversation_cache().open_connection_count() > 0
            }),
            "conversation reopen writer never opened FD under BEGIN EXCLUSIVE"
        );

        let (resign_tx, resign_rx) = mpsc::channel();
        let h_resign = Arc::clone(&handle);
        let resign_t = std::thread::spawn(move || {
            let _ = resign_tx.send(());
            let _ = h_resign.will_resign_active(210);
        });
        let (phase_tx, phase_rx) = mpsc::channel();
        let h_phase = Arc::clone(&handle);
        let phase_t = std::thread::spawn(move || {
            let _ = phase_tx.send(());
            let _ = h_phase.conversation_cache().phase();
        });
        resign_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("resign thread started");
        phase_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("phase thread started");
        for _ in 0..64 {
            std::thread::yield_now();
        }

        let start = Instant::now();
        let rep = handle
            .background_time_expiring(250)
            .expect("background_time_expiring");
        let elapsed = start.elapsed();

        let _ = blocker.execute_batch("ROLLBACK;");
        drop(blocker);
        let _ = writer.join();
        let _ = resign_t.join();
        let _ = phase_t.join();

        assert!(
            elapsed < Duration::from_millis(300),
            "conv concurrent phase()+will_resign_active() stalled expiration for {elapsed:?}!"
        );
        assert!(!rep.safe_to_suspend);
        assert_eq!(rep.conversations.phase, CachePhase::Draining);
        let _ = handle.shutdown(300);
    }
}

fn wait_until(timeout: std::time::Duration, mut pred: impl FnMut() -> bool) -> bool {
    let start = std::time::Instant::now();
    while !pred() {
        if start.elapsed() >= timeout {
            return false;
        }
        std::thread::yield_now();
    }
    true
}
