use super::*;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

struct RecordingListener {
    signals: Mutex<Vec<FfiWorkspaceChangeSignal>>,
    fail: AtomicBool,
    should_panic: AtomicBool,
    reentrant_handle: Option<Arc<WorkspaceHandle>>,
    drained_in_callback: AtomicUsize,
}

impl RecordingListener {
    fn new() -> Self {
        Self {
            signals: Mutex::new(Vec::new()),
            fail: AtomicBool::new(false),
            should_panic: AtomicBool::new(false),
            reentrant_handle: None,
            drained_in_callback: AtomicUsize::new(0),
        }
    }

    fn with_reentrant_drain(handle: Arc<WorkspaceHandle>) -> Self {
        Self {
            reentrant_handle: Some(handle),
            ..Self::new()
        }
    }
}

struct SharedListener(Arc<RecordingListener>);

impl WorkspaceChangeListener for SharedListener {
    fn on_changes_available(
        &self,
        signal: FfiWorkspaceChangeSignal,
    ) -> Result<(), FfiWorkspaceListenerError> {
        if self.0.should_panic.load(Ordering::Relaxed) {
            panic!("simulated foreign callback panic");
        }
        if self.0.fail.load(Ordering::Relaxed) {
            return Err(FfiWorkspaceListenerError::Failed {
                reason: "listener closing".into(),
            });
        }
        self.0.signals.lock().unwrap().push(signal);
        if let Some(handle) = &self.0.reentrant_handle {
            let batch = handle.drain_changes_default().expect("reentrant drain");
            self.0
                .drained_in_callback
                .fetch_add(batch.changes.len(), Ordering::Relaxed);
        }
        Ok(())
    }
}

fn ffi_thread(env: &str, id: &str, title: &str, owned: bool) -> FfiThreadSummary {
    FfiThreadSummary {
        environment_id: env.into(),
        thread_id: id.into(),
        project_id: "proj-1".into(),
        machine_id: Some("mac-1".into()),
        folder_key: None,
        title: title.into(),
        status: FfiThreadStatus::Working,
        pinned: false,
        pinned_at_ms: None,
        pin_order_key: None,
        archived: false,
        archived_at_ms: None,
        snoozed_until_ms: None,
        settled: false,
        unread: false,
        has_pending_approvals: false,
        has_pending_user_input: false,
        pending_approval_count: 0,
        pending_ask_count: 0,
        is_owned_agent: owned,
        owner_agent_id: owned.then(|| "agent-me".into()),
        owner_account_id: owned.then(|| "acct-1".into()),
        parent_thread_id: None,
        created_at_ms: 1_000,
        updated_at_ms: 2_000,
        last_prompt_at_ms: Some(1_500),
    }
}

fn default_filter() -> FfiThreadListFilter {
    FfiThreadListFilter {
        environment_id: None,
        project_id: None,
        search_query: None,
        include_archived: false,
        include_snoozed: false,
        limit: None,
        machine_id: None,
        folder_key: None,
        ownership: FfiOwnershipFilter::All,
        owner_account_id: None,
        statuses: vec![],
        pinned_only: false,
        sort_mode: FfiThreadSortMode::PriorityThenRecent,
        now_ms: None,
    }
}

#[test]
fn wake_signal_fires_once_per_drain_cycle_and_supports_reentrant_drain() {
    let handle = WorkspaceHandle::new();
    let rec = Arc::new(RecordingListener::new());
    let sub_id = handle
        .subscribe(Arc::new(SharedListener(Arc::clone(&rec))))
        .expect("subscribe");

    // Second subscriber is refused cleanly.
    assert!(matches!(
        handle.subscribe(Arc::new(SharedListener(Arc::clone(&rec)))),
        Err(FfiWorkspaceError::ChangeListenerTaken)
    ));

    // Multiple mutations before draining trigger exactly ONE wake signal.
    handle
        .upsert_thread(ffi_thread("env-1", "t1", "One", true))
        .expect("t1");
    handle
        .upsert_thread(ffi_thread("env-1", "t2", "Two", false))
        .expect("t2");
    assert_eq!(rec.signals.lock().unwrap().len(), 1);

    let batch = handle.drain_changes_default().expect("drain");
    assert_eq!(batch.changes.len(), 2);
    assert!(!batch.has_more);

    // Next mutation wakes again after drain re-armed the signal.
    handle
        .upsert_thread(ffi_thread("env-1", "t3", "Three", true))
        .expect("t3");
    assert_eq!(rec.signals.lock().unwrap().len(), 2);
    assert!(handle.unsubscribe(sub_id).expect("unsub"));

    // Re-entrant drain directly from inside on_changes_available must never deadlock!
    let reentrant = Arc::new(RecordingListener::with_reentrant_drain(Arc::clone(&handle)));
    let sub2 = handle
        .subscribe(Arc::new(SharedListener(Arc::clone(&reentrant))))
        .expect("subscribe reentrant");
    // Pending t3 woke immediately on subscribe and drained inside callback!
    assert_eq!(reentrant.drained_in_callback.load(Ordering::Relaxed), 1);
    assert_eq!(handle.stats().expect("stats").pending_changes, 0);
    assert!(handle.unsubscribe(sub2).expect("unsub2"));
}

