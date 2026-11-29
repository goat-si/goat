//! Bot runtime on the fake engine (PRD part2/bot.md): the bot registry and main bot, the face
//! rule (owner, PRD Part 6), `update_bot` and a bot's default model against the live catalog.

use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{BotRole, ClientFrame, ThreadId};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;

struct T {
    host: Host,
    fake: FakeEngine,
    dir: tempfile::TempDir,
}

fn options(path: std::path::PathBuf, generation: u64) -> HostOptions {
    HostOptions {
        idle_stop: Duration::from_secs(30),
        ..HostOptions::new(path, generation, "ui-token".into(), "/tmp".into())
    }
}

async fn setup() -> T {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let (store, _) = LaneAStore::open(&path).unwrap();
    let stall = StallRecorder::open(&path).unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let host = Host::open(
        options(path, 1),
        Arc::new(store),
        Arc::new(fake.clone()),
        stall,
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    T { host, fake, dir }
}

async fn reopen(t: T) -> T {
    let T { host, fake, dir } = t;
    host.shutdown().await;
    drop(host);
    let path = dir.path().to_path_buf();
    let (store, report) = LaneAStore::open(&path).unwrap();
    let settled: Vec<ThreadId> = report
        .settled
        .iter()
        .map(|s| ThreadId::new(s.thread_id.clone()))
        .collect();
    let stall = StallRecorder::open(&path).unwrap();
    let host = Host::open(
        options(path, 2),
        Arc::new(store),
        Arc::new(fake.clone()),
        stall,
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&settled).await.unwrap();
    T { host, fake, dir }
}

async fn eventually(what: &str, f: impl Fn() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "timed out waiting for: {what}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn bot(t: &T) -> (goat2_contracts::BotProfile, ThreadId) {
    let b = t
        .host
        .bots()
        .into_iter()
        .find(|b| b.role == BotRole::Main)
        .unwrap();
    let id = b.session_thread_id.clone();
    (b, id)
}

async fn command(
    t: &T,
    frame: serde_json::Value,
) -> Result<goat2_contracts::CommandValue, goat2_contracts::CommandError> {
    let frame: ClientFrame = serde_json::from_value(frame).unwrap();
    t.host.command(frame).await
}

#[tokio::test]
async fn update_bot_checks_the_byte_cap_saves_and_moves_the_bot_thread_model() {
    let t = setup().await;
    let (b, id) = bot(&t);
    // 16384 characters fit the contract but not v1's 16384-byte store cap.
    let too_big = "é".repeat(16_384);
    let refused = command(
        &t,
        serde_json::json!({
            "type": "update_bot", "reqId": "r", "clientRequestId": "ub-1",
            "botId": b.bot_id, "instructions": too_big,
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(refused.reason, "invalid_request");
    let value = command(
        &t,
        serde_json::json!({
            "type": "update_bot", "reqId": "r", "clientRequestId": "ub-2",
            "botId": b.bot_id, "name": "Juno", "instructions": "Answer in Korean.",
            "defaultModelSelection": {"instanceId": "codex", "model": "gpt-6.1-terra"},
        }),
    )
    .await
    .unwrap();
    let bot2 = value.bot.unwrap();
    assert_eq!(bot2.name, "Juno");
    assert_eq!(bot2.purpose, b.purpose, "fields not given stay");
    assert_eq!(bot2.instructions.as_deref(), Some("Answer in Korean."));
    let saved: goat2_contracts::BotProfile = serde_json::from_slice(
        &std::fs::read(t.dir.path().join("bots").join(format!("{}.json", b.bot_id))).unwrap(),
    )
    .unwrap();
    assert_eq!(saved, bot2);
    assert_eq!(
        t.host
            .store()
            .card(&id)
            .unwrap()
            .engine
            .model_selection
            .model,
        "gpt-6.1-terra",
        "the bot's own thread runs the new default"
    );
    let cleared = command(
        &t,
        serde_json::json!({
            "type": "update_bot", "reqId": "r", "clientRequestId": "ub-3",
            "botId": b.bot_id, "instructions": "",
        }),
    )
    .await
    .unwrap()
    .bot
    .unwrap();
    assert_eq!(cleared.instructions, None, "empty instructions clear them");
    let missing = command(
        &t,
        serde_json::json!({
            "type": "update_bot", "reqId": "r", "clientRequestId": "ub-4",
            "botId": "bot_none", "name": "x",
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(missing.reason, "bot_not_found");
    // A model on a provider the thread cannot move to is refused, and nothing changes.
    let before = t.host.store().card(&id).unwrap().engine.model_selection;
    let refused = command(
        &t,
        serde_json::json!({
            "type": "update_bot", "reqId": "r", "clientRequestId": "ub-5",
            "botId": b.bot_id, "defaultModelSelection": {"instanceId": "nowhere", "model": "m"},
        }),
    )
    .await
    .unwrap_err();
    assert_ne!(refused.reason, "internal", "{refused:?}");
    assert_eq!(
        t.host.store().card(&id).unwrap().engine.model_selection,
        before
    );
    let now = t
        .host
        .bots()
        .into_iter()
        .find(|x| x.bot_id == b.bot_id)
        .unwrap();
    assert_eq!(now.default_model_selection, before);
}

#[tokio::test]
async fn the_bot_settings_model_picker_moves_the_profile_default() {
    let t = setup().await;
    let (b, id) = bot(&t);
    command(
        &t,
        serde_json::json!({
            "type": "change_thread", "reqId": "r", "clientRequestId": "ct-1", "threadId": id,
            "modelSelection": {"instanceId": "codex", "model": "gpt-6.1-terra"},
        }),
    )
    .await
    .unwrap();
    let now = t
        .host
        .bots()
        .into_iter()
        .find(|x| x.bot_id == b.bot_id)
        .unwrap();
    assert_eq!(now.default_model_selection.model, "gpt-6.1-terra");
}

#[tokio::test]
async fn the_goat_face_flag_is_ignored_and_the_main_face_is_not_editable() {
    let t = setup().await;
    let (main, _) = bot(&t);
    assert!(
        !main.face.goat,
        "the main face comes from its role, not the flag"
    );
    let created = command(&t, serde_json::json!({
        "type": "create_bot", "reqId": "r", "clientRequestId": "cb-1", "name": "Scout", "purpose": "research",
        "face": {"shape": "round", "color": "#10A37F", "goat": true},
        "modelSelection": {"instanceId": "codex", "model": "test-model"},
    })).await.unwrap();
    let member_id = created.bot_id.unwrap();
    let member = t
        .host
        .bots()
        .into_iter()
        .find(|b| b.bot_id == member_id)
        .unwrap();
    assert!(!member.face.goat, "a member bot never gets horns");
    let file = t.dir.path().join("bots").join(format!("{member_id}.json"));
    let saved: goat2_contracts::BotProfile =
        serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert!(!saved.face.goat);
    let up = command(
        &t,
        serde_json::json!({
            "type": "update_bot", "reqId": "r", "clientRequestId": "ub-f1", "botId": member_id,
            "face": {"shape": "square", "color": "#FF0000", "goat": true},
        }),
    )
    .await
    .unwrap()
    .bot
    .unwrap();
    assert!(!up.face.goat);
    assert_eq!(up.face.shape, "square");
    // The main bot's face is not editable; sending it back unchanged is fine.
    let refused = command(
        &t,
        serde_json::json!({
            "type": "update_bot", "reqId": "r", "clientRequestId": "ub-f2", "botId": main.bot_id,
            "face": {"shape": "round", "color": "#FF0000", "goat": false},
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(refused.reason, "not_allowed");
    let same = serde_json::to_value(&main.face).unwrap();
    command(
        &t,
        serde_json::json!({
            "type": "update_bot", "reqId": "r", "clientRequestId": "ub-f3", "botId": main.bot_id,
            "face": same, "name": "GOAT",
        }),
    )
    .await
    .unwrap();
    // Old data with the flag set still loads, flag off.
    let mut old = saved.clone();
    old.face.goat = true;
    std::fs::write(&file, serde_json::to_vec_pretty(&old).unwrap()).unwrap();
    let t = reopen(t).await;
    assert!(t.host.bots().iter().all(|b| !b.face.goat));
    let on_disk: goat2_contracts::BotProfile =
        serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert!(!on_disk.face.goat, "the old flag is stored false on load");
}

#[tokio::test]
async fn the_bot_default_model_follows_the_live_catalog() {
    let t = setup().await;
    let (b, id) = bot(&t);
    assert_eq!(
        b.default_model_selection.model, "gpt-6-astra",
        "v1 DEFAULT_MODEL before any catalog"
    );
    t.fake.set_probe(Ok(serde_json::from_value(serde_json::json!({
        "installed": true, "version": "1.0", "status": "ready",
        "auth": { "status": "authenticated", "type": "chatgpt" },
        "models": [
            { "slug": "gpt-6.1-terra", "name": "GPT-6.1 Terra", "isCustom": false, "isDefault": true, "capabilities": null },
            { "slug": "gpt-6.2-astra", "name": "GPT-6.2 Astra", "isCustom": false, "capabilities": null }
        ],
        "checkedAt": "2026-11-29T00:00:00Z"
    })).unwrap()));
    command(
        &t,
        serde_json::json!({"type": "refresh_providers", "reqId": "r", "clientRequestId": "rp-1"}),
    )
    .await
    .unwrap();
    eventually("bot default resolved", || {
        t.host
            .bots()
            .iter()
            .any(|x| x.bot_id == b.bot_id && x.default_model_selection.model == "gpt-6.2-astra")
    })
    .await;
    eventually("bot thread follows", || {
        t.host
            .store()
            .card(&id)
            .unwrap()
            .engine
            .model_selection
            .model
            == "gpt-6.2-astra"
    })
    .await;
    // Saved, so the next start begins from the resolved model.
    let saved: goat2_contracts::BotProfile = serde_json::from_slice(
        &std::fs::read(t.dir.path().join("bots").join(format!("{}.json", b.bot_id))).unwrap(),
    )
    .unwrap();
    assert_eq!(saved.default_model_selection.model, "gpt-6.2-astra");
}

#[tokio::test]
async fn a_bot_created_after_the_catalog_gets_its_model_resolved() {
    let t = setup().await;
    t.fake.set_probe(Ok(serde_json::from_value(serde_json::json!({
        "installed": true, "version": "1.0", "status": "ready",
        "auth": { "status": "authenticated", "type": "chatgpt" },
        "models": [
            { "slug": "gpt-6.1-terra", "name": "GPT-6.1 Terra", "isCustom": false, "isDefault": true, "capabilities": null },
            { "slug": "gpt-6.2-astra", "name": "GPT-6.2 Astra", "isCustom": false, "capabilities": null }
        ],
        "checkedAt": "2026-11-29T00:00:00Z"
    })).unwrap()));
    command(
        &t,
        serde_json::json!({"type": "refresh_providers", "reqId": "r", "clientRequestId": "rp-1"}),
    )
    .await
    .unwrap();
    let created = command(&t, serde_json::json!({
        "type": "create_bot", "reqId": "r", "clientRequestId": "cb-late", "name": "Scout", "purpose": "research",
        "face": {"shape": "round", "color": "#10A37F", "goat": false},
        "modelSelection": {"instanceId": "codex", "model": "gpt-6-astra"},
    })).await.unwrap();
    let member = created.bot_id.unwrap();
    eventually("the new bot's default resolved", || {
        t.host
            .bots()
            .iter()
            .any(|b| b.bot_id == member && b.default_model_selection.model == "gpt-6.2-astra")
    })
    .await;
}
