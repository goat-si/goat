//! #7315: [Host::set_thread_project] on a running host.
use std::path::{Path, PathBuf};
use std::sync::Arc;

use goat2_contracts::{
    EngineConfig, EngineDriver, EngineRef, FollowUpMode, ForkedFrom, LogEvent, ModelSelection,
    ProjectId, RunFinished, RunId, RunOutcome, RunStarted, RuntimeMode, ThreadCard, ThreadChanged,
    ThreadCreated, ThreadEnvMode, ThreadId, ThreadKind, ThreadWorkspace,
};

use crate::api::Reason;
use crate::core::{Host, HostOptions};
use crate::projects::{ProjectThreads, frames::HostThreads};
use crate::worktree::wiring::WorkspaceChangeGuard;

struct Env {
    host: Host,
    data: PathBuf,
    tmp: tempfile::TempDir,
}

fn open(data: &Path, default_cwd: &Path) -> Host {
    let (store, _) = crate::store::LaneAStore::open(data).unwrap();
    let fake = Arc::new(crate::engine::fake::FakeEngine::new(
        crate::engine::fake::FakeScript::default(),
    ));
    let opts = HostOptions::new(
        data.into(),
        1,
        "t".into(),
        default_cwd.display().to_string(),
    );
    let stalls = crate::stall::StallRecorder::open(data).unwrap();
    Host::open(opts, Arc::new(store), fake, stalls).unwrap()
}

/// The store of a stopped host. Its last tasks may hold the lock a moment longer.
async fn reopen(data: &Path) -> crate::store::LaneAStore {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        match crate::store::LaneAStore::open(data) {
            Ok((store, _)) => return store,
            Err(crate::store::StoreError::Locked) if std::time::Instant::now() < deadline => {
                tokio::task::yield_now().await;
            }
            Err(error) => panic!("open store: {error:?}"),
        }
    }
}

impl Env {
    async fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        for name in ["none", "a", "b"] {
            std::fs::create_dir_all(tmp.path().join(name)).unwrap();
        }
        let host = open(&data, &tmp.path().join("none"));
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        Self { host, data, tmp }
    }

    fn dir(&self, name: &str) -> String {
        self.tmp.path().join(name).display().to_string()
    }

    fn project(&self, name: &str) -> ProjectId {
        let projects = self.host.inner.forge.projects().as_ref().unwrap();
        let id = ProjectId::new(format!("p-{name}"));
        projects
            .open_folder(&self.dir(name), id, None)
            .unwrap()
            .0
            .id
    }

    fn thread(&self, id: &str, cwd: &str, edit: impl FnOnce(&mut ThreadCreated)) -> ThreadId {
        let id = ThreadId::new(id);
        let mut created = ThreadCreated {
            capability_ceiling: None,
            kind: ThreadKind::User,
            title: id.to_string(),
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
                cwd: self.dir(cwd),
            },
            follow_up_mode: FollowUpMode::Steer,
            bot_work_kind: None,
            google_workspace_connectors: None,
        };
        edit(&mut created);
        self.host.create(&id, created).unwrap();
        id
    }

    fn card(&self, id: &ThreadId) -> ThreadCard {
        self.host.store().card(id).unwrap()
    }

    /// The card without its checkout, which the host adds by itself at any time.
    fn still(&self, id: &ThreadId) -> ThreadCard {
        ThreadCard {
            checkout: None,
            ..self.card(id)
        }
    }

    fn change(&self, id: &ThreadId, change: ThreadChanged) {
        let line = LogEvent::ThreadChanged(Box::new(change));
        self.host.append(id, vec![line]).unwrap();
    }
}

fn started(run: &str) -> LogEvent {
    LogEvent::RunStarted(RunStarted {
        run_id: RunId::new(run),
        input_ids: Vec::new(),
        generation: 1,
        engine_ref: None,
    })
}

fn finished(run: &str) -> LogEvent {
    LogEvent::RunFinished(RunFinished {
        run_id: RunId::new(run),
        outcome: RunOutcome::Completed,
        stopped_by: None,
        reason: None,
        token_usage: None,
        model_unavailable: None,
    })
}

fn session(driver: EngineDriver) -> Option<EngineRef> {
    Some(EngineRef {
        driver,
        id: "01a00000-0000-7000-8000-000000000001".into(),
    })
}