#[test]
fn listener_errors_and_panics_are_contained_counted_and_rearm_wake() {
    let handle = WorkspaceHandle::new();
    let rec = Arc::new(RecordingListener::new());
    rec.fail.store(true, Ordering::Relaxed);
    let _sub = handle
        .subscribe(Arc::new(SharedListener(Arc::clone(&rec))))
        .expect("subscribe");

    handle
        .upsert_thread(ffi_thread("env-1", "t1", "One", true))
        .expect("t1");
    assert_eq!(handle.stats().expect("stats").listener_failures, 1);

    // Because wake re-armed after failure, a panicking callback is also contained and counted.
    rec.fail.store(false, Ordering::Relaxed);
    rec.should_panic.store(true, Ordering::Relaxed);
    handle
        .upsert_thread(ffi_thread("env-1", "t2", "Two", true))
        .expect("t2");
    assert_eq!(handle.stats().expect("stats").listener_failures, 2);

    // Once listener recovers, the next mutation delivers cleanly.
    rec.should_panic.store(false, Ordering::Relaxed);
    handle
        .upsert_thread(ffi_thread("env-1", "t3", "Three", true))
        .expect("t3");
    assert_eq!(rec.signals.lock().unwrap().len(), 1);
    assert_eq!(rec.signals.lock().unwrap()[0].pending_changes, 3);
}

#[test]
fn default_64kib_drain_budget_splits_large_queues_deterministically() {
    assert_eq!(workspace_default_drain_batch_bytes(), 64 * 1024);
    let handle = WorkspaceHandle::new();
    let key = FfiThreadSessionKey {
        environment_id: "env-1".into(),
        thread_id: "thr-big".into(),
    };
    handle
        .set_active_thread(Some(key.clone()))
        .expect("active thread");
    handle
        .reset_session(
            FfiThreadSessionSnapshot {
                key: key.clone(),
                base_revision: 1,
                turn_id: Some("turn-1".into()),
                turn_status: FfiTurnLifecycleStatus::Running,
                error_message: None,
                items: vec![],
                pending_approvals: vec![],
                pending_asks: vec![],
            },
            false,
        )
        .expect("reset");

    // Push 4 items of 30 KiB each (~120 KiB total), exceeding the 64 KiB budget.
    let payload = "x".repeat(30 * 1024);
    for idx in 0..4 {
        handle
            .upsert_session_item(
                key.clone(),
                FfiConversationItem {
                    item_id: format!("item-{idx}"),
                    turn_id: Some("turn-1".into()),
                    kind: FfiConversationItemKind::AssistantMessage,
                    text: payload.clone(),
                    text_utf16_len: payload.len() as u64,
                    streaming: false,
                    tool_name: None,
                    tool_status: None,
                    created_at_ms: 1_000 + idx,
                    updated_at_ms: 1_000 + idx,
                },
            )
            .expect("upsert item");
    }

    let mut total_changes = 0usize;
    let mut batches = 0usize;
    let mut last_rev = 0u64;
    loop {
        let batch = handle.drain_changes_default().expect("drain");
        batches += 1;
        total_changes += batch.changes.len();
        assert!(batch.estimated_bytes <= WORKSPACE_DEFAULT_DRAIN_BATCH_BYTES);
        assert!(batch.revision >= last_rev);
        last_rev = batch.revision;
        if !batch.has_more {
            break;
        }
    }
    assert!(
        batches >= 2,
        "expected multiple 64 KiB batches, got {batches}"
    );
    assert_eq!(total_changes, 5); // SessionReset + 4 items
}

