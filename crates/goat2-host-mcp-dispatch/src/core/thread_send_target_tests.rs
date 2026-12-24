//! What a `thread.send` result says about its target: a bot's own chat, an ordinary thread, and a caller
//! that may not read other threads.

use std::sync::Arc;

use goat2_contracts::bot::BotSessionCapabilities as Caps;
use goat2_contracts::{
    BotFace, BotProfile, BotRole, ModelSelection, RunId, RuntimeMode, ThreadId, ThreadKind,
};
use serde_json::{Value, json};

use crate::HostMcp as _;
use crate::api::{Caller, McpHost as _, SurfaceResult, ThreadSendArgs};
use crate::core::commands::{NewThread, create_thread, engine_config};
use crate::core::{Host, HostOptions};
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;

fn model() -> ModelSelection {
    ModelSelection {
        instance_id: "codex".into(),
        model: "gpt-5".into(),
        options: None,
    }
}

fn make_host() -> (tempfile::TempDir, Host) {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(
            dir.path().to_path_buf(),
            1,
            "t".into(),
            dir.path().display().to_string(),
        )
        .with_peer_tools(Arc::new(crate::McpDispatch)),
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    (dir, host)
}

fn bot(host: &Host, name: &str) -> BotProfile {
    let face = BotFace {
        shape: "circle".into(),
        color: "blue".into(),
        goat: false,
        image_url: None,
        image_crop: None,
    };
    crate::bot::registry::create_bot(
        host,
        name.into(),
        "test".into(),
        face,
        model(),
        BotRole::Member,
    )
    .unwrap()
}

fn worker_of(host: &Host, bot: &BotProfile) -> ThreadId {
    create_thread(
        host,
        None,
        NewThread {
            kind: ThreadKind::User,
            title: "Fix the parser".into(),
            bot_id: Some(bot.bot_id.clone()),
            parent: None,
            launched_by: None,
            bot_work_kind: None,
            side_chat_of: None,
            engine: engine_config(
                &model(),
                RuntimeMode::Auto,
                host.options().default_cwd.clone(),
            ),
            project_id: None,
        },
    )
    .unwrap()
    .id
}

fn running(host: &Host, bot: &BotProfile) -> Caller {
    let run_id = RunId::new("send-run");
    host.runtime_update(&bot.session_thread_id, |rt| {
        rt.kind = Some(ThreadKind::Bot);
        rt.active_run = Some(run_id.clone());
        rt.process_generation = 1;
        rt.session_alive = true;
    });
    Caller {
        thread_id: bot.session_thread_id.clone(),
        run_id,
        process_generation: 1,
        kind: ThreadKind::Bot,
    }
}

async fn send(host: &Host, caller: &Caller, target: &ThreadId, key: &str, text: &str) -> Value {
    let args: ThreadSendArgs = serde_json::from_value(json!({
        "threadId": target, "text": text, "clientRequestId": key,
    }))
    .unwrap();
    match host.mcp().thread_send(caller, args).await {
        SurfaceResult::Ok { value, .. } => value,
        refused => panic!("send refused: {refused:?}"),
    }
}

#[tokio::test]
async fn a_send_names_the_bot_chat_it_reached_and_a_retry_names_it_again() {
    let (_dir, host) = make_host();
    let (sender, target) = (bot(&host, "Shuffle"), bot(&host, "GOAT"));
    let caller = running(&host, &sender);
    let chat = &target.session_thread_id;
    let sent = send(&host, &caller, chat, "k1", "배포\n확인해줘").await;
    let retry = send(&host, &caller, chat, "k1", "배포\n확인해줘").await;
    assert_eq!(retry["deduplicated"], true);
    assert_eq!(retry["inputId"], sent["inputId"]);
    for value in [&sent, &retry] {
        assert_eq!(value["threadId"], chat.as_str());
        assert_eq!(value["messageId"], value["inputId"]);
        assert_eq!(value["title"], host.store().card(chat).unwrap().title);
        assert_eq!(value["targetKind"], "bot");
        assert_eq!(value["targetBotId"], target.bot_id.as_str());
        assert_eq!(value["targetBotName"], "GOAT");
        assert_eq!(value["messagePreview"], "배포 확인해줘");
    }
    assert!(sent.get("runId").is_some() && sent.get("steeredInto").is_some());
    host.shutdown().await;
}

#[tokio::test]
async fn a_thread_a_bot_started_is_named_without_a_bot() {
    let (_dir, host) = make_host();
    let sender = bot(&host, "Shuffle");
    let caller = running(&host, &sender);
    let target = worker_of(&host, &sender);
    let sent = send(&host, &caller, &target, "k1", "go on").await;
    assert_eq!(sent["title"], "Fix the parser");
    assert_eq!(sent["targetKind"], "user");
    assert_eq!(sent.get("targetBotId"), None);
    assert_eq!(sent.get("targetBotName"), None);
    host.shutdown().await;
}

/// The preview loses rule-matched and registered secrets before the cut at 160 characters.
#[tokio::test]
async fn a_preview_keeps_no_piece_of_a_secret_on_the_cut() {
    let (_dir, host) = make_host();
    let (sender, target) = (bot(&host, "Shuffle"), bot(&host, "GOAT"));
    let caller = running(&host, &sender);
    let registered = "plainwordsonlyvaluewithnoshape";
    let _live = host
        .secrets_state()
        .approval_values()
        .register(registered)
        .unwrap();
    let token = format!("sk-{}", "Ab3dE6gH".repeat(6));
    for (key, secret) in [("k1", registered), ("k2", token.as_str())] {
        let text = format!("{} {secret} tail", "가".repeat(145));
        let sent = send(&host, &caller, &target.session_thread_id, key, &text).await;
        let preview = sent["messagePreview"].as_str().unwrap();
        assert!(preview.chars().count() <= 160, "{preview}");
        assert!(!preview.contains(&secret[..5]), "{preview}");
    }
    host.shutdown().await;
}

/// A caller that may send but not read other threads learns nothing new about its target.
#[tokio::test]
async fn a_caller_without_history_gets_only_its_own_preview() {
    let (_dir, host) = make_host();
    let (sender, target) = (bot(&host, "Shuffle"), bot(&host, "GOAT"));
    for one in [&sender, &target] {
        crate::bot::registry::update_bot(&host, &one.bot_id, |b| {
            b.capabilities = Some(Caps {
                chats: true,
                ..Caps::NO_PERSONAL_CAPABILITIES
            });
        })
        .unwrap();
    }
    let caller = running(&host, &sender);
    let chat = &target.session_thread_id;
    let sent = send(&host, &caller, chat, "k1", "hello").await;
    let retry = send(&host, &caller, chat, "k1", "hello").await;
    for value in [&sent, &retry] {
        assert_eq!(value["messagePreview"], "hello");
        for key in ["title", "targetKind", "targetBotId", "targetBotName"] {
            assert_eq!(value.get(key), None, "{key}");
        }
    }
    host.shutdown().await;
}
