//! Host thread actions end to end on the fake engine: settle / unsettle, snooze and its wake,
//! the auto-settle sweep, and all of it across a host restart.

#[cfg(unix)]
#[path = "support/write_script.rs"]
mod test_script;

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{
    BlobRef, CardCursor, ClientFrame, Epoch, Fold, LogEvent, LogLine, ModelSelection, RequestKind,
    SettledOverride, ThreadCard, ThreadChanged, ThreadCreated, ThreadCursor, ThreadId, ThreadKind,
    ThreadStatus,
};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::EngineEvent;
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::{Appended, CardsAfter, LaneAStore, StoreResult, ThreadStore, card_cursor};
use goat2_host::thread_actions::{OrganizeOp, effective_snoozed, format_ms, now_ms, parse_ms};

const HOUR: Duration = Duration::from_secs(3600);

struct T {
    host: Host,
    fake: FakeEngine,
    /// Calls that read a thread's log (pages, tails, checkpoints, blobs).
    body_reads: Reads,
    /// Runs once, just before the next conditional append commits (forces an interleaving).
    before_append_if: Hook,
    /// Runs once, right after the next conditional append committed, before the host
    /// broadcasts it.
    after_append_if: Hook,
    /// Runs once, right after the next thread creation committed, before the host broadcasts it.
    after_create: Hook,
    /// Every append the host made through the store seam, as (thread, event types), in order.
    batches: Batches,
    /// Makes the store's latest-run lookup fail (a log read error).
    fail_run_lookup: Arc<std::sync::atomic::AtomicBool>,
    /// The next this-many conditional appends fail (a store error).
    fail_append_if: Arc<std::sync::atomic::AtomicUsize>,
    /// Runs once, just before the next store delete (a command racing the delete).
    before_delete: Hook,
    /// Makes store deletes fail before anything changed (the thread stays).
    fail_delete: Arc<std::sync::atomic::AtomicBool>,
}

/// Log reads through the store seam, per thread, since the host opened.
type Reads = Arc<std::sync::Mutex<std::collections::HashMap<ThreadId, usize>>>;
type Batches = Arc<std::sync::Mutex<Vec<(ThreadId, Vec<String>)>>>;

type HookFn = Box<dyn FnOnce(&LaneAStore, &ThreadId) + Send>;
type Hook = Arc<std::sync::Mutex<Option<HookFn>>>;
type Worker = Arc<std::sync::Mutex<Option<std::thread::JoinHandle<bool>>>>;
type LiveRx = tokio::sync::broadcast::Receiver<goat2_host::api::ThreadLive>;

/// Lane A's store, counting every read of a thread's log the host asks for through the store
/// seam (lane A's own internal readiness check on a thread's first touch is not counted).
struct CountingStore {
    inner: Arc<LaneAStore>,
    body_reads: Reads,
    before_append_if: Hook,
    after_append_if: Hook,
    after_create: Hook,
    batches: Batches,
    fail_run_lookup: Arc<std::sync::atomic::AtomicBool>,
    /// The next this-many conditional appends fail (a store error).
    fail_append_if: Arc<std::sync::atomic::AtomicUsize>,
    before_delete: Hook,
    fail_delete: Arc<std::sync::atomic::AtomicBool>,
}

impl CountingStore {
    fn record(&self, id: &ThreadId, appended: &StoreResult<Option<Appended>>) {
        if let Ok(Some(appended)) = appended {
            let tags = appended
                .lines
                .iter()
                .map(|l| l.event.type_tag().to_owned())
                .collect();
            self.batches.lock().unwrap().push((id.clone(), tags));
        }
    }
    fn read(&self, id: &ThreadId) {
        *self
            .body_reads
            .lock()
            .unwrap()
            .entry(id.clone())
            .or_default() += 1;
    }
}

impl ThreadStore for CountingStore {
    fn index_epoch(&self) -> Epoch {
        self.inner.index_epoch()
    }
    fn create(&self, id: &ThreadId, created: ThreadCreated) -> StoreResult<Appended> {
        let out = self.inner.create(id, created);
        let hook = self.after_create.lock().unwrap().take();
        if let Some(hook) = hook {
            hook(&self.inner, id);
        }
        out
    }
    fn append(&self, id: &ThreadId, events: Vec<LogEvent>) -> StoreResult<Appended> {
        let out = self.inner.append(id, events).map(Some);
        self.record(id, &out);
        out.map(|a| a.expect("append writes"))
    }
    fn append_if(
        &self,
        id: &ThreadId,
        expected: &ThreadCursor,
        events: Vec<LogEvent>,
    ) -> StoreResult<Option<Appended>> {
        let hook = self.before_append_if.lock().unwrap().take();
        if let Some(hook) = hook {
            hook(&self.inner, id);
        }
        if self
            .fail_append_if
            .fetch_update(
                std::sync::atomic::Ordering::SeqCst,
                std::sync::atomic::Ordering::SeqCst,
                |n| n.checked_sub(1),
            )
            .is_ok()
        {
            return Err(goat2_host::store::StoreError::ThreadMissing(format!(
                "{id} (injected write failure)"
            )));
        }
        let out = self.inner.append_if(id, expected, events);
        self.record(id, &out);
        let hook = self.after_append_if.lock().unwrap().take();
        if let Some(hook) = hook {
            hook(&self.inner, id);
        }
        out
    }
    fn append_decided(
        &self,
        id: &ThreadId,
        build: &mut dyn FnMut(&ThreadCard) -> Vec<LogEvent>,
    ) -> StoreResult<Option<Appended>> {
        // The same "write lands just before the commit" hook as append_if: here it lands before
        // the locked read, so the decision must see it.
        let hook = self.before_append_if.lock().unwrap().take();
        if let Some(hook) = hook {
            hook(&self.inner, id);
        }
        let out = self.inner.append_decided(id, build);
        self.record(id, &out);
        out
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
    ) -> (
        CardsAfter,
        std::sync::mpsc::Receiver<goat2_host::store::StoreCardUpdate>,
    ) {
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
        self.read(id);
        self.inner.read_after(id, after)
    }
    fn read_page(
        &self,
        id: &ThreadId,
        before: u64,
        limit: usize,
    ) -> StoreResult<(Vec<LogLine>, bool)> {
        self.read(id);
        self.inner.read_page(id, before, limit)
    }
    fn read_blob(&self, id: &ThreadId, blob: &BlobRef) -> StoreResult<Vec<u8>> {
        self.read(id);
        self.inner.read_blob(id, blob)
    }
    fn latest_checkpoint_seq(&self, id: &ThreadId) -> StoreResult<Option<u64>> {
        self.read(id);
        self.inner.latest_checkpoint_seq(id)
    }
    fn delete_seq(&self, id: &ThreadId) -> (Option<u64>, StoreResult<()>) {
        let hook = self.before_delete.lock().unwrap().take();
        if let Some(hook) = hook {
            hook(&self.inner, id);
        }
        if self.fail_delete.load(std::sync::atomic::Ordering::SeqCst) {
            return (
                None,
                Err(goat2_host::store::StoreError::ThreadMissing(format!(
                    "{id} (injected delete failure)"
                ))),
            );
        }
        self.inner.delete_seq(id)
    }
    fn latest_run_started(&self, id: &ThreadId) -> StoreResult<Option<goat2_contracts::RunId>> {
        self.read(id);
        if self
            .fail_run_lookup
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            return Err(goat2_host::store::StoreError::ThreadMissing(format!(
                "{id} (injected read failure)"
            )));
        }
        self.inner.latest_run_started(id)
    }
    fn flush(&self) -> StoreResult<()> {
        self.inner.flush()
    }
}

fn opts(
    dir: &std::path::Path,
    generation: u64,
    auto_settle_after: Option<Duration>,
) -> HostOptions {
    HostOptions {
        idle_stop: Duration::from_secs(30),
        memory_sample: Duration::from_secs(3600),
        auto_settle_after,
        auto_settle_sweep: Duration::from_secs(3600),
        ..HostOptions::new(
            dir.to_path_buf(),
            generation,
            "ui-token".into(),
            "/tmp".into(),
        )
    }
}

async fn open(path: &std::path::Path, generation: u64, auto_settle_after: Option<Duration>) -> T {
    let (store, report) = LaneAStore::open(path).unwrap();
    let settled: Vec<ThreadId> = report
        .settled
        .iter()
        .map(|s| ThreadId::new(s.thread_id.clone()))
        .collect();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let body_reads: Reads = Arc::default();
    let before_append_if: Hook = Arc::default();
    let after_append_if: Hook = Arc::default();
    let after_create: Hook = Arc::default();
    let batches: Batches = Arc::default();
    let fail_run_lookup: Arc<std::sync::atomic::AtomicBool> = Arc::default();
    let fail_append_if: Arc<std::sync::atomic::AtomicUsize> = Arc::default();
    let before_delete: Hook = Arc::default();
    let fail_delete: Arc<std::sync::atomic::AtomicBool> = Arc::default();
    let host = Host::open(
        opts(path, generation, auto_settle_after),
        Arc::new(CountingStore {
            inner: Arc::new(store),
            body_reads: body_reads.clone(),
            before_append_if: before_append_if.clone(),
            after_append_if: after_append_if.clone(),
            after_create: after_create.clone(),
            batches: batches.clone(),
            fail_run_lookup: fail_run_lookup.clone(),
            fail_append_if: fail_append_if.clone(),
            before_delete: before_delete.clone(),
            fail_delete: fail_delete.clone(),
        }),
        Arc::new(fake.clone()),
        StallRecorder::open(path).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&settled).await.unwrap();
    T {
        host,
        fake,
        body_reads,
        before_append_if,
        after_append_if,
        after_create,
        batches,
        fail_run_lookup,
        fail_append_if,
        before_delete,
        fail_delete,
    }
}

type Body<R> =
    Box<dyn FnOnce(T) -> std::pin::Pin<Box<dyn std::future::Future<Output = R> + Send>> + Send>;