#[tokio::test]
async fn a_thread_goes_into_a_project_to_another_and_out_again_and_a_restart_keeps_it() {
    let env = Env::new().await;
    let (a, b) = (env.project("a"), env.project("b"));
    let id = env.thread("t", "none", |t| t.engine_ref = session(EngineDriver::Codex));
    for (project, dir) in [(Some(&a), "a"), (Some(&b), "b"), (None, "none")] {
        let card = env
            .host
            .set_thread_project(&id, project, None)
            .await
            .unwrap();
        assert_eq!(card.project_id.as_ref(), project);
        let real = |p: &str| std::fs::canonicalize(p).unwrap();
        assert_eq!(real(card.resolved_cwd()), real(&env.dir(dir)));
        assert_eq!(
            card.engine_ref,
            session(EngineDriver::Codex),
            "Codex keeps its session"
        );
    }
    // The same move again writes nothing.
    let before = env.card(&id).applied_seq;
    env.host.set_thread_project(&id, None, None).await.unwrap();
    assert_eq!(env.card(&id).applied_seq, before);
    env.host
        .set_thread_project(&id, Some(&b), None)
        .await
        .unwrap();
    let Env { host, data, tmp } = env;
    host.shutdown().await;
    drop(host);
    let store = reopen(&data).await;
    let kept = crate::store::ThreadStore::card(&store, &id).unwrap();
    assert_eq!(kept.project_id, Some(b));
    drop(tmp);
}

#[tokio::test]
async fn a_refused_move_leaves_every_thread_as_it_was() {
    let env = Env::new().await;
    let a = env.project("a");
    let main = env.thread("main", "none", |_| {});
    let side = env.thread("side", "none", |t| {
        t.side_chat_of = Some(ThreadId::new("main"))
    });
    let worker = env.thread("worker", "none", |t| t.kind = ThreadKind::Worker);
    let archived = env.thread("archived", "none", |_| {});
    let stamp = Some(Some("2026-12-01T00:00:00Z".into()));
    env.change(
        &archived,
        ThreadChanged {
            archived_at: stamp,
            ..Default::default()
        },
    );
    let unsent = env.thread("unsent", "none", |t| {
        t.engine_ref = session(EngineDriver::ClaudeAgent)
    });
    let all = [&main, &side, &worker, &archived, &unsent];
    let before = all.map(|id| env.still(id));
    let refused = async |id: &ThreadId, project: &ProjectId, ceiling| {
        let moved = env
            .host
            .set_thread_project(id, Some(project), ceiling)
            .await;
        moved.unwrap_err().code
    };
    assert_eq!(refused(&side, &a, None).await, Reason::NotAllowed);
    assert_eq!(refused(&worker, &a, None).await, Reason::NotAllowed);
    assert_eq!(refused(&archived, &a, None).await, Reason::NotAllowed);
    assert_eq!(refused(&unsent, &a, None).await, Reason::NotAllowed);
    let gone = ProjectId::new("gone");
    assert_eq!(refused(&main, &gone, None).await, Reason::ProjectNotFound);
    let low = Some(RuntimeMode::ApprovalRequired);
    assert_eq!(
        refused(&main, &a, low).await,
        Reason::RuntimeModeEscalationDenied
    );
    // Its side chat is in another workspace change.
    let held = WorkspaceChangeGuard::acquire(&env.host, &side).unwrap();
    assert_eq!(refused(&main, &a, None).await, Reason::ThreadRunning);
    drop(held);
    assert_eq!(all.map(|id| env.still(id)), before);
    std::fs::remove_dir(env.tmp.path().join("a")).unwrap();
    assert_eq!(refused(&main, &a, None).await, Reason::NotAvailable);
    env.host.shutdown().await;
}

#[tokio::test]
async fn a_thread_at_work_or_in_a_worktree_stays_where_it_is() {
    let env = Env::new().await;
    let a = env.project("a");
    let working = env.thread("working", "none", |_| {});
    env.host.append(&working, vec![started("run")]).unwrap();
    let apart = env.thread("apart", "none", |t| {
        t.workspace = Some(ThreadWorkspace {
            mode: ThreadEnvMode::Worktree,
            root: env.dir("none"),
            worktree_path: Some(env.dir("b")),
            branch: Some("topic".into()),
            base_ref: None,
            managed: true,
            preparation: None,
            note: None,
            repository: None,
            same_repository: None,
        })
    });
    let before = [&working, &apart].map(|id| env.still(id));
    for (id, reason) in [
        (&working, Reason::ThreadRunning),
        (&apart, Reason::NotAllowed),
    ] {
        let refused = env.host.set_thread_project(id, Some(&a), None).await;
        assert_eq!(refused.unwrap_err().code, reason, "{id}");
    }
    assert_eq!([&working, &apart].map(|id| env.still(id)), before);
    // Once the run ended the same move goes through.
    env.host.append(&working, vec![finished("run")]).unwrap();
    let moved = env.host.set_thread_project(&working, Some(&a), None).await;
    assert_eq!(moved.unwrap().project_id, Some(a));
    env.host.shutdown().await;
}

