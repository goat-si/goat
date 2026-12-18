use std::sync::{Arc, Mutex};

use super::{
    DEFAULT_MVP_DRAIN_BATCH_BYTES, DiffReadStoreHandle, FfiDiffScope, FfiFileEntryKind,
    FfiFileTreeEntryInput, FfiPrCheckConclusion, FfiPrCheckRollupState, FfiPrCheckRun,
    FfiPrCheckStatus, FfiPrDetailInput, FfiPrFilter, FfiPrMergeableState, FfiPrState,
    FfiTerminalCursor, FfiTerminalDimensions, FfiTerminalResizeOutcome, FfiTerminalSessionInput,
    FfiTerminalStatus, FilesStoreHandle, MvpChangeListener, MvpDomainError, MvpDomainKind,
    MvpListenerError, MvpWakeSignal, PrStoreHandle, TerminalStoreHandle, default_diff_parse_config,
    mvp_default_drain_batch_bytes,
};

#[derive(Default)]
struct RecordingListener {
    signals: Mutex<Vec<MvpWakeSignal>>,
    fail: Mutex<bool>,
    panic_on_call: Mutex<bool>,
}

impl MvpChangeListener for RecordingListener {
    fn on_domain_changes_available(&self, signal: MvpWakeSignal) -> Result<(), MvpListenerError> {
        if *self.panic_on_call.lock().unwrap() {
            panic!("foreign listener boom");
        }
        if *self.fail.lock().unwrap() {
            return Err(MvpListenerError::Failed {
                reason: "closing".into(),
            });
        }
        self.signals.lock().unwrap().push(signal);
        Ok(())
    }
}

struct ReentrantDrainingListener {
    handle: Arc<DiffReadStoreHandle>,
    drained_count: Mutex<usize>,
}

impl MvpChangeListener for ReentrantDrainingListener {
    fn on_domain_changes_available(&self, _signal: MvpWakeSignal) -> Result<(), MvpListenerError> {
        // Must not deadlock when calling back into the same handle from inside the wake callback.
        let batch = self
            .handle
            .drain_changes(DEFAULT_MVP_DRAIN_BATCH_BYTES)
            .map_err(|e| MvpListenerError::Failed {
                reason: e.to_string(),
            })?;
        *self.drained_count.lock().unwrap() += batch.changes.len();
        Ok(())
    }
}

#[test]
fn diff_read_handle_wake_once_per_drain_cycle_panic_containment_and_reentrancy() {
    assert_eq!(mvp_default_drain_batch_bytes(), 64 * 1024);

    let handle = DiffReadStoreHandle::new(default_diff_parse_config());
    let listener = Arc::new(RecordingListener::default());
    let sub_id = handle
        .subscribe(Arc::clone(&listener) as Arc<dyn MvpChangeListener>)
        .expect("subscribe");

    // Duplicate subscription rejected.
    assert!(matches!(
        handle.subscribe(Arc::clone(&listener) as Arc<dyn MvpChangeListener>),
        Err(MvpDomainError::ListenerAlreadySubscribed)
    ));

    let diff = "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ a/a.rs\n@@ -1 +1 @@\n-x\n+y\n";
    handle
        .load_unified_diff(FfiDiffScope::WorkingTree, diff.into())
        .expect("load");
    handle
        .toggle_reviewed(FfiDiffScope::WorkingTree, "a.rs".into())
        .expect("toggle");

    // Coalesced: only 1 wake delivered before drain even after 2 mutations.
    assert_eq!(listener.signals.lock().unwrap().len(), 1);
    assert_eq!(
        listener.signals.lock().unwrap()[0].domain,
        MvpDomainKind::DiffRead
    );

    // Passing 0 uses default 64 KiB budget and re-arms wake.
    let batch = handle.drain_changes(0).expect("drain");
    assert_eq!(batch.changes.len(), 2);
    assert!(!batch.has_more);

    // Panicking listener is caught, counted, and re-arms wake for next mutation.
    *listener.panic_on_call.lock().unwrap() = true;
    handle
        .toggle_reviewed(FfiDiffScope::WorkingTree, "a.rs".into())
        .expect("toggle with panicking listener");
    assert_eq!(handle.listener_failures(), 1);

    // Recover listener: next mutation delivers wake because panic re-armed it.
    *listener.panic_on_call.lock().unwrap() = false;
    handle
        .toggle_reviewed(FfiDiffScope::WorkingTree, "a.rs".into())
        .expect("toggle recovered");
    assert_eq!(listener.signals.lock().unwrap().len(), 2);

    assert!(handle.unsubscribe(sub_id));
    assert!(!handle.unsubscribe(sub_id));

    // Re-entrant callback calling drain_changes inside wake must not deadlock.
    let reentrant = Arc::new(ReentrantDrainingListener {
        handle: Arc::clone(&handle),
        drained_count: Mutex::new(0),
    });
    let r_id = handle
        .subscribe(Arc::clone(&reentrant) as Arc<dyn MvpChangeListener>)
        .expect("subscribe reentrant");
    // Pending changes from before subscribe triggered immediate re-entrant drain.
    assert!(*reentrant.drained_count.lock().unwrap() >= 2);
    assert!(handle.unsubscribe(r_id));
}