/// One host generation on its own runtime: dropping the runtime drops the host and releases
/// the data folder lock, as a quit does.
fn generation<R: Send + 'static>(
    path: &std::path::Path,
    n: u64,
    auto_settle_after: Option<Duration>,
    body: Body<R>,
) -> R {
    let path = path.to_path_buf();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async move {
            let t = open(&path, n, auto_settle_after).await;
            let host = t.host.clone();
            let out = body(t).await;
            host.shutdown().await;
            out
        })
    })
    .join()
    .unwrap()
}

async fn eventually(what: &str, f: impl Fn() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "timed out waiting for: {what}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn start_thread(t: &T, key: &str, text: Option<&str>) -> ThreadId {
    t.host
        .command(ClientFrame::StartThread {
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: format!("r-{key}"),
            client_request_id: key.into(),
            kind: ThreadKind::User,
            title: Some(key.into()),
            bot_id: None,
            parent: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "test-model".into(),
                options: None,
            }),
            runtime_mode: None,
            cwd: Some("/tmp".into()),
            text: text.map(str::to_owned),
            mode: None,
            side_chat_of: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap()
}

fn card(t: &T, id: &ThreadId) -> ThreadCard {
    t.host.store().card(id).unwrap()
}

fn changes(t: &T, id: &ThreadId) -> Vec<ThreadChanged> {
    t.host
        .store()
        .read_after(id, 0)
        .unwrap()
        .into_iter()
        .filter_map(|l| match l.event {
            LogEvent::ThreadChanged(c) => Some(*c),
            _ => None,
        })
        .collect()
}

fn keys(change: &ThreadChanged) -> BTreeSet<String> {
    serde_json::to_value(change)
        .unwrap()
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect()
}

fn set(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|s| (*s).to_owned()).collect()
}

fn running(t: &T, id: &ThreadId) -> bool {
    t.fake.active_turn(id).is_some()
}

#[tokio::test]
async fn settle_waits_for_the_run_and_unsettle_reopens() {
    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    let id = start_thread(&t, "settle", Some("go")).await;
    eventually("running", || running(&t, &id)).await;
    let refused = t
        .host
        .organize(
            &id,
            OrganizeOp::Settle {
                settled_at: None,
                expected_latest_run_id: None,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(
        refused.message,
        format!("Thread {id} is still running. Stop it before settling.")
    );
    t.fake.finish_turn(&id, "done");
    eventually("idle", || card(&t, &id).status == ThreadStatus::Idle).await;
    let settled = t
        .host
        .organize(
            &id,
            OrganizeOp::Settle {
                settled_at: None,
                expected_latest_run_id: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(settled.settled_override, Some(SettledOverride::Settled));
    assert!(settled.settled_at.is_some());
    assert_eq!(
        keys(changes(&t, &id).last().unwrap()),
        set(&["settledAt", "settledOverride"])
    );
    // Settling again writes nothing.
    let writes = changes(&t, &id).len();
    t.host
        .organize(
            &id,
            OrganizeOp::Settle {
                settled_at: None,
                expected_latest_run_id: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(changes(&t, &id).len(), writes);
    let reopened = t.host.organize(&id, OrganizeOp::Unsettle).await.unwrap();
    assert_eq!(reopened.settled_override, Some(SettledOverride::Active));
    assert_eq!(reopened.settled_at, None);
    assert!(reopened.unsettled_at.is_some());
    assert_eq!(
        keys(changes(&t, &id).last().unwrap()),
        set(&["settledAt", "settledOverride", "unsettledAt"])
    );
    let missing = t
        .host
        .organize(&ThreadId::from("nope"), OrganizeOp::Unsettle)
        .await
        .unwrap_err();
    assert_eq!(missing.code.as_str(), "thread_not_found");
}

#[tokio::test]
async fn an_approval_wakes_a_snoozed_running_thread() {
    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    let id = start_thread(&t, "snooze-approval", Some("go")).await;
    eventually("running", || running(&t, &id)).await;
    // v1 allows a snooze while the run goes on.
    let snoozed = t
        .host
        .organize(
            &id,
            OrganizeOp::Snooze {
                snoozed_until: format_ms(now_ms() + 3_600_000),
            },
        )
        .await
        .unwrap();
    assert!(effective_snoozed(&snoozed, now_ms()));
    let mut cards = t.host.watch_cards();
    t.fake.emit(
        &id,
        EngineEvent::RequestOpened {
            turn_id: t.fake.active_turn(&id).unwrap(),
            key: "k1".into(),
            item_id: None,
            kind: RequestKind::Approval,
            summary: "Run it?".into(),
            item: None,
        },
    );
    eventually("approval on the card", || card(&t, &id).needs_you.is_some()).await;
    let woke = card(&t, &id);
    assert!(!effective_snoozed(&woke, now_ms()));
    // The snooze stays stored: after the answer the thread sleeps until its time.
    assert!(woke.snoozed_until.is_some());
    // The card change reached subscribers (relayed from the store's card channel, so it can
    // arrive a moment after the store has it).
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(goat2_host::api::CardUpdate::Changed(c)) = cards.recv().await
                && c.id == id
                && c.needs_you.is_some()
            {
                return;
            }
        }
    })
    .await
    .expect("the card change reached subscribers");
    // With the approval open, snoozing again is refused (v1 Orchestrator.ts:3000-3010).
    let refused = t
        .host
        .organize(
            &id,
            OrganizeOp::Snooze {
                snoozed_until: format_ms(now_ms() + 3_600_000),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(
        refused.message,
        format!("Thread {id} has a pending approval and cannot be snoozed.")
    );
}

#[tokio::test]
async fn the_sweep_settles_quiet_threads_and_leaves_the_rest() {
    let dir = tempfile::tempdir().unwrap();
    // No background sweep (auto_settle_after None): the test runs each pass with its own quiet
    // time, so a startup pass cannot race it. Inactivity timing itself is in the unit tests.
    let t = open(dir.path(), 1, None).await;
    let quiet = start_thread(&t, "quiet", None).await;
    let pinned = start_thread(&t, "pinned", None).await;
    let off = start_thread(&t, "auto-off", None).await;
    let busy = start_thread(&t, "busy", Some("go")).await;
    t.host
        .command(
            serde_json::from_value(serde_json::json!({
                "type": "pin_thread", "reqId": "r", "clientRequestId": "pin", "threadId": pinned,
            }))
            .unwrap(),
        )
        .await
        .unwrap();
    t.host
        .organize(&off, OrganizeOp::SetAutoSettle { enabled: false })
        .await
        .unwrap();
    eventually("busy running", || running(&t, &busy)).await;
    // The background sweep is off.
    assert_eq!(t.host.sweep_auto_settle().await, 0);
    // Nothing has been quiet for an hour.
    assert_eq!(t.host.sweep_auto_settle_after(HOUR).await, 0);
    // Quiet since an earlier millisecond than now: due with no quiet time asked for.
    tokio::time::sleep(Duration::from_millis(5)).await;
    let quiet_since = card(&t, &quiet).updated_at;
    assert_eq!(t.host.sweep_auto_settle_after(Duration::ZERO).await, 1);
    let settled = card(&t, &quiet);
    assert_eq!(settled.settled_override, Some(SettledOverride::Settled));
    // v1 settles at the start of the quiet time, not at the sweep.
    assert_eq!(
        settled.settled_at,
        Some(format_ms(parse_ms(&quiet_since).unwrap()))
    );
    for id in [&pinned, &off, &busy] {
        assert_eq!(card(&t, id).settled_override, None, "{id}");
    }
    // A person's choice is never overridden by the sweep.
    t.host.organize(&quiet, OrganizeOp::Unsettle).await.unwrap();
    tokio::time::sleep(Duration::from_millis(5)).await;
    assert_eq!(t.host.sweep_auto_settle_after(Duration::ZERO).await, 0);
    assert_eq!(
        card(&t, &quiet).settled_override,
        Some(SettledOverride::Active)
    );
}

#[tokio::test]
async fn writes_landing_between_a_decision_and_its_commit() {
    let dir = tempfile::tempdir().unwrap();
    // No background sweep; the test runs the pass itself.
    let t = open(dir.path(), 1, None).await;
    let pin_now = |inner: &LaneAStore, id: &ThreadId| {
        inner
            .append(
                id,
                vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                    pinned_at: Some(Some(format_ms(now_ms()))),
                    ..ThreadChanged::default()
                }))],
            )
            .unwrap();
    };
    // The sweep's settle: a pin lands after the sweep decided on the card, before the commit.
    let id = start_thread(&t, "race-auto", None).await;
    tokio::time::sleep(Duration::from_millis(5)).await;
    *t.before_append_if.lock().unwrap() = Some(Box::new(pin_now));
    assert_eq!(t.host.sweep_auto_settle_after(Duration::ZERO).await, 0);
    assert!(t.before_append_if.lock().unwrap().is_none(), "the hook ran");
    let pinned = card(&t, &id);
    assert!(pinned.pinned_at.is_some());
    assert_eq!(pinned.settled_override, None);
    // Pinned now, so the next pass leaves it alone.
    assert_eq!(t.host.sweep_auto_settle_after(Duration::ZERO).await, 0);

    // A person's settle is decided again on the newer card: settled, and the pin cleared.
    let id = start_thread(&t, "race-person", None).await;
    *t.before_append_if.lock().unwrap() = Some(Box::new(pin_now));
    let settled = t
        .host
        .organize(
            &id,
            OrganizeOp::Settle {
                settled_at: None,
                expected_latest_run_id: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(settled.settled_override, Some(SettledOverride::Settled));
    assert_eq!(settled.pinned_at, None);

    // A decision on a deleted thread made again under the same id never commits.
    let id = start_thread(&t, "race-remade", None).await;
    let old = card(&t, &id);
    let store = t.host.store();
    store.delete(&id).unwrap();
    let created = ThreadCreated {
        kind: ThreadKind::User,
        title: "remade".into(),
        project_id: None,
        bot_id: None,
        parent: None,
        engine: old.engine.clone(),
        follow_up_mode: old.follow_up_mode.clone(),
        launched_by: None,
        side_chat_of: None,
        forked_from: None,
        engine_ref: None,
        workspace: None,
        client_request_id: None,
        request_hash: None,
    };
    let remade = store.create(&id, created).unwrap().card;
    assert_eq!(remade.applied_seq, old.applied_seq);
    assert_ne!(remade.epoch, old.epoch);
    assert!(
        store
            .append_if(
                &id,
                &card_cursor(&old),
                vec![LogEvent::ThreadChanged(Box::default())]
            )
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .append_if(
                &id,
                &card_cursor(&remade),
                vec![LogEvent::ThreadChanged(Box::default())]
            )
            .unwrap()
            .is_some()
    );
}

#[test]
fn snooze_settle_and_auto_settle_survive_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    // Generation 1: automatic settlement off; leave a snoozed thread, a settled one and a quiet one.
    let (snoozed, settled, quiet, wake) = generation(
        &path,
        1,
        None,
        Box::new(|t: T| {
            Box::pin(async move {
                let snoozed = start_thread(&t, "g1-snoozed", None).await;
                let settled = start_thread(&t, "g1-settled", None).await;
                let quiet = start_thread(&t, "g1-quiet", None).await;
                let wake = now_ms() + 60 * 60 * 1_000;
                t.host
                    .organize(
                        &snoozed,
                        OrganizeOp::Snooze {
                            snoozed_until: format_ms(wake),
                        },
                    )
                    .await
                    .unwrap();
                t.host
                    .organize(
                        &settled,
                        OrganizeOp::Settle {
                            settled_at: None,
                            expected_latest_run_id: None,
                        },
                    )
                    .await
                    .unwrap();
                (snoozed, settled, quiet, wake)
            })
        }),
    );
    std::thread::sleep(Duration::from_millis(400));
    let ids = [snoozed.clone(), settled.clone(), quiet.clone()];
    // Generation 2: the startup sweep settles the quiet thread and leaves the snoozed one (a
    // snoozed thread is never a candidate) and the settled one as they were.
    let (snoozed_card, settled_card, quiet_card, (body_reads, every_card), started) = generation(
        &path,
        2,
        Some(Duration::from_millis(300)),
        Box::new(move |t: T| {
            Box::pin(async move {
                let started = now_ms();
                eventually("startup sweep", || {
                    card(&t, &quiet).settled_override == Some(SettledOverride::Settled)
                })
                .await;
                // A second pass changes nothing.
                assert_eq!(t.host.sweep_auto_settle().await, 0);
                // Counted since the store opened, so the first sweep (started inside
                // Host::start) is included. The test itself reads cards only.
                let body_reads = t.body_reads.lock().unwrap().clone();
                let every_card: Vec<ThreadId> =
                    t.host.store().cards().into_iter().map(|c| c.id).collect();
                (
                    card(&t, &snoozed),
                    card(&t, &settled),
                    card(&t, &quiet),
                    (body_reads, every_card),
                    started,
                )
            })
        }),
    );
    assert_eq!(snoozed_card.snoozed_until, Some(format_ms(wake)));
    assert!(effective_snoozed(&snoozed_card, now_ms()));
    assert_eq!(snoozed_card.settled_override, None);
    // The sweep and the settle it causes ask the store seam for no thread log: the only reads
    // are host startup's command dedupe (lane E, core/commands.rs rebuild_dedupe), which reads
    // each of the newest 50 threads (here every thread, the main bot's too) once. The
    // settled-by-sweep thread was read no more often.
    assert!(ids.iter().all(|id| every_card.contains(id)));
    let expected: std::collections::HashMap<ThreadId, usize> =
        every_card.into_iter().map(|id| (id, 1)).collect();
    assert_eq!(body_reads, expected);
    assert_eq!(
        settled_card.settled_override,
        Some(SettledOverride::Settled)
    );
    assert_eq!(quiet_card.settled_override, Some(SettledOverride::Settled));
    // v1 settles at the start of the quiet time, before this host even started.
    assert!(parse_ms(quiet_card.settled_at.as_deref().unwrap()).unwrap() < started);
}
/// Inside a store hook (a write committed, not yet broadcast): rename the thread from another OS
/// thread and wait until that rename finished or 500 ms passed. Without per-thread publish order
/// the rename commits and broadcasts at once, ahead of the write in progress; with it, the rename
/// waits for that broadcast. The worker's result is left in `done` for the test to join.
fn race_rename(host: &Host, id: &ThreadId, key: &str, done: &Worker) -> HookFn {
    race_write(host, id, key, done, false)
}

/// [race_rename], or with `via_actor` a snooze through the thread's actor instead: person
/// commands (rename) queue behind the host's command lock, so a race with thread creation (itself
/// a command) needs a writer outside it, as a timer or an agent action is.
fn race_write(host: &Host, id: &ThreadId, key: &str, done: &Worker, via_actor: bool) -> HookFn {
    let host = host.clone();
    let id = id.clone();
    let key = key.to_owned();
    let done = done.clone();
    let runtime = tokio::runtime::Handle::current();
    Box::new(move |_: &LaneAStore, created: &ThreadId| {
        let id = if id.as_str().is_empty() {
            created.clone()
        } else {
            id
        };
        let (finished_tx, finished_rx) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let renamed = if via_actor {
                runtime
                    .block_on(host.organize(
                        &id,
                        OrganizeOp::Snooze {
                            snoozed_until: format_ms(now_ms() + 3_600_000),
                        },
                    ))
                    .is_ok()
            } else {
                runtime
                    .block_on(host.command(ClientFrame::RenameThread {
                        req_id: "r".into(),
                        client_request_id: key,
                        thread_id: id,
                        title: "renamed".into(),
                    }))
                    .is_ok()
            };
            let _ = finished_tx.send(());
            renamed
        });
        let _ = finished_rx.recv_timeout(Duration::from_millis(500));
        *done.lock().unwrap() = Some(worker);
    })
}

