//! `set_thread_project` (#7315) through the command path, with writes and deletes landing in between.
use super::*;
use goat2_contracts::{EngineDriver, InputMode, ProjectId, RunFinished, RunOutcome, RunStarted};
use goat2_host::projects::ProjectThreads as _;
use goat2_host::projects::frames::HostThreads;
use goat2_host::worktree::wiring::WorkspaceChangeGuard;
use serde_json::json;

struct Env {
    t: T,
    dir: tempfile::TempDir,
}

impl Env {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let t = open(&dir.path().join("data"), 1, None).await;
        Self { t, dir }
    }

    /// A project whose folder is `name` in the test's own folder.
    fn project(&self, name: &str) -> ProjectId {
        let root = self.dir.path().join(name);
        std::fs::create_dir_all(&root).unwrap();
        let id = ProjectId::new(format!("p-{name}"));
        let projects = self.t.host.forge_state().projects().as_ref().unwrap();
        let root = root.display().to_string();
        projects.open_folder(&root, id, None).unwrap().0.id
    }

    async fn go(&self, id: &ThreadId, key: &str, to: Option<&ProjectId>) -> Result<(), String> {
        let frame = frame("set_thread_project", key, id, json!({"projectId": to}));
        let answer = self.t.host.command(frame).await;
        answer.map(|_| ()).map_err(|e| e.reason)
    }

    async fn send(&self, id: &ThreadId, key: &str, text: &str, mode: InputMode) {
        let frame = frame("send_input", key, id, json!({"text": text, "mode": mode}));
        self.t.host.command(frame).await.unwrap();
    }

    async fn finish(&self, id: &ThreadId, answer: &str) {
        eventually("turn active", || running(&self.t, id)).await;
        assert!(self.t.fake.finish_turn(id, answer));
        eventually("turn ended", || {
            !running(&self.t, id) && card(&self.t, id).active_run_id.is_none()
        })
        .await;
    }

    fn in_project(&self, id: &ThreadId) -> Option<ProjectId> {
        card(&self.t, id).project_id
    }
}

/// The card without its checkout, which the host adds by itself at any time.
fn kept(t: &T, id: &ThreadId) -> ThreadCard {
    ThreadCard {
        checkout: None,
        ..card(t, id)
    }
}

/// A side chat of `main` as the store keeps it, in the main thread's project and folder.
fn side_chat(store: &dyn ThreadStore, main: &ThreadId, name: &str) -> ThreadId {
    let id = ThreadId::new(name);
    let main = store.card(main).unwrap();
    let mut created = goat2_host::thread_actions::fallback_thread_created_from_card(&main);
    created.side_chat_of = Some(main.id);
    created.engine_ref = None;
    store.create(&id, created).unwrap();
    id
}

fn run_started(run: &str) -> LogEvent {
    LogEvent::RunStarted(RunStarted {
        run_id: run.into(),
        input_ids: vec![],
        generation: 1,
        engine_ref: None,
    })
}

fn run_finished(run: &str) -> LogEvent {
    LogEvent::RunFinished(RunFinished {
        run_id: run.into(),
        outcome: RunOutcome::Completed,
        stopped_by: None,
        reason: None,
        token_usage: None,
        model_unavailable: None,
    })
}

#[tokio::test]
async fn a_busy_or_queued_thread_refuses_a_move_and_writes_nothing() {
    let env = Env::new().await;
    let a = env.project("a");
    let id = start_thread(&env.t, "busy", Some("go")).await;
    let side = side_chat(env.t.host.store().as_ref(), &id, "busy-side");
    // The engine's answer to the start still writes to the card. After it, nothing does until the turn ends.
    eventually("running", || {
        running(&env.t, &id) && card(&env.t, &id).has_delivered_conversation == Some(true)
    })
    .await;
    let refused = async |key: &str| {
        let before = (kept(&env.t, &id), kept(&env.t, &side));
        let answer = env.go(&id, key, Some(&a)).await;
        assert_eq!(answer.unwrap_err(), "thread_running", "{key}");
        assert_eq!((kept(&env.t, &id), kept(&env.t, &side)), before, "{key}");
    };
    refused("running").await;
    env.send(&id, "next", "after that", InputMode::Followup)
        .await;
    refused("queued").await;

    // Stop holds the queue: nothing runs, but the waiting message still belongs to this folder.
    let stop = frame("stop_thread", "stop", &id, json!({}));
    env.t.host.command(stop).await.unwrap();
    eventually("stopped", || {
        !running(&env.t, &id) && card(&env.t, &id).active_run_id.is_none()
    })
    .await;
    refused("held").await;
    env.t.host.shutdown().await;
}