#[tokio::test]
async fn side_chats_go_along_and_a_repeated_move_takes_the_ones_left_behind() {
    let env = Env::new().await;
    let a = env.project("a");
    let main = env.thread("main", "none", |_| {});
    let of_main = |t: &mut ThreadCreated| t.side_chat_of = Some(ThreadId::new("main"));
    let open = env.thread("open", "none", of_main);
    let closed = env.thread("closed", "none", of_main);
    let stamp = Some(Some("2026-12-01T00:00:00Z".into()));
    env.change(
        &closed,
        ThreadChanged {
            archived_at: stamp,
            ..Default::default()
        },
    );
    env.host
        .set_thread_project(&main, Some(&a), None)
        .await
        .unwrap();
    for id in [&main, &open, &closed] {
        assert_eq!(env.card(id).project_id.as_ref(), Some(&a), "{id}");
    }
    assert!(
        env.card(&closed).archived_at.is_some(),
        "a closed side chat stays closed"
    );
    // As after a move that stopped halfway: the main thread is there, a side chat is not.
    env.change(
        &open,
        ThreadChanged {
            project_id: Some(None),
            ..Default::default()
        },
    );
    env.host
        .set_thread_project(&main, Some(&a), None)
        .await
        .unwrap();
    assert_eq!(env.card(&open).project_id, Some(a));
    env.host.shutdown().await;
}

/// The history a fork began with is not in its own log, so a new session would not get it.
#[tokio::test]
async fn a_fork_that_would_lose_its_first_history_stays_with_its_side_chats() {
    let env = Env::new().await;
    let (a, same) = (env.project("a"), env.project("none"));
    let fork = |t: &mut ThreadCreated| {
        t.forked_from = Some(ForkedFrom {
            thread_id: ThreadId::new("source"),
            epoch: None,
            seq: 9,
            run_id: None,
        });
    };
    let claude = env.thread("claude", "none", |t| {
        fork(t);
        t.engine_ref = session(EngineDriver::ClaudeAgent);
    });
    let side = env.thread("side", "none", |t| {
        t.side_chat_of = Some(ThreadId::new("claude"))
    });
    env.host.append(&claude, vec![started("run")]).unwrap();
    env.host.append(&claude, vec![finished("run")]).unwrap();
    let before = [&claude, &side].map(|id| env.still(id));
    let refused = env.host.set_thread_project(&claude, Some(&a), None).await;
    assert_eq!(refused.unwrap_err().code, Reason::NotAllowed);
    assert_eq!([&claude, &side].map(|id| env.still(id)), before);
    // Its session stays with the folder, and a Codex session goes along to another one.
    let moved = env.host.set_thread_project(&claude, Some(&same), None);
    assert_eq!(moved.await.unwrap().project_id, Some(same));
    let codex = env.thread("codex", "none", |t| {
        fork(t);
        t.engine_ref = session(EngineDriver::Codex);
    });
    let moved = env.host.set_thread_project(&codex, Some(&a), None).await;
    assert_eq!(moved.unwrap().project_id, Some(a));
    env.host.shutdown().await;
}

#[tokio::test]
async fn a_session_kept_by_folder_stays_when_the_folder_does() {
    let env = Env::new().await;
    let a = env.project("a");
    let id = env.thread("t", "a", |t| {
        t.engine_ref = session(EngineDriver::ClaudeAgent)
    });
    let card = env
        .host
        .set_thread_project(&id, Some(&a), None)
        .await
        .unwrap();
    assert_eq!(card.project_id, Some(a));
    assert_eq!(card.engine_ref, session(EngineDriver::ClaudeAgent));
    env.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_project_delete_leaves_a_thread_that_moved_out_meanwhile() {
    let env = Env::new().await;
    let (a, b) = (env.project("a"), env.project("b"));
    let id = env.thread("t", "a", |t| t.project_id = Some(a.clone()));
    let threads = HostThreads::new(env.host.clone());
    let listed = threads.thread_ids(&a).unwrap();
    assert_eq!(listed, std::slice::from_ref(&id));
    env.host
        .set_thread_project(&id, Some(&b), None)
        .await
        .unwrap();
    let project = a.clone();
    let deleted = tokio::task::spawn_blocking(move || threads.delete_thread(&project, &listed[0]));
    deleted.await.unwrap().unwrap();
    assert_eq!(env.card(&id).project_id, Some(b));
    env.host.shutdown().await;
}
