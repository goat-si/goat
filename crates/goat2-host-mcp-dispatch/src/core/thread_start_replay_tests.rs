//! A keyed `thread.start` replayed after its child was settled `not_started` (P0-03.3 follow-up,
//! coordinator; GOAT 1 records a failed attempt per delegation, `Orchestrator.ts:9160-9253`).
//! The replay answers the recorded result and never sends the task into that child.

use crate::HostMcp as _;
use std::sync::Arc;

use goat2_contracts::{
    ChildReported, ChildResultStatus, ChildStarted, EngineConfig, ItemId, LogEvent, ModelSelection,
    ParentRef, RunId, RuntimeMode, ThreadCursor, ThreadId, ThreadKind,
};

use crate::api::{Caller, McpHost, SurfaceResult, thread_start_input};
use crate::core::commands::{NewThread, create_thread, create_thread_with_workspace};
use crate::core::{Host, HostOptions};
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::{LaneAStore, ThreadStore};

const KEY: &str = "replay-after-not-started";

pub(super) fn engine(dir: &tempfile::TempDir) -> EngineConfig {
    EngineConfig {
        additional_workspace_roots: None,
        interaction_mode: None,
        provider_instance_id: "codex".into(),
        model_selection: ModelSelection {
            instance_id: "codex".into(),
            model: "gpt-5.3-codex".into(),
            options: None,
        },
        runtime_mode: RuntimeMode::Auto,
        cwd: dir.path().display().to_string(),
    }
}

pub(super) fn host_with_parent() -> (tempfile::TempDir, Host, Caller) {
    let dir = tempfile::tempdir().unwrap();
    let store: Arc<dyn ThreadStore> = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
    let opts = HostOptions::new(
        dir.path().to_path_buf(),
        1,
        "ui-token".into(),
        dir.path().display().to_string(),
    );
    let fake = Arc::new(FakeEngine::new(FakeScript::default()));
    let host = Host::open(opts, store, fake, StallRecorder::open(dir.path()).unwrap()).unwrap();
    let parent = create_thread(
        &host,
        None,
        NewThread {
            project_id: None,
            kind: ThreadKind::User,
            side_chat_of: None,
            title: "Parent".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            engine: engine(&dir),
            bot_work_kind: None,
        },
    )
    .unwrap();
    let run_id = RunId::new("run_parent_1");
    host.runtime_update(&parent.id, |rt| {
        rt.kind = Some(ThreadKind::User);
        rt.active_run = Some(run_id.clone());
        rt.session_alive = true;
        rt.process_generation = 1;
    });
    let caller = Caller {
        process_generation: 1,
        thread_id: parent.id.clone(),
        run_id,
        kind: ThreadKind::User,
    };
    (dir, host, caller)
}

/// The child a keyed `thread.start` of `caller` names, made with a worktree workspace that is
/// still `preparing` and no input; the parent recorded it started.
fn half_made_child(host: &Host, dir: &tempfile::TempDir, caller: &Caller) -> ThreadId {
    let id = ThreadId::new(format!(
        "thr_{}",
        crate::util::stable_id(&[caller.thread_id.as_str(), "thread.start", KEY])
    ));
    let by_item_id = ItemId::new(format!("mcp:{}:thread.start:{KEY}", caller.run_id));
    let strategy = goat2_contracts::WorkspaceStrategy::Worktree {
        base_ref: Some(goat2_contracts::GitRefName::parse("HEAD").unwrap()),
        branch: None,
        start_from_origin: Some(false),
        submodules: None,
        repo_url: None,
        github_repo: None,
    };
    create_thread_with_workspace(
        host,
        Some(id.clone()),
        NewThread {
            project_id: None,
            kind: ThreadKind::Worker,
            side_chat_of: None,
            title: "Child".into(),
            bot_id: None,
            parent: Some(ParentRef {
                thread_id: caller.thread_id.clone(),
                by_item_id: by_item_id.clone(),
                wake_policy: Default::default(),
            }),
            launched_by: None,
            engine: engine(dir),
            bot_work_kind: None,
        },
        Some((dir.path(), strategy)),
    )
    .unwrap();
    host.append(
        &caller.thread_id,
        vec![LogEvent::ChildStarted(ChildStarted {
            child_thread_id: id.clone(),
            task: "Do the thing".into(),
            by_item_id,
        })],
    )
    .unwrap();
    id
}

fn replay_args() -> goat2_contracts::ThreadStartMcpInput {
    let mut args = thread_start_input("Do the thing");
    args.client_request_id = Some(KEY.into());
    args.isolation = Some(goat2_contracts::ThreadStartMcpIsolation::Worktree);
    args
}

fn assert_answered_not_started(
    host: &Host,
    caller: &Caller,
    child: &ThreadId,
    result: SurfaceResult,
) {
    let SurfaceResult::Ok { value, .. } = result else {
        panic!("a replay is answered, got {result:?}");
    };
    assert_eq!(value["deduplicated"], true, "{value}");
    assert_eq!(value["result"]["status"], "not_started", "{value}");
    assert_eq!(
        host.store().fold(child).unwrap().counters.inputs,
        0,
        "the task is never sent into a child settled not started"
    );
    let started = host
        .store()
        .read_after(&caller.thread_id, 0)
        .unwrap()
        .iter()
        .filter(|l| matches!(&l.event, LogEvent::ChildStarted(c) if &c.child_thread_id == child))
        .count();
    assert_eq!(started, 1, "no new registration for the dead child");
}

