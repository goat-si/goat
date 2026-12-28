//! Host thread actions end to end on the fake engine: settle / unsettle, snooze and its wake,
//! the auto-settle sweep, and all of it across a host restart.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_mcp_dispatch::HostMcp as _;
use goat2_host_testkit as _;

#[path = "thread_actions/move_project.rs"]
mod move_project;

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
    full_log_reads: Reads,
    /// Pages read with `read_page_cursor` (the startup dedupe); plain `read_page` is not counted.
    cursor_page_reads: Reads,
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
    full_log_reads: Reads,
    cursor_page_reads: Reads,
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
    fn restore_from_staged_dir(
        &self,
        id: &ThreadId,
        staged_dir: &std::path::Path,
    ) -> StoreResult<ThreadCard> {
        self.inner.restore_from_staged_dir(id, staged_dir)
    }
    fn with_thread_write_gate(
        &self,
        id: &ThreadId,
        write: &mut dyn FnMut(&std::path::Path),
    ) -> StoreResult<()> {
        self.inner.with_thread_write_gate(id, write)
    }
    fn write_refusal(&self) -> Option<String> {
        self.inner.write_refusal()
    }
    fn append(&self, id: &ThreadId, events: Vec<LogEvent>) -> StoreResult<Appended> {
        if events
            .iter()
            .any(|e| matches!(e, LogEvent::ThreadChanged(c) if c.workspace.is_some()))
        {
            let hook = self.before_append_if.lock().unwrap().take();
            if let Some(hook) = hook {
                hook(&self.inner, id);
            }
        }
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
        // The same "write committed, not yet broadcast" hook as append_if: auto-settle commits
        // via append_decided_with_pr_state -> store.append_decided while holding publish_order(id).
        let hook = self.after_append_if.lock().unwrap().take();
        if let Some(hook) = hook {
            hook(&self.inner, id);
        }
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
        if after == 0 {
            *self
                .full_log_reads
                .lock()
                .unwrap()
                .entry(id.clone())
                .or_default() += 1;
        }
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
    fn read_page_cursor(
        &self,
        id: &ThreadId,
        before: u64,
        limit: usize,
    ) -> StoreResult<(Vec<LogLine>, bool, Option<u64>)> {
        self.read(id);
        *self
            .cursor_page_reads
            .lock()
            .unwrap()
            .entry(id.clone())
            .or_default() += 1;
        self.inner.read_page_cursor(id, before, limit)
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

#[tokio::test]
async fn git_branch_record_does_not_undo_a_concurrent_workspace_rebind() {
    let data = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let out = goat2_host_testkit::git()
            .current_dir(repo.path())
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&["init", "-b", "main"]);
    git(&[
        "-c",
        "user.name=Test",
        "-c",
        "user.email=test@example.invalid",
        "commit",
        "--allow-empty",
        "-m",
        "init",
    ]);
    git(&["branch", "feature"]);
    let t = open(data.path(), 1, None).await;
    let id = start_thread(&t, "branch-rebind", None).await;
    let workspace: goat2_contracts::ThreadWorkspace = serde_json::from_value(serde_json::json!({
        "mode":"local", "root":repo.path(), "worktreePath":null, "branch":"main", "baseRef":null, "managed":false, "preparation":null
    })).unwrap();
    t.host
        .append(
            &id,
            vec![goat2_host::worktree::wiring::workspace_changed(
                workspace.clone(),
            )],
        )
        .unwrap();
    let mut rebound = workspace;
    rebound.worktree_path = Some(other.path().to_string_lossy().into_owned());
    rebound.branch = Some("other".into());
    let expected = rebound.clone();
    *t.before_append_if.lock().unwrap() = Some(Box::new(move |store, id| {
        store
            .append(
                id,
                vec![goat2_host::worktree::wiring::workspace_changed(rebound)],
            )
            .unwrap();
    }));
    let frame = frame(
        "git_checkout_branch",
        "branch-race",
        &id,
        serde_json::json!({"cwd":repo.path(), "branch":"feature"}),
    );
    t.host.command(frame).await.unwrap();
    assert!(t.before_append_if.lock().unwrap().is_none());
    assert_eq!(card(&t, &id).workspace, Some(expected));
    t.host.shutdown().await;
}

/// The person's public delete_thread command (not Host::delete_thread).
async fn public_delete(t: &T, key: &str, id: &ThreadId) -> goat2_host::api::CommandReply {
    t.host
        .command(frame("delete_thread", key, id, serde_json::json!({})))
        .await
}

#[tokio::test]
async fn public_delete_refuses_a_thread_that_is_still_starting() {
    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    t.fake.hold_starts(true);
    let id = start_thread(&t, "busy-delete", Some("go")).await;
    eventually("the engine is starting", || t.fake.starts_in_flight() == 1).await;
    let refused = public_delete(&t, "busy-del", &id).await.unwrap_err();
    assert_eq!(refused.reason, "not_allowed", "{refused:?}");
    assert!(refused.message.contains("Stop"), "{}", refused.message);
    assert!(t.host.store().card(&id).is_some(), "a busy thread stays");
    assert_eq!(
        t.fake.starts_in_flight(),
        1,
        "public delete must not stop the start"
    );
    t.host.shutdown().await;
}

#[tokio::test]
async fn public_delete_refuses_running_then_accepts_finished_and_idle() {
    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    let idle = start_thread(&t, "delete-idle", None).await;
    public_delete(&t, "delete-idle-key", &idle).await.unwrap();
    assert!(t.host.store().card(&idle).is_none());

    let id = start_thread(&t, "delete-running", Some("go")).await;
    eventually("turn running", || t.fake.active_turn(&id).is_some()).await;
    let refused = public_delete(&t, "delete-running-key", &id)
        .await
        .unwrap_err();
    assert_eq!(refused.reason, "not_allowed");
    assert!(t.fake.active_turn(&id).is_some());
    assert!(t.fake.finish_turn(&id, "done"));
    eventually("run settled", || {
        t.host.runtime_of(&id).is_some_and(|r| !r.busy)
    })
    .await;
    public_delete(&t, "delete-running-key", &id).await.unwrap();
    assert!(t.host.store().card(&id).is_none());
    t.host.shutdown().await;
}

#[tokio::test]
async fn public_delete_refuses_poisoned_child_reservations() {
    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    let id = start_thread(&t, "delete-poisoned-reservation", None).await;
    let host = t.host.clone();
    assert!(
        std::thread::spawn(move || {
            let _guard = host.child_reservations_table().lock().unwrap();
            panic!("poison child reservations for test");
        })
        .join()
        .is_err()
    );

    let refused = public_delete(&t, "delete-poisoned", &id).await.unwrap_err();
    assert_eq!(refused.reason, "internal");
    assert_eq!(refused.message, "child reservations lock is poisoned");
    assert!(t.host.store().card(&id).is_some());
    assert!(t.host.child_reservations_table().is_poisoned());
    t.host.shutdown().await;
}

#[tokio::test]
async fn public_delete_cleans_own_sentinel_when_reservations_poisoned_during_delete() {
    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    let id = start_thread(&t, "delete-poisoned-on-drop", None).await;
    let other = ThreadId::from("other-reservation");
    let other_for_hook = other.clone();
    let host = t.host.clone();
    *t.before_delete.lock().unwrap() = Some(Box::new(move |_, _| {
        let host = host.clone();
        let other = other_for_hook.clone();
        assert!(
            std::thread::spawn(move || {
                let mut reservations = host.child_reservations_table().lock().unwrap();
                reservations.insert(other, 1);
                panic!("poison child reservations during delete");
            })
            .join()
            .is_err()
        );
    }));

    public_delete(&t, "delete-poisoned-on-drop-request", &id)
        .await
        .unwrap();
    assert!(t.host.store().card(&id).is_none());
    {
        let poisoned = t.host.child_reservations_table().lock().unwrap_err();
        let reservations = poisoned.into_inner();
        assert!(!reservations.contains_key(&id));
        assert_eq!(reservations.get(&other), Some(&1));
    }
    assert!(t.host.child_reservations_table().is_poisoned());
    t.host.shutdown().await;
}

#[tokio::test]
async fn public_delete_serializes_with_child_reservations() {
    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    let id = start_thread(&t, "delete-reservation", None).await;
    let reservation = t.host.reserve_child(&id).unwrap();
    let refused = public_delete(&t, "delete-reserved", &id).await.unwrap_err();
    assert_eq!(refused.reason, "not_allowed");
    assert!(t.host.store().card(&id).is_some());
    drop(reservation);
    let host = t.host.clone();
    let observed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let seen = observed.clone();
    *t.before_delete.lock().unwrap() = Some(Box::new(move |_, parent| {
        assert!(
            host.reserve_child(parent).is_none(),
            "delete must fence new reservations"
        );
        seen.store(true, std::sync::atomic::Ordering::SeqCst);
    }));
    public_delete(&t, "delete-reserved", &id).await.unwrap();
    assert!(observed.load(std::sync::atomic::Ordering::SeqCst));
    assert!(t.host.reserve_child(&id).is_none());
    t.host.shutdown().await;
}

#[tokio::test]
async fn public_delete_refuses_a_linked_child_before_and_after_stop() {
    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 2, None).await;
    let parent = start_thread(&t, "parent-delete", None).await;
    let child = t
        .host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "r-child-delete".into(),
            client_request_id: "child-delete".into(),
            kind: ThreadKind::Worker,
            title: Some("child".into()),
            bot_id: None,
            parent: Some(parent.clone()),
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "test-model".into(),
                options: None,
            }),
            runtime_mode: None,
            cwd: Some("/tmp".into()),
            text: Some("go".into()),
            mode: None,
            side_chat_of: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();
    eventually("child running", || t.fake.active_turn(&child).is_some()).await;
    assert_eq!(
        public_delete(&t, "parent-busy-child", &parent)
            .await
            .unwrap_err()
            .reason,
        "not_allowed"
    );
    t.host
        .command(frame(
            "stop_thread",
            "stop-parent",
            &parent,
            serde_json::json!({}),
        ))
        .await
        .unwrap();
    assert!(t.fake.active_turn(&child).is_some());
    assert_eq!(
        public_delete(&t, "parent-stopped-child-running", &parent)
            .await
            .unwrap_err()
            .reason,
        "not_allowed"
    );
    t.host
        .command(frame(
            "stop_thread",
            "stop-child",
            &child,
            serde_json::json!({}),
        ))
        .await
        .unwrap();
    eventually("child idle", || {
        t.host.runtime_of(&child).is_some_and(|r| !r.busy)
    })
    .await;
    assert_eq!(
        public_delete(&t, "parent-idle-child", &parent)
            .await
            .unwrap_err()
            .reason,
        "not_allowed"
    );
    public_delete(&t, "remove-child", &child).await.unwrap();
    public_delete(&t, "remove-parent", &parent).await.unwrap();
    t.host.shutdown().await;
}

