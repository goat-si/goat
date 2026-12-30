use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crate::composer_outbox_ffi::{
    ComposerOutboxHandle, ComposerOutboxWakeListener, FfiComposerAttachment, FfiComposerDraftKey,
    FfiComposerInteractionMode, FfiComposerModelSelection, FfiComposerOutboxWakeSignal,
    FfiComposerTriggerKind, FfiOutboxEnqueueOutcome, FfiOutboxEntryKind, FfiOutboxEntryStatus,
    FfiOutboxError, FfiReasoningEffort, FfiSubmitDraftOutcome, composer_extract_trigger,
    composer_rebase_ios_attachment_path, composer_replace_trigger_token,
};
use crate::composer_subagent_ffi::*;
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

fn draft_key(environment_id: &str) -> FfiComposerDraftKey {
    FfiComposerDraftKey {
        environment_id: environment_id.into(),
        scope_id: "thr-1".into(),
    }
}

fn attachment(id: &str, file_name: &str, mime_type: &str, at_ms: u64) -> FfiComposerAttachment {
    FfiComposerAttachment {
        attachment_id: id.into(),
        file_path: format!("file:///documents/t3-composer-attachments/{file_name}"),
        file_name: file_name.into(),
        mime_type: mime_type.into(),
        byte_size: 128,
        sha256_hex: "c".repeat(64),
        staged_at_ms: at_ms,
    }
}

fn submit(
    handle: &ComposerOutboxHandle,
    key: &FfiComposerDraftKey,
    entry_id: &str,
    request_id: &str,
    preserve_model_selection: bool,
    at_ms: u64,
) -> Result<FfiSubmitDraftOutcome, FfiOutboxError> {
    let kind = FfiOutboxEntryKind::ThreadMessage;
    let (entry_id, request_id) = (entry_id.into(), request_id.into());
    handle.submit_draft_to_outbox(
        key.clone(),
        entry_id,
        request_id,
        kind,
        preserve_model_selection,
        at_ms,
    )
}

#[test]
fn atomic_submit_draft_to_outbox_dedup_fifo_and_wake_containment() {
    let handle = ComposerOutboxHandle::new();
    let listener = Arc::new(RecordingListener::default());
    let sub = handle
        .subscribe_wake(Arc::clone(&listener) as Arc<dyn ComposerOutboxWakeListener>)
        .unwrap();

    let key = draft_key("env-1");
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
            attachment("a1", "a1.png", "image/png", 1_020),
            1_020,
        )
        .unwrap();

    // Coalesced into a single wake until drained.
    assert_eq!(listener.wakes.load(Ordering::Relaxed), 1);
    let c_batch = handle.drain_composer_changes(0).unwrap();
    assert!(!c_batch.changes.is_empty());
    assert!(!c_batch.has_more);

    // Atomic submit validates draft, enqueues to outbox, and clears draft keeping model selection.
    let submitted = submit(&handle, &key, "entry-1", "req-1", true, 1_100).unwrap();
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
        submit(&handle, &key, "entry-empty", "req-empty", true, 1_150),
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

