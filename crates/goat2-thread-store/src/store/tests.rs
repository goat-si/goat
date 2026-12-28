use super::*;

/// ext4-inode-reuse: same device and inode is not the same file when the birth time or the
/// inode generation differs, or when one side has a value the other lacks.
#[test]
fn a_reused_inode_with_another_birth_or_generation_is_another_file() {
    let id = |birth, generation| FileId::Unix {
        dev: 7,
        ino: 42,
        birth,
        generation,
    };
    let original = id(Some((100, 5)), Some(9));
    assert_eq!(original, id(Some((100, 5)), Some(9)));
    assert_ne!(original, id(Some((100, 6)), Some(9)), "new birth time");
    assert_ne!(original, id(Some((100, 5)), Some(10)), "new generation");
    assert_ne!(
        original,
        id(None, Some(9)),
        "birth time missing on one side"
    );
    assert_ne!(
        original,
        id(Some((100, 5)), None),
        "generation missing on one side"
    );
}

/// The parts read from a real handle stay the same across the store's own appends (so a
/// reopened handle is accepted) and, on a file system that records them, are present.
#[cfg(unix)]
#[test]
fn a_handle_identity_survives_appends() {
    use std::io::Write;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("goat.jsonl");
    let read = || {
        let file = File::open(&path).unwrap();
        let meta = file.metadata().unwrap();
        file_id(&file, &meta, &path).unwrap()
    };
    std::fs::write(&path, b"{}\n").unwrap();
    let before = read();
    std::thread::sleep(std::time::Duration::from_millis(20));
    let mut f = fs::OpenOptions::new().append(true).open(&path).unwrap();
    f.write_all(b"{}\n").unwrap();
    f.sync_all().unwrap();
    drop(f);
    assert_eq!(before, read());
}
/// Coordinator rule: on Windows the data folder must be on a local NTFS or ReFS drive; any
/// other volume is named in the refusal.
#[test]
fn volume_kind_names_every_unsupported_volume() {
    assert_eq!(unsupported_volume_kind(Some(false), Some("NTFS")), None);
    assert_eq!(unsupported_volume_kind(Some(false), Some("ReFS")), None);
    assert_eq!(
        unsupported_volume_kind(Some(false), Some("exFAT")).as_deref(),
        Some("an exFAT volume")
    );
    assert_eq!(
        unsupported_volume_kind(Some(false), Some("FAT32")).as_deref(),
        Some("a FAT32 volume")
    );
    assert_eq!(
        unsupported_volume_kind(Some(true), Some("NTFS")).as_deref(),
        Some("a network share")
    );
    assert_eq!(
        unsupported_volume_kind(None, Some("NTFS")).as_deref(),
        Some("a drive whose type could not be read")
    );
    assert_eq!(
        unsupported_volume_kind(Some(false), None).as_deref(),
        Some("a volume whose file system could not be read")
    );
    let message = volume_problem_message("an exFAT volume");
    assert!(message.contains("an exFAT volume"), "{message}");
    assert!(message.contains("NTFS or ReFS"), "{message}");
    assert!(message.contains("GOAT2_DATA_DIR"), "{message}");
    assert!(message.contains("--data-dir"), "{message}");
}

