use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crate::listener::ListenerError;
use crate::thread_session_ffi::{
    ActivityWakeListener, DEFAULT_STREAM_COALESCE_MS, FfiActivityBucket, FfiActivityFilter,
    FfiActivityItemInput, FfiActivityItemKey, FfiActivityItemKind, FfiActivityTab,
    FfiActivityWakeSignal, FfiClientSurface, OFFSCREEN_BACKPRESSURE_MS, ThreadSessionHandle,
};

struct RecordingWakeListener {
    wakes: AtomicU64,
    should_panic: Mutex<bool>,
    should_error: Mutex<bool>,
    reentrant_handle: Mutex<Option<Arc<ThreadSessionHandle>>>,
}

impl Default for RecordingWakeListener {
    fn default() -> Self {
        Self {
            wakes: AtomicU64::new(0),
            should_panic: Mutex::new(false),
            should_error: Mutex::new(false),
            reentrant_handle: Mutex::new(None),
        }
    }
}

impl ActivityWakeListener for RecordingWakeListener {
    fn on_activity_wake(&self, _signal: FfiActivityWakeSignal) -> Result<(), ListenerError> {
        self.wakes.fetch_add(1, Ordering::Relaxed);
        if *self.should_panic.lock().unwrap() {
            panic!("foreign wake panic must be contained");
        }
        if *self.should_error.lock().unwrap() {
            return Err(ListenerError::Failed {
                reason: "closing".into(),
            });
        }
        if let Some(handle) = self.reentrant_handle.lock().unwrap().clone() {
            // Re-entrant drain inside callback must never deadlock.
            let _ = handle.drain_activity_changes(0);
        }
        Ok(())
    }
}

fn sample_input(id: &str) -> FfiActivityItemInput {
    FfiActivityItemInput {
        key: FfiActivityItemKey {
            environment_id: "env-1".into(),
            item_id: id.into(),
        },
        kind: FfiActivityItemKind::Thread,
        tab: FfiActivityTab::Threads,
        title: format!("Thread {id}"),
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
        is_settled: false,
        is_archived: false,
        is_pinned: false,
        snoozed_at_ms: None,
        snoozed_until_ms: None,
        last_activity_at_ms: 1_000,
        last_read_at_ms: None,
    }
}

#[test]
fn thread_session_handle_wake_coalescing_reentrancy_and_panic_containment() {
    let handle = ThreadSessionHandle::new();
    let listener = Arc::new(RecordingWakeListener::default());
    let sub_id = handle
        .subscribe_wake(Arc::clone(&listener) as Arc<dyn ActivityWakeListener>)
        .unwrap();

    // Two mutations emit only ONE wake signal until the caller drains.
    handle
        .upsert_activity_item(sample_input("t-1"), 1_000)
        .unwrap();
    handle
        .upsert_activity_item(sample_input("t-2"), 1_100)
        .unwrap();
    assert_eq!(listener.wakes.load(Ordering::Relaxed), 1);

    // Draining re-arms the wake signal for subsequent mutations.
    let batch = handle.drain_activity_changes(0).unwrap();
    assert!(!batch.changes.is_empty());
    assert!(!batch.has_more);

    handle
        .mark_read(
            FfiActivityItemKey {
                environment_id: "env-1".into(),
                item_id: "t-1".into(),
            },
            1_200,
            1_200,
        )
        .unwrap();
    assert_eq!(listener.wakes.load(Ordering::Relaxed), 2);
    handle.drain_activity_changes(0).unwrap();

    // Foreign listener panic is contained, counted, and re-arms wake without poisoning state.
    *listener.should_panic.lock().unwrap() = true;
    handle
        .upsert_activity_item(sample_input("t-3"), 1_300)
        .unwrap();
    assert_eq!(handle.handle_stats().unwrap().listener_failures, 1);

    // Next call with re-entrant drain succeeds without deadlock.
    *listener.should_panic.lock().unwrap() = false;
    *listener.reentrant_handle.lock().unwrap() = Some(Arc::clone(&handle));
    handle
        .upsert_activity_item(sample_input("t-4"), 1_400)
        .unwrap();
    assert_eq!(handle.handle_stats().unwrap().pending_changes, 0);

    assert!(handle.unsubscribe_wake(sub_id));
}

