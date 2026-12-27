//! The cold-storage pass on a scratch data folder: one background tick packs an idle thread and
//! leaves a thread with an active run alone; a thread that fails is held back, not retried.

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use goat2_contracts::{
    DeliveredAs, DeliveryOutcome, EngineDriver, EngineRef, EngineTurnRef, InputAccepted,
    InputDelivered, InputId, InputMode, InputSource, RunAccepted, RunFinished, RunOutcome,
    RunStarted,
};
use serde_json::json;

use super::*;

fn now_policy() -> ColdPolicy {
    ColdPolicy {
        min_idle: Duration::ZERO,
        archived_min_idle: Duration::ZERO,
        seal_min_log_bytes: 1024,
    }
}

fn created() -> ThreadCreated {
    serde_json::from_value(json!({
        "kind": "user", "title": "cold", "followUpMode": "steer",
        "engine": {
            "providerInstanceId": "codex",
            "modelSelection": {"instanceId": "codex", "model": "m"},
            "runtimeMode": "full-access", "cwd": "/work"
        }
    }))
    .unwrap()
}

fn input(id: &str) -> LogEvent {
    LogEvent::InputAccepted(InputAccepted {
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
        input_id: InputId::new(id),
        from: InputSource::User,
        mode: InputMode::Followup,
        text: format!("question {id}"),
        attachments: Vec::new(),
        context_records: Vec::new(),
        client_request_id: format!("cr-{id}"),
        kind: None,
        source: None,
        request_hash: None,
        starts_run: false,
        model_override: None,
        quoted_message: None,
        trigger: None,
    })
}

fn run_start(run: &str, input_id: &str) -> Vec<LogEvent> {
    vec![
        input(input_id),
        LogEvent::RunStarted(RunStarted {
            run_id: RunId::new(run),
            input_ids: vec![InputId::new(input_id)],
            generation: 1,
            engine_ref: Some(EngineRef {
                driver: EngineDriver::Codex,
                id: "codex-thread-1".into(),
            }),
        }),
        LogEvent::RunAccepted(RunAccepted {
            run_id: RunId::new(run),
            engine_turn_ref: Some(EngineTurnRef {
                driver: EngineDriver::Codex,
                id: format!("turn-{run}"),
            }),
            actual_execution: None,
        }),
        LogEvent::InputDelivered(InputDelivered {
            input_id: InputId::new(input_id),
            run_id: RunId::new(run),
            delivered_as: DeliveredAs::Turn,
            outcome: DeliveryOutcome::Accepted,
        }),
    ]
}

/// A command item with about 3 KB of output: the store keeps the output in a blob file.
fn tool_item(run: &str, id: &str) -> LogEvent {
    let output: String = (0..120)
        .map(|i| format!("test case_{i}_{id} ... ok\n"))
        .collect();
    LogEvent::ItemCompleted(
        serde_json::from_value(json!({
            "runId": run,
            "item": {
                "id": id, "threadId": "t", "runId": run, "providerThreadId": null,
                "providerTurnId": "turn-1", "nativeItemRef": null, "parentItemId": null,
                "ordinal": 1, "status": "completed", "title": null, "startedAt": null,
                "completedAt": "2026-11-28T10:00:00Z", "updatedAt": "2026-11-28T10:00:00Z",
                "type": "command_execution", "input": "cargo test", "output": output
            },
            "engineLocator": {"turnId": "turn-1", "itemId": id}
        }))
        .unwrap(),
    )
}

/// Thread `id` with `runs` finished runs of four tool outputs each, then one more run left
/// active when `active`.
fn fill(store: &dyn ThreadStore, id: &ThreadId, runs: usize, active: bool) {
    store.create(id, created()).unwrap();
    for n in 0..runs {
        let run = format!("r{n}");
        let mut events = run_start(&run, &format!("i{n}"));
        for k in 0..4 {
            events.push(tool_item(&run, &format!("{run}-c{k}")));
        }
        events.push(LogEvent::RunFinished(RunFinished {
            stopped_by: None,
            run_id: RunId::new(&run),
            outcome: RunOutcome::Completed,
            reason: None,
            token_usage: None,
            model_unavailable: None,
        }));
        store.append(id, events).unwrap();
    }
    if active {
        let mut events = run_start("live", "i-live");
        events.push(tool_item("live", "live-c0"));
        store.append(id, events).unwrap();
    }
}

