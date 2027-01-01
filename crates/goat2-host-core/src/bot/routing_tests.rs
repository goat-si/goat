// discipline-allow: test-bloat-ratio one test took the place of two of 94 lines, and the count leaves removed lines out
use std::sync::Arc;

use goat2_contracts::{
    EngineConfig, ItemId, LaunchLineage, LaunchLineageKind, LaunchLineageVia, LogEvent,
    ModelSelection, ParentRef, ProjectText, ProviderInstanceId, RequestId, RequestOrigin,
    RuntimeMode, ThreadKind,
};

use super::*;
use crate::core::HostOptions;
use crate::core::commands::{NewThread, create_thread};
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::LaneAStore;

async fn test_host() -> (Host, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let host = Host::open(
        HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
        Arc::new(store),
        Arc::new(fake),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    (host, dir)
}

fn test_engine() -> EngineConfig {
    EngineConfig {
        additional_workspace_roots: None,
        interaction_mode: None,
        provider_instance_id: ProviderInstanceId::new("codex"),
        model_selection: ModelSelection {
            instance_id: ProviderInstanceId::new("codex"),
            model: "gpt-6.1-terra".into(),
            options: None,
        },
        runtime_mode: RuntimeMode::FullAccess,
        cwd: "/tmp".into(),
    }
}

fn open_request(id: &str, kind: RequestKind, summary: &str) -> RequestOpened {
    RequestOpened {
        response_mode: None,
        restart_questions: None,
        resumed_after_restart: None,
        computer_use_app: None,
        code_cell_approval: None,
        opened_at: None,
        request_id: RequestId::new(id),
        run_id: None,
        item_id: None,
        kind,
        summary: summary.into(),
        context: None,
        options: None,
        recommended: None,
        item: None,
        origin: Some(RequestOrigin::Agent),
        expires_at: None,
        secret: None,
        handoff: None,
    }
}

#[tokio::test]
async fn runless_and_launched_requests_are_not_silenced() {
    use crate::push::{doorbell::Doorbell, sign::PushKind};
    let (host, _dir) = test_host().await;
    let parent = host.bots_snapshot()[0].session_thread_id.clone();
    let make = |parent_ref, launched_by| {
        create_thread(
            &host,
            None,
            NewThread {
                project_id: None,
                kind: ThreadKind::User,
                title: "worker".into(),
                bot_id: None,
                parent: parent_ref,
                launched_by,
                side_chat_of: None,
                engine: test_engine(),
                bot_work_kind: None,
            },
        )
        .unwrap()
    };
    let worker = make(
        Some(ParentRef {
            thread_id: parent.clone(),
            by_item_id: ItemId::new("parent-item"),
            wake_policy: Default::default(),
        }),
        None,
    );
    let launched = make(
        None,
        Some(LaunchLineage {
            kind: LaunchLineageKind::Launch,
            thread_id: ProjectText::parse(parent.as_str()).unwrap(),
            environment_id: None,
            environment_label: None,
            thread_title: None,
            via: None,
            work_kind: None,
            run_id: None,
        }),
    );
    let recorded = Arc::new(std::sync::Mutex::new(Vec::new()));
    assert!(
        host.set_doorbell(Doorbell::recording(recorded.clone()))
            .is_ok()
    );
    let mut runless = open_request("runless", RequestKind::Question, "question");
    runless.item_id = Some(ItemId::new("engine-session:runless"));
    host.append(&worker.id, vec![LogEvent::RequestOpened(runless)])
        .unwrap();
    assert_eq!(*recorded.lock().unwrap(), vec![PushKind::NeedsYou]);
    host.append(
        &launched.id,
        vec![LogEvent::RequestOpened(open_request(
            "launched",
            RequestKind::Question,
            "question",
        ))],
    )
    .unwrap();
    assert_eq!(
        *recorded.lock().unwrap(),
        vec![PushKind::NeedsYou, PushKind::NeedsYou]
    );
    host.shutdown().await;
}

/// The question is the parent's while it is being asked and has not answered, and the person's once it can no longer
/// answer. On a Hub, which Stall::Receipt stands for, asking ends only with the parent's whole turn.
#[tokio::test]
async fn a_worker_question_rings_once_and_only_when_its_parent_can_no_longer_answer() {
    use crate::bot::runtime::Stall;
    use crate::core::{commands::ask, test_hosts::make_host_with};
    use crate::engine::{EngineEvent, SteerStatus};
    use crate::push::{doorbell::Doorbell, sign::PushKind};
    use tokio::time::{Duration, timeout};
    let archived = serde_json::json!({"archivedAt":"2026-01-01T00:00:00Z"});
    let lowered = serde_json::json!({"runtimeMode":"approval-required"});
    for (change, joins) in [
        (Some(archived), false),
        (Some(lowered), false),
        (None, false),
        (None, true),
    ] {
        let script = FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        };
        let (host, _dir, fake) = make_host_with(|_| {}, script).await;
        host.bot_admission().stall.set(Stall::Receipt).unwrap();
        let parent = host.bots_snapshot()[0].session_thread_id.clone();
        let set = |change: &serde_json::Value| {
            let changed = serde_json::from_value(change.clone()).unwrap();
            host.append(&parent, vec![LogEvent::ThreadChanged(changed)])
                .unwrap();
        };
        if joins {
            set(&serde_json::json!({"followUpMode":"steer"}));
        }
        let worker = create_thread(
            &host,
            None,
            NewThread {
                project_id: None,
                kind: ThreadKind::Worker,
                title: "worker".into(),
                bot_id: None,
                parent: Some(ParentRef {
                    thread_id: parent.clone(),
                    by_item_id: ItemId::new("parent-item"),
                    wake_policy: Default::default(),
                }),
                launched_by: None,
                side_chat_of: None,
                engine: test_engine(),
                bot_work_kind: None,
            },
        )
        .unwrap();
        let recorded = Arc::new(std::sync::Mutex::new(Vec::new()));
        assert!(
            host.set_doorbell(Doorbell::recording_previews(recorded.clone()))
                .is_ok()
        );
        let until = async |what: &str, done: &dyn Fn() -> bool| {
            let wait = async {
                while !done() {
                    tokio::task::yield_now().await;
                }
            };
            let done = timeout(Duration::from_secs(10), wait).await;
            done.unwrap_or_else(|_| panic!("{what}"));
        };
        let give_work = |text: &'static str| {
            let (host, bot) = (host.clone(), parent.clone());
            let work = NewInput::system(text.into(), text.into());
            tokio::spawn(async move { ask(&host, &bot, |tx| Msg::Input(work, tx)).await });
        };
        give_work("work");
        until("first turn", &|| fake.turn_inputs(&parent).len() == 1).await;
        let request = open_request("worker-question", RequestKind::Question, "question");
        host.append(&worker.id, vec![LogEvent::RequestOpened(request.clone())])
            .unwrap();
        let id = super::super::decisions::item_id(&worker.id, &request);
        let is_parents = || routed_to(&host, &id, false).0 == DecisionRoute::Parent;
        // The parent's thread gets the question, and its first turn ends before the host looks at what the thread said.
        let mut asking = Box::pin(opened(host.clone(), worker.id.clone(), request));
        let sent = std::future::poll_fn(|cx| std::task::Poll::Ready(asking.as_mut().poll(cx)));
        assert!(sent.await.is_pending());
        let noted = || route(&host, &id).is_some_and(|r| r.wake.is_some());
        let fold = || host.store().fold(&parent).unwrap();
        let quiet = || is_parents() && recorded.lock().unwrap().is_empty();
        let once = [(PushKind::NeedsYou, Some("question".to_owned()))];
        let asked;
        if joins {
            // The parent takes the question into the turn at work, reads it and ends without an answer.
            asked = tokio::spawn(asking);
            until("the wake is noted", &noted).await;
            let taken = fold().steered_inputs;
            assert!(taken.len() == 1 && quiet());
            let read = EngineEvent::SteerUpdated {
                turn_id: fake.active_turn(&parent).unwrap(),
                input_ids: vec![taken[0].input_id.clone()],
                status: SteerStatus::Completed,
            };
            assert!(fake.emit(&parent, read));
            until("read", &|| fold().steered_inputs.is_empty()).await;
            assert!(quiet());
            assert!(fake.finish_turn(&parent, "done"));
        } else {
            until("queued", &|| !fold().queued_inputs.is_empty()).await;
            assert!(fake.finish_turn(&parent, "done"));
            until("second turn", &|| fake.turn_inputs(&parent).len() == 2).await;
            assert!(quiet());
            if let Some(change) = change {
                asked = tokio::spawn(asking);
                until("the wake is noted", &noted).await;
                assert!(quiet());
                for _ in 0..2 {
                    set(&change);
                    assert_eq!(*recorded.lock().unwrap(), once);
                }
            } else {
                // The turn with the question ends without an answer, also before the host looks, and the parent works on.
                give_work("more work");
                until("queued again", &|| !fold().queued_inputs.is_empty()).await;
                assert!(fake.finish_turn(&parent, "done"));
                until("third turn", &|| fake.turn_inputs(&parent).len() == 3).await;
                asked = tokio::spawn(asking);
            }
        }
        until("a ring", &|| !recorded.lock().unwrap().is_empty()).await;
        assert!(!is_parents());
        host.shutdown().await;
        let asked = timeout(Duration::from_secs(10), asked).await;
        asked.expect("the asking ends with the host").unwrap();
        assert_eq!(*recorded.lock().unwrap(), once);
    }
}