#[test]
fn thread_session_handle_snooze_reverse_and_opt7_coalescing() {
    let handle = ThreadSessionHandle::new();
    let mut item = sample_input("t-opt");
    item.has_pending_user_input = true;
    item.pending_user_input_at_ms = Some(900);
    handle.upsert_activity_item(item, 1_000).unwrap();

    let key = FfiActivityItemKey {
        environment_id: "env-1".into(),
        item_id: "t-opt".into(),
    };
    let snoozed = handle.snooze_item(key.clone(), 1_000, 9_000).unwrap();
    assert_eq!(snoozed.bucket, FfiActivityBucket::Snoozed);

    let unsnoozed = handle.unsnooze_item(key, 2_000).unwrap();
    assert_eq!(unsnoozed.bucket, FfiActivityBucket::NeedsYou);

    let items = handle
        .list_activity_items(
            FfiActivityFilter {
                tab: FfiActivityTab::Threads,
                owned_agents_only: true,
                include_snoozed: false,
                include_settled: false,
                include_archived: false,
                environment_id: Some("env-1".into()),
            },
            2_000,
        )
        .unwrap();
    assert_eq!(items.len(), 1);

    // OPT-7 foreground vs offscreen coalescing + memory warning eviction.
    handle
        .open_thread_session("env-1".into(), "fg".into(), 100)
        .unwrap();
    handle
        .open_thread_session("env-1".into(), "bg".into(), 100)
        .unwrap();
    handle
        .set_active_surface(FfiClientSurface::Thread {
            environment_id: "env-1".into(),
            thread_id: "fg".into(),
        })
        .unwrap();
    let fg = handle
        .enqueue_session_delta("env-1".into(), "fg".into(), "delta".into(), 100)
        .unwrap();
    assert_eq!(fg.effective_window_ms, DEFAULT_STREAM_COALESCE_MS);
    let bg = handle
        .enqueue_session_delta("env-1".into(), "bg".into(), "delta".into(), 100)
        .unwrap();
    assert_eq!(bg.effective_window_ms, OFFSCREEN_BACKPRESSURE_MS);

    let evicted = handle.evict_sessions_on_memory_warning(true).unwrap();
    assert_eq!(evicted.evicted_thread_ids, vec!["bg".to_owned()]);
    assert_eq!(evicted.retained_session_count, 1);
}

struct ReentrantDropListener {
    handle: Arc<ThreadSessionHandle>,
    dropped: Arc<AtomicU64>,
}

impl ActivityWakeListener for ReentrantDropListener {
    fn on_activity_wake(&self, _signal: FfiActivityWakeSignal) -> Result<(), ListenerError> {
        Ok(())
    }
}

impl Drop for ReentrantDropListener {
    fn drop(&mut self) {
        // Simulates UniFFI foreign destructor re-entering the handle during release.
        let _ = self.handle.unsubscribe_wake(999);
        self.dropped.fetch_add(1, Ordering::Relaxed);
    }
}

#[test]
fn thread_session_handle_releases_replaced_and_unsubscribed_listeners_outside_mutex() {
    let handle = ThreadSessionHandle::new();
    let dropped = Arc::new(AtomicU64::new(0));

    let sub1 = handle
        .subscribe_wake(Arc::new(ReentrantDropListener {
            handle: Arc::clone(&handle),
            dropped: Arc::clone(&dropped),
        }))
        .unwrap();
    let sub2 = handle
        .subscribe_wake(Arc::new(ReentrantDropListener {
            handle: Arc::clone(&handle),
            dropped: Arc::clone(&dropped),
        }))
        .unwrap();
    assert_ne!(sub1, sub2);
    assert_eq!(dropped.load(Ordering::Relaxed), 1);

    assert!(handle.unsubscribe_wake(sub2));
    assert_eq!(dropped.load(Ordering::Relaxed), 2);
}
