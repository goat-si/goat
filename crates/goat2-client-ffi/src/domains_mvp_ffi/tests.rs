use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, Mutex};
use std::thread;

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

struct ReplaceOnDropListener {
    handle: Arc<DiffReadStoreHandle>,
    replacement: Arc<RecordingListener>,
    replaced_id: Mutex<Option<u64>>,
}

impl MvpChangeListener for ReplaceOnDropListener {
    fn on_domain_changes_available(&self, _signal: MvpWakeSignal) -> Result<(), MvpListenerError> {
        Ok(())
    }
}

impl Drop for ReplaceOnDropListener {
    fn drop(&mut self) {
        let id = self
            .handle
            .subscribe(Arc::clone(&self.replacement) as Arc<dyn MvpChangeListener>)
            .expect("reentrant subscribe in Drop must not deadlock");
        *self.replaced_id.lock().unwrap() = Some(id);
    }
}

struct DrainMutateThenFailListener {
    handle: Arc<DiffReadStoreHandle>,
    wakes: AtomicUsize,
    triggered_once: AtomicBool,
}

impl MvpChangeListener for DrainMutateThenFailListener {
    fn on_domain_changes_available(&self, _signal: MvpWakeSignal) -> Result<(), MvpListenerError> {
        self.wakes.fetch_add(1, Ordering::SeqCst);
        if !self.triggered_once.swap(true, Ordering::SeqCst) {
            // Drain advances drain_epoch; subsequent toggle delivers a fresh wake on the new epoch.
            let _ = self.handle.drain_changes(DEFAULT_MVP_DRAIN_BATCH_BYTES);
            let _ = self
                .handle
                .toggle_reviewed(FfiDiffScope::WorkingTree, "a.rs".into());
            // Returning Err from this obsolete cycle must NOT re-arm the newer cycle.
            return Err(MvpListenerError::Failed {
                reason: "obsolete cycle error".into(),
            });
        }
        Ok(())
    }
}

const SAMPLE_DIFF: &str = "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ a/a.rs\n@@ -1 +1 @@\n-x\n+y\n";

#[test]
fn diff_read_handle_wake_once_per_drain_cycle_panic_containment_and_reentrancy() {
    assert_eq!(mvp_default_drain_batch_bytes(), 64 * 1024);

    let handle = DiffReadStoreHandle::new(default_diff_parse_config());
    let listener = Arc::new(RecordingListener::default());
    let sub_id = handle
        .subscribe(Arc::clone(&listener) as Arc<dyn MvpChangeListener>)
        .expect("subscribe");

    assert!(matches!(
        handle.subscribe(Arc::clone(&listener) as Arc<dyn MvpChangeListener>),
        Err(MvpDomainError::ListenerAlreadySubscribed)
    ));

    handle
        .load_unified_diff(FfiDiffScope::WorkingTree, SAMPLE_DIFF.into())
        .expect("load");
    handle
        .toggle_reviewed(FfiDiffScope::WorkingTree, "a.rs".into())
        .expect("toggle");

    assert_eq!(listener.signals.lock().unwrap().len(), 1);
    assert_eq!(
        listener.signals.lock().unwrap()[0].domain,
        MvpDomainKind::DiffRead
    );

    let batch = handle.drain_changes(0).expect("drain");
    assert_eq!(batch.changes.len(), 2);
    assert!(!batch.has_more);

    // Panicking listener is caught, counted, and re-arms wake for next mutation.
    *listener.panic_on_call.lock().unwrap() = true;
    handle
        .toggle_reviewed(FfiDiffScope::WorkingTree, "a.rs".into())
        .expect("toggle with panicking listener");
    assert_eq!(handle.listener_failures(), 1);

    *listener.panic_on_call.lock().unwrap() = false;
    handle
        .toggle_reviewed(FfiDiffScope::WorkingTree, "a.rs".into())
        .expect("toggle recovered");
    assert_eq!(listener.signals.lock().unwrap().len(), 2);

    assert!(handle.unsubscribe(sub_id));
    assert!(!handle.unsubscribe(sub_id));

    let reentrant = Arc::new(ReentrantDrainingListener {
        handle: Arc::clone(&handle),
        drained_count: Mutex::new(0),
    });
    let r_id = handle
        .subscribe(Arc::clone(&reentrant) as Arc<dyn MvpChangeListener>)
        .expect("subscribe reentrant");
    assert!(*reentrant.drained_count.lock().unwrap() >= 2);
    assert!(handle.unsubscribe(r_id));
}