#[tokio::test]
async fn a_busy_side_chat_refuses_the_move_of_its_main_thread() {
    let env = Env::new().await;
    let a = env.project("a");
    let main = start_thread(&env.t, "main", None).await;
    let store = env.t.host.store();
    let side = side_chat(store.as_ref(), &main, "main-side");
    store.append(&side, vec![run_started("r")]).unwrap();
    let before = kept(&env.t, &main);
    let answer = env.go(&main, "move", Some(&a)).await;
    assert_eq!(answer.unwrap_err(), "thread_running");
    assert_eq!(kept(&env.t, &main), before);
    env.t.host.shutdown().await;
}

#[tokio::test]
async fn a_new_folder_carries_the_history_of_a_session_kept_by_folder() {
    let env = Env::new().await;
    env.t.fake.set_driver(EngineDriver::ClaudeAgent);
    let (a, b) = (env.project("a"), env.project("b"));
    let id = start_thread(&env.t, "claude", Some("FIRST_QUESTION")).await;
    env.finish(&id, "FIRST_ANSWER").await;
    let session = card(&env.t, &id).engine_ref.expect("a session to lose");
    assert_eq!(session.driver, EngineDriver::ClaudeAgent);

    // Moved twice before anything is sent: the history still comes along.
    env.go(&id, "to-a", Some(&a)).await.unwrap();
    assert_eq!(card(&env.t, &id).engine_ref, None);
    env.go(&id, "to-b", Some(&b)).await.unwrap();
    let carried = |t: &T| {
        let state = t.host.store().fold(&id).unwrap().branch_state;
        state.and_then(|b| b.pending_carryover)
    };
    assert!(carried(&env.t).is_some());

    env.send(&id, "second", "SECOND_QUESTION", InputMode::Followup)
        .await;
    env.finish(&id, "SECOND_ANSWER").await;
    let prompt = env.t.fake.turn_texts(&id).pop().unwrap();
    for part in ["FIRST_QUESTION", "FIRST_ANSWER", "SECOND_QUESTION"] {
        assert!(prompt.contains(part), "{part} is missing: {prompt}");
    }
    let starts = env.t.fake.start_cwds();
    let (_, cwd, resumed) = starts.iter().rfind(|(thread, ..)| *thread == id).unwrap();
    let real = |path: &std::path::Path| std::fs::canonicalize(path).unwrap();
    assert_eq!(real(cwd.as_ref()), real(&env.dir.path().join("b")));
    assert_eq!(*resumed, None, "a new session in the new folder");
    assert!(carried(&env.t).is_none(), "handed over once");
    env.t.host.shutdown().await;
}

#[tokio::test]
async fn a_codex_session_goes_on_in_the_new_folder() {
    let env = Env::new().await;
    let a = env.project("a");
    let id = start_thread(&env.t, "codex", Some("FIRST_QUESTION")).await;
    env.finish(&id, "done").await;
    let session = card(&env.t, &id).engine_ref.unwrap();
    env.go(&id, "to-a", Some(&a)).await.unwrap();
    env.send(&id, "second", "SECOND_QUESTION", InputMode::Followup)
        .await;
    env.finish(&id, "done").await;
    let starts = env.t.fake.start_cwds();
    let (_, cwd, resumed) = starts.iter().rfind(|(thread, ..)| *thread == id).unwrap();
    let real = |path: &std::path::Path| std::fs::canonicalize(path).unwrap();
    assert_eq!(real(cwd.as_ref()), real(&env.dir.path().join("a")));
    assert_eq!(*resumed, Some(session.id));
    env.t.host.shutdown().await;
}