fn loose_blobs(dir: &Path, id: &str) -> usize {
    std::fs::read_dir(dir.join("threads").join(id).join("blobs"))
        .unwrap()
        .filter(|e| {
            let name = e.as_ref().unwrap().file_name().into_string().unwrap();
            name.ends_with(".txt") && !name.starts_with('.')
        })
        .count()
}

fn all_blobs(store: &dyn ThreadStore, id: &ThreadId) -> Vec<Vec<u8>> {
    store
        .read_after(id, 0)
        .unwrap()
        .iter()
        .filter_map(|line| match &line.event {
            LogEvent::ItemCompleted(item) => item.blob.as_ref(),
            _ => None,
        })
        .map(|blob| store.read_blob(id, blob).unwrap())
        .collect()
}

#[test]
fn one_tick_packs_an_idle_thread_and_leaves_an_active_run_alone() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let (idle, busy) = (ThreadId::new("idle"), ThreadId::new("busy"));
    fill(&store, &idle, 6, false);
    fill(&store, &busy, 2, true);
    assert_eq!(loose_blobs(dir.path(), "idle"), 24);
    assert_eq!(loose_blobs(dir.path(), "busy"), 9);
    let idle_before = (
        store.read_after(&idle, 0).unwrap(),
        all_blobs(&store, &idle),
    );
    let busy_lines = store.read_after(&busy, 0).unwrap();

    let mut maintenance = ColdMaintenance::default();
    let totals = maintenance
        .tick(&store, &now_policy(), &|| false)
        .expect("a writable store runs the tick");
    assert_eq!(totals.candidates, 1, "{totals:?}");
    assert_eq!(totals.threads_compacted, 1, "{totals:?}");
    assert_eq!(totals.threads_failed + totals.threads_skipped, 0);
    assert_eq!(totals.blobs_packed, 24, "{totals:?}");
    assert_eq!(totals.loose_files_removed, 24, "{totals:?}");
    assert!(
        totals.log_bytes_after < totals.log_bytes_before,
        "{totals:?}"
    );
    assert!(totals.pack_bytes > 0);
    assert_eq!(loose_blobs(dir.path(), "idle"), 0);
    // The idle thread reads the same lines and blob bytes; the active one was not touched.
    assert_eq!(
        (
            store.read_after(&idle, 0).unwrap(),
            all_blobs(&store, &idle)
        ),
        idle_before
    );
    assert_eq!(loose_blobs(dir.path(), "busy"), 9);
    assert_eq!(store.read_after(&busy, 0).unwrap(), busy_lines);

    // The next tick finds nothing new to do.
    let again = maintenance.tick(&store, &now_policy(), &|| false).unwrap();
    assert_eq!(again.candidates, 0, "{again:?}");
}

#[test]
fn a_dry_run_counts_and_a_stopped_pass_leaves_the_rest() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    for name in ["a", "b", "c"] {
        fill(&store, &ThreadId::new(name), 3, false);
    }
    let mut backoff = ColdBackoff::default();
    let dry = run_cold_pass(
        &store,
        &now_policy(),
        ColdPassLimits::unbounded(),
        true,
        &mut backoff,
        &|| false,
    )
    .unwrap();
    assert_eq!(
        (dry.candidates, dry.remaining, dry.threads_compacted),
        (3, 3, 0)
    );
    assert_eq!(loose_blobs(dir.path(), "a"), 12);

    let limited = ColdPassLimits {
        max_threads: 1,
        deadline: None,
    };
    let one = run_cold_pass(&store, &now_policy(), limited, false, &mut backoff, &|| {
        false
    })
    .unwrap();
    assert_eq!((one.threads_compacted, one.remaining), (1, 2), "{one:?}");
    let stopped = run_cold_pass(
        &store,
        &now_policy(),
        ColdPassLimits::unbounded(),
        false,
        &mut backoff,
        &|| true,
    )
    .unwrap();
    assert_eq!((stopped.threads_compacted, stopped.remaining), (0, 2));
    // The default policy (seven idle days) finds nothing in threads made a moment ago.
    assert!(
        store
            .cold_candidates(&cold_policy_for_days(None))
            .is_empty()
    );
    assert_eq!(
        store.cold_candidates(&cold_policy_for_days(Some(0))).len(),
        2
    );
}

