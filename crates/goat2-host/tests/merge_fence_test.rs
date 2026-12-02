//! Integration proof for `MB-FENCE` (`T9`): cross-thread `thread.merge_back` holds the caller's
//! fence across `handle_merge_back_for` until the target commits, while same-thread merge-back
//! drops the fence and relies on `ActorPhase::accepting_run()` + `pgen` without deadlocking.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use goat2_contracts::{
    BlobRef, CardCursor, EngineDriver, EngineRef, EngineTurnRef, Epoch, Fold, FollowUpMode,
    ForkedFrom, InputKind, LogEvent, LogLine, ParentRef, RunAccepted, RunFinished, RunId,
    RunOutcome, RunStarted, ThreadCard, ThreadCreated, ThreadCursor, ThreadId, ThreadKind,
};
use goat2_host::api::{
    Caller, McpHost, MergeBackSourcePoint, SurfaceResult, ThreadMergeBackArgs, WsHost,
};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::{
    Appended, CardsAfter, LaneAStore, StoreCardUpdate, StoreResult, ThreadStore,
};

/// Wraps `LaneAStore` and pauses `append_recovery_decided` on a watched target thread right AFTER
/// the actor's `decide` closure returns non-empty events (so `caller_live` has already passed and
/// the target is poised right before committing to disk).
struct BlockingMergeTargetStore {
    inner: LaneAStore,
    target: ThreadId,
    entered: Arc<AtomicBool>,
    entered_notify: Arc<tokio::sync::Notify>,
    release: Arc<(Mutex<bool>, Condvar)>,
}

