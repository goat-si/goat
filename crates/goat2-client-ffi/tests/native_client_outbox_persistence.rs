//! Durable restart persistence, typed upload wait reasons, and failed-attachment replay tests
//! for `ComposerOutboxHandle` and `NativeClientHandle` (board seq #74 / I12 wire gap).

use goat2_client_ffi::cache_shell_ffi::default_cache_shell_config;
use goat2_client_ffi::composer_outbox_ffi::{
    ComposerOutboxHandle, FfiComposerAttachment, FfiComposerDraftKey, FfiOutboxEnqueueOutcome,
    FfiOutboxEnqueueRequest, FfiOutboxEntryKind, FfiOutboxEntryStatus, FfiOutboxError,
    FfiOutboxRetryPolicy, FfiOutboxUploadedAttachment, FfiOutboxWaitReason,
};
use goat2_client_ffi::default_conversation_cache_config;
use goat2_client_ffi::native_client_ffi::{
    FfiNativeClientConfig, NativeClientHandle, default_native_client_config,
};

fn open_native_client(dir: &tempfile::TempDir) -> std::sync::Arc<NativeClientHandle> {
    let conv_path = dir.path().join("conversations.sqlite");
    let mut cfg: FfiNativeClientConfig =
        default_native_client_config(conv_path.to_string_lossy().into_owned());
    cfg.conversation_cache = default_conversation_cache_config();
    cfg.shell_cache = default_cache_shell_config();
    NativeClientHandle::new(cfg).expect("construct NativeClientHandle")
}

#[test]
fn native_client_persists_queued_and_failed_outbox_entries_across_restart() {
    let dir = tempfile::tempdir().expect("tempdir");

    {
        let client = open_native_client(&dir);
        let outbox = client.composer_outbox();
        assert_eq!(
            outbox.persistence_path().expect("persistence_path"),
            Some(
                dir.path()
                    .join("composer-outbox.json")
                    .to_string_lossy()
                    .into_owned()
            )
        );

        let enqueued = outbox
            .enqueue_outbox_entry(
                FfiOutboxEnqueueRequest {
                    entry_id: "entry-start-1".into(),
                    client_request_id: "req-start-1".into(),
                    environment_id: "env-1".into(),
                    scope_id: "pending-thread-1".into(),
                    kind: FfiOutboxEntryKind::ThreadMessage,
                    payload_json: r#"{"text":"Create thread with photo"}"#.into(),
                    attachment_paths: vec![
                        "file:///documents/t3-composer-attachments/photo-1.png".into(),
                    ],
                    tombstone_epoch: None,
                },
                1_000,
            )
            .expect("enqueue");
        assert!(matches!(enqueued, FfiOutboxEnqueueOutcome::Enqueued { .. }));

        let dispatched = outbox
            .take_ready_for_dispatch("env-1".into(), 1, 1_100, 4)
            .expect("dispatch");
        assert_eq!(dispatched.len(), 1);

        // Existing iOS/RN permanent failure string automatically classifies as typed UploadRetryExhausted.
        let failed = outbox
            .record_permanent_failure(
                "req-start-1".into(),
                1,
                "Attachment upload failed. Retry to send this message.".into(),
                1_200,
            )
            .expect("permanent failure");
        assert_eq!(failed.status, FfiOutboxEntryStatus::FailedPermanent);
        assert_eq!(
            failed.wait_reason,
            Some(FfiOutboxWaitReason::UploadRetryExhausted)
        );
    }

    // Simulate process restart on the same storage directory.
    let restarted = open_native_client(&dir);
    let entries = restarted
        .composer_outbox()
        .list_outbox_entries(Some("env-1".into()), None)
        .expect("list after restart");
    assert_eq!(
        entries.len(),
        1,
        "persisted outbox entry must reload across NativeClientHandle restart"
    );
    assert_eq!(entries[0].entry_id, "entry-start-1");
    assert_eq!(entries[0].client_request_id, "req-start-1");
    assert_eq!(entries[0].status, FfiOutboxEntryStatus::FailedPermanent);
    assert_eq!(
        entries[0].wait_reason,
        Some(FfiOutboxWaitReason::UploadRetryExhausted)
    );
    assert_eq!(
        entries[0].attachment_paths,
        vec!["file:///documents/t3-composer-attachments/photo-1.png".to_owned()]
    );
}

