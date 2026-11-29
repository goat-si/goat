//! Gap G9 (owner decision following v1 deriveLockedProvider): a thread keeps its provider; a
//! model on another provider instance is refused instead of running on the old driver.

use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{ClientFrame, ModelSelection, ThreadId, ThreadKind};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;

async fn setup() -> (Host, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let opts = HostOptions {
        memory_sample: Duration::from_secs(3600),
        ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
    };
    let (store, _) = LaneAStore::open(&path).unwrap();
    let stall = StallRecorder::open(&path).unwrap();
    let fake = FakeEngine::new(FakeScript::default());
    let host = Host::open(opts, Arc::new(store), Arc::new(fake), stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    (host, dir)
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
