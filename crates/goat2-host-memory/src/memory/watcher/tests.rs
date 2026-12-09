use super::*;
use std::sync::mpsc as std_mpsc;

#[test]
fn ignore_filter_blocks_internal_dirs_temp_files_conflicts_and_untitled() {
    let ignored = [
        ".index/fts.sqlite",
        ".index/notes.md",
        ".sync/sync.sqlite",
        ".sync/snapshot.md",
        ".history/runs.jsonl",
        ".history/01JE.md",
        ".dream/cursor.json",
        ".dream/run-1/MEMORY.md",
        ".obsidian/workspace.json",
        ".obsidian/plugins/foo.md",
        ".trash/old-note.md",
        ".git/HEAD",
        ".git/description.md",
        "foo.swp",
        "projects/alpha.md.swp",
        "projects/alpha.md.swo",
        "projects/alpha.md.tmp",
        "projects/alpha.md.part",
        "~$doc.md",
        "projects/~$doc.md",
        ".hidden.md",
        "projects/.hidden.md",
        "note.md.icloud",
        ".note.md.icloud",
        "notes (conflicted copy 2026-12-02).md",
        "projects/spec (Conflicted Copy from Mac).md",
        "Untitled.md",
        "Untitled 2.md",
        "projects/Untitled 3.md",
        "untitled.md",
        "forgotten.jsonl",
        "episodic/2026-12-02/dev-1.jsonl",
        "projects/diagram.png",
        "../escape.md",
        "",
    ];
    for path in ignored {
        assert!(
            should_ignore_memory_rel_path(Path::new(path)),
            "expected path to be ignored: {path}"
        );
    }

    let allowed = [
        "MEMORY.md",
        "USER.md",
        "TAXONOMY.md",
        "projects/alpha.md",
        "machines/home-mac.md",
        "people/김병준.md",
        "companies/acme.md",
        "bots/ops-bot/MEMORY.md",
        "bots/ops-bot/routines/deploy.md",
        "episodic/2026-12-02/home-mac.md",
        "projects/my-untitled-summary.md",
        "projects/NOTES.MD",
    ];
    for path in allowed {
        assert!(
            !should_ignore_memory_rel_path(Path::new(path)),
            "expected path to be tracked: {path}"
        );
    }
}

#[test]
fn reconciler_coalesces_external_autosave_history_snapshots_over_five_minute_window() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("memory");
    fs::create_dir_all(root.join("projects")).expect("mkdir");
    let target = root.join("projects/alpha.md");
    fs::write(&target, "# Alpha v0\n").expect("seed write");

    let mut rec = MemoryFsReconciler::with_default_coalesce(root);
    assert_eq!(rec.seed_from_disk().expect("seed"), 1);

    let t0 = Instant::now();
    // 1st external edit -> snapshot recorded (no prior snapshot).
    fs::write(&target, "# Alpha v1\n").expect("v1");
    let changes_1 = rec.reconcile_disk(t0);
    assert_eq!(changes_1.len(), 1);
    assert!(matches!(
        &changes_1[0],
        ExternalMemoryChange::Modified {
            path,
            record_history_snapshot: true,
            ..
        } if path == "projects/alpha.md"
    ));

    // 2nd rapid external edit 60s later (< 300s coalesce window) -> snapshot coalesced (false).
    fs::write(&target, "# Alpha v2\n").expect("v2");
    let changes_2 = rec.reconcile_disk(t0 + Duration::from_secs(60));
    assert_eq!(changes_2.len(), 1);
    assert!(matches!(
        &changes_2[0],
        ExternalMemoryChange::Modified {
            path,
            record_history_snapshot: false,
            ..
        } if path == "projects/alpha.md"
    ));

    // 3rd edit 299s after t0 -> still within 300s window -> false.
    fs::write(&target, "# Alpha v3\n").expect("v3");
    let changes_3 = rec.reconcile_disk(t0 + Duration::from_secs(299));
    assert_eq!(changes_3.len(), 1);
    assert!(matches!(
        &changes_3[0],
        ExternalMemoryChange::Modified {
            record_history_snapshot: false,
            ..
        }
    ));

    // 4th edit at exactly t0 + 300s -> window elapsed -> snapshot recorded again (true).
    fs::write(&target, "# Alpha v4\n").expect("v4");
    let changes_4 = rec.reconcile_disk(t0 + Duration::from_secs(300));
    assert_eq!(changes_4.len(), 1);
    assert!(matches!(
        &changes_4[0],
        ExternalMemoryChange::Modified {
            path,
            record_history_snapshot: true,
            ..
        } if path == "projects/alpha.md"
    ));
}