#[test]
fn independent_queue_wake_arming_never_starves_across_interleaved_drains() {
    let handle = ComposerOutboxHandle::new();
    let listener = Arc::new(RecordingListener::default());
    handle
        .subscribe_wake(Arc::clone(&listener) as Arc<dyn ComposerOutboxWakeListener>)
        .unwrap();

    let key = draft_key("env-1");
    handle
        .set_draft_text(key.clone(), "first".into(), 1_000)
        .unwrap();
    // Drain composer first, then submit -> both queues get changes and wake fires.
    handle.drain_composer_changes(0).unwrap();
    let wakes_before_submit = listener.wakes.load(Ordering::Relaxed);

    submit(&handle, &key, "e-1", "req-1", false, 1_100).unwrap();
    assert_eq!(
        listener.wakes.load(Ordering::Relaxed),
        wakes_before_submit + 1
    );

    // Interleaved drain: drain composer only (outbox still pending).
    assert!(!handle.drain_composer_changes(0).unwrap().has_more);

    // New composer mutation BEFORE outbox drain MUST fire a fresh wake immediately.
    handle
        .set_draft_text(key.clone(), "between drains".into(), 1_200)
        .unwrap();
    assert_eq!(
        listener.wakes.load(Ordering::Relaxed),
        wakes_before_submit + 2
    );

    // Draining outbox now re-arms outbox without touching composer's state.
    assert!(!handle.drain_outbox_changes(0).unwrap().has_more);
    assert!(!handle.drain_composer_changes(0).unwrap().has_more);

    // Repeating identical submit returns DuplicateIgnored cleanly even after draft cleared.
    let dup = submit(&handle, &key, "e-1-dup", "req-1", false, 1_300).unwrap();
    assert!(!dup.draft_cleared);
    assert!(matches!(
        dup.enqueue_outcome,
        FfiOutboxEnqueueOutcome::DuplicateIgnored { .. }
    ));
}

#[test]
fn editing_queued_entry_blocks_dispatch_until_atomic_commit_or_cancel() {
    let handle = ComposerOutboxHandle::new();
    let key = draft_key("env-1");
    handle
        .set_draft_text(key.clone(), "original".into(), 1_000)
        .unwrap();
    submit(&handle, &key, "e-edit", "req-edit", false, 1_050).unwrap();

    // Begin editing reserves the queued outbox entry -> dispatch MUST skip it.
    let edit_draft = handle
        .begin_editing_outbox_entry(key.clone(), "e-edit".into(), "updated text".into(), 1_100)
        .unwrap();
    let session_id = edit_draft.edit_session_id.expect("edit_session_id");
    assert!(
        handle
            .take_ready_for_dispatch("env-1".into(), 1, 1_150, 4)
            .unwrap()
            .is_empty()
    );

    // Calling submit_draft_to_outbox while editing MUST fail with Conflict.
    assert!(matches!(
        submit(&handle, &key, "new-id", "new-req", false, 1_160),
        Err(FfiOutboxError::Conflict { .. })
    ));

    // Token-verified commit updates payload, clears reservation & draft, and unlocks dispatch.
    let committed = handle
        .commit_editing_outbox_entry(key, session_id, false, 1_200)
        .unwrap();
    assert!(committed.draft_cleared);

    let dispatched = handle
        .take_ready_for_dispatch("env-1".into(), 1, 1_250, 4)
        .unwrap();
    assert_eq!(dispatched.len(), 1);
    assert_eq!(dispatched[0].entry_id, "e-edit");
    assert!(dispatched[0].payload_json.contains("updated text"));
}

struct ReentrantDropComposerListener {
    handle: Arc<ComposerOutboxHandle>,
    dropped: Arc<AtomicU64>,
}

impl ComposerOutboxWakeListener for ReentrantDropComposerListener {
    fn on_composer_outbox_wake(
        &self,
        _signal: FfiComposerOutboxWakeSignal,
    ) -> Result<(), ListenerError> {
        Ok(())
    }
}

impl Drop for ReentrantDropComposerListener {
    fn drop(&mut self) {
        let _ = self.handle.unsubscribe_wake(999);
        self.dropped.fetch_add(1, Ordering::Relaxed);
    }
}

#[test]
fn composer_outbox_handle_releases_foreign_listeners_outside_mutex() {
    let handle = ComposerOutboxHandle::new();
    let dropped = Arc::new(AtomicU64::new(0));

    let sub1 = handle
        .subscribe_wake(Arc::new(ReentrantDropComposerListener {
            handle: Arc::clone(&handle),
            dropped: Arc::clone(&dropped),
        }))
        .unwrap();
    let sub2 = handle
        .subscribe_wake(Arc::new(ReentrantDropComposerListener {
            handle: Arc::clone(&handle),
            dropped: Arc::clone(&dropped),
        }))
        .unwrap();
    assert_ne!(sub1, sub2);
    assert_eq!(dropped.load(Ordering::Relaxed), 1);

    assert!(handle.unsubscribe_wake(sub2));
    assert_eq!(dropped.load(Ordering::Relaxed), 2);
}