#[tokio::test]
async fn public_delete_accepts_failed_preparation_with_queued_input() {
    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    let id = start_thread(&t, "delete-failed-setup", None).await;
    let workspace = serde_json::from_value(serde_json::json!({
        "mode":"local", "root":dir.path(), "worktreePath":null,
        "branch":null, "baseRef":null, "managed":false, "preparation":"failed"
    }))
    .unwrap();
    t.host
        .store()
        .append(
            &id,
            vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                workspace: Some(Some(workspace)),
                ..Default::default()
            }))],
        )
        .unwrap();
    send_text(&t, &id, "failed-input").await;
    assert!(!t.host.store().fold(&id).unwrap().queued_inputs.is_empty());
    public_delete(&t, "delete-failed", &id).await.unwrap();
    assert!(t.host.store().card(&id).is_none());
    t.host.shutdown().await;
}

#[tokio::test]
async fn public_delete_refuses_local_launch_even_without_parent_link() {
    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 2, None).await;
    let parent = start_thread(&t, "launch-owner", None).await;
    let lineage = goat2_contracts::LaunchLineage {
        kind: goat2_contracts::LaunchLineageKind::Launch,
        thread_id: goat2_contracts::ProjectText::parse(parent.as_str()).unwrap(),
        environment_id: None,
        environment_label: None,
        thread_title: None,
        via: Some(goat2_contracts::LaunchLineageVia::ThreadLaunch),
        work_kind: None,
        run_id: None,
    };
    let child = ThreadId::new("launch-child");
    let source = card(&t, &parent);
    t.host
        .store()
        .create(
            &child,
            ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::User,
                title: "launch-child".into(),
                project_id: None,
                bot_id: None,
                parent: None,
                launched_by: Some(lineage),
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: None,
                client_request_id: None,
                request_hash: None,
                engine: source.engine,
                follow_up_mode: source.follow_up_mode,
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();
    send_text(&t, &child, "launch-input").await;
    eventually("launch running", || t.fake.active_turn(&child).is_some()).await;
    assert_eq!(
        public_delete(&t, "launch-owner-busy", &parent)
            .await
            .unwrap_err()
            .reason,
        "not_allowed"
    );
    assert!(t.fake.finish_turn(&child, "done"));
    eventually("launch idle", || {
        t.host.runtime_of(&child).is_some_and(|r| !r.busy)
    })
    .await;
    assert_eq!(
        public_delete(&t, "launch-owner-idle", &parent)
            .await
            .unwrap_err()
            .reason,
        "not_allowed"
    );
    public_delete(&t, "delete-launch-child", &child)
        .await
        .unwrap();
    public_delete(&t, "delete-launch-owner", &parent)
        .await
        .unwrap();
    t.host.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn git_branch_record_refuses_a_retargeted_symlink() {
    use std::os::unix::fs::symlink;
    let data = tempfile::tempdir().unwrap();
    let fixtures = tempfile::tempdir().unwrap();
    let repo_a = fixtures.path().join("repo-a");
    let repo_b = fixtures.path().join("repo-b");
    for repo in [&repo_a, &repo_b] {
        std::fs::create_dir_all(repo.join("sub")).unwrap();
        let git = |args: &[&str]| {
            let out = goat2_host_testkit::git()
                .current_dir(repo)
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        git(&["init", "-b", "main"]);
        git(&[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "--allow-empty",
            "-m",
            "init",
        ]);
        git(&["branch", "feature"]);
    }
    let alias = fixtures.path().join("alias");
    symlink(&repo_a, &alias).unwrap();
    let cwd = alias.join("sub");
    let t = open(data.path(), 1, None).await;
    let id = start_thread(&t, "symlink-rebind", None).await;
    let workspace: goat2_contracts::ThreadWorkspace = serde_json::from_value(serde_json::json!({
        "mode":"local", "root":cwd, "worktreePath":null, "branch":"main", "baseRef":null, "managed":false, "preparation":null
    })).unwrap();
    t.host
        .append(
            &id,
            vec![goat2_host::worktree::wiring::workspace_changed(
                workspace.clone(),
            )],
        )
        .unwrap();
    let before = t.host.store().last_seq(&id).unwrap();
    let new_link = fixtures.path().join("replacement");
    *t.before_append_if.lock().unwrap() = Some(Box::new(move |_, _| {
        symlink(&repo_b, &new_link).unwrap();
        std::fs::rename(&new_link, &alias).unwrap();
    }));
    let checkout = frame(
        "git_checkout_branch",
        "symlink-checkout",
        &id,
        serde_json::json!({"cwd":cwd, "branch":"feature"}),
    );
    t.host.command(checkout).await.unwrap();
    assert!(t.before_append_if.lock().unwrap().is_none());
    assert_eq!(card(&t, &id).workspace, Some(workspace));
    assert_eq!(t.host.store().last_seq(&id), Some(before));
    t.host.shutdown().await;
}

#[tokio::test]
async fn concurrent_checkout_holds_repo_lock_until_card_recorded() {
    let data = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let out = goat2_host_testkit::git()
            .current_dir(repo.path())
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&["init", "-b", "main"]);
    git(&[
        "-c",
        "user.name=Test",
        "-c",
        "user.email=test@example.invalid",
        "commit",
        "--allow-empty",
        "-m",
        "init",
    ]);
    git(&["branch", "first"]);
    git(&["branch", "second"]);
    let t = open(data.path(), 1, None).await;
    let id = start_thread(&t, "checkout-race", None).await;
    let workspace: goat2_contracts::ThreadWorkspace = serde_json::from_value(serde_json::json!({
        "mode":"local", "root":repo.path(), "worktreePath":null, "branch":"main", "baseRef":null, "managed":false, "preparation":null
    })).unwrap();
    t.host
        .append(
            &id,
            vec![goat2_host::worktree::wiring::workspace_changed(workspace)],
        )
        .unwrap();
    let lock = t
        .host
        .forge()
        .git_repository_lock(repo.path())
        .await
        .unwrap()
        .unwrap();
    let (send, recv) = tokio::sync::oneshot::channel();
    let second_host = t.host.clone();
    let second_frame = frame(
        "git_checkout_branch",
        "second-checkout",
        &id,
        serde_json::json!({"cwd":repo.path(), "branch":"second"}),
    );
    let second = tokio::spawn(async move {
        recv.await.unwrap();
        second_host.command(second_frame).await
    });
    *t.before_append_if.lock().unwrap() = Some(Box::new(move |_, _| {
        assert!(
            lock.try_lock().is_err(),
            "repository lock released before card append"
        );
        send.send(()).unwrap();
    }));
    let first = frame(
        "git_checkout_branch",
        "first-checkout",
        &id,
        serde_json::json!({"cwd":repo.path(), "branch":"first"}),
    );
    t.host.command(first).await.unwrap();
    second.await.unwrap().unwrap();
    assert_eq!(
        card(&t, &id).workspace.unwrap().branch.as_deref(),
        Some("second")
    );
    let output = goat2_host_testkit::git()
        .current_dir(repo.path())
        .args(["branch", "--show-current"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "second");
    t.host.shutdown().await;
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

fn prepare(
    path: &std::path::Path,
    generation: u64,
    auto_settle_after: Option<Duration>,
) -> (T, Vec<ThreadId>) {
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
    let full_log_reads: Reads = Arc::default();
    let cursor_page_reads: Reads = Arc::default();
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
            full_log_reads: full_log_reads.clone(),
            cursor_page_reads: cursor_page_reads.clone(),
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
    (
        T {
            host,
            fake,
            body_reads,
            full_log_reads,
            cursor_page_reads,
            before_append_if,
            after_append_if,
            after_create,
            batches,
            fail_run_lookup,
            fail_append_if,
            before_delete,
            fail_delete,
        },
        settled,
    )
}

async fn open(path: &std::path::Path, generation: u64, auto_settle_after: Option<Duration>) -> T {
    let (t, settled) = prepare(path, generation, auto_settle_after);
    t.host.start(&settled).await.unwrap();
    t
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
            additional_workspace_roots: None,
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
        capability_ceiling: None,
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
        bot_work_kind: None,
        google_workspace_connectors: None,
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
                let updated = parse_ms(&card(&t, &quiet).updated_at).unwrap();
                eventually("quiet thread becomes eligible", || now_ms() > updated).await;
                (snoozed, settled, quiet, wake)
            })
        }),
    );
    let ids = [snoozed.clone(), settled.clone(), quiet.clone()];
    // Generation 2: the startup sweep settles the quiet thread and leaves the snoozed one (a
    // snoozed thread is never a candidate) and the settled one as they were.
    let (snoozed_card, settled_card, quiet_card, every_card, started, probe) = generation(
        &path,
        2,
        Some(Duration::ZERO),
        Box::new(move |t: T| {
            Box::pin(async move {
                let started = now_ms();
                // Startup dedupe reads one bounded tail page of each changed thread and never a
                // whole log. Attention may concurrently page unread history, which is a separate
                // store operation.
                assert_eq!(
                    *t.full_log_reads.lock().unwrap(),
                    std::collections::HashMap::new(),
                );
                assert_eq!(
                    *t.cursor_page_reads.lock().unwrap(),
                    std::collections::HashMap::from([(snoozed.clone(), 1), (settled.clone(), 1)]),
                );
                eventually("startup sweep", || {
                    card(&t, &quiet).settled_override == Some(SettledOverride::Settled)
                })
                .await;
                assert_eq!(t.host.sweep_auto_settle().await, 0);
                let every_card: Vec<ThreadId> =
                    t.host.store().cards().into_iter().map(|c| c.id).collect();
                let cards = (card(&t, &snoozed), card(&t, &settled), card(&t, &quiet));
                // Leave a quiet candidate for an isolated sweep on the reopened store.
                let probe = start_thread(&t, "sweep-read-probe", None).await;
                let updated = parse_ms(&card(&t, &probe).updated_at).unwrap();
                eventually("probe becomes quiet", || now_ms() > updated).await;
                (cards.0, cards.1, cards.2, every_card, started, probe)
            })
        }),
    );
    assert_eq!(snoozed_card.snoozed_until, Some(format_ms(wake)));
    assert!(effective_snoozed(&snoozed_card, now_ms()));
    assert_eq!(snoozed_card.settled_override, None);
    assert!(ids.iter().all(|id| every_card.contains(id)));
    assert_eq!(
        settled_card.settled_override,
        Some(SettledOverride::Settled)
    );
    assert_eq!(quiet_card.settled_override, Some(SettledOverride::Settled));
    // v1 settles at the start of the quiet time, before this host even started.
    assert!(parse_ms(quiet_card.settled_at.as_deref().unwrap()).unwrap() < started);

    // A host opened without starting its background tasks isolates the sweep from startup and
    // client readers. It runs the same sweep and settles a real persisted candidate.
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let (t, _) = prepare(&path, 3, None);
        let before = t.body_reads.lock().unwrap().clone();
        assert_eq!(t.host.sweep_auto_settle_after(Duration::ZERO).await, 1);
        assert_eq!(
            card(&t, &probe).settled_override,
            Some(SettledOverride::Settled)
        );
        assert_eq!(
            *t.body_reads.lock().unwrap(),
            before,
            "sweep read a thread log"
        );
        t.host.shutdown().await;
    });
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
                        machine: None,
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
async fn an_actor_write_racing_the_sweeps_broadcast_reaches_live_subscribers_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    let id = start_thread(&t, "actor-order", None).await;
    tokio::time::sleep(Duration::from_millis(5)).await;
    let (mut live, _) = t.host.watch_thread(&id);
    let done = Arc::default();
    // Right after append_decided_with_pr_state committed the settle, before it was broadcast,
    // an actor-routed snooze races it outside command_lock.
    *t.after_append_if.lock().unwrap() =
        Some(race_write(&t.host, &id, "order-snooze", &done, true));
    assert_eq!(t.host.sweep_auto_settle_after(Duration::ZERO).await, 1);
    let seqs = live_seqs(&mut live, 2).await;
    let worker = done.lock().unwrap().take().expect("the hook ran");
    assert!(worker.join().unwrap(), "the snooze succeeded");
    assert_eq!(seqs, vec![2, 3], "live lines out of order: {seqs:?}");
    let after = card(&t, &id);
    assert!(after.snoozed_until.is_some());
    assert_eq!(after.settled_override, Some(SettledOverride::Settled));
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
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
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
    serde_json::to_value(t.host.mcp().thread_organize(who, organize_input(v)).await).unwrap()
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
                expected_pool_owner: None,
                model_override: None,
                quoted_message: None,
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
                trigger: None,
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
    assert_eq!(
        t.host.serve_card((*woke).clone()).woke_at.as_deref(),
        Some(until.as_str())
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(wake_writes(&t, &id, &until), 1, "one wake write");
}

