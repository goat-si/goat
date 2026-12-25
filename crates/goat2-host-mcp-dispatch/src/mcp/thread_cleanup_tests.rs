//! delete_finished_threads on a real host, store and git: what is offered, what is kept, and that one
//! thread that cannot go never takes the others with it.

use std::path::PathBuf;
use std::sync::Arc;

use goat2_contracts::{
    EngineConfig, FollowUpMode, InputMode, ItemId, LogEvent, ModelSelection, ParentRef,
    ParentWakePolicy, RequestOutcome, RequestResolved, RunId, RuntimeMode, ThreadChanged,
    ThreadCreated, ThreadEnvMode, ThreadKind, ThreadWorkspace,
};

use super::*;
use crate::core::HostOptions;
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;

fn git(cwd: &Path, args: &[&str]) {
    let out = goat2_host_testkit::git()
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

struct World {
    _dir: tempfile::TempDir,
    host: Host,
    root: PathBuf,
}

const TOP: &str = "thr-top";

impl World {
    async fn new() -> Self {
        Self::with(None).await
    }

    async fn with(receipts: Option<bool>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let repo = root.join("app");
        std::fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join(".gitignore"), ".env\nnode_modules/\n").unwrap();
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "-q", "-m", "first"]);
        let data = root.join("data");
        std::fs::create_dir(&data).unwrap();
        let (store, _) = crate::store::LaneAStore::open(&data).unwrap();
        let mut options = HostOptions::new(data.clone(), 1, "t".into(), root.display().to_string())
            .with_peer_tools(Arc::new(crate::McpDispatch));
        options.soft_delete_receipts = Some(receipts.unwrap_or(true));
        let host = Host::open(
            options,
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(&data).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        let world = Self {
            _dir: dir,
            host,
            root,
        };
        world.create(TOP, None, None);
        world
    }

    fn create(&self, id: &str, parent: Option<&str>, folder: Option<&Path>) -> ThreadId {
        let repo = self.root.join("app");
        let id = ThreadId::new(id);
        let cwd = folder.unwrap_or(&repo).display().to_string();
        let created = ThreadCreated {
            google_workspace_connectors: None,
            capability_ceiling: None,
            kind: match parent {
                Some(_) => ThreadKind::Worker,
                None => ThreadKind::User,
            },
            title: format!("Work {id}"),
            project_id: None,
            bot_id: None,
            parent: parent.map(|p| ParentRef {
                thread_id: ThreadId::new(p),
                by_item_id: ItemId::new("item"),
                // A finished child would start its parent again.
                wake_policy: ParentWakePolicy::EscalationOnly,
            }),
            launched_by: None,
            side_chat_of: None,
            forked_from: None,
            engine_ref: None,
            workspace: folder.map(|folder| ThreadWorkspace {
                mode: ThreadEnvMode::Worktree,
                root: repo.display().to_string(),
                worktree_path: Some(folder.display().to_string()),
                branch: Some(id.to_string()),
                base_ref: Some("main".into()),
                managed: true,
                preparation: None,
                note: None,
                repository: None,
                same_repository: None,
            }),
            client_request_id: None,
            request_hash: None,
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
                cwd,
            },
            follow_up_mode: FollowUpMode::Steer,
            bot_work_kind: None,
        };
        self.host.create(&id, created).unwrap();
        id
    }

    /// A finished worker without a folder of its own.
    async fn worker(&self, id: &str, parent: &str) -> ThreadId {
        let id = self.create(id, Some(parent), None);
        self.work(&id).await;
        id
    }

    /// A finished worker in its own worktree, on its own branch.
    async fn worker_in_folder(&self, id: &str, parent: &str) -> (ThreadId, PathBuf) {
        let folder = self.root.join(format!("wt-{id}"));
        git(
            &self.root.join("app"),
            &["worktree", "add", "-q", "-b", id, folder.to_str().unwrap()],
        );
        let id = self.create(id, Some(parent), Some(&folder));
        self.work(&id).await;
        (id, folder)
    }

    /// One message and the run that answers it.
    async fn work(&self, id: &ThreadId) {
        let before = self.seq(id);
        let key = goat2_host_kit::util::new_id("say");
        let frame = ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: key.clone(),
            client_request_id: key,
            thread_id: id.clone(),
            text: "go".into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        };
        WsHost::command(&self.host, frame).await.unwrap();
        let end = std::time::Instant::now() + Duration::from_secs(20);
        loop {
            let card = self.host.store().card(id).unwrap();
            let idle = !self.host.runtime_of(id).unwrap_or_default().busy;
            if card.active_run_id.is_none()
                && card.latest_run_completed_at.is_some()
                && idle
                && self.seq(id) > before
            {
                return;
            }
            // discipline-allow: test-wall-clock bounds the poll below at 20 s, no timing is asserted
            assert!(std::time::Instant::now() < end, "{id} never finished");
            // discipline-allow: test-fixed-sleep bounded poll of host state (20 s cap), no child output read
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    fn seq(&self, id: &ThreadId) -> u64 {
        self.host.store().last_seq(id).unwrap()
    }

    fn exists(&self, id: &ThreadId) -> bool {
        self.host.store().card(id).is_some()
    }

    fn change(&self, id: &ThreadId, change: ThreadChanged) {
        let event = LogEvent::ThreadChanged(Box::new(change));
        self.host.append(id, vec![event]).unwrap();
    }

    async fn ask(
        &self,
        threads: Option<Vec<ThreadCleanupTarget>>,
        include_unsaved: Option<bool>,
    ) -> ThreadCleanupResult {
        let frame = ClientFrame::DeleteFinishedThreads {
            req_id: "r".into(),
            client_request_id: goat2_host_kit::util::new_id("del"),
            thread_id: ThreadId::new(TOP),
            machine: None,
            cursor: None,
            threads,
            include_unsaved,
        };
        // The way a client's frame comes in: through the host's own routing.
        let answer = WsHost::command(&self.host, frame).await.unwrap();
        *answer.thread_cleanup.unwrap()
    }

    /// Until no log grows: a child's result reaches its parent's log a moment after its run.
    async fn settle(&self) {
        let logs = || -> Vec<_> {
            let cards = self.host.store().cards();
            cards.iter().map(|card| self.seq(&card.id)).collect()
        };
        let (mut last, mut same) = (logs(), 0);
        for _ in 0..200 {
            // discipline-allow: test-fixed-sleep bounded poll of host state (10 s cap), no child output read
            tokio::time::sleep(Duration::from_millis(50)).await;
            let now = logs();
            same = if now == last { same + 1 } else { 0 };
            last = now;
            if same == 6 {
                return;
            }
        }
        panic!("the threads never settled");
    }

    async fn preview(&self) -> ThreadCleanupResult {
        self.settle().await;
        self.ask(None, None).await
    }
}