#[test]
fn edit_reservations_enforce_env_scope_cancel_invalidation_and_hydrate_original_attachments() {
    let handle = ComposerOutboxHandle::new();
    let key_a = draft_key("env-A");
    let key_b = draft_key("env-B");

    // Enqueue message in env-A with original.txt attachment.
    handle
        .set_draft_text(key_a.clone(), "orig msg".into(), 1_000)
        .unwrap();
    handle
        .add_attachment(
            key_a.clone(),
            attachment("att-orig", "original.txt", "text/plain", 1_000),
            1_000,
        )
        .unwrap();
    submit(&handle, &key_a, "entry-A", "req-A", false, 1_010).unwrap();

    // User starts writing an unrelated unsent draft in env-A with other-draft.txt.
    handle
        .set_draft_text(key_a.clone(), "unrelated draft".into(), 1_020)
        .unwrap();
    handle
        .add_attachment(
            key_a.clone(),
            attachment("att-other", "other-draft.txt", "text/plain", 1_020),
            1_020,
        )
        .unwrap();

    // 1) Cross-env edit from env-B MUST be rejected with zero spurious outbox changes.
    handle.drain_outbox_changes(0).unwrap();
    assert!(matches!(
        handle.begin_editing_outbox_entry(key_b, "entry-A".into(), "hijack".into(), 1_030),
        Err(FfiOutboxError::Conflict { .. })
    ));
    assert_eq!(handle.handle_stats().unwrap().outbox_pending_changes, 0);

    // 2) Legitimate edit in env-A hydrates original.txt (NOT other-draft.txt!) and stashes unrelated draft.
    let edit_state = handle
        .begin_editing_outbox_entry(key_a.clone(), "entry-A".into(), "edited msg".into(), 1_040)
        .unwrap();
    assert_eq!(edit_state.attachments.len(), 1);
    assert_eq!(edit_state.attachments[0].file_name, "original.txt");

    // Failed second edit on same entry MUST NOT release active reservation.
    assert!(matches!(
        handle.begin_editing_outbox_entry(key_a.clone(), "entry-A".into(), "dup".into(), 1_045),
        Err(FfiOutboxError::Conflict { .. })
    ));
    assert!(
        handle
            .take_ready_for_dispatch("env-A".into(), 1, 1_050, 4)
            .unwrap()
            .is_empty()
    );

    // 3) Commit edit with exact token -> dispatches edited msg WITH original.txt, and restores unrelated draft!
    let edit_session_id = edit_state.edit_session_id.expect("edit_session_id");
    handle
        .commit_editing_outbox_entry(key_a.clone(), edit_session_id, false, 1_060)
        .unwrap();
    let restored_draft = handle.get_draft(key_a.clone()).unwrap().unwrap();
    assert_eq!(restored_draft.text, "unrelated draft");
    assert_eq!(restored_draft.attachments.len(), 1);
    assert_eq!(restored_draft.attachments[0].file_name, "other-draft.txt");

    let dispatched = handle
        .take_ready_for_dispatch("env-A".into(), 1, 1_070, 4)
        .unwrap();
    assert_eq!(dispatched.len(), 1);
    assert!(dispatched[0].payload_json.contains("edited msg"));
    assert_eq!(
        dispatched[0].attachment_paths,
        vec!["file:///documents/t3-composer-attachments/original.txt".to_owned()]
    );

    // 4) Cancelling a reserved entry invalidates its edit session so reusing entry_id cannot be overwritten.
    submit(&handle, &key_a, "reusable-id", "req-first", false, 1_080).unwrap();
    handle
        .begin_editing_outbox_entry(key_a.clone(), "reusable-id".into(), "editing".into(), 1_090)
        .unwrap();
    handle
        .cancel_outbox_entry("reusable-id".into(), 1_100)
        .unwrap();
    // Stale edit session is gone; draft was cleared since no pre-edit draft existed.
    assert!(handle.get_draft(key_a.clone()).unwrap().is_none());

    // Enqueue a brand-new message reusing `reusable-id` with `req-second`.
    handle
        .set_draft_text(key_a.clone(), "brand new msg".into(), 1_110)
        .unwrap();
    submit(&handle, &key_a, "reusable-id", "req-second", false, 1_120).unwrap();
    let listed = handle
        .list_outbox_entries(Some("env-A".into()), Some("thr-1".into()))
        .unwrap();
    let newest = listed.iter().find(|e| e.entry_id == "reusable-id").unwrap();
    assert_eq!(newest.client_request_id, "req-second");
    assert!(newest.payload_json.contains("brand new msg"));
}