#[test]
fn runtime_mode_ranks() {
    assert!(exceeds(&RuntimeMode::Auto, &RuntimeMode::FullAccess));
    assert!(!exceeds(&RuntimeMode::FullAccess, &RuntimeMode::Auto));
    assert!(!exceeds(&RuntimeMode::Auto, &RuntimeMode::Auto));
    assert!(exceeds(
        &RuntimeMode::FullAccess,
        &RuntimeMode::Unknown("later".into())
    ));
}

#[tokio::test]
async fn opened_and_unrouted_route_launched_by_thread_launch_and_task_create_to_parent_bot() {
    let (host, _dir) = test_host().await;
    let bot_thread = host.bots_snapshot()[0].session_thread_id.clone();

    // 1. Worker launched via `thread.launch` (`parent: None`, local `launched_by`).
    let launched_card = create_thread(
        &host,
        None,
        NewThread {
            project_id: None,
            kind: ThreadKind::User,
            title: "Launched worker".into(),
            bot_id: None,
            parent: None,
            launched_by: Some(LaunchLineage {
                kind: LaunchLineageKind::Launch,
                thread_id: ProjectText::parse(bot_thread.as_str()).unwrap(),
                environment_id: None,
                environment_label: None,
                thread_title: Some("GOAT".into()),
                via: Some(LaunchLineageVia::ThreadLaunch),
                work_kind: None,
                run_id: None,
            }),
            side_chat_of: None,
            engine: test_engine(),
            bot_work_kind: None,
        },
    )
    .unwrap();
    let recorded = Arc::new(std::sync::Mutex::new(Vec::new()));
    assert!(
        host.set_doorbell(crate::push::doorbell::Doorbell::recording(recorded.clone()))
            .is_ok()
    );
    let req_launch = open_request("req-launch", RequestKind::Decision, "Deploy now?");
    host.append(
        &launched_card.id,
        vec![LogEvent::RequestOpened(req_launch.clone())],
    )
    .unwrap();
    opened(host.clone(), launched_card.id.clone(), req_launch.clone()).await;

    assert_eq!(
        *recorded.lock().unwrap(),
        vec![crate::push::sign::PushKind::NeedsYou],
        "a launched thread request rings once because its engine callback has no direct parent"
    );
    let launch_item_id = super::super::decisions::item_id(&launched_card.id, &req_launch);
    let launch_route = route(&host, &launch_item_id).expect("thread.launch item routed");
    assert_eq!(launch_route.parent, bot_thread);
    assert!(launch_route.wake.is_some());
    assert_eq!(
        routed_to(&host, &launch_item_id, false).0,
        DecisionRoute::Parent
    );
    let wake_key = format!("decision-route:{launch_item_id}");
    assert!(
        host.store()
            .read_after(&bot_thread, 0)
            .unwrap()
            .iter()
            .any(|l| matches!(
                &l.event,
                LogEvent::InputAccepted(i) if i.client_request_id == wake_key
            )),
        "parent bot must receive decision wake from launched_by thread"
    );
    let parent_caller = crate::api::Caller {
        thread_id: bot_thread.clone(),
        run_id: goat2_contracts::RunId::new("run-parent"),
        process_generation: 1,
        kind: ThreadKind::Bot,
    };
    let read_res = super::super::decisions::read(
        &host,
        &parent_caller,
        super::super::decisions::DecisionReadArgs {
            id: launch_item_id.clone(),
            host: None,
        },
    )
    .await;
    assert!(
        matches!(read_res, crate::api::SurfaceResult::Ok { .. }),
        "parent bot must be able to read routed decision from launched_by thread: {read_res:?}"
    );

    // 2. Worker created via local `task.create` lineage (`parent: None`, `launched_by` with
    //    `via: DelegateTask`, `environment_id: None`).
    let task_card = create_thread(
        &host,
        None,
        NewThread {
            project_id: None,
            kind: ThreadKind::Worker,
            title: "Delegated task worker".into(),
            bot_id: None,
            parent: None,
            launched_by: Some(LaunchLineage {
                kind: LaunchLineageKind::Launch,
                thread_id: ProjectText::parse(bot_thread.as_str()).unwrap(),
                environment_id: None,
                environment_label: None,
                thread_title: Some("GOAT".into()),
                via: Some(LaunchLineageVia::DelegateTask),
                work_kind: None,
                run_id: None,
            }),
            side_chat_of: None,
            engine: test_engine(),
            bot_work_kind: None,
        },
    )
    .unwrap();
    let req_task = open_request("req-task", RequestKind::Question, "Which target branch?");
    host.append(
        &task_card.id,
        vec![LogEvent::RequestOpened(req_task.clone())],
    )
    .unwrap();

    // Startup reconciliation (`unrouted`) must discover unrouted open requests on `launched_by`
    // workers before `opened()` runs.
    let pending_unrouted = unrouted(&host);
    assert!(
        pending_unrouted
            .iter()
            .any(|(tid, r, _)| tid == &task_card.id && r.request_id == req_task.request_id),
        "unrouted startup scan must include launched_by workers"
    );

    opened(host.clone(), task_card.id.clone(), req_task.clone()).await;
    let task_item_id = super::super::decisions::item_id(&task_card.id, &req_task);
    let task_route = route(&host, &task_item_id).expect("task.create item routed");
    assert_eq!(task_route.parent, bot_thread);
    assert!(task_route.wake.is_some());
    assert_eq!(
        routed_to(&host, &task_item_id, false).0,
        DecisionRoute::Parent
    );

    // 3. Remote-origin lineage (`environment_id: Some("peer-origin")`) MUST fail closed when
    //    this host's machine identity is unknown or does not match `environment_id`.
    let remote_card = create_thread(
        &host,
        None,
        NewThread {
            project_id: None,
            kind: ThreadKind::Worker,
            title: "Remote peer worker".into(),
            bot_id: None,
            parent: None,
            launched_by: Some(LaunchLineage {
                kind: LaunchLineageKind::Launch,
                thread_id: ProjectText::parse(bot_thread.as_str()).unwrap(),
                environment_id: Some(ProjectText::parse("peer-origin").unwrap()),
                environment_label: Some("origin".into()),
                thread_title: Some("GOAT".into()),
                via: Some(LaunchLineageVia::DelegateTask),
                work_kind: None,
                run_id: None,
            }),
            side_chat_of: None,
            engine: test_engine(),
            bot_work_kind: None,
        },
    )
    .unwrap();
    assert_eq!(parent_thread_id(&host, &remote_card), None);
    let req_remote = open_request("req-remote", RequestKind::Question, "Remote question?");
    host.append(
        &remote_card.id,
        vec![LogEvent::RequestOpened(req_remote.clone())],
    )
    .unwrap();
    assert!(
        !unrouted(&host)
            .iter()
            .any(|(tid, r, _)| tid == &remote_card.id && r.request_id == req_remote.request_id),
        "remote launched_by must not route to a local parent when machine identity is unknown"
    );
    opened(host.clone(), remote_card.id.clone(), req_remote.clone()).await;
    let remote_item_id = super::super::decisions::item_id(&remote_card.id, &req_remote);
    assert!(route(&host, &remote_item_id).is_none());
    let remote_read = super::super::decisions::read(
        &host,
        &parent_caller,
        super::super::decisions::DecisionReadArgs {
            id: remote_item_id,
            host: None,
        },
    )
    .await;
    assert!(
        !remote_read.is_ok(),
        "local parent must not read remote launched_by worker decisions: {remote_read:?}"
    );

    // 4. Direct `parent` takes precedence over `launched_by`, and self-launch is ignored.
    let mut with_both = launched_card.clone();
    let direct_parent = ThreadId::new("t-direct-parent");
    with_both.parent = Some(ParentRef {
        thread_id: direct_parent.clone(),
        by_item_id: ItemId::new("item-1"),
        wake_policy: Default::default(),
    });
    assert_eq!(parent_thread_id(&host, &with_both), Some(direct_parent));

    let mut self_launched = launched_card;
    self_launched.launched_by.as_mut().unwrap().thread_id =
        ProjectText::parse(self_launched.id.as_str()).unwrap();
    assert_eq!(parent_thread_id(&host, &self_launched), None);

    host.shutdown().await;
}

