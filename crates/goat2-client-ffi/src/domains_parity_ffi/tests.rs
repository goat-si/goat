//! Deterministic UniFFI facade tests for `domains_parity_ffi`:
//! lock safety, re-entrant drain from wake callbacks, panic containment, `64 KiB` pull-drain batching,
//! and end-to-end parity handle verification across all five domain stores.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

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

#[test]
fn wake_signal_panic_containment_rearms_and_reentrant_drain_never_deadlocks() {
    assert_eq!(default_parity_drain_batch_bytes(), 64 * 1024);

    let handle = GitWriteStoreHandle::new("env-1".into(), "/repo".into());
    let listener = Arc::new(RecordingListener::default());
    let sub_id = handle
        .subscribe(Arc::clone(&listener) as Arc<dyn ParityChangeListener>)
        .expect("subscribe");

    // Second subscriber is refused (single-drainer invariant).
    assert_eq!(
        handle.subscribe(Arc::clone(&listener) as Arc<dyn ParityChangeListener>),
        Err(FfiParityStoreError::ListenerAlreadySubscribed)
    );

    // Trigger a panic inside the listener callback: contained, counted, and wake is re-armed!
    listener.panic_next.store(true, Ordering::SeqCst);
    handle
        .set_commit_draft("first".into(), String::new(), false)
        .expect("set draft");
    assert_eq!(handle.listener_failures(), 1);
    assert!(listener.signals.lock().expect("lock").is_empty());

    // Next mutation wakes normally because wake was re-armed after the panic.
    handle
        .set_commit_draft("second".into(), String::new(), false)
        .expect("set draft 2");
    assert_eq!(listener.signals.lock().expect("lock").len(), 1);
    assert_eq!(
        listener.signals.lock().expect("lock")[0].domain,
        FfiParityDomain::GitWrite
    );

    // Coalescing: further mutations before drain do not fire duplicate wakes.
    handle
        .set_commit_draft("third".into(), String::new(), false)
        .expect("set draft 3");
    assert_eq!(listener.signals.lock().expect("lock").len(), 1);

    // Drain in small batches then full 64 KiB budget.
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
    handle
        .subscribe(reentrant.clone() as Arc<dyn ParityChangeListener>)
        .expect("subscribe reentrant");
    handle
        .set_commit_draft("fourth".into(), String::new(), false)
        .expect("set draft 4");
    assert_eq!(reentrant.drained_events.load(Ordering::SeqCst), 1);
}

#[test]
fn poisoned_handle_fails_closed_on_subsequent_calls() {
    let handle = GitWriteStoreHandle::new("env-1".into(), "/repo".into());
    handle.poison_for_test();
    assert_eq!(handle.commit_draft(), Err(FfiParityStoreError::Poisoned));
    assert_eq!(
        handle.drain_changes(default_parity_drain_batch_bytes()),
        Err(FfiParityStoreError::Poisoned)
    );
}

#[test]
fn all_five_parity_handles_enforce_domain_invariants_end_to_end() {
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

    // 2. Notes optimistic concurrency & conflict resolution.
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

    // 5. Live View fail-closed privacy curtain + coordinate clamping.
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
    let clamped = lv
        .prepare_input_action(
            "s1".into(),
            FfiLiveViewInputAction::Tap { x: 999.0, y: -25.0 },
            2_000,
        )
        .expect("clamped tap");
    assert!(clamped.was_clamped);
    assert_eq!(
        clamped.clamped_action,
        FfiLiveViewInputAction::Tap { x: 390.0, y: 0.0 }
    );
}