/// Review R1 P1-b / P2: the Windows identity takes FileIdInfo; the 64-bit file index only on
/// NTFS when FileIdInfo is unsupported; anything else (ReFS, FAT, shares, a failed lookup on a
/// volume that has FileIdInfo) has no identity, so the store fails closed.
#[test]
fn windows_identity_falls_back_to_the_file_index_only_on_ntfs() {
    let ntfs = || Some("NTFS".to_string());
    let refs = || Some("ReFS".to_string());
    let index = || Some((7u32, 42u64));
    assert_eq!(
        windows_identity(Ok((7, 42)), refs, index),
        Some(FileId::WinIdInfo { serial: 7, id: 42 })
    );
    assert_eq!(
        windows_identity(Ok((7, 42)), ntfs, index),
        Some(FileId::WinIdInfo { serial: 7, id: 42 })
    );
    // Review R2 P2: ids are trusted only on NTFS and ReFS, even when FileIdInfo answers.
    for other in ["FAT32", "FAT", "exFAT", "CSVFS", "ntfs", ""] {
        assert_eq!(
            windows_identity(Ok((7, 42)), || Some(other.to_string()), index),
            None,
            "{other}"
        );
        assert_eq!(
            windows_identity(
                Err(FileIdInfoError::Unsupported),
                || Some(other.to_string()),
                index
            ),
            None,
            "{other}"
        );
    }
    assert_eq!(windows_identity(Ok((7, 42)), || None, index), None);
    assert_eq!(
        windows_identity(Err(FileIdInfoError::Failed), refs, index),
        None
    );
    assert_eq!(
        windows_identity(Err(FileIdInfoError::Unsupported), ntfs, index),
        Some(FileId::WinNtfsIndex {
            serial: 7,
            index: 42
        })
    );
    assert_eq!(
        windows_identity(Err(FileIdInfoError::Unsupported), refs, index),
        None
    );
    assert_eq!(
        windows_identity(
            Err(FileIdInfoError::Unsupported),
            || Some("FAT32".to_string()),
            index
        ),
        None
    );
    assert_eq!(
        windows_identity(Err(FileIdInfoError::Unsupported), || None, index),
        None
    );
    // A failure on a volume that implements FileIdInfo never switches to the index.
    assert_eq!(
        windows_identity(Err(FileIdInfoError::Failed), ntfs, index),
        None
    );
    assert_eq!(
        windows_identity(Err(FileIdInfoError::Unsupported), ntfs, || None),
        None
    );
    // Schemes never compare equal, even with the same numbers.
    assert_ne!(
        FileId::WinIdInfo { serial: 7, id: 42 },
        FileId::WinNtfsIndex {
            serial: 7,
            index: 42
        }
    );
}

#[test]
fn segment_read_decompressed_cap_scales_with_declared_record_count() {
    assert_eq!(
        segment_read_decompressed_cap(1, 1),
        Some(MAX_RECOVERY_LINE_BYTES)
    );
    assert_eq!(
        segment_read_decompressed_cap(42, 42),
        Some(MAX_RECOVERY_LINE_BYTES)
    );
    assert_eq!(
        segment_read_decompressed_cap(1, 10),
        Some(10 * MAX_RECOVERY_LINE_BYTES)
    );
    assert!(
        segment_read_decompressed_cap(1, 10).unwrap() > MAX_SEGMENT_DECOMPRESSED_BYTES,
        "10-line segment cap must exceed the 128 MiB recovery boundary cap"
    );
    assert_eq!(
        segment_read_decompressed_cap(101, 200),
        Some(100 * MAX_RECOVERY_LINE_BYTES)
    );
}

fn test_created(title: &str) -> ThreadCreated {
    ThreadCreated {
        capability_ceiling: None,
        kind: ThreadKind::User,
        title: title.into(),
        project_id: Some(ProjectId::new("proj-1")),
        bot_id: None,
        side_chat_of: None,
        forked_from: None,
        engine_ref: None,
        workspace: None,
        client_request_id: None,
        request_hash: None,
        parent: None,
        launched_by: None,
        engine: EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: ProviderInstanceId::new("codex"),
            model_selection: ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-5".into(),
                options: None,
            },
            runtime_mode: RuntimeMode::FullAccess,
            cwd: "/work".into(),
        },
        follow_up_mode: FollowUpMode::Steer,
        bot_work_kind: None,
        google_workspace_connectors: None,
    }
}

fn copy_dir_for_test(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).unwrap();
    for entry in fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let target = dst.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir_for_test(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), &target).unwrap();
        }
    }
}