/// After a restart the doorbell never saw a queued message's input.accepted line: the actor names the run's
/// inputs from the durable queue (note_run_inputs, before run.started), so a person's queued message still rings.
#[tokio::test]
async fn a_queued_message_from_before_a_restart_rings_only_when_a_person_wrote_it() {
    use crate::push::sign::PushKind;
    let (host, _dir) = test_host().await;
    let thread = create_thread(
        &host,
        None,
        NewThread {
            project_id: None,
            kind: ThreadKind::User,
            title: "User thread".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            side_chat_of: None,
            engine: test_engine(),
            bot_work_kind: None,
        },
    )
    .unwrap();
    let recorded = Arc::new(std::sync::Mutex::new(Vec::new()));
    assert!(
        host.set_doorbell(crate::push::doorbell::Doorbell::recording(recorded.clone()))
            .is_ok()
    );
    let queued = |input: &str, source: serde_json::Value| -> goat2_contracts::QueuedInput {
        serde_json::from_value(serde_json::json!({
            "inputId": input, "text": "next", "mode": "followup", "source": source
        }))
        .unwrap()
    };
    let run = |run: &str, input: &str| {
        vec![
            LogEvent::RunStarted(goat2_contracts::RunStarted {
                run_id: goat2_contracts::RunId::new(run),
                input_ids: vec![goat2_contracts::InputId::new(input)],
                generation: 1,
                engine_ref: None,
            }),
            serde_json::from_value::<LogEvent>(serde_json::json!({
                "type": "run.finished", "runId": run, "outcome": "completed"
            }))
            .unwrap(),
        ]
    };
    host.note_run_inputs(&[queued("in-system", serde_json::json!({ "kind": "system" }))]);
    host.append(&thread.id, run("run-system", "in-system"))
        .unwrap();
    assert!(recorded.lock().unwrap().is_empty());
    host.note_run_inputs(&[queued("in-person", serde_json::json!({ "kind": "user" }))]);
    host.append(&thread.id, run("run-person", "in-person"))
        .unwrap();
    assert_eq!(*recorded.lock().unwrap(), vec![PushKind::TurnCompleted]);
    host.shutdown().await;
}

