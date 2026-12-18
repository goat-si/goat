use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crate::composer_outbox_ffi::{
    ComposerOutboxHandle, ComposerOutboxWakeListener, FfiComposerAttachment, FfiComposerDraftKey,
    FfiComposerInteractionMode, FfiComposerModelSelection, FfiComposerOutboxWakeSignal,
    FfiComposerTriggerKind, FfiOutboxEnqueueOutcome, FfiOutboxEntryKind, FfiOutboxEntryStatus,
    FfiOutboxError, FfiReasoningEffort, composer_extract_trigger,
    composer_rebase_ios_attachment_path, composer_replace_trigger_token,
};
use crate::listener::ListenerError;

struct RecordingListener {
    wakes: AtomicU64,
    should_panic: Mutex<bool>,
    reentrant_handle: Mutex<Option<Arc<ComposerOutboxHandle>>>,
}

impl Default for RecordingListener {
    fn default() -> Self {
        Self {
            wakes: AtomicU64::new(0),
            should_panic: Mutex::new(false),
            reentrant_handle: Mutex::new(None),
        }
    }
}

impl ComposerOutboxWakeListener for RecordingListener {
    fn on_composer_outbox_wake(
        &self,
        _signal: FfiComposerOutboxWakeSignal,
    ) -> Result<(), ListenerError> {
        self.wakes.fetch_add(1, Ordering::Relaxed);
        if *self.should_panic.lock().unwrap() {
            panic!("foreign composer/outbox listener panic");
        }
        if let Some(handle) = self.reentrant_handle.lock().unwrap().clone() {
            let _ = handle.drain_composer_changes(0);
            let _ = handle.drain_outbox_changes(0);
        }
        Ok(())
    }
}

#[test]
fn atomic_submit_draft_to_outbox_dedup_fifo_and_wake_containment() {
    let handle = ComposerOutboxHandle::new();
    let listener = Arc::new(RecordingListener::default());
    let sub = handle
        .subscribe_wake(Arc::clone(&listener) as Arc<dyn ComposerOutboxWakeListener>)
        .unwrap();

    let key = FfiComposerDraftKey {
        environment_id: "env-1".into(),
        scope_id: "thr-1".into(),
    };
    handle
        .set_draft_text(key.clone(), "Ship M1-E".into(), 1_000)
        .unwrap();
    handle
        .set_model_selection(
            key.clone(),
            FfiComposerModelSelection {
                provider_instance_id: "codex".into(),
                model_id: "gpt-6.3-astra".into(),
                reasoning_effort: Some(FfiReasoningEffort::High),
                interaction_mode: FfiComposerInteractionMode::Default,
            },
            1_010,
        )
        .unwrap();
    handle
        .add_attachment(
            key.clone(),
            FfiComposerAttachment {
                attachment_id: "a1".into(),
                file_path: "file:///documents/t3-composer-attachments/a1.png".into(),
                file_name: "a1.png".into(),
                mime_type: "image/png".into(),
                byte_size: 1_024,
                sha256_hex: "b".repeat(64),
                staged_at_ms: 1_020,
            },
            1_020,
        )
        .unwrap();

    // Coalesced into a single wake until drained.
    assert_eq!(listener.wakes.load(Ordering::Relaxed), 1);
    let c_batch = handle.drain_composer_changes(0).unwrap();
    assert!(!c_batch.changes.is_empty());
    assert!(!c_batch.has_more);

    // Atomic submit validates draft, enqueues to outbox, and clears draft keeping model selection.
    let submitted = handle
        .submit_draft_to_outbox(
            key.clone(),
            "entry-1".into(),
            "req-1".into(),
            FfiOutboxEntryKind::ThreadMessage,
            true,
            1_100,
        )
        .unwrap();
    assert!(submitted.draft_cleared);
    assert!(matches!(
        submitted.enqueue_outcome,
        FfiOutboxEnqueueOutcome::Enqueued { .. }
    ));

    let draft_after = handle.get_draft(key.clone()).unwrap().unwrap();
    assert!(draft_after.text.is_empty());
    assert!(draft_after.attachments.is_empty());
    assert!(draft_after.model_selection.is_some());

    // Submitting an empty draft fails cleanly.
    assert!(matches!(
        handle.submit_draft_to_outbox(
            key.clone(),
            "entry-empty".into(),
            "req-empty".into(),
            FfiOutboxEntryKind::ThreadMessage,
            true,
            1_150,
        ),
        Err(FfiOutboxError::InvalidInput { .. })
    ));

    // Dispatch, reconnect, and ack.
    let dispatched = handle
        .take_ready_for_dispatch("env-1".into(), 1, 1_200, 4)
        .unwrap();
    assert_eq!(dispatched.len(), 1);
    assert_eq!(dispatched[0].status, FfiOutboxEntryStatus::InFlight);

    let reconciled = handle
        .on_socket_reconnected("env-1".into(), 2, 1_300)
        .unwrap();
    assert_eq!(reconciled.len(), 1);
    assert_eq!(reconciled[0].status, FfiOutboxEntryStatus::RetryScheduled);

    let acked = handle
        .ack_delivered("req-1".into(), 1_400)
        .unwrap()
        .unwrap();
    assert_eq!(acked.status, FfiOutboxEntryStatus::Delivered);

    // Drain both queues to re-arm wake, then test panic containment + re-entrancy.
    handle.drain_composer_changes(0).unwrap();
    handle.drain_outbox_changes(0).unwrap();

    *listener.should_panic.lock().unwrap() = true;
    handle
        .set_draft_text(key.clone(), "panic test".into(), 1_500)
        .unwrap();
    assert_eq!(handle.handle_stats().unwrap().listener_failures, 1);

    *listener.should_panic.lock().unwrap() = false;
    *listener.reentrant_handle.lock().unwrap() = Some(Arc::clone(&handle));
    handle
        .set_draft_text(key, "reentrant drain".into(), 1_600)
        .unwrap();
    let stats = handle.handle_stats().unwrap();
    assert_eq!(stats.composer_pending_changes, 0);
    assert_eq!(stats.outbox_pending_changes, 0);

    assert!(handle.unsubscribe_wake(sub));
}

#[test]
fn standalone_trigger_and_ios_rebase_exports_work() {
    let m = composer_extract_trigger("Ping @bot now".into(), 9).unwrap();
    assert_eq!(m.kind, FfiComposerTriggerKind::Mention);
    assert_eq!(m.query, "bot");

    let replaced = composer_replace_trigger_token(
        "Ping @bot now".into(),
        m.range_start_utf16,
        m.range_end_utf16,
        "@ops-bot".into(),
        true,
        true,
    );
    assert_eq!(replaced.text, "Ping @ops-bot now");

    let rebased = composer_rebase_ios_attachment_path(
        "file:///var/mobile/Containers/Data/Application/11111111-1111-4111-8111-111111111111/Documents/t3-composer-attachments/22222222-2222-4222-8222-222222222222-log.txt".into(),
        "file:///var/mobile/Containers/Data/Application/99999999-9999-4999-8999-999999999999/Documents".into(),
    )
    .unwrap();
    assert!(rebased.contains("99999999-9999-4999-8999-999999999999"));
}