/// The next `n` live lines of a thread, each within 30 s.
async fn live_seqs(rx: &mut LiveRx, n: usize) -> Vec<u64> {
    let mut seqs = Vec::new();
    while seqs.len() < n {
        match tokio::time::timeout(Duration::from_secs(30), rx.recv()).await {
            Ok(Ok(goat2_host::api::ThreadLive::Line(line))) => seqs.push(line.seq),
            Ok(Ok(_)) => {}
            other => panic!(
                "live line {} of {n} missing: {other:?} after {seqs:?}",
                seqs.len() + 1
            ),
        }
    }
    seqs
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_write_racing_the_sweeps_broadcast_reaches_live_subscribers_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    let id = start_thread(&t, "order", None).await;
    tokio::time::sleep(Duration::from_millis(5)).await;
    let (mut live, _) = t.host.watch_thread(&id);
    let done = Arc::default();
    // Right after the sweep's settle committed, before it was broadcast, a rename races it.
    *t.after_append_if.lock().unwrap() = Some(race_rename(&t.host, &id, "order-rename", &done));
    assert_eq!(t.host.sweep_auto_settle_after(Duration::ZERO).await, 1);
    let seqs = live_seqs(&mut live, 2).await;
    let worker = done.lock().unwrap().take().expect("the hook ran");
    assert!(worker.join().unwrap(), "the rename succeeded");
    assert!(seqs[0] < seqs[1], "live lines out of order: {seqs:?}");
    assert_eq!(card(&t, &id).title, "renamed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_write_racing_thread_creation_reaches_live_subscribers_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    let done = Arc::default();
    let live: Arc<std::sync::Mutex<Option<LiveRx>>> = Arc::default();
    // Right after the store created the thread, before thread.created was broadcast: subscribe
    // (as a screen that found the card would) and race a snooze through the actor.
    let rename = race_write(&t.host, &ThreadId::from(""), "create-race", &done, true);
    let host = t.host.clone();
    let slot = live.clone();
    *t.after_create.lock().unwrap() = Some(Box::new(move |store: &LaneAStore, id: &ThreadId| {
        *slot.lock().unwrap() = Some(host.watch_thread(id).0);
        rename(store, id);
    }));
    let id = start_thread(&t, "created-order", None).await;
    let mut live = live.lock().unwrap().take().expect("the hook ran");
    let seqs = live_seqs(&mut live, 2).await;
    let worker = done.lock().unwrap().take().expect("the hook ran");
    assert!(worker.join().unwrap(), "the snooze succeeded");
    assert_eq!(seqs, vec![1, 2], "live lines out of order");
    assert!(card(&t, &id).snoozed_until.is_some());
}
async fn send_text(t: &T, id: &ThreadId, key: &str) {
    t.host
        .command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: format!("r-{key}"),
            client_request_id: key.into(),
            thread_id: id.clone(),
            text: "more".into(),
            mode: goat2_contracts::InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn a_new_message_takes_the_thread_out_of_done_and_its_snooze() {
    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    // Settled by a person: the next message clears the settlement and stamps unsettledAt.
    let id = start_thread(&t, "resume-settled", None).await;
    t.host
        .organize(
            &id,
            OrganizeOp::Settle {
                settled_at: None,
                expected_latest_run_id: None,
            },
        )
        .await
        .unwrap();
    send_text(&t, &id, "resume-settled-1").await;
    let c = card(&t, &id);
    assert_eq!(c.settled_override, None);
    assert_eq!(c.settled_at, None);
    assert!(c.unsettled_at.is_some());
    // The clearing line comes in the same batch, right before the input.
    let lines = t.host.store().read_after(&id, 0).unwrap();
    let at = lines
        .iter()
        .position(|l| matches!(l.event, LogEvent::InputAccepted(_)))
        .unwrap();
    assert!(
        matches!(&lines[at - 1].event, LogEvent::ThreadChanged(c) if c.settled_override == Some(None))
    );

    // Reopened by a person (override active): cleared too, unsettledAt kept, so the thread can
    // be settled automatically again once quiet.
    let id = start_thread(&t, "resume-active", None).await;
    t.host.organize(&id, OrganizeOp::Unsettle).await.unwrap();
    let reopened_at = card(&t, &id).unsettled_at;
    assert!(reopened_at.is_some());
    send_text(&t, &id, "resume-active-1").await;
    let c = card(&t, &id);
    assert_eq!(c.settled_override, None);
    assert_eq!(c.unsettled_at, reopened_at);

    // Snoozed: a person's message ends the snooze.
    let id = start_thread(&t, "resume-snoozed", None).await;
    t.host
        .organize(
            &id,
            OrganizeOp::Snooze {
                snoozed_until: format_ms(now_ms() + 3_600_000),
            },
        )
        .await
        .unwrap();
    send_text(&t, &id, "resume-snoozed-1").await;
    let c = card(&t, &id);
    assert_eq!(c.snoozed_until, None);
    assert_eq!(c.snoozed_at, None);
}
#[tokio::test]
async fn a_sweep_settle_landing_before_a_message_or_pin_commits_is_undone_by_it() {
    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    let settle_now = |inner: &LaneAStore, id: &ThreadId| {
        inner
            .append(
                id,
                vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                    settled_override: Some(Some(SettledOverride::Settled)),
                    settled_at: Some(Some(format_ms(now_ms()))),
                    ..ThreadChanged::default()
                }))],
            )
            .unwrap();
    };
    // A message: the settle lands after the actor read the card, before the input commits.
    let id = start_thread(&t, "late-settle-message", None).await;
    *t.before_append_if.lock().unwrap() = Some(Box::new(settle_now));
    send_text(&t, &id, "late-settle-message-1").await;
    assert!(t.before_append_if.lock().unwrap().is_none(), "the hook ran");
    let c = card(&t, &id);
    assert_eq!(
        c.settled_override, None,
        "the message took the thread out of Done"
    );
    assert_eq!(c.settled_at, None);
    // A pin: same, and the pinned thread comes back active.
    let id = start_thread(&t, "late-settle-pin", None).await;
    *t.before_append_if.lock().unwrap() = Some(Box::new(settle_now));
    t.host
        .command(
            serde_json::from_value(serde_json::json!({
                "type": "pin_thread", "reqId": "r", "clientRequestId": "late-settle-pin-1", "threadId": id,
            }))
            .unwrap(),
        )
        .await
        .unwrap();
    assert!(t.before_append_if.lock().unwrap().is_none(), "the hook ran");
    let c = card(&t, &id);
    assert!(c.pinned_at.is_some());
    assert_eq!(c.settled_override, Some(SettledOverride::Active));
    assert_eq!(c.settled_at, None);
}