/// After a host start every finished thread used to be a candidate again, ahead of newer ones, and
/// used up the tick's thread limit: a host that restarts often never reached a thread that still
/// needed packing.
#[test]
fn finished_threads_do_not_keep_a_tick_from_new_work_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    {
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        for n in 0..COLD_TICK_MAX_THREADS + 5 {
            fill(&store, &ThreadId::new(format!("done-{n:02}")), 1, false);
        }
        let first = run_cold_pass(
            &store,
            &now_policy(),
            ColdPassLimits::unbounded(),
            false,
            &mut ColdBackoff::default(),
            &|| false,
        )
        .unwrap();
        assert_eq!(first.remaining, 0, "{first:?}");
        assert_eq!(loose_blobs(dir.path(), "done-00"), 0);
    }
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    // Finished threads are remembered across starts: none is a candidate again until it changes.
    assert!(store.cold_candidates(&now_policy()).is_empty());
    // The limit holds without that memory as well (a lost or older file).
    drop(store);
    std::fs::remove_file(dir.path().join("cold-threads-v1.jsonl")).unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    assert_eq!(
        store.cold_candidates(&now_policy()).len(),
        COLD_TICK_MAX_THREADS + 5
    );
    fill(&store, &ThreadId::new("z-new"), 1, false);
    assert_eq!(loose_blobs(dir.path(), "z-new"), 4);

    // No deadline: only the thread limit is under test, not the speed of this machine.
    let limits = ColdPassLimits {
        max_threads: COLD_TICK_MAX_THREADS,
        deadline: None,
    };
    let totals = run_cold_pass(
        &store,
        &now_policy(),
        limits,
        false,
        &mut ColdBackoff::default(),
        &|| false,
    )
    .unwrap();
    assert_eq!(loose_blobs(dir.path(), "z-new"), 0, "{totals:?}");
    assert_eq!(totals.remaining, 0, "{totals:?}");
}

/// [LaneAStore] whose cold storage fails for thread "bad".
struct FailingCold {
    inner: LaneAStore,
    attempts: AtomicUsize,
}

impl ThreadStore for FailingCold {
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
    fn cold_candidates(&self, policy: &ColdPolicy) -> Vec<ThreadId> {
        self.inner.cold_candidates(policy)
    }
    fn compact_cold_thread(&self, id: &ThreadId, policy: &ColdPolicy) -> StoreResult<ColdReport> {
        if id.as_str() == "bad" {
            self.attempts.fetch_add(1, Ordering::SeqCst);
            return Err(StoreError::Io(std::io::Error::other("disk said no")));
        }
        self.inner.compact_cold_thread(id, policy)
    }
}

/// A new thread under a finished one's id, at the same head, is not finished, also after a restart.
#[test]
fn a_thread_that_takes_a_finished_ones_id_is_compacted() {
    for restart in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (mut store, _) = LaneAStore::open(dir.path()).unwrap();
        let id = ThreadId::new("t");
        fill(&store, &id, 1, false);
        let head = store.card(&id).unwrap().applied_seq;
        ThreadStore::compact_cold_thread(&store, &id, &now_policy()).unwrap();
        assert!(store.cold_candidates(&now_policy()).is_empty());
        store.delete(&id).unwrap();
        fill(&store, &id, 1, false);
        assert_eq!(store.card(&id).unwrap().applied_seq, head);
        if restart {
            drop(store);
            store = LaneAStore::open(dir.path()).unwrap().0;
        }
        assert_eq!(store.cold_candidates(&now_policy()), [id]);
    }
}

