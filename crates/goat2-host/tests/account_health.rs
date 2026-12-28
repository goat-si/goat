//! Several accounts of one provider in a running host (docs/design/devlog/
//! 2026-12-22-multi-account-detection-core.md): what an engine says about its account reaches the
//! providers list, and signing one account out leaves the other's session, cooldown and usage alone.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{
    AccountClosedReason, AccountHealthStatus, ClientFrame, InputMode, ModelSelection,
    ProviderAccountHealth, ThreadId, ThreadKind,
};
use goat2_engine_api::{AccountErrorCode, AccountSignal, EngineEvent};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use serde_json::json;

async fn eventually(what: &str, f: impl Fn() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "timed out: {what}"
        );
        // discipline-allow: test-fixed-sleep bounded poll (10 s cap) of host state; no fake child or deadline under test
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn setup() -> (Host, FakeEngine, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let opts = HostOptions {
        memory_sample: Duration::from_secs(3600),
        ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
    };
    let (store, _) = LaneAStore::open(&path).unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    for id in ["codex", "codex-2"] {
        fake.set_probe_for(
            id,
            Ok(serde_json::from_value(json!({
                "installed": true, "version": "1.0.0", "status": "ready",
                "auth": {"status": "authenticated", "type": "chatgpt", "email": format!("{id}@example.com")},
                "models": [], "checkedAt": "2026-12-22T00:00:00Z",
            }))
            .unwrap()),
        );
    }
    let stall = StallRecorder::open(&path).unwrap();
    let host = Host::open(opts, Arc::new(store), Arc::new(fake.clone()), stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    host.command(ClientFrame::SetProviderInstance {
        req_id: "r".into(),
        client_request_id: "second-account".into(),
        instance_id: "codex-2".into(),
        driver: "codex".into(),
        acp_agent_id: None,
        enabled: true,
        display_name: None,
        config: Default::default(),
        environment: Vec::new(),
        create_only: false,
        machine: None,
    })
    .await
    .unwrap();
    let _list = host.watch_providers();
    eventually("both accounts are listed as signed in", || {
        ["codex", "codex-2"].iter().all(|id| {
            host.current_providers().is_some_and(|list| {
                list.iter()
                    .any(|e| e.instance_id.as_str() == *id && e.probe.auth.email.is_some())
            })
        })
    })
    .await;
    (host, fake, dir)
}

async fn running_thread(host: &Host, fake: &FakeEngine, instance: &str) -> ThreadId {
    let id = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            project_id: None,
            req_id: "r".into(),
            client_request_id: format!("start-{instance}"),
            kind: ThreadKind::User,
            title: Some("accounts".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: instance.into(),
                model: "gpt-6.1-terra".into(),
                options: None,
            }),
            runtime_mode: None,
            cwd: Some("/tmp".into()),
            text: Some("hello".into()),
            mode: None,
            workspace_strategy: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();
    eventually("the turn runs", || fake.active_turn(&id).is_some()).await;
    id
}

fn health(host: &Host, instance: &str) -> Option<ProviderAccountHealth> {
    host.current_providers()?
        .into_iter()
        .find(|e| e.instance_id.as_str() == instance)?
        .account_health
}

fn limited() -> EngineEvent {
    EngineEvent::AccountSignal {
        signal: AccountSignal::of(AccountErrorCode::UsageLimit),
    }
}

#[tokio::test]
async fn signing_out_one_account_leaves_the_other_and_moves_the_default() {
    let (host, fake, _dir) = setup().await;
    let first = running_thread(&host, &fake, "codex").await;
    let second = running_thread(&host, &fake, "codex-2").await;
    assert_eq!(
        health(&host, "codex"),
        None,
        "a plain open account sends nothing"
    );

    fake.emit(&first, limited());
    eventually("the first account cools down", || {
        health(&host, "codex").is_some()
    })
    .await;
    let shown = health(&host, "codex").unwrap();
    assert_eq!(shown.status, AccountHealthStatus::Cooldown);
    assert_eq!(
        shown.closed_reason,
        Some(AccountClosedReason::QuotaExhausted)
    );
    assert!(shown.cooldown_until.is_some());
    assert_eq!(health(&host, "codex-2"), None, "the sibling is not touched");

    fake.set_logout_succeeds();
    host.command(ClientFrame::ProviderAuthLogout {
        machine: None,
        req_id: "out".into(),
        client_request_id: "out".into(),
        instance_id: "codex".into(),
    })
    .await
    .unwrap();
    assert_eq!(fake.logouts(), 1);
    assert_eq!(
        fake.active_turn(&first),
        None,
        "the signed-out account's session is stopped"
    );
    assert!(
        fake.active_turn(&second).is_some(),
        "the sibling's turn still runs"
    );
    assert!(
        health(&host, "codex").is_none_or(|h| h.status != AccountHealthStatus::Cooldown),
        "the cooldown went with the sign-in"
    );
    let default = host.settings_store().get().driver_default_accounts;
    assert_eq!(default.get("codex").map(String::as_str), Some("codex-2"));

    // The sibling still reports for itself, and a completed turn shows that it works.
    fake.emit(&second, limited());
    eventually("the sibling cools down", || {
        health(&host, "codex-2").is_some()
    })
    .await;
    assert!(fake.finish_turn(&second, "done"));
    eventually("a completed turn ends an estimate", || {
        health(&host, "codex-2").is_none()
    })
    .await;
}