#[tokio::test]
async fn answering_an_engine_question_ends_the_snooze_and_declining_keeps_it() {
    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    for (key, outcome, ends) in [
        (
            "q-answered",
            goat2_contracts::RequestOutcome::Answered,
            true,
        ),
        (
            "q-declined",
            goat2_contracts::RequestOutcome::Decline,
            false,
        ),
    ] {
        let id = start_thread(&t, key, Some("go")).await;
        eventually("running", || running(&t, &id)).await;
        t.fake.emit(
            &id,
            EngineEvent::RequestOpened {
                turn_id: t.fake.active_turn(&id).unwrap(),
                key: format!("{key}-k"),
                item_id: None,
                kind: RequestKind::Question,
                summary: "Which one?".into(),
                item: None,
            },
        );
        let open_question = || {
            t.host
                .store()
                .fold(&id)
                .unwrap()
                .open_requests
                .iter()
                .find(|r| r.kind == RequestKind::Question)
                .map(|r| r.request_id.clone())
        };
        eventually("question open", || open_question().is_some()).await;
        // Snoozing an open question means "ask me later" (allowed).
        t.host
            .organize(
                &id,
                OrganizeOp::Snooze {
                    snoozed_until: format_ms(now_ms() + 3_600_000),
                },
            )
            .await
            .unwrap();
        t.host
            .command(ClientFrame::ResolveRequest {
                machine: None,
                req_id: "r".into(),
                client_request_id: format!("{key}-resolve"),
                thread_id: id.clone(),
                request_id: open_question().unwrap(),
                outcome,
                text: Some("this one".into()),
                answers: None,
                option_id: None,
            })
            .await
            .unwrap();
        assert_eq!(card(&t, &id).snoozed_until.is_none(), ends, "{key}");
    }
}