#[test]
fn failed_attachment_upload_persists_wait_reason_and_partial_receipts_across_restart_retry_and_ack()
{
    let dir = tempfile::tempdir().expect("tempdir");
    let store_path = dir
        .path()
        .join("composer-outbox.json")
        .to_string_lossy()
        .into_owned();
    let photo_a = "file:///documents/t3-composer-attachments/photo-a.png".to_owned();
    let doc_b = "file:///documents/t3-composer-attachments/spec-b.pdf".to_owned();

    let policy = FfiOutboxRetryPolicy {
        base_delay_ms: 1_000,
        max_delay_ms: 4_000,
        max_attempts: 2,
        jitter_basis_points: 0,
    };

    // Session 1: enqueue 2 attachments, dispatch, partial upload fails permanently -> UploadRetryExhausted.
    {
        let handle =
            ComposerOutboxHandle::open_persistent_with_retry_policy(store_path.clone(), policy)
                .expect("open persistent");
        handle
            .enqueue_outbox_entry(
                FfiOutboxEnqueueRequest {
                    entry_id: "entry-media".into(),
                    client_request_id: "req-media".into(),
                    environment_id: "env-1".into(),
                    scope_id: "pending-thr-9".into(),
                    kind: FfiOutboxEntryKind::ThreadMessage,
                    payload_json: r#"{"text":"start thread with 2 files"}"#.into(),
                    attachment_paths: vec![photo_a.clone(), doc_b.clone()],
                    tombstone_epoch: None,
                },
                10_000,
            )
            .expect("enqueue");

        let dispatched = handle
            .take_ready_for_dispatch("env-1".into(), 1, 10_100, 4)
            .expect("dispatch");
        assert_eq!(dispatched.len(), 1);

        let failed = handle
            .record_attachment_upload_failure(
                "req-media".into(),
                Some(1),
                vec![doc_b.clone()],
                vec![FfiOutboxUploadedAttachment {
                    local_path: photo_a.clone(),
                    remote_attachment_id: "host-att-a".into(),
                    uploaded_at_ms: 10_150,
                }],
                "HTTP 503 uploading spec-b.pdf".into(),
                true,
                10_200,
            )
            .expect("record upload failure");
        assert_eq!(failed.status, FfiOutboxEntryStatus::FailedPermanent);
        assert_eq!(
            failed.wait_reason,
            Some(FfiOutboxWaitReason::UploadRetryExhausted)
        );
        assert_eq!(failed.failed_attachment_paths, vec![doc_b.clone()]);
        assert_eq!(failed.uploaded_attachments.len(), 1);
        assert_eq!(
            failed.uploaded_attachments[0].remote_attachment_id,
            "host-att-a"
        );
    }

    // Session 2 (after process kill/restart): verify partial upload metadata survived, trigger manual retry,
    // replay ONLY spec-b.pdf, record upload success, and ack delivery!
    {
        let restarted =
            ComposerOutboxHandle::open_persistent_with_retry_policy(store_path.clone(), policy)
                .expect("reopen persistent");
        let entries = restarted
            .list_outbox_entries(Some("env-1".into()), Some("pending-thr-9".into()))
            .expect("list");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].status, FfiOutboxEntryStatus::FailedPermanent);
        assert_eq!(
            entries[0].wait_reason,
            Some(FfiOutboxWaitReason::UploadRetryExhausted)
        );
        assert_eq!(entries[0].failed_attachment_paths, vec![doc_b.clone()]);
        assert_eq!(entries[0].uploaded_attachments.len(), 1);
        assert_eq!(
            entries[0].uploaded_attachments[0].remote_attachment_id,
            "host-att-a"
        );
        assert_eq!(entries[0].lifetime_upload_attempts, 1);

        // User taps Retry: status returns to Queued with same client_request_id, preserving already-uploaded receipt.
        let retried = restarted
            .retry_failed_outbox_entry("entry-media".into(), 20_000)
            .expect("retry");
        assert_eq!(retried.status, FfiOutboxEntryStatus::Queued);
        assert_eq!(retried.client_request_id, "req-media");
        assert_eq!(retried.wait_reason, None);
        assert_eq!(retried.last_error, None);
        assert_eq!(retried.failed_attachment_paths, vec![doc_b.clone()]);
        assert_eq!(retried.uploaded_attachments.len(), 1);

        // Fresh process socket generation 1 dispatches cleanly.
        let dispatched = restarted
            .take_ready_for_dispatch("env-1".into(), 1, 20_100, 4)
            .expect("redispatch");
        assert_eq!(dispatched.len(), 1);

        // Uploader replays only spec-b.pdf and records receipt.
        let uploaded = restarted
            .record_attachment_upload_succeeded(
                "entry-media".into(),
                vec![FfiOutboxUploadedAttachment {
                    local_path: doc_b.clone(),
                    remote_attachment_id: "host-att-b".into(),
                    uploaded_at_ms: 20_150,
                }],
                20_150,
            )
            .expect("upload succeeded");
        assert!(uploaded.failed_attachment_paths.is_empty());
        assert_eq!(uploaded.uploaded_attachments.len(), 2);

        // Host acknowledges delivery.
        let acked = restarted
            .ack_delivered("req-media".into(), 20_200)
            .expect("ack")
            .expect("delivered entry");
        assert_eq!(acked.status, FfiOutboxEntryStatus::Delivered);
    }

    // Session 3: delivered entry stays gone and client_request_id remains deduplicated!
    let final_handle = ComposerOutboxHandle::open_persistent_with_retry_policy(store_path, policy)
        .expect("reopen after ack");
    assert!(
        final_handle
            .list_outbox_entries(None, None)
            .expect("list")
            .is_empty()
    );
    let dup = final_handle
        .enqueue_outbox_entry(
            FfiOutboxEnqueueRequest {
                entry_id: "entry-media-dup".into(),
                client_request_id: "req-media".into(),
                environment_id: "env-1".into(),
                scope_id: "pending-thr-9".into(),
                kind: FfiOutboxEntryKind::ThreadMessage,
                payload_json: r#"{"text":"dup"}"#.into(),
                attachment_paths: vec![],
                tombstone_epoch: None,
            },
            30_000,
        )
        .expect("dup enqueue");
    assert!(matches!(
        dup,
        FfiOutboxEnqueueOutcome::DuplicateIgnored {
            status: FfiOutboxEntryStatus::Delivered,
            ..
        }
    ));
}