#[tokio::test]
async fn a_failed_sign_out_moves_nothing() {
    let (host, _fake, _dir) = setup().await;
    let refused = host
        .command(ClientFrame::ProviderAuthLogout {
            machine: None,
            req_id: "out".into(),
            client_request_id: "out".into(),
            instance_id: "codex".into(),
        })
        .await;
    assert!(refused.is_err());
    assert!(
        host.settings_store()
            .get()
            .driver_default_accounts
            .is_empty()
    );
}

/// A stated reset outlives the turn that ran when the limit was met, and ends with the next one that completes.
#[tokio::test]
async fn a_turn_started_after_a_stated_limit_reopens_the_account() {
    let (host, fake, _dir) = setup().await;
    let running = running_thread(&host, &fake, "codex").await;
    let in_six_days = goat2_engine_api::now_ms() + 6 * 24 * 3_600_000;
    let signal = AccountSignal {
        reset_at_ms: Some(in_six_days),
        ..AccountSignal::of(AccountErrorCode::UsageLimit)
    };
    fake.emit(&running, EngineEvent::AccountSignal { signal });
    let cooling =
        || health(&host, "codex").is_some_and(|h| h.status == AccountHealthStatus::Cooldown);
    eventually("the account cools down", cooling).await;
    assert!(fake.finish_turn(&running, "done"));
    let idle = || {
        host.store()
            .card(&running)
            .is_some_and(|card| card.active_run_id.is_none())
    };
    eventually("the first run ends", idle).await;
    assert!(cooling(), "that turn started before the limit");

    host.command(ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "again".into(),
        client_request_id: "again".into(),
        thread_id: running.clone(),
        text: "again".into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
    })
    .await
    .unwrap();
    eventually("the next turn runs", || {
        fake.active_turn(&running).is_some()
    })
    .await;
    assert!(fake.finish_turn(&running, "done"));
    eventually("a later turn reopens the account", || {
        health(&host, "codex").is_none()
    })
    .await;
}

/// The account a task runs on when the thread caller belongs to creates it and names none.
async fn child_account(host: &Host, caller: &goat2_host::api::Caller, key: &str) -> String {
    let result = create_child(host, caller, key).await;
    let goat2_host::api::SurfaceResult::Ok { value, .. } = result else {
        panic!("the task starts: {result:?}")
    };
    let child = value["childThreadId"]
        .as_str()
        .or_else(|| value["started"]["childThreadId"].as_str())
        .unwrap();
    let card = host.store().card(&ThreadId::new(child)).unwrap();
    assert_eq!(card.engine.model_selection.model, "gpt-6.1-terra");
    assert_eq!(
        card.engine.model_selection.instance_id,
        card.engine.provider_instance_id
    );
    card.engine.provider_instance_id.to_string()
}

/// What task.create answers when the thread caller belongs to names no account.
async fn create_child(
    host: &Host,
    caller: &goat2_host::api::Caller,
    key: &str,
) -> goat2_host::api::SurfaceResult {
    let service = goat2_host::mcp::Service::for_test(Arc::new(
        goat2_host_mcp_dispatch::McpSurface(host.clone()),
    ));
    let breaker = goat2_host::mcp::circuit_breaker::McpCircuitBreaker::new(
        goat2_host::mcp::circuit_breaker::CircuitBreakerConfig::default(),
    )
    .unwrap();
    let grant = goat2_host::api::McpGrant {
        thread_id: caller.thread_id.clone(),
        process_generation: caller.process_generation,
        host_generation: 1,
        model_id: None,
        screen_capable: true,
        driver_kind: Some("codex".into()),
        provider_instance_id: Some("codex".into()),
        code_mode_setting: goat2_contracts::ProviderCodeMode::Auto,
        agent_tool_listing: goat2_contracts::AgentToolListing::Core,
        client: None,
        aside_turn: None,
    };
    let args = json!({"task": "look", "mode": "async", "clientRequestId": key});
    service.call(&breaker, grant, "task.create", args).await
}

/// A task leaves its parent's used-up account by default, and is refused when a person turned that off.
#[tokio::test]
async fn a_child_task_leaves_a_closed_account_unless_a_person_turned_that_off() {
    use goat2_host_mcp_dispatch::mcp::extra_dispatch::test_support::start_thread_with_options;
    let (host, fake, _dir) = setup().await;
    let access = goat2_contracts::RuntimeMode::FullAccess;
    let (parent, caller) =
        start_thread_with_options(&host, &fake, "parent", "/tmp", access, None, None).await;
    assert_eq!(child_account(&host, &caller, "open").await, "codex");
    fake.emit(&parent, limited());
    eventually("the parent's account cools down", || {
        health(&host, "codex").is_some()
    })
    .await;
    assert_eq!(child_account(&host, &caller, "closed").await, "codex-2");
    host.settings_store()
        .update(|s| s.automatic_account_switching = false)
        .unwrap();
    let refused = create_child(&host, &caller, "off").await;
    let goat2_host::api::SurfaceResult::Error { error } = refused else {
        panic!("the task is refused: {refused:?}")
    };
    assert_eq!(error.reason, "no_open_account");
    assert!(error.details.unwrap()["retryAt"].is_string());
}