#[test]
fn restore_dir_sync_error_rolls_back_and_allows_retry() {
    let tmp = tempfile::tempdir().unwrap();
    let (store, _) = Store::open(tmp.path(), StoreOptions::default()).unwrap();
    let id = ThreadId::new("thr-restore-sync-rollback");
    let original = store
        .create_thread(Some(id.clone()), test_created("Before delete"))
        .unwrap();

    let backup = tmp.path().join("backup-thread");
    copy_dir_for_test(&tmp.path().join(THREADS_DIR).join(id.as_str()), &backup);
    store.delete_thread(&id).unwrap();
    assert!(store.card(&id).unwrap().is_none());

    // Inject directory sync failure right after rename into threads/<id>.
    let staged1 = tmp
        .path()
        .join(THREADS_DIR)
        .join(format!("{RESTORE_STAGING_PREFIX}attempt1"));
    copy_dir_for_test(&backup, &staged1);
    testing::set_faults(
        &store,
        Faults {
            fail_delete_dir_sync: true,
            ..Faults::default()
        },
    );
    let err = store.restore_thread_dir(&id, &staged1).unwrap_err();
    assert!(err.to_string().contains("threads directory sync"), "{err}");
    assert!(
        store.card(&id).unwrap().is_none(),
        "failed restore must not publish card"
    );
    assert!(
        !tmp.path().join(THREADS_DIR).join(id.as_str()).exists(),
        "dir-sync error after rename must roll back threads/<id>"
    );
    assert!(
        !store.restore_intent_path(&id).exists(),
        "dir-sync rollback must remove .restore-intent marker"
    );

    // Clearing the fault and retrying succeeds cleanly and preserves original epoch.
    testing::set_faults(&store, Faults::default());
    let staged2 = tmp
        .path()
        .join(THREADS_DIR)
        .join(format!("{RESTORE_STAGING_PREFIX}attempt2"));
    copy_dir_for_test(&backup, &staged2);
    let restored = store.restore_thread_dir(&id, &staged2).unwrap();
    assert_eq!(restored.epoch, original.epoch);
    assert_eq!(restored.title, "Before delete");
    assert!(!store.restore_intent_path(&id).exists());
}

#[test]
fn startup_reconciles_interrupted_restore_intent_without_index_rebuild() {
    let tmp = tempfile::tempdir().unwrap();
    let (store, _) = Store::open(tmp.path(), StoreOptions::default()).unwrap();
    let id = ThreadId::new("thr-restore-crash-mid-index");
    let original = store
        .create_thread(Some(id.clone()), test_created("Crash Window Thread"))
        .unwrap();

    let backup = tmp.path().join("backup-thread");
    copy_dir_for_test(&tmp.path().join(THREADS_DIR).join(id.as_str()), &backup);
    store.delete_thread(&id).unwrap();
    drop(store);

    // Simulate a crash right after rename(staged, threads/<id>) and before cards.sqlite upsert:
    // threads/<id> and .restore-intent-<id> exist on disk, while cards.sqlite has no row.
    let thread_dir = tmp.path().join(THREADS_DIR).join(id.as_str());
    copy_dir_for_test(&backup, &thread_dir);
    let intent_path = tmp
        .path()
        .join(THREADS_DIR)
        .join(format!("{RESTORE_INTENT_PREFIX}{}", id.as_str()));
    fs::write(&intent_path, id.as_str()).unwrap();
    let leftover_staging = tmp
        .path()
        .join(THREADS_DIR)
        .join(format!("{RESTORE_STAGING_PREFIX}stale"));
    fs::create_dir_all(&leftover_staging).unwrap();

    // Normal startup (IndexOutcome::Loaded) must reconcile the intent into cards.sqlite.
    let (reopened, report) = Store::open(tmp.path(), StoreOptions::default()).unwrap();
    assert!(
        matches!(report.index, IndexOutcome::Loaded),
        "reconcile must happen on normal startup load, got {:?}",
        report.index
    );
    let card = reopened
        .card(&id)
        .unwrap()
        .expect("normal startup must index thread from restore intent");
    assert_eq!(card.epoch, original.epoch);
    assert_eq!(card.title, "Crash Window Thread");
    assert!(
        !intent_path.exists(),
        "restore intent marker must be cleaned after reconciliation"
    );
    assert!(
        !leftover_staging.exists(),
        "normal startup sweep must remove leftover .restore-staging-* directories"
    );
}