#[test]
fn a_failing_thread_is_held_back_and_not_retried_each_tick() {
    let dir = tempfile::tempdir().unwrap();
    let (inner, _) = LaneAStore::open(dir.path()).unwrap();
    let store = FailingCold {
        inner,
        attempts: AtomicUsize::new(0),
    };
    fill(&store, &ThreadId::new("bad"), 2, false);
    fill(&store, &ThreadId::new("good"), 2, false);
    let mut maintenance = ColdMaintenance::default();
    let first = maintenance.tick(&store, &now_policy(), &|| false).unwrap();
    assert_eq!(
        (first.threads_failed, first.threads_compacted),
        (1, 1),
        "{first:?}"
    );
    assert_eq!(maintenance.held_back(), 1);
    for _ in 0..3 {
        let next = maintenance.tick(&store, &now_policy(), &|| false).unwrap();
        assert_eq!(next.threads_failed, 0, "{next:?}");
    }
    assert_eq!(store.attempts.load(Ordering::SeqCst), 1);
    assert_eq!(loose_blobs(dir.path(), "good"), 0);
    assert_eq!(loose_blobs(dir.path(), "bad"), 8);
}

/// The background loop on a scratch data folder: a tick waits while the gate says busy, the next
/// one packs the idle thread and leaves the active run alone, and a gate answering `None` ends it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_background_loop_packs_on_a_quiet_tick_and_ends_when_the_host_is_gone() {
    use std::sync::Mutex;
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let store: Arc<dyn ThreadStore> = Arc::new(store);
    fill(&*store, &ThreadId::new("idle"), 3, false);
    fill(&*store, &ThreadId::new("busy"), 1, true);
    // Each gate answer in turn: busy, quiet, then the host is gone.
    let answers = Arc::new(Mutex::new(vec![
        None,
        Some(ColdHold::Clear),
        Some(ColdHold::Always),
    ]));
    let asked = Arc::new(AtomicUsize::new(0));
    let gate = {
        let (store, answers, asked) = (store.clone(), answers.clone(), asked.clone());
        move || {
            asked.fetch_add(1, Ordering::SeqCst);
            let hold = answers.lock().unwrap().pop().flatten()?;
            Some((store.clone(), hold))
        }
    };
    let task = super::cold_loop::spawn_cold_maintenance_with(
        Duration::from_millis(20),
        now_policy(),
        gate,
        |_| {},
    );
    tokio::time::timeout(Duration::from_secs(30), task)
        .await
        .expect("the loop ends once the gate answers None")
        .unwrap();
    assert_eq!(asked.load(Ordering::SeqCst), 3);
    assert_eq!(loose_blobs(dir.path(), "idle"), 0);
    assert_eq!(loose_blobs(dir.path(), "busy"), 5);
}

/// Runs the loop on one idle thread with the same gate answer `ticks` times, then ends it.
/// Returns the thread's loose files afterwards (12: never packed).
async fn loose_after_held_ticks(hold: ColdHold, ticks: u32) -> usize {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let store: Arc<dyn ThreadStore> = Arc::new(store);
    fill(&*store, &ThreadId::new("idle"), 3, false);
    let mut asked = 0;
    let gate = move || {
        asked += 1;
        (asked <= ticks).then(|| (store.clone(), hold))
    };
    let every = Duration::from_millis(5);
    let task = super::cold_loop::spawn_cold_maintenance_with(every, now_policy(), gate, |_| {});
    tokio::time::timeout(Duration::from_secs(30), task)
        .await
        .expect("the loop ends once the gate answers None")
        .unwrap();
    loose_blobs(dir.path(), "idle")
}

/// A hub that is always over the load threshold still compacts, once an hour; a machine out of
/// memory never does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn load_holds_a_bounded_number_of_ticks_and_critical_pressure_holds_all() {
    let limit = COLD_MAX_HELD_TICKS;
    assert_eq!(loose_after_held_ticks(ColdHold::Bounded, limit).await, 12);
    assert_eq!(
        loose_after_held_ticks(ColdHold::Bounded, limit + 1).await,
        0
    );
    assert_eq!(
        loose_after_held_ticks(ColdHold::Always, limit * 3).await,
        12
    );
    // A low disk outweighs load at once.
    assert_eq!(loose_after_held_ticks(ColdHold::Urgent, 1).await, 0);
}