#[tokio::test]
async fn a_move_stopped_halfway_goes_on_under_the_same_request_key() {
    let env = Env::new().await;
    let a = env.project("a");
    let main = start_thread(&env.t, "main", None).await;
    let side = side_chat(env.t.host.store().as_ref(), &main, "side");
    // Right after the side chat moved, the main thread starts a run.
    let (first, busy) = (side.clone(), main.clone());
    *env.t.after_append_if.lock().unwrap() = Some(Box::new(move |store, id| {
        assert_eq!(*id, first, "side chats go first");
        store.append(&busy, vec![run_started("r")]).unwrap();
    }));
    let answer = env.go(&main, "move", Some(&a)).await;
    assert_eq!(answer.unwrap_err(), "partly_moved");
    assert_eq!(env.in_project(&side).as_ref(), Some(&a));
    assert_eq!(env.in_project(&main), None);

    // Still running: the same key is judged again, and this time nothing was written.
    let answer = env.go(&main, "move", Some(&a)).await;
    assert_eq!(answer.unwrap_err(), "thread_running");
    let store = env.t.host.store();
    store.append(&main, vec![run_finished("r")]).unwrap();
    env.go(&main, "move", Some(&a)).await.unwrap();
    assert_eq!(env.in_project(&main).as_ref(), Some(&a));
    // Done once: the key now answers without moving anything.
    env.go(&main, "out", None).await.unwrap();
    env.go(&main, "move", Some(&a)).await.unwrap();
    assert_eq!(env.in_project(&main), None);
    env.t.host.shutdown().await;
}

#[tokio::test]
async fn a_side_chat_started_during_a_move_goes_along() {
    let env = Env::new().await;
    let a = env.project("a");
    let main = start_thread(&env.t, "main", None).await;
    // Copied from the main thread as it was before the move, as a start in flight does.
    let old = card(&env.t, &main);
    let late = ThreadId::new("late-side");
    let (moved, created) = (main.clone(), late.clone());
    *env.t.after_append_if.lock().unwrap() = Some(Box::new(move |store, id| {
        assert_eq!(*id, moved);
        let mut side = goat2_host::thread_actions::fallback_thread_created_from_card(&old);
        side.side_chat_of = Some(moved);
        store.create(&created, side).unwrap();
    }));
    env.go(&main, "move", Some(&a)).await.unwrap();
    for id in [&main, &late] {
        assert_eq!(env.in_project(id).as_ref(), Some(&a), "{id}");
    }
    env.t.host.shutdown().await;
}

