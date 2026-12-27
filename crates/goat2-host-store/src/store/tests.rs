use super::*;
use goat2_contracts::{
    EngineConfig, FollowUpMode, InputAccepted, InputMode, InputSource, ModelSelection, RuntimeMode,
    ThreadKind,
};

#[test]
fn concurrent_appends_keep_the_cached_fold_in_seq_order() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let store = Arc::new(store);
    let id = ThreadId::new("t");
    store
        .create(
            &id,
            ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::User,
                title: "t".into(),
                project_id: None,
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
                    provider_instance_id: "codex".into(),
                    model_selection: ModelSelection {
                        instance_id: "codex".into(),
                        model: "m".into(),
                        options: None,
                    },
                    runtime_mode: RuntimeMode::FullAccess,
                    cwd: "/tmp".into(),
                },
                follow_up_mode: FollowUpMode::Steer,
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();
    let workers: Vec<_> = (0..8)
        .map(|w| {
            let (store, id) = (store.clone(), id.clone());
            std::thread::spawn(move || {
                for i in 0..25 {
                    store
                        .append(
                            &id,
                            vec![LogEvent::InputAccepted(InputAccepted {
                                context_records: Vec::new(),
                                created_by: None,
                                sender_thread_id: None,
                                creation_source: None,
                                input_id: format!("in_{w}_{i}").into(),
                                from: InputSource::User,
                                kind: None,
                                source: None,
                                request_hash: None,
                                mode: InputMode::Followup,
                                text: "x".into(),
                                attachments: vec![],
                                client_request_id: format!("k_{w}_{i}"),
                                starts_run: false,
                                model_override: None,
                                quoted_message: None,
                                trigger: None,
                            })],
                        )
                        .unwrap();
                }
            })
        })
        .collect();
    for w in workers {
        w.join().unwrap();
    }
    let in_log: Vec<String> = store
        .read_after(&id, 0)
        .unwrap()
        .into_iter()
        .filter_map(|l| match l.event {
            LogEvent::InputAccepted(i) => Some(i.input_id.to_string()),
            _ => None,
        })
        .collect();
    let cached: Vec<String> = store
        .fold(&id)
        .unwrap()
        .queued_inputs
        .into_iter()
        .map(|q| q.input_id.to_string())
        .collect();
    assert_eq!(in_log.len(), 200);
    assert_eq!(cached, in_log, "the cache follows the log order");
}
/// A child being spawned shares this process's open files until it execs, the store lock
/// included: reopening a just-dropped store must not be refused for it (seen as rare
/// Locked / AlreadyRunning failures of tests that reopen a data dir while other tests spawn
/// processes). Without Store::open's wait and unlock-on-drop about 7% of these reopens failed.
#[cfg(unix)]
#[test]
fn reopening_a_dropped_store_is_not_refused_while_children_are_spawned() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let dir = tempfile::tempdir().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let spawner = {
        let stop = stop.clone();
        std::thread::spawn(move || {
            let mut ran = 0;
            while !stop.load(Ordering::SeqCst) {
                let status = std::process::Command::new("true").status();
                assert!(status.is_ok_and(|s| s.success()), "a child must really run");
                ran += 1;
            }
            ran
        })
    };
    let mut refused = 0;
    for _ in 0..500 {
        match LaneAStore::open(dir.path()) {
            Ok((store, _)) => drop(store),
            Err(StoreError::Locked) => refused += 1,
            Err(e) => panic!("{e}"),
        }
    }
    stop.store(true, Ordering::SeqCst);
    let ran = spawner.join().unwrap();
    assert!(ran > 0, "no child was spawned during the reopens");
    assert_eq!(refused, 0);
}

/// A store another holder keeps open is still refused, after Store::open's wait.
#[test]
fn a_held_store_is_still_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (_held, _) = LaneAStore::open(dir.path()).unwrap();
    let started = std::time::Instant::now();
    assert!(matches!(
        LaneAStore::open(dir.path()),
        Err(StoreError::Locked)
    ));
    assert!(started.elapsed() >= goat2_thread_store::LOCK_WAIT);
}

struct CountingStore {
    inner: LaneAStore,
    page_sized_calls: std::sync::atomic::AtomicUsize,
}

