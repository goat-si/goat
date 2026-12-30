#[path = "support/fork.rs"]
mod fork;
use fork::{
    Harness, accepted, codex_ref, completed, fork_capabilities, fork_engine, item, seed_source,
    source_thread, started, user_message, user_thread,
};
use goat2_contracts::{
    ClientFrame, EngineDriver, EngineRef, LogEvent, RunFinished, RunId, RunOutcome, ThreadCreated,
    ThreadId, ThreadKind,
};
use goat2_host::api::{CommandReply, WsHost};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::EngineError;
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::{LaneAStore, ThreadStore};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

struct FlakyStore {
    inner: LaneAStore,
    fail: Arc<std::sync::atomic::AtomicBool>,
    /// Fail only appends that carry an event of this type (e.g. "run.started").
    fail_type: Arc<std::sync::Mutex<Option<&'static str>>>,
    /// How many folds were read (each can read a whole log).
    folds: Arc<std::sync::atomic::AtomicUsize>,
}

impl goat2_host::store::ThreadStore for FlakyStore {
    fn index_epoch(&self) -> goat2_contracts::Epoch {
        self.inner.index_epoch()
    }
    fn create(
        &self,
        id: &ThreadId,
        created: goat2_contracts::ThreadCreated,
    ) -> goat2_host::store::StoreResult<goat2_host::store::Appended> {
        self.inner.create(id, created)
    }
    fn append(
        &self,
        id: &ThreadId,
        events: Vec<LogEvent>,
    ) -> goat2_host::store::StoreResult<goat2_host::store::Appended> {
        if self.fail.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(goat2_host::store::StoreError::Io(std::io::Error::other(
                "injected append failure",
            )));
        }
        if let Some(tag) = *self.fail_type.lock().unwrap()
            && events.iter().any(|e| e.type_tag() == tag)
        {
            return Err(goat2_host::store::StoreError::Io(std::io::Error::other(
                "injected append failure at /private/goat-test-data/parent",
            )));
        }
        self.inner.append(id, events)
    }
    fn card(&self, id: &ThreadId) -> Option<goat2_contracts::ThreadCard> {
        self.inner.card(id)
    }
    fn fold(&self, id: &ThreadId) -> Option<goat2_contracts::Fold> {
        self.folds.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.inner.fold(id)
    }
    fn cards(&self) -> Vec<goat2_contracts::ThreadCard> {
        self.inner.cards()
    }
    fn cards_after(
        &self,
        after: Option<&goat2_contracts::CardCursor>,
    ) -> goat2_host::store::CardsAfter {
        self.inner.cards_after(after)
    }
    fn subscribe_cards(
        &self,
        after: Option<&goat2_contracts::CardCursor>,
    ) -> (
        goat2_host::store::CardsAfter,
        std::sync::mpsc::Receiver<goat2_host::store::StoreCardUpdate>,
    ) {
        self.inner.subscribe_cards(after)
    }
    fn delete(&self, id: &ThreadId) -> goat2_host::store::StoreResult<()> {
        self.inner.delete(id)
    }
    fn thread_epoch(&self, id: &ThreadId) -> Option<goat2_contracts::Epoch> {
        self.inner.thread_epoch(id)
    }
    fn last_seq(&self, id: &ThreadId) -> Option<u64> {
        self.inner.last_seq(id)
    }
    fn read_after(
        &self,
        id: &ThreadId,
        after: u64,
    ) -> goat2_host::store::StoreResult<Vec<goat2_contracts::LogLine>> {
        self.inner.read_after(id, after)
    }
    fn read_page(
        &self,
        id: &ThreadId,
        before: u64,
        limit: usize,
    ) -> goat2_host::store::StoreResult<(Vec<goat2_contracts::LogLine>, bool)> {
        self.inner.read_page(id, before, limit)
    }
    fn read_blob(
        &self,
        id: &ThreadId,
        blob: &goat2_contracts::BlobRef,
    ) -> goat2_host::store::StoreResult<Vec<u8>> {
        self.inner.read_blob(id, blob)
    }
    fn latest_checkpoint_seq(&self, id: &ThreadId) -> goat2_host::store::StoreResult<Option<u64>> {
        self.inner.latest_checkpoint_seq(id)
    }
    fn latest_run_started(
        &self,
        id: &ThreadId,
    ) -> goat2_host::store::StoreResult<Option<goat2_contracts::RunId>> {
        self.inner.latest_run_started(id)
    }
    fn flush(&self) -> goat2_host::store::StoreResult<()> {
        self.inner.flush()
    }
}

fn worktree_options(path: &Path, generation: u64) -> HostOptions {
    HostOptions::new(
        path.to_path_buf(),
        generation,
        "token".into(),
        "/tmp".into(),
    )
    .with_worktree_runtime(Arc::new(goat2_host::worktree::WorktreeRuntimeDispatch))
}

impl Harness {
    async fn fork(&self, request: ClientFrame) -> ThreadId {
        self.host.command(request).await.unwrap().thread_id.unwrap()
    }

    async fn fork_source(&self, key: &str) -> ThreadId {
        self.fork(frame(&self.source, key, None, false)).await
    }

    fn child_worktree(&self, key: &str) -> ClientFrame {
        let mut request =
            serde_json::to_value(child_frame(&self.source, key, &self.source)).unwrap();
        request["worktree"] = serde_json::json!({"includeUncommitted": true});
        serde_json::from_value(request).unwrap()
    }

    async fn restart_host(&self) -> Host {
        start_replacement(self._dir.path(), self.host.store().clone(), &self.fake, &[]).await
    }

    async fn reopen_from_disk(self) -> Self {
        self.host.shutdown().await;
        let Self {
            _dir,
            host,
            fake,
            source,
        } = self;
        drop(host);
        let (store, report) = LaneAStore::open(_dir.path()).unwrap();
        let settled: Vec<_> = report
            .settled
            .iter()
            .map(|s| ThreadId::new(s.thread_id.clone()))
            .collect();
        let host = start_replacement(_dir.path(), Arc::new(store), &fake, &settled).await;
        Self {
            _dir,
            host,
            fake,
            source,
        }
    }

    fn attempts(&self, id: &ThreadId) -> impl Iterator<Item = Vec<String>> {
        self.fake
            .turn_attempts()
            .into_iter()
            .filter_map(move |(thread, inputs)| (&thread == id).then_some(inputs))
    }

    async fn wait_for_turn(&self, id: &ThreadId, what: &str) {
        wait_for(what, || self.attempts(id).next().is_some()).await;
    }

    async fn wait_for_completed_run(&self, id: &ThreadId, what: &str) {
        wait_for(what, || {
            let lines = self.host.store().read_after(id, 0).unwrap();
            lines.iter().any(|line| {
                matches!(&line.event, LogEvent::RunFinished(f) if f.outcome == RunOutcome::Completed)
            })
        }).await;
    }

    async fn wait_for_failed_preparation(&self, id: &ThreadId, what: &str) {
        wait_for(what, || {
            self.card(id).workspace.unwrap().preparation
                == Some(goat2_contracts::WorktreePreparation::Failed)
        })
        .await;
    }

    async fn retry(&self, id: &ThreadId, key: &str) {
        self.host
            .command(ClientFrame::RetryThread {
                machine: None,
                skip_setup: None,
                expected_run_id: None,
                req_id: "r".into(),
                client_request_id: key.into(),
                thread_id: id.clone(),
            })
            .await
            .unwrap();
    }

    fn append_history(&self, id: &ThreadId, count: usize) {
        let events = (0..count)
            .map(|_| {
                LogEvent::ThreadChanged(Box::new(goat2_contracts::ThreadChanged {
                    title: Some("history".into()),
                    ..Default::default()
                }))
            })
            .collect();
        self.host.store().append(id, events).unwrap();
    }

    fn launch_path(&self, id: &ThreadId) -> PathBuf {
        self._dir
            .path()
            .join("worktree-launch")
            .join(format!("{}.json", id.as_str()))
    }

    fn spawn_fork(&self, request: ClientFrame) -> tokio::task::JoinHandle<CommandReply> {
        let host = self.host.clone();
        tokio::spawn(async move { host.command(request).await })
    }
}

