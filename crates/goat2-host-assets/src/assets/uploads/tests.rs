use super::*;

fn fixture() -> (
    tempfile::TempDir,
    Arc<AttachmentUploads>,
    ThreadId,
    ThreadId,
) {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let threads = dir.path().join("threads");
    let thread = ThreadId::from("thread");
    // A real thread of the store: writes into its folder go through the store's write gate.
    {
        use crate::store::ThreadStore;
        let engine: goat2_contracts::EngineConfig = serde_json::from_value(serde_json::json!({
            "providerInstanceId": "codex",
            "modelSelection": {"instanceId": "codex", "model": "test"},
            "runtimeMode": "full-access",
            "cwd": "/tmp"
        }))
        .unwrap();
        store
            .create(
                &thread,
                goat2_contracts::ThreadCreated {
                    capability_ceiling: None,
                    kind: goat2_contracts::ThreadKind::User,
                    title: "uploads".into(),
                    project_id: None,
                    bot_id: None,
                    parent: None,
                    launched_by: None,
                    side_chat_of: None,
                    forked_from: None,
                    engine_ref: None,
                    workspace: None,
                    client_request_id: None,
                    request_hash: None,
                    engine,
                    follow_up_mode: goat2_contracts::FollowUpMode::Steer,
                    bot_work_kind: None,
                    google_workspace_connectors: None,
                },
            )
            .unwrap();
    }
    let assets = Arc::new(AssetService::new(threads.clone(), Arc::new(store), None));
    let uploads = Arc::new(AttachmentUploads::new(threads, assets, Arc::new(|| 1000)));
    (dir, uploads, thread, ThreadId::from("caller"))
}

fn sized(size_bytes: u64) -> AttachmentUploadRequest {
    AttachmentUploadRequest::File {
        name: "x.txt".into(),
        mime_type: "text/plain".into(),
        size_bytes,
    }
}

fn request() -> AttachmentUploadRequest {
    sized(3)
}

async fn put(
    service: &Arc<AttachmentUploads>,
    url: &AttachmentUploadUrl,
    body: &str,
) -> Result<ChatAttachment, UploadError> {
    let token = url.relative_url.rsplit('/').next().unwrap().to_owned();
    let (service, body) = (service.clone(), body.to_owned());
    service.put(token, None, body.into()).await
}

/// A person may send any file.
#[tokio::test]
async fn an_agents_file_with_a_turn_id_is_not_stored() {
    let (_dir, service, thread, caller) = fixture();
    let id = goat2_engine_api::goat_turn::new_goat_turn();
    let agent = (service.create_for_caller(&thread, &caller, "a", sized(42))).unwrap();
    assert_eq!(put(&service, &agent, &id).await, Err(UploadError::TurnId));
    let person = service.create(Some(&thread), "p", sized(42)).unwrap();
    assert!(put(&service, &person, &id).await.is_ok());
}

#[tokio::test]
async fn pending_discard_replay_and_send_claim() {
    let (_dir, service, thread, caller) = fixture();
    let other = ThreadId::from("other");
    let ui = service.create(Some(&thread), "ui", request()).unwrap();
    let url = service
        .create_for_caller(&thread, &caller, "key", request())
        .unwrap();
    assert_eq!(service.pending(&thread, &caller).len(), 1);
    assert!(!service.pending(&thread, &caller)[0].uploaded);
    assert!(service.pending(&thread, &other).is_empty());
    assert_eq!(
        service.discard(&thread, &caller, "missing"),
        Err(DiscardError::NotFound)
    );
    assert_eq!(
        service.discard(&thread, &caller, &ui.attachment_id),
        Err(DiscardError::NotOwner)
    );
    let attachment = put(&service, &url, "abc").await.unwrap();
    assert!(service.pending(&thread, &caller)[0].uploaded);
    let blob = attachment.blob.as_ref().unwrap();
    let path = service.thread_dir(&thread).unwrap().join(&blob.path);
    assert!(path.is_file());
    service
        .discard(&thread, &caller, &url.attachment_id)
        .unwrap();
    assert!(!path.exists());
    assert!(
        service
            .assets
            .read_thread_blob(&thread, &url.attachment_id)
            .is_err()
    );
    assert!(service.pending(&thread, &caller).is_empty());
    assert_eq!(
        service.discard(&thread, &caller, &url.attachment_id),
        Err(DiscardError::Discarded)
    );
    assert!(matches!(
        service.resolve_for_send(Some(&thread), &[attachment], true, Some("send")),
        Err(ResolveError::NotUploaded)
    ));
    let replay = service
        .create_for_caller(&thread, &caller, "key", request())
        .unwrap();
    assert_eq!(replay.attachment_id, url.attachment_id);
    assert_eq!(replay.expires_at, 0);
    assert_eq!(
        service.create_for_caller(
            &thread,
            &caller,
            "key",
            AttachmentUploadRequest::File {
                name: "other".into(),
                mime_type: "text/plain".into(),
                size_bytes: 3
            }
        ),
        Err(CreateError::Conflict)
    );
    service.sweep();
    assert_eq!(
        service
            .create_for_caller(&thread, &caller, "key", request())
            .unwrap()
            .attachment_id,
        url.attachment_id
    );
}