#[tokio::test]
async fn usage_limit_never_rings_doorbell_and_badge_hint_counts_open_asks() {
    use crate::push::doorbell::OutputGate;
    let (host, _dir) = test_host().await;
    let thread = create_thread(
        &host,
        None,
        NewThread {
            project_id: None,
            kind: ThreadKind::User,
            title: "User thread".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            side_chat_of: None,
            engine: test_engine(),
            bot_work_kind: None,
        },
    )
    .unwrap();
    let recorded = Arc::new(std::sync::Mutex::new(Vec::new()));
    assert!(
        host.set_doorbell(crate::push::doorbell::Doorbell::recording(recorded.clone()))
            .is_ok()
    );
    let limit = open_request("req-limit", RequestKind::UsageLimit, "Rate limit");
    host.append(&thread.id, vec![LogEvent::RequestOpened(limit)])
        .unwrap();
    assert!(
        recorded.lock().unwrap().is_empty(),
        "UsageLimit must never ring PushKind::NeedsYou"
    );
    let approval = open_request("req-approve", RequestKind::Approval, "Run tests?");
    host.append(&thread.id, vec![LogEvent::RequestOpened(approval)])
        .unwrap();
    assert_eq!(
        *recorded.lock().unwrap(),
        vec![crate::push::sign::PushKind::NeedsYou]
    );
    let gate = host.doorbell_gate();
    assert_eq!(
        gate.badge_hint(crate::push::sign::PushKind::NeedsYou),
        Some(1)
    );
    assert_eq!(
        gate.badge_hint(crate::push::sign::PushKind::BotReply),
        Some(1)
    );
    host.shutdown().await;
}