#[test]
fn reconciler_suppresses_same_content_touch_and_internal_writes() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("memory");
    fs::create_dir_all(root.join("projects")).expect("mkdir");
    let target = root.join("projects/alpha.md");
    fs::write(&target, "line1\nline2\n").expect("seed");

    let mut rec = MemoryFsReconciler::with_default_coalesce(root.clone());
    assert_eq!(rec.seed_from_disk().expect("seed"), 1);

    // Same content rewrite (including CRLF -> LF equivalence) emits 0 changes.
    fs::write(&target, "line1\r\nline2\r\n").expect("crlf rewrite");
    assert!(rec.reconcile_disk(Instant::now()).is_empty());

    // Internal write recorded before/alongside disk write emits 0 external changes.
    let internal_body = "line1\nline2\ninternal update\n";
    rec.record_internal_write("projects/alpha.md", internal_body);
    fs::write(&target, internal_body).expect("internal write");
    assert!(rec.reconcile_disk(Instant::now()).is_empty());

    // Ignored files added on disk emit 0 changes.
    fs::create_dir_all(root.join(".obsidian")).expect("mkdir .obsidian");
    fs::write(root.join(".obsidian/notes.md"), "ignored").expect("obsidian");
    fs::write(root.join("projects/Untitled 2.md"), "ignored").expect("untitled");
    fs::write(root.join("forgotten.jsonl"), "{\"id\":\"x\"}\n").expect("forgotten");
    assert!(rec.reconcile_disk(Instant::now()).is_empty());
}

#[test]
fn reconciler_detects_file_deletion() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("memory");
    fs::create_dir_all(root.join("projects")).expect("mkdir");
    let target = root.join("projects/alpha.md");
    fs::write(&target, "# Alpha\n").expect("seed");

    let mut rec = MemoryFsReconciler::with_default_coalesce(root);
    assert_eq!(rec.seed_from_disk().expect("seed"), 1);

    fs::remove_file(&target).expect("remove");
    let changes = rec.reconcile_disk(Instant::now());
    assert_eq!(
        changes,
        vec![ExternalMemoryChange::Removed {
            path: "projects/alpha.md".to_owned(),
        }]
    );
    assert_eq!(rec.tracked_len(), 0);
}

#[test]
fn live_watcher_detects_obsidian_atomic_rename_save_and_deletion() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("memory");
    fs::create_dir_all(root.join("projects")).expect("mkdir");
    let target = root.join("projects/alpha.md");
    fs::write(&target, "# Alpha initial\n").expect("seed");

    let (tx, rx) = std_mpsc::channel::<Vec<ExternalMemoryChange>>();
    let handle = spawn_memory_watcher(
        root.clone(),
        MemoryWatcherConfig {
            debounce: Duration::from_millis(80),
            history_coalesce: Duration::from_secs(MEMORY_HISTORY_AUTOSAVE_COALESCE_SECS),
        },
        Arc::new(move |changes| {
            let _ = tx.send(changes);
        }),
    )
    .expect("spawn watcher");

    // Simulate Obsidian / VSCode atomic-rename save: write temp file -> rename over target.md.
    let updated = "# Alpha atomic save\n- updated via rename\n";
    let tmp_file = root.join("projects/.alpha.md.tmp");
    fs::write(&tmp_file, updated).expect("write tmp");
    fs::rename(&tmp_file, &target).expect("atomic rename");

    let batch = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("expected debounced change batch after atomic rename");
    assert_eq!(batch.len(), 1);
    assert_eq!(
        batch[0],
        ExternalMemoryChange::Modified {
            path: "projects/alpha.md".to_owned(),
            sha256: sha256_lf_hex(updated),
            content: updated.to_owned(),
            record_history_snapshot: true,
        }
    );

    // Internal write must NOT trigger an external change notification.
    let internal = "# Alpha internal write\n";
    handle.notify_internal_write("projects/alpha.md", internal);
    fs::write(&target, internal).expect("write internal");
    assert!(
        rx.recv_timeout(Duration::from_millis(300)).is_err(),
        "internal write should be suppressed"
    );

    // External file deletion must emit Removed.
    fs::remove_file(&target).expect("delete target");
    let del_batch = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("expected removal batch");
    assert_eq!(
        del_batch,
        vec![ExternalMemoryChange::Removed {
            path: "projects/alpha.md".to_owned(),
        }]
    );

    handle.shutdown();
}

