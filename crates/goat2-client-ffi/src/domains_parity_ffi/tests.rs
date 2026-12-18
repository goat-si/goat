//! Deterministic UniFFI facade tests for `domains_parity_ffi`:
//! lock safety, re-entrant drain, non-deadlocking foreign destructor drop, lost-wake race closure,
//! panic containment, Debug keystroke redaction, and `64 KiB` pull-drain batching.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, Mutex};
use std::thread;

use super::*;

struct RecordingListener {
    signals: Mutex<Vec<FfiParityChangeSignal>>,
    fail_next: AtomicBool,
    panic_next: AtomicBool,
}

impl Default for RecordingListener {
    fn default() -> Self {
        Self {
            signals: Mutex::new(Vec::new()),
            fail_next: AtomicBool::new(false),
            panic_next: AtomicBool::new(false),
        }
    }
}

impl ParityChangeListener for RecordingListener {
    fn on_parity_changes(
        &self,
        signal: FfiParityChangeSignal,
    ) -> Result<(), FfiParityListenerError> {
        if self.panic_next.swap(false, Ordering::SeqCst) {
            panic!("foreign callback panic");
        }
        if self.fail_next.swap(false, Ordering::SeqCst) {
            return Err(FfiParityListenerError::Failed {
                reason: "closing".into(),
            });
        }
        self.signals.lock().expect("recording mutex").push(signal);
        Ok(())
    }
}

/// Proves no Rust lock is held during `on_parity_changes`: re-entering `drain_changes` inside
/// the callback succeeds without deadlocking.
struct ReentrantDrainListener {
    handle: Arc<GitWriteStoreHandle>,
    drained_events: AtomicUsize,
}

impl ParityChangeListener for ReentrantDrainListener {
    fn on_parity_changes(
        &self,
        _signal: FfiParityChangeSignal,
    ) -> Result<(), FfiParityListenerError> {
        loop {
            let batch = self
                .handle
                .drain_changes(default_parity_drain_batch_bytes())
                .map_err(|e| FfiParityListenerError::Failed {
                    reason: e.to_string(),
                })?;
            self.drained_events
                .fetch_add(batch.changes.len(), Ordering::SeqCst);
            if !batch.has_more {
                break;
            }
        }
        Ok(())
    }
}

/// P1-10 regression: foreign listener whose `Drop` re-enters `handle.unsubscribe` MUST NOT deadlock!
struct ReentrantDropListener {
    handle: Arc<GitWriteStoreHandle>,
    dropped_cleanly: Arc<AtomicBool>,
}

impl ParityChangeListener for ReentrantDropListener {
    fn on_parity_changes(
        &self,
        _signal: FfiParityChangeSignal,
    ) -> Result<(), FfiParityListenerError> {
        Ok(())
    }
}

impl Drop for ReentrantDropListener {
    fn drop(&mut self) {
        let _ = self.handle.unsubscribe(999_999);
        self.dropped_cleanly.store(true, Ordering::SeqCst);
    }
}

#[test]
fn wake_signal_panic_containment_reentrant_drain_and_reentrant_drop() {
    assert_eq!(default_parity_drain_batch_bytes(), 64 * 1024);

    let handle = GitWriteStoreHandle::new("env-1".into(), "/repo".into());
    let listener = Arc::new(RecordingListener::default());
    let sub_id = handle
        .subscribe(Arc::clone(&listener) as Arc<dyn ParityChangeListener>)
        .expect("subscribe");

    assert_eq!(
        handle.subscribe(Arc::clone(&listener) as Arc<dyn ParityChangeListener>),
        Err(FfiParityStoreError::ListenerAlreadySubscribed)
    );

    listener.panic_next.store(true, Ordering::SeqCst);
    handle
        .set_commit_draft("first".into(), String::new(), false)
        .expect("set draft");
    assert_eq!(handle.listener_failures(), 1);
    assert!(listener.signals.lock().expect("lock").is_empty());

    handle
        .set_commit_draft("second".into(), String::new(), false)
        .expect("set draft 2");
    assert_eq!(listener.signals.lock().expect("lock").len(), 1);

    // Coalescing: further mutations before drain do not fire duplicate wakes.
    handle
        .set_commit_draft("third".into(), String::new(), false)
        .expect("set draft 3");
    assert_eq!(listener.signals.lock().expect("lock").len(), 1);

    let b1 = handle.drain_changes(64).expect("drain small");
    assert_eq!(b1.changes.len(), 1);
    assert!(b1.has_more);
    let b2 = handle
        .drain_changes(default_parity_drain_batch_bytes())
        .expect("drain rest");
    assert_eq!(b2.changes.len(), 2);
    assert!(!b2.has_more);

    assert!(handle.unsubscribe(sub_id).expect("unsubscribe"));

    // Re-entrant drain directly from inside `on_parity_changes` does not deadlock.
    let reentrant = Arc::new(ReentrantDrainListener {
        handle: Arc::clone(&handle),
        drained_events: AtomicUsize::new(0),
    });
    let r_id = handle
        .subscribe(reentrant.clone() as Arc<dyn ParityChangeListener>)
        .expect("subscribe reentrant");
    handle
        .set_commit_draft("fourth".into(), String::new(), false)
        .expect("set draft 4");
    assert_eq!(reentrant.drained_events.load(Ordering::SeqCst), 1);
    assert!(handle.unsubscribe(r_id).expect("unsub reentrant"));

    // P1-10 regression: listener Drop re-entering unsubscribe completes without deadlock!
    let dropped_cleanly = Arc::new(AtomicBool::new(false));
    let drop_sub_id = {
        let drop_listener: Arc<dyn ParityChangeListener> = Arc::new(ReentrantDropListener {
            handle: Arc::clone(&handle),
            dropped_cleanly: Arc::clone(&dropped_cleanly),
        });
        handle.subscribe(drop_listener).expect("subscribe drop")
    };
    assert!(handle.unsubscribe(drop_sub_id).expect("unsubscribe drop"));
    assert!(dropped_cleanly.load(Ordering::SeqCst));
}

