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
        create_only: false,
        machine: None,
    })
    .await
    .unwrap();

    let thread_id = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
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
        create_only: false,
        machine: None,
    })
    .await
    .unwrap();

    let thread_id = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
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
        create_only: false,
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
                additional_workspace_roots: None,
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
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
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
        expected_run_id: None,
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
    let opencode = FakeEngine::new(FakeScript::default());
    opencode.set_supports_plan_mode(false);
    opencode.set_probe(Ok(probe("opencode-model")));
    let factories: BTreeMap<String, Arc<dyn EngineFactory>> = [
        (
            "codex".to_owned(),
            Arc::new(codex.clone()) as Arc<dyn EngineFactory>,
        ),
        (
            "opencode".to_owned(),
            Arc::new(opencode) as Arc<dyn EngineFactory>,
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
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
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

    // Defer a switch to opencode while codex is running.
    host.command(ClientFrame::UpdateBot {
        default_work_machine_id: None,
        fast_routing: None,
        cache_policy: None,
        runtime_mode: None,
        machine: None,
        tools: None,
        connectors: None,
        req_id: "r".into(),
        client_request_id: "drop-ub-1".into(),
        bot_id: main.bot_id.clone(),
        name: None,
        purpose: None,
        face: None,
        default_model_selection: Some(ModelSelection {
            instance_id: ProviderInstanceId::new("opencode"),
            model: "opencode-model".into(),
            options: None,
        }),
        instructions: None,
        exclude_shared_memory: None,
        final_confirm: None,
        capabilities: None,
        approved_fallbacks: None,
        expected_pool_owner: None,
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
                instance_id: ProviderInstanceId::new("opencode"),
                model: "opencode-model".into(),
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

    // Disable opencode before the active turn finishes.
    host.command(ClientFrame::SetProviderInstance {
        req_id: "r".into(),
        client_request_id: "drop-disable-opencode".into(),
        instance_id: "opencode".into(),
        driver: "opencode".into(),
        acp_agent_id: None,
        enabled: false,
        display_name: None,
        config: Default::default(),
        environment: Vec::new(),
        create_only: false,
        machine: None,
    })
    .await
    .unwrap();

    // Finish the turn: the thread stays on codex in Plan, while the person's opencode pick
    // stays the bot's default and its switch stays pending until opencode is back (no silent
    // downgrade, PRD v3 invariant 1: bot/registry.rs sync_bot_after_deferred_switch).
    let cursor_pick = ModelSelection {
        instance_id: ProviderInstanceId::new("opencode"),
        model: "opencode-model".into(),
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

include!("switch_blocker_tests/memory_revocation_tests.rs");
include!("switch_blocker_tests/session_restart_tests.rs");
include!("switch_blocker_tests/memory_policy_tests.rs");
include!("switch_blocker_tests/turn_recall_tests.rs");
include!("switch_blocker_tests/bot_isolation_tests.rs");
include!("switch_blocker_tests/resumed_recall_tests.rs");
include!("switch_blocker_tests/capability_changes_tests.rs");
include!("switch_blocker_tests/bot_ownership_tests.rs");