async fn start_replacement(
    path: &Path,
    store: Arc<dyn ThreadStore>,
    fake: &FakeEngine,
    settled: &[ThreadId],
) -> Host {
    let host = Host::open(
        worktree_options(path, 2),
        store,
        Arc::new(fake.clone()),
        StallRecorder::open(path).unwrap(),
    )
    .unwrap();
    host.start(settled).await.unwrap();
    host
}

async fn harness() -> Harness {
    harness_with_limit(4).await
}

async fn git_harness() -> Harness {
    harness_with_store(4, false, true).await.0
}

async fn harness_with_limit(max_children: usize) -> Harness {
    harness_with_store(max_children, false, false).await.0
}

async fn harness_with_failure(
    max_children: usize,
) -> (Harness, Arc<std::sync::Mutex<Option<&'static str>>>) {
    harness_with_store(max_children, true, false).await
}

async fn harness_with_store(
    max_children: usize,
    fail_enabled: bool,
    with_git: bool,
) -> (Harness, Arc<std::sync::Mutex<Option<&'static str>>>) {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    if with_git {
        std::fs::create_dir(&repo).unwrap();
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.email", "test@example.com"],
            &["config", "user.name", "Test"],
        ] {
            run_git(&repo, args);
        }
        std::fs::write(repo.join("tracked"), "base\n").unwrap();
        for args in [&["add", "."][..], &["commit", "-q", "-m", "initial"]] {
            run_git(&repo, args);
        }
    }
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let fake = fork_engine(FakeScript {
        auto_finish: max_children != 1,
        ..FakeScript::default()
    });
    let mut created = source_thread();
    created.engine.runtime_mode = goat2_contracts::RuntimeMode::FullAccess;
    if with_git {
        created.engine.cwd = repo.to_string_lossy().into_owned();
    }
    let source = seed_source(&store, created);
    let opts = HostOptions {
        bot_runtime: Some(goat2_host::bot::runtime::BotService::FACTORY),
        idle_stop: Duration::from_secs(30),
        max_children,
        ..worktree_options(dir.path(), 1)
    };
    let fail_type = Arc::new(std::sync::Mutex::new(None));
    let store: Arc<dyn ThreadStore> = if fail_enabled {
        Arc::new(FlakyStore {
            inner: store,
            fail: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            fail_type: fail_type.clone(),
            folds: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        })
    } else {
        Arc::new(store)
    };
    let harness = Harness::start(dir, opts, store, fake, source).await;
    (harness, fail_type)
}

fn frame(source: &ThreadId, key: &str, title: Option<&str>, worktree: bool) -> ClientFrame {
    let mut value = serde_json::json!({
        "type": "fork_thread", "reqId": "r", "clientRequestId": key,
        "threadId": source
    });
    if let Some(title) = title {
        value["title"] = title.into();
    }
    if worktree {
        value["worktree"] = serde_json::json!({});
    }
    serde_json::from_value(value).unwrap()
}

fn child_frame(source: &ThreadId, key: &str, parent: &ThreadId) -> ClientFrame {
    let mut value = serde_json::to_value(frame(source, key, None, false)).unwrap();
    value["parent"] = serde_json::json!(parent);
    serde_json::from_value(value).unwrap()
}

#[tokio::test]
async fn fork_replay_repairs_failed_child_started_append() {
    let (t, fail_type) = harness_with_failure(4).await;
    *fail_type.lock().unwrap() = Some("child.started");
    let request = child_frame(&t.source, "repair-child", &t.source);
    let error = t.host.command(request.clone()).await.unwrap_err();
    assert_eq!(error.reason, "unknown_outcome");
    assert!(error.retryable);
    assert!(error.message.contains("same key"));
    assert!(!error.message.contains("/private/goat-test-data/parent"));
    let target = t
        .host
        .store()
        .cards()
        .into_iter()
        .find(|c| c.parent.is_some())
        .unwrap()
        .id;
    *fail_type.lock().unwrap() = None;
    assert_eq!(
        t.host.command(request.clone()).await.unwrap().thread_id,
        Some(target.clone())
    );
    assert_eq!(
        t.host.command(request).await.unwrap().thread_id,
        Some(target.clone())
    );
    t.assert_child_started_once(&target);
    assert_eq!(t.fake.fork_specs().len(), 1);
}

#[tokio::test]
async fn forks_keep_the_ordinary_effort_without_the_source_persistence_override() {
    let t = harness().await;
    let mut selection = t.card(&t.source).engine.model_selection;
    selection.options = Some(
        serde_json::from_value(serde_json::json!([
            {"id":"reasoningEffort","value":"high"}, {"id":"persistenceMode","value":true}
        ]))
        .unwrap(),
    );
    t.host
        .store()
        .append(
            &t.source,
            vec![LogEvent::ThreadChanged(Box::new(
                goat2_contracts::ThreadChanged {
                    model_selection: Some(selection.clone()),
                    ..Default::default()
                },
            ))],
        )
        .unwrap();
    let target = t.fork_source("fresh-mode").await;
    let fork = t.card(&target);
    assert_eq!(
        fork.engine.model_selection.options.as_deref(),
        Some(&selection.options.unwrap()[..1])
    );
    assert_eq!(
        t.fake
            .fork_specs()
            .last()
            .unwrap()
            .target_engine
            .model_selection,
        fork.engine.model_selection
    );
    assert_eq!(
        t.card(&t.source).engine.model_selection.persistence_mode(),
        Some(true)
    );
}

#[tokio::test]
async fn fork_runtime_mode_respects_parent_ceiling() {
    use goat2_contracts::RuntimeMode;
    let t = harness().await;
    for (index, mode) in [RuntimeMode::Auto, RuntimeMode::ApprovalRequired]
        .into_iter()
        .enumerate()
    {
        let parent = ThreadId::new(format!("mode-parent-{index}"));
        let mut engine = t.card(&t.source).engine;
        engine.runtime_mode = mode.clone();
        t.host
            .store()
            .create(&parent, user_thread("parent", engine))
            .unwrap();
        let target = t
            .fork(child_frame(
                &t.source,
                &format!("mode-child-{index}"),
                &parent,
            ))
            .await;
        assert_eq!(t.card(&target).engine.runtime_mode, mode);
        assert_eq!(
            t.fake
                .fork_specs()
                .last()
                .unwrap()
                .target_engine
                .runtime_mode,
            mode
        );
    }
    let target = t.fork_source("mode-top").await;
    assert_eq!(t.card(&target).engine.runtime_mode, RuntimeMode::FullAccess);
    assert_eq!(
        t.fake
            .fork_specs()
            .last()
            .unwrap()
            .target_engine
            .runtime_mode,
        RuntimeMode::FullAccess
    );
}

#[tokio::test]
async fn fork_child_of_bot_receives_worker_brief() {
    let t = harness().await;
    t.native_target("bot-native-fork");
    let bot = t
        .host
        .bots()
        .into_iter()
        .find(|bot| bot.role == goat2_contracts::BotRole::Main)
        .unwrap();
    let parent = bot.session_thread_id.clone();
    let target = t.fork(child_frame(&t.source, "bot-fork", &parent)).await;
    assert_eq!(t.card(&target).bot_id, Some(bot.bot_id));
    send_input(&t, &target, "bot-fork-work", "Fix the tests").await;
    wait_for("fork worker turn", || {
        !t.fake.turn_texts(&target).is_empty()
    })
    .await;
    let text = t.fake.turn_texts(&target).remove(0);
    assert!(
        text.contains("This work came in through GOAT from GOAT"),
        "{text}"
    );
    assert!(text.contains("goat_thread_report_result"), "{text}");
}

#[tokio::test]
async fn fork_replay_after_parent_deletion_returns_existing_child() {
    let (t, fail_type) = harness_with_failure(4).await;
    let parent = ThreadId::new("parent-to-delete");
    let engine = t.card(&t.source).engine;
    t.host
        .store()
        .create(&parent, user_thread("parent", engine))
        .unwrap();
    *fail_type.lock().unwrap() = Some("child.started");
    let request = child_frame(&t.source, "deleted-parent", &parent);
    assert_eq!(
        t.host.command(request.clone()).await.unwrap_err().reason,
        "unknown_outcome"
    );
    let target = t
        .host
        .store()
        .cards()
        .into_iter()
        .find(|c| c.parent.as_ref().is_some_and(|p| p.thread_id == parent))
        .unwrap()
        .id;
    *fail_type.lock().unwrap() = None;
    t.host.store().delete(&parent).unwrap();
    assert_eq!(
        t.host.command(request).await.unwrap().thread_id,
        Some(target)
    );
    assert_eq!(t.fake.fork_specs().len(), 1);
}