#[tokio::test]
async fn a_run_that_starts_before_the_commit_stops_the_move() {
    let env = Env::new().await;
    let a = env.project("a");
    let id = start_thread(&env.t, "racing", None).await;
    *env.t.before_append_if.lock().unwrap() = Some(Box::new(|store, id| {
        store.append(id, vec![run_started("r")]).unwrap();
    }));
    let answer = env.go(&id, "move", Some(&a)).await;
    assert_eq!(answer.unwrap_err(), "thread_running");
    assert_eq!(env.in_project(&id), None);
    assert!(changes(&env.t, &id).is_empty());
    // An unrelated line in the same place only makes it read again.
    let store = env.t.host.store();
    store.append(&id, vec![run_finished("r")]).unwrap();
    *env.t.before_append_if.lock().unwrap() = Some(Box::new(|store, id| {
        let title = ThreadChanged {
            title: Some("renamed".into()),
            ..Default::default()
        };
        let line = LogEvent::ThreadChanged(Box::new(title));
        store.append(id, vec![line]).unwrap();
    }));
    env.go(&id, "again", Some(&a)).await.unwrap();
    let after = card(&env.t, &id);
    assert_eq!(
        (after.title.as_str(), after.project_id),
        ("renamed", Some(a))
    );
    env.t.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn deleting_the_old_project_during_a_move_out_keeps_the_thread() {
    let env = Env::new().await;
    let a = env.project("a");
    let id = start_thread(&env.t, "leaving", None).await;
    env.go(&id, "in", Some(&a)).await.unwrap();
    // The delete lists the thread while its move out is about to commit.
    let projects = env.t.host.forge_state().projects().clone().unwrap();
    let (host, project) = (env.t.host.clone(), a.clone());
    let runtime = tokio::runtime::Handle::current();
    let seen = Arc::new(std::sync::Mutex::new(None));
    let answer = seen.clone();
    *env.t.before_append_if.lock().unwrap() = Some(Box::new(move |_, _| {
        let delete = std::thread::spawn(move || {
            let _runtime = runtime.enter();
            let threads = HostThreads::new(host);
            projects.delete(&project, true, None, &threads).is_ok()
        });
        *answer.lock().unwrap() = Some(delete.join().unwrap());
    }));
    env.go(&id, "out", None).await.unwrap();
    assert_eq!(*seen.lock().unwrap(), Some(false), "refused while it moves");
    assert_eq!(env.in_project(&id), None);

    let projects = env.t.host.forge_state().projects().clone().unwrap();
    let threads = HostThreads::new(env.t.host.clone());
    assert!(threads.thread_ids(&a).unwrap().is_empty());
    let project = a.clone();
    let deleted =
        tokio::task::spawn_blocking(move || projects.delete(&project, true, None, &threads));
    deleted.await.unwrap().unwrap();
    assert!(env.t.host.store().card(&id).is_some());
    env.t.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn deleting_the_new_project_during_a_move_leaves_no_thread_in_it() {
    let env = Env::new().await;
    let a = env.project("a");
    let id = start_thread(&env.t, "arriving", None).await;
    let projects = env.t.host.forge_state().projects().clone().unwrap();
    let (host, project) = (env.t.host.clone(), a.clone());
    let runtime = tokio::runtime::Handle::current();
    let slot: Worker = Arc::default();
    let worker = slot.clone();
    *env.t.before_append_if.lock().unwrap() = Some(Box::new(move |_, _| {
        *worker.lock().unwrap() = Some(std::thread::spawn(move || {
            let _runtime = runtime.enter();
            let threads = HostThreads::new(host);
            projects.delete(&project, true, None, &threads).is_ok()
        }));
    }));
    env.go(&id, "in", Some(&a)).await.unwrap();
    let worker = slot.lock().unwrap().take().expect("the hook ran");
    let deleted = tokio::task::spawn_blocking(|| worker.join().unwrap());
    let deleted = deleted.await.unwrap();
    let now = env.t.host.store().card(&id);
    let live = env.t.host.forge_state().projects().as_ref().unwrap();
    assert_eq!(live.get(&a, false).is_none(), deleted);
    if deleted {
        assert!(now.is_none(), "deleted with the project it had moved to");
    } else {
        assert_eq!(now.unwrap().project_id, Some(a));
    }
    env.t.host.shutdown().await;
}

#[tokio::test]
async fn a_thread_in_another_workspace_change_is_not_deleted_with_its_project() {
    let env = Env::new().await;
    let a = env.project("a");
    let id = start_thread(&env.t, "held", None).await;
    env.go(&id, "in", Some(&a)).await.unwrap();
    let held = WorkspaceChangeGuard::acquire(&env.t.host, &id).unwrap();
    let delete = async || {
        let threads = HostThreads::new(env.t.host.clone());
        let (project, thread) = (a.clone(), id.clone());
        let done = tokio::task::spawn_blocking(move || threads.delete_thread(&project, &thread));
        done.await.unwrap()
    };
    delete().await.unwrap_err();
    assert!(env.t.host.store().card(&id).is_some());
    drop(held);
    delete().await.unwrap();
    assert!(env.t.host.store().card(&id).is_none());
    env.t.host.shutdown().await;
}