#[test]
fn a_draft_goes_from_links_to_wire_records_and_back() {
    let code = composer_closed_code_ranges("한 `x`".into());
    assert_eq!(code, [FfiUtf16Range { start: 2, end: 5 }]);
    let app_id = composer_app_context_id("com.a".into()).unwrap();
    let draft = format!(
        "[@Phone](capability:phone) [창](thread:x) [Bot: 셔플](thread:thr_a) [A](goat-context://v1/capability/{app_id})"
    );
    let links = composer_context_links(draft.clone());
    assert_eq!(links[0].capability, Some(FfiComposerCapabilityKind::Phone));
    let mut records: Vec<_> = links.into_iter().filter_map(|link| link.record).collect();
    records[0].machine_node_id = Some("node-1".into());

    let path = FfiComposerSendPath::StartThread;
    let options = FfiComposerSendSerializeOptions {
        structured_records: true,
        keep_thread_links: true,
        target_environment_id: None,
    };
    let sent = composer_prepare_message_for_send(path, draft, records, options).unwrap();
    assert_eq!(sent.remote_thread_machine_names, ["node-1"]);
    assert!(
        sent.text
            .contains("[Bot: 셔플](thread:thr_a) [@A](app:com.a)\n\n<goat_context")
    );
    let json = sent.context_records_json;
    assert_eq!(composer_validate_context_records(json.clone()), Ok(2));
    let saved = composer_decode_context_records(json.clone()).unwrap();
    assert_eq!(
        composer_encode_context_records(saved.clone()).unwrap(),
        json
    );
    let app = composer_format_context_reference(saved[1].clone());
    assert_eq!(app.as_deref(), Some("[@A](app:com.a)"));
    assert_eq!(
        composer_link_plain_mentions("@a!".into(), saved),
        "[@A](app:com.a)!"
    );

    let machine = |node: &str, name: &str| {
        composer_remote_machine_ref(node.into(), Some(name.into()), Some("here".into()))
    };
    assert_eq!(
        machine("n1", &"🚀".repeat(150)).unwrap().name,
        "🚀".repeat(128)
    );
    assert_eq!(machine("n1", "\u{feff}").unwrap().name, "n1");
    assert!(machine("here", "Mac").is_none() && machine("no de", "Mac").is_none());

    let id = composer_context_mention_id("tab".into(), "t/1".into());
    let tab = composer_serialize_tab_link("문서".into(), id).unwrap();
    assert_eq!(composer_context_plain_text(tab), "문서");
    assert_eq!(
        composer_app_id_of_context_id(app_id).as_deref(),
        Some("com.a")
    );
    let bad = composer_decode_context_records("{}".into());
    assert!(matches!(
        bad,
        Err(FfiComposerContextError::InvalidField { .. })
    ));
}
