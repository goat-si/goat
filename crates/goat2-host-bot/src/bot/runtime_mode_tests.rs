//! #4407: a bot's runtime mode (`BotProfile.runtime_mode`) follows `update_bot`, `create_bot`
//! and the bot chat's runtime mode picker (`change_thread` on its own thread), and moves only the
//! approval policy: capabilities, tools and memory isolation stay what the profile says.

use std::sync::Arc;

use goat2_contracts::{BotProfile, ClientFrame, ModelSelection, ProviderInstanceId, RuntimeMode};

use crate::core::{Host, HostOptions};
use crate::stall::StallRecorder;

async fn open_test_host(dir: &std::path::Path) -> Host {
    let (store, _) = crate::store::LaneAStore::open(dir).unwrap();
    let host = Host::open(
        {
            let mut opts = HostOptions::new(dir.to_path_buf(), 1, "t".into(), "/tmp".into());
            opts.bot_runtime = Some(crate::BotService::FACTORY);
            opts
        },
        Arc::new(store),
        Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
        StallRecorder::open(dir).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    host
}

async fn run(host: &Host, frame: ClientFrame) -> crate::api::CommandReply {
    use crate::api::WsHost;
    Box::pin(host.command(frame)).await
}

fn update(bot: &BotProfile, key: &str, mode: Option<RuntimeMode>) -> ClientFrame {
    ClientFrame::UpdateBot {
        default_work_machine_id: None,
        fast_routing: None,
        cache_policy: None,
        runtime_mode: mode,
        final_confirm: None,
        machine: None,
        tools: None,
        connectors: None,
        req_id: format!("req-{key}"),
        client_request_id: format!("cid-{key}"),
        bot_id: bot.bot_id.clone(),
        name: None,
        purpose: None,
        face: None,
        default_model_selection: None,
        instructions: None,
        exclude_shared_memory: None,
        capabilities: None,
        approved_fallbacks: None,
        expected_pool_owner: None,
    }
}

fn create(key: &str, mode: Option<RuntimeMode>) -> ClientFrame {
    ClientFrame::CreateBot {
        runtime_mode: mode,
        final_confirm: None,
        machine: None,
        req_id: format!("req-{key}"),
        client_request_id: format!("cid-{key}"),
        name: format!("Bot {key}"),
        purpose: "Runtime mode test".into(),
        face: goat2_contracts::BotFace {
            shape: "circle".into(),
            color: "#225588".into(),
            goat: false,
            image_url: None,
            image_crop: None,
        },
        model_selection: ModelSelection {
            instance_id: ProviderInstanceId::new("codex"),
            model: "gpt-5".into(),
            options: None,
        },
        approved_fallbacks: None,
    }
}

fn thread_mode(host: &Host, bot: &BotProfile) -> RuntimeMode {
    host.store()
        .card(&bot.session_thread_id)
        .expect("bot thread card")
        .engine
        .runtime_mode
}

/// The saved `bots/<botId>.json`, read back from disk.
fn saved(dir: &std::path::Path, bot: &BotProfile) -> serde_json::Value {
    let path = dir.join("bots").join(format!("{}.json", bot.bot_id));
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

#[tokio::test]
async fn update_bot_runtime_mode_moves_the_bot_thread_and_is_saved() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_test_host(dir.path()).await;
    let main = host.bots_snapshot()[0].clone();
    // A bot thread starts with the host default and the profile records nothing.
    assert_eq!(thread_mode(&host, &main), RuntimeMode::FullAccess);
    assert_eq!(main.runtime_mode, None);
    let caps_before = crate::bot::capabilities::effective_bot_capabilities(&main);

    let reply = run(
        &host,
        update(&main, "sup", Some(RuntimeMode::ApprovalRequired)),
    )
    .await
    .expect("update_bot runtimeMode");
    let profile = reply.bot.expect("bot in reply");
    assert_eq!(profile.runtime_mode, Some(RuntimeMode::ApprovalRequired));
    assert_eq!(thread_mode(&host, &main), RuntimeMode::ApprovalRequired);
    assert_eq!(saved(dir.path(), &main)["runtimeMode"], "approval-required");
    // Only the approval policy moved.
    let after = host.bot(&main.bot_id).unwrap();
    assert_eq!(
        crate::bot::capabilities::effective_bot_capabilities(&after),
        caps_before
    );
    assert_eq!(after.capabilities, main.capabilities);
    assert_eq!(after.tools, main.tools);
    assert_eq!(after.exclude_shared_memory, main.exclude_shared_memory);

    run(&host, update(&main, "full", Some(RuntimeMode::FullAccess)))
        .await
        .expect("back to full access");
    assert_eq!(thread_mode(&host, &main), RuntimeMode::FullAccess);
    assert_eq!(
        host.bot(&main.bot_id).unwrap().runtime_mode,
        Some(RuntimeMode::FullAccess)
    );
    // A later update without runtimeMode leaves it as it is.
    let mut rename = update(&main, "rename", None);
    if let ClientFrame::UpdateBot { purpose, .. } = &mut rename {
        *purpose = Some("still full access".into());
    }
    run(&host, rename).await.expect("rename");
    assert_eq!(thread_mode(&host, &main), RuntimeMode::FullAccess);
    assert_eq!(
        host.bot(&main.bot_id).unwrap().runtime_mode,
        Some(RuntimeMode::FullAccess)
    );
    host.shutdown().await;
}

#[tokio::test]
async fn update_bot_refuses_an_unknown_runtime_mode_before_changing_anything() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_test_host(dir.path()).await;
    let main = host.bots_snapshot()[0].clone();
    let refused = run(
        &host,
        update(&main, "unknown", Some(RuntimeMode::Unknown("later".into()))),
    )
    .await;
    assert!(refused.is_err(), "{refused:?}");
    assert_eq!(thread_mode(&host, &main), RuntimeMode::FullAccess);
    assert_eq!(host.bot(&main.bot_id).unwrap().runtime_mode, None);
    host.shutdown().await;
}