impl ThreadStore for CountingStore {
    fn index_epoch(&self) -> Epoch {
        self.inner.index_epoch()
    }
    fn create(&self, id: &ThreadId, created: ThreadCreated) -> StoreResult<Appended> {
        self.inner.create(id, created)
    }
    fn append(&self, id: &ThreadId, events: Vec<LogEvent>) -> StoreResult<Appended> {
        self.inner.append(id, events)
    }
    fn card(&self, id: &ThreadId) -> Option<ThreadCard> {
        self.inner.card(id)
    }
    fn fold(&self, id: &ThreadId) -> Option<Fold> {
        self.inner.fold(id)
    }
    fn cards(&self) -> Vec<ThreadCard> {
        self.inner.cards()
    }
    fn cards_after(&self, after: Option<&CardCursor>) -> CardsAfter {
        self.inner.cards_after(after)
    }
    fn subscribe_cards(
        &self,
        after: Option<&CardCursor>,
    ) -> (CardsAfter, std::sync::mpsc::Receiver<StoreCardUpdate>) {
        self.inner.subscribe_cards(after)
    }
    fn delete(&self, id: &ThreadId) -> StoreResult<()> {
        self.inner.delete(id)
    }
    fn thread_epoch(&self, id: &ThreadId) -> Option<Epoch> {
        self.inner.thread_epoch(id)
    }
    fn last_seq(&self, id: &ThreadId) -> Option<u64> {
        self.inner.last_seq(id)
    }
    fn read_after(&self, id: &ThreadId, after: u64) -> StoreResult<Vec<LogLine>> {
        self.inner.read_after(id, after)
    }
    fn read_page(
        &self,
        id: &ThreadId,
        before: u64,
        limit: usize,
    ) -> StoreResult<(Vec<LogLine>, bool)> {
        self.inner.read_page(id, before, limit)
    }
    fn read_page_cursor(
        &self,
        id: &ThreadId,
        before: u64,
        limit: usize,
    ) -> StoreResult<(Vec<LogLine>, bool, Option<u64>)> {
        self.inner.read_page_cursor(id, before, limit)
    }
    fn read_page_sized(
        &self,
        id: &ThreadId,
        before: u64,
        limit: usize,
    ) -> StoreResult<(Vec<(LogLine, usize)>, bool, Option<u64>)> {
        self.page_sized_calls
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.inner.read_page_sized(id, before, limit)
    }
    fn read_blob(&self, id: &ThreadId, blob: &BlobRef) -> StoreResult<Vec<u8>> {
        self.inner.read_blob(id, blob)
    }
    fn latest_checkpoint_seq(&self, id: &ThreadId) -> StoreResult<Option<u64>> {
        self.inner.latest_checkpoint_seq(id)
    }
    fn latest_run_started(&self, id: &ThreadId) -> StoreResult<Option<RunId>> {
        self.inner.latest_run_started(id)
    }
    fn flush(&self) -> StoreResult<()> {
        self.inner.flush()
    }
}