/// The sent marks one send makes are its own: it reports them, and only they are undone,
/// only while still that send's (same key, same time, no other input named the upload since).
#[tokio::test]
async fn a_refused_send_undoes_only_its_own_sent_marks() {
    let (_dir, service, thread, caller) = fixture();
    let mut ids = Vec::new();
    let mut sent = Vec::new();
    for key in ["k1", "k2", "k3"] {
        let url = service
            .create_for_caller(&thread, &caller, key, request())
            .unwrap();
        sent.push(put(&service, &url, "abc").await.unwrap());
        ids.push(url.attachment_id);
    }
    let pending = |s: &AttachmentUploads| {
        let mut p: Vec<String> = s
            .pending(&thread, &caller)
            .into_iter()
            .map(|p| p.attachment_id)
            .collect();
        p.sort();
        p
    };
    let mut all = ids.clone();
    all.sort();
    // A refused send: its mark is reported and undone.
    let first = service
        .resolve_for_send(Some(&thread), &sent[..1], true, Some("a"))
        .unwrap();
    assert_eq!(first.marked, vec![ids[0].clone()]);
    assert_eq!(pending(&service).len(), 2);
    // Another key or another time leaves it.
    service.undo_sent(&thread, &first.marked, "b", first.marked_at);
    service.undo_sent(&thread, &first.marked, "a", first.marked_at + 1);
    assert_eq!(pending(&service).len(), 2);
    service.undo_sent(&thread, &first.marked, "a", first.marked_at);
    assert_eq!(pending(&service), all);
    assert_eq!(service.discard(&thread, &caller, &ids[2]), Ok(()));
    // An accepted send keeps its mark; a refused retry with the same key marks nothing new,
    // so it undoes nothing (a replay never undoes an earlier success).
    let accepted = service
        .resolve_for_send(Some(&thread), &sent[..1], true, Some("a"))
        .unwrap();
    assert_eq!(accepted.marked, vec![ids[0].clone()]);
    let retry = service
        .resolve_for_send(Some(&thread), &sent[..1], true, Some("a"))
        .unwrap();
    assert!(retry.marked.is_empty());
    service.undo_sent(&thread, &retry.marked, "a", retry.marked_at);
    assert_eq!(pending(&service), vec![ids[1].clone()]);
    // A re-send of a sent upload with a new one: only the new one is this send's mark.
    let resend = service
        .resolve_for_send(Some(&thread), &sent[..2], true, Some("c"))
        .unwrap();
    assert_eq!(resend.marked, vec![ids[1].clone()]);
    service.undo_sent(&thread, &resend.marked, "c", resend.marked_at);
    assert_eq!(pending(&service), vec![ids[1].clone()]);
    assert_eq!(
        service.discard(&thread, &caller, &ids[0]),
        Err(DiscardError::Sent)
    );
    // Two sends name one unsent upload before either answers: the mark is shared, so the
    // first one's refusal keeps it (the second's line may name it).
    let one = service
        .resolve_for_send(Some(&thread), &sent[1..2], true, Some("d"))
        .unwrap();
    let two = service
        .resolve_for_send(Some(&thread), &sent[1..2], true, Some("e"))
        .unwrap();
    assert!(two.marked.is_empty());
    service.undo_sent(&thread, &one.marked, "d", one.marked_at);
    assert!(pending(&service).is_empty());
}