impl ThreadStore for BlockingMergeTargetStore {
    fn recovery_boundary(&self, id: &ThreadId) -> StoreResult<ThreadCursor> {
        self.inner.recovery_boundary(id)
    }
    fn recovery_scan(
        &self,
        id: &ThreadId,
        lower: &ThreadCursor,
    ) -> StoreResult<(ThreadCursor, Vec<Vec<u8>>)> {
        self.inner.recovery_scan(id, lower)
    }
    fn append_recovery_checked(
        &self,
        id: &ThreadId,
        boundary: &ThreadCursor,
        events: Vec<LogEvent>,
    ) -> StoreResult<Appended> {
        self.inner.append_recovery_checked(id, boundary, events)
    }
    fn append_recovery_decided(
        &self,
        id: &ThreadId,
        boundary: &ThreadCursor,
        build: &mut dyn FnMut(&ThreadCard) -> Vec<LogEvent>,
    ) -> StoreResult<Option<Appended>> {
        if id != &self.target {
            return self.inner.append_recovery_decided(id, boundary, build);
        }
        let entered = self.entered.clone();
        let entered_notify = self.entered_notify.clone();
        let release = self.release.clone();
        let mut wrapped = |card: &ThreadCard| {
            let events = build(card);
            if !events.is_empty() && !entered.swap(true, Ordering::SeqCst) {
                entered_notify.notify_waiters();
                let (lock, cvar) = &*release;
                let mut guard = lock.lock().unwrap();
                while !*guard {
                    let (g, timeout) = cvar.wait_timeout(guard, Duration::from_secs(10)).unwrap();
                    guard = g;
                    if timeout.timed_out() {
                        break;
                    }
                }
            }
            events
        };
        self.inner
            .append_recovery_decided(id, boundary, &mut wrapped)
    }
    fn index_epoch(&self) -> Epoch {
        self.inner.index_epoch()
    }
    fn create(&self, id: &ThreadId, created: ThreadCreated) -> StoreResult<Appended> {
        self.inner.create(id, created)
    }
    fn append(&self, id: &ThreadId, events: Vec<LogEvent>) -> StoreResult<Appended> {
        self.inner.append(id, events)
    }
    fn append_if(
        &self,
        id: &ThreadId,
        expected: &ThreadCursor,
        events: Vec<LogEvent>,
    ) -> StoreResult<Option<Appended>> {
        self.inner.append_if(id, expected, events)
    }
    fn append_decided(
        &self,
        id: &ThreadId,
        build: &mut dyn FnMut(&ThreadCard) -> Vec<LogEvent>,
    ) -> StoreResult<Option<Appended>> {
        self.inner.append_decided(id, build)
    }
    fn card(&self, id: &ThreadId) -> Option<ThreadCard> {
        self.inner.card(id)
    }
    fn card_checked(&self, id: &ThreadId) -> StoreResult<Option<ThreadCard>> {
        self.inner.card_checked(id)
    }
    fn fold(&self, id: &ThreadId) -> Option<Fold> {
        self.inner.fold(id)
    }
    fn fold_checked(&self, id: &ThreadId) -> StoreResult<Option<Fold>> {
        self.inner.fold_checked(id)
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
    fn delete_seq(&self, id: &ThreadId) -> (Option<u64>, StoreResult<()>) {
        self.inner.delete_seq(id)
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
    fn read_blob(&self, id: &ThreadId, blob: &BlobRef) -> StoreResult<Vec<u8>> {
        self.inner.read_blob(id, blob)
    }
    fn read_blob_bounded(
        &self,
        id: &ThreadId,
        blob: &BlobRef,
        max_bytes: usize,
    ) -> StoreResult<Vec<u8>> {
        self.inner.read_blob_bounded(id, blob, max_bytes)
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

fn fixture_card() -> ThreadCard {
    serde_json::from_str(include_str!(
        "../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap()
}

async fn start_live_caller(host: &Host, fake: &FakeEngine, thread: &ThreadId) -> (Caller, String) {
    host.command(goat2_contracts::ClientFrame::SendInput {
        req_id: "r-live".into(),
        client_request_id: format!("live-{}", thread.as_str()),
        thread_id: thread.clone(),
        text: "run".into(),
        mode: goat2_contracts::InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
    })
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let token = fake.calls().into_iter().rev().find_map(|call| match call {
                FakeCall::Start {
                    thread_id,
                    mcp_token,
                    ..
                } if &thread_id == thread => Some(mcp_token),
                _ => None,
            });
            if let Some(token) = token
                && let Some(grant) = host.grant(&token)
                && let Ok(caller) = host.caller(&grant).await
                && fake.active_turn(thread).is_some()
            {
                break (caller, token);
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("caller run should become active")
}

/// T9 (MB-FENCE): cross-thread `thread_merge_back` acquires and holds the caller's fence lock
/// across `handle_merge_back_for` until the target commits, so a concurrent caller `TurnFinished`
/// parks on the fence and cannot commit `RunFinished` before the target commits `InputAccepted`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn merge_back_cross_thread_holds_caller_fence_until_target_commits() {
    let dir = tempfile::tempdir().unwrap();
    let (inner, _) = LaneAStore::open(dir.path()).unwrap();
    let parent = ThreadId::new("mb-fence-parent");
    let target = ThreadId::new("mb-fence-target");
    let source = ThreadId::new("mb-fence-source");

    let entered = Arc::new(AtomicBool::new(false));
    let entered_notify = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new((Mutex::new(false), Condvar::new()));

    let store = Arc::new(BlockingMergeTargetStore {
        inner,
        target: target.clone(),
        entered: entered.clone(),
        entered_notify: entered_notify.clone(),
        release: release.clone(),
    });

    let card = fixture_card();
    let make_created =
        |parent_ref: Option<ParentRef>, forked_from: Option<ForkedFrom>| ThreadCreated {
            kind: ThreadKind::User,
            title: "thread".into(),
            project_id: None,
            bot_id: None,
            parent: parent_ref,
            launched_by: None,
            side_chat_of: None,
            forked_from,
            engine_ref: None,
            workspace: None,
            client_request_id: None,
            request_hash: None,
            engine: card.engine.clone(),
            follow_up_mode: FollowUpMode::Followup,
        };
    store.create(&parent, make_created(None, None)).unwrap();
    let child_parent = Some(ParentRef {
        thread_id: parent.clone(),
        by_item_id: "item-1".into(),
    });
    store
        .create(&target, make_created(child_parent.clone(), None))
        .unwrap();
    let target_card = store.card(&target).unwrap();
    store
        .create(
            &source,
            make_created(
                child_parent,
                Some(ForkedFrom {
                    thread_id: target.clone(),
                    epoch: Some(target_card.epoch),
                    seq: target_card.applied_seq,
                    run_id: None,
                }),
            ),
        )
        .unwrap();
    store
        .append(
            &source,
            vec![
                LogEvent::RunStarted(RunStarted {
                    run_id: RunId::new("src-run-1"),
                    input_ids: Vec::new(),
                    generation: 1,
                    engine_ref: Some(EngineRef {
                        driver: EngineDriver::Codex,
                        id: "native-src".into(),
                    }),
                }),
                LogEvent::RunAccepted(RunAccepted {
                    run_id: RunId::new("src-run-1"),
                    engine_turn_ref: EngineTurnRef {
                        driver: EngineDriver::Codex,
                        id: "turn-src".into(),
                    },
                }),
                LogEvent::RunFinished(RunFinished {
                    run_id: RunId::new("src-run-1"),
                    outcome: RunOutcome::Completed,
                    stopped_by: None,
                    reason: None,
                    token_usage: None,
                }),
            ],
        )
        .unwrap();

    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let options = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
    let host = Host::open(
        options,
        store.clone(),
        Arc::new(fake.clone()),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();

    let (caller, caller_token) = start_live_caller(&host, &fake, &parent).await;

    let args = ThreadMergeBackArgs {
        source_thread_id: Some(source.clone()),
        target_thread_id: target.clone(),
        source_point: MergeBackSourcePoint::Run {
            run_id: RunId::new("src-run-1"),
        },
        client_request_id: "mb-fence-cross-1".into(),
    };
    let merge_host = host.clone();
    let merge_caller = caller.clone();
    let merge_task =
        tokio::spawn(async move { merge_host.thread_merge_back(&merge_caller, args).await });

    // Wait until `target`'s `append_recovery_decided` has passed `caller_live` and paused right
    // before committing to disk.
    tokio::time::timeout(Duration::from_secs(10), async {
        while !entered.load(Ordering::SeqCst) {
            entered_notify.notified().await;
        }
    })
    .await
    .expect("merge_back should reach target commit point");

    // Now finish the caller's turn while the cross-thread merge-back is still in flight.
    assert!(fake.finish_turn(&parent, "caller done"));

    let parent_finished = || {
        host.store()
            .read_after(&parent, 0)
            .unwrap()
            .iter()
            .any(|l| matches!(&l.event, LogEvent::RunFinished(f) if f.run_id == caller.run_id))
    };

    // Probe parent's actor mailbox: if `finish_run` is parked on the caller's fence lock, a
    // subsequent command on `parent` cannot complete until `merge_back` releases the fence; if
    // unfenced, `finish_run` immediately commits `RunFinished` and unblocks the probe.
    let probe_host = host.clone();
    let probe_parent = parent.clone();
    let probe_task = tokio::spawn(async move {
        probe_host
            .command(goat2_contracts::ClientFrame::ResumeQueue {
                req_id: "r-probe".into(),
                client_request_id: "probe-fence-1".into(),
                thread_id: probe_parent,
            })
            .await
    });

    // Give parent's actor a bounded window to process `TurnFinished` (and either park on the
    // fence or erroneously finish the run).
    tokio::time::sleep(Duration::from_millis(200)).await;

    // MB-FENCE invariant: while the cross-thread merge-back is uncommitted on `target`, `parent`
    // MUST stay parked on the caller's fence lock and MUST NOT have committed `RunFinished` yet!
    assert!(
        !parent_finished(),
        "MB-FENCE violated: caller RunFinished committed before cross-thread merge-back target commit"
    );
    assert!(
        !probe_task.is_finished(),
        "parent actor must remain parked on caller fence until merge-back finishes"
    );
    let grant = host.grant(&caller_token).unwrap();
    assert_eq!(
        host.caller(&grant).await.unwrap().run_id,
        caller.run_id,
        "caller active_run must remain published until cross-thread merge-back releases its fence"
    );

    // Release target's commit -> merge-back commits and succeeds -> fence drops -> parent finishes.
    {
        let (lock, cvar) = &*release;
        *lock.lock().unwrap() = true;
        cvar.notify_all();
    }
    let result = tokio::time::timeout(Duration::from_secs(10), merge_task)
        .await
        .expect("merge_back should finish once target commit releases")
        .unwrap();
    assert!(
        matches!(result, SurfaceResult::Ok { .. }),
        "expected cross-thread merge_back to commit cleanly: {result:?}"
    );
    assert!(
        host.store()
            .read_after(&target, 0)
            .unwrap()
            .iter()
            .any(|l| matches!(
                &l.event,
                LogEvent::InputAccepted(a) if a.kind == Some(InputKind::MergeBack)
            )),
        "target must have committed MergeBack input"
    );

    // Now that the fence is released, parent completes `RunFinished` and unblocks `probe_task`.
    tokio::time::timeout(Duration::from_secs(10), probe_task)
        .await
        .expect("parent actor should unblock once merge_back releases caller fence")
        .unwrap()
        .unwrap();
    assert!(
        parent_finished(),
        "parent RunFinished should be committed once merge_back releases caller fence"
    );

    host.shutdown().await;
}

/// Companion check for `MB-FENCE`: a same-thread `thread_merge_back` (`target == caller`) drops
/// the caller fence before calling `handle_merge_back_for` so it never deadlocks on its own actor.
#[tokio::test]
async fn merge_back_same_thread_does_not_deadlock() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let store = Arc::new(store);
    let parent = ThreadId::new("mb-same-target");
    let source = ThreadId::new("mb-same-source");
    let card = fixture_card();
    store
        .create(
            &parent,
            ThreadCreated {
                kind: ThreadKind::User,
                title: "parent".into(),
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
                engine: card.engine.clone(),
                follow_up_mode: FollowUpMode::Followup,
            },
        )
        .unwrap();
    let parent_card = store.card(&parent).unwrap();
    store
        .create(
            &source,
            ThreadCreated {
                kind: ThreadKind::User,
                title: "source".into(),
                project_id: None,
                bot_id: None,
                parent: Some(ParentRef {
                    thread_id: parent.clone(),
                    by_item_id: "item-1".into(),
                }),
                launched_by: None,
                side_chat_of: None,
                forked_from: Some(ForkedFrom {
                    thread_id: parent.clone(),
                    epoch: Some(parent_card.epoch),
                    seq: parent_card.applied_seq,
                    run_id: None,
                }),
                engine_ref: None,
                workspace: None,
                client_request_id: None,
                request_hash: None,
                engine: card.engine,
                follow_up_mode: FollowUpMode::Followup,
            },
        )
        .unwrap();
    store
        .append(
            &source,
            vec![
                LogEvent::RunStarted(RunStarted {
                    run_id: RunId::new("same-src-run"),
                    input_ids: Vec::new(),
                    generation: 1,
                    engine_ref: Some(EngineRef {
                        driver: EngineDriver::Codex,
                        id: "native-same-src".into(),
                    }),
                }),
                LogEvent::RunAccepted(RunAccepted {
                    run_id: RunId::new("same-src-run"),
                    engine_turn_ref: EngineTurnRef {
                        driver: EngineDriver::Codex,
                        id: "turn-same-src".into(),
                    },
                }),
                LogEvent::RunFinished(RunFinished {
                    run_id: RunId::new("same-src-run"),
                    outcome: RunOutcome::Completed,
                    stopped_by: None,
                    reason: None,
                    token_usage: None,
                }),
            ],
        )
        .unwrap();

    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let options = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
    let host = Host::open(
        options,
        store,
        Arc::new(fake.clone()),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();

    let (caller, _) = start_live_caller(&host, &fake, &parent).await;
    let args = ThreadMergeBackArgs {
        source_thread_id: Some(source),
        target_thread_id: parent.clone(),
        source_point: MergeBackSourcePoint::Run {
            run_id: RunId::new("same-src-run"),
        },
        client_request_id: "mb-fence-same-1".into(),
    };
    let result = tokio::time::timeout(
        Duration::from_secs(10),
        host.thread_merge_back(&caller, args),
    )
    .await
    .expect("same-thread merge_back must not deadlock");
    assert!(
        matches!(result, SurfaceResult::Ok { .. }),
        "same-thread merge_back should succeed: {result:?}"
    );
    host.shutdown().await;
}