#[test]
fn read_after_and_read_after_bounded_preserve_order_and_stop_early() {
    use std::sync::atomic::Ordering;
    let dir = tempfile::tempdir().unwrap();
    let (inner, _) = LaneAStore::open_unsynced(dir.path()).unwrap();
    let store = CountingStore {
        inner,
        page_sized_calls: std::sync::atomic::AtomicUsize::new(0),
    };
    let id = ThreadId::new("big");
    store
        .create(
            &id,
            ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::User,
                title: "big".into(),
                project_id: None,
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
                    provider_instance_id: "codex".into(),
                    model_selection: ModelSelection {
                        instance_id: "codex".into(),
                        model: "m".into(),
                        options: None,
                    },
                    runtime_mode: RuntimeMode::FullAccess,
                    cwd: "/tmp".into(),
                },
                follow_up_mode: FollowUpMode::Steer,
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();
    // Append 1,200 lines (> 2 pages of 512) to test multi-page O(N) read_after and early stop.
    for batch in 0..12 {
        let events: Vec<LogEvent> = (0..100)
            .map(|k| {
                let n = batch * 100 + k;
                LogEvent::InputAccepted(InputAccepted {
                    context_records: Vec::new(),
                    created_by: None,
                    sender_thread_id: None,
                    creation_source: None,
                    input_id: format!("in_{n}").into(),
                    from: InputSource::User,
                    kind: None,
                    source: None,
                    request_hash: None,
                    mode: InputMode::Followup,
                    text: format!("msg {n}: {}", "a".repeat(200)),
                    attachments: vec![],
                    client_request_id: format!("cr_{n}"),
                    starts_run: false,
                    model_override: None,
                    quoted_message: None,
                    trigger: None,
                })
            })
            .collect();
        store.append(&id, events).unwrap();
    }
    let head = store.last_seq(&id).unwrap();
    assert_eq!(head, 1201);

    // Full read_after preserves exact oldest-first order across 3 pages.
    let all = store.read_after(&id, 0).unwrap();
    let seqs: Vec<u64> = all.iter().map(|l| l.seq).collect();
    assert_eq!(seqs, (1..=head).collect::<Vec<_>>());

    // Edge case: missing thread.
    assert!(matches!(
        store.read_after_bounded(&ThreadId::new("missing"), 0, 128, 1024 * 1024),
        Err(StoreError::ThreadMissing(_))
    ));

    // Edge case: after >= head -> empty, 0 page reads.
    store.page_sized_calls.store(0, Ordering::SeqCst);
    let empty = store
        .read_after_bounded(&id, head, 128, 1024 * 1024)
        .unwrap();
    assert!(matches!(empty, ReadAfterBounded::Lines(ref l) if l.is_empty()));
    assert_eq!(store.page_sized_calls.load(Ordering::SeqCst), 0);

    // Within bounds (last 50 lines): returns exact lines matching read_after.
    store.page_sized_calls.store(0, Ordering::SeqCst);
    let tail = store
        .read_after_bounded(&id, head - 50, 128, 1024 * 1024)
        .unwrap();
    let ReadAfterBounded::Lines(lines) = tail else {
        panic!("expected Lines within bound");
    };
    assert_eq!(
        lines.iter().map(|l| l.seq).collect::<Vec<_>>(),
        ((head - 49)..=head).collect::<Vec<_>>()
    );
    assert_eq!(store.page_sized_calls.load(Ordering::SeqCst), 1);

    // Exceeds max_events (128) on a 1,201-line thread: stops after 1 page read!
    store.page_sized_calls.store(0, Ordering::SeqCst);
    let over_events = store.read_after_bounded(&id, 1, 128, 1024 * 1024).unwrap();
    assert!(matches!(over_events, ReadAfterBounded::Exceeded));
    assert_eq!(
        store.page_sized_calls.load(Ordering::SeqCst),
        1,
        "must stop on first page without scanning older pages"
    );

    // Exceeds max_bytes (10 KiB) with fewer than 128 events: stops after 1 page read!
    store.page_sized_calls.store(0, Ordering::SeqCst);
    let over_bytes = store
        .read_after_bounded(&id, head - 100, 128, 10 * 1024)
        .unwrap();
    assert!(matches!(over_bytes, ReadAfterBounded::Exceeded));
    assert_eq!(store.page_sized_calls.load(Ordering::SeqCst), 1);
}

#[test]
fn a_writer_that_panicked_under_the_thread_write_lock_does_not_block_later_writes() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let store = Arc::new(store);
    let id = ThreadId::new("t");
    // A second handle keeps the poisoned lock in the map (the last handle would remove it).
    let kept = store.write_lock(&id);
    let lock = store.write_lock(&id);
    let poisoner = std::thread::spawn(move || {
        let _held = lock.lock().unwrap();
        panic!("writer panics while holding the thread write lock");
    });
    assert!(poisoner.join().is_err());
    assert!(kept.is_poisoned());
    assert!(store.write_lock(&id).is_poisoned());
    // Before the fix this panicked with "write: PoisonError".
    store
        .create(
            &id,
            ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::User,
                title: "t".into(),
                project_id: None,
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
                    provider_instance_id: "codex".into(),
                    model_selection: ModelSelection {
                        instance_id: "codex".into(),
                        model: "m".into(),
                        options: None,
                    },
                    runtime_mode: RuntimeMode::FullAccess,
                    cwd: "/tmp".into(),
                },
                follow_up_mode: FollowUpMode::Steer,
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();
    assert!(store.card(&id).is_some());
}

