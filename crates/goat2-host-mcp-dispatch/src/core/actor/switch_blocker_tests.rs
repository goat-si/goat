use super::*;
use crate::HostMcp as _;
use crate::core::Host;
use crate::engine::EngineEvent;
use crate::engine::TurnStartResult;
use goat2_contracts::InputId;
use goat2_contracts::InputMode;
use goat2_contracts::InputSource;
use goat2_contracts::RequestId;
use goat2_contracts::RequestKind;
use goat2_contracts::RequestOpened;
use goat2_contracts::RunId;
use goat2_contracts::ThreadId;
use goat2_contracts::ThreadKind;
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::oneshot;

fn request(kind: RequestKind, run: Option<&str>, agent: bool) -> RequestOpened {
    RequestOpened {
        response_mode: None,
        restart_questions: None,
        resumed_after_restart: None,
        computer_use_app: None,
        opened_at: None,
        request_id: RequestId::new("req"),
        run_id: run.map(RunId::new),
        item_id: None,
        kind,
        summary: "s".into(),
        context: None,
        options: None,
        recommended: None,
        item: None,
        origin: agent.then_some(goat2_contracts::RequestOrigin::Agent),
        expires_at: None,
        secret: None,
        handoff: None,
        code_cell_approval: None,
    }
}

/// G16: the host answers the store's provider.switched in-flight rules (lane A) before
/// writing, so a refused move never fences the thread.
#[test]
fn the_switch_waits_for_what_the_store_would_refuse() {
    let idle = goat2_contracts::Fold::default();
    assert_eq!(switch_blocker(&idle, true), None);
    let mut running = idle.clone();
    running.active_run_id = Some(RunId::new("run"));
    assert!(switch_blocker(&running, true).unwrap().contains("running"));
    let mut resend = idle.clone();
    resend
        .open_requests
        .push(request(RequestKind::Resend, Some("run"), false));
    assert!(
        switch_blocker(&resend, false)
            .unwrap()
            .contains("Resend or drop")
    );
    let mut signin = idle.clone();
    signin
        .open_requests
        .push(request(RequestKind::Signin, None, false));
    assert!(
        switch_blocker(&signin, true)
            .unwrap()
            .contains("open request")
    );
    // Before the old session ends, its own runless requests are not counted (ending it
    // closes them).
    assert_eq!(switch_blocker(&signin, false), None);
    // A usage limit and an agent's own runless ask do not hold the move (the store's rule).
    let mut others = idle.clone();
    others
        .open_requests
        .push(request(RequestKind::UsageLimit, None, false));
    others
        .open_requests
        .push(request(RequestKind::Question, None, true));
    assert_eq!(switch_blocker(&others, true), None);
}