#[tokio::test]
async fn a_person_s_message_ends_the_snooze_whatever_its_request_id() {
    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    let id = start_thread(&t, "prefixed", None).await;
    t.host
        .organize(
            &id,
            OrganizeOp::Snooze {
                snoozed_until: format_ms(now_ms() + 3_600_000),
            },
        )
        .await
        .unwrap();
    // The prefix the actor uses for engine continuations does not make a person's message one.
    send_text(&t, &id, "continuation:not-really").await;
    assert_eq!(card(&t, &id).snoozed_until, None);
}
/// Wait until the wall clock is past the millisecond of `at` (an RFC 3339 card time), so the
/// next log line's time is strictly later.
async fn past(at: Option<&str>) {
    let at = parse_ms(at.expect("a card time")).expect("RFC 3339");
    while now_ms() <= at {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
}

#[tokio::test]
async fn the_host_s_snooze_wake_follows_the_card_s_own_times() {
    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    let snooze = |id: ThreadId| {
        let host = t.host.clone();
        async move {
            host.organize(
                &id,
                OrganizeOp::Snooze {
                    snoozed_until: format_ms(now_ms() + 3_600_000),
                },
            )
            .await
            .unwrap()
        }
    };
    let ask = |id: &ThreadId, key: &str| {
        t.fake.emit(
            id,
            EngineEvent::RequestOpened {
                turn_id: t.fake.active_turn(id).unwrap(),
                key: key.into(),
                item_id: None,
                kind: RequestKind::Question,
                summary: "Which one?".into(),
                item: None,
            },
        );
    };
    // A question asked before the snooze: "ask me later", the thread stays snoozed.
    let id = start_thread(&t, "times-question-before", Some("go")).await;
    eventually("running", || running(&t, &id)).await;
    ask(&id, "before");
    eventually("question on the card", || {
        card(&t, &id).needs_you_at.is_some()
    })
    .await;
    // The rules compare millisecond times strictly (v1 too): each next step waits until the
    // clock is past the previous one's millisecond, never a fixed sleep.
    past(card(&t, &id).needs_you_at.as_deref()).await;
    let snoozed = snooze(id.clone()).await;
    assert!(effective_snoozed(&snoozed, now_ms()));
    // A failure after the snooze wakes it.
    past(snoozed.snoozed_at.as_deref()).await;
    t.fake.crash(&id, "boom");
    eventually("failed", || card(&t, &id).status == ThreadStatus::Failed).await;
    let failed = card(&t, &id);
    assert!(failed.latest_run_completed_at.is_some());
    assert!(!effective_snoozed(&failed, now_ms()), "{failed:?}");

    // A question asked after the snooze wakes it.
    let id = start_thread(&t, "times-question-after", Some("go")).await;
    eventually("running", || running(&t, &id)).await;
    let snoozed = snooze(id.clone()).await;
    past(snoozed.snoozed_at.as_deref()).await;
    ask(&id, "after");
    eventually("question on the card", || {
        card(&t, &id).needs_you_at.is_some()
    })
    .await;
    assert!(!effective_snoozed(&card(&t, &id), now_ms()));
}
#[tokio::test]
async fn a_question_asked_after_the_snooze_wakes_it_even_with_an_older_one_open() {
    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    let id = start_thread(&t, "two-questions", Some("go")).await;
    eventually("running", || running(&t, &id)).await;
    let ask = |key: &str| {
        t.fake.emit(
            &id,
            EngineEvent::RequestOpened {
                turn_id: t.fake.active_turn(&id).unwrap(),
                key: key.into(),
                item_id: None,
                kind: RequestKind::Question,
                summary: format!("Question {key}?"),
                item: None,
            },
        );
    };
    ask("a");
    eventually("question A", || card(&t, &id).open_asks == 1).await;
    past(card(&t, &id).needs_you_at.as_deref()).await;
    let snoozed = t
        .host
        .organize(
            &id,
            OrganizeOp::Snooze {
                snoozed_until: format_ms(now_ms() + 3_600_000),
            },
        )
        .await
        .unwrap();
    assert!(
        effective_snoozed(&snoozed, now_ms()),
        "A was asked before the snooze"
    );
    past(snoozed.snoozed_at.as_deref()).await;
    ask("b");
    eventually("question B", || card(&t, &id).open_asks == 2).await;
    assert!(
        !effective_snoozed(&card(&t, &id), now_ms()),
        "B was asked after the snooze"
    );
}
#[tokio::test]
async fn a_settle_decides_once_on_the_locked_card_and_withdraws_in_its_own_commit() {
    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    // An idle thread with a question open outside any run: the agent's own (MCP request.ask,
    // withdrawable) or the engine session's (settle refused until answered).
    let idle_asking = |key: &'static str, engine: bool| {
        let t = &t;
        async move {
            let id = start_thread(t, key, Some("hi")).await;
            eventually("running", || running(t, &id)).await;
            assert!(t.fake.finish_turn(&id, "done"));
            eventually("idle", || card(t, &id).status == ThreadStatus::Idle).await;
            if engine {
                t.fake.emit(
                    &id,
                    EngineEvent::SessionRequestOpened {
                        key: format!("{key}-q"),
                        item_id: None,
                        kind: RequestKind::Question,
                        summary: "Anything else?".into(),
                        item: None,
                    },
                );
            } else {
                t.host
                    .store()
                    .append(
                        &id,
                        vec![LogEvent::RequestOpened(goat2_contracts::RequestOpened {
                            response_mode: None,
                            restart_questions: None,
                            resumed_after_restart: None,
                            computer_use_app: None,
                            opened_at: None,
                            request_id: format!("{key}-q").into(),
                            run_id: None,
                            item_id: None,
                            kind: RequestKind::Question,
                            summary: "Anything else?".into(),
                            context: None,
                            options: None,
                            recommended: None,
                            item: None,
                            origin: None,
                            expires_at: None,
                            secret: None,
                            handoff: None,
                            code_cell_approval: None,
                        })],
                    )
                    .unwrap();
            }
            eventually("question open", || card(t, &id).open_asks == 1).await;
            id
        }
    };
    // An archive landing just before the decision: refused, and the question is left open
    // (nothing was withdrawn).
    let id = idle_asking("archive-first", false).await;
    *t.before_append_if.lock().unwrap() = Some(Box::new(|inner: &LaneAStore, id: &ThreadId| {
        inner
            .append(
                id,
                vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                    archived_at: Some(Some(format_ms(now_ms()))),
                    ..ThreadChanged::default()
                }))],
            )
            .unwrap();
    }));
    let refused = t
        .host
        .organize(
            &id,
            OrganizeOp::Settle {
                settled_at: None,
                expected_latest_run_id: None,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(refused.message, format!("Thread {id} is archived."));
    assert!(t.before_append_if.lock().unwrap().is_none(), "the hook ran");
    let c = card(&t, &id);
    assert_eq!(c.open_asks, 1, "the question stays open");
    assert_eq!(c.settled_override, None);

    // The engine's own open question refuses the settle (owner parity decision 2026-11-29, v1
    // ThreadSettlementAdmission.ts): it stays open and the engine keeps running.
    let id = idle_asking("engine-asks", true).await;
    let refused = t
        .host
        .organize(
            &id,
            OrganizeOp::Settle {
                settled_at: None,
                expected_latest_run_id: None,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(
        refused.message,
        format!("Thread {id} is waiting on an approval or question. Answer it before settling.")
    );
    let c = card(&t, &id);
    assert_eq!(c.open_asks, 1);
    assert_eq!(c.settled_override, None);
    assert!(!shut_down(&t, &id));

    // Without a race: the agent's question is withdrawn and the thread settled in one commit.
    let id = idle_asking("withdraw-and-settle", false).await;
    let before = t.host.store().last_seq(&id).unwrap();
    let settled = t
        .host
        .organize(
            &id,
            OrganizeOp::Settle {
                settled_at: None,
                expected_latest_run_id: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(settled.settled_override, Some(SettledOverride::Settled));
    assert_eq!(settled.open_asks, 0);
    let lines = t.host.store().read_after(&id, before).unwrap();
    let tags: Vec<&str> = lines.iter().map(|l| l.event.type_tag()).collect();
    assert_eq!(tags, vec!["request.resolved", "thread.changed"]);
    // Both in one append through the store seam, not two that happened to be consecutive.
    let last = t
        .batches
        .lock()
        .unwrap()
        .iter()
        .rev()
        .find(|(thread, _)| thread == &id)
        .map(|(_, tags)| tags.clone())
        .unwrap();
    assert_eq!(
        last,
        vec!["request.resolved", "thread.changed"],
        "one append"
    );
}

#[tokio::test]
async fn an_approval_landing_before_a_snooze_commits_refuses_the_snooze() {
    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    let id = start_thread(&t, "approval-race", Some("go")).await;
    eventually("running", || running(&t, &id)).await;
    // An agent's request (written outside the actor) opens just before the snooze's locked read.
    *t.before_append_if.lock().unwrap() = Some(Box::new(|inner: &LaneAStore, id: &ThreadId| {
        inner
            .append(
                id,
                vec![LogEvent::RequestOpened(goat2_contracts::RequestOpened {
                    response_mode: None,
                    restart_questions: None,
                    resumed_after_restart: None,
                    computer_use_app: None,
                    opened_at: None,
                    request_id: "agent-approval".into(),
                    run_id: None,
                    item_id: None,
                    kind: RequestKind::Approval,
                    summary: "May I?".into(),
                    context: None,
                    options: None,
                    recommended: None,
                    item: None,
                    origin: None,
                    expires_at: None,
                    secret: None,
                    handoff: None,
                    code_cell_approval: None,
                })],
            )
            .unwrap();
    }));
    let refused = t
        .host
        .organize(
            &id,
            OrganizeOp::Snooze {
                snoozed_until: format_ms(now_ms() + 3_600_000),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(
        refused.message,
        format!("Thread {id} has a pending approval and cannot be snoozed.")
    );
    assert_eq!(card(&t, &id).snoozed_until, None);
}
fn frame(kind: &str, key: &str, id: &ThreadId, extra: serde_json::Value) -> ClientFrame {
    let mut v =
        serde_json::json!({"type": kind, "reqId": "r", "clientRequestId": key, "threadId": id});
    if let (Some(map), Some(more)) = (v.as_object_mut(), extra.as_object()) {
        for (k, val) in more {
            map.insert(k.clone(), val.clone());
        }
    }
    serde_json::from_value(v).unwrap()
}

#[tokio::test]
async fn the_sidebar_frames_run_the_thread_actions() {
    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    let id = start_thread(&t, "frames", Some("go")).await;
    eventually("running", || running(&t, &id)).await;
    t.fake.finish_turn(&id, "done");
    eventually("idle", || card(&t, &id).status == ThreadStatus::Idle).await;
    let run_id = t
        .host
        .store()
        .read_after(&id, 0)
        .unwrap()
        .into_iter()
        .rev()
        .find_map(|l| match l.event {
            LogEvent::RunStarted(r) => Some(r.run_id),
            _ => None,
        })
        .unwrap();
    // A stale expectedLatestRunId is refused with stale_run (v1 Orchestrator.ts:2801-2806).
    let stale = t
        .host
        .command(frame(
            "settle_thread",
            "f-settle-stale",
            &id,
            serde_json::json!({"expectedLatestRunId": "run_other"}),
        ))
        .await
        .unwrap_err();
    assert_eq!(stale.reason, "stale_run");
    assert_eq!(card(&t, &id).settled_override, None);
    t.host
        .command(frame(
            "settle_thread",
            "f-settle",
            &id,
            serde_json::json!({"expectedLatestRunId": run_id}),
        ))
        .await
        .unwrap();
    assert_eq!(
        card(&t, &id).settled_override,
        Some(SettledOverride::Settled)
    );
    t.host
        .command(frame(
            "unsettle_thread",
            "f-unsettle",
            &id,
            serde_json::json!({}),
        ))
        .await
        .unwrap();
    assert_eq!(
        card(&t, &id).settled_override,
        Some(SettledOverride::Active)
    );
    let until = format_ms(now_ms() + 3_600_000);
    t.host
        .command(frame(
            "snooze_thread",
            "f-snooze",
            &id,
            serde_json::json!({"snoozedUntil": until}),
        ))
        .await
        .unwrap();
    assert_eq!(card(&t, &id).snoozed_until, Some(until));
    t.host
        .command(frame(
            "unsnooze_thread",
            "f-unsnooze",
            &id,
            serde_json::json!({}),
        ))
        .await
        .unwrap();
    let woke = card(&t, &id);
    assert_eq!(woke.snoozed_until, None);
    assert!(woke.last_snooze_wake_at.is_some());
    t.host
        .command(frame(
            "set_auto_settle",
            "f-auto-off",
            &id,
            serde_json::json!({"enabled": false}),
        ))
        .await
        .unwrap();
    assert!(card(&t, &id).auto_settle_disabled_at.is_some());
    // Refusals keep v1's wording and reach the client as not_allowed.
    let past = t
        .host
        .command(frame(
            "snooze_thread",
            "f-snooze-past",
            &id,
            serde_json::json!({"snoozedUntil": format_ms(now_ms() - 60_000)}),
        ))
        .await
        .unwrap_err();
    assert_eq!(past.reason, "not_allowed");
    assert!(
        past.message.ends_with("is not in the future."),
        "{}",
        past.message
    );
    let missing = t
        .host
        .command(frame(
            "unsettle_thread",
            "f-missing",
            &ThreadId::from("nope"),
            serde_json::json!({}),
        ))
        .await
        .unwrap_err();
    assert_eq!(missing.reason, "thread_not_found");
}

fn shut_down(t: &T, id: &ThreadId) -> bool {
    t.fake.calls().iter().any(
        |c| matches!(c, goat2_host::engine::fake::FakeCall::Shutdown { thread_id } if thread_id == id),
    )
}

#[tokio::test]
async fn a_settle_and_an_automatic_settle_stop_the_idle_engine_session() {
    // Owner parity decision 2026-11-29 / v1 Orchestrator.ts:2884-2888: settle detaches the
    // engine session at once (not at the idle timeout).
    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    let manual = start_thread(&t, "manual", Some("go")).await;
    let swept = start_thread(&t, "swept", Some("go")).await;
    for id in [&manual, &swept] {
        eventually("running", || running(&t, id)).await;
        t.fake.finish_turn(id, "done");
        eventually("idle", || card(&t, id).status == ThreadStatus::Idle).await;
    }
    assert!(!shut_down(&t, &manual) && !shut_down(&t, &swept));
    t.host
        .organize(
            &manual,
            OrganizeOp::Settle {
                settled_at: None,
                expected_latest_run_id: None,
            },
        )
        .await
        .unwrap();
    // The reply comes after the session stopped.
    assert!(shut_down(&t, &manual));
    assert!(!shut_down(&t, &swept));
    tokio::time::sleep(Duration::from_millis(5)).await;
    assert_eq!(t.host.sweep_auto_settle_after(Duration::ZERO).await, 1);
    assert_eq!(
        card(&t, &swept).settled_override,
        Some(SettledOverride::Settled)
    );
    eventually("the swept thread's engine stops", || shut_down(&t, &swept)).await;
}

#[test]
fn a_settle_finds_its_run_past_a_page_of_unknown_lines_and_a_failed_read_is_not_stale() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let (id, run_id, head) = generation(
        &path,
        1,
        None,
        Box::new(|t: T| {
            Box::pin(async move {
                let id = start_thread(&t, "paged", Some("go")).await;
                eventually("running", || running(&t, &id)).await;
                t.fake.finish_turn(&id, "done");
                eventually("idle", || card(&t, &id).status == ThreadStatus::Idle).await;
                let run_id = t
                    .host
                    .store()
                    .read_after(&id, 0)
                    .unwrap()
                    .into_iter()
                    .rev()
                    .find_map(|l| match l.event {
                        LogEvent::RunStarted(r) => Some(r.run_id),
                        _ => None,
                    })
                    .unwrap();
                let head = t.host.store().last_seq(&id).unwrap();
                (id, run_id, head)
            })
        }),
    );
    // A newer build's event types after the run, more than one 512-line page of them: this
    // build skips them, so the newest page decodes to no lines at all.
    let mut raw = String::new();
    for seq in head + 1..=head + 600 {
        raw.push_str(&format!(
            "{{\"v\":1,\"seq\":{seq},\"at\":\"2026-11-28T10:00:00Z\",\"type\":\"future.event\"}}\n"
        ));
    }
    {
        use std::io::Write;
        std::fs::OpenOptions::new()
            .append(true)
            .open(path.join("threads").join(id.to_string()).join("goat.jsonl"))
            .unwrap()
            .write_all(raw.as_bytes())
            .unwrap();
    }
    let (stale, failed, settled) = generation(
        &path,
        2,
        None,
        Box::new(move |t: T| {
            Box::pin(async move {
                assert_eq!(t.host.store().last_seq(&id), Some(head + 600));
                let stale = t
                    .host
                    .command(frame(
                        "settle_thread",
                        "p-stale",
                        &id,
                        serde_json::json!({"expectedLatestRunId": "run_other"}),
                    ))
                    .await
                    .unwrap_err();
                t.fail_run_lookup
                    .store(true, std::sync::atomic::Ordering::SeqCst);
                let failed = t
                    .host
                    .command(frame(
                        "settle_thread",
                        "p-failed",
                        &id,
                        serde_json::json!({"expectedLatestRunId": run_id}),
                    ))
                    .await
                    .unwrap_err();
                assert_eq!(card(&t, &id).settled_override, None);
                t.fail_run_lookup
                    .store(false, std::sync::atomic::Ordering::SeqCst);
                t.host
                    .command(frame(
                        "settle_thread",
                        "p-settle",
                        &id,
                        serde_json::json!({"expectedLatestRunId": run_id}),
                    ))
                    .await
                    .unwrap();
                (stale.reason, failed.reason, card(&t, &id).settled_override)
            })
        }),
    );
    assert_eq!(stale, "stale_run");
    // A read that failed proves nothing about the run: internal, never stale_run.
    assert_eq!(failed, "internal");
    assert_eq!(settled, Some(SettledOverride::Settled));
}

fn active_run(t: &T, id: &ThreadId) -> goat2_contracts::RunId {
    t.host
        .store()
        .read_after(id, 0)
        .unwrap()
        .into_iter()
        .rev()
        .find_map(|l| match l.event {
            LogEvent::RunStarted(r) => Some(r.run_id),
            _ => None,
        })
        .unwrap()
}

fn caller(t: &T, id: &ThreadId) -> goat2_host::api::Caller {
    goat2_host::api::Caller {
        process_generation: 1,
        thread_id: id.clone(),
        run_id: active_run(t, id),
        kind: ThreadKind::User,
    }
}

fn organize_input(v: serde_json::Value) -> goat2_contracts::ThreadOrganizeInput {
    serde_json::from_value(v).unwrap()
}

async fn mcp_organize(
    t: &T,
    who: &goat2_host::api::Caller,
    v: serde_json::Value,
) -> serde_json::Value {
    use goat2_host::api::McpHost;
    serde_json::to_value(t.host.thread_organize(who, organize_input(v)).await).unwrap()
}

#[tokio::test]
async fn an_agent_settling_its_own_thread_mid_turn_settles_when_the_turn_completes() {
    // v1 ThreadManagementService.ts:1661-1673 and ThreadSettlementAfterRun.ts.
    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    let id = start_thread(&t, "self-settle", Some("go")).await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id);
    let out = mcp_organize(&t, &me, serde_json::json!({"action": "settle"})).await;
    assert_eq!(out["value"]["settlesWhenTurnEnds"], true, "{out}");
    // Armed twice (the agent asks again): it still settles that run once.
    let again = mcp_organize(&t, &me, serde_json::json!({"action": "settle"})).await;
    assert_eq!(again["value"]["settlesWhenTurnEnds"], true, "{again}");
    assert_eq!(
        card(&t, &id).settled_override,
        None,
        "not before the turn ends"
    );
    t.fake.finish_turn(&id, "done");
    eventually("settled after the turn", || {
        card(&t, &id).settled_override == Some(SettledOverride::Settled)
    })
    .await;
    // As a settle does, the engine session stops.
    eventually("engine stopped", || shut_down(&t, &id)).await;
    let settles = changes(&t, &id)
        .iter()
        .filter(|c| c.settled_override.is_some())
        .count();
    assert_eq!(settles, 1, "one settle");
}

#[tokio::test]
async fn an_end_of_turn_settle_leaves_the_thread_active_after_a_failure_or_a_steer() {
    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    // A failed turn: no settle (v1 settles only a completed run).
    let failed = start_thread(&t, "fails", Some("go")).await;
    eventually("running", || running(&t, &failed)).await;
    let me = caller(&t, &failed);
    let out = mcp_organize(&t, &me, serde_json::json!({"action": "settle"})).await;
    assert_eq!(out["value"]["settlesWhenTurnEnds"], true, "{out}");
    assert!(t.fake.crash(&failed, "boom"));
    eventually("failed run ended", || !running(&t, &failed)).await;
    eventually("idle", || card(&t, &failed).status != ThreadStatus::Running).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(card(&t, &failed).settled_override, None);
    // A person's message steered into the turn after the request, a steer sent before it that
    // the engine reads after it (v1 :124-133 judges by when the engine completed the steer), or a
    // message queued as the next turn (v1 :49-56): no settle in any case. The engine reports
    // each steer read, as Claude, Pi and OpenCode do (engine-api SteerUpdated).
    for (key, mode, steer_first) in [
        ("steered", goat2_contracts::InputMode::Steer, false),
        ("steered-earlier", goat2_contracts::InputMode::Steer, true),
        ("queued", goat2_contracts::InputMode::Followup, false),
    ] {
        let id = start_thread(&t, key, Some("go")).await;
        eventually("running", || running(&t, &id)).await;
        let me = caller(&t, &id);
        let send = || {
            t.host.command(ClientFrame::SendInput {
                machine: None,
                context_records: None,
                req_id: format!("r-{key}-more"),
                client_request_id: format!("{key}-more"),
                thread_id: id.clone(),
                text: "more".into(),
                mode: mode.clone(),
                attachments: None,
                workspace_strategy: None,
            })
        };
        let steer_call = |from: usize| {
            t.fake.calls()[from..].iter().find_map(|c| match c {
                goat2_host::engine::fake::FakeCall::Steer {
                    thread_id,
                    turn_id,
                    input_ids,
                    ..
                } if *thread_id == id => Some((turn_id.clone(), input_ids.clone())),
                _ => None,
            })
        };
        let before = t.fake.calls().len();
        if steer_first {
            send().await.unwrap();
            eventually("steered", || steer_call(before).is_some()).await;
        }
        let out = mcp_organize(&t, &me, serde_json::json!({"action": "settle"})).await;
        assert_eq!(out["value"]["settlesWhenTurnEnds"], true, "{out}");
        if !steer_first {
            send().await.unwrap();
        }
        if mode == goat2_contracts::InputMode::Steer {
            eventually("steered", || steer_call(before).is_some()).await;
            let (turn_id, input_ids) = steer_call(before).unwrap();
            t.fake.emit(
                &id,
                EngineEvent::SteerUpdated {
                    turn_id,
                    input_ids: input_ids.into_iter().map(Into::into).collect(),
                    status: goat2_host::engine::SteerStatus::Completed,
                },
            );
        }
        let deadline = Instant::now() + Duration::from_secs(30);
        while card(&t, &id).status != ThreadStatus::Idle || running(&t, &id) {
            assert!(Instant::now() < deadline, "{key}: turns did not finish");
            if running(&t, &id) {
                t.fake.finish_turn(&id, "done");
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(card(&t, &id).settled_override, None, "{key}");
    }
}

#[tokio::test]
async fn an_end_of_turn_settle_waits_for_an_engine_continuation_and_not_after_it_fails() {
    // v1 ThreadSettlementAfterRun.ts:57-73: automatic follow-ups run first; one that does not
    // complete leaves the thread active.
    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    for (key, completes) in [("cont-ok", true), ("cont-fails", false)] {
        let id = start_thread(&t, key, Some("go")).await;
        eventually("running", || running(&t, &id)).await;
        let me = caller(&t, &id);
        let out = mcp_organize(&t, &me, serde_json::json!({"action": "settle"})).await;
        assert_eq!(out["value"]["settlesWhenTurnEnds"], true, "{out}");
        t.fake.emit(
            &id,
            EngineEvent::ContinuationRequested {
                key: format!("{key}-c"),
                text: "background work finished".into(),
            },
        );
        eventually("continuation queued", || {
            t.host
                .store()
                .fold(&id)
                .unwrap()
                .queued_inputs
                .iter()
                .any(|q| q.text == "background work finished")
        })
        .await;
        let first = active_run(&t, &id);
        assert!(t.fake.finish_turn(&id, "done"));
        eventually("continuation running", || {
            running(&t, &id) && active_run(&t, &id) != first
        })
        .await;
        assert_eq!(
            card(&t, &id).settled_override,
            None,
            "{key}: waits for the follow-up"
        );
        if completes {
            assert!(t.fake.finish_turn(&id, "done"));
            eventually("settled after the follow-up", || {
                card(&t, &id).settled_override == Some(SettledOverride::Settled)
            })
            .await;
        } else {
            assert!(t.fake.crash(&id, "boom"));
            eventually("follow-up ended", || !running(&t, &id)).await;
            tokio::time::sleep(Duration::from_millis(100)).await;
            assert_eq!(card(&t, &id).settled_override, None, "{key}");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_s_own_organize_racing_its_run_end_never_hangs() {
    // Review finding: the call held the caller's fence while asking the caller's own actor,
    // which takes that fence to end the run. The turn ends just before each call here.
    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    for i in 0..20 {
        let action = if i % 2 == 0 { "settle" } else { "unsnooze" };
        let id = start_thread(&t, &format!("race-{i}"), Some("go")).await;
        eventually("running", || running(&t, &id)).await;
        let me = caller(&t, &id);
        assert!(t.fake.finish_turn(&id, "done"));
        // Let the turn's end reach the actor while the call takes the fence (0-3 ms).
        tokio::time::sleep(Duration::from_micros((i % 4) * 1_000)).await;
        let out = tokio::time::timeout(
            Duration::from_secs(3),
            mcp_organize(&t, &me, serde_json::json!({"action": action})),
        )
        .await
        .unwrap_or_else(|_| panic!("{action} {i} hung"));
        // Either an answer, or the fence's refusal when the run had already ended: never a hang.
        if out.get("value").is_none() {
            assert_eq!(
                out["error"]["reason"], "no_active_run",
                "{action} {i}: {out}"
            );
            continue;
        }
        if action == "settle" {
            // Asked as the run ended: it still applies to that completed run.
            assert_eq!(out["value"]["settlesWhenTurnEnds"], true, "{out}");
            eventually("settled", || {
                card(&t, &id).settled_override == Some(SettledOverride::Settled)
            })
            .await;
        }
    }
}

#[tokio::test]
async fn thread_organize_pins_its_own_thread_and_refuses_others() {
    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    let id = start_thread(&t, "organizer", Some("go")).await;
    let other = start_thread(&t, "other", None).await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id);
    let out = mcp_organize(&t, &me, serde_json::json!({"action": "pin"})).await;
    let pinned = card(&t, &id);
    assert!(pinned.pinned_at.is_some(), "{out}");
    assert_eq!(out["value"]["sequence"], pinned.applied_seq);
    let out = mcp_organize(
        &t,
        &me,
        serde_json::json!({"action": "snooze", "snoozedUntil": format_ms(now_ms() + 3_600_000)}),
    )
    .await;
    assert!(out["value"]["sequence"].is_u64(), "{out}");
    assert!(card(&t, &id).snoozed_until.is_some());
    let out = mcp_organize(
        &t,
        &me,
        serde_json::json!({"action": "archive", "threadId": other}),
    )
    .await;
    assert_eq!(out["error"]["reason"], "not_your_child", "{out}");
    assert!(card(&t, &other).archived_at.is_none());
    let out = mcp_organize(&t, &me, serde_json::json!({"action": "mark_unread"})).await;
    assert_eq!(out["error"]["reason"], "not_available", "{out}");
}

fn wake_writes(t: &T, id: &ThreadId, until: &str) -> usize {
    changes(t, id)
        .iter()
        .filter(|c| c.last_snooze_wake_at == Some(Some(until.to_owned())))
        .count()
}

async fn snooze_for(t: &T, id: &ThreadId, ms: i64) -> String {
    let until = format_ms(now_ms() + ms);
    t.host
        .organize(
            id,
            OrganizeOp::Snooze {
                snoozed_until: until.clone(),
            },
        )
        .await
        .unwrap();
    until
}

#[tokio::test]
async fn an_expired_snooze_wakes_on_the_host_timer_and_reaches_card_subscribers() {
    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    let id = start_thread(&t, "wake", None).await;
    let mut rx = t.host.watch_cards();
    let until = snooze_for(&t, &id, 300).await;
    // A live card subscriber gets the wake: snoozedUntil cleared, lastSnoozeWakeAt = the expired
    // snoozedUntil (v1 mark-unread retirement, Orchestrator.ts:3166-3180).
    let woke = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            if let Ok(goat2_host::api::CardUpdate::Changed(card)) = rx.recv().await
                && card.id == id
                && card.snoozed_until.is_none()
                && card.last_snooze_wake_at.is_some()
            {
                return card;
            }
        }
    })
    .await
    .expect("wake reached the card subscriber");
    assert_eq!(woke.last_snooze_wake_at.as_deref(), Some(until.as_str()));
    assert_eq!(woke.snoozed_at, None);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(wake_writes(&t, &id, &until), 1, "one wake write");
}

#[tokio::test]
async fn an_unsnooze_before_the_deadline_leaves_the_timer_nothing_to_do() {
    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    let id = start_thread(&t, "unsnoozed", None).await;
    let until = snooze_for(&t, &id, 300).await;
    t.host.organize(&id, OrganizeOp::Unsnooze).await.unwrap();
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(wake_writes(&t, &id, &until), 0);
    let c = card(&t, &id);
    assert_eq!(c.snoozed_until, None);
    assert_ne!(c.last_snooze_wake_at.as_deref(), Some(until.as_str()));
}

#[tokio::test]
async fn a_write_landing_before_the_wake_commits_wins() {
    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    let id = start_thread(&t, "raced", None).await;
    // Armed after the snooze commits (that write goes through the same seam): just before the
    // timer's conditional write, the snooze is replaced by a later one.
    let until = snooze_for(&t, &id, 300).await;
    let later = format_ms(now_ms() + 3_600_000);
    let replacement = later.clone();
    *t.before_append_if.lock().unwrap() =
        Some(Box::new(move |inner: &LaneAStore, id: &ThreadId| {
            inner
                .append(
                    id,
                    vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                        snoozed_until: Some(Some(replacement)),
                        ..ThreadChanged::default()
                    }))],
                )
                .unwrap();
        }));
    eventually("the hook ran", || {
        t.before_append_if.lock().unwrap().is_none()
    })
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        wake_writes(&t, &id, &until),
        0,
        "the stale wake was not written"
    );
    assert_eq!(card(&t, &id).snoozed_until.as_deref(), Some(later.as_str()));
}

#[test]
fn a_snooze_that_runs_out_while_the_host_is_down_wakes_at_the_next_start() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let (id, until) = generation(
        &path,
        1,
        None,
        Box::new(|t: T| {
            Box::pin(async move {
                let id = start_thread(&t, "restart-wake", None).await;
                let until = snooze_for(&t, &id, 400).await;
                (id, until)
            })
        }),
    );
    std::thread::sleep(Duration::from_millis(500));
    let woke = generation(
        &path,
        2,
        None,
        Box::new(move |t: T| {
            Box::pin(async move {
                eventually("woken after the restart", || {
                    card(&t, &id).snoozed_until.is_none()
                })
                .await;
                card(&t, &id)
            })
        }),
    );
    assert_eq!(woke.last_snooze_wake_at.as_deref(), Some(until.as_str()));
}