#[cfg(unix)]
#[test]
fn reconciler_skips_symlinks() {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("memory");
    fs::create_dir_all(&root).expect("mkdir");
    let outside = dir.path().join("outside.md");
    fs::write(&outside, "secret outside\n").expect("write outside");
    symlink(&outside, root.join("linked.md")).expect("symlink");

    let mut rec = MemoryFsReconciler::with_default_coalesce(root);
    assert_eq!(rec.seed_from_disk().expect("seed"), 0);
    assert!(rec.reconcile_disk(Instant::now()).is_empty());
}

#[test]
fn internal_remove_suppresses_deletion_whereas_empty_write_does_not() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("memory");
    fs::create_dir_all(root.join("projects")).expect("mkdir");
    let alpha = root.join("projects/alpha.md");
    let beta = root.join("projects/beta.md");
    fs::write(&alpha, "# Alpha\n").expect("seed alpha");
    fs::write(&beta, "# Beta\n").expect("seed beta");

    let mut rec = MemoryFsReconciler::with_default_coalesce(root);
    assert_eq!(rec.seed_from_disk().expect("seed"), 2);

    // 1. Proper internal remove suppresses deletion completely.
    fs::remove_file(&alpha).expect("remove alpha");
    rec.record_internal_remove("projects/alpha.md");
    assert!(
        rec.reconcile_disk(Instant::now()).is_empty(),
        "record_internal_remove must suppress ExternalMemoryChange::Removed"
    );
    assert!(rec.tracked_sha256("projects/alpha.md").is_none());

    // 2. Buggy `record_internal_write(path, "")` on a deleted file does NOT suppress deletion!
    fs::remove_file(&beta).expect("remove beta");
    rec.record_internal_write("projects/beta.md", "");
    let changes = rec.reconcile_disk(Instant::now());
    assert_eq!(
        changes,
        vec![ExternalMemoryChange::Removed {
            path: "projects/beta.md".to_owned(),
        }],
        "calling record_internal_write(path, \"\") on a deleted file must NOT suppress removal"
    );
}

#[test]
fn live_watcher_suppresses_internal_remove_and_batch_sync_and_forget_mutations() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("memory");
    fs::create_dir_all(root.join("projects")).expect("mkdir");
    fs::create_dir_all(root.join("episodic/2026-10-01")).expect("mkdir episodic");
    let alpha = root.join("projects/alpha.md");
    let beta = root.join("projects/beta.md");
    let old_ep = root.join("episodic/2026-10-01/dev-a.md");
    fs::write(&alpha, "# Alpha\n- keep\n").expect("seed alpha");
    fs::write(&beta, "# Beta\n- forget me\n").expect("seed beta");
    fs::write(&old_ep, "# Old\n- expired\n").expect("seed ep");

    let (tx, rx) = std_mpsc::channel::<Vec<ExternalMemoryChange>>();
    let handle = spawn_memory_watcher(
        root.clone(),
        MemoryWatcherConfig {
            debounce: Duration::from_millis(80),
            history_coalesce: Duration::from_secs(MEMORY_HISTORY_AUTOSAVE_COALESCE_SECS),
        },
        Arc::new(move |changes| {
            let _ = tx.send(changes);
        }),
    )
    .expect("spawn watcher");

    // 1. Internal remove suppresses delete over the full debounce window.
    {
        let mutation = handle.begin_internal_mutation();
        fs::remove_file(&alpha).expect("remove alpha");
        mutation.record_remove("./projects/alpha.md");
    }
    assert!(
        rx.recv_timeout(Duration::from_millis(300)).is_err(),
        "internal remove must suppress live external removal"
    );

    // 2. Calling notify_internal_write(path, "") on a deleted file emits Removed!
    let gamma = root.join("projects/gamma.md");
    handle.notify_internal_write("projects/gamma.md", "# Gamma\n");
    fs::write(&gamma, "# Gamma\n").expect("write gamma");
    assert!(rx.recv_timeout(Duration::from_millis(250)).is_err());

    fs::remove_file(&gamma).expect("remove gamma");
    handle.notify_internal_write("projects/gamma.md", "");
    let bogus_removed = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("empty-string write must NOT suppress deletion");
    assert_eq!(
        bogus_removed,
        vec![ExternalMemoryChange::Removed {
            path: "projects/gamma.md".to_owned(),
        }]
    );

    // 3. Batch suppression for remote sync / forget / retention prune writes + deletes.
    let synced_new = root.join("projects/from-peer.md");
    {
        let mutation = handle.begin_internal_mutation();
        fs::write(&synced_new, "# From Peer\n- synced content\n").expect("write peer");
        fs::write(
            &old_ep,
            "# Episodic Log — 2026-10-01 (pruned 2026-12-02)\n<!-- pruned:2026-12-02 retention:30d original_entries:1 -->\n",
        )
        .expect("write stub");
        fs::remove_file(&beta).expect("forget remove beta");

        mutation.record_batch(
            &[
                "projects/from-peer.md".to_owned(),
                "episodic/2026-10-01/dev-a.md".to_owned(),
            ],
            &["projects/beta.md".to_owned()],
        );
    }
    assert!(
        rx.recv_timeout(Duration::from_millis(300)).is_err(),
        "internal batch must suppress remote sync, forget, and prune mutations"
    );

    // 4. Subsequent genuine external edit on a previously-removed path is STILL detected!
    let recreated = "# Alpha recreated externally\n";
    fs::write(&alpha, recreated).expect("recreate alpha");
    let ext_batch = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("external recreation after internal remove must be detected");
    assert_eq!(
        ext_batch,
        vec![ExternalMemoryChange::Modified {
            path: "projects/alpha.md".to_owned(),
            sha256: sha256_lf_hex(recreated),
            content: recreated.to_owned(),
            record_history_snapshot: true,
        }]
    );

    handle.shutdown();
}