#[tokio::test]
async fn discarded_during_publish_removes_published_bytes() {
    let (_dir, service, thread, caller) = fixture();
    let url = service
        .create_for_caller(&thread, &caller, "race", request())
        .unwrap();
    let hold = SettleHold::default();
    *service.publish_hold.lock().unwrap() = Some(hold.clone());
    let token = url.relative_url.rsplit('/').next().unwrap().to_owned();
    let worker = tokio::spawn(
        service
            .clone()
            .put(token, Some(3), axum::body::Body::from("abc")),
    );
    let start = std::time::Instant::now();
    while hold.waiting() == 0 {
        assert!(start.elapsed() < Duration::from_secs(10));
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    // The publish holds the thread's write gate (goat2_win_store_write_gate), so a discard
    // arriving now waits for it instead of racing it, then removes what was published. Every
    // wait is bounded: a lock cycle fails the test instead of hanging it.
    let (tx, rx) = std::sync::mpsc::channel();
    {
        let (service, thread, caller, id) = (
            service.clone(),
            thread.clone(),
            caller.clone(),
            url.attachment_id.clone(),
        );
        std::thread::spawn(move || {
            let _ = tx.send(service.discard(&thread, &caller, &id));
        });
    }
    assert!(
        rx.recv_timeout(Duration::from_millis(300)).is_err(),
        "the discard waits while the publish holds the write gate"
    );
    hold.release();
    let published = tokio::time::timeout(Duration::from_secs(30), worker)
        .await
        .expect("the publish finished")
        .unwrap();
    assert!(published.is_ok(), "{published:?}");
    rx.recv_timeout(Duration::from_secs(30))
        .expect("the discard ran once the publish released the gate")
        .unwrap();
    assert!(
        !service
            .thread_dir(&thread)
            .unwrap()
            .join("blobs")
            .join(format!("{}.txt", url.attachment_id))
            .exists()
    );
    assert!(
        service
            .assets
            .read_thread_blob(&thread, &url.attachment_id)
            .is_err()
    );
}

#[tokio::test]
async fn a_second_put_meeting_a_binding_keeps_the_first_puts_file() {
    let (_dir, service, thread, _caller) = fixture();
    let url = service.create(None, "draft", request()).unwrap();
    let token = url.relative_url.rsplit('/').next().unwrap().to_owned();
    let attachment = service
        .clone()
        .put(token.clone(), Some(3), axum::body::Body::from("abc"))
        .await
        .unwrap();
    let draft_file = service
        .thread_dir(&draft_id())
        .unwrap()
        .join(&attachment.blob.as_ref().unwrap().path);
    assert!(draft_file.is_file());
    // PUT2 with the same token streams the same bytes and waits before the record step.
    let hold = SettleHold::default();
    *service.publish_hold.lock().unwrap() = Some(hold.clone());
    let worker = tokio::spawn(
        service
            .clone()
            .put(token, Some(3), axum::body::Body::from("abc")),
    );
    let start = std::time::Instant::now();
    while hold.waiting() == 0 {
        assert!(start.elapsed() < Duration::from_secs(10));
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    // A send marks the draft binding, then stops before copying the bytes (a crash there).
    *service.bind_failpoint.lock().unwrap() = Some((BindStep::AfterMark, true));
    let _ = service.resolve_for_send(
        Some(&thread),
        std::slice::from_ref(&attachment),
        true,
        Some("send"),
    );
    *service.bind_failpoint.lock().unwrap() = None;
    hold.release();
    assert!(matches!(worker.await.unwrap(), Err(UploadError::NotFound)));
    // The draft's only copy stays, so the binding can still finish.
    assert!(draft_file.is_file());
    assert!(
        service
            .resolve_for_send(Some(&thread), &[attachment], true, Some("send"))
            .is_ok()
    );
}
#[test]
fn discard_refusals_preserve_records() {
    let (_dir, service, thread, caller) = fixture();
    let sent = service
        .create_for_caller(&thread, &caller, "sent", request())
        .unwrap();
    let swept = service
        .create_for_caller(&thread, &caller, "swept", request())
        .unwrap();
    let broken = service
        .create_for_caller(&thread, &caller, "broken", request())
        .unwrap();
    let dir = service.thread_dir(&thread).unwrap();
    let mut record = AttachmentUploads::read_record(&dir).unwrap();
    record.uploads.get_mut(&sent.attachment_id).unwrap().sent_at = Some(1);
    record
        .uploads
        .get_mut(&swept.attachment_id)
        .unwrap()
        .swept_at = Some(1);
    AttachmentUploads::write_record(&dir, &record).unwrap();
    assert_eq!(
        service.discard(&thread, &caller, &sent.attachment_id),
        Err(DiscardError::Sent)
    );
    assert_eq!(
        service.discard(&thread, &caller, &swept.attachment_id),
        Err(DiscardError::Swept)
    );
    assert_eq!(service.pending(&thread, &caller).len(), 1);
    let path = dir
        .join("blobs")
        .join(format!("{}.txt", broken.attachment_id));
    std::fs::create_dir_all(&path).unwrap();
    std::fs::write(path.join("child"), b"x").unwrap();
    let before = std::fs::read(dir.join("uploads/uploads.json")).unwrap();
    assert_eq!(
        service.discard(&thread, &caller, &broken.attachment_id),
        Err(DiscardError::Storage)
    );
    assert_eq!(
        std::fs::read(dir.join("uploads/uploads.json")).unwrap(),
        before
    );
}

#[test]
fn file_extensions_follow_v1() {
    assert_eq!(file_extension("Report.PDF"), ".pdf");
    assert_eq!(file_extension("archive.tar.gz"), ".gz");
    assert_eq!(file_extension(".bashrc"), ".bin");
    assert_eq!(file_extension("noext"), ".bin");
    assert_eq!(file_extension("a.part"), ".bin");
    assert_eq!(file_extension("a.verylongext1"), ".bin");
    assert_eq!(file_extension("a.\u{fc}"), ".bin");
}

#[test]
fn svg_files_are_recognised_as_v1_does() {
    assert!(is_svg("x", "image/svg+xml; charset=utf-8"));
    assert!(is_svg("logo.SVG", "application/octet-stream"));
    assert!(!is_svg("logo.svg", "text/plain"));
}

#[test]
fn tokens_name_thread_attachment_and_secret() {
    let secret = "a".repeat(64);
    let (t, a, s) = parse_token(&format!("thr.ead.att_1.{secret}")).unwrap();
    assert_eq!(
        (t.as_str(), a.as_str(), s.as_str()),
        ("thr.ead", "att_1", secret.as_str())
    );
    assert!(parse_token("att_1.aaaa").is_none());
    assert!(parse_token(&format!(".att_1.{secret}")).is_none());
    assert!(parse_token(&format!("t...{secret}")).is_none());
}

#[cfg(unix)]
#[tokio::test]
async fn upload_dirs_records_parts_and_blobs_enforce_owner_only_unix_modes() {
    use std::os::unix::fs::PermissionsExt;

    let mode_of = |p: &Path| {
        std::fs::symlink_metadata(p)
            .unwrap_or_else(|e| panic!("metadata for {}: {e}", p.display()))
            .permissions()
            .mode()
            & 0o777
    };

    let (dir, service, thread, caller) = fixture();
    let thread_dir = service.thread_dir(&thread).unwrap();

    // 1. Thread upload + draft upload records and directories must be 0o700 / 0o600.
    let thread_url = service
        .create_for_caller(&thread, &caller, "perm-thread", request())
        .unwrap();
    let draft_url = service.create(None, "perm-draft", request()).unwrap();

    let thread_uploads_dir = thread_dir.join(UPLOADS_DIR);
    let thread_uploads_json = thread_uploads_dir.join(RECORD_FILE);
    assert_eq!(mode_of(&thread_uploads_dir), 0o700, "uploads/ must be 0700");
    assert_eq!(
        mode_of(&thread_uploads_json),
        0o600,
        "uploads.json must be 0600"
    );

    let drafts_dir = dir.path().join(DRAFTS_DIR);
    let drafts_uploads_dir = drafts_dir.join(UPLOADS_DIR);
    let drafts_uploads_json = drafts_uploads_dir.join(RECORD_FILE);
    assert_eq!(
        mode_of(&drafts_dir),
        0o700,
        "attachment-uploads/ must be 0700"
    );
    assert_eq!(
        mode_of(&drafts_uploads_dir),
        0o700,
        "attachment-uploads/uploads/ must be 0700"
    );
    assert_eq!(
        mode_of(&drafts_uploads_json),
        0o600,
        "attachment-uploads/uploads/uploads.json must be 0600"
    );

    // 2. Inspect upload-parts/ (0o700) and the live .part file (0o600) while streaming PUT.
    let parts_dir = dir.path().join(PARTS_DIR);
    let parts_dir_for_stream = parts_dir.clone();
    let observed_part_mode = Arc::new(Mutex::new(None::<(u32, u32)>));
    let observed_clone = observed_part_mode.clone();
    let body_stream = futures_util::stream::once(async move {
        let dir_mode = std::fs::symlink_metadata(&parts_dir_for_stream)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        let part_entry = std::fs::read_dir(&parts_dir_for_stream)
            .unwrap()
            .flatten()
            .find(|e| {
                e.file_name()
                    .to_str()
                    .is_some_and(|n| n.ends_with(PART_SUFFIX))
            })
            .expect("live .part file must exist while PUT streams");
        let part_mode = std::fs::symlink_metadata(part_entry.path())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        *observed_clone.lock().unwrap() = Some((dir_mode, part_mode));
        Ok::<axum::body::Bytes, std::io::Error>(axum::body::Bytes::from_static(b"abc"))
    });
    let thread_token = thread_url
        .relative_url
        .rsplit('/')
        .next()
        .unwrap()
        .to_owned();
    let thread_att = service
        .clone()
        .put(
            thread_token,
            Some(3),
            axum::body::Body::from_stream(body_stream),
        )
        .await
        .unwrap();
    let (observed_parts_dir_mode, observed_part_file_mode) =
        observed_part_mode.lock().unwrap().unwrap();
    assert_eq!(observed_parts_dir_mode, 0o700, "upload-parts/ must be 0700");
    assert_eq!(observed_part_file_mode, 0o600, ".part file must be 0600");

    let thread_blobs_dir = thread_dir.join(BLOB_DIR);
    let thread_blob_path = thread_dir.join(&thread_att.blob.as_ref().unwrap().path);
    assert_eq!(mode_of(&thread_blobs_dir), 0o700, "blobs/ must be 0700");
    assert_eq!(
        mode_of(&thread_blob_path),
        0o600,
        "published blob must be 0600"
    );

    // 3. Copy-fallback publish also creates 0o600 blobs and 0o700 blobs/.
    service.publish_by_copy_for_tests();
    let draft_att = put(&service, &draft_url, "xyz").await.unwrap();
    let draft_blobs_dir = drafts_dir.join(BLOB_DIR);
    let draft_blob_path = drafts_dir.join(&draft_att.blob.as_ref().unwrap().path);
    assert_eq!(
        mode_of(&draft_blobs_dir),
        0o700,
        "draft blobs/ must be 0700"
    );
    assert_eq!(
        mode_of(&draft_blob_path),
        0o600,
        "copy-published blob must be 0600"
    );

    // 4. Legacy 0o755/0o644 directories and files are tightened on open/load.
    let stale_part = parts_dir.join("att_legacy.0000000000000001.part");
    std::fs::write(&stale_part, b"part").unwrap();
    std::fs::set_permissions(&thread_uploads_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::set_permissions(&thread_uploads_json, std::fs::Permissions::from_mode(0o644)).unwrap();
    std::fs::set_permissions(&thread_blobs_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::set_permissions(&thread_blob_path, std::fs::Permissions::from_mode(0o644)).unwrap();
    std::fs::set_permissions(&drafts_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::set_permissions(&drafts_uploads_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::set_permissions(&drafts_uploads_json, std::fs::Permissions::from_mode(0o644)).unwrap();
    std::fs::set_permissions(&draft_blobs_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::set_permissions(&draft_blob_path, std::fs::Permissions::from_mode(0o644)).unwrap();
    std::fs::set_permissions(&parts_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::set_permissions(&stale_part, std::fs::Permissions::from_mode(0o644)).unwrap();

    let reopened = AttachmentUploads::new(
        dir.path().join("threads"),
        service.assets.clone(),
        Arc::new(|| 1000),
    );
    let _ = reopened.pending(&thread, &caller);

    assert_eq!(mode_of(&thread_uploads_dir), 0o700);
    assert_eq!(mode_of(&thread_uploads_json), 0o600);
    assert_eq!(mode_of(&thread_blobs_dir), 0o700);
    assert_eq!(mode_of(&thread_blob_path), 0o600);
    assert_eq!(mode_of(&drafts_dir), 0o700);
    assert_eq!(mode_of(&drafts_uploads_dir), 0o700);
    assert_eq!(mode_of(&drafts_uploads_json), 0o600);
    assert_eq!(mode_of(&draft_blobs_dir), 0o700);
    assert_eq!(mode_of(&draft_blob_path), 0o600);
    assert_eq!(mode_of(&parts_dir), 0o700);
    assert_eq!(mode_of(&stale_part), 0o600);
}

#[test]
fn poisoned_active_parts_does_not_panic_on_cleanup() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test-part");
    let active = std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashSet::from([
        path.clone(),
    ])));
    let poisoned = active.clone();
    assert!(
        std::thread::spawn(move || {
            let _guard = poisoned.lock().unwrap();
            panic!("poison active parts");
        })
        .join()
        .is_err()
    );
    drop(super::PartFile(path.clone(), active.clone()));
    assert!(
        !active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(&path)
    );
}

#[test]
fn poisoned_upload_record_returns_storage_error() {
    let (_dir, service, thread, _) = fixture();
    let lock = service.thread_lock(&thread);
    assert!(
        std::thread::spawn(move || {
            let _guard = lock.lock().unwrap();
            panic!("poison upload record");
        })
        .join()
        .is_err()
    );
    assert!(matches!(
        service.create(Some(&thread), "id", request()),
        Err(CreateError::Storage)
    ));
}

#[test]
fn poisoned_upload_lock_registry_keeps_existing_locks() {
    let (_dir, service, thread, _) = fixture();
    let existing = service.thread_lock(&thread);
    std::thread::scope(|scope| {
        let registry = &service.locks;
        assert!(
            scope
                .spawn(move || {
                    let _guard = registry.lock().unwrap();
                    panic!("poison upload lock registry");
                })
                .join()
                .is_err()
        );
    });
    assert!(Arc::ptr_eq(&existing, &service.thread_lock(&thread)));
}

#[tokio::test]
async fn poisoned_publish_registry_keeps_existing_locks() {
    let (_dir, service, thread, _) = fixture();
    let url = service.create(Some(&thread), "id", request()).unwrap();
    let token = url.relative_url.rsplit('/').next().unwrap().to_owned();
    std::thread::scope(|scope| {
        let registry = &service.publish_locks;
        assert!(
            scope
                .spawn(move || {
                    let _guard = registry.lock().unwrap();
                    panic!("poison publish registry");
                })
                .join()
                .is_err()
        );
    });
    assert!(
        service
            .put(token, Some(3), axum::body::Body::from("abc"))
            .await
            .is_ok()
    );
}

#[test]
fn poisoned_settle_hold_remains_usable() {
    let hold = SettleHold::default();
    std::thread::scope(|scope| {
        let lock = &hold.0.0;
        assert!(
            scope
                .spawn(move || {
                    let _guard = lock.lock().unwrap();
                    panic!("poison settle hold");
                })
                .join()
                .is_err()
        );
    });
    hold.release();
    assert_eq!(hold.waiting(), 0);
    hold.wait();
    hold.finished();
    assert_eq!(hold.done(), 1);
}

#[test]
fn poisoned_test_hook_slots_remain_usable() {
    let (_dir, service, _, _) = fixture();
    std::thread::scope(|scope| {
        let slots = (
            &service.after_mark,
            &service.bind_failpoint,
            &service.settle_hold,
        );
        assert!(
            scope
                .spawn(move || {
                    let _a = slots.0.lock().unwrap();
                    let _b = slots.1.lock().unwrap();
                    let _c = slots.2.lock().unwrap();
                    panic!("poison test hook slots");
                })
                .join()
                .is_err()
        );
    });
    service.after_next_mark_for_tests(|| {});
    service.run_after_mark_for_tests();
    service.fail_binding_for_tests(None);
    service.hold_settles_for_tests(false).release();
}

#[test]
fn poisoned_copy_rendezvous_remains_usable() {
    let (_dir, service, _, _) = fixture();
    let meet = Arc::new((Mutex::new(1usize), std::sync::Condvar::new()));
    std::thread::scope(|scope| {
        let slot = &service.copy_rendezvous;
        let count = &meet.0;
        assert!(
            scope
                .spawn(move || {
                    let _slot = slot.lock().unwrap();
                    let _count = count.lock().unwrap();
                    panic!("poison copy rendezvous");
                })
                .join()
                .is_err()
        );
    });
    *service
        .copy_rendezvous
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(meet.clone());
    service.copy_rendezvous();
    assert_eq!(
        *meet
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
        2
    );
}

#[tokio::test]
async fn poisoned_in_flight_bind_returns_storage_error() {
    let (_dir, service, thread, _) = fixture();
    let url = service.create(None, "draft", request()).unwrap();
    let attachment = put(&service, &url, "abc").await.unwrap();
    std::thread::scope(|scope| {
        let in_flight = &service.in_flight;
        assert!(
            scope
                .spawn(move || {
                    let _guard = in_flight.lock().unwrap();
                    panic!("poison in flight");
                })
                .join()
                .is_err()
        );
    });
    assert!(matches!(
        service.resolve_for_send(Some(&thread), &[attachment], true, Some("send")),
        Err(ResolveError::Storage)
    ));
}

#[tokio::test]
async fn discard_forwarded_drafts_removes_only_unowned_unbound_draft_blobs() {
    let (_dir, service, thread, caller) = fixture();
    // 1. Unowned UI draft upload -> removed after forwarding (#6592).
    let draft_url = service.create(None, "ui-draft", request()).unwrap();
    let draft_tok = draft_url
        .relative_url
        .rsplit('/')
        .next()
        .unwrap()
        .to_owned();
    let draft_att = service
        .clone()
        .put(draft_tok, Some(3), axum::body::Body::from("abc"))
        .await
        .unwrap();
    let draft_dir = service.thread_dir(&draft_thread_id()).unwrap();
    let draft_blob = draft_dir.join(draft_att.blob.as_ref().unwrap().path.as_str());
    assert!(draft_blob.exists());

    // 2. Peer-staged draft upload -> must NEVER be removed by discard_forwarded_drafts.
    let peer_url = service
        .create_inner(None, None, Some("peer-node"), "peer-draft", request())
        .unwrap();
    let peer_tok = peer_url.relative_url.rsplit('/').next().unwrap().to_owned();
    let peer_att = service
        .clone()
        .put(peer_tok, Some(3), axum::body::Body::from("xyz"))
        .await
        .unwrap();
    let peer_blob = draft_dir.join(peer_att.blob.as_ref().unwrap().path.as_str());
    assert!(peer_blob.exists());

    // 3. Agent-owned draft upload -> must NEVER be removed.
    let agent_url = service
        .create_inner(None, Some(&caller), None, "agent-draft", request())
        .unwrap();
    let agent_tok = agent_url
        .relative_url
        .rsplit('/')
        .next()
        .unwrap()
        .to_owned();
    let agent_att = service
        .clone()
        .put(agent_tok, Some(3), axum::body::Body::from("123"))
        .await
        .unwrap();
    let agent_blob = draft_dir.join(agent_att.blob.as_ref().unwrap().path.as_str());
    assert!(agent_blob.exists());

    // 4. Draft bound to a local thread -> must NEVER be removed.
    let bound_url = service.create(None, "bound-draft", request()).unwrap();
    let bound_tok = bound_url
        .relative_url
        .rsplit('/')
        .next()
        .unwrap()
        .to_owned();
    let bound_att = service
        .clone()
        .put(bound_tok, Some(3), axum::body::Body::from("456"))
        .await
        .unwrap();
    let _ = service
        .resolve_for_send(
            Some(&thread),
            std::slice::from_ref(&bound_att),
            true,
            Some("k-bind"),
        )
        .unwrap();

    assert_eq!(service.discard_draft_upload(&draft_att.id), Ok(()));
    assert!(!draft_blob.exists());
    // Re-running is reported as already discarded (idempotent on the command layer).
    assert_eq!(
        service.discard_draft_upload(&draft_att.id),
        Err(DiscardError::Discarded)
    );
    assert_eq!(
        service.discard_draft_upload(&peer_att.id),
        Err(DiscardError::NotOwner)
    );
    assert_eq!(
        service.discard_draft_upload(&agent_att.id),
        Err(DiscardError::NotOwner)
    );
    assert_eq!(
        service.discard_draft_upload(&bound_att.id),
        Err(DiscardError::Sent)
    );
    assert_eq!(
        service.discard_draft_upload("missing-id"),
        Err(DiscardError::NotFound)
    );
    assert!(peer_blob.exists());
    assert!(agent_blob.exists());
}