/// The parent recorded the child `not_started` (a first input refused, the restart walk, the
/// orphan watchdog): a replay with the same key answers that.
#[tokio::test]
async fn a_replay_after_the_parent_recorded_not_started_answers_it() {
    let (dir, host, caller) = host_with_parent();
    let child = half_made_child(&host, &dir, &caller);
    host.append(
        &caller.thread_id,
        vec![LogEvent::ChildReported(ChildReported {
            child_thread_id: child.clone(),
            child_run_id: None,
            status: ChildResultStatus::NotStarted,
            summary: "Child did not start: no input was accepted.".into(),
            child_cursor: ThreadCursor {
                epoch: host.store().card(&child).unwrap().epoch,
                seq: host.store().last_seq(&child).unwrap(),
            },
        })],
    )
    .unwrap();
    let result = host.mcp().thread_start(&caller, replay_args()).await;
    assert_answered_not_started(&host, &caller, &child, result);
}

/// The child itself was settled (its preparation failed with no input ever accepted, as the
/// orphan watchdog or a restart writes it) before the parent's report landed: a replay answers
/// `not_started` too.
#[tokio::test]
async fn a_replay_of_a_child_settled_failed_without_input_answers_not_started() {
    let (dir, host, caller) = host_with_parent();
    let child = half_made_child(&host, &dir, &caller);
    let card = host.store().card(&child).unwrap();
    let events = crate::worktree::wiring::prepared_events(
        &child,
        card.workspace,
        Err(crate::worktree::prepare::PreparationFailure {
            error: "This thread's first message never reached it.".into(),
            can_retry: true,
            reason: goat2_contracts::PreparationFailureReason::Add,
            log: None,
            created: None,
            setup_script_approval: None,
        }),
    );
    host.append(&child, events).unwrap();
    let result = host.mcp().thread_start(&caller, replay_args()).await;
    assert_answered_not_started(&host, &caller, &child, result);
}

/// The orphan watchdog leaves a child alone while its parent holds a child slot (a start in
/// flight). A replay holds one from before it reads what happened to the child until its first
/// input landed, so the watchdog cannot settle the child in between (coordinator P1 (1)).
#[tokio::test]
async fn a_replay_holds_its_parents_child_slot_while_it_decides() {
    let (dir, host, caller) = host_with_parent();
    let child = half_made_child(&host, &dir, &caller);
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    crate::core::commands::MEMORY_TEST_PAUSE
        .lock()
        .unwrap()
        .insert(
            format!("thread-start-replay:{child}"),
            crate::core::commands::MergeTestPause {
                entered: entered_tx,
                release: release_rx,
            },
        );
    let replay_host = host.clone();
    let replay_caller = caller.clone();
    let replay = tokio::spawn(async move {
        replay_host
            .mcp()
            .thread_start(&replay_caller, replay_args())
            .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(10), entered_rx)
        .await
        .unwrap()
        .unwrap();
    let held = host
        .child_reservations_table()
        .lock()
        .unwrap()
        .get(&caller.thread_id)
        .copied()
        .unwrap_or(0);
    let _ = release_tx.send(());
    let result = replay.await.unwrap();
    assert!(
        held > 0,
        "the replay holds a child slot of its parent while it decides"
    );
    let SurfaceResult::Ok { value, .. } = result else {
        panic!("the replay finishes the half-made start, got {result:?}");
    };
    assert_eq!(value["completedSteps"], serde_json::json!(["first input"]));
}

#[tokio::test]
async fn new_worktree_child_rejects_non_repository_before_creation() {
    let (_dir, host, caller) = host_with_parent();
    let before = host.store().cards().len();
    let mut args = thread_start_input("new worktree child");
    args.isolation = Some(goat2_contracts::ThreadStartMcpIsolation::Worktree);
    let result = host.mcp().thread_start(&caller, args).await;
    assert!(
        matches!(result, SurfaceResult::Error { .. }),
        "expected refusal: {result:?}"
    );
    assert_eq!(host.store().cards().len(), before);
}

#[tokio::test]
async fn worktree_child_rejects_explicit_non_repository_and_missing_folder() {
    let (dir, host, caller) = host_with_parent();
    let before = host.store().cards().len();
    for (path, reason) in [
        (dir.path().to_path_buf(), "not_a_git_repository"),
        (dir.path().join("missing"), "folder_missing"),
    ] {
        let mut args = thread_start_input("child");
        args.cwd = Some(path.display().to_string());
        args.isolation = Some(goat2_contracts::ThreadStartMcpIsolation::Worktree);
        let result = host.mcp().thread_start(&caller, args).await;
        let SurfaceResult::Error { error } = result else {
            panic!("expected refusal")
        };
        assert_eq!(error.reason, reason);
        if reason == "not_a_git_repository" {
            assert!(error.message.contains("not one"), "{}", error.message);
            assert!(
                error.message.contains("Pass a cwd inside a repository"),
                "{}",
                error.message
            );
            assert!(!error.retryable);
        } else {
            assert!(error.retryable);
        }
        assert_eq!(host.store().cards().len(), before);
    }
}