#[test]
fn only_resource_pressure_holds_a_tick() {
    use goat2_host_kit::pressure::{Level, Reason, Signal};
    let reason = |signal, level| Reason {
        signal,
        level,
        message: String::new(),
    };
    let held = |reasons: &[Reason]| cold_tick_held_by(reasons);
    assert_eq!(held(&[]), ColdHold::Clear);
    assert_eq!(
        held(&[reason(Signal::Disk, Level::Critical)]),
        ColdHold::Urgent
    );
    assert_eq!(
        held(&[reason(Signal::Load, Level::Elevated)]),
        ColdHold::Bounded
    );
    assert_eq!(
        held(&[
            reason(Signal::Disk, Level::Critical),
            reason(Signal::Cpu, Level::Critical)
        ]),
        ColdHold::Urgent
    );
    for signal in [Signal::Memory, Signal::Thermal, Signal::EventLoop] {
        for level in [Level::Elevated, Level::Critical] {
            assert_eq!(
                held(&[reason(Signal::Load, Level::Elevated), reason(signal, level)]),
                ColdHold::Always
            );
        }
    }
}

#[test]
fn a_store_without_cold_storage_has_no_candidates_and_refuses_compaction() {
    struct Plain(LaneAStore);
    impl Plain {
        fn compact(&self) -> StoreResult<ColdReport> {
            ThreadStore::compact_cold_thread(self, &ThreadId::new("t"), &ColdPolicy::default())
        }
    }
    impl ThreadStore for Plain {
        fn index_epoch(&self) -> Epoch {
            self.0.index_epoch()
        }
        fn create(&self, id: &ThreadId, created: ThreadCreated) -> StoreResult<Appended> {
            self.0.create(id, created)
        }
        fn append(&self, id: &ThreadId, events: Vec<LogEvent>) -> StoreResult<Appended> {
            self.0.append(id, events)
        }
        fn card(&self, id: &ThreadId) -> Option<ThreadCard> {
            self.0.card(id)
        }
        fn fold(&self, id: &ThreadId) -> Option<Fold> {
            self.0.fold(id)
        }
        fn cards(&self) -> Vec<ThreadCard> {
            self.0.cards()
        }
        fn cards_after(&self, after: Option<&CardCursor>) -> CardsAfter {
            self.0.cards_after(after)
        }
        fn subscribe_cards(
            &self,
            after: Option<&CardCursor>,
        ) -> (CardsAfter, std::sync::mpsc::Receiver<StoreCardUpdate>) {
            self.0.subscribe_cards(after)
        }
        fn delete(&self, id: &ThreadId) -> StoreResult<()> {
            self.0.delete(id)
        }
        fn thread_epoch(&self, id: &ThreadId) -> Option<Epoch> {
            self.0.thread_epoch(id)
        }
        fn last_seq(&self, id: &ThreadId) -> Option<u64> {
            self.0.last_seq(id)
        }
        fn read_after(&self, id: &ThreadId, after: u64) -> StoreResult<Vec<LogLine>> {
            self.0.read_after(id, after)
        }
        fn read_page(
            &self,
            id: &ThreadId,
            before: u64,
            limit: usize,
        ) -> StoreResult<(Vec<LogLine>, bool)> {
            self.0.read_page(id, before, limit)
        }
        fn read_blob(&self, id: &ThreadId, blob: &BlobRef) -> StoreResult<Vec<u8>> {
            self.0.read_blob(id, blob)
        }
        fn latest_checkpoint_seq(&self, id: &ThreadId) -> StoreResult<Option<u64>> {
            self.0.latest_checkpoint_seq(id)
        }
        fn latest_run_started(&self, id: &ThreadId) -> StoreResult<Option<RunId>> {
            self.0.latest_run_started(id)
        }
        fn flush(&self) -> StoreResult<()> {
            self.0.flush()
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let store = Plain(LaneAStore::open(dir.path()).unwrap().0);
    fill(&store, &ThreadId::new("t"), 2, false);
    assert!(store.cold_candidates(&now_policy()).is_empty());
    assert!(matches!(
        store.compact(),
        Err(StoreError::Io(e)) if e.kind() == std::io::ErrorKind::Unsupported
    ));
}
