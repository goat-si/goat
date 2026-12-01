//! Audit item 1 (owner 2026-12-01): every session gets GOAT's rules (v1 goatInstructionsText,
//! orchestrationInstructions.ts @ 916b5ccc1b2): before this, non-bot threads started with no
//! instructions at all, so agents never saw GOAT's delegation and completion rules.

use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{ClientFrame, ModelSelection, ThreadKind};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;

async fn host(mcp: bool) -> (Host, FakeEngine, tempfile::TempDir) {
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
    if mcp {
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    }
    host.start(&[]).await.unwrap();
    (host, fake, dir)
}

async fn first_instructions(host: &Host, fake: &FakeEngine) -> String {
    host.command(ClientFrame::StartThread {
        attachments: None,
        machine: None,
        req_id: "r".into(),
        client_request_id: "start".into(),
        kind: ThreadKind::User,
        title: Some("rules".into()),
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
        text: Some("hello".into()),
        mode: None,
        workspace_strategy: None,
        project_id: None,
    })
    .await
    .unwrap();
    let start = Instant::now();
    loop {
        if let Some(first) = fake.start_instructions().first().cloned() {
            return first
                .and_then(|i| i.append_system_prompt)
                .unwrap_or_default();
        }
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "no session start"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn a_user_thread_session_gets_the_goat_rules() {
    let (host, fake, _dir) = host(true).await;
    let text = first_instructions(&host, &fake).await;
    assert!(text.starts_with("## GOAT development discipline"), "{text}");
    assert!(text.contains("## GOAT orchestration"), "{text}");
    assert!(text.contains("`thread.start` delegates"), "{text}");
    // No rule points at a path this host does not serve.
    assert!(!text.contains("memory.recall"), "{text}");
    assert!(!text.contains("thread.launch"), "{text}");
}

#[tokio::test]
async fn without_goat_tools_only_the_development_discipline_goes() {
    let (host, fake, _dir) = host(false).await;
    let text = first_instructions(&host, &fake).await;
    assert!(text.starts_with("## GOAT development discipline"), "{text}");
    assert!(!text.contains("## GOAT orchestration"), "{text}");
}