/// R2-P1-4 regression: replacing a listener from inside the previous listener's foreign destructor
/// while pending events exist MUST wake the replacement subscriber with zero lost wakes!
struct ReplacementOnDropListener {
    handle: Arc<GitWriteStoreHandle>,
    replacement: Arc<RecordingListener>,
}

impl ParityChangeListener for ReplacementOnDropListener {
    fn on_parity_changes(
        &self,
        _signal: FfiParityChangeSignal,
    ) -> Result<(), FfiParityListenerError> {
        Ok(())
    }
}

impl Drop for ReplacementOnDropListener {
    fn drop(&mut self) {
        self.handle
            .set_commit_draft("during-drop".into(), String::new(), false)
            .expect("enqueue during drop");
        self.handle
            .subscribe(Arc::clone(&self.replacement) as Arc<dyn ParityChangeListener>)
            .expect("subscribe replacement during drop");
    }
}

#[test]
fn replacement_subscriber_during_unsubscribe_destructor_receives_pending_wake() {
    let handle = GitWriteStoreHandle::new("env-1".into(), "/repo".into());
    let listener_b = Arc::new(RecordingListener::default());
    let sub_a = {
        let listener_a: Arc<dyn ParityChangeListener> = Arc::new(ReplacementOnDropListener {
            handle: Arc::clone(&handle),
            replacement: Arc::clone(&listener_b),
        });
        handle.subscribe(listener_a).expect("subscribe A")
    };
    // Enqueue change #1 without draining (wake_armed becomes false after waking A).
    handle
        .set_commit_draft("before-unsub".into(), String::new(), false)
        .expect("enqueue 1");

    // Unsubscribe A: A's destructor enqueues change #2 and subscribes B.
    assert!(handle.unsubscribe(sub_a).expect("unsubscribe A"));

    // B MUST have received a wake notification for the pending changes!
    assert!(
        !listener_b.signals.lock().expect("lock").is_empty(),
        "replacement subscriber B missed pending wake during A's destructor"
    );
    let batch = handle
        .drain_changes(default_parity_drain_batch_bytes())
        .expect("drain");
    assert_eq!(batch.changes.len(), 2);
}

#[test]
fn concurrent_mutate_and_subscribe_never_loses_wake() {
    for _ in 0..200 {
        let handle = GitWriteStoreHandle::new("env-1".into(), "/repo".into());
        let barrier = Arc::new(Barrier::new(2));
        let listener = Arc::new(RecordingListener::default());

        let h1 = Arc::clone(&handle);
        let b1 = Arc::clone(&barrier);
        let t_mut = thread::spawn(move || {
            b1.wait();
            h1.set_commit_draft("race".into(), String::new(), false)
                .expect("mutate");
        });

        let h2 = Arc::clone(&handle);
        let b2 = Arc::clone(&barrier);
        let l2 = Arc::clone(&listener);
        let t_sub = thread::spawn(move || {
            b2.wait();
            h2.subscribe(l2 as Arc<dyn ParityChangeListener>)
                .expect("subscribe");
        });

        t_mut.join().expect("mut join");
        t_sub.join().expect("sub join");
        assert!(
            !listener.signals.lock().expect("lock").is_empty(),
            "subscribe racing with mutate must never miss pending wake"
        );
    }
}

#[test]
fn poisoned_handle_fails_closed_on_reads_drains_and_subscribe() {
    let handle = GitWriteStoreHandle::new("env-1".into(), "/repo".into());
    handle.poison_for_test();
    assert_eq!(handle.commit_draft(), Err(FfiParityStoreError::Poisoned));
    assert_eq!(
        handle.drain_changes(default_parity_drain_batch_bytes()),
        Err(FfiParityStoreError::Poisoned)
    );
    let listener = Arc::new(RecordingListener::default());
    assert_eq!(
        handle.subscribe(listener),
        Err(FfiParityStoreError::Poisoned)
    );
}