#[test]
fn restore_syncs_log_and_keeps_intent_until_durable_index_commit_succeeds() {
    let tmp = tempfile::tempdir().unwrap();
    let (store, _) = Store::open(tmp.path(), StoreOptions::default()).unwrap();
    let id = ThreadId::new("thr-restore-durable-sync");
    let original = store
        .create_thread(Some(id.clone()), test_created("Durable Restore Thread"))
        .unwrap();

    let backup = tmp.path().join("backup-thread");
    copy_dir_for_test(&tmp.path().join(THREADS_DIR).join(id.as_str()), &backup);
    // Include a nested blobs file so sync_tree exercises nested files + dirs.
    fs::create_dir_all(backup.join("blobs")).unwrap();
    fs::write(backup.join("blobs").join("payload.bin"), b"durable-blob").unwrap();
    store.delete_thread(&id).unwrap();

    // 1. Live restore must NOT skip sync_log by pre-setting synced_len = tail.len:
    //    injecting fail_log_syncs must fail and roll back cleanly.
    let staged = tmp
        .path()
        .join(THREADS_DIR)
        .join(format!("{RESTORE_STAGING_PREFIX}log-sync-fail"));
    copy_dir_for_test(&backup, &staged);
    testing::set_faults(
        &store,
        Faults {
            fail_log_syncs: true,
            ..Faults::default()
        },
    );
    let err = store.restore_thread_dir(&id, &staged).unwrap_err();
    assert!(err.to_string().contains("log sync"), "{err}");
    assert!(store.card(&id).unwrap().is_none());
    assert!(!tmp.path().join(THREADS_DIR).join(id.as_str()).exists());
    assert!(!store.restore_intent_path(&id).exists());
    testing::set_faults(&store, Faults::default());
    drop(store);

    // 2. Startup reconciliation must NOT unlink .restore-intent-<id> when persist_durable fails.
    let thread_dir = tmp.path().join(THREADS_DIR).join(id.as_str());
    copy_dir_for_test(&backup, &thread_dir);
    let intent_path = tmp
        .path()
        .join(THREADS_DIR)
        .join(format!("{RESTORE_INTENT_PREFIX}{}", id.as_str()));
    fs::write(&intent_path, id.as_str()).unwrap();

    let mut fail_opts = StoreOptions::default();
    fail_opts.faults.fail_cache_writes = true;
    assert!(Store::open(tmp.path(), fail_opts).is_err());
    assert!(
        intent_path.exists(),
        "intent marker must survive failed durable index commit on startup"
    );

    // 3. Subsequent clean open reconciles durably and removes intent marker.
    let (reopened, report) = Store::open(tmp.path(), StoreOptions::default()).unwrap();
    assert!(matches!(report.index, IndexOutcome::Loaded));
    let card = reopened.card(&id).unwrap().expect("reconciled thread");
    assert_eq!(card.epoch, original.epoch);
    assert!(!intent_path.exists());
    assert!(
        tmp.path()
            .join(THREADS_DIR)
            .join(id.as_str())
            .join("blobs")
            .join("payload.bin")
            .is_file()
    );
}

/// A recovery that fails after it reopened the log keeps the thread out of use while a
/// cancellation is not written: otherwise the next input would be taken first.
#[test]
fn a_recovery_that_fails_late_keeps_the_lock_and_the_cancellation() {
    use crate::test_common::{input, withdrawn};
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = Store::open(dir.path(), StoreOptions::default()).unwrap();
    let id = ThreadId::new("t");
    store
        .create_thread(Some(id.clone()), test_created("t"))
        .unwrap();
    store.append(&id, vec![input("i1", "x")]).unwrap();
    let LogEvent::InputChanged(mut cancel) = withdrawn("i1") else {
        unreachable!()
    };
    cancel.starts_run = None;
    cancel.cancelled = Some(true);
    lock(&store.faults).fail_log_syncs = true;
    let failed = store.append(&id, vec![LogEvent::InputChanged(cancel)]);
    assert!(failed.is_err());
    lock(&store.faults).fail_log_syncs = false;

    // The settlement itself is refused: it would withdraw a start that is not in the queue.
    let slot = store.slot(&id).unwrap();
    lock(&slot).fold.starting_input_ids = vec![InputId::new("gone")];
    let refused = store.recover_thread(&id).unwrap_err();
    assert!(refused.is_refused_write(), "{refused}");
    let refused = store.append(&id, vec![input("i2", "y")]).unwrap_err();
    assert!(refused.to_string().contains("may still run"), "{refused}");

    lock(&slot).fold.starting_input_ids.clear();
    store.recover_thread(&id).unwrap().settled.unwrap();
    assert!(store.fold(&id).unwrap().unwrap().queued_inputs.is_empty());
}