/// The write lock map holds only threads being written: an entry goes with its last writer,
/// whether the thread was written by one writer or by many at once, or deleted.
#[test]
fn write_lock_entries_go_with_their_last_writer() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open_unsynced(dir.path()).unwrap();
    let store = Arc::new(store);
    let created = || -> ThreadCreated {
        serde_json::from_value(serde_json::json!({
            "kind": "user", "title": "t", "followUpMode": "steer",
            "engine": {
                "providerInstanceId": "codex",
                "modelSelection": {"instanceId": "codex", "model": "m"},
                "runtimeMode": "full-access", "cwd": "/tmp"
            }
        }))
        .unwrap()
    };
    let input = |id: String| {
        LogEvent::InputAccepted(InputAccepted {
            context_records: Vec::new(),
            created_by: None,
            sender_thread_id: None,
            creation_source: None,
            input_id: id.clone().into(),
            from: InputSource::User,
            kind: None,
            source: None,
            request_hash: None,
            mode: InputMode::Followup,
            text: "x".into(),
            attachments: vec![],
            client_request_id: format!("k_{id}"),
            starts_run: false,
            model_override: None,
            quoted_message: None,
            trigger: None,
        })
    };
    for n in 0..40 {
        let id = ThreadId::new(format!("t{n}"));
        store.create(&id, created()).unwrap();
        store.append(&id, vec![input(format!("i{n}"))]).unwrap();
        if n % 2 == 0 {
            store.delete(&id).unwrap();
        }
    }
    assert_eq!(
        store.write_lock_entries(),
        0,
        "one entry per thread ever seen"
    );

    let shared = ThreadId::new("shared");
    store.create(&shared, created()).unwrap();
    let workers: Vec<_> = (0..6)
        .map(|w| {
            let (store, id) = (store.clone(), shared.clone());
            std::thread::spawn(move || {
                for i in 0..20 {
                    store
                        .append(&id, vec![input(format!("s_{w}_{i}"))])
                        .unwrap();
                }
            })
        })
        .collect();
    for w in workers {
        w.join().unwrap();
    }
    assert_eq!(store.fold(&shared).unwrap().queued_inputs.len(), 120);
    assert_eq!(store.write_lock_entries(), 0);

    // A held lock keeps its entry, so a second writer meets the same lock.
    let held = store.write_lock(&shared);
    let again = store.write_lock(&shared);
    assert!(Arc::ptr_eq(&held.lock, &again.lock));
    drop(again);
    assert_eq!(store.write_lock_entries(), 1);
    drop(held);
    assert_eq!(store.write_lock_entries(), 0);
}

/// The store's status counts (host status thread counts) equal a walk over its cards.
#[test]
fn lane_a_card_status_counts_equal_a_walk_over_its_cards() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open_unsynced(dir.path()).unwrap();
    let created: ThreadCreated = serde_json::from_value(serde_json::json!({
        "kind": "user", "title": "t", "followUpMode": "steer",
        "engine": {
            "providerInstanceId": "codex",
            "modelSelection": {"instanceId": "codex", "model": "m"},
            "runtimeMode": "full-access", "cwd": "/tmp"
        }
    }))
    .unwrap();
    for n in 0..3 {
        store
            .create(&ThreadId::new(format!("t{n}")), created.clone())
            .unwrap();
    }
    store
        .append(
            &ThreadId::new("t1"),
            vec![LogEvent::InputAccepted(InputAccepted {
                context_records: Vec::new(),
                created_by: None,
                sender_thread_id: None,
                creation_source: None,
                input_id: "q".into(),
                from: InputSource::User,
                kind: None,
                source: None,
                request_hash: None,
                mode: InputMode::Followup,
                text: "x".into(),
                attachments: vec![],
                client_request_id: "k_q".into(),
                starts_run: false,
                model_override: None,
                quoted_message: None,
                trigger: None,
            })],
        )
        .unwrap();
    let kept = ThreadStore::card_status_counts(&store);
    assert_eq!(kept, CardStatusCounts::of_cards(&store.cards()));
    assert_eq!(kept.queued, 1);
}

/// Many writers of one thread finishing at once: the last of them always removes the entry
/// (each handle is released under the map lock).
#[test]
fn concurrent_last_write_locks_never_leave_an_entry_behind() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open_unsynced(dir.path()).unwrap();
    let store = Arc::new(store);
    let id = ThreadId::new("contended");
    for _ in 0..200 {
        let start = Arc::new(std::sync::Barrier::new(4));
        let workers: Vec<_> = (0..4)
            .map(|_| {
                let (store, id, start) = (store.clone(), id.clone(), start.clone());
                std::thread::spawn(move || {
                    let handle = store.write_lock(&id);
                    start.wait();
                    drop(handle);
                })
            })
            .collect();
        for w in workers {
            w.join().unwrap();
        }
        assert_eq!(store.write_lock_entries(), 0);
    }
}