#[test]
fn terminal_pr_and_files_handles_round_trip_all_core_capabilities() {
    // Terminal handle: catalog, resize debounce, reconnect fencing.
    let term = TerminalStoreHandle::new(50);
    term.upsert_session(FfiTerminalSessionInput {
        session_id: "t1".into(),
        environment_id: "env-1".into(),
        thread_id: "thr-1".into(),
        cwd: "/repo".into(),
        title: "zsh".into(),
        dimensions: FfiTerminalDimensions { cols: 80, rows: 24 },
        status: FfiTerminalStatus::Running,
        reconnect_generation: 1,
        scrollback_limit: Some(1000),
    })
    .expect("upsert terminal");
    assert_eq!(
        term.request_resize(
            "t1".into(),
            FfiTerminalDimensions {
                cols: 120,
                rows: 40
            },
            100
        )
        .expect("debounce"),
        FfiTerminalResizeOutcome::Debounced { flush_at_ms: 150 }
    );
    assert_eq!(term.flush_due_resizes(150).expect("flush").len(), 1);
    term.begin_reconnect("t1".into(), 2).expect("gen 2");
    assert!(matches!(
        term.complete_reconnect(
            "t1".into(),
            1,
            FfiTerminalCursor {
                epoch: 1,
                byte_offset: 0,
            }
        ),
        Err(MvpDomainError::StaleGeneration { .. })
    ));

    // PR handle: upsert, CI rollup, stale head SHA, watch & filter.
    let prs = PrStoreHandle::new();
    prs.upsert_pr(FfiPrDetailInput {
        pr_id: "pr-42".into(),
        repo: "goat-si/goat".into(),
        number: 42,
        title: "Implement M1-H1".into(),
        body: "body".into(),
        author: "jun".into(),
        url: None,
        state: FfiPrState::Open,
        mergeable: FfiPrMergeableState::Mergeable,
        head_ref: "feat/m1-h1".into(),
        base_ref: "main".into(),
        head_sha: "abc123".into(),
        watched: Some(true),
        checks: vec![FfiPrCheckRun {
            check_id: "c1".into(),
            name: "cargo test".into(),
            status: FfiPrCheckStatus::Completed,
            conclusion: FfiPrCheckConclusion::Success,
            details_url: None,
            updated_at_ms: Some(10),
        }],
        review_comments: Vec::new(),
        updated_at_ms: 100,
    })
    .expect("upsert pr");
    let detail = prs.detail("pr-42".into()).expect("detail");
    assert_eq!(
        detail.summary.check_rollup.state,
        FfiPrCheckRollupState::Passing
    );
    assert!(matches!(
        prs.set_mergeable_state(
            "pr-42".into(),
            "stale-sha".into(),
            FfiPrMergeableState::Conflicting
        ),
        Err(MvpDomainError::StaleHeadSha { .. })
    ));
    assert_eq!(
        prs.filtered_list(FfiPrFilter {
            state: Some(FfiPrState::Open),
            repo: Some("goat-si/goat".into()),
            watched_only: true,
            search_query: None,
        })
        .expect("filter")
        .len(),
        1
    );

    // Files handle: path traversal rejection, lazy expansion, line slicing, search.
    let files = FilesStoreHandle::new(64 * 1024, 100);
    assert!(matches!(
        files.cache_file_preview("../etc/passwd".into(), "x".into(), false, 1),
        Err(MvpDomainError::PathOutsideWorkspace { .. })
    ));
    files
        .set_directory_entries(
            "".into(),
            vec![FfiFileTreeEntryInput {
                path: "src".into(),
                kind: FfiFileEntryKind::Directory,
                size_bytes: None,
                ignored: false,
            }],
        )
        .expect("root");
    assert!(
        files
            .set_dir_expanded("src".into(), true)
            .expect("needs load")
    );
    files
        .cache_file_preview("src/lib.rs".into(), "a\nb\nc".into(), false, 5)
        .expect("cache");
    let slice = files
        .slice_file_lines("src/lib.rs".into(), 2, 3)
        .expect("slice");
    assert_eq!(slice.lines.len(), 2);
    assert_eq!(slice.lines[0].text, "b");

    // Custom max_preview_bytes is reported accurately in PayloadTooLarge.
    let small_files = FilesStoreHandle::new(8, 10);
    assert!(matches!(
        small_files.cache_file_preview("big.txt".into(), "0123456789".into(), false, 10),
        Err(MvpDomainError::PayloadTooLarge {
            bytes: 10,
            max_bytes: 8
        })
    ));
}

#[test]
fn guarded_store_poison_containment_blocks_all_subsequent_calls() {
    use super::wake::{GuardedStore, WakeableStore};

    struct DummyStore;
    impl WakeableStore for DummyStore {
        fn revision(&self) -> u64 {
            0
        }
        fn pending_changes(&self) -> u64 {
            0
        }
    }

    let guarded = GuardedStore::new(MvpDomainKind::Files, DummyStore);
    let err = guarded
        .mutate::<()>(|_| panic!("simulated internal panic"))
        .expect_err("panic must map to Poisoned");
    assert_eq!(err, MvpDomainError::Poisoned);

    // Every subsequent read, mutate, drain, and subscribe refuses with Poisoned.
    assert_eq!(
        guarded.read(|_| Ok(())).unwrap_err(),
        MvpDomainError::Poisoned
    );
    assert_eq!(
        guarded.mutate(|_| Ok(())).unwrap_err(),
        MvpDomainError::Poisoned
    );
    assert_eq!(
        guarded.drain(0, |_, _| ()).unwrap_err(),
        MvpDomainError::Poisoned
    );
    let listener = Arc::new(RecordingListener::default());
    assert_eq!(
        guarded.subscribe(listener).unwrap_err(),
        MvpDomainError::Poisoned
    );
}