#[test]
fn all_five_parity_handles_and_ffi_debug_redaction_end_to_end() {
    // 1. Git write confirmation fence.
    let git = GitWriteStoreHandle::new("env-1".into(), "/repo".into());
    assert!(matches!(
        git.build_discard_request(vec!["a.rs".into()], None, 1_000),
        Err(FfiParityStoreError::ConfirmationRequired { .. })
    ));
    let challenge = git
        .request_confirmation(
            FfiGitWriteAction::DiscardChanges,
            vec!["a.rs".into()],
            1_000,
        )
        .expect("challenge");
    let discard = git
        .build_discard_request(vec!["a.rs".into()], Some(challenge.token), 1_200)
        .expect("discard");
    assert_eq!(discard.method, "git.discard");

    // 2. Notes optimistic concurrency.
    let notes = NotesStoreHandle::new("env-1".into());
    notes
        .upsert_remote_note(FfiNoteRecord {
            note_id: "n1".into(),
            environment_id: "env-1".into(),
            kind: FfiNoteItemKind::Note,
            title: "Plan".into(),
            body: "v1".into(),
            tags: vec!["m1".into()],
            pinned: true,
            version: 1,
            updated_at_ms: 100,
            content_hash: None,
        })
        .expect("upsert note");
    assert!(matches!(
        notes.build_save_request("n1".into(), 0, "Plan".into(), "x".into(), vec![]),
        Err(FfiParityStoreError::Conflict { .. })
    ));

    // 3. Memory shared vs bot & revision-checked edit queue.
    let mem = MemoryStoreHandle::new("env-1".into());
    mem.upsert_remote_entry(FfiMemoryEntry {
        entry_id: "e1".into(),
        environment_id: "env-1".into(),
        bucket: FfiMemoryBucket::Bot {
            bot_id: "bot-1".into(),
        },
        scope: FfiMemoryScope::Workspace,
        kind: FfiMemoryEntryKind::Rule,
        title: "Lint".into(),
        content: "Run clippy".into(),
        tags: vec!["ci".into()],
        revision: "sha256:1".into(),
        updated_at_ms: 100,
        read_only: false,
    })
    .expect("upsert mem");
    assert_eq!(mem.known_bot_ids().expect("bots"), vec!["bot-1"]);
    let mut_edit = mem
        .queue_edit(
            "e1".into(),
            "sha256:1".into(),
            "Lint".into(),
            "Run clippy -D warnings".into(),
            vec!["ci".into()],
            200,
        )
        .expect("queue edit");
    assert_eq!(mut_edit.request.method, "memory.edit");

    // 4. Media Studio job tracker & bounded cache manifest.
    let media = MediaStudioStoreHandle::with_cache_limits("env-1".into(), 1024, 4);
    let enqueued = media
        .enqueue_generation_job(
            "google".into(),
            "imagen-3".into(),
            FfiMediaAssetKind::Image,
            "16:9".into(),
            "mountain lake".into(),
            100,
        )
        .expect("enqueue job");
    assert_eq!(enqueued.job.status, FfiMediaJobStatus::Queued);
    media
        .put_preview_cache(FfiMediaPreviewCacheEntry {
            asset_id: "a1".into(),
            local_path: "cache/a1.jpg".into(),
            byte_size: 512,
            mime_type: "image/jpeg".into(),
            last_accessed_ms: 100,
            pinned: false,
        })
        .expect("put cache");
    assert_eq!(media.preview_cache_stats().expect("stats").total_bytes, 512);

    // 5. Live View fail-closed privacy curtain, coordinate clamping & P1-3 FFI Debug redaction.
    let lv = LiveViewStoreHandle::new("env-1".into());
    let session = lv
        .open_session(
            "s1".into(),
            FfiLiveViewTargetKind::PhoneDevice,
            "dev-1".into(),
            FfiLiveViewAccessMode::Control,
        )
        .expect("open session");
    assert!(session.telemetry.frame_redacted);
    lv.ingest_frame_telemetry(
        "s1".into(),
        FfiLiveViewFrameTelemetryInput {
            seq: 1,
            frame_width: 480,
            frame_height: 800,
            viewport_width: 390,
            viewport_height: 844,
            captured_at_ms: 1_000,
            age_ms: 10,
            curtain_engaged: Some(false),
            curtain_reason: None,
        },
    )
    .expect("clear frame");
    lv.apply_control_lease(
        "s1".into(),
        FfiControlLease {
            holder: FfiControlLeaseHolder::LocalOperator,
            lease_id: Some("l1".into()),
            granted_at_ms: 1_000,
            expires_at_ms: 9_000,
        },
    )
    .expect("lease");
    let prepared_text = lv
        .prepare_input_action(
            "s1".into(),
            FfiLiveViewInputAction::TextInput {
                text: "TOP_SECRET_TEXT_42".into(),
            },
            2_000,
        )
        .expect("text input");
    let ffi_text_dbg = format!("{prepared_text:?}");
    assert!(!ffi_text_dbg.contains("TOP_SECRET_TEXT_42"));

    let prepared_key = lv
        .prepare_input_action(
            "s1".into(),
            FfiLiveViewInputAction::KeyPress {
                key: "TOP_SECRET_KEY_42".into(),
                down: true,
            },
            2_050,
        )
        .expect("key input");
    let ffi_key_dbg = format!("{prepared_key:?}");
    assert!(!ffi_key_dbg.contains("TOP_SECRET_KEY_42"));
}