#[tokio::test]
async fn timer_wake_woke_at_persists_through_restart_clears_on_mark_read_and_skips_manual_unsnooze()
{
    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    let id_dismissed = start_thread(&t, "timer-dismissed", None).await;
    let id_kept = start_thread(&t, "timer-kept", None).await;
    let id_manual = start_thread(&t, "manual-unsnooze", None).await;

    // 1. Timer wakes both `id_dismissed` and `id_kept` (both have unread = false).
    let until_dismissed = snooze_for(&t, &id_dismissed, 200).await;
    let until_kept = snooze_for(&t, &id_kept, 200).await;
    eventually("dismissed candidate timer-woken", || {
        let c = t.host.serve_card(card(&t, &id_dismissed));
        c.snoozed_until.is_none() && c.woke_at.as_deref() == Some(until_dismissed.as_str())
    })
    .await;
    eventually("kept candidate timer-woken", || {
        let c = t.host.serve_card(card(&t, &id_kept));
        c.snoozed_until.is_none() && c.woke_at.as_deref() == Some(until_kept.as_str())
    })
    .await;
    assert!(!t.host.serve_card(card(&t, &id_dismissed)).unread);

    // 2. Manual unsnooze sets last_snooze_wake_at for auto-settle math, never woke_at.
    let _ = snooze_for(&t, &id_manual, 60_000).await;
    t.host
        .organize(&id_manual, OrganizeOp::Unsnooze)
        .await
        .unwrap();
    let manual_served = t.host.serve_card(card(&t, &id_manual));
    assert!(manual_served.last_snooze_wake_at.is_some());
    assert_eq!(manual_served.woke_at, None);

    // 3. Second subscriber observes `mark_read` clearing `woke_at` on `id_dismissed`.
    let mut second_client_rx = t.host.watch_cards();
    let seq_dismissed = card(&t, &id_dismissed).applied_seq;
    t.host
        .command(ClientFrame::MarkRead {
            machine: None,
            req_id: "mr-1".into(),
            client_request_id: "mr-1".into(),
            thread_id: id_dismissed.clone(),
            seq: seq_dismissed,
            attended: None,
        })
        .await
        .unwrap();
    let refreshed = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Ok(goat2_host::api::CardUpdate::Refreshed(c)) = second_client_rx.recv().await
                && c.id == id_dismissed
            {
                return c;
            }
        }
    })
    .await
    .expect("second subscriber received mark_read refresh");
    assert_eq!(refreshed.woke_at, None);
    assert_eq!(t.host.serve_card(card(&t, &id_dismissed)).woke_at, None);
    assert_eq!(
        t.host.serve_card(card(&t, &id_kept)).woke_at.as_deref(),
        Some(until_kept.as_str())
    );

    // 4. Host restart preserves dismissed wake (`None`), undismissed timer wake (`Some`), and
    //    manual unsnooze (`None`).
    t.host.shutdown().await;
    drop(t);
    let t2 = open(dir.path(), 1, None).await;
    assert_eq!(t2.host.serve_card(card(&t2, &id_dismissed)).woke_at, None);
    assert_eq!(
        t2.host.serve_card(card(&t2, &id_kept)).woke_at.as_deref(),
        Some(until_kept.as_str())
    );
    let manual_after_restart = t2.host.serve_card(card(&t2, &id_manual));
    assert!(manual_after_restart.last_snooze_wake_at.is_some());
    assert_eq!(manual_after_restart.woke_at, None);

    // 5. Re-snoozing `id_dismissed` and letting the new timer expire sets `woke_at` again,
    //    and a human reply clears it.
    let until_second = snooze_for(&t2, &id_dismissed, 200).await;
    eventually("second timer wake surfaces woke_at again", || {
        let c = t2.host.serve_card(card(&t2, &id_dismissed));
        c.snoozed_until.is_none() && c.woke_at.as_deref() == Some(until_second.as_str())
    })
    .await;
    t2.host
        .command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "si-1".into(),
            client_request_id: "si-1".into(),
            thread_id: id_dismissed.clone(),
            text: "ack by reply".into(),
            mode: goat2_contracts::InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap();
    assert_eq!(t2.host.serve_card(card(&t2, &id_dismissed)).woke_at, None);
    t2.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn settled_then_snoozed_wakes_active_pin_clears_wake_and_expired_mark_read_race_wins() {
    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    let id_settled = start_thread(&t, "settled-snooze", None).await;
    let id_race = start_thread(&t, "race-read", None).await;

    // 1. Settle a thread, then snooze it: when the timer fires, the wake supersedes the earlier
    //    settlement (activating the thread) and persists immediately to ui-state.json on disk.
    t.host
        .organize(
            &id_settled,
            OrganizeOp::Settle {
                settled_at: None,
                expected_latest_run_id: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        card(&t, &id_settled).settled_override,
        Some(SettledOverride::Settled)
    );
    let until_settled = snooze_for(&t, &id_settled, 200).await;
    eventually("settled-then-snoozed wakes active with woke_at", || {
        let c = t.host.serve_card(card(&t, &id_settled));
        c.snoozed_until.is_none()
            && c.settled_at.is_none()
            && c.settled_override == Some(SettledOverride::Active)
            && c.woke_at.as_deref() == Some(until_settled.as_str())
    })
    .await;
    // Immediately durable on disk without waiting for shutdown (`append_timer_wake` flushes right
    // after releasing `publish_order`, so allow the small cross-thread hop to finish writing).
    eventually("ui-state.json flushed immediately after timer wake", || {
        let Ok(bytes) = std::fs::read(dir.path().join("ui-state.json")) else {
            return false;
        };
        let Ok(ui_state) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
            return false;
        };
        ui_state["snoozeWake"][id_settled.as_str()]["at"].as_str() == Some(until_settled.as_str())
    })
    .await;

    // 2. Deterministic expired-snooze mark_read interleaving: mark_read runs after begin_timer_wake
    //    and before store.append_if commits; the acknowledgement wins and woke_at stays None.
    //    Append a non-human notification first so unread=true lets the hook observe mark_read
    //    completing attention::mark_read before publish_refreshed blocks on publish_order.
    t.host
        .store()
        .append(
            &id_race,
            vec![LogEvent::UserNotified(goat2_contracts::UserNotified {
                work: None,
                stall: None,
                webhook: None,
                run_id: None,
                kind: goat2_contracts::NotifyKind::Result,
                text: "ready".into(),
                source: None,
            })],
        )
        .unwrap();
    assert!(t.host.serve_card(card(&t, &id_race)).unread);
    let until_race = snooze_for(&t, &id_race, 200).await;
    let race_host = t.host.clone();
    let race_id = id_race.clone();
    let race_seq = card(&t, &id_race).applied_seq;
    let race_handle = tokio::runtime::Handle::current();
    let mark_read_task = std::sync::Arc::new(std::sync::Mutex::new(None));
    let mark_read_task_hook = mark_read_task.clone();
    let hook_observed_mark_read = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let hook_observed_mark_read_cb = hook_observed_mark_read.clone();
    *t.before_append_if.lock().unwrap() =
        Some(Box::new(move |_inner: &LaneAStore, hook_id: &ThreadId| {
            if *hook_id != race_id {
                return;
            }
            let h = race_host.clone();
            let tid = race_id.clone();
            // Spawn from outside the Tokio worker so the task enters the global queue instead of
            // this blocked worker's unstealable LIFO slot.
            let rh = race_handle.clone();
            let task = std::thread::spawn(move || {
                rh.spawn(async move {
                    h.command(ClientFrame::MarkRead {
                        machine: None,
                        req_id: "mr-race".into(),
                        client_request_id: "mr-race".into(),
                        thread_id: tid,
                        seq: race_seq,
                        attended: None,
                    })
                    .await
                    .unwrap();
                })
            })
            .join()
            .unwrap();
            *mark_read_task_hook.lock().unwrap() = Some(task);
            // Wait deterministically until attention::mark_read has executed (clearing unread)
            // before allowing store.append_if to commit.
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while std::time::Instant::now() < deadline {
                if let Some(c) = race_host.store().card(&race_id)
                    && !race_host.serve_card(c).unread
                {
                    hook_observed_mark_read_cb.store(true, std::sync::atomic::Ordering::SeqCst);
                    break;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        }));
    eventually("raced wake retired snooze", || {
        card(&t, &id_race).snoozed_until.is_none()
            && card(&t, &id_race).last_snooze_wake_at.as_deref() == Some(until_race.as_str())
    })
    .await;
    assert!(
        hook_observed_mark_read.load(std::sync::atomic::Ordering::SeqCst),
        "mark_read must complete before store.append_if commits to exercise the race"
    );
    let task = mark_read_task.lock().unwrap().take();
    if let Some(task) = task {
        task.await.unwrap();
    }
    assert_eq!(t.host.serve_card(card(&t, &id_race)).woke_at, None);

    // 3. Restart preserves settled-then-snoozed active wake and raced dismissal; pinning then
    //    unpinning clears wake permanently so unpin never resurrects old Woke.
    t.host.shutdown().await;
    drop(t);
    let t2 = open(dir.path(), 1, None).await;
    let restarted = t2.host.serve_card(card(&t2, &id_settled));
    assert_eq!(restarted.settled_override, Some(SettledOverride::Active));
    assert_eq!(restarted.woke_at.as_deref(), Some(until_settled.as_str()));
    assert_eq!(t2.host.serve_card(card(&t2, &id_race)).woke_at, None);

    t2.host
        .command(
            serde_json::from_value(serde_json::json!({
                "type": "pin_thread",
                "reqId": "r-pin",
                "clientRequestId": "pin-wake-clear",
                "threadId": id_settled,
            }))
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(t2.host.serve_card(card(&t2, &id_settled)).woke_at, None);
    t2.host
        .command(
            serde_json::from_value(serde_json::json!({
                "type": "unpin_thread",
                "reqId": "r-unpin",
                "clientRequestId": "unpin-wake-clear",
                "threadId": id_settled,
            }))
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(t2.host.serve_card(card(&t2, &id_settled)).woke_at, None);
    t2.host.shutdown().await;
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
            machine: None,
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
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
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
    // the host's start record kept, host shutdown waited its full budget). Hold the start
    // explicitly and assert the host's admitted start record settles instead of timing all of
    // Host::shutdown() against a 1 s wall-clock bound under load.
    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    t.fake.hold_starts(true);
    let id = start_thread(&t, "starting", Some("go")).await;
    eventually("the engine is starting", || t.fake.starts_in_flight() == 1).await;
    assert_eq!(
        t.host.admitted_starts(),
        1,
        "the host recorded the start in flight"
    );
    assert!(!running(&t, &id), "still starting");
    t.host.delete_thread(&id).await.unwrap();
    assert!(t.host.store().card(&id).is_none());
    t.fake.hold_starts(false);
    // The start answers after the delete: its engine is shut down, its start record is settled,
    // and it is never left running.
    eventually("the late start was shut down", || shut_down(&t, &id)).await;
    eventually("no start record left open on the host", || {
        t.host.admitted_starts() == 0
    })
    .await;
    assert_eq!(t.fake.starts_in_flight(), 0, "no start still in flight");
    assert!(
        !running(&t, &id),
        "deleted thread never became a running session"
    );
    t.host.shutdown().await;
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
                    expected_pool_owner: None,
                    model_override: None,
                    quoted_message: None,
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
                        expected_pool_owner: None,
                        model_override: None,
                        quoted_message: None,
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
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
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
    std::fs::write(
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
            additional_workspace_roots: None,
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

#[tokio::test]
async fn delete_thread_frame_returns_receipt_and_restore_preserves_history() {
    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    let id = start_thread(&t, "undo-hist", Some("Please remember this history")).await;
    eventually("running", || running(&t, &id)).await;
    t.fake.finish_turn(&id, "Remembered assistant reply");
    eventually("idle", || card(&t, &id).status == ThreadStatus::Idle).await;

    let before_lines = t.host.store().read_after(&id, 0).unwrap();
    assert!(
        before_lines
            .iter()
            .any(|l| matches!(&l.event, LogEvent::InputAccepted(i) if i.text.contains("Please remember this history"))),
        "user message must exist before delete"
    );
    assert!(
        before_lines.iter().any(|l| {
            serde_json::to_string(&l.event)
                .unwrap_or_default()
                .contains("Remembered assistant reply")
        }),
        "assistant message must exist before delete"
    );

    let del_value = t
        .host
        .command(frame(
            "delete_thread",
            "del-undo-1",
            &id,
            serde_json::json!({}),
        ))
        .await
        .unwrap();
    assert!(t.host.store().card(&id).is_none());
    let receipt = del_value
        .delete_receipt
        .expect("delete_thread must return soft-delete receipt by default");
    assert_eq!(receipt.thread_id, id);
    assert_eq!(receipt.title.as_deref(), Some("undo-hist"));
    assert!(receipt.restored_at.is_none());

    // Retrying delete_thread with the same clientRequestId replays the exact deleteReceipt.
    let retry_value = t
        .host
        .command(frame(
            "delete_thread",
            "del-undo-1",
            &id,
            serde_json::json!({}),
        ))
        .await
        .unwrap();
    assert_eq!(retry_value.delete_receipt.as_ref(), Some(&receipt));

    // list_delete_receipts returns the active receipt.
    let listed = t
        .host
        .command(ClientFrame::ListDeleteReceipts {
            req_id: "r-list-1".into(),
            client_request_id: "list-1".into(),
        })
        .await
        .unwrap();
    let receipts = listed.delete_receipts.expect("deleteReceipts present");
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].receipt_id, receipt.receipt_id);

    // Undo via restore_deleted_thread restores the thread and its full log history.
    let restored = t
        .host
        .command(ClientFrame::RestoreDeletedThread {
            req_id: "r-restore-1".into(),
            client_request_id: "restore-1".into(),
            receipt_id: receipt.receipt_id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(restored.thread_id.as_ref(), Some(&id));

    let restored_card = t.host.store().card(&id).expect("restored card exists");
    assert_eq!(restored_card.title, "undo-hist");
    let after_lines = t.host.store().read_after(&id, 0).unwrap();
    assert!(
        after_lines
            .iter()
            .any(|l| matches!(&l.event, LogEvent::InputAccepted(i) if i.text.contains("Please remember this history"))),
        "restored thread must preserve user message history"
    );
    assert!(
        after_lines.iter().any(|l| {
            serde_json::to_string(&l.event)
                .unwrap_or_default()
                .contains("Remembered assistant reply")
        }),
        "restored thread must preserve assistant reply history"
    );

    // Restored receipt is no longer listed as active.
    let listed_after = t
        .host
        .command(ClientFrame::ListDeleteReceipts {
            req_id: "r-list-2".into(),
            client_request_id: "list-2".into(),
        })
        .await
        .unwrap();
    assert!(
        listed_after
            .delete_receipts
            .expect("deleteReceipts present")
            .is_empty()
    );
    t.host.shutdown().await;
}

#[tokio::test]
async fn soft_delete_receipts_survive_reload_and_expired_receipts_are_not_listed() {
    let dir = tempfile::tempdir().unwrap();
    let (keep_id, keep_receipt_id, expire_receipt_id) = {
        let t = open(dir.path(), 1, None).await;
        let keep_id = start_thread(&t, "keep-me", Some("Survives reload")).await;
        eventually("keep running", || running(&t, &keep_id)).await;
        t.fake.finish_turn(&keep_id, "Keep answer");
        eventually("keep idle", || {
            card(&t, &keep_id).status == ThreadStatus::Idle
        })
        .await;

        let expire_id = start_thread(&t, "expire-me", Some("Will expire")).await;
        eventually("expire running", || running(&t, &expire_id)).await;
        t.fake.finish_turn(&expire_id, "Expire answer");
        eventually("expire idle", || {
            card(&t, &expire_id).status == ThreadStatus::Idle
        })
        .await;

        let r_keep = t
            .host
            .command(frame(
                "delete_thread",
                "del-keep",
                &keep_id,
                serde_json::json!({}),
            ))
            .await
            .unwrap()
            .delete_receipt
            .unwrap();
        let r_exp = t
            .host
            .command(frame(
                "delete_thread",
                "del-exp",
                &expire_id,
                serde_json::json!({}),
            ))
            .await
            .unwrap()
            .delete_receipt
            .unwrap();
        t.host.shutdown().await;
        (keep_id, r_keep.receipt_id, r_exp.receipt_id)
    };

    // Backdate expire_receipt_id past its 7-day retention window on disk before host reload.
    let mut stored = goat2_host::thread_actions::read_delete_receipts(dir.path()).unwrap();
    for item in &mut stored {
        if item.receipt_id == expire_receipt_id {
            item.expires_at = format_ms(now_ms() - 5_000);
        }
    }
    goat2_host::thread_actions::write_delete_receipts(dir.path(), &stored).unwrap();

    // Reopen a fresh host (simulating reload/restart).
    let t2 = open(dir.path(), 1, None).await;
    let listed = t2
        .host
        .command(ClientFrame::ListDeleteReceipts {
            req_id: "r-reload-list".into(),
            client_request_id: "reload-list".into(),
        })
        .await
        .unwrap()
        .delete_receipts
        .unwrap();
    assert_eq!(listed.len(), 1, "expired receipt must not be listed");
    assert_eq!(listed[0].receipt_id, keep_receipt_id);

    // Restoring the expired receipt fails closed.
    let exp_err = t2
        .host
        .command(ClientFrame::RestoreDeletedThread {
            req_id: "r-exp-restore".into(),
            client_request_id: "exp-restore".into(),
            receipt_id: expire_receipt_id,
        })
        .await
        .unwrap_err();
    assert_eq!(exp_err.reason, "invalid_request");

    // Restoring the surviving receipt after reload brings back card + message history.
    t2.host
        .command(ClientFrame::RestoreDeletedThread {
            req_id: "r-keep-restore".into(),
            client_request_id: "keep-restore".into(),
            receipt_id: keep_receipt_id,
        })
        .await
        .unwrap();
    assert_eq!(t2.host.store().card(&keep_id).unwrap().title, "keep-me");
    let lines = t2.host.store().read_after(&keep_id, 0).unwrap();
    assert!(lines.iter().any(
        |l| matches!(&l.event, LogEvent::InputAccepted(i) if i.text.contains("Survives reload"))
    ));
    t2.host.shutdown().await;
}

#[tokio::test]
async fn purge_delete_receipt_command_permanently_removes_receipt_and_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    let id = start_thread(&t, "purge-me", None).await;
    let receipt = t
        .host
        .command(frame(
            "delete_thread",
            "del-purge",
            &id,
            serde_json::json!({}),
        ))
        .await
        .unwrap()
        .delete_receipt
        .unwrap();
    let snapshot_dir = dir.path().join("deleted-threads").join(&receipt.receipt_id);
    assert!(snapshot_dir.is_dir());

    let purged = t
        .host
        .command(ClientFrame::PurgeDeleteReceipt {
            req_id: "r-purge".into(),
            client_request_id: "purge-1".into(),
            receipt_id: receipt.receipt_id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(
        purged
            .purged_delete_receipt_id
            .as_deref()
            .map(String::as_str),
        Some(receipt.receipt_id.as_str())
    );
    assert!(
        !snapshot_dir.exists(),
        "snapshot folder must be deleted on purge"
    );

    let listed = t
        .host
        .command(ClientFrame::ListDeleteReceipts {
            req_id: "r-list-after-purge".into(),
            client_request_id: "list-after-purge".into(),
        })
        .await
        .unwrap()
        .delete_receipts
        .unwrap();
    assert!(listed.is_empty());

    let err = t
        .host
        .command(ClientFrame::RestoreDeletedThread {
            req_id: "r-restore-purged".into(),
            client_request_id: "restore-purged".into(),
            receipt_id: receipt.receipt_id,
        })
        .await
        .unwrap_err();
    assert_eq!(err.reason, "invalid_request");
    t.host.shutdown().await;
}

#[tokio::test]
async fn peer_and_mcp_surfaces_refuse_soft_delete_recovery_commands() {
    use futures_util::{SinkExt, StreamExt};
    use goat2_host::api::McpHost;
    use goat2_host::engine::fake::FakeCall;
    use goat2_host::ws::WsOptions;
    use goat2_host::ws::peer::{
        PEER_CARDS_PATH, Peer, PeerAccess, peer_io, peer_router, serve_peers,
    };
    use std::future::IntoFuture;
    use tokio_tungstenite::tungstenite::Message;

    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    t.host.set_machine(goat2_contracts::MachineRef {
        node_id: "self-node".into(),
        name: "Self".into(),
    });
    let host = t.host.clone();
    let fake = t.fake.clone();

    // 1. Peer WebSocket (/mesh/cards) refuses all three person-only soft-delete commands.
    let access = PeerAccess::new("self-node");
    access.set_members(
        ["peer-1".to_string(), "self-node".to_string()]
            .into_iter()
            .collect::<BTreeSet<_>>(),
    );
    let router = peer_router(Arc::new(host.clone()), access, WsOptions::default());
    let (streams_tx, streams_rx) = tokio::sync::mpsc::channel(4);
    let server = tokio::spawn(serve_peers(streams_rx, router));
    let (client_io, server_io) = tokio::io::duplex(64 * 1024);
    streams_tx
        .send((
            peer_io(Vec::new(), server_io),
            Peer {
                node_id: "peer-1".into(),
                name: "Peer 1".into(),
            },
        ))
        .await
        .unwrap();
    let (mut ws, _) =
        tokio_tungstenite::client_async(format!("ws://peer.local{PEER_CARDS_PATH}"), client_io)
            .await
            .unwrap();

    for payload in [
        serde_json::json!({"type":"list_delete_receipts","reqId":"p1","clientRequestId":"pc1"}),
        serde_json::json!({"type":"restore_deleted_thread","reqId":"p2","clientRequestId":"pc2","receiptId":"del_1"}),
        serde_json::json!({"type":"purge_delete_receipt","reqId":"p3","clientRequestId":"pc3","receiptId":"del_1"}),
    ] {
        ws.send(Message::Text(payload.to_string().into()))
            .await
            .unwrap();
        let reply = loop {
            let msg = ws.next().await.unwrap().unwrap();
            if let Message::Text(txt) = msg {
                let v: serde_json::Value = serde_json::from_str(&txt).unwrap();
                if v["type"] == "ping" || v["type"] == "mesh_hello" {
                    continue;
                }
                break v;
            }
        };
        assert_eq!(
            reply["type"], "error",
            "peer must refuse {payload}: {reply}"
        );
        assert_eq!(reply["code"], "bad_frame", "peer refusal code: {reply}");
    }
    drop(ws);
    drop(streams_tx);
    server.abort();

    // 2. MCP agent surface refuses any soft-delete recovery path via goat_call.
    let agent_thread = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "r-mcp-caller".into(),
            client_request_id: "mcp-caller".into(),
            kind: ThreadKind::User,
            title: Some("mcp-caller".into()),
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
            text: Some("hello".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let token = loop {
        if let Some(tok) = fake.calls().into_iter().rev().find_map(|c| match c {
            FakeCall::Start {
                thread_id,
                mcp_token,
                ..
            } if thread_id == agent_thread => Some(mcp_token),
            _ => None,
        }) {
            break tok;
        }
        assert!(Instant::now() < deadline, "MCP token never minted");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let mcp: Arc<dyn McpHost> = Arc::new(goat2_host_mcp_dispatch::McpSurface(host.clone()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let mcp_server =
        tokio::spawn(axum::serve(listener, goat2_host::mcp::router(mcp)).into_future());
    let http = reqwest::Client::new();
    let mcp_url = format!("http://{addr}/mcp");
    for path in [
        "list_delete_receipts",
        "restore_deleted_thread",
        "purge_delete_receipt",
        "thread.list_delete_receipts",
        "thread.restore_deleted",
    ] {
        let resp: serde_json::Value = http
            .post(&mcp_url)
            .bearer_auth(&token)
            .header("Accept", "application/json, text/event-stream")
            .json(&serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {
                    "name": "goat_call",
                    "arguments": { "path": path, "args": {} }
                }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let structured = &resp["result"]["structuredContent"];
        assert_eq!(
            structured["status"], "error",
            "MCP must refuse {path}, got {resp}"
        );
    }
    mcp_server.abort();
    host.shutdown().await;
}

#[tokio::test]
async fn restore_preserves_original_epoch_so_fork_inherited_history_stays_intact() {
    use futures_util::{SinkExt, StreamExt};
    use goat2_host::ws::router;
    use std::future::IntoFuture;
    use tokio_tungstenite::tungstenite::Message;

    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    let source_id = start_thread(&t, "fork-source", Some("Original source prompt")).await;
    eventually("source running", || running(&t, &source_id)).await;
    t.fake.finish_turn(&source_id, "Original source answer");
    eventually("source idle", || {
        card(&t, &source_id).status == ThreadStatus::Idle
    })
    .await;

    let original_epoch = card(&t, &source_id).epoch.clone();
    let original_seq = card(&t, &source_id).applied_seq;

    let fork_id = t
        .host
        .command(ClientFrame::ForkThread {
            capabilities: None,
            req_id: "r-fork".into(),
            client_request_id: "fork-undo-test".into(),
            thread_id: source_id.clone(),
            parent: None,
            run_id: None,
            title: Some("Forked child".into()),
            worktree: None,
            machine: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();

    // Soft-delete the source thread, then Undo via restore_deleted_thread.
    let receipt = t
        .host
        .command(frame(
            "delete_thread",
            "del-fork-src",
            &source_id,
            serde_json::json!({}),
        ))
        .await
        .unwrap()
        .delete_receipt
        .unwrap();
    assert!(t.host.store().card(&source_id).is_none());

    t.host
        .command(ClientFrame::RestoreDeletedThread {
            req_id: "r-restore-src".into(),
            client_request_id: "restore-fork-src".into(),
            receipt_id: receipt.receipt_id,
        })
        .await
        .unwrap();

    let restored_source = card(&t, &source_id);
    assert_eq!(
        restored_source.epoch, original_epoch,
        "restore must preserve original log epoch for existing forks"
    );
    assert_eq!(
        restored_source.applied_seq, original_seq,
        "restore must preserve original log sequence boundaries"
    );

    // Reopen the fork over live WS with includeInherited: true and verify inherited history resolves intact.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = router(Arc::new(t.host.clone()));
    let server = tokio::spawn(axum::serve(listener, app).into_future());
    let (mut ws, _) =
        tokio_tungstenite::connect_async(format!("ws://{addr}/ws?token={}", t.host.ui_token()))
            .await
            .unwrap();
    ws.send(Message::Text(
        serde_json::json!({
            "type": "read_page",
            "reqId": "p-fork",
            "threadId": fork_id.as_str(),
            "before": 100,
            "limit": 50,
            "includeInherited": true
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();
    let page = loop {
        let msg = ws.next().await.unwrap().unwrap();
        if let Message::Text(txt) = msg {
            let v: serde_json::Value = serde_json::from_str(&txt).unwrap();
            if v["type"] == "page" && v["reqId"] == "p-fork" {
                break v;
            }
        }
    };
    assert_eq!(
        page["inheritedHistory"]["status"], "resolved",
        "fork inherited history must resolve after source restore: {page}"
    );
    let page_json = page.to_string();
    assert!(
        page_json.contains("Original source prompt")
            && page_json.contains("Original source answer"),
        "inherited history must contain original source messages: {page}"
    );
    drop(ws);
    server.abort();
    t.host.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn purge_delete_receipt_fails_closed_when_snapshot_cannot_be_removed_and_stays_retryable() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    let id = start_thread(&t, "purge-fail", Some("Keep until removed")).await;
    eventually("running", || running(&t, &id)).await;
    t.fake.finish_turn(&id, "Done");
    eventually("idle", || card(&t, &id).status == ThreadStatus::Idle).await;

    let receipt = t
        .host
        .command(frame(
            "delete_thread",
            "del-purge-fail",
            &id,
            serde_json::json!({}),
        ))
        .await
        .unwrap()
        .delete_receipt
        .unwrap();
    let snapshot_dir = dir.path().join("deleted-threads").join(&receipt.receipt_id);
    assert!(snapshot_dir.is_dir());

    // Make snapshot_dir read-only so unlinking files inside it fails on Unix (unless running as root).
    let mut ro = std::fs::metadata(&snapshot_dir).unwrap().permissions();
    ro.set_mode(0o500);
    std::fs::set_permissions(&snapshot_dir, ro).unwrap();

    let failed = t
        .host
        .command(ClientFrame::PurgeDeleteReceipt {
            req_id: "r-purge-fail-1".into(),
            client_request_id: "purge-fail-1".into(),
            receipt_id: receipt.receipt_id.clone(),
        })
        .await;

    // Restore write permission immediately so tempdir cleanup always succeeds.
    let mut rw = std::fs::metadata(&snapshot_dir).unwrap().permissions();
    rw.set_mode(0o700);
    std::fs::set_permissions(&snapshot_dir, rw).unwrap();

    assert!(
        failed.is_err(),
        "purge_delete_receipt must fail closed when snapshot removal fails"
    );
    assert!(snapshot_dir.is_dir(), "snapshot must remain on disk");
    let listed = t
        .host
        .command(ClientFrame::ListDeleteReceipts {
            req_id: "r-list-retry".into(),
            client_request_id: "list-retry".into(),
        })
        .await
        .unwrap()
        .delete_receipts
        .unwrap();
    assert_eq!(
        listed.len(),
        1,
        "failed purge must keep receipt in ledger for retry"
    );

    // Retrying after permissions are restored removes both snapshot and receipt cleanly.
    t.host
        .command(ClientFrame::PurgeDeleteReceipt {
            req_id: "r-purge-retry-2".into(),
            client_request_id: "purge-retry-2".into(),
            receipt_id: receipt.receipt_id.clone(),
        })
        .await
        .unwrap();
    assert!(!snapshot_dir.exists());
    let listed_after = t
        .host
        .command(ClientFrame::ListDeleteReceipts {
            req_id: "r-list-after".into(),
            client_request_id: "list-after".into(),
        })
        .await
        .unwrap()
        .delete_receipts
        .unwrap();
    assert!(listed_after.is_empty());
    t.host.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn delete_undo_delete_purge_leaves_zero_snapshots_on_disk() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    let id = start_thread(&t, "cycle-thr", Some("Sensitive conversation payload")).await;
    eventually("running", || running(&t, &id)).await;
    t.fake.finish_turn(&id, "Sensitive reply");
    eventually("idle", || card(&t, &id).status == ThreadStatus::Idle).await;

    // 1. Delete #1 -> receipt r1 with snap1 on disk.
    let r1 = t
        .host
        .command(frame(
            "delete_thread",
            "del-cycle-1",
            &id,
            serde_json::json!({}),
        ))
        .await
        .unwrap()
        .delete_receipt
        .unwrap();
    let snap1 = dir.path().join("deleted-threads").join(&r1.receipt_id);
    assert!(snap1.is_dir(), "first delete snapshot should exist");

    // 2. Undo (restore r1) -> thread live again AND consumed snapshot snap1 retired immediately.
    t.host
        .command(ClientFrame::RestoreDeletedThread {
            req_id: "r-undo-1".into(),
            client_request_id: "undo-cycle-1".into(),
            receipt_id: r1.receipt_id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(card(&t, &id).id, id);
    assert!(
        matches!(
            std::fs::symlink_metadata(&snap1),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound
        ),
        "Undo must retire the consumed snapshot immediately"
    );

    // 3. Simulate a case where snap1 survived Undo (e.g. transient I/O error left snapshot_purged=false
    //    and snap1 temporarily unremovable), then Delete #2 -> Delete permanently on r2:
    //    permanent delete must clean BOTH snap1 and snap2 (failing closed while snap1 cannot be deleted).
    std::fs::create_dir_all(&snap1).unwrap();
    std::fs::write(snap1.join("leftover.txt"), "old copy").unwrap();
    let mut receipts = goat2_host::thread_actions::read_delete_receipts(dir.path()).unwrap();
    for item in &mut receipts {
        if item.receipt_id == r1.receipt_id {
            item.snapshot_purged = false;
        }
    }
    goat2_host::thread_actions::write_delete_receipts(dir.path(), &receipts).unwrap();
    let mut ro = std::fs::metadata(&snap1).unwrap().permissions();
    ro.set_mode(0o500);
    std::fs::set_permissions(&snap1, ro).unwrap();

    let r2 = t
        .host
        .command(frame(
            "delete_thread",
            "del-cycle-2",
            &id,
            serde_json::json!({}),
        ))
        .await
        .unwrap()
        .delete_receipt
        .unwrap();
    let snap2 = dir.path().join("deleted-threads").join(&r2.receipt_id);
    assert!(snap2.is_dir(), "second delete snapshot should exist");

    // While snap1 is unremovable: permanent delete of r2 must fail closed and leave snap2 intact.
    let blocked = t
        .host
        .command(ClientFrame::PurgeDeleteReceipt {
            req_id: "r-purge-blocked".into(),
            client_request_id: "purge-cycle-blocked".into(),
            receipt_id: r2.receipt_id.clone(),
        })
        .await;
    let mut rw = std::fs::metadata(&snap1).unwrap().permissions();
    rw.set_mode(0o700);
    std::fs::set_permissions(&snap1, rw).unwrap();
    assert!(
        blocked.is_err(),
        "permanent delete must fail closed when a prior retired snapshot cannot be removed"
    );
    assert!(
        snap2.is_dir(),
        "failed purge on older retired snapshot must leave active snapshot intact for retry"
    );

    // Once permissions allow removal, retry permanent delete of r2: zero copies remain on disk.
    t.host
        .command(ClientFrame::PurgeDeleteReceipt {
            req_id: "r-purge-final".into(),
            client_request_id: "purge-cycle-final".into(),
            receipt_id: r2.receipt_id.clone(),
        })
        .await
        .unwrap();
    assert!(matches!(
        std::fs::symlink_metadata(&snap1),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound
    ));
    assert!(matches!(
        std::fs::symlink_metadata(&snap2),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound
    ));
    let remaining_dirs: Vec<_> = std::fs::read_dir(dir.path().join("deleted-threads"))
        .unwrap()
        .collect();
    assert!(
        remaining_dirs.is_empty(),
        "Delete -> Undo -> Delete -> Delete permanently must leave zero snapshots on disk"
    );
    assert!(
        goat2_host::thread_actions::read_delete_receipts(dir.path())
            .unwrap()
            .is_empty()
    );
    t.host.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn purge_and_expiry_fail_closed_when_ancestor_dir_is_inaccessible() {
    use std::os::unix::fs::PermissionsExt;

    struct RestorePerms(std::path::PathBuf);
    impl Drop for RestorePerms {
        fn drop(&mut self) {
            if let Ok(meta) = std::fs::metadata(&self.0) {
                let mut perms = meta.permissions();
                perms.set_mode(0o755);
                let _ = std::fs::set_permissions(&self.0, perms);
            }
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    let id = start_thread(&t, "inaccessible-thr", Some("Hidden by chmod 000")).await;
    eventually("running", || running(&t, &id)).await;
    t.fake.finish_turn(&id, "Done");
    eventually("idle", || card(&t, &id).status == ThreadStatus::Idle).await;

    let receipt = t
        .host
        .command(frame(
            "delete_thread",
            "del-inaccessible",
            &id,
            serde_json::json!({}),
        ))
        .await
        .unwrap()
        .delete_receipt
        .unwrap();
    let deleted_root = dir.path().join("deleted-threads");
    let snap = deleted_root.join(&receipt.receipt_id);
    assert!(snap.is_dir());

    // Make the ancestor deleted-threads directory completely inaccessible (000).
    // Path::exists() would return false here, so symlink_metadata must treat PermissionDenied
    // as an error rather than absence.
    let _guard = RestorePerms(deleted_root.clone());
    let mut no_access = std::fs::metadata(&deleted_root).unwrap().permissions();
    no_access.set_mode(0o000);
    std::fs::set_permissions(&deleted_root, no_access).unwrap();

    let purge_err = t
        .host
        .command(ClientFrame::PurgeDeleteReceipt {
            req_id: "r-purge-000".into(),
            client_request_id: "purge-000".into(),
            receipt_id: receipt.receipt_id.clone(),
        })
        .await;
    assert!(
        purge_err.is_err(),
        "purge must fail closed when ancestor dir is inaccessible (must not treat EACCES as NotFound)"
    );
    assert_eq!(
        goat2_host::thread_actions::read_delete_receipts(dir.path())
            .unwrap()
            .len(),
        1,
        "failed purge on inaccessible ancestor must retain the receipt"
    );

    // Backdate expires_at past now while deleted-threads is still 000:
    // expiry sweep must retain the cleanup record instead of dropping it before removal succeeds.
    let mut all = goat2_host::thread_actions::read_delete_receipts(dir.path()).unwrap();
    all[0].expires_at = "2020-01-01T00:00:00Z".into();
    goat2_host::thread_actions::write_delete_receipts(dir.path(), &all).unwrap();

    let pruned_while_locked = t
        .host
        .prune_expired_delete_receipts(chrono_future_ms())
        .unwrap();
    assert_eq!(
        pruned_while_locked, 0,
        "expiry must not drop receipt while snapshot removal is blocked"
    );
    assert_eq!(
        goat2_host::thread_actions::read_delete_receipts(dir.path())
            .unwrap()
            .len(),
        1,
        "expired receipt with unremoved snapshot must remain persisted for retry"
    );
    // Active shelf listing must still hide expired receipts even when retained for cleanup retry.
    let listed = t
        .host
        .command(ClientFrame::ListDeleteReceipts {
            req_id: "r-list-expired-retained".into(),
            client_request_id: "list-expired-retained".into(),
        })
        .await
        .unwrap()
        .delete_receipts
        .unwrap();
    assert!(
        listed.is_empty(),
        "expired receipt retained for cleanup retry must not appear in active list"
    );

    // Restore permissions and verify expiry sweep now deletes the snapshot and drops the record.
    drop(_guard);
    let pruned_after_unlock = t
        .host
        .prune_expired_delete_receipts(chrono_future_ms())
        .unwrap();
    assert_eq!(pruned_after_unlock, 1);
    assert!(matches!(
        std::fs::symlink_metadata(&snap),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound
    ));
    assert!(
        goat2_host::thread_actions::read_delete_receipts(dir.path())
            .unwrap()
            .is_empty()
    );
    t.host.shutdown().await;
}

#[cfg(unix)]
fn chrono_future_ms() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    now + 10 * 24 * 60 * 60 * 1_000
}

#[tokio::test]
async fn interrupted_restore_after_index_commit_reconciles_on_startup_and_retry() {
    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    let id = start_thread(&t, "crash-after-index", Some("Crash window message")).await;
    eventually("running", || running(&t, &id)).await;
    t.fake.finish_turn(&id, "Crash window reply");
    eventually("idle", || card(&t, &id).status == ThreadStatus::Idle).await;

    let receipt = t
        .host
        .command(frame(
            "delete_thread",
            "del-crash-window",
            &id,
            serde_json::json!({}),
        ))
        .await
        .unwrap()
        .delete_receipt
        .unwrap();
    let snap = dir.path().join("deleted-threads").join(&receipt.receipt_id);

    // Perform a real restore so the thread is live in cards.sqlite, then simulate a crash
    // right before thread-delete-receipts.json was updated (restored_at=None, restore_in_progress=true,
    // and snapshot still on disk).
    t.host
        .restore_deleted_thread(&receipt.receipt_id)
        .await
        .unwrap();
    std::fs::create_dir_all(&snap).unwrap();
    std::fs::write(snap.join("leftover.json"), "{}").unwrap();
    let mut persisted = goat2_host::thread_actions::read_delete_receipts(dir.path()).unwrap();
    assert_eq!(persisted.len(), 1);
    persisted[0].restored_at = None;
    persisted[0].restore_in_progress = true;
    persisted[0].snapshot_purged = false;
    goat2_host::thread_actions::write_delete_receipts(dir.path(), &persisted).unwrap();

    // Case A: Direct retry reconciles idempotently and returns the live card without refusing.
    let retried = t
        .host
        .restore_deleted_thread(&receipt.receipt_id)
        .await
        .unwrap();
    assert_eq!(retried.id, id);
    assert!(
        t.host
            .list_active_delete_receipts()
            .await
            .unwrap()
            .is_empty(),
        "retried interrupted restore must not leave live thread listed as deleted"
    );
    assert!(matches!(
        std::fs::symlink_metadata(&snap),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound
    ));

    // Case B: Simulate the same crash window across a host restart and verify startup
    // reconciliation clears the stale active receipt and retires its snapshot automatically.
    std::fs::create_dir_all(&snap).unwrap();
    std::fs::write(snap.join("leftover-restart.json"), "{}").unwrap();
    let mut persisted = goat2_host::thread_actions::read_delete_receipts(dir.path()).unwrap();
    persisted[0].restored_at = None;
    persisted[0].restore_in_progress = true;
    persisted[0].snapshot_purged = false;
    goat2_host::thread_actions::write_delete_receipts(dir.path(), &persisted).unwrap();
    t.host.shutdown().await;
    drop(t);

    let t2 = open(dir.path(), 2, None).await;
    assert!(
        t2.host.store().card(&id).is_some(),
        "restored thread must remain live after restart"
    );
    let active_after_restart = t2.host.list_active_delete_receipts().await.unwrap();
    assert!(
        active_after_restart.is_empty(),
        "startup reconciliation must not list a live restored thread as deleted"
    );
    assert!(matches!(
        std::fs::symlink_metadata(&snap),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound
    ));
    let ledger = goat2_host::thread_actions::read_delete_receipts(dir.path()).unwrap();
    assert_eq!(ledger.len(), 1);
    assert!(!ledger[0].restore_in_progress);
    assert!(ledger[0].restored_at.is_some());
    assert!(ledger[0].snapshot_purged);
    t2.host.shutdown().await;
}

#[tokio::test]
async fn interrupted_delete_reconciles_on_startup_and_purge_removes_duplicate_active_receipts() {
    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    let id = start_thread(&t, "interrupted-del", Some("Keep or purge cleanly")).await;
    eventually("running", || running(&t, &id)).await;
    t.fake.finish_turn(&id, "Reply");
    eventually("idle", || card(&t, &id).status == ThreadStatus::Idle).await;

    // Part A: Simulate a crash right after soft-delete persisted the receipt (delete_in_progress=true)
    // and before the live thread was removed from the store.
    let orphaned_snap = dir
        .path()
        .join("deleted-threads")
        .join("del-orphaned-crash");
    std::fs::create_dir_all(&orphaned_snap).unwrap();
    std::fs::write(orphaned_snap.join("restore-bundle.json"), "{}").unwrap();
    let orphan_receipt = goat2_host::thread_actions::ThreadDeleteReceipt {
        receipt_id: "del-orphaned-crash".into(),
        thread_id: id.clone(),
        title: Some("Keep or purge cleanly".into()),
        project_id: None,
        workspace_root: None,
        worktree_path: None,
        branch: None,
        deleted_at: "2099-01-01T00:00:00Z".into(),
        expires_at: "2099-01-08T00:00:00Z".into(),
        snapshot_dir: orphaned_snap.to_string_lossy().into_owned(),
        restored_at: None,
        delete_in_progress: true,
        restore_in_progress: false,
        snapshot_purged: false,
    };
    goat2_host::thread_actions::write_delete_receipts(dir.path(), &[orphan_receipt]).unwrap();
    t.host.shutdown().await;
    drop(t);

    // Reopen host: startup reconciliation must roll back the orphaned delete receipt and remove
    // its snapshot while the live thread remains intact.
    let t2 = open(dir.path(), 2, None).await;
    assert!(
        t2.host.store().card(&id).is_some(),
        "live thread must remain intact after rolling back interrupted delete"
    );
    assert!(
        t2.host
            .list_active_delete_receipts()
            .await
            .unwrap()
            .is_empty(),
        "interrupted delete must not leave an active receipt for a live thread"
    );
    assert!(matches!(
        std::fs::symlink_metadata(&orphaned_snap),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound
    ));
    assert!(
        goat2_host::thread_actions::read_delete_receipts(dir.path())
            .unwrap()
            .is_empty()
    );

    // Part B: Even if two active unrestored receipts exist for the same thread (e.g. from an
    // older ledger before delete_in_progress), Delete permanently on either removes BOTH
    // snapshots and BOTH receipts, leaving zero copies on disk.
    let r2 = t2
        .host
        .command(frame(
            "delete_thread",
            "del-real",
            &id,
            serde_json::json!({}),
        ))
        .await
        .unwrap()
        .delete_receipt
        .unwrap();
    let snap2 = dir.path().join("deleted-threads").join(&r2.receipt_id);
    let legacy_snap = dir.path().join("deleted-threads").join("del-legacy-dup");
    std::fs::create_dir_all(&legacy_snap).unwrap();
    std::fs::write(legacy_snap.join("restore-bundle.json"), "{}").unwrap();
    let mut receipts = goat2_host::thread_actions::read_delete_receipts(dir.path()).unwrap();
    let mut dup = receipts[0].clone();
    dup.receipt_id = "del-legacy-dup".into();
    dup.snapshot_dir = legacy_snap.to_string_lossy().into_owned();
    receipts.insert(0, dup);
    goat2_host::thread_actions::write_delete_receipts(dir.path(), &receipts).unwrap();

    t2.host
        .command(ClientFrame::PurgeDeleteReceipt {
            req_id: "r-purge-dup".into(),
            client_request_id: "purge-dup".into(),
            receipt_id: r2.receipt_id.clone(),
        })
        .await
        .unwrap();
    assert!(matches!(
        std::fs::symlink_metadata(&snap2),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound
    ));
    assert!(matches!(
        std::fs::symlink_metadata(&legacy_snap),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound
    ));
    assert!(
        goat2_host::thread_actions::read_delete_receipts(dir.path())
            .unwrap()
            .is_empty(),
        "permanent delete must account for every receipt of the target thread"
    );
    t2.host.shutdown().await;
}

#[tokio::test]
async fn concurrent_list_during_in_progress_delete_preserves_snapshot_and_undo() {
    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    let id = start_thread(&t, "concurrent-list-del", Some("Concurrent Race Payload")).await;
    eventually("running", || running(&t, &id)).await;
    t.fake.finish_turn(&id, "Concurrent Race Reply");
    eventually("idle", || card(&t, &id).status == ThreadStatus::Idle).await;

    let reached = Arc::new(tokio::sync::Barrier::new(2));
    let release = Arc::new(tokio::sync::Barrier::new(2));
    goat2_host::thread_actions::set_delete_after_receipt_pause(
        id.clone(),
        Some((reached.clone(), release.clone())),
    );

    let host_for_del = t.host.clone();
    let id_for_del = id.clone();
    let del_task = tokio::spawn(async move {
        host_for_del
            .command(frame(
                "delete_thread",
                "del-paused-race",
                &id_for_del,
                serde_json::json!({}),
            ))
            .await
    });

    // Wait until delete_thread_with_receipt has committed `delete_in_progress = true` and
    // released RECEIPTS_LOCK, while the live card STILL exists in the store.
    reached.wait().await;
    assert!(
        t.host.store().card(&id).is_some(),
        "live thread must still exist while delete is paused after receipt persistence"
    );
    let in_flight_ledger = goat2_host::thread_actions::read_delete_receipts(dir.path()).unwrap();
    assert_eq!(in_flight_ledger.len(), 1);
    assert!(in_flight_ledger[0].delete_in_progress);
    let in_flight_snap = std::path::PathBuf::from(&in_flight_ledger[0].snapshot_dir);
    assert!(in_flight_snap.is_dir());

    // Run list_active_delete_receipts (the exact path invoked after read admission releases the
    // command lock in core/commands.rs) concurrently while delete is paused in that exact window.
    let listed_mid_delete = t.host.list_active_delete_receipts().await.unwrap();
    assert!(
        listed_mid_delete.is_empty(),
        "in-progress delete receipt must stay hidden until live card removal completes"
    );
    assert!(
        in_flight_snap.is_dir(),
        "concurrent list_delete_receipts must NOT erase the snapshot of an in-progress delete"
    );
    assert_eq!(
        goat2_host::thread_actions::read_delete_receipts(dir.path())
            .unwrap()
            .len(),
        1,
        "concurrent list_delete_receipts must NOT drop the receipt of an in-progress delete"
    );

    // Release the delete and confirm it finishes with a usable, restorable Undo receipt.
    release.wait().await;
    let receipt = del_task
        .await
        .unwrap()
        .unwrap()
        .delete_receipt
        .expect("delete_thread must return receipt");
    assert!(t.host.store().card(&id).is_none());
    assert!(in_flight_snap.is_dir());

    let listed_after_delete = t
        .host
        .command(ClientFrame::ListDeleteReceipts {
            req_id: "r-list-after-del".into(),
            client_request_id: "list-after-del".into(),
        })
        .await
        .unwrap()
        .delete_receipts
        .unwrap();
    assert_eq!(listed_after_delete.len(), 1);
    assert_eq!(listed_after_delete[0].receipt_id, receipt.receipt_id);

    // Undo restores the thread cleanly with intact history.
    let restored = t
        .host
        .command(ClientFrame::RestoreDeletedThread {
            req_id: "r-undo-after-race".into(),
            client_request_id: "undo-after-race".into(),
            receipt_id: receipt.receipt_id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(restored.thread_id, Some(id.clone()));
    assert_eq!(card(&t, &id).id, id);

    // Also verify that if a delete's finalization write transiently failed (leaving
    // `delete_in_progress = true` on disk after the live thread is gone and the active guard
    // has dropped), the very next ListDeleteReceipts reconciles it without requiring a restart.
    let r_after = t
        .host
        .command(frame(
            "delete_thread",
            "del-transient-finalize-fail",
            &id,
            serde_json::json!({}),
        ))
        .await
        .unwrap()
        .delete_receipt
        .unwrap();
    let mut persisted = goat2_host::thread_actions::read_delete_receipts(dir.path()).unwrap();
    for item in &mut persisted {
        if item.receipt_id == r_after.receipt_id {
            item.delete_in_progress = true;
        }
    }
    goat2_host::thread_actions::write_delete_receipts(dir.path(), &persisted).unwrap();

    let listed_reconciled = t
        .host
        .command(ClientFrame::ListDeleteReceipts {
            req_id: "r-list-reconcile-finalize".into(),
            client_request_id: "list-reconcile-finalize".into(),
        })
        .await
        .unwrap()
        .delete_receipts
        .unwrap();
    assert_eq!(
        listed_reconciled.len(),
        1,
        "list_delete_receipts must finalize a completed delete whose active guard is gone"
    );
    assert_eq!(listed_reconciled[0].receipt_id, r_after.receipt_id);
    let ledger_after_list = goat2_host::thread_actions::read_delete_receipts(dir.path()).unwrap();
    assert!(
        !ledger_after_list
            .iter()
            .find(|r| r.receipt_id == r_after.receipt_id)
            .unwrap()
            .delete_in_progress,
        "reconciled receipt must persist delete_in_progress = false"
    );
    t.host.shutdown().await;
}

#[tokio::test]
async fn display_parent_is_one_change_and_refuses_a_cycle() {
    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    let outer = start_thread(&t, "outer", None).await;
    let inner = start_thread(&t, "inner", None).await;
    let command = |key: &str, id: &ThreadId, parent: Option<&ThreadId>| {
        frame(
            "set_thread_parent",
            key,
            id,
            serde_json::json!({"parentThreadId":parent}),
        )
    };
    let original = card(&t, &inner);
    let store = t.host.store();
    let mut leaf = None;
    let initial = store.cards().len();
    assert!(initial + 1310 <= 1500);
    for i in 0..(1500 - initial) {
        let id = ThreadId::from(format!("scale-{i}").as_str());
        let launcher = match i {
            0..191 => Some(&inner),
            191..1310 => Some(&outer),
            _ => None,
        };
        let mut created = goat2_host::thread_actions::fallback_thread_created_from_card(&original);
        created.launched_by = launcher.map(|parent| {
            serde_json::from_value(serde_json::json!({
                "kind":"launch", "threadId":parent, "environmentId":null, "environmentLabel":null,
                "threadTitle":null, "via":"thread_launch"
            }))
            .unwrap()
        });
        let added = store.create(&id, created).unwrap();
        if i == 190 {
            leaf = Some(added.card);
        }
    }
    let leaf = leaf.unwrap();
    let (snapshot, updates) = store.subscribe_cards(None);
    assert_eq!(snapshot.cards.len(), 1500);
    t.batches.lock().unwrap().clear();
    let move_under = command("move", &inner, Some(&outer));
    t.host.command(move_under.clone()).await.unwrap();
    let moved = card(&t, &inner);
    assert_eq!(moved.parent, original.parent);
    assert_eq!(moved.launched_by, original.launched_by);
    assert_eq!(
        serde_json::to_value(&moved).unwrap()["organizedParentThreadId"],
        serde_json::json!(outer)
    );
    assert_eq!(moved.applied_seq, original.applied_seq + 1);
    assert_eq!(updates.try_iter().count(), 1);
    assert_eq!(
        t.batches.lock().unwrap().as_slice(),
        &[(inner.clone(), vec!["thread.changed".to_owned()])]
    );
    t.host.command(move_under.clone()).await.unwrap();
    assert_eq!(
        t.host
            .command(command("move", &inner, None))
            .await
            .unwrap_err()
            .reason,
        "idempotency_conflict"
    );
    for (key, target) in [
        ("self", &outer),
        ("cycle", &inner),
        ("deep", &leaf.id),
        ("missing", &ThreadId::from("missing")),
    ] {
        assert!(
            t.host
                .command(command(key, &outer, Some(target)))
                .await
                .is_err()
        );
    }
    assert_eq!(updates.try_iter().count(), 0);
    assert_eq!(t.batches.lock().unwrap().len(), 1);
    t.host
        .command(command("unparent", &inner, None))
        .await
        .unwrap();
    t.host.command(move_under).await.unwrap();
    let restored = serde_json::to_value(card(&t, &inner)).unwrap();
    assert_eq!(
        restored.get("organizedParentThreadId"),
        Some(&serde_json::Value::Null)
    );
    assert_eq!(card(&t, &leaf.id), leaf);
    assert_eq!(updates.try_iter().count(), 1);
    assert_eq!(t.batches.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn display_parent_checks_destination_again_at_commit() {
    use goat2_contracts::RuntimeMode;
    use goat2_host::api::SurfaceResult;
    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    let source = start_thread(&t, "source", None).await;
    let target = start_thread(&t, "target", None).await;
    let before = card(&t, &source);
    for (change, expected) in [
        (
            ThreadChanged {
                runtime_mode: Some(RuntimeMode::FullAccess),
                ..Default::default()
            },
            "runtime_mode_escalation_denied",
        ),
        (
            ThreadChanged {
                archived_at: Some(Some(format_ms(now_ms()))),
                ..Default::default()
            },
            "not_allowed",
        ),
    ] {
        t.host
            .append(
                &target,
                vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                    runtime_mode: Some(RuntimeMode::Auto),
                    ..Default::default()
                }))],
            )
            .unwrap();
        let destination = target.clone();
        *t.before_append_if.lock().unwrap() = Some(Box::new(move |store, _| {
            store
                .append(
                    &destination,
                    vec![LogEvent::ThreadChanged(Box::new(change))],
                )
                .unwrap();
        }));
        let result = t.host.set_thread_parent(
            &source,
            Some(&target),
            Some(&RuntimeMode::FullAccess),
            Some(&RuntimeMode::Auto),
        );
        assert!(t.before_append_if.lock().unwrap().is_none());
        let SurfaceResult::Error { error } = result else {
            panic!("move should be refused")
        };
        assert_eq!(error.reason, expected);
        assert_eq!(card(&t, &source), before);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn display_parent_serializes_reciprocal_moves() {
    use goat2_contracts::RuntimeMode::FullAccess;
    use goat2_host::api::SurfaceResult;
    let dir = tempfile::tempdir().unwrap();
    let t = open(dir.path(), 1, None).await;
    let a = start_thread(&t, "a", None).await;
    let b = start_thread(&t, "b", None).await;
    let barrier = Arc::new(std::sync::Barrier::new(2));
    let run = |from: ThreadId, to: ThreadId| {
        let host = t.host.clone();
        let barrier = barrier.clone();
        tokio::task::spawn_blocking(move || {
            barrier.wait();
            host.set_thread_parent(&from, Some(&to), Some(&FullAccess), Some(&FullAccess))
        })
    };
    let (first, second) = tokio::join!(run(a.clone(), b.clone()), run(b.clone(), a.clone()));
    let results = [first.unwrap(), second.unwrap()];
    assert_eq!(
        results
            .iter()
            .filter(|v| matches!(v, SurfaceResult::Ok { .. }))
            .count(),
        1
    );
    assert_eq!(
        results
            .iter()
            .filter(
                |v| matches!(v, SurfaceResult::Error { error } if error.reason == "not_allowed")
            )
            .count(),
        1
    );
    assert_ne!(
        card(&t, &a).organized_parent_thread_id.is_some(),
        card(&t, &b).organized_parent_thread_id.is_some()
    );
}