#[test]
fn pre_io_internal_remove_suppresses_stale_disk_read_but_detects_new_external_content() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("memory");
    fs::create_dir_all(root.join("projects")).expect("mkdir");
    let target = root.join("projects/alpha.md");
    fs::write(&target, "# Alpha old\n").expect("seed");

    let mut rec = MemoryFsReconciler::with_default_coalesce(root);
    assert_eq!(rec.seed_from_disk().expect("seed"), 1);

    // Notify internal remove BEFORE fs::remove_file lands.
    rec.record_internal_remove("projects/alpha.md");
    // Intermediate reconcile while old content is still on disk emits 0 spurious changes!
    assert!(rec.reconcile_disk(Instant::now()).is_empty());

    // If an external editor writes DIFFERENT content right away, it IS detected!
    fs::write(&target, "# Alpha brand new external\n").expect("external write");
    let changes = rec.reconcile_disk(Instant::now());
    assert_eq!(changes.len(), 1);
    assert!(matches!(
        &changes[0],
        ExternalMemoryChange::Modified { path, .. } if path == "projects/alpha.md"
    ));
}

#[test]
fn icloud_eviction_placeholder_does_not_emit_external_removal() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("memory");
    fs::create_dir_all(root.join("concepts")).expect("mkdir");
    let target = root.join("concepts/cloud-note.md");
    fs::write(&target, "# Cloud Note\n\nEvicted by iCloud.\n").expect("seed");

    let mut rec = MemoryFsReconciler::with_default_coalesce(root.clone());
    assert_eq!(rec.seed_from_disk().expect("seed"), 1);

    // Simulate macOS iCloud Drive "Optimize Storage" replacing the file with `.<name>.icloud`.
    fs::remove_file(&target).expect("remove original");
    fs::write(root.join("concepts/.cloud-note.md.icloud"), "placeholder").expect("placeholder");

    let changes = rec.reconcile_disk(Instant::now());
    assert!(
        changes.is_empty(),
        "iCloud eviction placeholder must not emit ExternalMemoryChange::Removed: {changes:?}"
    );

    // Once the placeholder is also removed (genuine deletion), ExternalMemoryChange::Removed fires.
    fs::remove_file(root.join("concepts/.cloud-note.md.icloud")).expect("remove placeholder");
    let changes_after = rec.reconcile_disk(Instant::now());
    assert_eq!(
        changes_after,
        vec![ExternalMemoryChange::Removed {
            path: "concepts/cloud-note.md".to_owned(),
        }]
    );
}