#[tokio::test]
async fn rapid_same_instance_switch_race_preserves_latest_model_selection() {
    use std::time::Duration;

    use goat2_contracts::{
        ClientFrame, ModelSelection, ProviderInstanceId, ProviderOptionSelection,
        ProviderOptionSelectionValue, RuntimeMode,
    };

    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;

    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let fake = FakeEngine::new(FakeScript::default());
    let opts = HostOptions {
        memory_sample: Duration::from_secs(3600),
        ..HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into())
    };
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(fake.clone()),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();

    host.command(ClientFrame::SetProviderInstance {
        req_id: "r".into(),
        client_request_id: "add-codex-2".into(),
        instance_id: "codex-2".into(),
        driver: "codex".into(),
        acp_agent_id: None,
        enabled: true,
        display_name: Some("Account 2".into()),
        config: Default::default(),
        environment: Vec::new(),
        machine: None,
    })
    .await
    .unwrap();

    let thread_id = host
        .command(ClientFrame::StartThread {
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "r".into(),
            client_request_id: "start-race".into(),
            kind: ThreadKind::User,
            title: Some("switch race".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: ProviderInstanceId::new("codex"),
                model: "gpt-6.1-terra".into(),
                options: None,
            }),
            runtime_mode: Some(RuntimeMode::FullAccess),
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

    tokio::time::timeout(Duration::from_secs(5), async {
        while host
            .store()
            .fold(&thread_id)
            .is_none_or(|f| f.counters.runs == 0 || f.active_run_id.is_some())
        {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("initial turn finished");

    let actor = host.actor(&thread_id).unwrap();
    let first_selection = ModelSelection {
        instance_id: ProviderInstanceId::new("codex-2"),
        model: "gpt-6.1-alpha".into(),
        options: None,
    };
    let second_selection = ModelSelection {
        instance_id: ProviderInstanceId::new("codex-2"),
        model: "gpt-6.1-beta".into(),
        options: Some(vec![ProviderOptionSelection {
            id: "reasoningEffort".into(),
            value: ProviderOptionSelectionValue::Text("high".into()),
        }]),
    };

    // Enqueue both switches back-to-back onto the same actor mailbox: the first moves the
    // thread to `codex-2`, so the second observes `card.engine.provider_instance_id == codex-2`
    // and must preserve `second_selection` instead of dropping it.
    let (tx1, rx1) = oneshot::channel();
    let (tx2, rx2) = oneshot::channel();
    actor
        .send(Msg::SwitchProvider {
            selection: first_selection,
            defer_if_busy: false,
            runtime_mode: None,
            follow_up_mode: None,
            reply: tx1,
        })
        .unwrap();
    actor
        .send(Msg::SwitchProvider {
            selection: second_selection.clone(),
            defer_if_busy: false,
            runtime_mode: Some(RuntimeMode::Auto),
            follow_up_mode: None,
            reply: tx2,
        })
        .unwrap();

    rx1.await.unwrap().expect("first switch succeeds");
    rx2.await.unwrap().expect("second racing switch succeeds");

    let card = host.store().card(&thread_id).unwrap();
    assert_eq!(card.engine.provider_instance_id.as_str(), "codex-2");
    assert_eq!(card.engine.model_selection, second_selection);
    assert_eq!(card.engine.runtime_mode, RuntimeMode::Auto);

    // Even with no accompanying runtime/follow-up mode changes, a same-instance SwitchProvider
    // preserves the new model_selection.
    let third_selection = ModelSelection {
        instance_id: ProviderInstanceId::new("codex-2"),
        model: "gpt-6.1-gamma".into(),
        options: None,
    };
    let (tx3, rx3) = oneshot::channel();
    actor
        .send(Msg::SwitchProvider {
            selection: third_selection.clone(),
            defer_if_busy: false,
            runtime_mode: None,
            follow_up_mode: None,
            reply: tx3,
        })
        .unwrap();
    rx3.await.unwrap().expect("third switch succeeds");
    let card = host.store().card(&thread_id).unwrap();
    assert_eq!(card.engine.model_selection, third_selection);

    host.shutdown().await;
}

#[tokio::test]
async fn non_engine_runless_request_refuses_switch_without_interrupting_active_run() {
    use std::time::Duration;

    use goat2_contracts::{
        ClientFrame, LogEvent, ModelSelection, ProviderInstanceId, RequestId, RequestKind,
        RequestOpened, RuntimeMode, ThreadKind,
    };
    use tokio::sync::oneshot;

    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;

    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let opts = HostOptions {
        memory_sample: Duration::from_secs(3600),
        ..HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into())
    };
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(fake.clone()),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();

    host.command(ClientFrame::SetProviderInstance {
        req_id: "r".into(),
        client_request_id: "add-codex-2-runless".into(),
        instance_id: "codex-2".into(),
        driver: "codex".into(),
        acp_agent_id: None,
        enabled: true,
        display_name: Some("Account 2".into()),
        config: Default::default(),
        environment: Vec::new(),
        machine: None,
    })
    .await
    .unwrap();

    let thread_id = host
        .command(ClientFrame::StartThread {
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "r".into(),
            client_request_id: "start-runless-blocker".into(),
            kind: ThreadKind::User,
            title: Some("runless blocker".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: ProviderInstanceId::new("codex"),
                model: "gpt-6.1-terra".into(),
                options: None,
            }),
            runtime_mode: Some(RuntimeMode::FullAccess),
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

    let mut poll = tokio::time::interval(Duration::from_millis(10));
    tokio::time::timeout(Duration::from_secs(5), async {
        while fake.active_turn(&thread_id).is_none() {
            poll.tick().await;
        }
    })
    .await
    .expect("active turn started");

    host.append(
        &thread_id,
        vec![LogEvent::RequestOpened(RequestOpened {
            response_mode: None,
            restart_questions: None,
            resumed_after_restart: None,
            computer_use_app: None,
            opened_at: None,
            request_id: RequestId::new("req-host-runless"),
            run_id: None,
            item_id: None,
            kind: RequestKind::Question,
            summary: "Host question".into(),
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
    .expect("append non-engine runless request");

    let actor = host.actor(&thread_id).unwrap();
    let (tx, rx) = oneshot::channel();
    actor
        .send(Msg::SwitchProvider {
            selection: ModelSelection {
                instance_id: ProviderInstanceId::new("codex-2"),
                model: "gpt-6.1-alpha".into(),
                options: None,
            },
            defer_if_busy: false,
            runtime_mode: None,
            follow_up_mode: None,
            reply: tx,
        })
        .unwrap();

    let err = rx
        .await
        .unwrap()
        .expect_err("switch must be refused while a non-engine runless request is open");
    assert_eq!(err.code, crate::api::Reason::InvalidRequest);
    assert!(
        err.message.contains("Answer the open request"),
        "unexpected refusal message: {}",
        err.message
    );
    assert!(
        fake.active_turn(&thread_id).is_some(),
        "active engine turn must not be interrupted when switch is refused"
    );
    assert!(
        host.store()
            .fold(&thread_id)
            .unwrap()
            .active_run_id
            .is_some(),
        "active run must remain running"
    );

    fake.finish_turn(&thread_id, "done");
    host.shutdown().await;
}

#[tokio::test]
async fn goal_control_clears_pending_state_on_cancel_switch_and_allows_held_cold_thread() {
    use std::time::Duration;

    use goat2_contracts::{
        ClientFrame, GoalControlAction, InputMode, ModelSelection, ProviderGoalStatus,
        ProviderInstanceId, RuntimeMode, ThreadKind,
    };
    use tokio::sync::oneshot;

    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;

    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let opts = HostOptions {
        max_runs: Some(1),
        idle_stop: Duration::from_millis(120),
        memory_sample: Duration::from_secs(3600),
        ..HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into())
    };
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(fake.clone()),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();

    host.command(ClientFrame::SetProviderInstance {
        req_id: "r".into(),
        client_request_id: "add-codex-2-goal".into(),
        instance_id: "codex-2".into(),
        driver: "codex".into(),
        acp_agent_id: None,
        enabled: true,
        display_name: Some("Account 2".into()),
        config: Default::default(),
        environment: Vec::new(),
        machine: None,
    })
    .await
    .unwrap();

    let start_thread = |cid: &str, title: &str| {
        let host = host.clone();
        let cid = cid.to_owned();
        let title = title.to_owned();
        async move {
            host.command(ClientFrame::StartThread {
                context_records: None,
                interaction_mode: None,
                attachments: None,
                machine: None,
                req_id: format!("req-{cid}"),
                client_request_id: cid,
                kind: ThreadKind::User,
                title: Some(title),
                bot_id: None,
                parent: None,
                side_chat_of: None,
                model_selection: Some(ModelSelection {
                    instance_id: ProviderInstanceId::new("codex"),
                    model: "gpt-6.1-terra".into(),
                    options: None,
                }),
                runtime_mode: Some(RuntimeMode::FullAccess),
                cwd: Some("/tmp".into()),
                text: Some("hello".into()),
                mode: None,
                workspace_strategy: None,
                project_id: None,
            })
            .await
            .unwrap()
            .thread_id
            .unwrap()
        }
    };

    // Start target thread B, finish its initial turn so it has engine_ref and goes idle.
    let thread_b = start_thread("start-goal-b", "goal target").await;
    tokio::time::timeout(Duration::from_secs(5), async {
        while fake.active_turn(&thread_b).is_none() {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("thread B started");
    fake.finish_turn(&thread_b, "b-done");
    tokio::time::timeout(Duration::from_secs(5), async {
        while host
            .store()
            .fold(&thread_b)
            .is_none_or(|f| f.counters.runs == 0 || f.active_run_id.is_some())
        {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("thread B finished initial turn");

    // Occupy the sole run slot with thread A so thread B's GoalControl(Resume) parks in WaitingPermit.
    let thread_a = start_thread("start-goal-a", "slot holder").await;
    tokio::time::timeout(Duration::from_secs(5), async {
        while fake.active_turn(&thread_a).is_none() {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("thread A holds sole permit");

    let actor_b = host.actor(&thread_b).unwrap();

    // 1) CancelTask while GoalControl is in WaitingPermit must fail the pending reply cleanly
    //    and clear pending_goal_control so it never leaks or blocks later requests.
    let (goal_tx1, goal_rx1) = oneshot::channel();
    actor_b
        .send(Msg::GoalControl {
            action: GoalControlAction::Resume,
            reply: goal_tx1,
        })
        .unwrap();
    let (cancel_tx, cancel_rx) = oneshot::channel();
    actor_b
        .send(Msg::CancelTask {
            reason: Some("cancel pending goal".into()),
            stopped_by: None,
            hold: false,
            reply: cancel_tx,
        })
        .unwrap();
    let cancel_out = cancel_rx.await.unwrap().expect("cancel succeeds");
    assert!(cancel_out.cancelled);
    let goal_res1 = tokio::time::timeout(Duration::from_secs(2), goal_rx1)
        .await
        .expect("pending goal control must not hang on CancelTask")
        .unwrap();
    assert!(
        goal_res1.is_err(),
        "cancelled GoalControl should return refusal"
    );

    // 2) SwitchProvider while GoalControl is in WaitingPermit must also fail the pending reply
    //    cleanly and clear pending_goal_control.
    let (goal_tx2, goal_rx2) = oneshot::channel();
    actor_b
        .send(Msg::GoalControl {
            action: GoalControlAction::Resume,
            reply: goal_tx2,
        })
        .unwrap();
    let (switch_tx, switch_rx) = oneshot::channel();
    actor_b
        .send(Msg::SwitchProvider {
            selection: ModelSelection {
                instance_id: ProviderInstanceId::new("codex-2"),
                model: "gpt-6.1-alpha".into(),
                options: None,
            },
            defer_if_busy: false,
            runtime_mode: None,
            follow_up_mode: None,
            reply: switch_tx,
        })
        .unwrap();
    switch_rx
        .await
        .unwrap()
        .expect("switch succeeds while WaitingPermit");
    let goal_res2 = tokio::time::timeout(Duration::from_secs(2), goal_rx2)
        .await
        .expect("pending goal control must not hang on SwitchProvider")
        .unwrap();
    assert!(
        goal_res2.is_err(),
        "interrupted GoalControl should return refusal"
    );

    // Release thread A's permit and verify a fresh thread C (held + cold after idle_stop)
    // can still run 1-click GoalControl without being blocked by `self.held` or DiskStartSlot.
    fake.finish_turn(&thread_a, "a-done");
    tokio::time::timeout(Duration::from_secs(5), async {
        while host
            .store()
            .fold(&thread_a)
            .is_none_or(|f| f.counters.runs == 0 || f.active_run_id.is_some())
        {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("thread A finished");

    let thread_c = start_thread("start-goal-c", "held cold thread").await;
    tokio::time::timeout(Duration::from_secs(5), async {
        while fake.active_turn(&thread_c).is_none() {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("thread C started");
    // Queue a follow-up input and Stop thread C so `self.held == true`, then wait for idle_stop
    // so its engine session exits (cold thread with held queue).
    host.command(ClientFrame::SendInput {
        req_id: "req-c-q".into(),
        client_request_id: "cid-c-q".into(),
        thread_id: thread_c.clone(),
        text: "queued follow-up".into(),
        mode: InputMode::Followup,
        model_override: None,
        workspace_strategy: None,
        context_records: None,
        attachments: None,
        machine: None,
    })
    .await
    .unwrap();
    host.command(ClientFrame::StopThread {
        req_id: "req-c-stop".into(),
        client_request_id: "cid-c-stop".into(),
        thread_id: thread_c.clone(),
        machine: None,
    })
    .await
    .unwrap();
    fake.finish_turn(&thread_c, "c-stopped");
    tokio::time::timeout(Duration::from_secs(5), async {
        while host
            .store()
            .fold(&thread_c)
            .is_none_or(|f| f.active_run_id.is_some())
            || host
                .runtime_of(&thread_c)
                .is_some_and(|rt| rt.session_alive)
        {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("thread C stopped and cold");

    // Cold 1-click Pause on the held thread must succeed cleanly (never blocked by `self.held`).
    let paused = host
        .command(ClientFrame::GoalControl {
            req_id: "req-c-pause".into(),
            client_request_id: "cid-c-pause".into(),
            thread_id: thread_c.clone(),
            action: GoalControlAction::Pause,
            machine: None,
        })
        .await
        .expect("cold goal pause on held thread succeeds");
    assert_eq!(
        paused
            .goal_control
            .as_ref()
            .and_then(|r| r.goal.as_ref())
            .map(|g| g.status.clone()),
        Some(ProviderGoalStatus::Paused)
    );

    host.shutdown().await;
}

#[tokio::test]
async fn deferred_bot_switch_interaction_mode_survives_provider_disable() {
    use std::collections::BTreeMap;
    use std::time::Duration;

    use goat2_contracts::{
        BotRole, ClientFrame, ModelSelection, ProviderInstanceId, ProviderProbeResult,
        ServerProviderModel, ThreadStatus,
    };

    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::EngineFactory;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;

    fn probe(slug: &str) -> ProviderProbeResult {
        let models: Vec<ServerProviderModel> = serde_json::from_value(serde_json::json!([{
            "slug": slug,
            "name": slug.to_uppercase(),
            "isCustom": false,
            "isDefault": true,
            "capabilities": null,
        }]))
        .unwrap();
        serde_json::from_value(serde_json::json!({
            "installed": true,
            "version": "1.0",
            "status": "ready",
            "auth": { "status": "authenticated" },
            "models": models,
            "checkedAt": "2026-12-02T00:00:00Z",
        }))
        .unwrap()
    }

    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let codex = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    codex.set_supports_plan_mode(true);
    codex.set_probe(Ok(probe("gpt-6.1-terra")));
    let cursor = FakeEngine::new(FakeScript::default());
    cursor.set_supports_plan_mode(false);
    cursor.set_probe(Ok(probe("cursor-model")));
    let factories: BTreeMap<String, Arc<dyn EngineFactory>> = [
        (
            "codex".to_owned(),
            Arc::new(codex.clone()) as Arc<dyn EngineFactory>,
        ),
        (
            "cursor".to_owned(),
            Arc::new(cursor) as Arc<dyn EngineFactory>,
        ),
    ]
    .into_iter()
    .collect();
    let opts = HostOptions {
        plan_mode_enabled: true,
        memory_sample: Duration::from_secs(3600),
        ..HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into())
    };
    let host = Host::open_with_factories(
        opts,
        Arc::new(store),
        factories,
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    host.command(ClientFrame::RefreshProviders {
        cwd: None,
        req_id: "r".into(),
        client_request_id: "rp-drop".into(),
        instance_id: None,
        refresh_models: None,
        machine: None,
    })
    .await
    .unwrap();

    let main = host
        .bots_snapshot()
        .into_iter()
        .find(|b| b.role == BotRole::Main)
        .unwrap();
    let tid = main.session_thread_id.clone();

    host.command(ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "r".into(),
        client_request_id: "drop-in-1".into(),
        thread_id: tid.clone(),
        text: "busy on codex".into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        model_override: None,
    })
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while codex.active_turn(&tid).is_none() {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("codex turn active");

    // Enter Plan on the supported provider before deferring a switch.
    host.command(ClientFrame::ChangeThread {
        machine: None,
        req_id: "r".into(),
        client_request_id: "codex-plan-change".into(),
        thread_id: tid.clone(),
        model_selection: None,
        runtime_mode: None,
        interaction_mode: Some(goat2_contracts::ProviderInteractionMode::Plan),
        follow_up_mode: None,
    })
    .await
    .unwrap();

    // Defer a switch to cursor while codex is running.
    host.command(ClientFrame::UpdateBot {
        runtime_mode: None,
        machine: None,
        tools: None,
        req_id: "r".into(),
        client_request_id: "drop-ub-1".into(),
        bot_id: main.bot_id.clone(),
        name: None,
        purpose: None,
        face: None,
        default_model_selection: Some(ModelSelection {
            instance_id: ProviderInstanceId::new("cursor"),
            model: "cursor-model".into(),
            options: None,
        }),
        instructions: None,
        exclude_shared_memory: None,
        final_confirm: None,
        capabilities: None,
        approved_fallbacks: None,
    })
    .await
    .unwrap();

    let refusal = host
        .command(ClientFrame::ChangeThread {
            machine: None,
            req_id: "r".into(),
            client_request_id: "deferred-plan-change".into(),
            thread_id: tid.clone(),
            model_selection: Some(ModelSelection {
                instance_id: ProviderInstanceId::new("cursor"),
                model: "cursor-model".into(),
                options: None,
            }),
            runtime_mode: None,
            interaction_mode: Some(goat2_contracts::ProviderInteractionMode::Plan),
            follow_up_mode: None,
        })
        .await
        .unwrap_err();
    assert_eq!(refusal.reason, "not_allowed");
    assert_eq!(
        host.store().card(&tid).unwrap().engine.interaction_mode,
        Some(goat2_contracts::ProviderInteractionMode::Plan)
    );

    // Disable cursor before the active turn finishes.
    host.command(ClientFrame::SetProviderInstance {
        req_id: "r".into(),
        client_request_id: "drop-disable-cursor".into(),
        instance_id: "cursor".into(),
        driver: "cursor".into(),
        acp_agent_id: None,
        enabled: false,
        display_name: None,
        config: Default::default(),
        environment: Vec::new(),
        machine: None,
    })
    .await
    .unwrap();

    // Finish the turn: the thread stays on codex in Plan, while the person's cursor pick
    // stays the bot's default and its switch stays pending until cursor is back (no silent
    // downgrade, PRD v3 invariant 1: bot/registry.rs sync_bot_after_deferred_switch).
    let cursor_pick = ModelSelection {
        instance_id: ProviderInstanceId::new("cursor"),
        model: "cursor-model".into(),
        options: None,
    };
    assert!(codex.finish_turn(&tid, "done on codex"));
    tokio::time::timeout(Duration::from_secs(5), async {
        while host.store().card(&tid).unwrap().status != ThreadStatus::Idle {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("turn finished on codex");

    let card = host.store().card(&tid).unwrap();
    assert_eq!(card.engine.provider_instance_id.as_str(), "codex");
    assert_eq!(
        card.engine.interaction_mode,
        Some(goat2_contracts::ProviderInteractionMode::Plan)
    );
    assert_eq!(
        host.bot(&main.bot_id).unwrap().default_model_selection,
        cursor_pick
    );
    assert_eq!(
        crate::bot::registry::persisted_pending_deferred_switch(&host, &card),
        Some(cursor_pick)
    );
    host.shutdown().await;
}

#[tokio::test]
async fn engine_start_injects_goat_scratch_into_launch_env() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let home = tmp.path().join("home");
    let root = tmp.path().join("repo");
    let wt = tmp.path().join("worktrees/repo/feat-scratch");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&wt).unwrap();

    let (store, _) = crate::store::LaneAStore::open(&data).unwrap();
    let fake = Arc::new(crate::engine::fake::FakeEngine::new(
        crate::engine::fake::FakeScript::default(),
    ));
    let mut opts =
        crate::core::HostOptions::new(data.clone(), 1, "t".into(), wt.display().to_string());
    opts.skills_home_dir = Some(home.clone());
    let host = crate::core::Host::open(
        opts,
        Arc::new(store),
        fake.clone(),
        crate::stall::StallRecorder::open(&data).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();

    let tid = ThreadId::new("thr-engine-scratch");
    host.create(
        &tid,
        goat2_contracts::ThreadCreated {
            capability_ceiling: None,
            kind: ThreadKind::User,
            title: "Engine Scratch".into(),
            project_id: None,
            bot_id: None,
            parent: None,
            launched_by: None,
            side_chat_of: None,
            forked_from: None,
            engine_ref: None,
            workspace: Some(goat2_contracts::ThreadWorkspace {
                mode: goat2_contracts::ThreadEnvMode::Worktree,
                root: root.display().to_string(),
                worktree_path: Some(wt.display().to_string()),
                branch: Some("feat-scratch".into()),
                base_ref: Some("main".into()),
                managed: true,
                preparation: None,
                note: None,
                repository: None,
                same_repository: None,
            }),
            client_request_id: None,
            request_hash: None,
            engine: goat2_contracts::EngineConfig {
                interaction_mode: None,
                provider_instance_id: "codex".into(),
                model_selection: goat2_contracts::ModelSelection {
                    instance_id: "codex".into(),
                    model: "m".into(),
                    options: None,
                },
                runtime_mode: goat2_contracts::RuntimeMode::FullAccess,
                cwd: wt.display().to_string(),
            },
            follow_up_mode: goat2_contracts::FollowUpMode::Steer,
            bot_work_kind: None,
        },
    )
    .unwrap();

    let _ack = crate::core::commands::ask(&host, &tid, |tx| {
        Msg::Input(
            NewInput {
                context_records: Vec::new(),
                created_by: None,
                sender_thread_id: None,
                creation_source: None,
                from: InputSource::User,
                kind: None,
                source: None,
                request_hash: None,
                mode: Some(InputMode::Followup),
                text: "check scratch".into(),
                attachments: Vec::new(),
                client_request_id: "engine-scratch-1".into(),
                caller_run: None,
                target_boundary: None,
                model_override: None,
            },
            tx,
        )
    })
    .await
    .unwrap();

    let deadline = Instant::now() + std::time::Duration::from_secs(10);
    while Instant::now() < deadline && fake.start_targets().is_empty() {
        // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let target = fake
        .start_targets()
        .into_iter()
        .next()
        .flatten()
        .expect("engine start target must be captured");
    let launch = target
        .launch
        .expect("engine launch spec must include GOAT_SCRATCH");
    let expected = crate::worktree::directory::resolve_worktree_scratch_dir(
        Some(&home),
        &data.join("worktrees"),
        &wt,
    )
    .unwrap();
    assert_eq!(
        launch.env.get("GOAT_SCRATCH").map(String::as_str),
        Some(expected.to_string_lossy().as_ref())
    );
    assert!(expected.is_dir());

    // Non-worktree threads (no worktree_path) must not create unmanaged scratch dirs.
    assert_eq!(
        resolve_thread_scratch_dir(None, home.to_str().unwrap(), Some(&home), &data),
        None
    );

    host.shutdown().await;
}

/// P0-01.8 review r1 P1: the bot brief's standing notes, gathered before the person turned
/// memory off, are taken out of the turn before it is sent.
#[tokio::test]
async fn a_bot_brief_drops_its_notes_when_memory_is_turned_off_before_the_send() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::FakeEngine;
    use goat2_contracts::{ClientFrame, InputMode};
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let fake = Arc::new(FakeEngine::new(Default::default()));
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions {
            bot_runtime: Some(goat2_host_bot::BotService::FACTORY),
            ..HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into())
        },
        Arc::new(store),
        fake.clone(),
        crate::stall::StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    let main = host.bots_snapshot()[0].clone();
    // A legacy standing note, not yet migrated: the session's L1 does not carry it, so the
    // brief's Standing notes deliver it (the brief migrates it as it reads it).
    let legacy = crate::bot::notes::legacy_notes_path(dir.path(), main.bot_id.as_str());
    crate::bot::notes::append(&legacy, "NOTE_FENCED_BY_PAUSE", "2026-12-01", None, None).unwrap();
    let tid = main.session_thread_id.clone();
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    super::super::commands::MEMORY_TEST_PAUSE
        .lock()
        .unwrap()
        .insert(
            format!("recall-pause:{tid}"),
            super::super::commands::MergeTestPause {
                entered: entered_tx,
                release: release_rx,
            },
        );
    host.command(ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "r".into(),
        client_request_id: "bot-notes-pause-1".into(),
        thread_id: tid.clone(),
        text: "deploy now please".into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        model_override: None,
    })
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(10), entered_rx)
        .await
        .expect("the turn was prepared")
        .unwrap();
    host.secrets_state().memory().update_settings(false, false);
    release_tx.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while fake.active_turn(&tid).is_none() {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the turn started");
    let turn = fake.turn_texts(&tid)[0].clone();
    assert!(
        !turn.contains("NOTE_FENCED_BY_PAUSE"),
        "bot notes sent after memory was turned off: {turn}"
    );
    assert!(turn.contains("## Standing notes\n(none)"), "{turn}");
    assert!(turn.contains("deploy now please"), "{turn}");
    host.shutdown().await;
}

#[tokio::test]
async fn personal_memory_revocation_during_a_running_turn_withholds_shared_memory() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::FakeEngine;
    use goat2_contracts::{ClientFrame, InputMode};
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("memory")).unwrap();
    std::fs::write(
        dir.path().join("memory/USER.md"),
        "- SHARED_CAPABILITY_FENCE\n",
    )
    .unwrap();
    let fake = Arc::new(FakeEngine::new(Default::default()));
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
        Arc::new(store),
        fake.clone(),
        crate::stall::StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    let main = host.bots_snapshot()[0].clone();
    let legacy = crate::bot::notes::legacy_notes_path(dir.path(), main.bot_id.as_str());
    crate::bot::notes::append(&legacy, "NOTE_CAPABILITY_FENCE", "2026-12-01", None, None).unwrap();
    let tid = main.session_thread_id.clone();
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    super::super::commands::MEMORY_TEST_PAUSE
        .lock()
        .unwrap()
        .insert(
            format!("recall-pause:{tid}"),
            super::super::commands::MergeTestPause {
                entered: entered_tx,
                release: release_rx,
            },
        );
    host.command(ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "r".into(),
        client_request_id: "cap-fence-send".into(),
        thread_id: tid.clone(),
        text: "deploy now please".into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        model_override: None,
    })
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(10), entered_rx)
        .await
        .expect("turn prepared")
        .unwrap();
    let initial = fake
        .start_instructions()
        .last()
        .cloned()
        .flatten()
        .unwrap()
        .append_system_prompt
        .unwrap();
    assert!(
        initial.contains("SHARED_CAPABILITY_FENCE"),
        "the initial session must carry the shared memory"
    );
    let mut caps = goat2_contracts::bot::BotSessionCapabilities::PERSONAL_CAPABILITIES;
    caps.personal_memory = false;
    let bot_id = main.bot_id.clone();
    let updating_host = host.clone();
    let update = tokio::spawn(async move {
        updating_host
            .command(ClientFrame::UpdateBot {
                runtime_mode: None,
                machine: None,
                req_id: "cap-update".into(),
                client_request_id: "cap-update".into(),
                bot_id,
                name: None,
                purpose: None,
                face: None,
                default_model_selection: None,
                instructions: None,
                exclude_shared_memory: None,
                final_confirm: None,
                capabilities: Some(caps),
                tools: None,
                approved_fallbacks: None,
            })
            .await
    });
    tokio::time::timeout(Duration::from_secs(10), async {
        while host
            .bot(&main.bot_id)
            .unwrap()
            .capabilities
            .is_none_or(|caps| caps.personal_memory)
        {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    release_tx.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(10), update)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    // Queue the next message while the capability stop still holds the queue: accepted on an idle
    // thread it stays a queued follow-up and starts its own turn on the fresh session. Sent after
    // the resume, it could land while the replayed turn runs and be steered into it; a steer
    // racing that turn's end is held behind a resend request and never starts a fresh turn.
    host.command(ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "after-cap".into(),
        client_request_id: "after-cap".into(),
        thread_id: tid.clone(),
        text: "deploy after revocation".into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        model_override: None,
    })
    .await
    .unwrap();
    host.command(ClientFrame::ResumeQueue {
        machine: None,
        req_id: "resume-after-cap".into(),
        client_request_id: "resume-after-cap".into(),
        thread_id: tid.clone(),
        expected_queue_revision: None,
    })
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while !fake
            .turn_texts(&tid)
            .iter()
            .any(|text| text.contains("deploy after revocation"))
        {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("fresh turn started");
    let turns = fake.turn_texts(&tid);
    assert!(
        turns
            .iter()
            .all(|turn| !turn.contains("SHARED_CAPABILITY_FENCE"))
    );
    let turn = turns.last().unwrap().clone();
    let current = fake
        .start_instructions()
        .last()
        .cloned()
        .flatten()
        .unwrap()
        .append_system_prompt
        .unwrap();
    assert!(
        !current.contains("SHARED_CAPABILITY_FENCE"),
        "revoked shared memory remained in the current session"
    );
    assert!(
        current.contains("NOTE_CAPABILITY_FENCE") || turn.contains("NOTE_CAPABILITY_FENCE"),
        "bot-local note should remain available"
    );
    assert!(turn.contains("deploy after revocation"));
    host.shutdown().await;
}

/// P0-01.8 (v1 #3973): the user turns memory off while the per-turn recall runs (the await
/// before the send) or while the engine session is prepared: that memory is not sent. The
/// turn reaches the engine without `<recalled_memories>` and the session starts without the
/// `<goat_memory>` block. Holds at the test pause points after each gather.
#[tokio::test]
async fn memory_turned_off_before_the_send_is_not_sent() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::FakeEngine;
    use goat2_contracts::{
        ClientFrame, InputMode, ModelSelection, ProviderInstanceId, RuntimeMode,
    };
    use std::time::Duration;

    for at_start in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let mem_root = dir.path().join("memory");
        std::fs::create_dir_all(mem_root.join("projects")).unwrap();
        std::fs::write(
            mem_root.join("USER.md"),
            "- Prefers Rust and strict gates.\n",
        )
        .unwrap();
        std::fs::write(
                mem_root.join("projects/goat2.md"),
                "---\nid: 01JE9ACTOR0000000000000002\nkind: project\n---\n\n## Current\n<!-- fact:goat2.sync observed:2026-12-01 src:user -->\n- Pen 2 memory sync mounts exclusively on /mesh/memory with PeerCapability::MemorySync.\n",
            )
            .unwrap();
        let fake = Arc::new(FakeEngine::new(Default::default()));
        let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
            Arc::new(store),
            fake.clone(),
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        host.secrets_state().memory().rebuild_index().await.unwrap();
        let created = host
            .command(ClientFrame::StartThread {
                context_records: None,
                interaction_mode: None,
                attachments: None,
                machine: None,
                req_id: "r".into(),
                client_request_id: "mem-off-create".into(),
                kind: ThreadKind::User,
                title: Some("Memory off".into()),
                bot_id: None,
                parent: None,
                side_chat_of: None,
                model_selection: Some(ModelSelection {
                    instance_id: ProviderInstanceId::new("codex"),
                    model: "gpt-5".into(),
                    options: None,
                }),
                runtime_mode: Some(RuntimeMode::FullAccess),
                cwd: Some("/tmp".into()),
                text: None,
                mode: None,
                workspace_strategy: None,
                project_id: None,
            })
            .await
            .unwrap();
        let tid = created.thread_id.unwrap();
        let key = if at_start {
            format!("start-memory-pause:{tid}")
        } else {
            format!("recall-pause:{tid}")
        };
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        super::super::commands::MEMORY_TEST_PAUSE
            .lock()
            .unwrap()
            .insert(
                key,
                super::super::commands::MergeTestPause {
                    entered: entered_tx,
                    release: release_rx,
                },
            );
        host.command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "r".into(),
            client_request_id: "mem-off-in-1".into(),
            thread_id: tid.clone(),
            text: "Where does Pen 2 memory sync mount?".into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            model_override: None,
        })
        .await
        .unwrap();
        tokio::time::timeout(Duration::from_secs(10), entered_rx)
            .await
            .expect("the memory was gathered")
            .unwrap();
        // The person turns memory off (Settings), after the memory was gathered.
        let generation = host.secrets_state().memory().policy_generation();
        host.secrets_state().memory().update_settings(false, false);
        assert_ne!(
            host.secrets_state().memory().policy_generation(),
            generation
        );
        release_tx.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(10), async {
            while fake.active_turn(&tid).is_none() {
                // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the turn started");
        let turn = fake.turn_texts(&tid)[0].clone();
        let instructions = fake.start_instructions()[0]
            .as_ref()
            .and_then(|i| i.append_system_prompt.clone())
            .unwrap_or_default();
        if at_start {
            assert!(
                !instructions.contains("<goat_memory") && !instructions.contains("Prefers Rust"),
                "session started with memory after it was turned off: {instructions}"
            );
        } else {
            // The session started before the change carried `<goat_memory>`: the turn goes
            // on a fresh session without it (coordinator decision 2026-12-04).
            assert!(instructions.contains("<goat_memory"), "{instructions}");
            assert_turn_on_a_fresh_session_without_memory(&fake, &tid);
            assert!(
                !turn.contains("<recalled_memories") && !turn.contains("/mesh/memory"),
                "turn sent recalled memory after memory was turned off: {turn}"
            );
            assert!(
                turn.contains("Where does Pen 2 memory sync mount?"),
                "{turn}"
            );
        }
        host.shutdown().await;
    }
}

/// P0-01.8: turning memory off while a provider write that carries memory is admitted (it
/// holds the send fence) waits for it; when it does not finish within the bound the change is
/// refused and nothing moves (going on unfenced could let it deliver after "off").
#[tokio::test]
async fn memory_off_is_refused_while_an_admitted_memory_write_does_not_finish() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::FakeEngine;
    use goat2_contracts::ClientFrame;

    let dir = tempfile::tempdir().unwrap();
    let fake = Arc::new(FakeEngine::new(Default::default()));
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
        Arc::new(store),
        fake,
        crate::stall::StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    let memory_off = |id: &str| -> ClientFrame {
        serde_json::from_value(serde_json::json!({
            "type": "update_settings",
            "reqId": "r",
            "clientRequestId": id,
            "memoryEnabled": false
        }))
        .unwrap()
    };
    assert!(host.settings_store().get().memory_enabled);
    let generation = host.secrets_state().memory().policy_generation();
    let admitted = host.secrets_state().memory().send_fence_read().await;
    let refused = host.command(memory_off("off-1")).await;
    assert!(refused.is_err(), "{refused:?}");
    assert!(
        host.settings_store().get().memory_enabled,
        "nothing changed"
    );
    assert_eq!(
        host.secrets_state().memory().policy_generation(),
        generation
    );
    drop(admitted);
    host.command(memory_off("off-2")).await.unwrap();
    assert!(!host.settings_store().get().memory_enabled);
    assert_ne!(
        host.secrets_state().memory().policy_generation(),
        generation
    );
    host.shutdown().await;
}

/// P0-01.8 (v1 #3973), the engine half: memory turned off after the actor's own check, while
/// the engine holds the turn (or the session start) before its real provider write, is not
/// written: the engine's send gate refuses it under the memory send fence and the actor sends
/// the turn (starts the session) without that memory.
#[tokio::test]
async fn memory_turned_off_after_the_actor_check_is_not_written_by_the_engine() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::FakeEngine;
    use goat2_contracts::{
        ClientFrame, InputMode, ModelSelection, ProviderInstanceId, RuntimeMode,
    };
    use std::time::Duration;

    for at_start in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let mem_root = dir.path().join("memory");
        std::fs::create_dir_all(mem_root.join("projects")).unwrap();
        std::fs::write(
            mem_root.join("USER.md"),
            "- Prefers Rust and strict gates.
",
        )
        .unwrap();
        std::fs::write(
            mem_root.join("projects/goat2.md"),
            "---
id: 01JE9ACTOR0000000000000003
kind: project
---

## Current
<!-- fact:goat2.sync observed:2026-12-01 src:user -->
- Pen 2 memory sync mounts exclusively on /mesh/memory with PeerCapability::MemorySync.
",
        )
        .unwrap();
        let fake = Arc::new(FakeEngine::new(Default::default()));
        let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
            Arc::new(store),
            fake.clone(),
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        host.secrets_state().memory().rebuild_index().await.unwrap();
        let created = host
            .command(ClientFrame::StartThread {
                context_records: None,
                interaction_mode: None,
                attachments: None,
                machine: None,
                req_id: "r".into(),
                client_request_id: "gate-create".into(),
                kind: ThreadKind::User,
                title: Some("Memory gate".into()),
                bot_id: None,
                parent: None,
                side_chat_of: None,
                model_selection: Some(ModelSelection {
                    instance_id: ProviderInstanceId::new("codex"),
                    model: "gpt-5".into(),
                    options: None,
                }),
                runtime_mode: Some(RuntimeMode::FullAccess),
                cwd: Some("/tmp".into()),
                text: None,
                mode: None,
                workspace_strategy: None,
                project_id: None,
            })
            .await
            .unwrap();
        let tid = created.thread_id.unwrap();
        // The engine holds the write: after the actor checked the policy, before it writes.
        let turn_hold = (!at_start).then(|| fake.hold_all_turn_starts());
        if at_start {
            fake.hold_starts(true);
        }
        host.command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "r".into(),
            client_request_id: "gate-in-1".into(),
            thread_id: tid.clone(),
            text: "Where does Pen 2 memory sync mount?".into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            model_override: None,
        })
        .await
        .unwrap();
        tokio::time::timeout(Duration::from_secs(10), async {
            while if at_start {
                fake.starts_in_flight() == 0
            } else {
                fake.turn_starts_held_by_all() == 0
            } {
                // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the engine holds the write");
        // The person turns memory off (Settings) while the engine holds the write.
        let memory_off: ClientFrame = serde_json::from_value(serde_json::json!({
            "type": "update_settings",
            "reqId": "r",
            "clientRequestId": "gate-memory-off",
            "memoryEnabled": false
        }))
        .unwrap();
        host.command(memory_off).await.unwrap();
        if let Some(hold) = turn_hold {
            hold.release();
        } else {
            fake.hold_starts(false);
        }
        tokio::time::timeout(Duration::from_secs(10), async {
            while fake.active_turn(&tid).is_none() {
                // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the turn started");
        let turn = fake.turn_texts(&tid)[0].clone();
        assert!(
            !turn.contains("<recalled_memories") && !turn.contains("/mesh/memory"),
            "at_start={at_start}: the engine wrote recalled memory after memory was turned off: {turn}"
        );
        assert!(
            turn.contains("Where does Pen 2 memory sync mount?"),
            "{turn}"
        );
        if at_start {
            let instructions = fake
                .start_instructions()
                .last()
                .cloned()
                .flatten()
                .and_then(|i| i.append_system_prompt)
                .unwrap_or_default();
            assert!(
                !instructions.contains("<goat_memory") && !instructions.contains("Prefers Rust"),
                "the session started with memory after it was turned off: {instructions}"
            );
        }
        assert_eq!(fake.refused_sends(), 1, "at_start={at_start}");
        if !at_start {
            assert_turn_on_a_fresh_session_without_memory(&fake, &tid);
        }
        host.shutdown().await;
    }
}

/// P0-01.8, ACP review R1 P3: a refusal for the turn's own memory is resent without it on
/// the same session, through the ungated start_turn. An engine that passes that turn through
/// the session's own gate (ACP's first prompt carrying the preamble, the SDK helper's and
/// Pi's turn starts) refuses the resend too when memory went off in between: the session's
/// memory is then withdrawn, so the run ends unsent, its inputs go back to the queue and
/// run on a fresh session without memory (never the generic declined-resend hold).
#[tokio::test]
async fn a_resend_the_session_gate_refuses_restarts_the_session_without_memory() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::FakeEngine;
    use goat2_contracts::{
        ClientFrame, InputMode, ModelSelection, ProviderInstanceId, RuntimeMode,
    };
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let mem_root = dir.path().join("memory");
    std::fs::create_dir_all(&mem_root).unwrap();
    std::fs::write(
        mem_root.join("USER.md"),
        "- Prefers Rust and strict gates.\n",
    )
    .unwrap();
    let fake = Arc::new(FakeEngine::new(Default::default()));
    fake.ungated_turns_use_the_session_gate();
    // The first (gated) turn start is refused for its own memory only.
    fake.refuse_next_gated_turn();
    let resend_hold = fake.hold_ungated_turns();
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
        Arc::new(store),
        fake.clone(),
        crate::stall::StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    host.secrets_state().memory().rebuild_index().await.unwrap();
    let created = host
        .command(ClientFrame::StartThread {
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "r".into(),
            client_request_id: "resend-create".into(),
            kind: ThreadKind::User,
            title: Some("Resend refused".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: ProviderInstanceId::new("codex"),
                model: "gpt-5".into(),
                options: None,
            }),
            runtime_mode: Some(RuntimeMode::FullAccess),
            cwd: Some("/tmp".into()),
            text: None,
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap();
    let tid = created.thread_id.unwrap();
    host.command(ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "r".into(),
        client_request_id: "resend-in-1".into(),
        thread_id: tid.clone(),
        text: "hello".into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        model_override: None,
    })
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while fake.ungated_turns_held() == 0 {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the resend without the turn's memory reached the engine");
    // The person turns memory off while the engine holds the resend before its session gate.
    let memory_off: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "update_settings",
        "reqId": "r",
        "clientRequestId": "resend-memory-off",
        "memoryEnabled": false
    }))
    .unwrap();
    host.command(memory_off).await.unwrap();
    resend_hold.release();
    let ran = tokio::time::timeout(Duration::from_secs(10), async {
        while fake.active_turn(&tid).is_none() {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(
        ran.is_ok(),
        "the inputs never ran on a fresh session: {:?}",
        fake.calls()
    );
    assert_eq!(
        fake.refused_sends(),
        2,
        "the turn's refusal and the resend's"
    );
    assert_turn_on_a_fresh_session_without_memory(&fake, &tid);
    host.shutdown().await;
}

/// P0-01.8 (coordinator decision 2026-12-04): the thread's only turn went out on a second
/// engine session, started after the first one (which carried `<goat_memory>`) was shut
/// down, resuming the same conversation without that memory.
fn assert_turn_on_a_fresh_session_without_memory(
    fake: &crate::engine::fake::FakeEngine,
    tid: &ThreadId,
) {
    use crate::engine::fake::FakeCall;
    let calls: Vec<FakeCall> = fake
        .calls()
        .into_iter()
        .filter(|c| match c {
            FakeCall::Start { thread_id, .. }
            | FakeCall::Turn { thread_id, .. }
            | FakeCall::Shutdown { thread_id } => thread_id == tid,
            _ => false,
        })
        .collect();
    let shape: Vec<&str> = calls
        .iter()
        .map(|c| match c {
            FakeCall::Start { .. } => "start",
            FakeCall::Turn { .. } => "turn",
            _ => "shutdown",
        })
        .collect();
    assert_eq!(shape, ["start", "shutdown", "start", "turn"], "{calls:?}");
    let starts = fake.start_instructions();
    let first = starts[0]
        .as_ref()
        .and_then(|i| i.append_system_prompt.clone())
        .unwrap_or_default();
    assert!(first.contains("<goat_memory"), "{first}");
    let second = starts[1]
        .as_ref()
        .and_then(|i| i.append_system_prompt.clone())
        .unwrap_or_default();
    assert!(
        !second.contains("<goat_memory") && !second.contains("Prefers Rust"),
        "the session the turn went on still carries memory: {second}"
    );
}

/// P0-01.8 (v1 #3973; coordinator decision 2026-12-04): a live session keeps its frozen
/// `<goat_memory>` only while memory stays on. Codex sends a session's instructions with
/// every turn (turn/start additionalContext), so after the person turns memory off the next
/// turn goes on a fresh session started without memory (the same conversation, resumed),
/// never on the old one. A steer into the turn that was already running carries no memory.
#[tokio::test]
async fn memory_off_restarts_a_session_with_frozen_memory_before_its_next_turn() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::{FakeCall, FakeEngine};
    use goat2_contracts::{
        ClientFrame, InputMode, ModelSelection, ProviderInstanceId, RuntimeMode, ThreadStatus,
    };
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let mem_root = dir.path().join("memory");
    std::fs::create_dir_all(mem_root.join("projects")).unwrap();
    std::fs::write(
        mem_root.join("USER.md"),
        "- Prefers Rust and strict gates.\n",
    )
    .unwrap();
    std::fs::write(
            mem_root.join("projects/goat2.md"),
            "---\nid: 01JE9ACTOR0000000000000004\nkind: project\n---\n\n## Current\n<!-- fact:goat2.sync observed:2026-12-01 src:user -->\n- Pen 2 memory sync mounts exclusively on /mesh/memory with PeerCapability::MemorySync.\n",
        )
        .unwrap();
    let fake = Arc::new(FakeEngine::new(crate::engine::fake::FakeScript {
        // The test finishes each turn itself: a turn that ends on its own (the default
        // script, after 50 ms) races it under load.
        auto_finish: false,
        ..Default::default()
    }));
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
        Arc::new(store),
        fake.clone(),
        crate::stall::StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    host.secrets_state().memory().rebuild_index().await.unwrap();
    let created = host
        .command(ClientFrame::StartThread {
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "r".into(),
            client_request_id: "withdraw-create".into(),
            kind: ThreadKind::User,
            title: Some("Memory withdrawn".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: ProviderInstanceId::new("codex"),
                model: "gpt-5".into(),
                options: None,
            }),
            runtime_mode: Some(RuntimeMode::FullAccess),
            cwd: Some("/tmp".into()),
            text: None,
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap();
    let tid = created.thread_id.unwrap();
    let send = |id: &str, text: &str, mode: InputMode| ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "r".into(),
        client_request_id: id.into(),
        thread_id: tid.clone(),
        text: text.into(),
        mode,
        attachments: None,
        workspace_strategy: None,
        model_override: None,
    };
    host.command(send(
        "withdraw-in-1",
        "Where does Pen 2 memory sync mount?",
        InputMode::Followup,
    ))
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while fake.active_turn(&tid).is_none() {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("turn 1 started");
    let first = fake.start_instructions()[0]
        .as_ref()
        .and_then(|i| i.append_system_prompt.clone())
        .unwrap_or_default();
    assert!(first.contains("<goat_memory"), "{first}");

    // The person turns memory off (Settings) while turn 1 runs, then steers it.
    let memory_off: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "update_settings",
        "reqId": "r",
        "clientRequestId": "withdraw-memory-off",
        "memoryEnabled": false
    }))
    .unwrap();
    host.command(memory_off).await.unwrap();
    host.command(send(
        "withdraw-steer",
        "Also say which capability it needs.",
        InputMode::Steer,
    ))
    .await
    .unwrap();
    let (steer_turn, steer_ids, steer) = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some((turn_id, input_ids, texts)) =
                fake.calls().into_iter().find_map(|c| match c {
                    FakeCall::Steer {
                        turn_id,
                        input_ids,
                        texts,
                        ..
                    } => Some((turn_id, input_ids, texts)),
                    _ => None,
                })
            {
                return (turn_id, input_ids, texts.join("\n"));
            }
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the steer reached the running turn");
    assert!(
        !steer.contains("<goat_memory")
            && !steer.contains("<recalled_memories")
            && !steer.contains("Prefers Rust"),
        "the steer carried memory after memory was turned off: {steer}"
    );
    fake.emit(
        &tid,
        EngineEvent::SteerUpdated {
            turn_id: steer_turn,
            input_ids: steer_ids.into_iter().map(InputId::new).collect(),
            status: crate::engine::SteerStatus::Completed,
        },
    );
    assert!(fake.finish_turn(&tid, "It mounts on /mesh/memory."));
    tokio::time::timeout(Duration::from_secs(10), async {
        while host.store().card(&tid).unwrap().status != ThreadStatus::Idle {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("turn 1 settled");

    host.command(send(
        "withdraw-in-2",
        "And where does it mount on the phone?",
        InputMode::Followup,
    ))
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while fake.turn_texts(&tid).len() < 2 {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("turn 2 started");
    let calls: Vec<FakeCall> = fake
        .calls()
        .into_iter()
        .filter(|c| {
            matches!(
                c,
                FakeCall::Start { .. } | FakeCall::Turn { .. } | FakeCall::Shutdown { .. }
            )
        })
        .collect();
    let shape: Vec<&str> = calls
        .iter()
        .map(|c| match c {
            FakeCall::Start { .. } => "start",
            FakeCall::Turn { .. } => "turn",
            _ => "shutdown",
        })
        .collect();
    assert_eq!(
        shape,
        ["start", "turn", "shutdown", "start", "turn"],
        "turn 2 must go on a fresh session: {calls:?}"
    );
    let FakeCall::Start { resume, .. } = &calls[3] else {
        unreachable!()
    };
    assert!(
        resume.is_some(),
        "the fresh session resumes the conversation"
    );
    let second = fake.start_instructions()[1]
        .as_ref()
        .and_then(|i| i.append_system_prompt.clone())
        .unwrap_or_default();
    assert!(
        !second.contains("<goat_memory") && !second.contains("Prefers Rust"),
        "the fresh session started with memory: {second}"
    );
    let turn2 = fake.turn_texts(&tid)[1].clone();
    assert!(
        !turn2.contains("<goat_memory") && !turn2.contains("<recalled_memories"),
        "{turn2}"
    );
    host.shutdown().await;
}

/// P0-01.8: a session withdrawn because the thread's ceiling changed (memory still on)
/// restarts with memory built afresh under the new ceiling; it never reuses the frozen block
/// persisted for the conversation it resumes (built under the old ceiling).
#[tokio::test]
async fn a_ceiling_change_restarts_the_session_with_memory_built_afresh() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::FakeEngine;
    use goat2_contracts::{
        ClientFrame, InputMode, MemoryAccessCeiling, ModelSelection, ProviderInstanceId,
        RuntimeMode, ThreadStatus,
    };
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let mem_root = dir.path().join("memory");
    std::fs::create_dir_all(&mem_root).unwrap();
    std::fs::write(mem_root.join("USER.md"), "- OLD_CEILING_FACT.\n").unwrap();
    let fake = Arc::new(FakeEngine::new(crate::engine::fake::FakeScript {
        // The test finishes each turn itself: a turn that ends on its own (the default
        // script, after 50 ms) races it under load.
        auto_finish: false,
        ..Default::default()
    }));
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
        Arc::new(store),
        fake.clone(),
        crate::stall::StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    host.secrets_state().memory().rebuild_index().await.unwrap();
    let created = host
        .command(ClientFrame::StartThread {
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "r".into(),
            client_request_id: "ceiling-create".into(),
            kind: ThreadKind::User,
            title: Some("Ceiling change".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: ProviderInstanceId::new("codex"),
                model: "gpt-5".into(),
                options: None,
            }),
            runtime_mode: Some(RuntimeMode::FullAccess),
            cwd: Some("/tmp".into()),
            text: None,
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap();
    let tid = created.thread_id.unwrap();
    let send = |id: &str| ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "r".into(),
        client_request_id: id.into(),
        thread_id: tid.clone(),
        text: "hello".into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        model_override: None,
    };
    host.command(send("ceiling-in-1")).await.unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while fake.active_turn(&tid).is_none() {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("turn 1 started");
    assert!(fake.finish_turn(&tid, "hi"));
    tokio::time::timeout(Duration::from_secs(10), async {
        while host.store().card(&tid).unwrap().status != ThreadStatus::Idle {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("turn 1 settled");
    std::fs::write(mem_root.join("USER.md"), "- NEW_CEILING_FACT.\n").unwrap();
    host.secrets_state()
        .memory()
        .set_thread_ceiling(tid.clone(), MemoryAccessCeiling::Read)
        .await
        .unwrap();
    host.command(send("ceiling-in-2")).await.unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while fake.turn_texts(&tid).len() < 2 {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("turn 2 started");
    let starts: Vec<String> = fake
        .start_instructions()
        .into_iter()
        .map(|i| i.and_then(|i| i.append_system_prompt).unwrap_or_default())
        .collect();
    assert_eq!(starts.len(), 2, "turn 2 goes on a fresh session");
    assert!(starts[0].contains("OLD_CEILING_FACT"), "{}", starts[0]);
    assert!(
        starts[1].contains("<goat_memory")
            && starts[1].contains("NEW_CEILING_FACT")
            && !starts[1].contains("OLD_CEILING_FACT"),
        "the fresh session reused the block built under the old ceiling: {}",
        starts[1]
    );
    host.shutdown().await;
}

/// A host with `USER.md` = `user_md` and one project fact, and a Codex user thread on it.
async fn memory_host(
    user_md: &str,
) -> (
    tempfile::TempDir,
    Arc<crate::engine::fake::FakeEngine>,
    Host,
    ThreadId,
) {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use goat2_contracts::{ClientFrame, ModelSelection, ProviderInstanceId, RuntimeMode};
    let dir = tempfile::tempdir().unwrap();
    let mem_root = dir.path().join("memory");
    std::fs::create_dir_all(mem_root.join("projects")).unwrap();
    std::fs::write(mem_root.join("USER.md"), user_md).unwrap();
    std::fs::write(
            mem_root.join("projects/goat2.md"),
            "---\nid: 01JE9ACTOR0000000000000005\nkind: project\n---\n\n## Current\n<!-- fact:goat2.sync observed:2026-12-01 src:user -->\n- Pen 2 memory sync mounts exclusively on /mesh/memory with PeerCapability::MemorySync.\n",
        )
        .unwrap();
    let fake = Arc::new(crate::engine::fake::FakeEngine::new(
        crate::engine::fake::FakeScript {
            // The test finishes each turn itself: a turn that ends on its own (the default
            // script, after 50 ms) races it under load.
            auto_finish: false,
            ..Default::default()
        },
    ));
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
        Arc::new(store),
        fake.clone(),
        crate::stall::StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    host.secrets_state().memory().rebuild_index().await.unwrap();
    let created = host
        .command(ClientFrame::StartThread {
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "r".into(),
            client_request_id: "memory-host-create".into(),
            kind: ThreadKind::User,
            title: Some("Memory".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: ProviderInstanceId::new("codex"),
                model: "gpt-5".into(),
                options: None,
            }),
            runtime_mode: Some(RuntimeMode::FullAccess),
            cwd: Some("/tmp".into()),
            text: None,
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap();
    (dir, fake, host, created.thread_id.unwrap())
}

/// Sends a followup and waits until the fake has `turns` turns for the thread.
async fn memory_turn(
    host: &Host,
    fake: &crate::engine::fake::FakeEngine,
    tid: &ThreadId,
    id: &str,
    text: &str,
    turns: usize,
) {
    use crate::api::WsHost;
    use goat2_contracts::{ClientFrame, InputMode};
    host.command(ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "r".into(),
        client_request_id: id.into(),
        thread_id: tid.clone(),
        text: text.into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        model_override: None,
    })
    .await
    .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while fake.turn_texts(tid).len() < turns {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the turn started");
}

/// Finishes the running turn and waits until the thread is idle.
async fn memory_turn_done(host: &Host, fake: &crate::engine::fake::FakeEngine, tid: &ThreadId) {
    assert!(fake.finish_turn(tid, "done"));
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while host.store().card(tid).unwrap().status != goat2_contracts::ThreadStatus::Idle {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the turn settled");
}

/// The thread's engine calls as "start" / "turn" / "shutdown".
fn memory_call_shape(fake: &crate::engine::fake::FakeEngine, tid: &ThreadId) -> Vec<&'static str> {
    use crate::engine::fake::FakeCall;
    fake.calls()
        .into_iter()
        .filter_map(|c| match c {
            FakeCall::Start { thread_id, .. } if &thread_id == tid => Some("start"),
            FakeCall::Turn { thread_id, .. } if &thread_id == tid => Some("turn"),
            FakeCall::Shutdown { thread_id } if &thread_id == tid => Some("shutdown"),
            _ => None,
        })
        .collect()
}

fn memory_start_prompts(fake: &crate::engine::fake::FakeEngine) -> Vec<String> {
    fake.start_instructions()
        .into_iter()
        .map(|i| i.and_then(|i| i.append_system_prompt).unwrap_or_default())
        .collect()
}

/// P0-01.8 (run-lifecycle lane review): every child launch records a ceiling for its new
/// thread. Another thread's ceiling (recorded or changed) neither restarts this thread's
/// session with frozen memory nor drops the memory this thread's turn recalled.
#[tokio::test]
async fn a_ceiling_on_another_thread_neither_restarts_this_session_nor_drops_its_recall() {
    use goat2_contracts::MemoryAccessCeiling;
    let (_dir, fake, host, tid) = memory_host("- Prefers Rust and strict gates.\n").await;
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    super::super::commands::MEMORY_TEST_PAUSE
        .lock()
        .unwrap()
        .insert(
            format!("recall-pause:{tid}"),
            super::super::commands::MergeTestPause {
                entered: entered_tx,
                release: release_rx,
            },
        );
    // The turn runs on a live session with frozen memory (started for it), and recalls.
    let sent = {
        let (host, fake, tid) = (host.clone(), fake.clone(), tid.clone());
        tokio::spawn(async move {
            memory_turn(
                &host,
                &fake,
                &tid,
                "other-1",
                "Where does Pen 2 memory sync mount?",
                1,
            )
            .await
        })
    };
    tokio::time::timeout(std::time::Duration::from_secs(10), entered_rx)
        .await
        .expect("the memory was gathered")
        .unwrap();
    // A child is launched (its ceiling recorded), and that ceiling changes.
    let child = ThreadId::new("thr_child_of_someone");
    for ceiling in [MemoryAccessCeiling::Read, MemoryAccessCeiling::None] {
        host.secrets_state()
            .memory()
            .set_thread_ceiling(child.clone(), ceiling)
            .await
            .unwrap();
    }
    release_tx.send(()).unwrap();
    sent.await.unwrap();
    assert_eq!(
        memory_call_shape(&fake, &tid),
        ["start", "turn"],
        "another thread's ceiling restarted this session"
    );
    let first = memory_start_prompts(&fake)[0].clone();
    assert!(first.contains("<goat_memory"), "{first}");
    let turn = fake.turn_texts(&tid)[0].clone();
    assert!(
        turn.contains("<recalled_memories") && turn.contains("/mesh/memory"),
        "another thread's ceiling dropped this turn's recall: {turn}"
    );
    host.shutdown().await;
}

/// P0-01.8 (review R1 P1): a frozen block persisted for a conversation is never reused once
/// memory was turned off (and on again) or the thread's ceiling changed, also when no session
/// was live at the change (idle stop, crash, a failed replacement start): the resumed session
/// builds its memory afresh under the current policy.
#[tokio::test]
async fn a_resumed_session_never_reuses_a_block_built_before_a_policy_change() {
    use crate::api::WsHost;
    use goat2_contracts::{ClientFrame, MemoryAccessCeiling};
    for off_and_on in [true, false] {
        let (dir, fake, host, tid) = memory_host("- OLD_POLICY_FACT.\n").await;
        memory_turn(&host, &fake, &tid, "durable-1", "hello there", 1).await;
        memory_turn_done(&host, &fake, &tid).await;
        // The engine process goes away: no live session sees the change below.
        assert!(fake.crash(&tid, "gone"));
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while host.sessions_table().lock().unwrap().contains_key(&tid) {
                // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the session ended");
        if off_and_on {
            for (id, on) in [("durable-off", false), ("durable-on", true)] {
                let frame: ClientFrame = serde_json::from_value(serde_json::json!({
                    "type": "update_settings",
                    "reqId": "r",
                    "clientRequestId": id,
                    "memoryEnabled": on
                }))
                .unwrap();
                host.command(frame).await.unwrap();
            }
        } else {
            host.secrets_state()
                .memory()
                .set_thread_ceiling(tid.clone(), MemoryAccessCeiling::Read)
                .await
                .unwrap();
        }
        std::fs::write(dir.path().join("memory/USER.md"), "- NEW_POLICY_FACT.\n").unwrap();
        memory_turn(&host, &fake, &tid, "durable-2", "hello again", 2).await;
        let starts = memory_start_prompts(&fake);
        assert_eq!(starts.len(), 2, "off_and_on={off_and_on}");
        assert!(starts[0].contains("OLD_POLICY_FACT"), "{}", starts[0]);
        assert!(
            starts[1].contains("<goat_memory")
                && starts[1].contains("NEW_POLICY_FACT")
                && !starts[1].contains("OLD_POLICY_FACT"),
            "off_and_on={off_and_on}: the resumed session reused the block built before the change: {}",
            starts[1]
        );
        host.shutdown().await;
    }
}

/// P0-01.8 (review R1 P1): memory turned off between the actor's two checks (the turn's
/// memory, the session's frozen memory) still keeps the turn off the old session.
#[tokio::test]
async fn memory_off_between_the_actor_checks_still_keeps_the_turn_off_the_old_session() {
    use crate::api::WsHost;
    use goat2_contracts::ClientFrame;
    let (_dir, fake, host, tid) = memory_host("- Prefers Rust and strict gates.\n").await;
    memory_turn(&host, &fake, &tid, "between-1", "hello there", 1).await;
    memory_turn_done(&host, &fake, &tid).await;
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    super::super::commands::MEMORY_TEST_PAUSE
        .lock()
        .unwrap()
        .insert(
            format!("session-check-pause:{tid}"),
            super::super::commands::MergeTestPause {
                entered: entered_tx,
                release: release_rx,
            },
        );
    let sent = {
        let (host, fake, tid) = (host.clone(), fake.clone(), tid.clone());
        tokio::spawn(async move {
            memory_turn(
                &host,
                &fake,
                &tid,
                "between-2",
                "Where does Pen 2 memory sync mount?",
                2,
            )
            .await
        })
    };
    tokio::time::timeout(std::time::Duration::from_secs(10), entered_rx)
        .await
        .expect("between the checks")
        .unwrap();
    let off: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "update_settings",
        "reqId": "r",
        "clientRequestId": "between-off",
        "memoryEnabled": false
    }))
    .unwrap();
    host.command(off).await.unwrap();
    release_tx.send(()).unwrap();
    sent.await.unwrap();
    assert_eq!(
        memory_call_shape(&fake, &tid),
        ["start", "turn", "shutdown", "start", "turn"],
        "the turn went on the session that carries memory"
    );
    let starts = memory_start_prompts(&fake);
    assert!(!starts[1].contains("<goat_memory"), "{}", starts[1]);
    let turn = fake.turn_texts(&tid)[1].clone();
    assert!(!turn.contains("<recalled_memories"), "{turn}");
    host.shutdown().await;
}

/// Memory v2 Invariant #6 + §4.1/§4.2 end-to-end actor proof:
/// - Frozen L1 `<goat_memory l1_hash="...">` stays identical across turns of an open session
///   even when `USER.md` / `MEMORY.md` are edited on disk mid-session, and NEVER injects
///   `TAXONOMY.md`.
/// - Per-turn `<recalled_memories id="...">` appends only to the latest turn input, never
///   re-injects already-injected chunk IDs on turn 2, skips bare `/compact`, and records both
///   `Provided` and `Recalled` receipts.
#[tokio::test]
async fn memory_v2_frozen_l1_per_turn_recall_dedup_receipts_and_slash_skip() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::FakeEngine;
    use goat2_contracts::{
        ClientFrame, InputMode, ModelSelection, ProviderInstanceId, RuntimeMode, ThreadStatus,
        TurnMemoryEntryKind,
    };
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let mem_root = dir.path().join("memory");
    std::fs::create_dir_all(mem_root.join("projects")).unwrap();
    std::fs::write(
        mem_root.join("USER.md"),
        "- Prefers Rust and strict gates.\n",
    )
    .unwrap();
    std::fs::write(mem_root.join("MEMORY.md"), "- Always run fresh tests.\n").unwrap();
    std::fs::write(
        mem_root.join("TAXONOMY.md"),
        "- Filing taxonomy NEVER_INJECT_TAXONOMY_E2E.\n",
    )
    .unwrap();
    std::fs::write(
            mem_root.join("projects/goat2.md"),
            "---\nid: 01JE9ACTOR0000000000000001\nkind: project\n---\n\n## Current\n<!-- fact:goat2.sync observed:2026-12-01 src:user -->\n- Pen 2 memory sync mounts exclusively on /mesh/memory with PeerCapability::MemorySync.\n",
        )
        .unwrap();

    let fake = Arc::new(FakeEngine::new(Default::default()));
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
        Arc::new(store),
        fake.clone(),
        crate::stall::StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    host.secrets_state().memory().rebuild_index().await.unwrap();

    let created = host
        .command(ClientFrame::StartThread {
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "r".into(),
            client_request_id: "mem-v2-create".into(),
            kind: ThreadKind::User,
            title: Some("Memory v2 e2e".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: ProviderInstanceId::new("codex"),
                model: "gpt-5".into(),
                options: None,
            }),
            runtime_mode: Some(RuntimeMode::FullAccess),
            cwd: Some("/tmp".into()),
            text: None,
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap();
    let tid = created.thread_id.unwrap();

    // Turn 1: triggers session start (frozen L1) + per-turn recall of projects/goat2.md.
    host.command(ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "r".into(),
        client_request_id: "mem-v2-in-1".into(),
        thread_id: tid.clone(),
        text: "Where does Pen 2 memory sync mount?".into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        model_override: None,
    })
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while fake.active_turn(&tid).is_none() {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("turn 1 active");

    let starts = fake.start_instructions();
    assert_eq!(starts.len(), 1);
    let sys_prompt = starts[0]
        .as_ref()
        .and_then(|i| i.append_system_prompt.as_deref())
        .expect("append_system_prompt set");
    assert!(sys_prompt.contains("<goat_memory l1_hash=\""));
    assert!(sys_prompt.contains("Prefers Rust and strict gates."));
    assert!(sys_prompt.contains("Always run fresh tests."));
    assert!(!sys_prompt.contains("NEVER_INJECT_TAXONOMY_E2E"));
    assert!(!sys_prompt.contains("TAXONOMY.md"));

    let turn1_text = fake.turn_texts(&tid)[0].clone();
    assert!(
        turn1_text.contains("<recalled_memories id=\"")
            && turn1_text.contains("projects/goat2.md#L")
            && turn1_text.contains("/mesh/memory"),
        "turn 1 should receive appended <recalled_memories>: {turn1_text}"
    );

    // Both Provided and Recalled receipts captured on turn 1.
    let receipts1 = host.secrets_state().memory().thread_turn_receipts(&tid);
    assert_eq!(receipts1.len(), 1);
    assert!(
        receipts1[0]
            .entries
            .iter()
            .any(|e| e.kind == TurnMemoryEntryKind::Provided),
        "Provided receipt missing"
    );
    assert!(
        receipts1[0]
            .entries
            .iter()
            .any(|e| e.kind == TurnMemoryEntryKind::Recalled),
        "Recalled receipt missing"
    );

    assert!(fake.finish_turn(&tid, "It mounts on /mesh/memory."));
    tokio::time::timeout(Duration::from_secs(5), async {
        while host.store().card(&tid).unwrap().status != ThreadStatus::Idle {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("turn 1 settled");

    // Mutate USER.md on disk mid-session: frozen session L1 must NOT reload or restart session.
    std::fs::write(
        mem_root.join("USER.md"),
        "- MID_SESSION_MUTATION_MUST_NOT_BUST_CACHE.\n",
    )
    .unwrap();

    // Turn 2: asking the same query again must NOT re-inject the already-injected chunk ID!
    host.command(ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "r".into(),
        client_request_id: "mem-v2-in-2".into(),
        thread_id: tid.clone(),
        text: "Confirm where Pen 2 memory sync mounts again?".into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        model_override: None,
    })
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while fake.turn_texts(&tid).len() < 2 {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("turn 2 active");
    assert_eq!(
        host.secrets_state()
            .memory()
            .model_manager()
            .active_sessions(),
        1,
        "second turn on same engine session must not double-increment Bekko active_sessions"
    );

    // Still the exact same 1 engine session (prompt cache frozen, zero L1 reload).
    assert_eq!(fake.start_instructions().len(), 1);
    let turn2_text = fake.turn_texts(&tid)[1].clone();
    assert!(
        !turn2_text.contains("<recalled_memories"),
        "already-injected chunk must NOT be re-injected on turn 2: {turn2_text}"
    );
    assert!(fake.finish_turn(&tid, "Confirmed."));
    tokio::time::timeout(Duration::from_secs(5), async {
        while host.store().card(&tid).unwrap().status != ThreadStatus::Idle {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("turn 2 settled");

    // Turn 3: bare `/compact` slash command skips recall completely.
    host.command(ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "r".into(),
        client_request_id: "mem-v2-in-3".into(),
        thread_id: tid.clone(),
        text: "/compact".into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        model_override: None,
    })
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while fake.turn_texts(&tid).len() < 3 {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("turn 3 active");
    assert_eq!(fake.turn_texts(&tid)[2], "/compact");
    assert!(fake.finish_turn(&tid, "Compacted."));
    host.shutdown().await;
}

/// Memory v2 bidirectional bot isolation + zero duplicate standing notes + post-run extraction
/// proof: the completed run's digest reaches M3's extractor and lands ONLY in bot-local
/// episodic memory.
#[tokio::test]
async fn memory_v2_isolated_bot_and_post_run_extraction_stays_bot_local() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::FakeEngine;
    use goat2_contracts::{
        ClientFrame, FileChangeDetail, InputMode, ItemId, ThreadStatus, TurnItem, TurnItemBody,
        TurnItemStatus,
    };
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let mem_root = dir.path().join("memory");
    std::fs::create_dir_all(mem_root.join("projects")).unwrap();
    std::fs::write(mem_root.join("USER.md"), "- SHARED_USER_SECRET_42.\n").unwrap();
    std::fs::write(mem_root.join("MEMORY.md"), "- SHARED_GLOBAL_RULE_42.\n").unwrap();
    std::fs::write(
        mem_root.join("projects/canary.md"),
        "## Current\n- Shared canary_secret_project uses Kubernetes.\n",
    )
    .unwrap();

    let fake = Arc::new(FakeEngine::new(Default::default()));
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions {
            bot_runtime: Some(goat2_host_bot::BotService::FACTORY),
            ..HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into())
        },
        Arc::new(store),
        fake.clone(),
        crate::stall::StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();

    let main = host.bots_snapshot()[0].clone();
    // Enable bidirectional shared-memory isolation on this bot.
    crate::bot::commands::set_bot_exclude_shared_memory(&host, &main.bot_id, true)
        .await
        .expect("isolate bot");

    // Write bot-only Memory v2 file + legacy file containing BOTH a duplicated note and a
    // distinct legacy note to prove lossless auto-migration into canonical
    // `<dataDir>/memory/bots/<botId>/MEMORY.md` with zero double-injection in Standing notes.
    let v2_bot_path = crate::bot::notes::v2_notes_path(dir.path(), main.bot_id.as_str());
    std::fs::create_dir_all(v2_bot_path.parent().unwrap()).unwrap();
    std::fs::write(
            &v2_bot_path,
            "## Current\n<!-- fact:ops.canary observed:2026-11-30 src:user -->\n- Bot-only rule: run canary_secret_project verification in Seoul.\n",
        )
        .unwrap();
    let legacy_bot_path = crate::bot::notes::legacy_notes_path(dir.path(), main.bot_id.as_str());
    crate::bot::notes::append(
        &legacy_bot_path,
        "Bot-only rule: run canary_secret_project verification in Seoul.",
        "2026-11-30",
        None,
        None,
    )
    .unwrap();
    crate::bot::notes::append(
        &legacy_bot_path,
        "DISTINCT_LEGACY_NOTE_STILL_PRESERVED",
        "2026-11-30",
        None,
        None,
    )
    .unwrap();
    // Trigger canonical resolution/migration before rebuilding the index.
    let _ = crate::bot::notes::resolved_notes_path(dir.path(), main.bot_id.as_str());
    assert!(!legacy_bot_path.exists());
    host.secrets_state().memory().rebuild_index().await.unwrap();

    let tid = main.session_thread_id.clone();
    host.command(ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "r".into(),
        client_request_id: "iso-bot-in-1".into(),
        thread_id: tid.clone(),
        text: "Check canary_secret_project verification steps; always verify in Seoul first."
            .into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        model_override: None,
    })
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while fake.active_turn(&tid).is_none() {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("bot turn active");

    // 1. Frozen L1 has ONLY bots/<botId>/MEMORY.md (zero shared USER.md or MEMORY.md).
    let bot_starts = fake.start_instructions();
    let sys_prompt = bot_starts[0]
        .as_ref()
        .and_then(|i| i.append_system_prompt.as_deref())
        .expect("append_system_prompt");
    assert!(sys_prompt.contains(&format!("scope=\"bot:{}\"", main.bot_id)));
    assert!(sys_prompt.contains("Bot-only rule: run canary_secret_project verification"));
    assert!(
        sys_prompt.contains("DISTINCT_LEGACY_NOTE_STILL_PRESERVED"),
        "migrated legacy note must be delivered in canonical L1: {sys_prompt}"
    );
    assert!(!sys_prompt.contains("SHARED_USER_SECRET_42"));
    assert!(!sys_prompt.contains("SHARED_GLOBAL_RULE_42"));

    // 2. First-turn brief suppresses lines already delivered by L1 (zero double-injection);
    //    recall includes ONLY [Bot] (zero [Shared]).
    let turn_text = fake.turn_texts(&tid)[0].clone();
    let standing_section = turn_text
        .split("## Standing notes\n")
        .nth(1)
        .and_then(|s| s.split("\n\n## Journal\n").next())
        .expect("Standing notes section present");
    assert!(
        !standing_section.contains("canary_secret_project"),
        "duplicate L1 line must be omitted from Standing notes: {standing_section}"
    );
    assert!(
        !standing_section.contains("DISTINCT_LEGACY_NOTE_STILL_PRESERVED"),
        "migrated L1 line must not be double-injected in Standing notes: {standing_section}"
    );
    assert!(!turn_text.contains("projects/canary.md"));
    assert!(!turn_text.contains("[Shared"));

    // 3. Emit a FileChange item during the run, then finish the turn.
    let active_turn_id = fake.active_turn(&tid).unwrap();
    assert!(fake.emit(
        &tid,
        EngineEvent::ItemCompleted {
            turn_id: active_turn_id,
            item: Box::new(TurnItem {
                id: ItemId::new("fc-1"),
                thread_id: tid.clone(),
                run_id: None,
                provider_thread_id: None,
                provider_turn_id: None,
                native_item_ref: None,
                parent_item_id: None,
                ordinal: 1,
                status: TurnItemStatus::Completed,
                title: None,
                started_at: Some(crate::util::now_rfc3339()),
                completed_at: Some(crate::util::now_rfc3339()),
                updated_at: crate::util::now_rfc3339(),
                body: TurnItemBody::FileChange {
                    file_name: "deploy/canary.yaml".into(),
                    additions: Some(2),
                    deletions: Some(0),
                    diff_str: Some("RAW_DIFF_SHOULD_NEVER_BE_IN_DIGEST".into()),
                    patch: None,
                    patch_omitted: None,
                    changes: Some(vec![FileChangeDetail {
                        operation: "edit".into(),
                        path: "deploy/canary.yaml".into(),
                        old_path: None,
                        file_type: None,
                        mime_type: None,
                    }]),
                },
            }),
            locator: None,
        },
    ));
    assert!(fake.finish_turn(&tid, "Canary verification complete."));

    tokio::time::timeout(Duration::from_secs(5), async {
        while host.store().card(&tid).unwrap().status != ThreadStatus::Idle {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("bot turn settled");

    // 4. The completed run's digest reached M3's extractor: the durable user statement lands in
    //    bot-local episodic memory with its touched path (never the raw diff) and nothing is
    //    written to shared `episodic/`.
    let bot_episodic = mem_root
        .join("bots")
        .join(goat2_memory::paths::sanitize_slug(main.bot_id.as_str()))
        .join("episodic");
    let read_tree = |root: &std::path::Path| -> String {
        let mut out = String::new();
        let Ok(days) = std::fs::read_dir(root) else {
            return out;
        };
        for day in days.flatten() {
            if let Ok(files) = std::fs::read_dir(day.path()) {
                for file in files.flatten() {
                    out.push_str(&std::fs::read_to_string(file.path()).unwrap_or_default());
                }
            }
        }
        out
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        while !read_tree(&bot_episodic).contains("always verify in Seoul first") {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("post-run extraction wrote bot-local episodic memory");
    let bot_shards = read_tree(&bot_episodic);
    assert!(bot_shards.contains("src:user"));
    assert!(bot_shards.contains("deploy/canary.yaml"));
    assert!(!bot_shards.contains("RAW_DIFF_SHOULD_NEVER_BE_IN_DIGEST"));
    assert!(!read_tree(&mem_root.join("episodic")).contains("always verify in Seoul first"));

    host.shutdown().await;
}

/// F1 regression test: a `Worker` thread started by an isolated bot (`exclude_shared_memory = true`)
/// MUST inherit the owning bot's isolation — zero `USER.md`/`MEMORY.md` in L1, zero `[Shared]`
/// per-turn recall, and `exclude_shared_memory == true` on its post-run digest.
#[tokio::test]
async fn memory_v2_worker_of_isolated_bot_cannot_read_or_recall_shared_memory() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::FakeEngine;
    use goat2_contracts::{
        ClientFrame, ModelSelection, ProviderInstanceId, RuntimeMode, ThreadStatus,
    };
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let mem_root = dir.path().join("memory");
    std::fs::create_dir_all(mem_root.join("projects")).unwrap();
    std::fs::write(mem_root.join("USER.md"), "- SHARED_USER_TOP_SECRET.\n").unwrap();
    std::fs::write(mem_root.join("MEMORY.md"), "- SHARED_GLOBAL_TOP_SECRET.\n").unwrap();
    std::fs::write(
            mem_root.join("projects/omega.md"),
            "## Current\n<!-- fact:omega observed:2026-12-01 src:user -->\n- Shared omega_project_secret lives in Seoul vault.\n",
        )
        .unwrap();

    let fake = Arc::new(FakeEngine::new(Default::default()));
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
        Arc::new(store),
        fake.clone(),
        crate::stall::StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();

    let main = host.bots_snapshot()[0].clone();
    crate::bot::commands::set_bot_exclude_shared_memory(&host, &main.bot_id, true)
        .await
        .expect("isolate parent bot");
    let v2_bot_path = crate::bot::notes::v2_notes_path(dir.path(), main.bot_id.as_str());
    std::fs::create_dir_all(v2_bot_path.parent().unwrap()).unwrap();
    std::fs::write(
            &v2_bot_path,
            "## Current\n<!-- fact:ops.omega observed:2026-12-01 src:user -->\n- Bot-local omega_project_secret checklist.\n",
        )
        .unwrap();
    host.secrets_state().memory().rebuild_index().await.unwrap();

    // Launch a Worker thread whose parent is the isolated bot's session thread.
    let worker_tid = host
        .command(ClientFrame::StartThread {
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "r".into(),
            client_request_id: "iso-worker-1".into(),
            kind: ThreadKind::Worker,
            title: Some("Isolated bot worker".into()),
            bot_id: None,
            parent: Some(main.session_thread_id.clone()),
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: ProviderInstanceId::new("codex"),
                model: "gpt-5".into(),
                options: None,
            }),
            runtime_mode: Some(RuntimeMode::FullAccess),
            cwd: Some("/tmp".into()),
            text: Some("Inspect omega_project_secret checklist".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();

    tokio::time::timeout(Duration::from_secs(5), async {
        while fake.active_turn(&worker_tid).is_none() {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("worker turn active");

    let starts = fake.start_instructions();
    let sys_prompt = starts[0]
        .as_ref()
        .and_then(|i| i.append_system_prompt.as_deref())
        .expect("append_system_prompt");
    assert!(!sys_prompt.contains("SHARED_USER_TOP_SECRET"));
    assert!(!sys_prompt.contains("SHARED_GLOBAL_TOP_SECRET"));
    assert!(sys_prompt.contains(&format!("scope=\"bot:{}\"", main.bot_id)));

    let turn_text = fake.turn_texts(&worker_tid)[0].clone();
    assert!(!turn_text.contains("projects/omega.md"));
    assert!(!turn_text.contains("Seoul vault"));
    assert!(!turn_text.contains("[Shared"));

    assert!(fake.finish_turn(&worker_tid, "Worker done."));
    tokio::time::timeout(Duration::from_secs(5), async {
        while host.store().card(&worker_tid).unwrap().status != ThreadStatus::Idle {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("worker settled");
    host.shutdown().await;
}

/// F5 regression test: resuming the same provider conversation (`EngineRef`) after an engine
/// restart preserves the exact frozen L1 (`l1_hash` + `rendered`) and `recalled_chunks` dedup
/// set even when `USER.md` was modified on disk in between.
#[tokio::test]
async fn memory_v2_resumed_session_preserves_frozen_l1_hash_and_dedup_across_restart() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::FakeEngine;
    use goat2_contracts::{
        ClientFrame, InputMode, ModelSelection, ProviderInstanceId, RuntimeMode, ThreadStatus,
    };
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let mem_root = dir.path().join("memory");
    std::fs::create_dir_all(mem_root.join("projects")).unwrap();
    std::fs::write(mem_root.join("USER.md"), "- ORIGINAL_FROZEN_USER_FACT.\n").unwrap();
    std::fs::write(
            mem_root.join("projects/quartz.md"),
            "---\nid: 01JE9QUARTZ000000000000001\nkind: project\n---\n\n## Current\n<!-- fact:quartz observed:2026-12-01 src:user -->\n- Quartz cluster runs on port 9443.\n",
        )
        .unwrap();

    let fake = Arc::new(FakeEngine::new(Default::default()));
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
        Arc::new(store),
        fake.clone(),
        crate::stall::StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    host.secrets_state().memory().rebuild_index().await.unwrap();

    let tid = host
        .command(ClientFrame::StartThread {
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "r".into(),
            client_request_id: "resume-create".into(),
            kind: ThreadKind::User,
            title: Some("Resume stability".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: ProviderInstanceId::new("codex"),
                model: "gpt-5".into(),
                options: None,
            }),
            runtime_mode: Some(RuntimeMode::FullAccess),
            cwd: Some("/tmp".into()),
            text: Some("Which port does Quartz cluster run on?".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();

    tokio::time::timeout(Duration::from_secs(5), async {
        while fake.active_turn(&tid).is_none() {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("turn 1 active");
    assert_eq!(
        host.secrets_state()
            .memory()
            .model_manager()
            .active_sessions(),
        1,
        "active engine session must increment Bekko active_sessions"
    );
    assert!(fake.turn_texts(&tid)[0].contains("port 9443"));
    assert!(fake.finish_turn(&tid, "Port 9443."));
    tokio::time::timeout(Duration::from_secs(5), async {
        while host.store().card(&tid).unwrap().status != ThreadStatus::Idle {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("turn 1 settled");

    // Wait for the detached sidecar write to land, mutate USER.md on disk, and mark the live
    // engine session exited so the next turn resumes the same `EngineRef`.
    let sidecar = mem_root.join(".sessions").join(format!(
        "{}.json",
        goat2_memory::paths::sanitize_slug(tid.as_str())
    ));
    tokio::time::timeout(Duration::from_secs(3), async {
        while !sidecar.is_file() {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("session sidecar persisted");

    std::fs::write(
        mem_root.join("USER.md"),
        "- MUTATED_AFTER_STOP_MUST_NOT_BUST_RESUMED_CACHE.\n",
    )
    .unwrap();
    fake.mark_exited(&tid);

    // Turn 2 resumes the same `EngineRef`: must keep the EXACT same frozen L1 (`l1_hash` +
    // original fact) and MUST NOT re-inject the already-recalled Quartz chunk!
    host.command(ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "r".into(),
        client_request_id: "resume-in-2".into(),
        thread_id: tid.clone(),
        text: "Confirm Quartz cluster port again?".into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        model_override: None,
    })
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while fake.turn_texts(&tid).len() < 2 {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("turn 2 active");
    assert_eq!(
        host.secrets_state()
            .memory()
            .model_manager()
            .active_sessions(),
        1,
        "resumed engine session must increment Bekko active_sessions"
    );

    let starts = fake.start_instructions();
    assert_eq!(starts.len(), 2, "resumed engine started second process");
    assert_eq!(
        starts[0]
            .as_ref()
            .and_then(|i| i.append_system_prompt.as_deref()),
        starts[1]
            .as_ref()
            .and_then(|i| i.append_system_prompt.as_deref()),
        "resumed session must preserve identical frozen L1 block and l1_hash"
    );
    assert!(
        !fake.turn_texts(&tid)[1].contains("<recalled_memories"),
        "resumed session must preserve recalled_chunks dedup set: {}",
        fake.turn_texts(&tid)[1]
    );
    assert!(fake.finish_turn(&tid, "Confirmed."));
    tokio::time::timeout(Duration::from_secs(5), async {
        while host.store().card(&tid).unwrap().status != ThreadStatus::Idle {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("turn 2 settled");
    assert!(fake.crash(&tid, "session ended"));
    tokio::time::timeout(Duration::from_secs(3), async {
        while host
            .secrets_state()
            .memory()
            .model_manager()
            .active_sessions()
            != 0
        {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("exited session must decrement Bekko active_sessions back to 0");
    host.shutdown().await;
    assert_eq!(
        host.secrets_state()
            .memory()
            .model_manager()
            .active_sessions(),
        0,
        "host shutdown must leave zero leaked Bekko active_sessions"
    );
}

#[tokio::test]
async fn dynamic_capability_delta_injects_cua_and_screen_code_on_enable_and_preserves_on_decline() {
    use crate::api::WsHost;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::screen::app_port::fake::FakeApp;
    use crate::stall::StallRecorder;
    use crate::store::{LaneAStore, ThreadStore};
    use goat2_contracts::{ClientFrame, LogEvent, ModelSelection, ThreadStatus};
    use std::time::Duration;

    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().to_path_buf();
    let (store, _) = LaneAStore::open(&data).unwrap();
    let store = Arc::new(store);
    let fake = FakeEngine::new(FakeScript {
        auto_finish: true,
        turn_ms: 10,
        ..FakeScript::default()
    });
    let mut opts = crate::core::HostOptions::new(data.clone(), 1, "t".into(), "/tmp".into());
    opts.memory_sample = Duration::from_secs(3600);
    opts.app_engine = Some(Arc::new(FakeApp::new()));
    let host = crate::core::Host::open(
        opts,
        store.clone(),
        Arc::new(fake.clone()),
        StallRecorder::open(&data).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();

    // Start with Computer Use disabled in settings.
    let disable_cua: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "update_settings",
        "reqId": "cua-off-0",
        "clientRequestId": "cua-off-0",
        "computerUseEnabled": false
    }))
    .unwrap();
    host.command(disable_cua).await.unwrap();
    assert!(!host.settings_store().get().computer_use_enabled);

    let resp = host
        .command(ClientFrame::StartThread {
            interaction_mode: None,
            attachments: None,
            context_records: None,
            machine: None,
            req_id: "start-dyn".into(),
            client_request_id: "start-dyn".into(),
            kind: ThreadKind::User,
            title: Some("dyn-cap".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-6.1-terra".into(),
                options: None,
            }),
            runtime_mode: None,
            cwd: Some("/tmp".into()),
            text: Some("first turn".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap();
    let tid = resp.thread_id.expect("thread_id");

    let wait_attempts_and_idle = |count: usize| {
        let fake = fake.clone();
        let host = host.clone();
        let tid = tid.clone();
        async move {
            tokio::time::timeout(Duration::from_secs(10), async {
                loop {
                    let matching: Vec<Vec<String>> = fake
                        .turn_attempts()
                        .into_iter()
                        .filter(|(id, _)| id == &tid)
                        .map(|(_, texts)| texts)
                        .collect();
                    let idle = host
                        .store()
                        .card(&tid)
                        .is_some_and(|c| c.status == ThreadStatus::Idle);
                    if matching.len() >= count && idle {
                        return matching;
                    }
                    // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("timed out waiting for turn attempts and idle")
        }
    };

    let send_turn = |req_id: &str, text: &str| {
        let host = host.clone();
        let tid = tid.clone();
        let req = req_id.to_owned();
        let txt = text.to_owned();
        async move {
            let _ = crate::core::commands::ask(&host, &tid, |tx| {
                Msg::Input(
                    NewInput {
                        created_by: None,
                        sender_thread_id: None,
                        creation_source: None,
                        from: InputSource::User,
                        kind: None,
                        source: None,
                        request_hash: None,
                        mode: Some(InputMode::Followup),
                        text: txt,
                        attachments: Vec::new(),
                        context_records: Vec::new(),
                        client_request_id: req,
                        caller_run: None,
                        target_boundary: None,
                        model_override: None,
                    },
                    tx,
                )
            })
            .await
            .unwrap();
        }
    };

    // Turn 1: computerUseEnabled=false -> session instructions omit <computer_use>,
    // GOAT_CUA_ENABLED="off", and turn 1 has no capability delta.
    let attempts = wait_attempts_and_idle(1).await;
    let prompt = fake
        .start_instructions()
        .into_iter()
        .next()
        .flatten()
        .and_then(|i| i.append_system_prompt)
        .unwrap_or_default();
    assert!(
        !prompt.contains("<computer_use>"),
        "session started with computerUseEnabled=false must omit <computer_use>: {prompt}"
    );
    assert!(prompt.contains("<screen_code>"), "{prompt}");
    let start_env: std::collections::BTreeMap<_, _> =
        fake.start_skills()[0].safe_env().into_iter().collect();
    assert_eq!(
        start_env.get("GOAT_CUA_ENABLED").map(String::as_str),
        Some("off")
    );
    assert_eq!(attempts[0][0], "first turn");

    // Toggle computerUseEnabled=true mid-thread, and make the next turn Decline first!
    let enable_cua: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "update_settings",
        "reqId": "cua-on-1",
        "clientRequestId": "cua-on-1",
        "computerUseEnabled": true
    }))
    .unwrap();
    host.command(enable_cua).await.unwrap();
    assert!(host.settings_store().get().computer_use_enabled);

    fake.push_turn_result(
        &tid,
        TurnStartResult::Declined {
            reason: "transient engine busy".into(),
        },
    );
    send_turn("turn-2-declined", "please click the button").await;
    let (attempts, resend_req_id) = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let matching: Vec<Vec<String>> = fake
                .turn_attempts()
                .into_iter()
                .filter(|(id, _)| id == &tid)
                .map(|(_, texts)| texts)
                .collect();
            let open_resend = store.fold(&tid).and_then(|fold| {
                fold.open_requests
                    .into_iter()
                    .find(|r| r.request_id.as_str().starts_with("resend:"))
                    .map(|r| r.request_id)
            });
            if matching.len() >= 2
                && let Some(req_id) = open_resend
            {
                return (matching, req_id);
            }
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("timed out waiting for declined turn and resend request");
    // Joined part by part, as production builds them (native separators on Windows).
    let builtin = data.join("builtin-skills");
    let expected_sc_path = builtin.join("screen-code").join("SKILL.md");
    let expected_cua_path = builtin.join("computer-use").join("SKILL.md");
    assert!(expected_sc_path.is_file());
    assert!(expected_cua_path.is_file());
    let expected_sc_hint = format!(
        "Guide: {} (read when needed or on error).",
        crate::skills::compress_path_for_prompt(&expected_sc_path)
    );
    assert!(
        attempts[1][0].contains("<goat_capability_update>"),
        "{}",
        attempts[1][0]
    );
    assert!(
        attempts[1][0].contains("<computer_use>"),
        "{}",
        attempts[1][0]
    );
    assert!(
        attempts[1][0].contains(&expected_sc_hint),
        "{}",
        attempts[1][0]
    );

    // Resend the declined turn: because the previous turn Declined, injected_caps MUST NOT
    // have advanced, so the retried turn still receives the <goat_capability_update> delta!
    host.command(ClientFrame::ResolveRequest {
        machine: None,
        req_id: "resolve-resend".into(),
        client_request_id: "resolve-resend".into(),
        thread_id: tid.clone(),
        request_id: resend_req_id,
        outcome: goat2_contracts::RequestOutcome::Resend,
        option_id: None,
        text: None,
        answers: None,
    })
    .await
    .unwrap();
    let attempts = wait_attempts_and_idle(3).await;
    assert!(
        attempts[2][0].contains("<goat_capability_update>"),
        "declined turn must preserve capability delta for retry: {}",
        attempts[2][0]
    );
    assert!(
        attempts[2][0].contains("<computer_use>"),
        "{}",
        attempts[2][0]
    );
    assert!(
        attempts[2][0].contains(&expected_sc_hint),
        "{}",
        attempts[2][0]
    );
    assert!(attempts[2][0].ends_with("please click the button"));

    // Persisted InputAccepted.text must remain clean (never mutated with capability delta).
    let persisted_texts: Vec<String> = store
        .read_after(&tid, 0)
        .unwrap()
        .into_iter()
        .filter_map(|line| match line.event {
            LogEvent::InputAccepted(a) => Some(a.text),
            _ => None,
        })
        .collect();
    assert!(
        persisted_texts
            .iter()
            .any(|t| t == "please click the button")
    );
    assert!(
        persisted_texts
            .iter()
            .all(|t| !t.contains("<goat_capability_update>")),
        "persisted inputs must never contain capability delta: {persisted_texts:?}"
    );

    // Turn 4 with no capability change: must NOT repeat <goat_capability_update>.
    send_turn("turn-4-steady", "steady follow up").await;
    let attempts = wait_attempts_and_idle(4).await;
    assert_eq!(attempts[3][0], "steady follow up");

    // Turn 5 after shrinking (CUA OFF): no delta emitted, and injected_caps updates on accept.
    let disable_again: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "update_settings",
        "reqId": "cua-off-2",
        "clientRequestId": "cua-off-2",
        "computerUseEnabled": false
    }))
    .unwrap();
    host.command(disable_again).await.unwrap();
    send_turn("turn-5-shrunk", "cua off turn").await;
    let attempts = wait_attempts_and_idle(5).await;
    assert_eq!(attempts[4][0], "cua off turn");

    // Turn 6 after re-enabling (CUA ON again): delta is cleanly re-announced.
    let enable_again: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "update_settings",
        "reqId": "cua-on-3",
        "clientRequestId": "cua-on-3",
        "computerUseEnabled": true
    }))
    .unwrap();
    host.command(enable_again).await.unwrap();
    send_turn("turn-6-reenabled", "cua back on").await;
    let attempts = wait_attempts_and_idle(6).await;
    assert!(
        attempts[5][0].contains("<goat_capability_update>"),
        "re-enabling CUA should re-announce capability delta: {}",
        attempts[5][0]
    );
    assert!(
        attempts[5][0].contains("<computer_use>"),
        "{}",
        attempts[5][0]
    );

    host.shutdown().await;
}

/// A started host with one fake claudeAgent instance; runner replaces the platform's
/// start-time sandbox probe when set.
async fn claude_code_mode_host(
    dir: &std::path::Path,
    runner: Option<crate::core::SandboxProbeRunner>,
) -> (Host, crate::engine::fake::FakeEngine) {
    use crate::engine::EngineFactory;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    use std::collections::BTreeMap;
    use std::time::Duration;

    let (store, _) = LaneAStore::open(dir).unwrap();
    let claude = FakeEngine::new(FakeScript::default());
    let factories: BTreeMap<String, Arc<dyn EngineFactory>> = [(
        "claudeAgent".to_owned(),
        Arc::new(claude.clone()) as Arc<dyn EngineFactory>,
    )]
    .into_iter()
    .collect();
    let mut opts = crate::core::HostOptions::new(dir.to_path_buf(), 1, "t".into(), "/tmp".into());
    opts.memory_sample = Duration::from_secs(3600);
    opts.sandbox_probe_runner = runner;
    let host = crate::core::Host::open_with_factories(
        opts,
        Arc::new(store),
        factories,
        StallRecorder::open(dir).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    (host, claude)
}

/// Starts a claudeAgent thread and returns the system prompt its session started with.
async fn start_claude_code_mode_thread(
    host: &Host,
    claude: &crate::engine::fake::FakeEngine,
) -> String {
    use crate::api::WsHost;
    use goat2_contracts::{ClientFrame, ModelSelection};
    use std::time::Duration;

    let _resp = host
        .command(ClientFrame::StartThread {
            interaction_mode: None,
            attachments: None,
            context_records: None,
            machine: None,
            req_id: "start-claude-cm".into(),
            client_request_id: "start-claude-cm".into(),
            kind: ThreadKind::User,
            title: Some("claude-cm".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "claudeAgent".into(),
                model: "claude-sonnet-4-6".into(),
                options: None,
            }),
            runtime_mode: None,
            cwd: Some("/tmp".into()),
            text: Some("use code mode".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap();

    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(first) = claude.start_instructions().into_iter().next() {
                return first
                    .and_then(|i| i.append_system_prompt)
                    .unwrap_or_default();
            }
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("claude session start")
}

#[tokio::test]
async fn code_mode_skill_materializes_at_start_and_injects_pointer_for_claude_driver() {
    use std::collections::BTreeMap;
    use std::time::Duration;

    // Windows lists code mode only after the AppContainer first-run probe passed, and the
    // probe spawns the real helper.
    #[cfg(windows)]
    crate::screen::test_support::ensure_helper();
    let dir = tempfile::tempdir().unwrap();
    let (host, claude) = claude_code_mode_host(dir.path(), None).await;
    // The start-time probe runs off the request path; wait for its recorded outcome (the
    // timeout only guards against a hang, the probe has its own deadline).
    tokio::time::timeout(
        Duration::from_secs(180),
        host.sandbox_probe().wait_settled(),
    )
    .await
    .expect("sandbox probe settles");
    assert_eq!(host.sandbox_probe().gate_reason(), None);

    let prompt = start_claude_code_mode_thread(&host, &claude).await;

    let skills = claude.start_skills();
    assert_eq!(skills.len(), 1);
    let cm_path = skills[0]
        .code_mode_skill_path
        .as_ref()
        .expect("code-mode skill path materialized");
    assert!(cm_path.is_file());
    let env: BTreeMap<_, _> = skills[0].safe_env().into_iter().collect();
    assert_eq!(
        env.get("GOAT_CODE_MODE_SKILL").map(String::as_str),
        Some("on")
    );
    assert_eq!(
        env.get("GOAT_CODE_MODE_SKILL_PATH").map(String::as_str),
        Some(cm_path.to_string_lossy().as_ref())
    );
    assert!(prompt.contains("<code_mode>"), "{prompt}");
    let expected_cm_path = crate::skills::compress_path_for_prompt(cm_path);
    assert!(
        prompt.contains(&format!("Guide: {expected_cm_path} (when needed)."))
            || prompt.contains("Guide: [r0]/code-mode/SKILL.md (when needed)."),
        "{prompt}"
    );

    host.shutdown().await;
}

/// code-mode turned off in Settings keeps the code-mode skill and the <code_mode> block out of a
/// new session even though the provider, the probe and the sandbox would allow it.
#[tokio::test]
async fn a_disabled_code_mode_skill_keeps_code_mode_out_of_the_session_prompt() {
    use std::time::Duration;

    #[cfg(windows)]
    crate::screen::test_support::ensure_helper();
    let dir = tempfile::tempdir().unwrap();
    let (host, claude) = claude_code_mode_host(dir.path(), None).await;
    tokio::time::timeout(
        Duration::from_secs(180),
        host.sandbox_probe().wait_settled(),
    )
    .await
    .expect("sandbox probe settles");
    assert_eq!(host.sandbox_probe().gate_reason(), None);
    host.settings_store()
        .update(|s| s.disabled_built_in_skills = vec!["code-mode".to_owned()])
        .expect("settings update");

    let prompt = start_claude_code_mode_thread(&host, &claude).await;

    let skills = claude.start_skills();
    assert_eq!(skills.len(), 1);
    assert!(skills[0].code_mode_skill_path.is_none());
    assert!(!skills[0].built_in_skills.iter().any(|s| s == "code-mode"));
    assert!(!prompt.contains("<code_mode>"), "{prompt}");

    host.shutdown().await;
}

/// A sandbox_probe.json left in the data dir (what an earlier build wrote, or a forgery) does
/// not turn code mode on: the host deletes it, and until this start's probe passes the gate
/// says pending and no code-mode skill is offered.
#[tokio::test]
async fn a_forged_probe_file_does_not_enable_code_mode_before_the_probe_passes() {
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let forged = dir
        .path()
        .join(crate::screen::win_sandbox::LEGACY_PROBE_CACHE_FILE);
    std::fs::write(
        &forged,
        r#"{"version":1,"sandbox":"win-appcontainer-v1","helperSha256":"x","osBuild":"y"}"#,
    )
    .unwrap();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
    let release_rx = std::sync::Mutex::new(Some(release_rx));
    let runner: crate::core::SandboxProbeRunner = Arc::new(move |state, _helper| {
        let release = release_rx.lock().unwrap().take();
        Box::pin(async move {
            let run = state
                .probe_once(Duration::from_secs(3600), move || async move {
                    if let Some(release) = release {
                        let _ = release.await;
                    }
                    Ok(())
                })
                .await;
            match run.outcome {
                crate::screen::win_sandbox::SandboxProbeOutcome::Ok => Ok(()),
                crate::screen::win_sandbox::SandboxProbeOutcome::Failed(reason) => Err(reason),
            }
        })
    });
    let (host, claude) = claude_code_mode_host(dir.path(), Some(runner)).await;
    assert!(
        !forged.exists(),
        "the old probe file is deleted at host open"
    );
    assert_eq!(
        host.sandbox_probe().gate_reason().as_deref(),
        Some(crate::screen::win_sandbox::PROBE_PENDING_REASON)
    );
    let prompt = start_claude_code_mode_thread(&host, &claude).await;
    assert_eq!(claude.start_skills()[0].code_mode_skill_path, None);
    assert!(!prompt.contains("<code_mode>"), "{prompt}");

    // The probe passes: now the gate opens.
    release_tx.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(30), host.sandbox_probe().wait_settled())
        .await
        .expect("sandbox probe settles");
    assert_eq!(host.sandbox_probe().gate_reason(), None);
    host.shutdown().await;
}

#[tokio::test]
async fn failed_sandbox_probe_keeps_code_mode_off_and_surfaces_its_reason() {
    use std::time::Duration;

    const REASON: &str = "appcontainer_verify_failed: injected";
    let runner: crate::core::SandboxProbeRunner = Arc::new(|state, _helper| {
        Box::pin(async move {
            let run = state
                .probe_once(Duration::from_secs(60), || async { Err(REASON.to_owned()) })
                .await;
            match run.outcome {
                crate::screen::win_sandbox::SandboxProbeOutcome::Ok => Ok(()),
                crate::screen::win_sandbox::SandboxProbeOutcome::Failed(reason) => Err(reason),
            }
        })
    });
    let dir = tempfile::tempdir().unwrap();
    let (host, claude) = claude_code_mode_host(dir.path(), Some(runner)).await;
    tokio::time::timeout(Duration::from_secs(30), host.sandbox_probe().wait_settled())
        .await
        .expect("sandbox probe settles");
    assert_eq!(host.sandbox_probe().gate_reason().as_deref(), Some(REASON));

    // Code mode is not offered: no skill, no pointer, no code_mode guidance.
    let prompt = start_claude_code_mode_thread(&host, &claude).await;
    let skills = claude.start_skills();
    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0].code_mode_skill_path, None);
    assert!(!prompt.contains("<code_mode>"), "{prompt}");

    // The reason shows on the provider row (Auto code mode note)...
    let providers = host.providers_ready(Duration::from_secs(10)).await;
    let claude_row = providers
        .iter()
        .flatten()
        .find(|p| p.instance_id.as_str() == "claudeAgent")
        .expect("claudeAgent row");
    assert_eq!(
        claude_row.code_mode_note.as_deref(),
        Some(format!("Auto (currently Off: {REASON})").as_str())
    );

    // ...and in the host diagnostics log, written right after the outcome is recorded.
    let diag = host.diagnostics().expect("host diagnostics");
    let entry = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let found = diag
                .host_log()
                .recent(50, None, Some("sandbox"))
                .into_iter()
                .find(|e| e.level == crate::diagnostics::HostLogLevel::Warn);
            if let Some(entry) = found {
                return entry;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("sandbox probe failure in the host log");
    assert_eq!(entry.fields.unwrap()["reason"], REASON);

    host.shutdown().await;
}

#[tokio::test]
async fn resolve_owning_bot_walks_launched_by_ancestors_and_enforces_mcp_isolation() {
    use crate::api::{
        Caller, ErrorCode, McpHost, MemoryForgetArgs, MemoryReadArgs, MemoryRememberArgs,
        MemorySearchArgs, SurfaceResult, WsHost,
    };
    use crate::core::HostOptions;
    use crate::engine::fake::FakeEngine;
    use goat2_contracts::{
        ClientFrame, LaunchLineage, LaunchLineageKind, MemoryScope, ModelSelection, ProjectText,
        ProviderInstanceId, RuntimeMode,
    };

    let dir = tempfile::tempdir().unwrap();
    let mem_root = dir.path().join("memory");
    std::fs::create_dir_all(mem_root.join("projects")).unwrap();
    std::fs::write(mem_root.join("USER.md"), "- SHARED_LAUNCH_SECRET_99.\n").unwrap();
    std::fs::write(
        mem_root.join("projects/alpha.md"),
        "## Current\n- Shared alpha SHARED_LAUNCH_SECRET_99.\n",
    )
    .unwrap();

    let fake = Arc::new(FakeEngine::new(Default::default()));
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
        Arc::new(store),
        fake.clone(),
        crate::stall::StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();

    let main = host.bots_snapshot()[0].clone();
    crate::bot::commands::set_bot_exclude_shared_memory(&host, &main.bot_id, true)
        .await
        .expect("isolate bot");
    let v2_bot_path = crate::bot::notes::v2_notes_path(dir.path(), main.bot_id.as_str());
    std::fs::create_dir_all(v2_bot_path.parent().unwrap()).unwrap();
    std::fs::write(
        &v2_bot_path,
        "## Current\n- Bot-only SHARED_LAUNCH_SECRET_99.\n",
    )
    .unwrap();
    host.secrets_state().memory().rebuild_index().await.unwrap();

    // 1. Create a Worker under the isolated bot.
    let worker_tid = host
        .command(ClientFrame::StartThread {
            context_records: None,
            attachments: None,
            machine: None,
            req_id: "r".into(),
            client_request_id: "iso-worker-launch-1".into(),
            interaction_mode: None,
            kind: ThreadKind::Worker,
            title: Some("Bot worker".into()),
            bot_id: None,
            parent: Some(main.session_thread_id.clone()),
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: ProviderInstanceId::new("codex"),
                model: "gpt-5".into(),
                options: None,
            }),
            runtime_mode: Some(RuntimeMode::FullAccess),
            cwd: Some("/tmp".into()),
            text: None,
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .expect("worker thread id");

    // 2. Synthesize a top-level User thread card whose `launched_by` points to that worker
    //    (multi-hop: launched User thread -> Worker -> isolated Bot).
    let launched_tid = host
        .command(ClientFrame::StartThread {
            context_records: None,
            attachments: None,
            machine: None,
            req_id: "r2".into(),
            client_request_id: "iso-launched-1".into(),
            interaction_mode: None,
            kind: ThreadKind::User,
            title: Some("Launched by bot worker".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: ProviderInstanceId::new("codex"),
                model: "gpt-5".into(),
                options: None,
            }),
            runtime_mode: Some(RuntimeMode::FullAccess),
            cwd: Some("/tmp".into()),
            text: None,
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .expect("launched thread id");

    let mut launched_card = host.store().card(&launched_tid).expect("launched card");
    launched_card.launched_by = Some(LaunchLineage {
        kind: LaunchLineageKind::Launch,
        thread_id: ProjectText::parse(worker_tid.as_str()).unwrap(),
        environment_id: None,
        environment_label: None,
        thread_title: Some("Bot worker".into()),
        via: None,
        work_kind: None,
        run_id: None,
    });

    let resolved = resolve_owning_bot(&host, &launched_card)
        .expect("launched_by chain must resolve owning isolated bot");
    assert_eq!(resolved.bot_id, main.bot_id);
    assert!(resolved.exclude_shared_memory);

    // 3. Cycle protection: self-referential `launched_by` terminates cleanly without looping.
    let mut cyclic_card = launched_card.clone();
    cyclic_card.launched_by = Some(LaunchLineage {
        kind: LaunchLineageKind::Launch,
        thread_id: ProjectText::parse(cyclic_card.id.as_str()).unwrap(),
        environment_id: None,
        environment_label: None,
        thread_title: None,
        via: None,
        work_kind: None,
        run_id: None,
    });
    assert!(resolve_owning_bot(&host, &cyclic_card).is_none());

    // 4. Verify live `Host::memory_*` MCP ops enforce the resolved bot isolation!
    let bot_caller = Caller {
        thread_id: main.session_thread_id.clone(),
        run_id: RunId::new("run-bot-mcp"),
        process_generation: 1,
        kind: ThreadKind::Bot,
    };
    let read_shared = host
        .mcp()
        .memory_read(
            &bot_caller,
            MemoryReadArgs {
                path: "USER.md".into(),
                include_history: Some(false),
            },
        )
        .await;
    assert!(matches!(
        read_shared,
        SurfaceResult::Error { ref error } if error.code == ErrorCode::PermissionDenied
    ));

    let remember_shared = host
        .mcp()
        .memory_remember(
            &bot_caller,
            MemoryRememberArgs {
                scope: MemoryScope::User,
                text: "Should be denied".into(),
                memory_id: None,
                project_key: None,
                source_id: None,
                provenance: None,
                client_request_id: None,
                category: None,
                subject: None,
                entity_kind: None,
                due: None,
                status: None,
            },
        )
        .await;
    assert!(matches!(
        remember_shared,
        SurfaceResult::Error { ref error } if error.code == ErrorCode::PermissionDenied
    ));

    let forget_unscoped = host
        .mcp()
        .memory_forget(
            &bot_caller,
            MemoryForgetArgs {
                memory_id: None,
                sentence: Some("SHARED_LAUNCH_SECRET_99".into()),
                source_id: None,
                path: None,
                client_request_id: None,
            },
        )
        .await;
    assert!(matches!(
        forget_unscoped,
        SurfaceResult::Error { ref error } if error.code == ErrorCode::PermissionDenied
    ));

    let search = host
        .mcp()
        .memory_search(
            &bot_caller,
            MemorySearchArgs {
                query: "SHARED_LAUNCH_SECRET_99".into(),
                scope_environment_id: None,
                scope: None,
                project_key: None,
                thread_id: None,
                limit: Some(10),
            },
        )
        .await;
    let SurfaceResult::Ok { value, .. } = search else {
        panic!("expected ok search, got {search:?}");
    };
    let res: goat2_contracts::MemorySearchResult = serde_json::from_value(value).unwrap();
    assert_eq!(res.hits.len(), 1);
    assert!(
        res.hits[0]
            .path
            .starts_with(&format!("bots/{}/", main.bot_id))
    );

    // Regression check for R2-P1-1: a Worker thread spawned by an ordinary User thread MUST
    // keep access to shared memory (not fail closed as an orphaned bot), whereas an orphaned
    // Worker whose card names a deleted bot_id MUST fail closed!
    let user_parent_tid = host
        .command(ClientFrame::StartThread {
            context_records: None,
            attachments: None,
            machine: None,
            req_id: "r-up".into(),
            client_request_id: "user-parent-1".into(),
            interaction_mode: None,
            kind: ThreadKind::User,
            title: Some("User parent".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: ProviderInstanceId::new("codex"),
                model: "gpt-5".into(),
                options: None,
            }),
            runtime_mode: Some(RuntimeMode::FullAccess),
            cwd: Some("/tmp".into()),
            text: None,
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .expect("user parent tid");

    let user_worker_tid = host
        .command(ClientFrame::StartThread {
            context_records: None,
            attachments: None,
            machine: None,
            req_id: "r-uw".into(),
            client_request_id: "user-worker-1".into(),
            interaction_mode: None,
            kind: ThreadKind::Worker,
            title: Some("User worker".into()),
            bot_id: None,
            parent: Some(user_parent_tid.clone()),
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: ProviderInstanceId::new("codex"),
                model: "gpt-5".into(),
                options: None,
            }),
            runtime_mode: Some(RuntimeMode::FullAccess),
            cwd: Some("/tmp".into()),
            text: None,
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .expect("user worker tid");

    let user_worker_card = host
        .store()
        .card(&user_worker_tid)
        .expect("user worker card");
    assert!(matches!(
        resolve_owning_bot_status(&host, &user_worker_card),
        OwningBotResolution::NotABot
    ));
    let user_worker_caller = Caller {
        thread_id: user_worker_tid,
        run_id: RunId::new("run-user-worker"),
        process_generation: 1,
        kind: ThreadKind::Worker,
    };
    std::fs::write(
        host.secrets_state()
            .memory()
            .memory_root()
            .join("MEMORY.md"),
        "# Global Operating Rules\n- Shared rule visible to user workers.\n",
    )
    .unwrap();
    let uw_read = host
        .mcp()
        .memory_read(
            &user_worker_caller,
            MemoryReadArgs {
                path: "MEMORY.md".into(),
                include_history: Some(false),
            },
        )
        .await;
    assert!(
        matches!(uw_read, SurfaceResult::Ok { .. }),
        "worker started by an ordinary User thread must retain shared memory access: {uw_read:?}"
    );

    let orphaned_bot_worker_tid = host
        .command(ClientFrame::StartThread {
            context_records: None,
            attachments: None,
            machine: None,
            req_id: "r-obw".into(),
            client_request_id: "orphan-bot-worker-1".into(),
            interaction_mode: None,
            kind: ThreadKind::Worker,
            title: Some("Orphaned bot worker".into()),
            bot_id: Some(goat2_contracts::BotId::new("bot_deleted_ghost")),
            parent: Some(user_parent_tid),
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: ProviderInstanceId::new("codex"),
                model: "gpt-5".into(),
                options: None,
            }),
            runtime_mode: Some(RuntimeMode::FullAccess),
            cwd: Some("/tmp".into()),
            text: None,
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .expect("orphaned bot worker tid");

    let orphaned_card = host
        .store()
        .card(&orphaned_bot_worker_tid)
        .expect("orphaned card");
    assert!(matches!(
        resolve_owning_bot_status(&host, &orphaned_card),
        OwningBotResolution::OrphanedBot
    ));
    let orphaned_caller = Caller {
        thread_id: orphaned_bot_worker_tid,
        run_id: RunId::new("run-orphan"),
        process_generation: 1,
        kind: ThreadKind::Worker,
    };
    let orphan_read = host
        .mcp()
        .memory_read(
            &orphaned_caller,
            MemoryReadArgs {
                path: "MEMORY.md".into(),
                include_history: Some(false),
            },
        )
        .await;
    assert!(
        matches!(
            orphan_read,
            SurfaceResult::Error { ref error } if error.code == ErrorCode::PermissionDenied
        ),
        "orphaned bot worker must fail closed on shared memory: {orphan_read:?}"
    );

    host.shutdown().await;
}