fn targets(result: &ThreadCleanupResult) -> Vec<ThreadCleanupTarget> {
    let target = |item: &ThreadCleanupItem| ThreadCleanupTarget {
        thread_id: item.thread_id.clone(),
        seq: item.seq,
    };
    result.items.iter().map(target).collect()
}

fn row<'a>(result: &'a ThreadCleanupResult, id: &str) -> &'a ThreadCleanupItem {
    let found = result
        .items
        .iter()
        .find(|item| item.thread_id.as_str() == id);
    found.unwrap_or_else(|| panic!("{id} is not listed"))
}

fn stands(result: &ThreadCleanupResult, id: &str) -> (State, Option<Why>) {
    let item = row(result, id);
    (item.state.clone(), item.reason.clone())
}

#[tokio::test(flavor = "multi_thread")]
async fn finished_threads_go_children_first_and_a_repeat_answers_the_same() {
    let world = World::new().await;
    let a = world.worker("a", TOP).await;
    let b = world.worker("b", "a").await;
    let (c, folder) = world.worker_in_folder("c", "b").await;
    // Build output is no work of its own.
    std::fs::create_dir(folder.join("node_modules")).unwrap();
    std::fs::write(folder.join("node_modules/x.js"), "1").unwrap();

    let shown = world.preview().await;
    let order: Vec<&str> = shown.items.iter().map(|i| i.thread_id.as_str()).collect();
    assert_eq!(order, ["c", "b", "a"]);
    assert!(
        shown.items.iter().all(|i| i.state == State::Deletable),
        "{shown:?}"
    );
    assert!(shown.recoverable);
    assert!(
        world.exists(&a) && world.exists(&b) && world.exists(&c),
        "a preview only reads"
    );

    // The order a client sends them in does not matter.
    let mut named = targets(&shown);
    named.reverse();
    for _ in 0..2 {
        let done = world.ask(Some(named.clone()), None).await;
        assert_eq!(done.items.len(), 3);
        assert!(
            done.items.iter().all(|i| i.state == State::Deleted),
            "{done:?}"
        );
        assert_eq!(row(&done, "a").title, "Work a");
    }
    assert!(!world.exists(&a) && !world.exists(&b) && !world.exists(&c));
    assert!(world.exists(&ThreadId::new(TOP)));
    assert!(world.preview().await.items.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn work_that_exists_nowhere_else_is_named_and_kept_unless_it_was_chosen() {
    let world = World::new().await;
    world.worker("parent", TOP).await;
    let (_, changed) = world.worker_in_folder("changed", "parent").await;
    std::fs::write(changed.join("new.txt"), "1").unwrap();
    let (_, commits) = world.worker_in_folder("commits", TOP).await;
    std::fs::write(commits.join("done.txt"), "1").unwrap();
    git(&commits, &["add", "-A"]);
    git(&commits, &["commit", "-q", "-m", "only here"]);
    let (_, ignored) = world.worker_in_folder("ignored", TOP).await;
    std::fs::write(ignored.join(".env"), "A=1").unwrap();
    let (_, broken) = world.worker_in_folder("broken", TOP).await;
    std::fs::write(broken.join(".git"), "gitdir: /nowhere").unwrap();
    let (_, gone) = world.worker_in_folder("gone", TOP).await;
    std::fs::remove_dir_all(gone).unwrap();

    let shown = world.preview().await;
    let folder = |id: &str| {
        assert_eq!(
            stands(&shown, id),
            (State::Unsaved, Some(Why::Unsaved)),
            "{id}"
        );
        row(&shown, id).folder.clone().unwrap()
    };
    let at = folder("changed");
    assert_eq!(
        (at.changed_files, at.ignored_files, at.unpushed_commits),
        (1, 0, 0)
    );
    assert_eq!(at.path, changed.display().to_string());
    let at = folder("commits");
    assert_eq!(
        (at.changed_files, at.ignored_files, at.unpushed_commits),
        (0, 0, 1)
    );
    let at = folder("ignored");
    assert_eq!(
        (at.changed_files, at.ignored_files, at.unpushed_commits),
        (0, 1, 0)
    );
    assert!(folder("broken").unreadable);
    // Storage cleanup already took this folder: nothing is left to lose.
    assert_eq!(stands(&shown, "gone"), (State::Deletable, None));

    let done = world.ask(Some(targets(&shown)), None).await;
    assert_eq!(stands(&done, "gone").0, State::Deleted);
    for id in ["changed", "commits", "ignored", "broken"] {
        assert_eq!(stands(&done, id), (State::Kept, Some(Why::Unsaved)), "{id}");
        assert!(
            row(&done, id).folder.is_some(),
            "{id}: the answer names the folder"
        );
        assert!(world.exists(&ThreadId::new(id)));
    }
    assert_eq!(
        stands(&done, "parent"),
        (State::Kept, Some(Why::HasKeptChild))
    );

    let done = world
        .ask(Some(targets(&world.preview().await)), Some(true))
        .await;
    assert!(
        done.items.iter().all(|i| i.state == State::Deleted),
        "{done:?}"
    );
    assert!(
        changed.join("new.txt").exists(),
        "a delete never touches the folder"
    );
}

/// An agent may switch branches in its folder. The commits it leaves are named wherever they are.
#[tokio::test(flavor = "multi_thread")]
async fn unpushed_commits_are_named_after_the_worker_switched_branches() {
    let world = World::new().await;
    // Different work: equal commits of the same second would be one commit, held by each other's branches.
    let commit = |folder: &Path| {
        std::fs::write(folder.join("done.txt"), folder.display().to_string()).unwrap();
        git(folder, &["add", "-A"]);
        git(folder, &["commit", "-q", "-m", "only here"]);
    };
    let (_, on_new) = world.worker_in_folder("on-new", TOP).await;
    git(&on_new, &["switch", "-q", "-c", "feature/x"]);
    // A tag of the same name makes git's short branch name `heads/feature/x`.
    git(&on_new, &["tag", "feature/x"]);
    commit(&on_new);
    let (_, left) = world.worker_in_folder("left", TOP).await;
    commit(&left);
    git(&left, &["switch", "-q", "-c", "feature/y", "HEAD~1"]);
    let (_, detached) = world.worker_in_folder("detached", TOP).await;
    git(&detached, &["switch", "-q", "--detach"]);
    commit(&detached);
    let (_, clean) = world.worker_in_folder("clean", TOP).await;
    git(&clean, &["switch", "-q", "-c", "feature/z"]);

    let shown = world.preview().await;
    for (id, branch) in [
        ("on-new", "feature/x"),
        ("left", "feature/y"),
        ("detached", "detached"),
    ] {
        assert_eq!(
            stands(&shown, id),
            (State::Unsaved, Some(Why::Unsaved)),
            "{id}"
        );
        let folder = row(&shown, id).folder.clone().unwrap();
        assert_eq!(
            (folder.unpushed_commits, folder.branch.as_deref()),
            (1, Some(branch)),
            "{id}"
        );
    }
    assert_eq!(stands(&shown, "clean"), (State::Deletable, None));
    let done = world.ask(Some(targets(&shown)), None).await;
    for id in ["on-new", "left", "detached"] {
        assert_eq!(stands(&done, id), (State::Kept, Some(Why::Unsaved)), "{id}");
    }
    assert_eq!(stands(&done, "clean").0, State::Deleted);
}

#[tokio::test(flavor = "multi_thread")]
async fn unsaved_work_is_never_deleted_where_nothing_can_be_restored() {
    let world = World::with(Some(false)).await;
    let (dirty, folder) = world.worker_in_folder("dirty", TOP).await;
    std::fs::write(folder.join("new.txt"), "1").unwrap();
    world.worker("clean", TOP).await;
    let shown = world.preview().await;
    assert!(!shown.recoverable);
    let done = world.ask(Some(targets(&shown)), Some(true)).await;
    assert_eq!(
        stands(&done, "dirty"),
        (State::Kept, Some(Why::NotRecoverable))
    );
    assert_eq!(stands(&done, "clean").0, State::Deleted);
    assert!(world.exists(&dirty));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_another_thread_still_uses_is_not_at_risk() {
    let world = World::new().await;
    let (_, folder) = world.worker_in_folder("one", TOP).await;
    std::fs::write(folder.join("new.txt"), "1").unwrap();
    assert_eq!(stands(&world.preview().await, "one").0, State::Unsaved);
    let other = world.create("other", None, Some(&folder));
    assert_eq!(stands(&world.preview().await, "one").0, State::Deletable);
    // An archived one may lose the folder to storage cleanup, so it does not count.
    world.change(
        &other,
        ThreadChanged {
            archived_at: Some(Some(goat2_host_kit::util::now_rfc3339())),
            ..Default::default()
        },
    );
    assert_eq!(stands(&world.preview().await, "one").0, State::Unsaved);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_that_worked_again_after_the_preview_stays_with_its_parent() {
    let world = World::new().await;
    let a = world.worker("a", TOP).await;
    let b = world.worker("b", "a").await;
    world.worker("c", TOP).await;
    let shown = world.preview().await;
    world.work(&b).await;
    let done = world.ask(Some(targets(&shown)), Some(true)).await;
    assert_eq!(stands(&done, "b"), (State::Kept, Some(Why::Changed)));
    assert_eq!(stands(&done, "a"), (State::Kept, Some(Why::HasKeptChild)));
    assert_eq!(stands(&done, "c").0, State::Deleted);
    assert!(world.exists(&a) && world.exists(&b));
}

/// The last word is the thread's own actor: nothing can start between the check and the delete.
#[tokio::test(flavor = "multi_thread")]
async fn the_actor_refuses_a_thread_that_moved_on() {
    let world = World::new().await;
    let a = world.worker("a", TOP).await;
    let seen = world.seq(&a);
    world.work(&a).await;
    let at = |at_seq| IdleDelete { at_seq };
    let refused = world
        .host
        .delete_idle_thread_maybe_receipt(&a, at(Some(seen)));
    assert!(refused.await.is_err());
    assert!(world.exists(&a));
    let now = world.seq(&a);
    let deleted = world
        .host
        .delete_idle_thread_maybe_receipt(&a, at(Some(now)));
    assert!(deleted.await.is_ok());
    assert!(!world.exists(&a));
}

#[tokio::test(flavor = "multi_thread")]
async fn running_waiting_and_pinned_threads_are_never_offered() {
    let world = World::new().await;
    world.worker("ok", TOP).await;
    let running = world.worker("running", TOP).await;
    world.host.runtime_update(&running, |rt| rt.busy = true);
    let subagents = world.worker("subagents", TOP).await;
    world
        .host
        .runtime_update(&subagents, |rt| rt.live_subagents = 1);
    let pinned = world.worker("pinned", TOP).await;
    world.change(
        &pinned,
        ThreadChanged {
            pinned_at: Some(Some(goat2_host_kit::util::now_rfc3339())),
            ..Default::default()
        },
    );
    world.create("new", Some(TOP), None);
    let expected = [
        ("running", Why::Running),
        ("subagents", Why::BackgroundWork),
        ("pinned", Why::Pinned),
        ("new", Why::NeverFinished),
    ];
    let shown = world.preview().await;
    let done = world.ask(Some(targets(&shown)), Some(true)).await;
    for (id, why) in expected {
        assert_eq!(stands(&shown, id), (State::Kept, Some(why.clone())), "{id}");
        assert_eq!(
            stands(&done, id),
            (State::Kept, Some(why)),
            "{id}, asked for by name"
        );
        assert!(world.exists(&ThreadId::new(id)));
    }
    assert_eq!(stands(&done, "ok").0, State::Deleted);
}

/// #7234 on Windows: one thread's files cannot be removed. The others still go.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn one_thread_that_cannot_be_deleted_is_named_and_the_rest_goes_on() {
    use std::os::unix::fs::PermissionsExt;
    let world = World::new().await;
    let a = world.worker("a", TOP).await;
    let b = world.worker("b", "a").await;
    world.worker("c", TOP).await;
    let shown = world.preview().await;
    let files = world.root.join("data/threads").join(b.as_str());
    let mode = |mode| {
        std::fs::set_permissions(&files, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    mode(0o000);
    let done = world.ask(Some(targets(&shown)), None).await;
    mode(0o700);
    let failed = row(&done, "b");
    assert_eq!(failed.state, State::Failed, "{done:?}");
    assert!(failed.message.as_ref().is_some_and(|m| !m.is_empty()));
    assert_eq!(stands(&done, "a"), (State::Kept, Some(Why::HasKeptChild)));
    assert_eq!(stands(&done, "c").0, State::Deleted);
    assert!(world.exists(&a) && world.exists(&b));

    // Once the cause is gone the same choice works.
    let done = world.ask(Some(targets(&world.preview().await)), None).await;
    assert!(
        done.items.iter().all(|i| i.state == State::Deleted),
        "{done:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn threads_outside_the_group_are_refused() {
    let world = World::new().await;
    world.create("elsewhere", None, None);
    let theirs = world.worker("theirs", "elsewhere").await;
    let top = ThreadId::new(TOP);
    let ask = [&theirs, &top].map(|id| ThreadCleanupTarget {
        thread_id: id.clone(),
        seq: world.seq(id),
    });
    let mut ask = ask.to_vec();
    ask.push(ThreadCleanupTarget {
        thread_id: ThreadId::new("never-was"),
        seq: 1,
    });
    let done = world.ask(Some(ask), Some(true)).await;
    assert_eq!(stands(&done, "theirs"), (State::Kept, Some(Why::NotBelow)));
    assert_eq!(stands(&done, TOP), (State::Kept, Some(Why::NotBelow)));
    assert_eq!(stands(&done, "never-was").0, State::Failed);
    assert!(world.exists(&theirs) && world.exists(&top));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_long_list_comes_in_pages() {
    let world = World::new().await;
    for id in ["a", "b", "c"] {
        world.worker(id, TOP).await;
    }
    let group = Group::of(&world.host, &ThreadId::new(TOP), CLIENT).unwrap();
    let first = group.preview(None, 2).await.unwrap();
    assert_eq!(first.items.len(), 2);
    let next = group.preview(first.next_cursor.as_ref(), 2).await.unwrap();
    assert_eq!(next.items.len(), 1);
    assert_eq!(next.next_cursor, None);
    let gone = ThreadId::new("gone");
    assert!(group.preview(Some(&gone), 2).await.is_err());
}

// ------------------------------------------------------------------ thread.delete_finished

/// The top thread's agent, in a live run.
async fn agent(world: &World) -> Caller {
    world.settle().await;
    let thread_id = ThreadId::new(TOP);
    let run_id = RunId::new("run-agent");
    world.host.runtime_update(&thread_id, |rt| {
        rt.active_run = Some(run_id.clone());
        rt.session_alive = true;
        rt.process_generation = 1;
    });
    Caller {
        thread_id,
        run_id,
        process_generation: 1,
        kind: ThreadKind::User,
    }
}

fn call(key: &str, shown: &ThreadCleanupResult) -> Value {
    json!({"clientRequestId": key, "confirm": true, "threads": targets(shown)})
}

fn answer(world: &World, asked: &SurfaceResult, outcome: RequestOutcome) {
    let SurfaceResult::NeedsHuman { handoff, .. } = asked else {
        panic!("a person must be asked: {asked:?}");
    };
    let resolved = LogEvent::RequestResolved(RequestResolved {
        request_id: goat2_contracts::RequestId::new(handoff.handoff_id.clone()),
        outcome,
        option_id: None,
        text: None,
        answers: None,
    });
    let top = ThreadId::new(TOP);
    world.host.append(&top, vec![resolved]).unwrap();
}

fn value(result: SurfaceResult) -> ThreadCleanupResult {
    match result {
        SurfaceResult::Ok { value, .. } => serde_json::from_value(value).unwrap(),
        other => panic!("expected ok: {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_deletes_exactly_what_a_person_approved() {
    let world = World::new().await;
    let a = world.worker("a", TOP).await;
    let (dirty, folder) = world.worker_in_folder("dirty", TOP).await;
    std::fs::write(folder.join("new.txt"), "1").unwrap();
    let caller = agent(&world).await;
    let shown = value(mcp(&world.host, &caller, json!({"clientRequestId": "list"})).await);
    assert_eq!(shown.items.len(), 2);

    let asked = mcp(&world.host, &caller, call("one", &shown)).await;
    assert!(world.exists(&a), "nothing goes before the answer");
    answer(&world, &asked, RequestOutcome::Accept);

    // The approval is for these threads as they were shown: another choice asks again.
    let mut other = call("one", &shown);
    other["threads"].as_array_mut().unwrap().pop();
    let again = mcp(&world.host, &caller, other).await;
    assert!(
        matches!(again, SurfaceResult::NeedsHuman { .. }),
        "{again:?}"
    );
    assert!(world.exists(&a));

    let done = value(mcp(&world.host, &caller, call("one", &shown)).await);
    assert_eq!(stands(&done, "a").0, State::Deleted);
    assert_eq!(stands(&done, "dirty"), (State::Kept, Some(Why::Unsaved)));
    assert!(!world.exists(&a) && world.exists(&dirty));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_is_refused_without_an_approval_or_for_threads_that_are_not_its_own() {
    let world = World::new().await;
    let a = world.worker("a", TOP).await;
    world.create("elsewhere", None, None);
    let theirs = world.worker("theirs", "elsewhere").await;
    let caller = agent(&world).await;
    let shown = world.preview().await;

    for outcome in [RequestOutcome::Decline, RequestOutcome::AcceptForSession] {
        let key = format!("{outcome:?}");
        let asked = mcp(&world.host, &caller, call(&key, &shown)).await;
        answer(&world, &asked, outcome);
        let refused = mcp(&world.host, &caller, call(&key, &shown)).await;
        assert!(
            matches!(refused, SurfaceResult::Error { .. }),
            "{refused:?}"
        );
    }
    for bad in [
        json!({"clientRequestId": "x", "confirm": true}),
        json!({"clientRequestId": "x", "threads": targets(&shown)}),
        json!({"clientRequestId": "x", "confirm": true, "threads": []}),
        json!({"clientRequestId": "x", "confirm": true, "threads": [{"threadId": theirs, "seq": world.seq(&theirs)}]}),
    ] {
        let refused = mcp(&world.host, &caller, bad.clone()).await;
        assert!(
            matches!(refused, SurfaceResult::Error { .. }),
            "{bad}: {refused:?}"
        );
    }
    assert!(world.exists(&a) && world.exists(&theirs));

    // The run ended after the approval: nothing is deleted for an agent that is gone.
    let group = Group::of(&world.host, &caller.thread_id, CLIENT).unwrap();
    world
        .host
        .runtime_update(&caller.thread_id, |rt| rt.active_run = None);
    let done = group.delete(&targets(&shown), false, Some(&caller)).await;
    assert_eq!(stands(&done, "a").0, State::NotReached);
    assert!(world.exists(&a));
}