#[test]
fn listener_replacement_on_drop_and_stale_callback_failure_preserve_wake_coalescing() {
    // Case 1: Foreign listener's Drop subscribes a replacement while changes are pending.
    let handle = DiffReadStoreHandle::new(default_diff_parse_config());
    handle
        .load_unified_diff(FfiDiffScope::WorkingTree, SAMPLE_DIFF.into())
        .expect("load");

    let replacement = Arc::new(RecordingListener::default());
    let first = Arc::new(ReplaceOnDropListener {
        handle: Arc::clone(&handle),
        replacement: Arc::clone(&replacement),
        replaced_id: Mutex::new(None),
    });
    let first_id = handle
        .subscribe(Arc::clone(&first) as Arc<dyn MvpChangeListener>)
        .expect("subscribe first");
    drop(first);

    // Unsubscribe drops `first` outside the lock, which subscribes `replacement` (1 immediate wake).
    assert!(handle.unsubscribe(first_id));
    assert_eq!(replacement.signals.lock().unwrap().len(), 1);

    // A subsequent mutation WITHOUT any drain must NOT emit a duplicate wake to `replacement`.
    handle
        .toggle_reviewed(FfiDiffScope::WorkingTree, "a.rs".into())
        .expect("toggle");
    assert_eq!(replacement.signals.lock().unwrap().len(), 1);

    // Case 2: Obsolete callback returning Err after draining and advancing drain_epoch must NOT
    // re-arm the newer cycle.
    let handle2 = DiffReadStoreHandle::new(default_diff_parse_config());
    handle2
        .load_unified_diff(FfiDiffScope::WorkingTree, SAMPLE_DIFF.into())
        .expect("load");
    let _ = handle2.drain_changes(DEFAULT_MVP_DRAIN_BATCH_BYTES);

    let flaky = Arc::new(DrainMutateThenFailListener {
        handle: Arc::clone(&handle2),
        wakes: AtomicUsize::new(0),
        triggered_once: AtomicBool::new(false),
    });
    let id2 = handle2
        .subscribe(Arc::clone(&flaky) as Arc<dyn MvpChangeListener>)
        .expect("subscribe flaky");
    handle2
        .toggle_reviewed(FfiDiffScope::WorkingTree, "a.rs".into())
        .expect("trigger cycle 1 + cycle 2");
    assert_eq!(flaky.wakes.load(Ordering::SeqCst), 2);
    assert_eq!(handle2.listener_failures(), 1);

    // Cycle 2 was already woken and NOT drained; another mutation must emit ZERO extra wakes.
    handle2
        .toggle_reviewed(FfiDiffScope::WorkingTree, "a.rs".into())
        .expect("no duplicate wake");
    assert_eq!(flaky.wakes.load(Ordering::SeqCst), 2);
    assert!(handle2.unsubscribe(id2));
}

#[test]
fn barrier_controlled_concurrent_subscribe_and_mutation_coalesces_without_deadlock() {
    let handle = DiffReadStoreHandle::new(default_diff_parse_config());
    handle
        .load_unified_diff(FfiDiffScope::WorkingTree, SAMPLE_DIFF.into())
        .expect("load");
    let _ = handle.drain_changes(DEFAULT_MVP_DRAIN_BATCH_BYTES);

    let listener = Arc::new(RecordingListener::default());
    let barrier = Arc::new(Barrier::new(2));

    let h_sub = Arc::clone(&handle);
    let l_sub = Arc::clone(&listener);
    let b_sub = Arc::clone(&barrier);
    let t_sub = thread::spawn(move || {
        b_sub.wait();
        h_sub
            .subscribe(l_sub as Arc<dyn MvpChangeListener>)
            .expect("subscribe")
    });

    let h_mut = Arc::clone(&handle);
    let b_mut = Arc::clone(&barrier);
    let t_mut = thread::spawn(move || {
        b_mut.wait();
        for _ in 0..8 {
            h_mut
                .toggle_reviewed(FfiDiffScope::WorkingTree, "a.rs".into())
                .expect("toggle");
        }
    });

    let sub_id = t_sub.join().expect("sub thread");
    t_mut.join().expect("mut thread");

    // Without any drain, at most 1 wake (and exactly 1 since 8 mutations ran) must be delivered.
    assert_eq!(listener.signals.lock().unwrap().len(), 1);
    assert!(handle.unsubscribe(sub_id));
}

#[test]
fn terminal_pr_and_files_handles_round_trip_all_core_capabilities() {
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
        observed_seq: 2,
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
        prs.upsert_checks("pr-42".into(), "stale-sha".into(), vec![]),
        Err(MvpDomainError::StaleHeadSha { .. })
    ));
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

    let files = FilesStoreHandle::new(64 * 1024, 100);
    for bad in ["../etc/passwd", "./C:/x", "./~/x", ".\n", "\t"] {
        assert!(
            matches!(
                files.cache_file_preview(bad.into(), "x".into(), false, 1),
                Err(MvpDomainError::PathOutsideWorkspace { .. })
            ),
            "expected PathOutsideWorkspace for {bad:?}"
        );
    }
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
fn guarded_store_poison_containment_blocks_reads_mutates_drains_and_subscribes() {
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

    // Mutate panic permanently poisons.
    let g_mut = GuardedStore::new(MvpDomainKind::Files, DummyStore);
    assert_eq!(
        g_mut.mutate::<()>(|_| panic!("mutate boom")).unwrap_err(),
        MvpDomainError::Poisoned
    );
    assert_eq!(
        g_mut.read(|_| Ok(())).unwrap_err(),
        MvpDomainError::Poisoned
    );
    assert_eq!(
        g_mut.drain(0, |_, _| ()).unwrap_err(),
        MvpDomainError::Poisoned
    );
    assert_eq!(
        g_mut
            .subscribe(Arc::new(RecordingListener::default()))
            .unwrap_err(),
        MvpDomainError::Poisoned
    );

    // Read panic and drain panic also permanently poison.
    let g_read = GuardedStore::new(MvpDomainKind::DiffRead, DummyStore);
    assert_eq!(
        g_read.read::<()>(|_| panic!("read boom")).unwrap_err(),
        MvpDomainError::Poisoned
    );
    assert_eq!(
        g_read.read(|_| Ok(())).unwrap_err(),
        MvpDomainError::Poisoned
    );

    let g_drain = GuardedStore::new(MvpDomainKind::Prs, DummyStore);
    assert_eq!(
        g_drain
            .drain::<()>(0, |_, _| panic!("drain boom"))
            .unwrap_err(),
        MvpDomainError::Poisoned
    );
    assert_eq!(
        g_drain.mutate(|_| Ok(())).unwrap_err(),
        MvpDomainError::Poisoned
    );
}