#[tokio::test]
async fn adding_parent_to_existing_top_level_fork_conflicts() {
    let t = harness().await;
    let key = "add-parent";
    let target = t.fork_source(key).await;
    assert!(t.card(&target).parent.is_none());
    assert_eq!(
        t.host
            .command(child_frame(&t.source, key, &t.source))
            .await
            .unwrap_err()
            .reason,
        "idempotency_conflict"
    );
    assert_eq!(t.fake.fork_specs().len(), 1);
}

#[tokio::test]
async fn pre_parent_fork_creation_receipt_still_replays() {
    use sha2::{Digest, Sha256};
    let t = harness().await;
    // An unavailable worktree request opens the durable key store without creating a fork.
    assert!(
        t.host
            .command(frame(&t.source, "open-keys", None, true))
            .await
            .is_err()
    );
    let db = rusqlite::Connection::open(t._dir.path().join("mcp-keys/mcp-keys.sqlite")).unwrap();
    let salt: Vec<u8> = db
        .query_row("SELECT value FROM meta WHERE name = 'salt'", [], |row| {
            row.get(0)
        })
        .unwrap();
    let key = "legacy-fork-key";
    let target_hash = format!("{:x}", Sha256::digest(key.as_bytes()));
    let target = ThreadId::new(format!("thr_fork_{}", &target_hash[..24]));
    // Exact canonical argument shape used before the optional parent field existed.
    let mut hasher = Sha256::new();
    hasher.update(salt);
    hasher.update(br#"{"domain":"fork_thread","run":null,"source":"fork-source","title":null,"worktree":null}"#);
    let hash = format!("{:x}", hasher.finalize());
    let engine = t.card(&t.source).engine;
    let legacy = ThreadCreated {
        client_request_id: Some(key.into()),
        request_hash: Some(hash),
        ..user_thread("legacy fork", engine)
    };
    t.host.store().create(&target, legacy).unwrap();
    assert_eq!(
        t.host
            .command(frame(&t.source, key, None, false))
            .await
            .unwrap()
            .thread_id,
        Some(target)
    );
    assert!(t.fake.fork_specs().is_empty());
}

#[tokio::test]
async fn fork_with_parent_records_child_and_replays_only_matching_parent() {
    let t = harness().await;
    let request = child_frame(&t.source, "child-fork", &t.source);
    let target = t.fork(request.clone()).await;
    let card = t.card(&target);
    assert_eq!(card.kind, ThreadKind::Worker);
    assert_eq!(card.parent.unwrap().thread_id, t.source);
    t.assert_child_started_once(&target);
    let replay = t.host.command(request).await.unwrap();
    assert_eq!(replay.thread_id, Some(target.clone()));
    assert_eq!(replay.deduped, Some(true));
    assert_eq!(
        t.host
            .command(frame(&t.source, "child-fork", None, false))
            .await
            .unwrap_err()
            .reason,
        "idempotency_conflict"
    );
    assert_eq!(
        t.host
            .command(child_frame(&t.source, "child-fork", &target))
            .await
            .unwrap_err()
            .reason,
        "idempotency_conflict"
    );
    let before = t.fake.fork_specs().len();
    let cards_before = t.host.store().cards().len();
    let refused = t
        .host
        .command(child_frame(&t.source, "depth-fork", &target))
        .await
        .unwrap_err();
    assert_eq!(refused.reason, "not_allowed");
    assert_eq!(t.fake.fork_specs().len(), before);
    assert_eq!(t.host.store().cards().len(), cards_before);
}

#[tokio::test]
async fn fork_parent_budget_refusal_has_no_effects() {
    let t = harness_with_limit(0).await;
    let before = t.host.store().cards().len();
    let result = t
        .host
        .command(child_frame(&t.source, "budget-fork", &t.source))
        .await;
    assert_eq!(result.unwrap_err().reason, "child_budget");
    assert_eq!(t.host.store().cards().len(), before);
    assert!(t.fake.fork_specs().is_empty());
}

#[tokio::test]
async fn parent_is_in_durable_fork_request_hash() {
    let t = harness().await;
    let request = child_frame(&t.source, "durable-child", &t.source);
    let target = t.fork(request.clone()).await;
    let Harness {
        host,
        fake,
        source,
        _dir,
    } = t.reopen_from_disk().await;
    assert_eq!(
        host.command(request).await.unwrap().thread_id,
        Some(target.clone())
    );
    assert_eq!(
        host.command(frame(&source, "durable-child", None, false))
            .await
            .unwrap_err()
            .reason,
        "idempotency_conflict"
    );
    assert_eq!(
        host.command(child_frame(&source, "durable-child", &target))
            .await
            .unwrap_err()
            .reason,
        "idempotency_conflict"
    );
    assert_eq!(fake.fork_specs().len(), 1);
}

#[tokio::test]
async fn running_parented_fork_uses_child_budget() {
    let t = harness_with_limit(1).await;
    let target = t
        .fork(child_frame(&t.source, "first-child", &t.source))
        .await;
    send_input(&t, &target, "child-input", "work").await;
    let before = t.host.store().cards().len();
    let error = t
        .host
        .command(child_frame(&t.source, "second-child", &t.source))
        .await
        .unwrap_err();
    assert_eq!(error.reason, "child_budget");
    assert_eq!(t.host.store().cards().len(), before);
}

#[tokio::test]
async fn parented_worktree_fork_carries_uncommitted_changes() {
    let t = git_harness().await;
    let repo = t._dir.path().join("repo");
    std::fs::write(repo.join("tracked"), "child captured\n").unwrap();
    let request = t.child_worktree("parent-worktree");
    let id = t.fork(request).await;
    let card = t.card(&id);
    assert_eq!(card.kind, ThreadKind::Worker);
    assert_eq!(card.parent.unwrap().thread_id, t.source);
    t.assert_child_started_once(&id);
    send_input(&t, &id, "parent-worktree-input", "work").await;
    t.wait_for_turn(&id, "parented worktree fork first run")
        .await;
    let workspace = t.card(&id).workspace.unwrap();
    assert_eq!(
        workspace.preparation,
        Some(goat2_contracts::WorktreePreparation::Ready)
    );
    assert_eq!(
        std::fs::read(std::path::PathBuf::from(workspace.worktree_path.unwrap()).join("tracked"))
            .unwrap(),
        b"child captured\n"
    );
}

#[tokio::test]
async fn parent_budget_refuses_before_worktree_snapshot() {
    let (t, _) = harness_with_store(0, false, true).await;
    let repo = t._dir.path().join("repo");
    std::fs::write(repo.join("tracked"), "changed\n").unwrap();
    let before = t.host.store().cards().len();
    let request = t.child_worktree("denied-worktree");
    assert_eq!(
        t.host.command(request).await.unwrap_err().reason,
        "child_budget"
    );
    assert_eq!(t.host.store().cards().len(), before);
    assert!(t.fake.fork_specs().is_empty());
    assert!(snapshot_refs(&repo, "--format=%(refname)").is_empty());
}

#[tokio::test]
async fn parented_worktree_fork_reuses_saved_launch_before_card() {
    let t = git_harness().await;
    let repo = t._dir.path().join("repo");
    std::fs::write(repo.join("tracked"), "first snapshot\n").unwrap();
    let request = t.child_worktree("parent-saved");
    let id = t.fork(request.clone()).await;
    let launch = goat2_host::worktree::wiring::load_launch(t._dir.path(), &id)
        .unwrap()
        .unwrap();
    let snapshot = launch.extras.carry_snapshot.unwrap();
    t.host.shutdown().await;
    t.host.store().delete(&id).unwrap();
    std::fs::write(repo.join("tracked"), "later\n").unwrap();
    let restarted = Harness {
        host: t.restart_host().await,
        ..t
    };
    assert_eq!(
        restarted.host.command(request).await.unwrap().thread_id,
        Some(id.clone())
    );
    let restored = goat2_host::worktree::wiring::load_launch(restarted._dir.path(), &id)
        .unwrap()
        .unwrap();
    assert_eq!(
        restored.extras.carry_snapshot.as_deref(),
        Some(snapshot.as_str())
    );
    restarted.assert_child_started_once(&id);
    send_input(&restarted, &id, "parent-saved-input", "work").await;
    restarted
        .wait_for_turn(&id, "restored parented worktree")
        .await;
    let workspace = restarted.card(&id).workspace.unwrap();
    assert_eq!(
        std::fs::read(std::path::PathBuf::from(workspace.worktree_path.unwrap()).join("tracked"))
            .unwrap(),
        b"first snapshot\n"
    );
}

#[tokio::test]
async fn worktree_fork_prepares_carried_content_before_first_run() {
    let t = git_harness().await;
    let repo = t._dir.path().join("repo");
    std::fs::write(repo.join("tracked"), "changed\n").unwrap();
    std::fs::write(repo.join("new"), "new\n").unwrap();
    let request = frame(&t.source, "worktree-success", None, true);
    let id = t.fork(request.clone()).await;
    assert_eq!(
        t.host.command(request).await.unwrap().thread_id,
        Some(id.clone())
    );
    let card = t.card(&id);
    assert_eq!(
        card.workspace.unwrap().preparation,
        Some(goat2_contracts::WorktreePreparation::Preparing)
    );
    send_input(&t, &id, "worktree-first", "hello").await;
    t.wait_for_turn(&id, "fork first run").await;
    let workspace = t.card(&id).workspace.unwrap();
    assert_eq!(
        workspace.preparation,
        Some(goat2_contracts::WorktreePreparation::Ready)
    );
    let path = std::path::PathBuf::from(workspace.worktree_path.unwrap());
    assert_eq!(std::fs::read(path.join("tracked")).unwrap(), b"changed\n");
    assert_eq!(std::fs::read(path.join("new")).unwrap(), b"new\n");
    assert_eq!(std::fs::read(repo.join("tracked")).unwrap(), b"changed\n");
}

#[tokio::test]
async fn worktree_fork_without_uncommitted_changes_starts_clean() {
    let t = git_harness().await;
    let repo = t._dir.path().join("repo");
    std::fs::write(repo.join("tracked"), "changed\n").unwrap();
    std::fs::write(repo.join("new"), "new\n").unwrap();
    let request = serde_json::from_value(serde_json::json!({
        "type":"fork_thread", "reqId":"r", "clientRequestId":"clean-fork",
        "threadId":t.source, "worktree":{"includeUncommitted":false}
    }))
    .unwrap();
    let id = t.fork(request).await;
    send_input(&t, &id, "clean-first", "hello").await;
    t.wait_for_turn(&id, "clean fork first run").await;
    let workspace = t.card(&id).workspace.unwrap();
    let path = std::path::PathBuf::from(workspace.worktree_path.unwrap());
    assert_eq!(std::fs::read(path.join("tracked")).unwrap(), b"base\n");
    assert!(!path.join("new").exists());
    assert_eq!(std::fs::read(repo.join("tracked")).unwrap(), b"changed\n");
}

#[tokio::test]
async fn worktree_fork_retains_snapshot_across_restart() {
    let t = git_harness().await;
    let repo = t._dir.path().join("repo");
    std::fs::write(repo.join("tracked"), "captured\n").unwrap();
    let id = t.fork(frame(&t.source, "restart-carry", None, true)).await;
    t.host.shutdown().await;
    std::fs::write(repo.join("tracked"), "later\n").unwrap();
    let restarted = Harness {
        host: t.restart_host().await,
        ..t
    };
    send_input(&restarted, &id, "after-restart-carry", "hello").await;
    restarted
        .wait_for_failed_preparation(&id, "interrupted preparation")
        .await;
    restarted.retry(&id, "retry-carry").await;
    restarted.wait_for_turn(&id, "carried fork run").await;
    let workspace = restarted.card(&id).workspace.unwrap();
    let path = std::path::PathBuf::from(workspace.worktree_path.unwrap());
    assert_eq!(std::fs::read(path.join("tracked")).unwrap(), b"captured\n");
    assert_eq!(std::fs::read(repo.join("tracked")).unwrap(), b"later\n");
}

#[tokio::test]
async fn worktree_fork_replays_when_recording_stopped_after_card_creation() {
    let t = git_harness().await;
    let repo = t._dir.path().join("repo");
    std::fs::write(repo.join("tracked"), "captured\n").unwrap();
    let request = frame(&t.source, "record-gap", None, true);
    let id = t.fork(request.clone()).await;
    let lines = t.host.store().read_after(&id, 0).unwrap();
    let LogEvent::ThreadCreated(created) = &lines[0].event else {
        panic!("missing thread.created")
    };
    let created = created.clone();
    t.host.shutdown().await;
    t.host.store().delete(&id).unwrap();
    t.host.store().create(&id, *created).unwrap();
    let restarted = Harness {
        host: t.restart_host().await,
        ..t
    };
    assert_eq!(
        restarted.host.command(request).await.unwrap().thread_id,
        Some(id.clone())
    );
    send_input(&restarted, &id, "gap-first", "hello").await;
    restarted
        .wait_for_failed_preparation(&id, "interrupted fork")
        .await;
    restarted.retry(&id, "gap-retry").await;
    restarted.wait_for_turn(&id, "fork run after gap").await;
    let path = restarted
        .card(&id)
        .workspace
        .unwrap()
        .worktree_path
        .unwrap();
    assert_eq!(
        std::fs::read(std::path::Path::new(&path).join("tracked")).unwrap(),
        b"captured\n"
    );
}

#[tokio::test]
async fn worktree_fork_reuses_launch_saved_before_card() {
    let t = git_harness().await;
    let repo = t._dir.path().join("repo");
    std::fs::write(repo.join("tracked"), "first\n").unwrap();
    let request = frame(&t.source, "pre-card-gap", None, true);
    let id = t.fork(request.clone()).await;
    let refs_before = snapshot_refs(&repo, "--format=%(refname) %(objectname)");
    assert_eq!(String::from_utf8_lossy(&refs_before).lines().count(), 1);
    t.host.shutdown().await;
    t.host.store().delete(&id).unwrap();
    std::fs::write(repo.join("tracked"), "second\n").unwrap();
    let restarted = Harness {
        host: t.restart_host().await,
        ..t
    };
    assert_eq!(
        restarted.host.command(request).await.unwrap().thread_id,
        Some(id.clone())
    );
    let refs_after = snapshot_refs(&repo, "--format=%(refname) %(objectname)");
    assert_eq!(refs_before, refs_after);
    send_input(&restarted, &id, "pre-card-first", "hello").await;
    restarted
        .wait_for_turn(&id, "fork after pre-card interruption")
        .await;
    let path = restarted
        .card(&id)
        .workspace
        .unwrap()
        .worktree_path
        .unwrap();
    assert_eq!(
        std::fs::read(std::path::Path::new(&path).join("tracked")).unwrap(),
        b"first\n"
    );
}

fn run_git(repo: &Path, args: &[&str]) {
    assert!(
        goat2_host_testkit::git()
            .current_dir(repo)
            .args(args)
            .status()
            .unwrap()
            .success()
    );
}

fn snapshot_refs(repo: &Path, format: &str) -> Vec<u8> {
    let output = goat2_host_testkit::git()
        .current_dir(repo)
        .args(["for-each-ref", format, "refs/goat/snapshots"])
        .output()
        .unwrap();
    assert!(output.status.success());
    output.stdout
}

fn old_snapshot(repo: &Path, references: &[&str]) -> String {
    let output = goat2_host_testkit::git()
        .current_dir(repo)
        .args([
            "commit-tree",
            "HEAD^{tree}",
            "-p",
            "HEAD",
            "-m",
            "old snapshot",
        ])
        .env("GIT_AUTHOR_DATE", "2001-01-01T00:00:00Z")
        .env("GIT_COMMITTER_DATE", "2001-01-01T00:00:00Z")
        .output()
        .unwrap();
    assert!(output.status.success());
    let oid = String::from_utf8(output.stdout).unwrap().trim().to_owned();

    for reference in references {
        run_git(repo, &["update-ref", reference, &oid]);
    }
    oid
}

fn ref_exists(repo: &Path, reference: &str) -> bool {
    goat2_host_testkit::git()
        .current_dir(repo)
        .args(["show-ref", "--verify", "--quiet", reference])
        .status()
        .unwrap()
        .success()
}

async fn wait_for_cleanup(seconds: u64, message: &str, done: impl Fn() -> bool) {
    tokio::time::timeout(Duration::from_secs(seconds), async {
        while !done() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect(message);
}

#[tokio::test]
async fn startup_cleans_expired_orphan_fork_without_touching_live_launch() {
    let t = git_harness().await;
    let repo = t._dir.path().join("repo");
    std::fs::write(repo.join("tracked"), "changed\n").unwrap();
    let orphan = t.fork(frame(&t.source, "orphan-old", None, true)).await;
    let live = t.fork(frame(&t.source, "live-old", None, true)).await;
    t.host.shutdown().await;
    t.host.store().delete(&orphan).unwrap();
    for id in [&orphan, &live] {
        let file = std::fs::OpenOptions::new()
            .write(true)
            .open(t.launch_path(id))
            .unwrap();
        file.set_times(
            std::fs::FileTimes::new()
                .set_modified(std::time::SystemTime::now() - Duration::from_secs(25 * 60 * 60)),
        )
        .unwrap();
    }
    let _host = t.restart_host().await;
    wait_for_cleanup(10, "orphan cleanup finishes", || {
        let refs = snapshot_refs(&repo, "--format=%(refname)");
        !t.launch_path(&orphan).exists() && String::from_utf8_lossy(&refs).lines().count() == 1
    })
    .await;
    assert!(!t.launch_path(&orphan).exists());
    assert!(t.launch_path(&live).exists());
    let refs = snapshot_refs(&repo, "--format=%(refname)");
    assert_eq!(String::from_utf8_lossy(&refs).lines().count(), 1);
}

#[tokio::test]
async fn startup_cleans_unreferenced_old_snapshot_but_keeps_live_snapshot() {
    let t = git_harness().await;
    let repo = t._dir.path().join("repo");
    let live = t.fork(frame(&t.source, "live-old-ref", None, true)).await;
    let mut launch = goat2_host::worktree::wiring::load_launch(t._dir.path(), &live)
        .unwrap()
        .unwrap();
    let live_ref = launch.extras.carry_snapshot.clone().unwrap();
    let orphan_ref = "refs/goat/snapshots/fork-11111111-1111-4111-8111-111111111111";
    let oid = old_snapshot(&repo, &[orphan_ref, &live_ref]);
    launch.fork_admission.as_mut().unwrap().snapshot_oid = Some(oid.clone());
    launch.extras.carry_snapshot_oid = Some(oid);
    goat2_host::worktree::wiring::save_launch(t._dir.path(), &live, &launch).unwrap();
    t.host.shutdown().await;
    let _host = t.restart_host().await;
    wait_for_cleanup(3, "orphan ref is cleaned", || {
        !ref_exists(&repo, orphan_ref)
    })
    .await;
    assert!(ref_exists(&repo, &live_ref));
}

#[tokio::test]
async fn startup_finds_orphan_snapshot_after_source_and_launch_are_removed() {
    let t = git_harness().await;
    let repo = t._dir.path().join("repo");
    let linked = t._dir.path().join("source-worktree");
    run_git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "source-linked",
            linked.to_str().unwrap(),
            "HEAD",
        ],
    );
    let workspace = goat2_contracts::ThreadWorkspace {
        mode: goat2_contracts::ThreadEnvMode::Worktree,
        root: repo.to_string_lossy().into_owned(),
        worktree_path: Some(linked.to_string_lossy().into_owned()),
        branch: Some("source-linked".into()),
        base_ref: Some("main".into()),
        managed: false,
        preparation: None,
        note: None,
        repository: None,
        same_repository: None,
    };
    t.host
        .store()
        .append(
            &t.source,
            vec![LogEvent::ThreadChanged(Box::new(
                goat2_contracts::ThreadChanged {
                    workspace: Some(Some(workspace)),
                    ..Default::default()
                },
            ))],
        )
        .unwrap();
    let id = t
        .fork(frame(&t.source, "orphan-no-source", None, true))
        .await;
    let launch = goat2_host::worktree::wiring::load_launch(t._dir.path(), &id)
        .unwrap()
        .unwrap();
    let reference = launch.extras.carry_snapshot.unwrap();
    let registry = t._dir.path().join("fork-snapshot-repositories");
    let records: Vec<_> = std::fs::read_dir(&registry)
        .unwrap()
        .map(|e| e.unwrap())
        .collect();
    assert_eq!(records.len(), 1);
    let recorded: std::path::PathBuf =
        serde_json::from_slice(&std::fs::read(records[0].path()).unwrap()).unwrap();
    assert_eq!(recorded, std::fs::canonicalize(repo.join(".git")).unwrap());
    old_snapshot(&repo, &[&reference]);
    let listing = goat2_host_testkit::git()
        .current_dir(&recorded)
        .args([
            "for-each-ref",
            "--format=%(refname)%09%(objectname)%09%(committerdate:unix)",
            "refs/goat/snapshots/",
        ])
        .output()
        .unwrap();
    assert!(
        listing.status.success(),
        "{}",
        String::from_utf8_lossy(&listing.stderr)
    );
    assert!(String::from_utf8_lossy(&listing.stdout).contains(&reference));
    let git_listing = goat2_host::worktree::git::Git::default()
        .run(
            "test",
            &recorded,
            &[
                "--git-dir=.",
                "for-each-ref",
                "--format=%(refname)%09%(objectname)%09%(committerdate:unix)",
                "refs/goat/snapshots/",
            ],
            goat2_host::worktree::git::GitOptions::default(),
        )
        .await
        .unwrap();
    assert_eq!(git_listing.stdout, String::from_utf8_lossy(&listing.stdout));
    goat2_host::worktree::git::complete("test", &recorded, &git_listing).unwrap();
    t.host.shutdown().await;
    t.host.store().delete(&id).unwrap();
    t.host.store().delete(&t.source).unwrap();
    run_git(
        &repo,
        &["worktree", "remove", "--force", linked.to_str().unwrap()],
    );
    std::fs::remove_file(t.launch_path(&id)).unwrap();
    let host = t.restart_host().await;
    wait_for_cleanup(3, "orphan ref is cleaned after source deletion", || {
        !ref_exists(&repo, &reference)
    })
    .await;
    host.shutdown().await;
}

#[tokio::test]
async fn fork_launch_save_failure_creates_no_card_or_snapshot() {
    let t = git_harness().await;
    let repo = t._dir.path().join("repo");
    std::fs::write(repo.join("tracked"), "changed\n").unwrap();
    use sha2::{Digest, Sha256};
    let hash: String = Sha256::digest(b"save-fails")
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let launch_dir = t._dir.path().join("worktree-launch");
    std::fs::create_dir_all(launch_dir.join(format!("thr_fork_{}.json.partial", &hash[..24])))
        .unwrap();
    let before = t.host.store().cards().len();
    let err = t
        .host
        .command(frame(&t.source, "save-fails", None, true))
        .await
        .unwrap_err();
    assert_eq!(err.message, "cannot save fork workspace");
    assert_eq!(t.host.store().cards().len(), before);
    wait_for_cleanup(10, "snapshot cleanup completes", || {
        snapshot_refs(&repo, "--format=%(refname)").is_empty()
    })
    .await;
}

#[tokio::test]
async fn worktree_fork_missing_launch_refuses_to_run() {
    let t = git_harness().await;
    let request = frame(&t.source, "missing-launch", None, true);
    let id = t.fork(request.clone()).await;
    t.host.shutdown().await;
    std::fs::remove_file(t.launch_path(&id)).unwrap();
    let restarted = Harness {
        host: t.restart_host().await,
        ..t
    };
    let err = restarted.host.command(request).await.unwrap_err();
    assert!(err.message.contains("saved worktree launch is missing"));
    send_input(&restarted, &id, "missing-first", "hello").await;
    restarted
        .wait_for_failed_preparation(&id, "missing launch failure")
        .await;
    assert!(restarted.attempts(&id).next().is_none());
}

#[tokio::test]
async fn fork_command_native_success_and_replay_after_source_deletion() {
    let t = harness().await;
    let returned = t.native_target("native-target");
    let request = frame(&t.source, "native-key", None, false);
    let target = t.fork(request.clone()).await;
    let specs = t.fake.fork_specs();
    assert_eq!(specs.len(), 1);
    assert_eq!(specs[0].source.id, "native-source");
    assert_eq!(specs[0].source_turn, None);
    assert_eq!(specs[0].target_thread_id, target);
    let source_card = t.card(&t.source);
    assert_eq!(specs[0].target_engine.cwd, source_card.engine.cwd);
    let card = t.card(&target);
    assert_eq!(card.engine_ref, Some(returned));
    assert_eq!(card.forked_from.unwrap().thread_id, t.source);
    assert!(
        !t.fake
            .calls()
            .iter()
            .any(|c| matches!(c, FakeCall::Start { thread_id, .. } if thread_id == &target))
    );
    t.host.store().delete(&t.source).unwrap();
    assert_eq!(
        t.host.command(request).await.unwrap().thread_id,
        Some(target)
    );
    assert_eq!(t.fake.fork_specs().len(), 1);
    assert_eq!(
        t.host
            .command(frame(&t.source, "native-key", Some("different"), false))
            .await
            .unwrap_err()
            .reason,
        "idempotency_conflict"
    );
}

#[tokio::test]
async fn fork_unavailable_refusals_are_retried_with_same_key() {
    use sha2::{Digest, Sha256};
    let t = harness().await;
    let side = ThreadId::new("side-source");
    let source_card = t.card(&t.source);
    let create = |side_chat_of| ThreadCreated {
        side_chat_of,
        ..user_thread("test", source_card.engine.clone())
    };
    t.host
        .store()
        .create(&side, create(Some(t.source.clone())))
        .unwrap();
    let request = frame(&side, "side-retry", None, false);
    assert_eq!(
        t.host.command(request.clone()).await.unwrap_err().reason,
        "not_available"
    );
    t.host.store().delete(&side).unwrap();
    assert_eq!(
        t.host.command(request).await.unwrap_err().reason,
        "thread_not_found"
    );

    let key = "worktree-retry";
    let request = frame(&t.source, key, None, true);
    assert_eq!(
        t.host.command(request.clone()).await.unwrap_err().reason,
        "not_available"
    );
    let digest = Sha256::digest(key.as_bytes());
    let hash: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    let target = ThreadId::new(format!("thr_fork_{}", &hash[..24]));
    t.host.store().create(&target, create(None)).unwrap();
    assert_eq!(
        t.host.command(request).await.unwrap_err().reason,
        "idempotency_conflict"
    );
}

#[tokio::test]
async fn fork_command_worktree_and_native_uncertainty_do_not_create_target() {
    let t = harness().await;
    let initial_cards = t.host.store().cards().len();
    assert_eq!(
        t.host
            .command(frame(&t.source, "worktree", None, true))
            .await
            .unwrap_err()
            .reason,
        "not_available"
    );
    assert!(t.fake.fork_specs().is_empty());
    t.fake.set_fork_result(Err(EngineError::Refused {
        reason: goat2_engine_api::RefusalReason::Permission,
        message: "provider details".into(),
    }));
    let refused = t
        .host
        .command(frame(&t.source, "refused", None, false))
        .await
        .unwrap_err();
    assert_eq!(refused.reason, "not_allowed");
    assert_eq!(refused.message, "native fork was refused by the provider");
    assert_eq!(t.host.store().cards().len(), initial_cards);
    for (key, result) in [
        ("transport", Err(EngineError::Transport("lost".into()))),
        (
            "invalid",
            Ok(EngineRef {
                driver: EngineDriver::Codex,
                id: " ".into(),
            }),
        ),
    ] {
        t.fake.set_fork_result(result);
        assert_eq!(
            t.host
                .command(frame(&t.source, key, None, false))
                .await
                .unwrap_err()
                .reason,
            "unknown_outcome"
        );
        assert_eq!(t.host.store().cards().len(), initial_cards);
    }
}

async fn wait_for(what: &str, condition: impl Fn() -> bool) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out: {what}"));
}