#[tokio::test]
async fn a_wake_that_lost_a_race_is_decided_again_on_the_newer_card() {
    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    let id = start_thread(&t, "redecide", None).await;
    let until = snooze_for(&t, &id, 300).await;
    // Just before the timer's write, the snooze is replaced by a slightly later one, written
    // under the store seam (no broadcast): the stale wake loses and the timer decides again on
    // the store's card.
    let replacement = format_ms(now_ms() + 900);
    let later = replacement.clone();
    *t.before_append_if.lock().unwrap() =
        Some(Box::new(move |inner: &LaneAStore, id: &ThreadId| {
            inner
                .append(
                    id,
                    vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                        snoozed_until: Some(Some(later)),
                        ..ThreadChanged::default()
                    }))],
                )
                .unwrap();
        }));
    eventually("the hook ran", || {
        t.before_append_if.lock().unwrap().is_none()
    })
    .await;
    // A later broadcast of the thread (any write) changes nothing: it wakes at its own time.
    t.host
        .command(ClientFrame::RenameThread {
            req_id: "r-rename".into(),
            client_request_id: "rename-redecide".into(),
            thread_id: id.clone(),
            title: "renamed".into(),
        })
        .await
        .unwrap();
    eventually("woken at the replacement time", || {
        card(&t, &id).last_snooze_wake_at.as_deref() == Some(replacement.as_str())
    })
    .await;
    assert_eq!(wake_writes(&t, &id, &until), 0);
    assert_eq!(wake_writes(&t, &id, &replacement), 1);
    assert_eq!(card(&t, &id).snoozed_until, None);
}