#[test]
fn ffi_owned_agents_filter_streaming_base_rejection_and_freeze_round_trip() {
    let handle = WorkspaceHandle::new();
    let rec = Arc::new(RecordingListener::new());
    let _sub = handle
        .subscribe(Arc::new(SharedListener(Arc::clone(&rec))))
        .expect("sub");

    handle
        .upsert_thread(ffi_thread("env-1", "t-mine", "My Agent", true))
        .expect("mine");
    handle
        .upsert_thread(ffi_thread("env-1", "t-other", "Other Agent", false))
        .expect("other");
    let _ = handle.drain_changes_default().expect("drain");
    rec.signals.lock().unwrap().clear();

    let mut filter = default_filter();
    filter.ownership = FfiOwnershipFilter::OwnedAgentsOnly;
    let snap = handle.query_threads(filter).expect("query");
    assert_eq!(snap.threads.len(), 1);
    assert_eq!(snap.threads[0].thread_id, "t-mine");

    // Freeze Threads tab: updates suppress wake signals until thawed.
    handle
        .set_tab_frozen(FfiWorkspaceTab::Threads, true)
        .expect("freeze");
    handle
        .upsert_thread(ffi_thread("env-1", "t-hidden", "Hidden update", true))
        .expect("hidden");
    assert!(rec.signals.lock().unwrap().is_empty());
    assert_eq!(handle.stats().expect("stats").suppressed_frozen_events, 1);

    handle
        .set_tab_frozen(FfiWorkspaceTab::Threads, false)
        .expect("thaw");
    assert_eq!(rec.signals.lock().unwrap().len(), 1);
    let thaw_batch = handle.drain_changes_default().expect("drain thaw");
    assert!(matches!(
        thaw_batch.changes.as_slice(),
        [FfiWorkspaceChange::ListInvalidated { .. }]
    ));

    // Streaming delta with stale base is cleanly rejected over FFI.
    let key = FfiThreadSessionKey {
        environment_id: "env-1".into(),
        thread_id: "t-mine".into(),
    };
    handle.set_active_thread(Some(key.clone())).expect("focus");
    handle
        .reset_session(
            FfiThreadSessionSnapshot {
                key: key.clone(),
                base_revision: 5,
                turn_id: Some("turn-1".into()),
                turn_status: FfiTurnLifecycleStatus::Running,
                error_message: None,
                items: vec![FfiConversationItem {
                    item_id: "a1".into(),
                    turn_id: Some("turn-1".into()),
                    kind: FfiConversationItemKind::AssistantMessage,
                    text: "Hello".into(),
                    text_utf16_len: 5,
                    streaming: true,
                    tool_name: None,
                    tool_status: None,
                    created_at_ms: 1_000,
                    updated_at_ms: 1_000,
                }],
                pending_approvals: vec![],
                pending_asks: vec![],
            },
            false,
        )
        .expect("reset session");

    let stale = handle
        .apply_streaming_delta(
            key,
            FfiStreamingDelta {
                item_id: "a1".into(),
                base: 4,
                seq: 1,
                offset_utf16: 5,
                text: " stale".into(),
                is_final: false,
                updated_at_ms: 1_010,
            },
        )
        .expect("apply stale");
    assert_eq!(
        stale.status,
        FfiStreamApplyStatus::StaleBase {
            expected_base: 5,
            got_base: 4
        }
    );
}

#[test]
fn poisoned_state_lock_refuses_subsequent_calls_cleanly() {
    let handle = WorkspaceHandle::new();
    let poison_handle = Arc::clone(&handle);
    let _ = std::thread::spawn(move || {
        let _guard = poison_handle.state.lock().unwrap();
        panic!("intentional poison test");
    })
    .join();

    assert!(matches!(
        handle.drain_changes_default(),
        Err(FfiWorkspaceError::Poisoned)
    ));
    assert!(matches!(handle.stats(), Err(FfiWorkspaceError::Poisoned)));
}

#[test]
fn resubscribe_during_old_listener_drop_delivers_pending_wake_without_loss() {
    struct ResubscribingDropListener {
        handle: Arc<WorkspaceHandle>,
        replacement: Mutex<Option<Arc<RecordingListener>>>,
        sub_id_out: Arc<Mutex<Option<u64>>>,
    }

    impl WorkspaceChangeListener for ResubscribingDropListener {
        fn on_changes_available(
            &self,
            _signal: FfiWorkspaceChangeSignal,
        ) -> Result<(), FfiWorkspaceListenerError> {
            Ok(())
        }
    }

    impl Drop for ResubscribingDropListener {
        fn drop(&mut self) {
            if let Some(next) = self.replacement.lock().unwrap().take() {
                let id = self
                    .handle
                    .subscribe(Arc::new(SharedListener(next)))
                    .expect("resubscribe inside drop");
                *self.sub_id_out.lock().unwrap() = Some(id);
            }
        }
    }

    let handle = WorkspaceHandle::new();
    let replacement = Arc::new(RecordingListener::new());
    let sub2_out = Arc::new(Mutex::new(None));
    let old = Arc::new(ResubscribingDropListener {
        handle: Arc::clone(&handle),
        replacement: Mutex::new(Some(Arc::clone(&replacement))),
        sub_id_out: Arc::clone(&sub2_out),
    });

    let sub1 = handle.subscribe(old).expect("sub1");
    handle
        .upsert_thread(ffi_thread("env-1", "t1", "Pending", true))
        .expect("t1");
    assert!(handle.unsubscribe(sub1).expect("unsub1"));

    assert!(sub2_out.lock().unwrap().is_some());
    assert!(handle.stats().expect("stats").listener_attached);
    assert_eq!(handle.stats().expect("stats").pending_changes, 1);
    assert_eq!(
        replacement.signals.lock().unwrap().len(),
        1,
        "new subscriber must receive wake for pending change"
    );
}