#[test]
fn internal_mutation_guard_defers_reconcile_until_post_io_sync_and_preserves_concurrent_external_edits()
 {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("memory");
    fs::create_dir_all(root.join("projects")).expect("mkdir");
    let internal_path = root.join("projects/internal.md");
    let external_path = root.join("projects/external.md");
    let after_abort_path = root.join("projects/after-abort.md");

    let (tx, rx) = std_mpsc::channel::<Vec<ExternalMemoryChange>>();
    let handle = spawn_memory_watcher(
        root.clone(),
        MemoryWatcherConfig {
            debounce: Duration::from_millis(60),
            history_coalesce: Duration::from_secs(MEMORY_HISTORY_AUTOSAVE_COALESCE_SECS),
        },
        Arc::new(move |changes| {
            let _ = tx.send(changes);
        }),
    )
    .expect("spawn watcher");

    // (a) Holding `InternalMutationGuard` defers watcher reconciliation past debounce so no
    // notification is emitted while the internal mutation is in flight.
    let guard = handle.begin_internal_mutation();
    let internal_body = "# Internal\n\nDurable internal write.\n";
    let external_body = "# External\n\nConcurrent external edit.\n";
    fs::write(&internal_path, internal_body).expect("write internal");
    fs::write(&external_path, external_body).expect("write external");
    assert!(
        rx.recv_timeout(Duration::from_millis(220)).is_err(),
        "watcher must defer reconciliation past debounce while InternalMutationGuard is held"
    );
    assert!(
        handle.reconcile_now_for_test().is_empty(),
        "reconcile_disk_if_idle must defer while InternalMutationGuard is held"
    );

    // (b) Recording post-I/O sync for `projects/internal.md` and dropping `guard` triggers the
    // deferred reconcile, which emits ONLY the concurrent external edit `projects/external.md`.
    guard.record_sync_from_disk("projects/internal.md");
    drop(guard);

    let batch = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("dropping InternalMutationGuard must trigger deferred reconciliation");
    assert_eq!(
        batch,
        vec![ExternalMemoryChange::Modified {
            path: "projects/external.md".to_owned(),
            sha256: sha256_lf_hex(external_body),
            content: external_body.to_owned(),
            record_history_snapshot: true,
        }]
    );
    assert_eq!(
        handle
            .tracked_sha256_for_test("projects/internal.md")
            .as_deref(),
        Some(sha256_lf_hex(internal_body).as_str())
    );

    // (c1) Dropping a guard without recording (e.g., failed internal op) releases deferral cleanly.
    let aborted_guard = handle.begin_internal_mutation();
    let after_abort_body = "# After Abort\n\nWritten during aborted internal op.\n";
    fs::write(&after_abort_path, after_abort_body).expect("write after-abort");
    assert!(
        handle.reconcile_now_for_test().is_empty(),
        "reconcile must defer while aborted_guard is held"
    );
    drop(aborted_guard);

    let after_abort_batch = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("dropping guard without recording must release deferral cleanly");
    assert_eq!(
        after_abort_batch,
        vec![ExternalMemoryChange::Modified {
            path: "projects/after-abort.md".to_owned(),
            sha256: sha256_lf_hex(after_abort_body),
            content: after_abort_body.to_owned(),
            record_history_snapshot: true,
        }]
    );

    handle.shutdown();

    // (c2) An immediate external revert back to previous content after `record_post_io_write`
    // is detected immediately (not swallowed by a stale `PendingInternalOp`).
    let mut rec = MemoryFsReconciler::with_default_coalesce(root);
    assert_eq!(rec.seed_from_disk().expect("seed"), 3);

    let internal_v2 = "# Internal\n\nSecond internal write.\n";
    fs::write(&internal_path, internal_v2).expect("write internal v2");
    rec.record_post_io_write("projects/internal.md", internal_v2);
    assert!(rec.reconcile_disk_if_idle(Instant::now()).is_empty());

    // Immediately revert `projects/internal.md` externally back to `internal_body`.
    fs::write(&internal_path, internal_body).expect("external revert to previous content");
    let revert_changes = rec.reconcile_disk_if_idle(Instant::now());
    assert_eq!(
        revert_changes,
        vec![ExternalMemoryChange::Modified {
            path: "projects/internal.md".to_owned(),
            sha256: sha256_lf_hex(internal_body),
            content: internal_body.to_owned(),
            record_history_snapshot: true,
        }],
        "immediate external revert after record_post_io_write must not be swallowed"
    );
}