/// The write that beats the timer's wake changes no card field: only `appliedSeq` moves, and the
/// store announces no card for it (so no live card reaches the timer). The stale wake loses, the
/// timer decides again on the store's card, and the snooze still wakes at its time, with no other
/// write of the thread.
#[tokio::test]
async fn a_wake_beaten_by_a_write_that_changed_no_card_field_still_wakes() {
    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    let id = start_thread(&t, "unbroadcast", None).await;
    let until = snooze_for(&t, &id, 300).await;
    let before = card(&t, &id);
    *t.before_append_if.lock().unwrap() =
        Some(Box::new(move |inner: &LaneAStore, id: &ThreadId| {
            inner
                .append(id, vec![LogEvent::ThreadChanged(Box::default())])
                .unwrap();
        }));
    eventually("the hook ran", || {
        t.before_append_if.lock().unwrap().is_none()
    })
    .await;
    eventually("woken after the lost race", || {
        card(&t, &id).last_snooze_wake_at.as_deref() == Some(until.as_str())
    })
    .await;
    assert_eq!(wake_writes(&t, &id, &until), 1);
    let woke = card(&t, &id);
    assert_eq!(woke.snoozed_until, None);
    // The write that came first moved appliedSeq only (the store announced no card for it).
    assert!(woke.applied_seq > before.applied_seq + 1);
}

