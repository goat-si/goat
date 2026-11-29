//! Gap G9 (owner decision following v1 deriveLockedProvider): a thread keeps its provider; a
//! model on another provider instance is refused instead of running on the old driver.

use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{ClientFrame, ModelSelection, ThreadId, ThreadKind};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;

async fn setup() -> (Host, tempfile::TempDir) {
    let (host, _fake, dir) = setup_with_fake().await;
    (host, dir)
}

async fn setup_with_fake() -> (Host, FakeEngine, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let opts = HostOptions {
        memory_sample: Duration::from_secs(3600),
        ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
    };
    let (store, _) = LaneAStore::open(&path).unwrap();
    let stall = StallRecorder::open(&path).unwrap();
    let fake = FakeEngine::new(FakeScript::default());
    let host = Host::open(opts, Arc::new(store), Arc::new(fake.clone()), stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    (host, fake, dir)
}

fn selection(instance: &str, model: &str) -> ModelSelection {
    ModelSelection {
        instance_id: instance.into(),
        model: model.into(),
        options: None,
    }
}

async fn started_thread(host: &Host) -> ThreadId {
    host.command(ClientFrame::StartThread {
        req_id: "r".into(),
        client_request_id: "start".into(),
        kind: ThreadKind::User,
        title: Some("g9".into()),
        bot_id: None,
        parent: None,
        side_chat_of: None,
        model_selection: Some(selection("codex", "gpt-6.1-terra")),
        runtime_mode: None,
        cwd: Some("/tmp".into()),
        text: Some("hello".into()),
        mode: None,
        workspace_strategy: None,
    })
    .await
    .unwrap()
    .thread_id
    .unwrap()
}

fn change(id: &ThreadId, key: &str, selection: ModelSelection) -> ClientFrame {
    ClientFrame::ChangeThread {
        req_id: "r".into(),
        client_request_id: key.into(),
        thread_id: id.clone(),
        model_selection: Some(selection),
        runtime_mode: None,
        follow_up_mode: None,
    }
}

#[tokio::test]
async fn a_model_on_another_provider_is_refused_and_nothing_changes() {
    let (host, _dir) = setup().await;
    let id = started_thread(&host).await;
    let refused = host
        .command(change(
            &id,
            "to-claude",
            selection("claudeAgent", "claude-sonnet-5-5"),
        ))
        .await
        .unwrap_err();
    assert_eq!(
        refused.reason,
        goat2_host::api::Reason::InvalidRequest.as_str()
    );
    assert_eq!(
        refused.message,
        "This thread runs on Codex. Start a new thread to use Claude."
    );
    let card = host.store().card(&id).unwrap();
    assert_eq!(card.engine.model_selection.model, "gpt-6.1-terra");
    assert_eq!(card.engine.model_selection.instance_id.to_string(), "codex");
}

#[tokio::test]
async fn a_model_or_effort_change_on_the_same_provider_still_applies() {
    let (host, _dir) = setup().await;
    let id = started_thread(&host).await;
    let mut next = selection("codex", "gpt-6.1-mini");
    next.options = Some(vec![goat2_contracts::ProviderOptionSelection {
        id: "reasoningEffort".into(),
        value: goat2_contracts::ProviderOptionSelectionValue::Text("high".into()),
    }]);
    host.command(change(&id, "same", next.clone()))
        .await
        .unwrap();
    let card = host.store().card(&id).unwrap();
    assert_eq!(card.engine.model_selection, next);
}

#[tokio::test]
async fn an_empty_thread_moves_to_another_instance_and_starts_there() {
    let (host, fake, _dir) = setup_with_fake().await;
    host.command(ClientFrame::SetProviderInstance {
        req_id: "r".into(),
        client_request_id: "codex-2".into(),
        instance_id: "codex-2".into(),
        driver: "codex".into(),
        acp_agent_id: None,
        enabled: true,
        display_name: Some("Account 2".into()),
        config: Default::default(),
        environment: Vec::new(),
    })
    .await
    .unwrap();
    // No input yet: the thread can still move.
    let id = host
        .command(ClientFrame::StartThread {
            req_id: "r".into(),
            client_request_id: "empty".into(),
            kind: ThreadKind::User,
            title: Some("empty".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(selection("codex", "gpt-6.1-terra")),
            runtime_mode: None,
            cwd: Some("/tmp".into()),
            text: None,
            mode: None,
            workspace_strategy: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();
    host.command(change(&id, "move", selection("codex-2", "gpt-6.1-terra")))
        .await
        .expect("an unstarted thread moves");
    let card = host.store().card(&id).unwrap();
    assert_eq!(card.engine.provider_instance_id.to_string(), "codex-2");
    // Its first run starts on the new instance.
    host.command(ClientFrame::SendInput {
        req_id: "r".into(),
        client_request_id: "first".into(),
        thread_id: id.clone(),
        text: "go".into(),
        mode: goat2_contracts::InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
    })
    .await
    .unwrap();
    let start = Instant::now();
    while fake.start_targets().is_empty() {
        assert!(start.elapsed() < Duration::from_secs(5), "no engine start");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let target = fake.start_targets().last().cloned().flatten().unwrap();
    assert_eq!(target.instance_id.to_string(), "codex-2");
    // Started now: moving back is refused.
    let refused = host
        .command(change(&id, "back", selection("codex", "gpt-6.1-terra")))
        .await
        .unwrap_err();
    assert_eq!(
        refused.message,
        "This thread runs on Codex (Account 2). Start a new thread to use Codex."
    );
}

/// An unstarted thread cannot move to an instance that is turned off: refused now with the
/// refusal its first start would give, and the thread keeps its instance (lane E review P3).
#[tokio::test]
async fn an_empty_thread_does_not_move_to_a_turned_off_instance() {
    let (host, _dir) = setup().await;
    host.command(ClientFrame::SetProviderInstance {
        req_id: "r".into(),
        client_request_id: "codex-off".into(),
        instance_id: "codex-off".into(),
        driver: "codex".into(),
        acp_agent_id: None,
        enabled: false,
        display_name: None,
        config: Default::default(),
        environment: Vec::new(),
    })
    .await
    .unwrap();
    let id = host
        .command(ClientFrame::StartThread {
            req_id: "r".into(),
            client_request_id: "empty".into(),
            kind: ThreadKind::User,
            title: Some("empty".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(selection("codex", "gpt-6.1-terra")),
            runtime_mode: None,
            cwd: Some("/tmp".into()),
            text: None,
            mode: None,
            workspace_strategy: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let refused = host
        .command(change(&id, "off", selection("codex-off", "gpt-6.1-terra")))
        .await
        .unwrap_err();
    assert_eq!(
        refused.message,
        "provider codex-off is turned off in settings"
    );
    let card = host.store().card(&id).unwrap();
    assert_eq!(card.engine.provider_instance_id.to_string(), "codex");
    assert_eq!(card.engine.model_selection.instance_id.to_string(), "codex");
}