#[test]
fn stale_failing_callback_never_rearms_a_newer_drain_cycle() {
    use std::sync::mpsc;

    struct GatedFirstFailListener {
        calls: AtomicUsize,
        entered_first: mpsc::SyncSender<()>,
        release_first: Mutex<mpsc::Receiver<()>>,
    }

    impl WorkspaceChangeListener for GatedFirstFailListener {
        fn on_changes_available(
            &self,
            _signal: FfiWorkspaceChangeSignal,
        ) -> Result<(), FfiWorkspaceListenerError> {
            let n = self.calls.fetch_add(1, Ordering::SeqCst);
            if n == 0 {
                let _ = self.entered_first.send(());
                let _ = self.release_first.lock().unwrap().recv();
                return Err(FfiWorkspaceListenerError::Failed {
                    reason: "stale cycle 1 failure".into(),
                });
            }
            Ok(())
        }
    }

    let handle = WorkspaceHandle::new();
    let (entered_tx, entered_rx) = mpsc::sync_channel(1);
    let (release_tx, release_rx) = mpsc::sync_channel(1);
    let listener = Arc::new(GatedFirstFailListener {
        calls: AtomicUsize::new(0),
        entered_first: entered_tx,
        release_first: Mutex::new(release_rx),
    });
    let _sub = handle
        .subscribe(Arc::clone(&listener) as Arc<dyn WorkspaceChangeListener>)
        .expect("sub");

    let h_worker = Arc::clone(&handle);
    let worker = std::thread::spawn(move || {
        h_worker
            .upsert_thread(ffi_thread("env-1", "t1", "Cycle 1", true))
            .expect("t1");
    });
    entered_rx.recv().expect("entered cycle 1 callback");

    let b1 = handle.drain_changes_default().expect("drain 1");
    assert_eq!(b1.changes.len(), 1);
    assert!(!b1.has_more);
    handle
        .upsert_thread(ffi_thread("env-1", "t2", "Cycle 2 first", true))
        .expect("t2");
    assert_eq!(listener.calls.load(Ordering::SeqCst), 2);

    release_tx.send(()).expect("release");
    worker.join().expect("worker join");

    handle
        .upsert_thread(ffi_thread("env-1", "t3", "Cycle 2 second", true))
        .expect("t3");
    assert_eq!(listener.calls.load(Ordering::SeqCst), 2);
    assert_eq!(handle.stats().expect("stats").listener_failures, 1);
}

#[test]
fn panicking_listener_drop_is_contained_and_counted() {
    struct PanickingDropListener;

    impl WorkspaceChangeListener for PanickingDropListener {
        fn on_changes_available(
            &self,
            _signal: FfiWorkspaceChangeSignal,
        ) -> Result<(), FfiWorkspaceListenerError> {
            Ok(())
        }
    }

    impl Drop for PanickingDropListener {
        fn drop(&mut self) {
            panic!("simulated drop panic");
        }
    }

    let handle = WorkspaceHandle::new();
    let sub1 = handle
        .subscribe(Arc::new(PanickingDropListener))
        .expect("sub1");
    // Rejected second subscribe drops the extra listener safely without unwinding.
    assert!(matches!(
        handle.subscribe(Arc::new(PanickingDropListener)),
        Err(FfiWorkspaceError::ChangeListenerTaken)
    ));
    assert_eq!(handle.stats().expect("stats").listener_failures, 1);

    // Unsubscribe drops the active listener safely without unwinding.
    assert!(handle.unsubscribe(sub1).expect("unsub1"));
    assert_eq!(handle.stats().expect("stats").listener_failures, 2);
    assert!(!handle.stats().expect("stats").listener_attached);
}