#[tokio::test]
async fn a_wake_whose_write_fails_is_tried_again() {
    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    let id = start_thread(&t, "retry", None).await;
    let until = snooze_for(&t, &id, 200).await;
    // Armed after the snooze committed (that write uses the same seam): the timer's first write
    // fails with a store error; it tries again a second later.
    t.fail_append_if
        .store(1, std::sync::atomic::Ordering::SeqCst);
    eventually("woken after the retry", || {
        card(&t, &id).snoozed_until.is_none()
    })
    .await;
    assert_eq!(
        t.fail_append_if.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "the first write failed"
    );
    assert_eq!(
        card(&t, &id).last_snooze_wake_at.as_deref(),
        Some(until.as_str())
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(wake_writes(&t, &id, &until), 1);
}

#[tokio::test]
async fn deleting_a_running_thread_stops_it_and_removes_its_card_everywhere() {
    // v1 thread.delete (ThreadDeletion.ts:57-88): a person's delete is not refused for running
    // work; the run ends, the engine stops, the thread and its card go.
    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    let id = start_thread(&t, "doomed", Some("go")).await;
    let keep = start_thread(&t, "kept", None).await;
    eventually("running", || running(&t, &id)).await;
    let mut rx = t.host.watch_cards();
    t.host.delete_thread(&id).await.unwrap();
    let removed = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            if let Ok(goat2_host::api::CardUpdate::Removed {
                thread_id,
                card_seq,
            }) = rx.recv().await
                && thread_id == id
            {
                return card_seq;
            }
        }
    })
    .await
    .expect("the removal reached the card subscriber");
    assert!(removed > card(&t, &keep).card_seq, "a fresh cardSeq");
    assert!(t.host.store().card(&id).is_none());
    assert!(!dir.path().join("threads").join(id.to_string()).exists());
    assert!(shut_down(&t, &id), "the engine stopped");
    // Nothing reaches a deleted thread any more.
    let refused = t
        .host
        .command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "r-after".into(),
            client_request_id: "after-delete".into(),
            thread_id: id.clone(),
            text: "hello?".into(),
            mode: goat2_contracts::InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
        })
        .await
        .unwrap_err();
    assert_eq!(refused.reason, "thread_not_found");
    let again = t.host.delete_thread(&id).await.unwrap_err();
    assert_eq!(again.code.as_str(), "thread_not_found");
    // The other thread is untouched.
    assert_eq!(card(&t, &keep).title, "kept");
}

#[tokio::test]
async fn deleting_a_thread_whose_engine_is_still_starting_stops_that_start() {
    // P5-T review: a delete during the engine start left the start open (no engine shutdown,
    // the host's start record kept, host shutdown waited its full budget).
    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    t.fake.set_script(FakeScript {
        auto_finish: false,
        start_ms: 400,
        ..FakeScript::default()
    });
    let id = start_thread(&t, "starting", Some("go")).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!running(&t, &id), "still starting");
    t.host.delete_thread(&id).await.unwrap();
    assert!(t.host.store().card(&id).is_none());
    // The start answers after the delete: its engine is shut down, never left running.
    eventually("the late start was shut down", || shut_down(&t, &id)).await;
    let started = Instant::now();
    t.host.shutdown().await;
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "no start left open: host shutdown took {:?}",
        started.elapsed()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_command_racing_a_delete_is_refused_and_starts_nothing() {
    // P5-T review: the deleted actor ended before the store delete, so a command in between found
    // a closed mailbox and a card that still existed and spawned a replacement actor.
    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    let id = start_thread(&t, "racing", None).await;
    let outcome: Arc<std::sync::Mutex<Option<String>>> = Arc::default();
    let (host, target, seen) = (t.host.clone(), id.clone(), outcome.clone());
    *t.before_delete.lock().unwrap() =
        Some(Box::new(move |_inner: &LaneAStore, _id: &ThreadId| {
            // A person's message arrives while the store delete is in progress. Waited on for
            // at most 3 s, so a regression fails the test instead of hanging it.
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap();
                let result = rt.block_on(host.command(ClientFrame::SendInput {
                    machine: None,
                    context_records: None,
                    req_id: "r-race".into(),
                    client_request_id: "race-input".into(),
                    thread_id: target,
                    text: "hello".into(),
                    mode: goat2_contracts::InputMode::Followup,
                    attachments: None,
                    workspace_strategy: None,
                }));
                let _ = tx.send(result);
            });
            let result = rx.recv_timeout(Duration::from_secs(3));
            *seen.lock().unwrap() = Some(match result {
                Err(_) => "hung".into(),
                Ok(Ok(_)) => "accepted".into(),
                Ok(Err(e)) => e.reason,
            });
        }));
    t.host.delete_thread(&id).await.unwrap();
    assert!(t.before_delete.lock().unwrap().is_none(), "the hook ran");
    assert_eq!(outcome.lock().unwrap().as_deref(), Some("thread_not_found"));
    assert!(t.host.store().card(&id).is_none());
    assert!(
        !t.fake.calls().iter().any(|c| matches!(
            c,
            goat2_host::engine::fake::FakeCall::Start { thread_id, .. } if *thread_id == id
        )),
        "no engine started for the deleted thread"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_delete_hands_the_thread_to_a_fresh_actor() {
    // P5-T delete review r3 (P1): after a store delete that changed nothing, the deleted actor
    // ended while its map entry still named it, so a racing command spawned a replacement that
    // the host's cleanup then dropped from the map (and forgot the thread's other state). Now the
    // entry goes and the actor ends in one step, and a still-existing thread keeps its state.
    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    let id = start_thread(&t, "failing-delete", None).await;
    t.fail_delete
        .store(true, std::sync::atomic::Ordering::SeqCst);
    // Commands keep arriving while the delete runs and right after it.
    let racer = {
        let (host, target) = (t.host.clone(), id.clone());
        tokio::spawn(async move {
            let mut accepted = 0;
            for i in 0..40 {
                let result = host
                    .command(ClientFrame::SendInput {
                        machine: None,
                        context_records: None,
                        req_id: format!("r-race-{i}"),
                        client_request_id: format!("race-{i}"),
                        thread_id: target.clone(),
                        text: "hello".into(),
                        mode: goat2_contracts::InputMode::Collect,
                        attachments: None,
                        workspace_strategy: None,
                    })
                    .await;
                match result {
                    Ok(_) => accepted += 1,
                    Err(e) => assert_eq!(
                        e.reason, "thread_not_found",
                        "only the deleted actor refuses"
                    ),
                }
                tokio::task::yield_now().await;
            }
            accepted
        })
    };
    let failed = t.host.delete_thread(&id).await.unwrap_err();
    assert_eq!(failed.code.as_str(), "internal");
    assert!(
        failed.message.contains("could not be deleted"),
        "{}",
        failed.message
    );
    racer.await.unwrap();
    assert!(
        t.host.store().card(&id).is_some(),
        "the thread is still there"
    );
    // The thread works through one fresh actor: a message is taken and its run starts.
    t.host
        .command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "r-after".into(),
            client_request_id: "after-failed-delete".into(),
            thread_id: id.clone(),
            text: "still here?".into(),
            mode: goat2_contracts::InputMode::Collect,
            attachments: None,
            workspace_strategy: None,
        })
        .await
        .unwrap();
    // A later delete reaches that actor and succeeds.
    t.fail_delete
        .store(false, std::sync::atomic::Ordering::SeqCst);
    t.host.delete_thread(&id).await.unwrap();
    assert!(t.host.store().card(&id).is_none());
}

#[tokio::test]
async fn the_delete_thread_frame_deletes_the_thread() {
    // Lane C C5-4 delete_thread, answered by command_result.
    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    let id = start_thread(&t, "framed", None).await;
    t.host
        .command(frame("delete_thread", "del-1", &id, serde_json::json!({})))
        .await
        .unwrap();
    assert!(t.host.store().card(&id).is_none());
    let again = t
        .host
        .command(frame("delete_thread", "del-2", &id, serde_json::json!({})))
        .await
        .unwrap_err();
    assert_eq!(again.reason, "thread_not_found");
}

#[cfg(unix)]
#[tokio::test]
async fn deleting_a_thread_never_spawns_hc_when_no_core_is_running() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("hc-spawned");
    let sentinel = dir.path().join("sentinel-hc");
    test_script::write_script(
        &sentinel,
        format!("#!/bin/sh\ntouch '{}'\nexit 1\n", marker.display()),
    )
    .unwrap();
    let mut perms = std::fs::metadata(&sentinel).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&sentinel, perms).unwrap();

    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let mut host_opts = opts(dir.path(), 1, None);
    host_opts.terminal_config = Some(goat2_host::terminal::TerminalConfig {
        data_dir: dir.path().to_path_buf(),
        socket: dir.path().join("no-core.sock"),
        hc_program: Some(sentinel),
        history_lines: 100,
        history_bytes: 1024,
    });
    let host = Host::open(
        host_opts,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();

    let id = host
        .command(ClientFrame::StartThread {
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "r-del".into(),
            client_request_id: "del-no-hc".into(),
            kind: ThreadKind::User,
            title: Some("no-hc".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "test-model".into(),
                options: None,
            }),
            runtime_mode: None,
            cwd: Some("/tmp".into()),
            text: None,
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();

    host.delete_thread(&id).await.unwrap();
    assert!(host.store().card(&id).is_none());
    assert!(
        !marker.exists(),
        "delete_thread must never spawn hc server start when no terminal core is running"
    );
    host.shutdown().await;
}