#[test]
fn restart_reconciles_in_flight_entries_and_persists_cancel_and_tombstone_fences() {
    let dir = tempfile::tempdir().expect("tempdir");

    {
        let client = open_native_client(&dir);
        let outbox = client.composer_outbox();
        outbox
            .set_tombstone_floor("env-1".into(), 5, 500)
            .expect("tombstone floor");

        // Entry 1: InFlight when process crashes on socket generation 3.
        outbox
            .enqueue_outbox_entry(
                FfiOutboxEnqueueRequest {
                    entry_id: "e-1".into(),
                    client_request_id: "req-1".into(),
                    environment_id: "env-1".into(),
                    scope_id: "thr-1".into(),
                    kind: FfiOutboxEntryKind::ThreadMessage,
                    payload_json: r#"{"text":"first"}"#.into(),
                    attachment_paths: vec![],
                    tombstone_epoch: None,
                },
                1_000,
            )
            .expect("enqueue 1");
        outbox
            .take_ready_for_dispatch("env-1".into(), 3, 1_100, 4)
            .expect("dispatch 1");

        // Entry 2: Queued behind e-1 in FIFO order with explicit PlanUnavailable wait reason.
        outbox
            .enqueue_outbox_entry(
                FfiOutboxEnqueueRequest {
                    entry_id: "e-2".into(),
                    client_request_id: "req-2".into(),
                    environment_id: "env-1".into(),
                    scope_id: "thr-1".into(),
                    kind: FfiOutboxEntryKind::ThreadMessage,
                    payload_json: r#"{"text":"second"}"#.into(),
                    attachment_paths: vec![],
                    tombstone_epoch: None,
                },
                1_200,
            )
            .expect("enqueue 2");
        outbox
            .set_outbox_wait_reason(
                "e-2".into(),
                Some(FfiOutboxWaitReason::PlanUnavailable {
                    machine: "mac-studio".into(),
                }),
                1_250,
            )
            .expect("set wait reason");

        // Entry 3: Attempted, failed, then cancelled/deleted by user -> must NOT resurrect and req-3 stays fenced!
        outbox
            .enqueue_outbox_entry(
                FfiOutboxEnqueueRequest {
                    entry_id: "e-3".into(),
                    client_request_id: "req-3".into(),
                    environment_id: "env-1".into(),
                    scope_id: "thr-2".into(),
                    kind: FfiOutboxEntryKind::ThreadMessage,
                    payload_json: r#"{"text":"delete me"}"#.into(),
                    attachment_paths: vec![],
                    tombstone_epoch: None,
                },
                1_300,
            )
            .expect("enqueue 3");
        outbox
            .take_ready_for_dispatch("env-1".into(), 3, 1_310, 4)
            .expect("dispatch 3");
        outbox
            .record_permanent_failure("req-3".into(), 3, "server rejected".into(), 1_320)
            .expect("fail 3");
        outbox
            .cancel_outbox_entry("e-3".into(), 1_330)
            .expect("cancel 3");
    }

    // Restart NativeClientHandle and verify FIFO order, crash reconciliation, wait reasons, and fences.
    let restarted = open_native_client(&dir);
    let outbox = restarted.composer_outbox();
    let entries = outbox
        .list_outbox_entries(Some("env-1".into()), None)
        .expect("list");
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].entry_id, "e-1");
    assert_eq!(entries[0].status, FfiOutboxEntryStatus::RetryScheduled);
    assert_eq!(
        entries[0].wait_reason,
        Some(FfiOutboxWaitReason::DeliveryUncertain)
    );
    assert_eq!(entries[0].in_flight_socket_generation, None);

    assert_eq!(entries[1].entry_id, "e-2");
    assert_eq!(entries[1].status, FfiOutboxEntryStatus::Queued);
    assert_eq!(
        entries[1].wait_reason,
        Some(FfiOutboxWaitReason::PlanUnavailable {
            machine: "mac-studio".into()
        })
    );

    // Fresh process socket generation 1 dispatches only FIFO head e-1 (e-2 waits behind e-1).
    let head = outbox
        .take_ready_for_dispatch("env-1".into(), 1, 2_000, 4)
        .expect("redispatch head");
    assert_eq!(head.len(), 1);
    assert_eq!(head[0].entry_id, "e-1");

    // Retired req-3 from cancelled attempted entry stays fenced across restart.
    assert!(matches!(
        outbox.enqueue_outbox_entry(
            FfiOutboxEnqueueRequest {
                entry_id: "e-3-new".into(),
                client_request_id: "req-3".into(),
                environment_id: "env-1".into(),
                scope_id: "thr-2".into(),
                kind: FfiOutboxEntryKind::ThreadMessage,
                payload_json: r#"{"text":"reused"}"#.into(),
                attachment_paths: vec![],
                tombstone_epoch: None,
            },
            2_100,
        ),
        Err(FfiOutboxError::Conflict { .. })
    ));

    // Tombstone floor 5 survived restart and rejects offline approval at epoch <= 5.
    assert!(matches!(
        outbox.enqueue_outbox_entry(
            FfiOutboxEnqueueRequest {
                entry_id: "e-appr".into(),
                client_request_id: "req-appr".into(),
                environment_id: "env-1".into(),
                scope_id: "thr-2".into(),
                kind: FfiOutboxEntryKind::OfflineApproval,
                payload_json: r#"{"approve":true}"#.into(),
                attachment_paths: vec![],
                tombstone_epoch: Some(5),
            },
            2_110,
        ),
        Err(FfiOutboxError::TombstoneRejected { .. })
    ));

    // Ensure 0xdead10cc lifecycle quiesce still closes with 0 open connections!
    let quiesce = restarted.quiesce_and_close(20, 2_200).expect("quiesce");
    assert!(quiesce.safe_to_suspend);
    assert_eq!(quiesce.total_open_connections_after, 0);
}