async fn send_input(t: &Harness, id: &ThreadId, key: &str, text: &str) {
    let frame = serde_json::from_value(serde_json::json!({
        "type": "send_input", "reqId": "r", "clientRequestId": key,
        "threadId": id, "text": text, "mode": "followup"
    }))
    .unwrap();
    t.host.command(frame).await.unwrap();
}

fn resend(t: &Harness, id: &ThreadId) -> Option<goat2_contracts::RequestOpened> {
    t.host
        .store()
        .fold(id)
        .unwrap()
        .open_requests
        .into_iter()
        .find(|r| r.kind == goat2_contracts::RequestKind::Resend)
}

async fn resolve_resend(t: &Harness, id: &ThreadId, key: &str) {
    let request = resend(t, id).unwrap();
    t.host
        .command(ClientFrame::ResolveRequest {
            machine: None,
            req_id: "r".into(),
            client_request_id: key.into(),
            thread_id: id.clone(),
            request_id: request.request_id,
            outcome: goat2_contracts::RequestOutcome::Resend,
            text: None,
            answers: None,
            option_id: None,
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn fork_portable_accepts_long_nonvisible_history() {
    let t = harness().await;
    t.append_history(&t.source, 4201);
    let target = t.fork_source("long-portable").await;
    assert!(t.card(&target).engine_ref.is_none());
}

#[tokio::test]
async fn pi_and_omo_compact_refuse_until_portable_fork_history_is_delivered() {
    for driver in [EngineDriver::Pi, EngineDriver::Omo] {
        let t = harness().await;
        t.fake.set_driver(driver);
        let target = t.fork_source("portable-compact").await;
        send_input(&t, &target, "compact", "  /compact").await;
        wait_for("compact refused with resend", || {
            resend(&t, &target).is_some()
        })
        .await;
        assert!(t.attempts(&target).next().is_none());
        let lines = t.host.store().read_after(&target, 0).unwrap();
        assert!(lines.iter().any(|line| {
            matches!(&line.event, LogEvent::RunFinished(done)
                if done.reason.as_deref().is_some_and(|reason| reason.contains("fork history")))
        }));
    }
}

#[tokio::test]
async fn fork_portable_decline_retries_context_then_omits_after_acceptance() {
    let t = harness().await;
    let target = t.fork_source("portable").await;
    assert_eq!(t.fake.fork_specs().len(), 1);
    assert!(t.card(&target).engine_ref.is_none());
    t.fake.push_turn_result(
        &target,
        goat2_host::engine::TurnStartResult::Declined {
            reason: "declined".into(),
        },
    );
    send_input(&t, &target, "first-input", "first user text").await;
    wait_for("declined with resend", || resend(&t, &target).is_some()).await;
    let first = t.attempts(&target).next().unwrap();
    assert_eq!(first.len(), 2);
    assert!(first[0].contains("distinct source history"), "{}", first[0]);
    assert_eq!(first[1], "first user text");
    let accepted_count = t
        .host
        .store()
        .read_after(&target, 0)
        .unwrap()
        .iter()
        .filter(|line| matches!(line.event, LogEvent::InputAccepted(_)))
        .count();
    assert_eq!(accepted_count, 1);
    resolve_resend(&t, &target, "retry").await;
    wait_for("retry accepted", || t.attempts(&target).count() == 2).await;
    let second = &t.attempts(&target).nth(1).unwrap();
    assert_eq!(second, &first);
    t.wait_for_completed_run(&target, "retry finished").await;
    send_input(&t, &target, "second-input", "second user text").await;
    wait_for("second turn", || t.attempts(&target).count() == 3).await;
    let third = &t.attempts(&target).nth(2).unwrap();
    assert_eq!(third, &vec!["second user text".to_string()]);
}

#[tokio::test]
async fn portable_fork_first_input_after_host_restart_receives_context_once() {
    let t = harness().await;
    let target = t.fork_source("portable-before-restart").await;
    t.host.shutdown().await;
    let restarted = Harness {
        host: t.restart_host().await,
        ..t
    };
    send_input(&restarted, &target, "after-restart-first", "first").await;
    restarted
        .wait_for_turn(&target, "portable first turn")
        .await;
    let inputs = restarted.attempts(&target).next().unwrap();
    assert_eq!(inputs.len(), 2);
    assert!(inputs[0].contains("distinct source history"));
    assert_eq!(inputs[1], "first");
}

#[tokio::test]
async fn native_fork_first_input_survives_source_deletion() {
    let t = harness().await;
    t.native_target("native-delete-target");
    let target = t.fork_source("native-delete-first").await;
    t.host.store().delete(&t.source).unwrap();
    send_input(&t, &target, "native-first-after-delete", "first").await;
    t.wait_for_turn(&target, "native first turn").await;
    let inputs = &t.attempts(&target).next().unwrap();
    assert_eq!(inputs, &vec!["first".to_string()]);
    assert_eq!(t.fake.fork_specs().len(), 1);
    assert!(t.fake.calls().iter().any(|call| {
        matches!(call, FakeCall::Start { thread_id, resume: Some(id), .. }
            if thread_id == &target && id == "native-delete-target")
    }));
}

#[tokio::test]
async fn fork_completed_target_starts_after_actor_restart_without_reading_large_log() {
    let t = harness().await;
    let target = t.fork_source("restart-portable").await;
    send_input(&t, &target, "first-before-restart", "first").await;
    wait_for("first run finished", || {
        t.host.store().card(&target).is_some_and(|card| {
            card.latest_run_outcome == Some(goat2_contracts::LatestRunOutcome::Completed)
        })
    })
    .await;
    t.append_history(&target, 4200);
    t.host.shutdown().await;
    let restarted = Harness {
        host: t.restart_host().await,
        ..t
    };
    send_input(&restarted, &target, "after-restart", "second").await;
    wait_for("second turn after actor restart", || {
        restarted.attempts(&target).count() == 2
    })
    .await;
    let second = &restarted.attempts(&target).nth(1).unwrap();
    assert_eq!(second, &vec!["second".to_string()]);
}

#[tokio::test]
async fn fork_missing_source_fails_and_resend_retries_without_engine_turn() {
    let t = harness().await;
    let target = t.fork_source("missing-history").await;
    t.host.store().delete(&t.source).unwrap();
    send_input(&t, &target, "input", "recover me").await;
    wait_for("source error and resend", || resend(&t, &target).is_some()).await;
    let fold = t.host.store().fold(&target).unwrap();
    assert!(
        fold.held_inputs
            .iter()
            .flat_map(|h| &h.inputs)
            .any(|q| q.text == "recover me")
    );
    let events = t.host.store().read_after(&target, 0).unwrap();
    assert!(events.iter().any(
        |line| matches!(&line.event, LogEvent::RunFinished(f) if f.outcome == RunOutcome::Failed)
    ));
    assert!(t.attempts(&target).next().is_none());
    send_input(&t, &target, "still-held", "also held").await;
    assert_eq!(
        t.host
            .store()
            .read_after(&target, 0)
            .unwrap()
            .iter()
            .filter(|line| matches!(line.event, LogEvent::RunStarted(_)))
            .count(),
        1
    );
    resolve_resend(&t, &target, "resend-missing").await;
    wait_for("second source error", || {
        let lines = t.host.store().read_after(&target, 0).unwrap();
        lines.iter().filter(|line| {
            matches!(&line.event, LogEvent::RunFinished(f) if f.outcome == RunOutcome::Failed)
        }).count() == 2
    })
    .await;
    assert!(resend(&t, &target).is_some());
    assert!(t.attempts(&target).next().is_none());
}

#[tokio::test]
async fn fork_native_hold_queues_source_until_released() {
    let t = harness().await;
    t.native_target("target");
    let hold = t.fake.hold_forks();
    let request = frame(&t.source, "held", None, false);
    let task = t.spawn_fork(request);
    wait_for("native effect entered", || t.fake.fork_specs().len() == 1).await;
    send_input(&t, &t.source, "queued", "after fork").await;
    assert!(t.attempts(&t.source).next().is_none());
    hold.release();
    task.await.unwrap().unwrap();
    t.wait_for_turn(&t.source, "source starts after release")
        .await;
}

#[tokio::test]
async fn fork_native_timeout_releases_source_hold() {
    let t = harness().await;
    let _hold = t.fake.hold_forks();
    let request = frame(&t.source, "timeout", None, false);
    let task = t.spawn_fork(request);
    wait_for("native effect entered", || t.fake.fork_specs().len() == 1).await;
    send_input(&t, &t.source, "queued-timeout", "after timeout").await;
    assert!(t.attempts(&t.source).next().is_none());
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(31)).await;
    let result = tokio::time::timeout(Duration::from_secs(1), task)
        .await
        .expect("fork must answer")
        .unwrap();
    assert_eq!(result.unwrap_err().reason, "unknown_outcome");
    tokio::time::resume();
    t.wait_for_turn(&t.source, "source starts after timeout")
        .await;
}

#[tokio::test]
async fn fork_native_abort_releases_source_hold() {
    let t = harness().await;
    let _hold = t.fake.hold_forks();
    let request = frame(&t.source, "abort", None, false);
    let task = t.spawn_fork(request);
    wait_for("native effect entered", || t.fake.fork_specs().len() == 1).await;
    send_input(&t, &t.source, "queued-abort", "after abort").await;
    assert!(t.attempts(&t.source).next().is_none());
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    t.wait_for_turn(&t.source, "source starts after abort")
        .await;
}

#[tokio::test]
async fn fork_concurrent_same_key_replays_one_native_effect() {
    let t = harness().await;
    t.native_target("concurrent-target");
    let hold = t.fake.hold_forks();
    let request = frame(&t.source, "same-key", None, false);
    let first = t.spawn_fork(request.clone());
    wait_for("first native call", || t.fake.fork_specs().len() == 1).await;
    let second = t.spawn_fork(request);
    assert_eq!(
        t.host
            .command(frame(&t.source, "same-key", Some("different"), false))
            .await
            .unwrap_err()
            .reason,
        "idempotency_conflict"
    );
    hold.release();
    let first_target = first.await.unwrap().unwrap().thread_id;
    let second_target = second.await.unwrap().unwrap().thread_id;
    assert_eq!(first_target, second_target);
    assert_eq!(t.fake.fork_specs().len(), 1);
}

#[tokio::test]
async fn fork_committed_replay_survives_restart_and_source_deletion() {
    let t = harness().await;
    t.native_target("restart-target");
    let title = "private restart title";
    let request = frame(&t.source, "restart-key", Some(title), false);
    let target = t.fork(request.clone()).await;
    let creation_hash = |host: &Host| {
        let lines = host.store().read_after(&target, 0).unwrap();
        let first = lines.first().unwrap();
        assert_eq!(first.seq, 1);
        let LogEvent::ThreadCreated(created) = &first.event else {
            panic!("first event must be thread.created");
        };
        let hash = created.request_hash.as_ref().unwrap();
        assert_eq!(hash.len(), 64);
        assert!(
            hash.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        );
        assert!(!hash.contains(title));
        hash.clone()
    };
    let before_restart = creation_hash(&t.host);
    t.host.store().delete(&t.source).unwrap();
    let Harness {
        host, fake, _dir, ..
    } = t.reopen_from_disk().await;
    assert_eq!(
        host.command(request).await.unwrap().thread_id,
        Some(target.clone())
    );
    assert_eq!(creation_hash(&host), before_restart);
    assert_eq!(fake.fork_specs().len(), 1);
}

#[tokio::test]
async fn fork_historical_native_uses_old_ref_and_turn_without_head_hold() {
    let t = harness().await;
    let mut caps = fork_capabilities();
    caps.threads.can_fork_while_source_running = Some(false);
    t.fake.set_fork_capabilities(caps);
    let newer_ref = codex_ref("newer-source");
    t.host
        .store()
        .append(
            &t.source,
            vec![
                started("newer", 2, Some(newer_ref.clone())),
                accepted("newer", "newer-turn"),
                completed("newer"),
            ],
        )
        .unwrap();
    assert_eq!(t.card(&t.source).engine_ref, Some(newer_ref));
    let target_ref = t.native_target("historical-target");
    let hold = t.fake.hold_forks();
    let request: ClientFrame = serde_json::from_value(serde_json::json!({
        "type":"fork_thread", "reqId":"r", "clientRequestId":"historical-key",
        "threadId":t.source, "runId":"run"
    }))
    .unwrap();
    let task = t.spawn_fork(request);
    wait_for("historical native call", || t.fake.fork_specs().len() == 1).await;
    let spec = &t.fake.fork_specs()[0];
    assert_eq!(spec.source.id, "native-source");
    assert_eq!(spec.source_turn.as_ref().unwrap().id, "turn");
    send_input(&t, &t.source, "historical-followup", "source continues").await;
    t.wait_for_turn(&t.source, "historical fork leaves source unheld")
        .await;
    hold.release();
    let target = task.await.unwrap().unwrap().thread_id.unwrap();
    assert_eq!(t.card(&target).engine_ref, Some(target_ref));
    assert_eq!(t.fake.fork_specs().len(), 1);
}

#[tokio::test]
async fn fork_portable_child_includes_ancestor_and_parent_answer() {
    let t = harness().await;
    let parent = t.fork_source("portable-parent").await;
    send_input(&t, &parent, "parent-input", "distinct parent question").await;
    t.wait_for_completed_run(&parent, "portable parent completed")
        .await;
    let parent_answer = t
        .host
        .store()
        .read_after(&parent, 0)
        .unwrap()
        .into_iter()
        .find_map(|line| match line.event {
            LogEvent::ItemCompleted(item) => match item.item.body {
                goat2_contracts::TurnItemBody::AssistantMessage {
                    phase: Some(goat2_contracts::AssistantMessagePhase::FinalAnswer),
                    text,
                    ..
                } => Some(text),
                _ => None,
            },
            _ => None,
        })
        .expect("parent has a completed answer");
    assert!(parent_answer.contains("distinct parent question"));
    let child = t.fork(frame(&parent, "portable-child", None, false)).await;
    assert!(t.card(&child).engine_ref.is_none());
    send_input(&t, &child, "child-input", "child question").await;
    t.wait_for_turn(&child, "portable child starts").await;
    let inputs = t.attempts(&child).next().unwrap();
    assert_eq!(inputs.len(), 2);
    assert!(
        inputs[0].contains("distinct source history"),
        "{}",
        inputs[0]
    );
    let compact_answer = parent_answer
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    assert!(inputs[0].contains(&compact_answer), "{}", inputs[0]);
    assert_eq!(inputs[1], "child question");
}

#[tokio::test]
async fn fork_in_flight_conflicts_with_refresh_same_key() {
    let t = harness().await;
    t.native_target("shared-key-target");
    let hold = t.fake.hold_forks();
    let request = frame(&t.source, "fork-refresh-key", None, false);
    let task = t.spawn_fork(request);
    wait_for("fork in flight", || t.fake.fork_specs().len() == 1).await;
    let refresh: ClientFrame = serde_json::from_value(serde_json::json!({
        "type":"refresh_providers", "reqId":"refresh", "clientRequestId":"fork-refresh-key"
    }))
    .unwrap();
    assert_eq!(
        t.host.command(refresh).await.unwrap_err().reason,
        "idempotency_conflict"
    );
    hold.release();
    task.await.unwrap().unwrap();
    assert_eq!(t.fake.fork_specs().len(), 1);
}

#[tokio::test]
async fn a_fork_refused_by_a_cleanup_reruns_on_the_same_key() {
    let t = git_harness().await;
    let repo = t._dir.path().join("repo");
    std::fs::write(repo.join("tracked"), "busy capture\n").unwrap();
    let request = t.child_worktree("busy-fork");
    let before = t.host.store().cards().len();
    let started = |t: &Harness| -> usize {
        t.host
            .store()
            .read_after(&t.source, 0)
            .unwrap()
            .iter()
            .filter(|line| matches!(&line.event, LogEvent::ChildStarted(_)))
            .count()
    };
    let cleanup = goat2_host::worktree::lease::try_lease(&repo).unwrap();
    let error = t.host.command(request.clone()).await.unwrap_err();
    assert_eq!(error.reason, "not_available", "{error:?}");
    assert!(error.message.contains("being cleaned up"), "{error:?}");
    assert_eq!(t.host.store().cards().len(), before, "nothing was written");
    assert_eq!(started(&t), 0);
    drop(cleanup);
    let id = t.host.command(request).await.unwrap().thread_id;
    assert!(id.is_some(), "the same key ran again");
    assert_eq!(started(&t), 1, "exactly one child after the retry");
}

#[tokio::test]
async fn fork_from_earlier_turn_slices_history_without_leaking_later_turns() {
    let t = harness().await;
    let mut caps = fork_capabilities();
    caps.threads.can_fork_from_turn = false;
    t.fake.set_fork_capabilities(caps);

    let later_turn = vec![
        started("run-2", 1, Some(codex_ref("native-source"))),
        accepted("run-2", "turn-2"),
        item(
            &t.source,
            "run-2",
            "turn2-user",
            0,
            "2026-01-01T00:01:00Z",
            user_message("turn2-msg", "LATER_TURN_SECRET_SHOULD_NOT_LEAK"),
        ),
        item(
            &t.source,
            "run-2",
            "turn2-asst",
            1,
            "2026-01-01T00:01:01Z",
            goat2_contracts::TurnItemBody::AssistantMessage {
                phase: Some(goat2_contracts::AssistantMessagePhase::FinalAnswer),
                delivery: None,
                message_id: goat2_contracts::MessageId::new("turn2-reply"),
                text: "LATER_ASSISTANT_REPLY_SHOULD_NOT_LEAK".into(),
                attachments: None,
                streaming: false,
            },
        ),
        completed("run-2"),
    ];
    t.host.store().append(&t.source, later_turn).unwrap();

    let request: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "fork_thread",
        "reqId": "r-turn1",
        "clientRequestId": "fork-turn1-portable",
        "threadId": t.source,
        "runId": "run"
    }))
    .unwrap();
    let target = t
        .host
        .command(request)
        .await
        .expect("historical turn fork falls back to portable cleanly")
        .thread_id
        .unwrap();
    assert!(
        t.fake.fork_specs().is_empty(),
        "must choose Portable directly without calling native fork when can_fork_from_turn is false"
    );
    let card = t.card(&target);
    assert!(card.engine_ref.is_none());
    let forked_from = card.forked_from.expect("forked_from lineage set");
    assert_eq!(forked_from.thread_id, t.source);
    assert_eq!(forked_from.run_id, Some(RunId::new("run")));

    send_input(&t, &target, "fork-turn1-input", "explore alternative").await;
    t.wait_for_turn(&target, "forked thread first turn").await;
    let inputs = t.attempts(&target).next().unwrap();
    assert_eq!(inputs.len(), 2);
    assert!(
        inputs[0].contains("distinct source history"),
        "turn 1 history must be present: {}",
        inputs[0]
    );
    assert!(
        !inputs[0].contains("LATER_TURN_SECRET_SHOULD_NOT_LEAK"),
        "turn 2 user message leaked into turn 1 fork: {}",
        inputs[0]
    );
    assert!(
        !inputs[0].contains("LATER_ASSISTANT_REPLY_SHOULD_NOT_LEAK"),
        "turn 2 assistant reply leaked into turn 1 fork: {}",
        inputs[0]
    );
    assert_eq!(inputs[1], "explore alternative");
}