#[tokio::test]
async fn the_bot_chat_runtime_mode_picker_sets_the_bots_default() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_test_host(dir.path()).await;
    let main = host.bots_snapshot()[0].clone();
    run(
        &host,
        ClientFrame::ChangeThread {
            machine: None,
            req_id: "req-pick".into(),
            client_request_id: "cid-pick".into(),
            thread_id: main.session_thread_id.clone(),
            model_selection: None,
            runtime_mode: Some(RuntimeMode::Auto),
            interaction_mode: None,
            follow_up_mode: None,
        },
    )
    .await
    .expect("change_thread on the bot thread");
    assert_eq!(thread_mode(&host, &main), RuntimeMode::Auto);
    assert_eq!(
        host.bot(&main.bot_id).unwrap().runtime_mode,
        Some(RuntimeMode::Auto)
    );
    assert_eq!(saved(dir.path(), &main)["runtimeMode"], "auto");
    host.shutdown().await;
}

#[tokio::test]
async fn create_bot_applies_a_chosen_runtime_mode_and_defaults_to_full_access() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_test_host(dir.path()).await;
    let chosen = run(&host, create("edits", Some(RuntimeMode::AutoAcceptEdits)))
        .await
        .expect("create_bot with runtimeMode");
    let chosen = host.bot(&chosen.bot_id.unwrap()).unwrap();
    assert_eq!(chosen.runtime_mode, Some(RuntimeMode::AutoAcceptEdits));
    assert_eq!(thread_mode(&host, &chosen), RuntimeMode::AutoAcceptEdits);
    // Born with it: no later runtime mode change, so it never ran with another mode.
    let changes = host
        .store()
        .read_after(&chosen.session_thread_id, 0)
        .unwrap()
        .into_iter()
        .filter(|line| {
            matches!(
                &line.event,
                goat2_contracts::LogEvent::ThreadChanged(changed) if changed.runtime_mode.is_some()
            )
        })
        .count();
    assert_eq!(changes, 0, "the bot thread starts with the chosen mode");

    let plain = run(&host, create("plain", None)).await.expect("create_bot");
    let plain = host.bot(&plain.bot_id.unwrap()).unwrap();
    assert_eq!(plain.runtime_mode, None);
    assert_eq!(thread_mode(&host, &plain), RuntimeMode::FullAccess);
    host.shutdown().await;
}

#[tokio::test]
async fn a_runtime_mode_never_rides_with_a_policy_change() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_test_host(dir.path()).await;
    let main = host.bots_snapshot()[0].clone();
    run(
        &host,
        update(&main, "sup", Some(RuntimeMode::ApprovalRequired)),
    )
    .await
    .expect("supervised");
    let mut caps = goat2_contracts::bot::BotSessionCapabilities::PERSONAL_CAPABILITIES;
    caps.chats = false;
    let mut combined = update(&main, "combined", Some(RuntimeMode::FullAccess));
    if let ClientFrame::UpdateBot { capabilities, .. } = &mut combined {
        *capabilities = Some(caps);
    }
    assert!(run(&host, combined).await.is_err());
    let mut isolated = update(&main, "isolated", Some(RuntimeMode::FullAccess));
    if let ClientFrame::UpdateBot {
        exclude_shared_memory,
        ..
    } = &mut isolated
    {
        *exclude_shared_memory = Some(true);
    }
    assert!(run(&host, isolated).await.is_err());
    // Nothing changed: neither the mode nor the policy.
    let after = host.bot(&main.bot_id).unwrap();
    assert_eq!(thread_mode(&host, &main), RuntimeMode::ApprovalRequired);
    assert_eq!(after.runtime_mode, Some(RuntimeMode::ApprovalRequired));
    assert_eq!(after.capabilities, main.capabilities);
    assert_eq!(after.exclude_shared_memory, main.exclude_shared_memory);
    host.shutdown().await;
}