#[test]
fn rebase_outbox_attachments_persists_rebased_ios_paths_and_preserves_lossless_edit() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store_path = dir
        .path()
        .join("composer-outbox.json")
        .to_string_lossy()
        .into_owned();
    let old_path = "file:///var/mobile/Containers/Data/Application/11111111-1111-4111-8111-111111111111/Documents/t3-composer-attachments/22222222-2222-4222-8222-222222222222-shot.png".to_owned();
    let new_docs = "file:///var/mobile/Containers/Data/Application/99999999-9999-4999-8999-999999999999/Documents".to_owned();
    let key = FfiComposerDraftKey {
        environment_id: "env-1".into(),
        scope_id: "thr-1".into(),
    };

    {
        let handle = ComposerOutboxHandle::open_persistent(store_path.clone()).expect("open");
        handle
            .set_draft_text(key.clone(), "screenshot".into(), 1_000)
            .expect("set draft");
        handle
            .add_attachment(
                key.clone(),
                FfiComposerAttachment {
                    attachment_id: "att-shot".into(),
                    file_path: old_path,
                    file_name: "22222222-2222-4222-8222-222222222222-shot.png".into(),
                    mime_type: "image/png".into(),
                    byte_size: 2_048,
                    sha256_hex: "a".repeat(64),
                    staged_at_ms: 1_000,
                },
                1_000,
            )
            .expect("add attachment");
        handle
            .submit_draft_to_outbox(
                key.clone(),
                "e-ios".into(),
                "req-ios".into(),
                FfiOutboxEntryKind::ThreadMessage,
                false,
                1_010,
            )
            .expect("submit draft");
    }

    // Restart into rotated iOS container UUID, rebase, then edit & commit losslessly (P1-1 proof).
    {
        let reopened = ComposerOutboxHandle::open_persistent(store_path.clone()).expect("reopen");
        assert_eq!(
            reopened
                .rebase_outbox_attachments(new_docs, 1_200)
                .expect("rebase"),
            1
        );
        let entries = reopened.list_outbox_entries(None, None).expect("list");
        assert_eq!(entries.len(), 1);
        assert!(entries[0].attachment_paths[0].contains("99999999-9999-4999-8999-999999999999"));
        assert!(
            entries[0]
                .payload_json
                .contains("99999999-9999-4999-8999-999999999999")
        );
        assert!(
            !entries[0]
                .payload_json
                .contains("11111111-1111-4111-8111-111111111111")
        );

        let edit_draft = reopened
            .begin_editing_outbox_entry(
                key.clone(),
                "e-ios".into(),
                "updated caption".into(),
                1_300,
            )
            .expect("begin edit after rebase must succeed losslessly");
        let session_id = edit_draft.edit_session_id.expect("edit_session_id");
        assert!(
            edit_draft.attachments[0]
                .file_path
                .contains("99999999-9999-4999-8999-999999999999")
        );
        reopened
            .commit_editing_outbox_entry(key, session_id, false, 1_350)
            .expect("commit edit");
    }

    let final_open = ComposerOutboxHandle::open_persistent(store_path).expect("reopen final");
    let entries = final_open.list_outbox_entries(None, None).expect("list");
    assert_eq!(entries.len(), 1);
    assert!(entries[0].payload_json.contains("updated caption"));
    assert!(
        entries[0]
            .payload_json
            .contains("99999999-9999-4999-8999-999999999999")
    );
}