#[tokio::test]
async fn fork_from_earlier_turn_succeeds_while_latest_turn_failed_or_worktree_falls_back_when_cwd_unhonored()
 {
    let t = git_harness().await;
    let mut caps = fork_capabilities();
    caps.threads.fork_honors_target_cwd = None;
    t.fake.set_fork_capabilities(caps);

    t.host
        .store()
        .append(
            &t.source,
            vec![
                started("run-failed", 1, None),
                LogEvent::RunFinished(RunFinished {
                    run_id: RunId::new("run-failed"),
                    outcome: RunOutcome::Failed,
                    stopped_by: None,
                    reason: Some("boom".into()),
                    token_usage: None,
                    model_unavailable: None,
                }),
            ],
        )
        .unwrap();

    let request: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "fork_thread",
        "reqId": "r-wt-turn1",
        "clientRequestId": "fork-turn1-worktree-claude",
        "threadId": t.source,
        "runId": "run",
        "worktree": {"includeUncommitted": false}
    }))
    .unwrap();
    let target = t
        .host
        .command(request)
        .await
        .expect("historical turn worktree fork succeeds")
        .thread_id
        .unwrap();
    assert!(
        t.fake.fork_specs().is_empty(),
        "must not invoke native fork when worktree changes cwd and fork_honors_target_cwd != Some(true)"
    );
    let card = t.card(&target);
    assert!(card.engine_ref.is_none());
    assert_eq!(card.forked_from.unwrap().run_id, Some(RunId::new("run")));
    assert!(card.workspace.is_some());
}