#[test]
fn atomic_persistence_handles_corrupt_json_symlink_and_rolls_back_on_write_error() {
    // 1. Corrupt JSON fails closed on direct open_persistent, while NativeClientHandle::new
    // quarantines corrupt/incompatible files to `.corrupt` and boots cleanly (P1-4).
    let corrupt_dir = tempfile::tempdir().expect("tempdir");
    let corrupt_file = corrupt_dir.path().join("composer-outbox.json");
    std::fs::write(&corrupt_file, b"{not valid json").expect("write corrupt");
    assert!(matches!(
        ComposerOutboxHandle::open_persistent(corrupt_file.to_string_lossy().into_owned()),
        Err(FfiOutboxError::Persistence { .. })
    ));

    let recovered_client = open_native_client(&corrupt_dir);
    assert!(
        recovered_client
            .composer_outbox()
            .list_outbox_entries(None, None)
            .expect("list after quarantine")
            .is_empty()
    );
    assert!(
        corrupt_dir
            .path()
            .join("composer-outbox.json.corrupt")
            .is_file(),
        "corrupt outbox file should be quarantined for diagnostics"
    );
    assert!(
        !corrupt_file.exists(),
        "quarantined corrupt file should be moved out of the live path"
    );

    // Unsupported future schema_version (e.g. TestFlight rollback) is also quarantined on startup.
    let future_dir = tempfile::tempdir().expect("tempdir");
    let future_file = future_dir.path().join("composer-outbox.json");
    std::fs::write(
        &future_file,
        br#"{"schemaVersion":99,"migrationCleanupComplete":true,"tombstoneFloors":{},"entries":[],"ackedLedger":[],"retiredAttemptedRequestIds":[],"nextSequence":0}"#,
    )
    .expect("write future schema");
    let future_client = open_native_client(&future_dir);
    assert!(
        future_client
            .composer_outbox()
            .list_outbox_entries(None, None)
            .expect("list after future-schema quarantine")
            .is_empty()
    );
    assert!(
        future_dir
            .path()
            .join("composer-outbox.json.corrupt")
            .is_file()
    );

    // 2. Symlink store path STILL fails closed on Unix (never quarantined or followed).
    #[cfg(unix)]
    {
        let link_dir = tempfile::tempdir().expect("tempdir");
        let real_file = link_dir.path().join("target.json");
        std::fs::write(&real_file, b"{}").expect("write target");
        let symlink_path = link_dir.path().join("composer-outbox.json");
        std::os::unix::fs::symlink(&real_file, &symlink_path).expect("symlink");
        assert!(matches!(
            ComposerOutboxHandle::open_persistent(symlink_path.to_string_lossy().into_owned()),
            Err(FfiOutboxError::Persistence { .. })
        ));
        let conv_path = link_dir.path().join("conversations.sqlite");
        let cfg = default_native_client_config(conv_path.to_string_lossy().into_owned());
        assert!(NativeClientHandle::new(cfg).is_err());
    }

    // 3. Persistence write failure rolls back in-memory outbox AND preserves composer draft!
    let fail_dir = tempfile::tempdir().expect("tempdir");
    let store_path = fail_dir.path().join("composer-outbox.json");
    let handle = ComposerOutboxHandle::open_persistent(store_path.to_string_lossy().into_owned())
        .expect("open lazy");

    let key = FfiComposerDraftKey {
        environment_id: "env-1".into(),
        scope_id: "thr-1".into(),
    };
    handle
        .set_draft_text(key.clone(), "do not lose my draft".into(), 1_000)
        .expect("set draft");

    // Turn the target path into a directory so save_snapshot fails before commit.
    std::fs::create_dir(&store_path).expect("create blocking dir");
    let err = handle.submit_draft_to_outbox(
        key.clone(),
        "entry-rollback".into(),
        "req-rollback".into(),
        FfiOutboxEntryKind::ThreadMessage,
        false,
        1_100,
    );
    assert!(matches!(err, Err(FfiOutboxError::Persistence { .. })));

    // In-memory outbox was rolled back AND composer draft was NOT cleared!
    assert!(
        handle
            .list_outbox_entries(None, None)
            .expect("list")
            .is_empty()
    );
    let draft = handle
        .get_draft(key)
        .expect("get draft")
        .expect("draft preserved");
    assert_eq!(draft.text, "do not lose my draft");

    // No orphan temp files remain in the directory.
    let leftover_tmps: Vec<_> = std::fs::read_dir(fail_dir.path())
        .expect("read_dir")
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
        .collect();
    assert!(
        leftover_tmps.is_empty(),
        "leftover tmp files: {leftover_tmps:?}"
    );
}
