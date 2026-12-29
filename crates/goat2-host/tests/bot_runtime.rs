//! Bot runtime on the fake engine (PRD part2/bot.md): the bot registry and main bot, the face
//! rule (owner, PRD Part 6), `update_bot` and a bot's default model against the live catalog.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_mcp_dispatch::HostMcp as _;
use goat2_host_testkit as _;

use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{
    BotRole, ClientFrame, InputMode, ItemId, LogEvent, NotifyKind, ThreadId, TurnItemBody,
    UserNotified,
};
use goat2_host::api::{Caller, McpHost, SurfaceResult, UserSendArgs, WsHost};
use goat2_host::bot::fast_tier::{FAST_TIER_HINT, with_hint};
use goat2_host::bot::guards::{GuardOptions, SESSION_WORKING};
use goat2_host::bot::notes;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::EngineEvent;
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript, assistant_item};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;

#[path = "bot_runtime/held_results.rs"]
mod held_results;

struct T {
    host: Host,
    fake: FakeEngine,
    dir: tempfile::TempDir,
}

fn guards() -> GuardOptions {
    GuardOptions {
        ack_after: Duration::from_millis(300),
        fixed_after: Duration::from_millis(900),
        check_every: Duration::from_millis(50),
        expiry_tick: Duration::from_millis(100),
        ..Default::default()
    }
}

/// A host with test options changed by \`change\`.
async fn setup_opts(change: impl FnOnce(&mut HostOptions)) -> T {
    setup_prepared(|_| {}, change).await
}

/// A host whose data folder `prep` changed before it opened.
async fn setup_prepared(
    prep: impl FnOnce(&std::path::Path),
    change: impl FnOnce(&mut HostOptions),
) -> T {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    prep(&path);
    let (store, _) = LaneAStore::open(&path).unwrap();
    let stall = StallRecorder::open(&path).unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let mut opts = options(path, 1);
    change(&mut opts);
    let host = Host::open(opts, Arc::new(store), Arc::new(fake.clone()), stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    T { host, fake, dir }
}

/// A host whose expiry timer does not run during the test (an answer must meet the deadline
/// itself).
async fn setup_slow_expiry() -> T {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let (store, _) = LaneAStore::open(&path).unwrap();
    let stall = StallRecorder::open(&path).unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let mut opts = options(path, 1);
    opts.bot_guards.expiry_tick = Duration::from_secs(3600);
    let host = Host::open(opts, Arc::new(store), Arc::new(fake.clone()), stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    T { host, fake, dir }
}

fn options(path: std::path::PathBuf, generation: u64) -> HostOptions {
    HostOptions {
        bot_runtime: Some(goat2_host::bot::runtime::BotService::FACTORY),
        bot_proposals_enabled: true,
        idle_stop: Duration::from_secs(30),
        bot_guards: guards(),
        ..HostOptions::new(path, generation, "ui-token".into(), "/tmp".into())
    }
}

async fn setup() -> T {
    setup_with(true).await
}

async fn setup_with(steering: bool) -> T {
    setup_steering_opts(steering, |_| {}).await
}

/// Guard timers far beyond the test: no host line can land on a loaded machine (for tests that
/// are not about the timers).
fn quiet(o: &mut HostOptions) {
    o.bot_guards.ack_after = Duration::from_secs(300);
    o.bot_guards.fixed_after = Duration::from_secs(600);
}

async fn setup_quiet() -> T {
    setup_opts(quiet).await
}

async fn setup_steering_opts(steering: bool, change: impl FnOnce(&mut HostOptions)) -> T {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let (store, _) = LaneAStore::open(&path).unwrap();
    let stall = StallRecorder::open(&path).unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    if !steering {
        fake.without_steering();
    }
    let mut opts = options(path, 1);
    change(&mut opts);
    let host = Host::open(opts, Arc::new(store), Arc::new(fake.clone()), stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    T { host, fake, dir }
}

async fn reopen(t: T) -> T {
    reopen_opts(t, |_| {}).await
}

async fn reopen_opts(t: T, change: impl FnOnce(&mut HostOptions)) -> T {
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
    let mut opts = options(path, 2);
    change(&mut opts);
    let host = Host::open(opts, Arc::new(store), Arc::new(fake.clone()), stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&settled).await.unwrap();
    T { host, fake, dir }
}

async fn eventually(what: &str, f: impl Fn() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(
            start.elapsed() < Duration::from_secs(30),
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

async fn say(t: &T, id: &ThreadId, key: &str, text: &str) {
    t.host
        .command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: format!("r-{key}"),
            client_request_id: key.into(),
            thread_id: id.clone(),
            text: text.into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap();
}

/// A person's message with no mode: the thread decides (bots steer when the engine can).
async fn say_default(t: &T, id: &ThreadId, key: &str, text: &str) {
    let frame: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "send_input",
        "reqId": format!("r-{key}"),
        "clientRequestId": key,
        "threadId": id,
        "text": text,
    }))
    .unwrap_or_else(|_| ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: format!("r-{key}"),
        client_request_id: key.into(),
        thread_id: id.clone(),
        text: text.into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
    });
    t.host.command(frame).await.unwrap();
}

/// The run ended and the thread is idle in the store (the actor finished it).
async fn settled(t: &T, id: &ThreadId) {
    eventually("settled", || {
        !running(t, id)
            && t.host.store().card(id).unwrap().status == goat2_contracts::ThreadStatus::Idle
    })
    .await;
}

/// Makes the idle bot session look as if its last run ended longer ago than the engine idle stop. The card turns idle
/// before the actor's end-of-run hook stamps the idle clock, and that stamp would replace this one. So the actor first
/// answers a message it refuses without any effect: it takes the next message only after the run's end is done.
async fn make_cold(t: &T, id: &ThreadId) {
    settled(t, id).await;
    let unknown = goat2_contracts::InputId::new("in_unknown");
    let refused = t.host.start_queued_input(id, &unknown).await.unwrap_err();
    assert_eq!(refused.code.as_str(), "thread_running");
    goat2_host::bot::brief::note_activity(
        &t.host,
        id,
        chrono::Utc::now()
            - chrono::Duration::from_std(goat2_host::bot::brief::NOTES_IDLE_ABSORB).unwrap()
            - chrono::Duration::seconds(1),
    );
}

fn running(t: &T, id: &ThreadId) -> bool {
    t.fake.active_turn(id).is_some()
}

/// The MCP caller of the thread's latest session. The token exists once the engine start ran,
/// and the start resolves the session's skills off the actor first (`spawn_blocking`), so it can
/// land after the input was accepted: wait for it the way a session's first tool call would.
async fn caller(t: &T, id: &ThreadId) -> Caller {
    let latest_token = || {
        t.fake.calls().into_iter().rev().find_map(|c| match c {
            FakeCall::Start {
                thread_id,
                mcp_token,
                ..
            } if &thread_id == id => Some(mcp_token),
            _ => None,
        })
    };
    eventually("the session's engine start", || latest_token().is_some()).await;
    let token = latest_token().unwrap();
    let grant = t.host.mcp().grant(&token).unwrap();
    let start = Instant::now();
    loop {
        if let Ok(c) = t.host.mcp().caller(&grant).await {
            return c;
        }
        assert!(start.elapsed() < Duration::from_secs(30));
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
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
    assert_eq!(saved, *bot2);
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
async fn the_goat_face_flag_is_ignored_and_the_main_face_is_editable() {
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
    // The main bot's face is editable; the legacy goat flag is still forced false.
    let main_up = command(
        &t,
        serde_json::json!({
            "type": "update_bot", "reqId": "r", "clientRequestId": "ub-f2", "botId": main.bot_id,
            "face": {"shape": "round", "color": "#FF0000", "goat": true},
        }),
    )
    .await
    .unwrap()
    .bot
    .unwrap();
    assert!(!main_up.face.goat);
    assert_eq!(main_up.face.shape, "round");
    assert_eq!(main_up.face.color, "#FF0000");
    let same = serde_json::to_value(&main.face).unwrap();
    let restored = command(
        &t,
        serde_json::json!({
            "type": "update_bot", "reqId": "r", "clientRequestId": "ub-f3", "botId": main.bot_id,
            "face": same, "name": "GOAT",
        }),
    )
    .await
    .unwrap()
    .bot
    .unwrap();
    assert_eq!(restored.face, main.face);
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
async fn a_bot_registers_lists_and_cancels_a_wait_through_mcp() {
    use goat2_host::api::{BotCancelWaitArgs, BotListWaitsArgs, BotWaitUntilArgs, WaitCondition};
    let t = setup().await;
    let (_, id) = bot(&t);
    say(&t, &id, "wait-start", "watch a file").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let path = t.dir.path().join("not-yet-created");
    let args = BotWaitUntilArgs {
        condition: WaitCondition::FileExists {
            path: path.to_string_lossy().into_owned(),
        },
        ttl_seconds: None,
        label: None,
        client_request_id: Some("wait-runtime-1".into()),
    };
    let result = t.host.mcp().bot_wait_until(&me, args.clone()).await;
    let SurfaceResult::Ok { value, .. } = result else {
        panic!("{result:?}")
    };
    assert_eq!(value["state"], "watching");
    let wait_id = value["waitId"].as_str().unwrap().to_owned();
    let result = t.host.mcp().bot_list_waits(&me, BotListWaitsArgs {}).await;
    assert!(
        matches!(result, SurfaceResult::Ok { value, .. } if value["waits"][0]["waitId"] == wait_id)
    );
    let result = t
        .host
        .mcp()
        .bot_cancel_wait(
            &me,
            BotCancelWaitArgs {
                wait_id: wait_id.clone(),
                client_request_id: None,
            },
        )
        .await;
    assert!(matches!(result, SurfaceResult::Ok { value, .. } if value["cancelled"] == true));
    let result = t.host.mcp().bot_wait_until(&me, args).await;
    assert!(
        matches!(result, SurfaceResult::Ok { value, .. } if value["state"] == "watching" && value["waitId"] != wait_id)
    );
}

#[tokio::test]
async fn a_bot_reads_and_changes_its_notes_through_mcp() {
    let t = setup().await;
    let (b, id) = bot(&t);
    say(&t, &id, "m-1", "remember that PRs are drafts").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let change =
        |note: &str, replaces: Option<&str>, key: &str| goat2_host::api::BotNotesChangeArgs {
            note: note.into(),
            replaces: replaces.map(str::to_owned),
            client_request_id: Some(key.into()),
        };
    let saved = t
        .host
        .mcp()
        .bot_notes_change(&me, change("Open PRs as drafts", None, "k1"))
        .await;
    assert!(
        matches!(&saved, SurfaceResult::Ok { value, .. } if value["saved"] == true),
        "{saved:?}"
    );
    let again = t
        .host
        .mcp()
        .bot_notes_change(&me, change("Open PRs as drafts", None, "k1"))
        .await;
    assert!(
        matches!(&again, SurfaceResult::Ok { value, .. } if value["saved"] == false && value["reason"] == "already_saved")
    );
    let fixed = t
        .host
        .mcp()
        .bot_notes_change(
            &me,
            change(
                "Open PRs ready for review",
                Some("Open PRs as drafts"),
                "k2",
            ),
        )
        .await;
    assert!(
        matches!(&fixed, SurfaceResult::Ok { value, .. } if value["correction"] == "replaced"),
        "{fixed:?}"
    );
    let read = t
        .host
        .mcp()
        .bot_notes_read(&me, goat2_host::api::BotNotesReadArgs { query: None })
        .await;
    let SurfaceResult::Ok { value, .. } = read else {
        panic!("{read:?}")
    };
    let standing = value["standing"].as_str().unwrap();
    assert!(standing.contains("Open PRs ready for review"));
    assert!(!standing.contains(": Open PRs as drafts"));
    let file = std::fs::read_to_string(notes::notes_path(t.dir.path(), b.bot_id.as_str())).unwrap();
    assert!(file.starts_with(notes::NOTES_HEADER));
    assert_eq!(file.lines().filter(|l| l.starts_with("- ")).count(), 2);
}

#[tokio::test]
async fn bot_proposal_retry_accept_and_dismiss() {
    let t = setup_quiet().await;
    assert!(WsHost::serves_bot_proposals(&t.host));
    assert!(McpHost::bot_proposals_enabled(t.host.mcp()));
    let (_, thread) = bot(&t);
    say(&t, &thread, "proposal-start", "propose a helper").await;
    let me = caller(&t, &thread).await;
    let args = goat2_host::api::BotProposeArgs {
        name: "Helper".into(),
        face: None,
        purpose: "Help".into(),
        instructions: Some("Be helpful".into()),
        reason: "Need help".into(),
        client_request_id: "proposal-one".into(),
    };
    let mut outsider = me.clone();
    outsider.kind = goat2_contracts::ThreadKind::User;
    let refused = t.host.mcp().bot_propose(&outsider, args.clone()).await;
    assert!(matches!(refused, SurfaceResult::Error { ref error } if error.reason == "not_a_bot"));
    let first = t.host.mcp().bot_propose(&me, args.clone()).await;
    let SurfaceResult::Ok { value, .. } = first else {
        panic!("{first:?}")
    };
    let proposal_id = value["proposalId"].as_str().unwrap().to_owned();
    let reconciled = t
        .host
        .mcp()
        .bot_proposals(
            &me,
            goat2_host::api::BotProposalsArgs {
                client_request_id: "proposal-one".into(),
            },
        )
        .await;
    assert!(
        matches!(reconciled, SurfaceResult::Ok { value, .. } if value["botProposals"][0]["proposalId"] == proposal_id)
    );
    let again = t.host.mcp().bot_propose(&me, args.clone()).await;
    assert!(matches!(again, SurfaceResult::Ok { value, .. } if value["proposalId"] == proposal_id));
    let mut changed = args.clone();
    changed.name = "Different".into();
    let conflict = t.host.mcp().bot_propose(&me, changed).await;
    assert!(
        matches!(conflict, SurfaceResult::Error { ref error } if error.reason == "idempotency_conflict")
    );
    let listed = command(
        &t,
        serde_json::json!({"type":"list_bot_proposals", "reqId":"l", "clientRequestId":"list"}),
    )
    .await
    .unwrap();
    assert_eq!(listed.bot_proposals.unwrap()[0].proposal_id, proposal_id);
    let mut changes = t.host.watch_cards();
    let resolve = |key: &str, accept: bool| serde_json::json!({"type":"resolve_bot_proposal", "reqId":key, "clientRequestId":key, "proposalId":proposal_id, "accept":accept});
    let accepted = command(&t, resolve("accept", true)).await.unwrap();
    let reconciled = t
        .host
        .mcp()
        .bot_proposals(
            &me,
            goat2_host::api::BotProposalsArgs {
                client_request_id: "proposal-one".into(),
            },
        )
        .await;
    assert!(
        matches!(reconciled, SurfaceResult::Ok { value, .. } if value["botProposals"][0]["status"] == "accepted")
    );
    let profile = accepted.bot.as_ref().unwrap();
    assert_eq!(profile.name, "Helper");
    assert_eq!(profile.purpose, "Help");
    assert_eq!(profile.instructions.as_deref(), Some("Be helpful"));
    assert_eq!(profile.face.shape, "squircle");
    assert_eq!(profile.role, BotRole::Member);
    assert!(std::iter::from_fn(|| changes.try_recv().ok()).any(|event| matches!(event, goat2_host::api::CardUpdate::BotChanged(bot) if Some(&bot.bot_id) == accepted.bot_id.as_ref())));
    let again = command(&t, resolve("accept-again", true)).await.unwrap();
    assert_eq!(accepted.bot_id, again.bot_id);
    assert!(
        t.host
            .bots()
            .iter()
            .any(|b| Some(&b.bot_id) == accepted.bot_id.as_ref())
    );
    let mut next = args;
    next.client_request_id = "proposal-two".into();
    let SurfaceResult::Ok { value, .. } = t.host.mcp().bot_propose(&me, next).await else {
        panic!("second proposal refused")
    };
    let second = value["proposalId"].as_str().unwrap();
    command(&t, serde_json::json!({"type":"resolve_bot_proposal", "reqId":"dismiss", "clientRequestId":"dismiss", "proposalId":second, "accept":false})).await.unwrap();
    let error = command(&t, serde_json::json!({"type":"resolve_bot_proposal", "reqId":"after-dismiss", "clientRequestId":"after-dismiss", "proposalId":second, "accept":true})).await.unwrap_err();
    assert_eq!(error.reason, "not_found");
    let t = reopen(t).await;
    let after_restart = command(&t, resolve("accept-after-restart", true))
        .await
        .unwrap();
    assert_eq!(accepted.bot_id, after_restart.bot_id);
}

#[tokio::test]
async fn bot_proposals_are_refused_with_the_kill_switch() {
    let t = setup_opts(|opts| {
        quiet(opts);
        opts.bot_proposals_enabled = false;
    })
    .await;
    assert!(!WsHost::serves_bot_proposals(&t.host));
    assert!(!McpHost::bot_proposals_enabled(t.host.mcp()));
    let (_, thread) = bot(&t);
    say(&t, &thread, "off-start", "propose a helper").await;
    let me = caller(&t, &thread).await;
    let result = t
        .host
        .mcp()
        .bot_propose(
            &me,
            goat2_host::api::BotProposeArgs {
                name: "Helper".into(),
                face: None,
                purpose: "Help".into(),
                instructions: None,
                reason: "Useful".into(),
                client_request_id: "off".into(),
            },
        )
        .await;
    assert!(
        matches!(result, SurfaceResult::Error { ref error } if error.reason == "not_available")
    );
    let mut outsider = me.clone();
    outsider.kind = goat2_contracts::ThreadKind::User;
    let result = t
        .host
        .mcp()
        .bot_proposals(
            &outsider,
            goat2_host::api::BotProposalsArgs {
                client_request_id: "off".into(),
            },
        )
        .await;
    assert!(
        matches!(result, SurfaceResult::Error { ref error } if error.reason == "not_available")
    );
    assert_eq!(command(&t, serde_json::json!({"type":"list_bot_proposals", "reqId":"off-list", "clientRequestId":"off-list"})).await.unwrap_err().reason, "not_available");
    assert_eq!(command(&t, serde_json::json!({"type":"resolve_bot_proposal", "reqId":"off-resolve", "clientRequestId":"off-resolve", "proposalId":"p", "accept":true})).await.unwrap_err().reason, "not_available");
    assert!(!t.dir.path().join("bots/proposals/store.json").exists());
}

#[tokio::test]
async fn corrupt_proposal_store_does_not_prevent_host_start() {
    let prepare = |path: &std::path::Path| {
        std::fs::create_dir_all(path.join("bots/proposals")).unwrap();
        std::fs::write(path.join("bots/proposals/store.json"), b"not json").unwrap();
    };
    let off = setup_prepared(prepare, |opts| {
        quiet(opts);
        opts.bot_proposals_enabled = false;
    })
    .await;
    assert!(!WsHost::serves_bot_proposals(&off.host));
    let on = setup_prepared(prepare, quiet).await;
    let (_, thread) = bot(&on);
    say(&on, &thread, "corrupt-start", "propose").await;
    let me = caller(&on, &thread).await;
    let result = on
        .host
        .mcp()
        .bot_propose(
            &me,
            goat2_host::api::BotProposeArgs {
                name: "Helper".into(),
                face: None,
                purpose: "Help".into(),
                instructions: None,
                reason: "Useful".into(),
                client_request_id: "corrupt".into(),
            },
        )
        .await;
    assert!(matches!(result, SurfaceResult::Error { .. }));
    assert!(command(&on, serde_json::json!({"type":"list_bot_proposals", "reqId":"corrupt-list", "clientRequestId":"corrupt-list"})).await.is_err());
}

/// A stranded accept: saved as accepted, then the bot's profile write fails (the disk state a crash
/// between the two writes leaves). The blocker is a non-empty folder at the profile's path.
async fn strand_accepted_proposal(t: &T, key: &str) -> (String, goat2_contracts::BotId, ThreadId) {
    let (_, thread) = bot(t);
    say(t, &thread, &format!("{key}-start"), "propose").await;
    let me = caller(t, &thread).await;
    let args = goat2_host::api::BotProposeArgs {
        name: "Stranded".into(),
        face: None,
        purpose: "Help".into(),
        instructions: None,
        reason: "Useful".into(),
        client_request_id: key.into(),
    };
    let SurfaceResult::Ok { value, .. } = t.host.mcp().bot_propose(&me, args).await else {
        panic!("proposal refused")
    };
    let id = value["proposalId"].as_str().unwrap().to_owned();
    let bot_id = goat2_contracts::BotId::new(format!("bot_proposal_{id}"));
    let blocker = t.dir.path().join("bots").join(format!("{bot_id}.json"));
    std::fs::create_dir_all(blocker.join("block")).unwrap();
    let frame = serde_json::json!({"type":"resolve_bot_proposal", "reqId":format!("{key}-accept"), "clientRequestId":format!("{key}-accept"), "proposalId":id, "accept":true});
    assert!(command(t, frame).await.is_err(), "the bot write must fail");
    assert!(!t.host.bots().iter().any(|b| b.bot_id == bot_id));
    std::fs::remove_dir_all(&blocker).unwrap();
    let cards: Vec<_> = t
        .host
        .store()
        .cards()
        .into_iter()
        .filter(|c| c.bot_id.as_ref() == Some(&bot_id))
        .collect();
    assert_eq!(cards.len(), 1, "the failed accept made the bot's thread");
    (id, bot_id, cards[0].id.clone())
}

/// GOAT2_BOT_PROPOSALS default on (Wave 6): an accept whose bot was not made (a crash or a failed
/// write after the accepted proposal was saved) is finished by the next accept, never stranded
/// behind "accepted bot not found", and never makes a second bot or thread.
#[tokio::test]
async fn stranded_accepted_proposal_is_finished_by_a_fresh_accept() {
    let t = setup_quiet().await;
    let (id, bot_id, card) = strand_accepted_proposal(&t, "stranded").await;
    let retry = serde_json::json!({"type":"resolve_bot_proposal", "reqId":"stranded-retry", "clientRequestId":"stranded-retry", "proposalId":id, "accept":true});
    let accepted = command(&t, retry).await.unwrap();
    assert_eq!(accepted.bot_id.as_ref(), Some(&bot_id));
    assert_eq!(
        accepted.thread_id.as_ref(),
        Some(&card),
        "the failed accept's thread is reused"
    );
    let again = serde_json::json!({"type":"resolve_bot_proposal", "reqId":"stranded-again", "clientRequestId":"stranded-again", "proposalId":id, "accept":true});
    assert_eq!(command(&t, again).await.unwrap().bot_id, accepted.bot_id);
    assert_eq!(
        t.host.bots().iter().filter(|b| b.bot_id == bot_id).count(),
        1
    );
    assert_eq!(
        t.host
            .store()
            .cards()
            .iter()
            .filter(|c| c.bot_id.as_ref() == Some(&bot_id))
            .count(),
        1
    );
}

/// The same stranded accept is finished after a restart with nobody retrying (the expiry tick's
/// sweep), on the thread the failed accept made.
#[tokio::test]
async fn stranded_accepted_proposal_is_finished_after_restart_without_a_retry() {
    let t = setup_quiet().await;
    let (_, bot_id, card) = strand_accepted_proposal(&t, "restart-stranded").await;
    let t = reopen(t).await;
    eventually("the accepted proposal's bot", || {
        t.host.bots().iter().any(|b| b.bot_id == bot_id)
    })
    .await;
    let made: Vec<_> = t
        .host
        .bots()
        .into_iter()
        .filter(|b| b.bot_id == bot_id)
        .collect();
    assert_eq!(made.len(), 1);
    assert_eq!(made[0].session_thread_id, card);
    assert_eq!(
        t.host
            .store()
            .cards()
            .iter()
            .filter(|c| c.bot_id.as_ref() == Some(&bot_id))
            .count(),
        1
    );
}

/// Review R1 P2 (Wave 6): a pending creation mark left set after a finished accept (its clearing write
/// failed) never brings the bot back once the person deleted it. The expiry tick is slowed so
/// only the commands below sweep.
#[tokio::test]
async fn a_deleted_proposal_bot_is_not_recreated_from_a_mark_left_set() {
    let t = setup_opts(|opts| {
        quiet(opts);
        opts.bot_guards.expiry_tick = Duration::from_secs(3600);
    })
    .await;
    let (_, thread) = bot(&t);
    say(&t, &thread, "mark-start", "propose").await;
    let me = caller(&t, &thread).await;
    let args = goat2_host::api::BotProposeArgs {
        name: "Marked".into(),
        face: None,
        purpose: "Help".into(),
        instructions: None,
        reason: "Useful".into(),
        client_request_id: "marked".into(),
    };
    let SurfaceResult::Ok { value, .. } = t.host.mcp().bot_propose(&me, args).await else {
        panic!("proposal refused")
    };
    let id = value["proposalId"].as_str().unwrap().to_owned();
    let accept = serde_json::json!({"type":"resolve_bot_proposal", "reqId":"mark-accept", "clientRequestId":"mark-accept", "proposalId":id, "accept":true});
    let bot_id = command(&t, accept).await.unwrap().bot_id.unwrap();
    let store = t.dir.path().join("bots/proposals/store.json");
    let mut entries: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&store).unwrap()).unwrap();
    let mut marked = 0;
    for entry in entries.as_array_mut().unwrap() {
        if entry["proposal"]["botId"] == bot_id.as_str() {
            entry["botCreationPending"] = true.into();
            marked += 1;
        }
    }
    assert_eq!(marked, 1, "{entries}");
    std::fs::write(&store, serde_json::to_vec(&entries).unwrap()).unwrap();

    command(&t, serde_json::json!({"type":"archive_bot", "reqId":"mark-archive", "clientRequestId":"mark-archive", "botId":bot_id})).await.unwrap();
    command(&t, serde_json::json!({"type":"delete_bot", "reqId":"mark-delete", "clientRequestId":"mark-delete", "botId":bot_id})).await.unwrap();
    command(&t, serde_json::json!({"type":"list_bot_proposals", "reqId":"mark-list", "clientRequestId":"mark-list"})).await.unwrap();
    assert!(
        !t.host.bots().iter().any(|b| b.bot_id == bot_id),
        "a sweep after the delete made the bot again"
    );
    let t = reopen(t).await;
    command(&t, serde_json::json!({"type":"list_bot_proposals", "reqId":"mark-relist", "clientRequestId":"mark-relist"})).await.unwrap();
    assert!(!t.host.bots().iter().any(|b| b.bot_id == bot_id));
}

#[tokio::test]
async fn deleted_accepted_proposal_bot_is_not_recreated() {
    let t = setup_quiet().await;
    let (_, thread) = bot(&t);
    say(&t, &thread, "deleted-start", "propose").await;
    let me = caller(&t, &thread).await;
    let args = goat2_host::api::BotProposeArgs {
        name: "Delete me".into(),
        face: None,
        purpose: "Help".into(),
        instructions: None,
        reason: "Useful".into(),
        client_request_id: "deleted".into(),
    };
    let SurfaceResult::Ok { value, .. } = t.host.mcp().bot_propose(&me, args.clone()).await else {
        panic!("proposal refused")
    };
    let id = value["proposalId"].as_str().unwrap().to_owned();
    let resolve = |key: &str| serde_json::json!({"type":"resolve_bot_proposal", "reqId":key, "clientRequestId":key, "proposalId":id, "accept":true});
    let bot_id = command(&t, resolve("delete-accept"))
        .await
        .unwrap()
        .bot_id
        .unwrap();
    command(&t, serde_json::json!({"type":"archive_bot", "reqId":"archive", "clientRequestId":"archive", "botId":bot_id})).await.unwrap();
    command(&t, serde_json::json!({"type":"delete_bot", "reqId":"delete", "clientRequestId":"delete", "botId":bot_id})).await.unwrap();
    command(&t, serde_json::json!({"type":"list_bot_proposals", "reqId":"after-list", "clientRequestId":"after-list"})).await.unwrap();
    assert!(matches!(
        t.host.mcp().bot_propose(&me, args.clone()).await,
        SurfaceResult::Ok { .. }
    ));
    assert_eq!(
        command(&t, resolve("after-delete"))
            .await
            .unwrap_err()
            .reason,
        "not_found"
    );
    assert!(!t.host.bots().iter().any(|b| b.bot_id == bot_id));
    let t = reopen(t).await;
    assert!(!t.host.bots().iter().any(|b| b.bot_id == bot_id));
    command(&t, serde_json::json!({"type":"list_bot_proposals", "reqId":"restart-list", "clientRequestId":"restart-list"})).await.unwrap();
    say(&t, &thread, "restart-propose", "propose").await;
    eventually("new bot session", || {
        t.fake
            .calls()
            .iter()
            .filter(
                |call| matches!(call, FakeCall::Start { thread_id, .. } if thread_id == &thread),
            )
            .count()
            >= 2
    })
    .await;
    let restarted = caller(&t, &thread).await;
    assert!(matches!(
        t.host.mcp().bot_propose(&restarted, args).await,
        SurfaceResult::Ok { .. }
    ));
    assert_eq!(
        command(&t, resolve("after-restart"))
            .await
            .unwrap_err()
            .reason,
        "not_found"
    );
    assert!(!t.host.bots().iter().any(|b| b.bot_id == bot_id));
}

#[tokio::test]
async fn bot_proposals_expire_and_the_capacity_is_bounded() {
    use chrono::TimeZone;
    use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
    use tracing::instrument::WithSubscriber;
    use tracing_subscriber::layer::SubscriberExt;
    struct ExpiryLogs(Arc<AtomicUsize>);
    impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for ExpiryLogs {
        fn on_event(
            &self,
            event: &tracing::Event<'_>,
            _: tracing_subscriber::layer::Context<'_, S>,
        ) {
            if event.metadata().target() == "goat2_host_core::bot::proposals"
                && *event.metadata().level() == tracing::Level::INFO
            {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }
    }
    let log_count = Arc::new(AtomicUsize::new(0));
    let dispatch =
        tracing::Dispatch::new(tracing_subscriber::registry().with(ExpiryLogs(log_count.clone())));
    let seconds = Arc::new(AtomicI64::new(1_800_000_000));
    let clock = seconds.clone();
    let t = setup_opts(move |options| {
        quiet(options);
        options.bot_guards.expiry_tick = Duration::from_secs(3600);
        options.proposal_clock = Arc::new(move || {
            chrono::Utc
                .timestamp_opt(clock.load(Ordering::SeqCst), 0)
                .single()
                .unwrap()
        });
    })
    .await;
    let (_, thread) = bot(&t);
    say(&t, &thread, "proposals-start", "propose helpers").await;
    let me = caller(&t, &thread).await;
    let mut changes = t.host.watch_cards();
    let mut first_proposal = String::new();
    for i in 0..50 {
        let result = t
            .host
            .mcp()
            .bot_propose(
                &me,
                goat2_host::api::BotProposeArgs {
                    name: format!("Helper {i}"),
                    face: None,
                    purpose: "Help".into(),
                    instructions: None,
                    reason: "Useful".into(),
                    client_request_id: format!("proposal-{i}"),
                },
            )
            .await;
        let SurfaceResult::Ok { value, .. } = result else {
            panic!("{result:?}")
        };
        if i == 0 {
            first_proposal = value["proposalId"].as_str().unwrap().to_owned();
        }
    }
    let full = t
        .host
        .mcp()
        .bot_propose(
            &me,
            goat2_host::api::BotProposeArgs {
                name: "Overflow".into(),
                face: None,
                purpose: "Help".into(),
                instructions: None,
                reason: "Useful".into(),
                client_request_id: "overflow".into(),
            },
        )
        .await;
    assert!(matches!(full, SurfaceResult::Error { ref error } if error.reason == "bot_limit"));
    seconds.fetch_add(7 * 24 * 3600, Ordering::SeqCst);
    let listed = command(&t, serde_json::json!({"type":"list_bot_proposals", "reqId":"expired", "clientRequestId":"expired"})).with_subscriber(dispatch.clone()).await.unwrap();
    assert!(listed.bot_proposals.unwrap().is_empty());
    let error = command(&t, serde_json::json!({"type":"resolve_bot_proposal", "reqId":"expired-resolve", "clientRequestId":"expired-resolve", "proposalId":first_proposal, "accept":true})).await.unwrap_err();
    assert_eq!(error.reason, "not_found");
    let expired = std::iter::from_fn(|| changes.try_recv().ok()).filter(|event| matches!(event, goat2_host::api::CardUpdate::BotProposalChanged(p) if p.status == goat2_contracts::BotProposalStatus::Expired)).count();
    assert_eq!(expired, 50);
    command(&t, serde_json::json!({"type":"list_bot_proposals", "reqId":"again", "clientRequestId":"again"})).with_subscriber(dispatch).await.unwrap();
    assert_eq!(log_count.load(Ordering::SeqCst), 50);
    assert!(!std::iter::from_fn(|| changes.try_recv().ok()).any(|event| matches!(event, goat2_host::api::CardUpdate::BotProposalChanged(p) if p.status == goat2_contracts::BotProposalStatus::Expired)));
    let fresh = t
        .host
        .mcp()
        .bot_propose(
            &me,
            goat2_host::api::BotProposeArgs {
                name: "Fresh".into(),
                face: None,
                purpose: "Help".into(),
                instructions: None,
                reason: "Useful".into(),
                client_request_id: "fresh".into(),
            },
        )
        .await;
    assert!(matches!(fresh, SurfaceResult::Ok { .. }));
    let persisted: serde_json::Value = serde_json::from_slice(
        &std::fs::read(t.dir.path().join("bots/proposals/store.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(persisted.as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn bot_proposal_expiry_tick_broadcasts_without_a_list_request() {
    use chrono::TimeZone;
    use std::sync::atomic::{AtomicI64, Ordering};
    let seconds = Arc::new(AtomicI64::new(1_800_000_000));
    let clock = seconds.clone();
    let t = setup_opts(move |options| {
        quiet(options);
        options.bot_guards.expiry_tick = Duration::from_millis(50);
        options.proposal_clock = Arc::new(move || {
            chrono::Utc
                .timestamp_opt(clock.load(Ordering::SeqCst), 0)
                .single()
                .unwrap()
        });
    })
    .await;
    let (_, thread) = bot(&t);
    say(&t, &thread, "tick-start", "propose a helper").await;
    let me = caller(&t, &thread).await;
    let mut changes = t.host.watch_cards();
    let result = t
        .host
        .mcp()
        .bot_propose(
            &me,
            goat2_host::api::BotProposeArgs {
                name: "Tick helper".into(),
                face: None,
                purpose: "Help".into(),
                instructions: None,
                reason: "Useful".into(),
                client_request_id: "tick-proposal".into(),
            },
        )
        .await;
    assert!(matches!(result, SurfaceResult::Ok { .. }));
    seconds.fetch_add(7 * 24 * 3600, Ordering::SeqCst);
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if matches!(changes.recv().await.unwrap(), goat2_host::api::CardUpdate::BotProposalChanged(p) if p.status == goat2_contracts::BotProposalStatus::Expired) { break; }
        }
    }).await.expect("expiry tick did not broadcast");
}

#[tokio::test]
async fn bot_notes_list_and_write_with_a_revision_check() {
    let t = setup().await;
    let (b, _) = bot(&t);
    let empty = command(
        &t,
        serde_json::json!({
            "type": "list_bot_notes", "reqId": "r", "clientRequestId": "ln-1", "botId": b.bot_id,
        }),
    )
    .await
    .unwrap()
    .notes
    .unwrap();
    assert_eq!(empty.revision, None);
    assert!(empty.notes.is_empty());
    let text = format!("{}- 2026-11-28: Open PRs as drafts\n", notes::NOTES_HEADER);
    let written = command(&t, serde_json::json!({
        "type": "write_bot_notes", "reqId": "r", "clientRequestId": "wn-1", "botId": b.bot_id, "text": text,
    })).await.unwrap().notes.unwrap();
    assert_eq!(written.notes.len(), 1);
    assert_eq!(written.notes[0].text, "Open PRs as drafts");
    assert_eq!(written.notes[0].date.as_deref(), Some("2026-11-28"));
    let rev = written.revision.clone().unwrap();
    let ok = command(
        &t,
        serde_json::json!({
            "type": "write_bot_notes", "reqId": "r", "clientRequestId": "wn-2", "botId": b.bot_id,
            "text": format!("{text}- 2026-11-29: Use pnpm\n"), "expectedRevision": rev,
        }),
    )
    .await
    .unwrap()
    .notes
    .unwrap();
    assert_eq!(ok.notes.len(), 2);
    let stale = command(
        &t,
        serde_json::json!({
            "type": "write_bot_notes", "reqId": "r", "clientRequestId": "wn-3", "botId": b.bot_id,
            "text": "nope", "expectedRevision": rev,
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(stale.reason, "notes_changed");
    let missing = command(
        &t,
        serde_json::json!({
            "type": "list_bot_notes", "reqId": "r", "clientRequestId": "ln-2", "botId": "bot_none",
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(missing.reason, "bot_not_found");
}

fn notified(t: &T, id: &ThreadId) -> Vec<UserNotified> {
    t.host
        .store()
        .read_after(id, 0)
        .unwrap()
        .into_iter()
        .filter_map(|l| match l.event {
            LogEvent::UserNotified(n) => Some(n),
            _ => None,
        })
        .collect()
}

async fn send_to_user(t: &T, c: &Caller, kind: NotifyKind, text: &str) -> SurfaceResult {
    t.host
        .mcp()
        .user_send(
            c,
            UserSendArgs {
                kind,
                text: text.into(),
            },
        )
        .await
}

fn command_item(t: &T, id: &ThreadId, command: &str) -> EngineEvent {
    let turn_id = t.fake.active_turn(id).unwrap();
    let mut item = assistant_item(id, &ItemId::new("cmd-1"), &turn_id, "");
    item.body = TurnItemBody::CommandExecution {
        input: command.into(),
        command_actions: None,
        output: None,
        output_omitted: None,
        output_indicates_failure: None,
        exit_code: Some(0),
    };
    EngineEvent::ItemCompleted {
        turn_id,
        item: Box::new(item),
        locator: None,
    }
}

/// The bot answers the person through goat_send_to_user (its result line).
async fn reply(t: &T, id: &ThreadId, text: &str) {
    let me = caller(t, id).await;
    let sent = t
        .host
        .mcp()
        .user_send(
            &me,
            goat2_host::api::UserSendArgs {
                kind: goat2_contracts::NotifyKind::Result,
                text: text.into(),
            },
        )
        .await;
    assert!(sent.is_ok(), "{sent:?}");
}

fn starts(t: &T, id: &ThreadId) -> Vec<Option<String>> {
    t.fake
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            FakeCall::Start {
                thread_id, resume, ..
            } if &thread_id == id => Some(resume),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn pi_and_omo_compact_preserve_bot_and_worker_briefs() {
    for driver in [
        goat2_contracts::EngineDriver::Pi,
        goat2_contracts::EngineDriver::Omo,
    ] {
        let t = setup_quiet().await;
        t.fake.set_driver(driver.clone());
        let (_, id) = bot(&t);
        say(&t, &id, "bot-compact", "  /compact").await;
        eventually("bot compact starts", || running(&t, &id)).await;
        assert_eq!(t.fake.turn_texts(&id)[0], "  /compact");
        t.fake.finish_turn(&id, "done");
        settled(&t, &id).await;
        say(&t, &id, "bot-after-compact", "hello").await;
        eventually("bot regular turn starts", || {
            t.fake.turn_texts(&id).len() == 2
        })
        .await;
        assert!(t.fake.turn_texts(&id)[1].contains("## Identity\n"));
        let me = caller(&t, &id).await;
        let started = t
            .host
            .mcp()
            .thread_start(
                &me,
                goat2_host::api::ThreadStartMcpInput {
                    capabilities: None,
                    task: "/compact".into(),
                    ..goat2_host::api::thread_start_input("")
                },
            )
            .await;
        let SurfaceResult::Ok { value, .. } = started else {
            panic!("{started:?}")
        };
        let worker = ThreadId::new(value["started"]["childThreadId"].as_str().unwrap());
        eventually("worker compact starts", || running(&t, &worker)).await;
        assert_eq!(t.fake.turn_texts(&worker)[0], "/compact");
        t.fake.finish_turn(&worker, "done");
        settled(&t, &worker).await;
        say(&t, &worker, "worker-after-compact", "continue").await;
        eventually("worker regular turn starts", || {
            t.fake.turn_texts(&worker).len() == 2
        })
        .await;
        assert!(t.fake.turn_texts(&worker)[1].contains("goat_thread_report_result"));
    }
}

#[tokio::test]
async fn the_first_turn_of_a_bot_session_carries_the_brief() {
    let t = setup().await;
    let (_, id) = bot(&t);
    say(&t, &id, "hi-1", "hello").await;
    eventually("running", || running(&t, &id)).await;
    let brief = t.fake.turn_texts(&id).remove(0);
    assert!(brief.starts_with("## Identity\n"), "{brief}");
    assert!(brief.contains("## Standing instructions\nYou are GOAT Bot's working session"));
    assert!(brief.contains("goat_send_to_user"));
    assert!(brief.ends_with("## Current message\nhello"), "{brief}");
    t.fake.finish_turn(&id, "Hi! What can I do for you?");
    settled(&t, &id).await;
    say(&t, &id, "hi-2", "and now?").await;
    eventually("second turn", || t.fake.turn_texts(&id).len() == 2).await;
    assert_eq!(
        t.fake.turn_texts(&id)[1],
        with_hint("and now?"),
        "the live session takes later messages without a brief (a quick one with the fast-tier hint)"
    );
    assert_eq!(starts(&t, &id).len(), 1);
}

#[tokio::test]
async fn notes_are_in_the_brief_and_a_changed_note_waits_for_the_idle_boundary() {
    let t = setup_quiet().await;
    let (b, id) = bot(&t);
    let path = notes::notes_path(t.dir.path(), b.bot_id.as_str());
    notes::append(&path, "The person's name is Jun", "2026-11-28", None, None).unwrap();
    say(&t, &id, "n-1", "who am I?").await;
    eventually("running", || running(&t, &id)).await;
    let first_sys = t
        .fake
        .start_instructions()
        .first()
        .and_then(|o| o.as_ref())
        .and_then(|i| i.append_system_prompt.clone())
        .unwrap_or_default();
    let first_turn = &t.fake.turn_texts(&id)[0];
    assert!(
        first_sys.contains("- 2026-11-28: The person's name is Jun")
            || first_turn.contains("- 2026-11-28: The person's name is Jun"),
        "expected note delivered via canonical L1 or Standing notes:\nsys={first_sys}\nturn={first_turn}"
    );
    reply(&t, &id, "You are Jun.").await;
    t.fake.finish_turn(&id, "You are Jun.");
    settled(&t, &id).await;
    // Same notes: the live session takes the next message as is.
    say(&t, &id, "n-2", "thanks").await;
    eventually("second turn", || t.fake.turn_texts(&id).len() == 2).await;
    assert_eq!(t.fake.turn_texts(&id)[1], with_hint("thanks"));
    assert_eq!(starts(&t, &id).len(), 1);
    reply(&t, &id, "Any time.").await;
    t.fake.finish_turn(&id, "Any time.");
    settled(&t, &id).await;
    // A new note keeps the live session (and its prompt cache): the next message goes to it as is.
    notes::append(&path, "Jun prefers short answers", "2026-11-28", None, None).unwrap();
    say(&t, &id, "n-3", "hello again").await;
    eventually("third turn", || t.fake.turn_texts(&id).len() == 3).await;
    assert_eq!(t.fake.turn_texts(&id)[2], with_hint("hello again"));
    assert_eq!(
        starts(&t, &id).len(),
        1,
        "a note edit never rotates a busy session"
    );
    reply(&t, &id, "Hello.").await;
    t.fake.finish_turn(&id, "Hello.");
    settled(&t, &id).await;
    // Idle as long as the engine idle stop (its cache is cold): the next message starts a
    // fresh, briefed session that carries the new note.
    make_cold(&t, &id).await;
    say(&t, &id, "n-4", "and now?").await;
    eventually("fourth turn", || t.fake.turn_texts(&id).len() == 4).await;
    let s = starts(&t, &id);
    assert_eq!(s.len(), 2, "{s:?}");
    assert_eq!(s[1], None, "rotation starts without resume");
    let third_sys = t
        .fake
        .start_instructions()
        .get(1)
        .and_then(|o| o.as_ref())
        .and_then(|i| i.append_system_prompt.clone())
        .unwrap_or_default();
    let third = &t.fake.turn_texts(&id)[3];
    assert!(
        third_sys.contains("Jun prefers short answers")
            || third.contains("Jun prefers short answers"),
        "expected new note in rotated session L1 or brief:\nsys={third_sys}\nturn={third}"
    );
    assert!(third.contains("## Recent conversation\nPerson: who am I?\nGOAT Bot: You are Jun.\nPerson: thanks\nGOAT Bot: Any time.\nPerson: hello again\nGOAT Bot: Hello."), "{third}");
}

#[tokio::test]
async fn a_changed_profile_rotates_the_session_with_the_new_identity() {
    let t = setup().await;
    let (b, id) = bot(&t);
    say(&t, &id, "ub-hi", "hi").await;
    eventually("running", || running(&t, &id)).await;
    t.fake.finish_turn(&id, "Hello.");
    settled(&t, &id).await;
    command(
        &t,
        serde_json::json!({
            "type": "update_bot", "reqId": "r", "clientRequestId": "ub-2",
            "botId": b.bot_id, "name": "Juno", "instructions": "Answer in Korean.",
        }),
    )
    .await
    .unwrap();
    say(&t, &id, "ub-again", "again").await;
    eventually("second turn", || t.fake.turn_texts(&id).len() == 2).await;
    let brief = &t.fake.turn_texts(&id)[1];
    assert!(
        brief.starts_with("## Identity\nThe person named you \"Juno\""),
        "{brief}"
    );
    assert!(
        brief.contains("Your standing bot instructions (a JSON string): \"Answer in Korean.\"")
    );
    let s = starts(&t, &id);
    assert_eq!(s.len(), 2, "a changed profile starts a fresh session");
    assert_eq!(s[1], None);
}

/// The run reports `used` context tokens (no window: the fake engine names none), then ends.
async fn finish_with_usage(t: &T, id: &ThreadId, used: Option<u64>, answer: &str) {
    if let Some(used) = used {
        t.fake.emit(
            id,
            EngineEvent::TokenUsage {
                turn_id: None,
                usage: serde_json::from_value(serde_json::json!({ "usedTokens": used })).unwrap(),
            },
        );
    }
    t.fake.finish_turn(id, answer);
    settled(t, id).await;
}

/// Owner 2026-12-07 (live main bot at 192,757 tokens, 0 rotations): a bot session over its
/// context budget (150,000 tokens with an unknown window) starts fresh, briefed, before the next
/// message; the card keeps the old session's gauge until the new session reports its own, and
/// that stale gauge never rotates the new session again.
#[tokio::test]
async fn a_bot_session_over_its_context_budget_rotates_once_and_a_stale_gauge_never_loops() {
    let t = setup_quiet().await;
    let (_, id) = bot(&t);
    say(&t, &id, "cb-1", "hi").await;
    eventually("first turn", || t.fake.turn_texts(&id).len() == 1).await;
    finish_with_usage(&t, &id, Some(120_000), "Hello.").await;
    say(&t, &id, "cb-2", "and now?").await;
    eventually("second turn", || t.fake.turn_texts(&id).len() == 2).await;
    assert_eq!(
        starts(&t, &id).len(),
        1,
        "under budget: the live session goes on"
    );
    finish_with_usage(&t, &id, Some(150_000), "Still here.").await;
    say(&t, &id, "cb-3", "one more").await;
    eventually("third turn", || t.fake.turn_texts(&id).len() == 3).await;
    let s = starts(&t, &id);
    assert_eq!(s.len(), 2, "{s:?}");
    assert_eq!(s[1], None, "context_budget starts fresh, without resume");
    let third = &t.fake.turn_texts(&id)[2];
    assert!(third.contains("## Recent conversation\n"), "{third}");
    // The new session's first run reports no usage: the card still shows 150,000.
    finish_with_usage(&t, &id, None, "Fresh.").await;
    say(&t, &id, "cb-4", "ok").await;
    eventually("fourth turn", || t.fake.turn_texts(&id).len() == 4).await;
    assert_eq!(
        starts(&t, &id).len(),
        2,
        "the old session's gauge never rotates the new one"
    );
}

/// A session idle past the engine idle stop has a cold prompt cache: the next message would
/// resend its whole context uncached (live bot: 153,297 tokens after 11 minutes). A large one
/// (40,000 tokens or more) starts fresh; a warm one, or a small cold one, is kept.
#[tokio::test]
async fn a_cold_bot_session_drops_a_large_context_and_keeps_a_warm_or_small_one() {
    let t = setup_quiet().await;
    let (_, id) = bot(&t);
    say(&t, &id, "cc-1", "hi").await;
    eventually("first turn", || t.fake.turn_texts(&id).len() == 1).await;
    finish_with_usage(&t, &id, Some(60_000), "Hello.").await;
    say(&t, &id, "cc-2", "and now?").await;
    eventually("second turn", || t.fake.turn_texts(&id).len() == 2).await;
    assert_eq!(
        starts(&t, &id).len(),
        1,
        "a warm cache is never thrown away"
    );
    finish_with_usage(&t, &id, Some(60_000), "Here.").await;
    make_cold(&t, &id).await;
    say(&t, &id, "cc-3", "back again").await;
    eventually("third turn", || t.fake.turn_texts(&id).len() == 3).await;
    let s = starts(&t, &id);
    assert_eq!(s.len(), 2, "{s:?}");
    assert_eq!(s[1], None, "idle_cold_context starts fresh, without resume");
    finish_with_usage(&t, &id, Some(20_000), "Welcome back.").await;
    make_cold(&t, &id).await;
    say(&t, &id, "cc-4", "and again").await;
    eventually("fourth turn", || t.fake.turn_texts(&id).len() == 4).await;
    assert_eq!(
        starts(&t, &id).len(),
        2,
        "a small cold context is cheaper to resume than to rebrief"
    );
}

#[tokio::test]
async fn a_worker_the_bot_starts_gets_the_v1_worker_brief() {
    let t = setup().await;
    let (_, id) = bot(&t);
    say(&t, &id, "w-1", "fix the tests in this repo").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let started = t
        .host
        .mcp()
        .thread_start(
            &me,
            goat2_host::api::ThreadStartMcpInput {
                capabilities: None,
                interaction_mode: None,
                task: "Fix the failing tests in /tmp/repo".into(),
                ..goat2_host::api::thread_start_input("")
            },
        )
        .await;
    let SurfaceResult::Ok { value, .. } = started else {
        panic!("{started:?}")
    };
    let worker = ThreadId::new(value["started"]["childThreadId"].as_str().unwrap());
    eventually("worker running", || running(&t, &worker)).await;
    let card = t.host.store().card(&worker).unwrap();
    assert_eq!(card.parent.as_ref().unwrap().thread_id, id);
    let brief = t.fake.turn_texts(&worker).remove(0);
    assert!(
        brief.contains(
            "Fix the failing tests in /tmp/repo\n\n---\nThis work came in through GOAT from GOAT"
        ),
        "{brief}"
    );
    assert!(brief.contains("goat_thread_report_result"));
}

#[tokio::test]
async fn hello_gets_one_answer_and_the_first_turn_carries_the_brief() {
    // Not about the timers: a loaded machine must not land a host line before the answer.
    let t = setup_quiet().await;
    let (_, id) = bot(&t);
    say(&t, &id, "hi-1", "hello").await;
    eventually("running", || running(&t, &id)).await;
    let brief = t.fake.turn_texts(&id).remove(0);
    assert!(brief.contains("## Standing instructions\nYou are GOAT Bot's working session"));
    assert!(brief.contains("goat_send_to_user"));
    assert!(brief.ends_with("## Current message\nhello"), "{brief}");
    // Answer and done: no tool call, the final answer is the one reply.
    t.fake.finish_turn(&id, "Hi! What can I do for you?");
    eventually("result", || !notified(&t, &id).is_empty()).await;
    tokio::time::sleep(Duration::from_millis(1_100)).await;
    let sent = notified(&t, &id);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0].kind, NotifyKind::Result);
    assert_eq!(sent[0].text, "Hi! What can I do for you?");
    assert_eq!(
        sent[0].source,
        Some(goat2_contracts::NotificationSource::Session)
    );
    assert!(sent[0].run_id.is_some(), "{sent:?}");
}

#[tokio::test]
async fn unbacked_promise_nudges_once_then_notices_and_resets() {
    let t = setup_quiet().await;
    let (_, id) = bot(&t);
    say(&t, &id, "promise-human-1", "Please check").await;
    eventually("first turn", || running(&t, &id)).await;
    t.fake.finish_turn(&id, "I'll check later.");
    eventually("guard followup", || t.host.store().read_after(&id, 0).unwrap().iter().any(|line| matches!(&line.event, LogEvent::InputAccepted(input) if input.client_request_id.starts_with("guard:fake-async-promise:")))).await;
    eventually("guard turn", || running(&t, &id)).await;
    t.fake.finish_turn(&id, "I'll monitor later.");
    eventually("guard notice", || {
        notified(&t, &id)
            .iter()
            .any(|n| n.kind == NotifyKind::Notice)
    })
    .await;
    let lines = t.host.store().read_after(&id, 0).unwrap();
    assert_eq!(lines.iter().filter(|l| matches!(&l.event, LogEvent::InputAccepted(i) if i.client_request_id.starts_with("guard:fake-async-promise:"))).count(), 1);
    assert_eq!(
        notified(&t, &id)
            .iter()
            .filter(|n| n.kind == NotifyKind::Notice
                && n.text
                    == "Note: no background task or watcher is currently running for this request.")
            .count(),
        1
    );
    settled(&t, &id).await;
    say(&t, &id, "promise-human-2", "Please check again").await;
    eventually("new turn", || running(&t, &id)).await;
    t.fake.finish_turn(&id, "I'll check later.");
    eventually("new chain guard", || t.host.store().read_after(&id, 0).unwrap().iter().filter(|l| matches!(&l.event, LogEvent::InputAccepted(i) if i.client_request_id.starts_with("guard:fake-async-promise:"))).count() == 2).await;
}

/// A bot that registered a wait (`bot.wait_until`) and says it will report later keeps its word
/// through the wait: the promise guard counts the bot's active waits, so it neither injects a
/// "nothing is running" turn nor tells the person no watcher runs.
#[tokio::test]
async fn a_promise_backed_by_an_active_wait_is_not_nudged() {
    use goat2_host::api::{BotWaitUntilArgs, WaitCondition};
    let t = setup_quiet().await;
    let (_, id) = bot(&t);
    say(&t, &id, "wait-promise-1", "tell me when the file shows up").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let path = t.dir.path().join("arrives-later");
    let result = t
        .host
        .mcp()
        .bot_wait_until(
            &me,
            BotWaitUntilArgs {
                condition: WaitCondition::FileExists {
                    path: path.to_string_lossy().into_owned(),
                },
                ttl_seconds: None,
                label: None,
                client_request_id: Some("wait-promise-wait".into()),
            },
        )
        .await;
    assert!(
        matches!(result, SurfaceResult::Ok { ref value, .. } if value["state"] == "watching"),
        "{result:?}"
    );
    t.fake.finish_turn(&id, "I'll check later.");
    eventually("idle", || !running(&t, &id)).await;
    // discipline-allow: test-fixed-sleep the assertion is that no guard turn follows the finished run in this window; no fake child, nothing it writes is read back
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    let lines = t.host.store().read_after(&id, 0).unwrap();
    assert!(
        !lines
            .iter()
            .any(|l| matches!(&l.event, LogEvent::InputAccepted(i)
            if i.client_request_id.starts_with("guard:fake-async-promise:"))),
        "an active wait backs the promise: no guard turn"
    );
    assert!(
        !notified(&t, &id)
            .iter()
            .any(|n| n.kind == NotifyKind::Notice),
        "no 'nothing is running' notice while the wait runs"
    );
}

#[tokio::test]
async fn ack_first_then_result_and_no_second_ack() {
    let t = setup_quiet().await;
    let (_, id) = bot(&t);
    say(&t, &id, "fix-1", "fix the tests in this repo").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    // Neither a control ack nor a marked result can reserve delivery for this input.
    for (kind, control) in [
        (NotifyKind::Ack, "`HEARTBEAT_OK`"),
        (NotifyKind::Result, ":mark[NO_REPLY]{rank=1}"),
    ] {
        let sent = send_to_user(&t, &me, kind, control).await;
        assert!(
            matches!(sent, SurfaceResult::Error { ref error } if error.reason == "invalid_params")
        );
    }
    assert!(notified(&t, &id).is_empty());
    assert!(
        send_to_user(
            &t,
            &me,
            NotifyKind::Ack,
            "Starting a worker to fix the tests."
        )
        .await
        .is_ok()
    );
    let again = send_to_user(&t, &me, NotifyKind::Ack, "again").await;
    assert!(matches!(again, SurfaceResult::Error { ref error } if error.reason == "already_sent"));
    // The final message repeats the ack line: only what follows is sent as the result.
    t.fake.finish_turn(
        &id,
        "Starting a worker to fix the tests. I'll report when it is done.",
    );
    eventually("result", || notified(&t, &id).len() == 2).await;
    tokio::time::sleep(Duration::from_millis(1_100)).await;
    let sent = notified(&t, &id);
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert_eq!(sent[0].kind, NotifyKind::Ack);
    assert_eq!(sent[1].kind, NotifyKind::Result);
    assert_eq!(sent[1].text, "I'll report when it is done.");
    // The final answer written as the last message goes out as the session's own result.
    assert_eq!(
        sent[1].source,
        Some(goat2_contracts::NotificationSource::Session)
    );
}

#[tokio::test]
async fn a_working_session_without_its_line_gets_the_20s_progress_line_only() {
    let t = setup().await;
    let (_, id) = bot(&t);
    say(&t, &id, "work-1", "check the build").await;
    eventually("running", || running(&t, &id)).await;
    t.fake.emit(&id, command_item(&t, &id, "cargo build"));
    eventually("fallback", || !notified(&t, &id).is_empty()).await;
    tokio::time::sleep(Duration::from_millis(900)).await;
    let sent = notified(&t, &id);
    assert_eq!(sent.len(), 1, "one receipt per message: {sent:?}");
    assert_eq!(sent[0].kind, NotifyKind::Ack);
    assert_eq!(
        sent[0].text,
        "Still on it. So far I've run a few checks. I'll reply here when it's done."
    );
    // The session's own ack is refused now: the message already has its receipt.
    let me = caller(&t, &id).await;
    let late = send_to_user(&t, &me, NotifyKind::Ack, "on it").await;
    assert!(matches!(late, SurfaceResult::Error { ref error } if error.reason == "already_sent"));
    assert!(
        send_to_user(&t, &me, NotifyKind::Result, "Build passes.")
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn a_silent_session_gets_the_55s_fixed_line() {
    let t = setup().await;
    let (_, id) = bot(&t);
    let sent_at = std::time::Instant::now();
    say(&t, &id, "quiet-1", "think about it").await;
    eventually("running", || running(&t, &id)).await;
    // Composing (nothing done yet): no 20 s line. The first line is the fixed one, and not before its time. Its time counts from the
    // message, so a check after a fixed wait can find it on a loaded machine.
    eventually("fixed line", || !notified(&t, &id).is_empty()).await;
    assert!(sent_at.elapsed() >= Duration::from_millis(900));
    let sent = notified(&t, &id);
    assert_eq!(sent[0].text, SESSION_WORKING);
    assert!(sent[0].run_id.is_some());
}

/// #4245: a person who writes in Korean reads the host's wait lines in Korean (the 20 s progress
/// line, then the 55 s fixed line for another message), the language of their own message.
#[tokio::test]
async fn wait_lines_follow_the_language_the_person_wrote_in() {
    let t = setup().await;
    let (_, id) = bot(&t);
    say(&t, &id, "ko-1", "빌드 확인해 줘").await;
    eventually("running", || running(&t, &id)).await;
    t.fake.emit(&id, command_item(&t, &id, "cargo build"));
    eventually("fallback", || !notified(&t, &id).is_empty()).await;
    let sent = notified(&t, &id);
    assert_eq!(
        sent[0].text,
        "아직 작업 중이에요. 지금까지 한 일: 몇 가지 확인 실행. 끝나면 여기로 답할게요."
    );

    let t = setup().await;
    let (_, id) = bot(&t);
    say(&t, &id, "ko-2", "천천히 생각해 봐").await;
    eventually("running", || running(&t, &id)).await;
    eventually("fixed line", || !notified(&t, &id).is_empty()).await;
    assert_eq!(
        notified(&t, &id)[0].text,
        "작업 중이에요. 끝나면 여기로 답할게요."
    );
}

#[tokio::test]
async fn the_sessions_own_ack_stops_both_guards() {
    // Guard timers far beyond the test, so no host line can beat the ack on a loaded machine;
    // the guard state shows the ack took the message's receipt.
    let t = setup_opts(|o| {
        o.bot_guards.ack_after = Duration::from_secs(300);
        o.bot_guards.fixed_after = Duration::from_secs(600);
    })
    .await;
    let (_, id) = bot(&t);
    say(&t, &id, "ok-1", "look at the logs").await;
    eventually("running", || running(&t, &id)).await;
    assert_eq!(goat2_host::bot::guards::owed(&t.host), 1);
    let me = caller(&t, &id).await;
    assert!(
        send_to_user(&t, &me, NotifyKind::Ack, "Reading the logs.")
            .await
            .is_ok()
    );
    t.fake.emit(&id, command_item(&t, &id, "tail log"));
    assert_eq!(
        goat2_host::bot::guards::owed(&t.host),
        0,
        "neither guard owes a line"
    );
    assert_eq!(notified(&t, &id).len(), 1);
}

#[tokio::test]
async fn a_message_during_a_bot_turn_is_steered_in_when_the_engine_can() {
    let t = setup().await;
    let (_, id) = bot(&t);
    say(&t, &id, "s-1", "start the long thing").await;
    eventually("running", || running(&t, &id)).await;
    say_default(&t, &id, "s-2", "also, what time is it?").await;
    eventually("steered", || {
        t.fake
            .calls()
            .iter()
            .any(|c| matches!(c, FakeCall::Steer { thread_id, .. } if thread_id == &id))
    })
    .await;
    // The engine is told the message arrived mid-turn; the log keeps the person's words.
    let steered = t
        .fake
        .calls()
        .into_iter()
        .find_map(|c| match c {
            FakeCall::Steer {
                thread_id, texts, ..
            } if thread_id == id => Some(texts),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        steered,
        [format!(
            "{}\n\nalso, what time is it?",
            goat2_host::bot::STEERED_MESSAGE
        )]
    );
    assert!(
        t.host
            .store()
            .read_after(&id, 0)
            .unwrap()
            .iter()
            .any(|l| matches!(
                &l.event,
                LogEvent::InputAccepted(i) if i.text == "also, what time is it?"
            ))
    );
    // Each message gets its own ack and its own result in the same run, oldest first.
    let me = caller(&t, &id).await;
    for (kind, text) in [
        (NotifyKind::Ack, "Starting."),
        (NotifyKind::Ack, "Checking the time too."),
        (NotifyKind::Result, "The long thing is done."),
        (NotifyKind::Result, "It is noon."),
    ] {
        let sent = send_to_user(&t, &me, kind, text).await;
        assert!(sent.is_ok(), "{text}: {sent:?}");
    }
    let third = send_to_user(&t, &me, NotifyKind::Ack, "again").await;
    assert!(matches!(third, SurfaceResult::Error { ref error } if error.reason == "already_sent"));
    // Every message has its result: two more bubbles go to the newest one (three in all), then
    // the run has said all it may.
    for text in ["Noon in Seoul.", "(UTC+9)"] {
        let more = send_to_user(&t, &me, NotifyKind::Result, text).await;
        assert!(more.is_ok(), "{text}: {more:?}");
    }
    let over = send_to_user(&t, &me, NotifyKind::Result, "again").await;
    assert!(matches!(over, SurfaceResult::Error { ref error } if error.reason == "already_sent"));
    t.fake.finish_turn(&id, "It is noon.");
    eventually("idle", || !running(&t, &id)).await;
    tokio::time::sleep(Duration::from_millis(1_000)).await;
    assert_eq!(
        notified(&t, &id).len(),
        6,
        "no host line for answered messages"
    );
}

#[tokio::test]
async fn without_steering_a_queued_message_gets_the_queued_line_at_20s() {
    // The 20 s line is the subject (300 ms here); the 55 s line stays out of the way on a loaded
    // machine.
    let t = setup_steering_opts(false, |o| {
        o.bot_guards.fixed_after = Duration::from_secs(600);
    })
    .await;
    let (_, id) = bot(&t);
    say(&t, &id, "q-1", "start the long thing").await;
    eventually("running", || running(&t, &id)).await;
    say_default(&t, &id, "q-2", "and another thing").await;
    // Decided by the line itself: the first message's own guard may write its line too on a
    // loaded machine, so the count is not the signal.
    let queued = |t: &T| {
        notified(t, &id)
            .into_iter()
            .find(|n| n.text.contains("finish the one before it"))
    };
    eventually("queued line", || queued(&t).is_some()).await;
    assert!(
        queued(&t).unwrap().run_id.is_none(),
        "the queued message is in no run"
    );
    assert!(
        !t.fake
            .calls()
            .iter()
            .any(|c| matches!(c, FakeCall::Steer { .. }))
    );
}

/// Live 20261215.1 (seq 6517-6520): a person's queued message to a bot was cancelled 4 s after it
/// was accepted, and 16 s later its guard still wrote "I'll start on it as soon as I finish the one
/// before it" for a message that will never run. A cancelled message gets no host line: not the
/// 20 s line and not the 55 s line.
#[tokio::test]
async fn a_cancelled_queued_message_gets_no_host_line() {
    let t = setup_steering_opts(false, |o| {
        o.bot_guards.ack_after = Duration::from_millis(2_000);
        o.bot_guards.fixed_after = Duration::from_millis(3_000);
    })
    .await;
    let (_, id) = bot(&t);
    say(&t, &id, "c-1", "start the long thing").await;
    eventually("running", || running(&t, &id)).await;
    // Taken before the send: the guard's own clock starts inside it, never earlier.
    let accepted = Instant::now();
    say_default(&t, &id, "c-2", "and another thing").await;
    let queued = t
        .host
        .store()
        .read_after(&id, 0)
        .unwrap()
        .into_iter()
        .find_map(|l| match l.event {
            LogEvent::InputAccepted(input) if input.client_request_id == "c-2" => {
                Some(input.input_id)
            }
            _ => None,
        })
        .expect("c-2 accepted");
    command(
        &t,
        serde_json::json!({"type":"cancel_queued", "reqId":"cancel-c-2",
            "clientRequestId":"cancel-c-2", "threadId":id, "inputId":queued}),
    )
    .await
    .unwrap();
    assert!(
        accepted.elapsed() < Duration::from_millis(2_000),
        "the cancel must land before the 20 s line is due for the test to mean anything"
    );
    assert!(
        t.host
            .store()
            .read_after(&id, 0)
            .unwrap()
            .iter()
            .any(|l| matches!(&l.event, LogEvent::InputChanged(c)
                if c.input_id == queued && c.cancelled == Some(true))),
        "the queued message is cancelled in the log"
    );
    // Past both the 20 s (2 s) and 55 s (3 s) lines of the cancelled message.
    tokio::time::sleep_until((accepted + Duration::from_millis(3_800)).into()).await;
    let lines: Vec<_> = notified(&t, &id)
        .into_iter()
        .filter(|n| n.run_id.is_none())
        .collect();
    assert!(
        lines.is_empty(),
        "no host line for a cancelled queued message: {lines:?}"
    );
}

#[tokio::test]
async fn fix_tests_acks_starts_a_briefed_worker_and_reports_the_result() {
    // Not about the timers: a loaded machine must not land a host line between the steps.
    let t = setup_quiet().await;
    let (_, id) = bot(&t);
    say(&t, &id, "w-1", "fix the tests in this repo").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    assert!(
        send_to_user(
            &t,
            &me,
            NotifyKind::Ack,
            "Starting a worker to fix the tests."
        )
        .await
        .is_ok()
    );
    let started = t
        .host
        .mcp()
        .thread_start(
            &me,
            goat2_host::api::ThreadStartMcpInput {
                capabilities: None,
                interaction_mode: None,
                task: "Fix the failing tests in /tmp/repo".into(),
                ..goat2_host::api::thread_start_input("")
            },
        )
        .await;
    let SurfaceResult::Ok { value, .. } = started else {
        panic!("{started:?}")
    };
    let worker = ThreadId::new(value["started"]["childThreadId"].as_str().unwrap());
    t.fake
        .finish_turn(&id, "Starting a worker to fix the tests.");
    eventually("worker running", || running(&t, &worker)).await;
    // The right panel lists the bot's workers: a child card of the bot thread.
    let card = t.host.store().card(&worker).unwrap();
    assert_eq!(card.parent.as_ref().unwrap().thread_id, id);
    let brief = t.fake.turn_texts(&worker).remove(0);
    assert!(
        brief.starts_with("## Identity") || brief.starts_with("Fix the failing tests"),
        "{brief}"
    );
    assert!(brief.contains(
        "Fix the failing tests in /tmp/repo\n\n---\nThis work came in through GOAT from GOAT"
    ));
    assert!(brief.contains("goat_thread_report_result"));
    // The worker reports; the bot wakes with the result and tells the person.
    let wme = caller(&t, &worker).await;
    let reported = t
        .host
        .mcp()
        .report_result(
            &wme,
            goat2_host::api::ReportResultArgs {
                outcome: goat2_host::api::ReportOutcome::Succeeded,
                summary: "3 tests fixed, all green".into(),
                branch: None,
                commits: None,
                pull_requests: None,
                tests: None,
                run_id: None,
            },
        )
        .await;
    assert!(reported.is_ok());
    t.fake.finish_turn(&worker, "Fixed.");
    eventually("bot woken", || {
        t.fake
            .turn_texts(&id)
            .iter()
            .any(|x| x.contains("3 tests fixed, all green"))
    })
    .await;
    eventually("bot running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    assert!(
        send_to_user(
            &t,
            &me,
            NotifyKind::Result,
            "The tests are fixed: 3 were failing, all green now."
        )
        .await
        .is_ok()
    );
    t.fake
        .finish_turn(&id, "The tests are fixed: 3 were failing, all green now.");
    eventually("idle", || !running(&t, &id)).await;
    tokio::time::sleep(Duration::from_millis(1_000)).await;
    let sent: Vec<(NotifyKind, String)> = notified(&t, &id)
        .into_iter()
        .map(|n| (n.kind, n.text))
        .collect();
    assert_eq!(
        sent,
        vec![
            (
                NotifyKind::Ack,
                "Starting a worker to fix the tests.".to_owned()
            ),
            (
                NotifyKind::Result,
                "The tests are fixed: 3 were failing, all green now.".to_owned()
            ),
        ]
    );
}

async fn child_report_fixture() -> (T, ThreadId) {
    child_report_fixture_with_coalesce(Duration::ZERO).await
}

async fn child_report_fixture_with_coalesce(coalesce: Duration) -> (T, ThreadId) {
    let t = setup_opts(|opts| {
        opts.child_coalesce = coalesce;
        opts.bot_guards.ack_after = Duration::from_secs(30);
        opts.bot_guards.fixed_after = Duration::from_secs(60);
        opts.bot_guards.child_result_fallback_after = Duration::from_secs(2);
        opts.bot_guards.child_result_streaming_grace = Duration::from_secs(1);
        opts.bot_guards.child_result_hold_max = Duration::from_secs(2);
        opts.bot_guards.child_failure_hold_max = Duration::from_secs(2);
        opts.bot_guards.check_every = Duration::from_millis(50);
    })
    .await;
    let (_, id) = bot(&t);
    say(&t, &id, "child-fallback-human", "Start a worker").await;
    eventually("parent running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let started = t
        .host
        .mcp()
        .thread_start(
            &me,
            goat2_host::api::ThreadStartMcpInput {
                task: "Do the work".into(),
                ..goat2_host::api::thread_start_input("")
            },
        )
        .await;
    let SurfaceResult::Ok { value, .. } = started else {
        panic!("{started:?}")
    };
    let worker = ThreadId::new(value["started"]["childThreadId"].as_str().unwrap());
    t.fake.finish_turn(&id, "Started.");
    tokio::time::timeout(
        Duration::from_secs(10),
        eventually("parent finished", || !finished(&t, &id).is_empty()),
    )
    .await
    .unwrap();
    eventually("worker running", || running(&t, &worker)).await;
    let me = caller(&t, &worker).await;
    let summary = format!(
        "ghp_abcdefghijklmnopqrstuvwxyz1234567890ABCD {}",
        "가".repeat(300)
    );
    assert!(
        t.host
            .mcp()
            .report_result(
                &me,
                goat2_host::api::ReportResultArgs {
                    outcome: goat2_host::api::ReportOutcome::Succeeded,
                    summary,
                    branch: None,
                    commits: None,
                    pull_requests: None,
                    tests: None,
                    run_id: None,
                }
            )
            .await
            .is_ok()
    );
    t.fake.finish_turn(&worker, "Done.");
    tokio::time::timeout(
        Duration::from_secs(10),
        eventually("child report", || {
            t.host
                .store()
                .read_after(&id, 0)
                .unwrap()
                .iter()
                .any(|l| matches!(l.event, LogEvent::ChildReported(_)))
        }),
    )
    .await
    .unwrap();
    if coalesce.is_zero() {
        tokio::time::timeout(
            Duration::from_secs(10),
            eventually("child wake run", || running(&t, &id)),
        )
        .await
        .unwrap();
    }
    (t, id)
}

#[tokio::test]
async fn child_report_fallback_is_short_and_quotes_nothing() {
    let (t, id) = child_report_fixture().await;
    eventually("fallback", || {
        notified(&t, &id)
            .iter()
            .any(|n| n.source == Some(goat2_contracts::NotificationSource::Fallback))
    })
    .await;
    let lines: Vec<_> = notified(&t, &id)
        .into_iter()
        .filter(|n| n.source == Some(goat2_contracts::NotificationSource::Fallback))
        .collect();
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].kind, NotifyKind::Result);
    assert!(
        !lines[0]
            .text
            .contains("ghp_abcdefghijklmnopqrstuvwxyz1234567890ABCD")
    );
    assert_eq!(lines[0].text, "Do the work finished.");
    assert!(lines[0].work.is_some());
}

#[tokio::test]
async fn child_report_result_suppresses_fallback() {
    let (t, id) = child_report_fixture().await;
    reply(&t, &id, "The worker finished.").await;
    tokio::time::sleep(Duration::from_millis(3_200)).await;
    assert!(
        !notified(&t, &id)
            .iter()
            .any(|n| n.source == Some(goat2_contracts::NotificationSource::Fallback))
    );
}

#[tokio::test]
async fn child_report_result_during_steer_suppresses_fallback() {
    let t = setup_opts(|opts| {
        quiet(opts);
        opts.bot_guards.child_result_fallback_after = Duration::from_secs(2);
        opts.bot_guards.check_every = Duration::from_millis(50);
    })
    .await;
    let (_, id) = bot(&t);
    say(&t, &id, "steered-child-human", "Start a worker").await;
    eventually("parent running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let started = t
        .host
        .mcp()
        .thread_start(
            &me,
            goat2_host::api::ThreadStartMcpInput {
                task: "Do the work".into(),
                ..goat2_host::api::thread_start_input("")
            },
        )
        .await;
    let SurfaceResult::Ok { value, .. } = started else {
        panic!("{started:?}")
    };
    let worker = ThreadId::new(value["started"]["childThreadId"].as_str().unwrap());
    eventually("worker running", || running(&t, &worker)).await;
    let hold = t.fake.hold_steers();
    let me = caller(&t, &worker).await;
    assert!(
        t.host
            .mcp()
            .report_result(
                &me,
                goat2_host::api::ReportResultArgs {
                    outcome: goat2_host::api::ReportOutcome::Succeeded,
                    summary: "done".into(),
                    branch: None,
                    commits: None,
                    pull_requests: None,
                    tests: None,
                    run_id: None,
                }
            )
            .await
            .is_ok()
    );
    t.fake.finish_turn(&worker, "Done.");
    tokio::time::timeout(
        Duration::from_secs(10),
        eventually("child steer started", || {
            t.fake
                .calls()
                .iter()
                .any(|call| matches!(call, FakeCall::Steer { thread_id, .. } if thread_id == &id))
        }),
    )
    .await
    .unwrap();
    reply(&t, &id, "The worker finished.").await;
    hold.release();
    tokio::time::sleep(Duration::from_millis(3_200)).await;
    assert!(
        !notified(&t, &id)
            .iter()
            .any(|n| n.source == Some(goat2_contracts::NotificationSource::Fallback))
    );
}

#[tokio::test]
async fn child_report_fallback_waits_for_streaming_grace() {
    let (t, id) = child_report_fixture().await;
    assert!(t.fake.content_delta(
        &id,
        ItemId::from("child-stream"),
        goat2_contracts::ContentStreamKind::AssistantText,
        "Working"
    ));
    // A worker's report woke the bot: its live text is held back, but it is still writing.
    eventually("answer streaming", || t.host.is_streaming(&id)).await;
    assert!(t.host.watch_thread(&id).1.is_empty());
    tokio::time::sleep(Duration::from_millis(2_200)).await;
    assert!(
        !notified(&t, &id)
            .iter()
            .any(|n| n.source == Some(goat2_contracts::NotificationSource::Fallback))
    );
    eventually("fallback after grace", || {
        notified(&t, &id)
            .iter()
            .any(|n| n.source == Some(goat2_contracts::NotificationSource::Fallback))
    })
    .await;
}

#[tokio::test]
async fn a_persons_stop_leaves_a_short_line_for_the_report() {
    let (t, id) = child_report_fixture().await;
    command(&t, serde_json::json!({"type":"stop_thread", "reqId":"stop-fallback", "clientRequestId":"stop-fallback", "threadId":id})).await.unwrap();
    eventually("stopped", || !running(&t, &id)).await;
    // The bot will not tell it any more, so the host does, in one short line and without a wake.
    eventually("the line", || {
        notified(&t, &id)
            .iter()
            .any(|n| n.source == Some(goat2_contracts::NotificationSource::Fallback))
    })
    .await;
    // discipline-allow: test-fixed-sleep proves that no further line follows: an absence has no event to wait for
    tokio::time::sleep(Duration::from_millis(3_200)).await;
    let lines: Vec<_> = notified(&t, &id)
        .into_iter()
        .filter(|n| n.source == Some(goat2_contracts::NotificationSource::Fallback))
        .collect();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].text, "Do the work finished.");
}

#[tokio::test]
async fn a_persons_stop_leaves_a_short_line_for_a_queued_report() {
    let (t, id) = child_report_fixture_with_coalesce(Duration::from_secs(5)).await;
    command(&t, serde_json::json!({"type":"stop_thread", "reqId":"stop-queued-fallback", "clientRequestId":"stop-queued-fallback", "threadId":id})).await.unwrap();
    // The bot will not tell it any more, so the host does, in one short line and without a wake.
    eventually("the line", || {
        notified(&t, &id)
            .iter()
            .any(|n| n.source == Some(goat2_contracts::NotificationSource::Fallback))
    })
    .await;
    // discipline-allow: test-fixed-sleep proves that no further line follows: an absence has no event to wait for
    tokio::time::sleep(Duration::from_millis(3_200)).await;
    let lines: Vec<_> = notified(&t, &id)
        .into_iter()
        .filter(|n| n.source == Some(goat2_contracts::NotificationSource::Fallback))
        .collect();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].text, "Do the work finished.");
}

#[tokio::test]
async fn a_worker_brief_declined_before_a_restart_is_sent_with_the_resend() {
    let t = setup().await;
    let (_, id) = bot(&t);
    say(&t, &id, "wd-1", "fix the tests").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    // The worker's first turn is declined: its brief never reached the engine.
    t.fake
        .push_next_turn_result(goat2_host::engine::TurnStartResult::Declined {
            reason: "busy".into(),
        });
    let started = t
        .host
        .mcp()
        .thread_start(
            &me,
            goat2_host::api::ThreadStartMcpInput {
                capabilities: None,
                interaction_mode: None,
                task: "Fix the failing tests in /tmp/repo".into(),
                ..goat2_host::api::thread_start_input("")
            },
        )
        .await;
    let SurfaceResult::Ok { value, .. } = started else {
        panic!("{started:?}")
    };
    let worker = ThreadId::new(value["started"]["childThreadId"].as_str().unwrap());
    let resend = |t: &T| {
        t.host
            .store()
            .fold(&worker)
            .unwrap()
            .open_requests
            .iter()
            .find(|r| r.kind == goat2_contracts::RequestKind::Resend)
            .map(|r| r.request_id.clone())
    };
    eventually("resend offered", || resend(&t).is_some()).await;
    assert!(t.fake.turn_texts(&worker).is_empty());
    t.fake.finish_turn(&id, "Started a worker.");
    eventually("bot idle", || !running(&t, &id)).await;
    let t = reopen(t).await;
    let request_id = resend(&t).expect("the resend survives the restart");
    t.host
        .command(ClientFrame::ResolveRequest {
            machine: None,
            req_id: "r".into(),
            client_request_id: "wd-resend".into(),
            thread_id: worker.clone(),
            request_id,
            outcome: goat2_contracts::RequestOutcome::Resend,
            text: None,
            answers: None,
            option_id: None,
        })
        .await
        .unwrap();
    eventually("worker running", || running(&t, &worker)).await;
    let first = t.fake.turn_texts(&worker).remove(0);
    assert!(
        first.contains("This work came in through GOAT from GOAT"),
        "the resent first turn carries the worker brief: {first}"
    );
}

#[tokio::test]
async fn the_tail_reaches_past_other_events_and_the_journal_lists_running_work() {
    // No guard line may land inside the exchange on a loaded machine (not what this test is about).
    let t = setup_opts(|o| {
        o.bot_guards.ack_after = Duration::from_secs(300);
        o.bot_guards.fixed_after = Duration::from_secs(600);
    })
    .await;
    let (b, id) = bot(&t);
    say(&t, &id, "tl-1", "who am I?").await;
    eventually("running", || running(&t, &id)).await;
    reply(&t, &id, "You are Jun.").await;
    let me = caller(&t, &id).await;
    let started = t
        .host
        .mcp()
        .thread_start(
            &me,
            goat2_host::api::ThreadStartMcpInput {
                capabilities: None,
                interaction_mode: None,
                task: "Watch the deploy".into(),
                ..goat2_host::api::thread_start_input("")
            },
        )
        .await;
    assert!(started.is_ok(), "{started:?}");
    t.fake.finish_turn(&id, "You are Jun.");
    eventually("idle", || !running(&t, &id)).await;
    // More than one scan page of other events after the exchange.
    for i in 0..410 {
        command(
            &t,
            serde_json::json!({
                "type": "rename_thread", "reqId": "r", "clientRequestId": format!("rn-{i}"),
                "threadId": id, "title": format!("GOAT {i}"),
            }),
        )
        .await
        .unwrap();
    }
    let path = notes::notes_path(t.dir.path(), b.bot_id.as_str());
    notes::append(&path, "Jun likes tea", "2026-11-30", None, None).unwrap();
    // A changed note is taken in at the idle boundary: the next message starts a briefed session.
    make_cold(&t, &id).await;
    say(&t, &id, "tl-2", "hello again").await;
    eventually("second turn", || t.fake.turn_texts(&id).len() == 2).await;
    let brief = &t.fake.turn_texts(&id)[1];
    assert!(
        brief.contains("## Recent conversation\nPerson: who am I?\nGOAT Bot: You are Jun."),
        "{brief}"
    );
    assert!(
        brief.contains("[running] Watch the deploy") || brief.contains("[queued] Watch the deploy"),
        "the journal keeps work still going: {brief}"
    );
}

#[tokio::test]
async fn a_session_record_that_cannot_be_written_never_rotates_the_live_session() {
    let t = setup().await;
    let (b, id) = bot(&t);
    // A folder where the record file goes: every write of it fails.
    std::fs::create_dir_all(
        t.dir
            .path()
            .join("bots")
            .join(b.bot_id.as_str())
            .join("session.json"),
    )
    .unwrap();
    say(&t, &id, "rw-1", "hello").await;
    eventually("running", || running(&t, &id)).await;
    t.fake.finish_turn(&id, "Hi.");
    settled(&t, &id).await;
    say(&t, &id, "rw-2", "again").await;
    eventually("second turn", || t.fake.turn_texts(&id).len() == 2).await;
    assert_eq!(t.fake.turn_texts(&id)[1], with_hint("again"));
    assert_eq!(starts(&t, &id).len(), 1, "the live session keeps its brief");
}

#[tokio::test]
async fn an_ack_in_the_start_window_is_the_messages_receipt() {
    let t = setup().await;
    let (_, id) = bot(&t);
    // start_turn answers late: the session's line arrives before the turn is accepted.
    t.fake.set_script(FakeScript {
        auto_finish: false,
        turn_start_ms: 400,
        ..FakeScript::default()
    });
    say(&t, &id, "sw-1", "look at the logs").await;
    let me = caller(&t, &id).await;
    let first = send_to_user(&t, &me, NotifyKind::Ack, "Reading the logs.").await;
    assert!(first.is_ok(), "{first:?}");
    eventually("running", || running(&t, &id)).await;
    let again = send_to_user(&t, &me, NotifyKind::Ack, "Still reading.").await;
    assert!(
        matches!(again, SurfaceResult::Error { ref error } if error.reason == "already_sent"),
        "{again:?}"
    );
    tokio::time::sleep(Duration::from_millis(1_100)).await;
    assert_eq!(
        notified(&t, &id).len(),
        1,
        "no host line after the session's ack"
    );
}

/// v1 ChannelSessionFirst observe: the session's first message, once a work step follows it, is
/// the person's ack (source session); the 20 s line never comes, a later goat_send_to_user ack
/// is already_sent, and the final answer leaves out the line the person already read.
#[tokio::test]
async fn the_sessions_first_message_before_work_is_its_ack_like_v1() {
    let t = setup_opts(|o| {
        o.bot_guards.ack_after = Duration::from_secs(300);
        o.bot_guards.fixed_after = Duration::from_secs(600);
    })
    .await;
    let (_, id) = bot(&t);
    say(&t, &id, "cm-1", "check the build").await;
    eventually("running", || running(&t, &id)).await;
    let turn_id = t.fake.active_turn(&id).unwrap();
    let mut note = assistant_item(&id, &ItemId::new("c-1"), &turn_id, "Let me look.");
    if let TurnItemBody::AssistantMessage { phase, .. } = &mut note.body {
        *phase = Some(goat2_contracts::AssistantMessagePhase::Commentary);
    }
    t.fake.emit(
        &id,
        EngineEvent::ItemCompleted {
            turn_id,
            item: Box::new(note),
            locator: None,
        },
    );
    assert_eq!(goat2_host::bot::guards::owed(&t.host), 1, "not sealed yet");
    t.fake.emit(&id, command_item(&t, &id, "cargo build"));
    eventually("the session's line", || !notified(&t, &id).is_empty()).await;
    let sent = notified(&t, &id);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].kind, NotifyKind::Ack);
    assert_eq!(sent[0].text, "Let me look.");
    assert_eq!(
        sent[0].source,
        Some(goat2_contracts::NotificationSource::Session)
    );
    assert_eq!(goat2_host::bot::guards::owed(&t.host), 0);
    let me = caller(&t, &id).await;
    let again = send_to_user(&t, &me, NotifyKind::Ack, "Checking the build.").await;
    assert!(
        matches!(again, SurfaceResult::Error { ref error } if error.reason == "already_sent"),
        "{again:?}"
    );
    t.fake.finish_turn(&id, "Let me look. The build passes.");
    eventually("result", || notified(&t, &id).len() == 2).await;
    let result = &notified(&t, &id)[1];
    assert_eq!(result.kind, NotifyKind::Result);
    assert_eq!(result.text, "The build passes.");
}

/// A session that acked through goat_send_to_user first: its later first message is not a
/// second ack.
#[tokio::test]
async fn an_ack_sent_by_tool_is_not_repeated_by_the_first_message() {
    let t = setup_opts(|o| {
        o.bot_guards.ack_after = Duration::from_secs(300);
        o.bot_guards.fixed_after = Duration::from_secs(600);
    })
    .await;
    let (_, id) = bot(&t);
    say(&t, &id, "cm-2", "check the build").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    assert!(
        send_to_user(&t, &me, NotifyKind::Ack, "Checking the build.")
            .await
            .is_ok()
    );
    let turn_id = t.fake.active_turn(&id).unwrap();
    let note = assistant_item(
        &id,
        &ItemId::new("c-2"),
        &turn_id,
        "Running cargo build now.",
    );
    t.fake.emit(
        &id,
        EngineEvent::ItemCompleted {
            turn_id,
            item: Box::new(note),
            locator: None,
        },
    );
    t.fake.emit(&id, command_item(&t, &id, "cargo build"));
    t.fake.finish_turn(&id, "The build passes.");
    eventually("result", || notified(&t, &id).len() == 2).await;
    let sent = notified(&t, &id);
    assert_eq!(sent[0].text, "Checking the build.");
    assert_eq!(sent[1].kind, NotifyKind::Result);
}

/// Lane E: the publish hook passes on only a bot session thread's items; a burst of completed
/// items on a worker thread copies and sends nothing.
#[tokio::test]
async fn only_bot_session_items_reach_the_first_message_observer() {
    use goat2_host::bot::guards::seen_batches;
    let t = setup_quiet().await;
    let (_, id) = bot(&t);
    say(&t, &id, "ob-1", "start one").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let worker = start_worker(&t, &me, "Work").await;
    eventually("worker running", || running(&t, &worker)).await;
    let before = seen_batches(&t.host);
    for i in 0..20 {
        let turn_id = t.fake.active_turn(&worker).unwrap();
        let mut item = assistant_item(&worker, &ItemId::new(format!("w-{i}")), &turn_id, "");
        item.body = TurnItemBody::CommandExecution {
            input: format!("step {i}"),
            command_actions: None,
            output: None,
            output_omitted: None,
            output_indicates_failure: None,
            exit_code: Some(0),
        };
        t.fake.emit(
            &worker,
            EngineEvent::ItemCompleted {
                turn_id,
                item: Box::new(item),
                locator: None,
            },
        );
    }
    eventually("worker items stored", || {
        t.host
            .store()
            .read_after(&worker, 0)
            .unwrap()
            .iter()
            .filter(|l| matches!(l.event, LogEvent::ItemCompleted(_)))
            .count()
            >= 20
    })
    .await;
    assert_eq!(
        seen_batches(&t.host),
        before,
        "nothing from a worker thread"
    );
    t.fake.emit(&id, command_item(&t, &id, "ls"));
    eventually("the bot's item is passed on", || {
        seen_batches(&t.host) > before
    })
    .await;
}

#[tokio::test]
async fn a_failed_run_without_an_answer_says_so_and_a_stopped_one_says_nothing() {
    // Guard timers far beyond the test, so no 20 s / 55 s line can come first on a loaded machine:
    // only the run's end decides what is sent.
    let t = setup_opts(|o| {
        o.bot_guards.ack_after = Duration::from_secs(300);
        o.bot_guards.fixed_after = Duration::from_secs(600);
    })
    .await;
    let (_, id) = bot(&t);
    say(&t, &id, "fl-1", "do the thing").await;
    eventually("running", || running(&t, &id)).await;
    t.fake.crash(&id, "engine died");
    eventually("failure line", || !notified(&t, &id).is_empty()).await;
    let sent = notified(&t, &id);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0].kind, NotifyKind::Result);
    assert_eq!(sent[0].text, goat2_host::bot::guards::SESSION_FAILED);
    assert_eq!(
        sent[0].source,
        Some(goat2_contracts::NotificationSource::Fixed)
    );
    tokio::time::sleep(Duration::from_millis(1_100)).await;
    assert_eq!(notified(&t, &id).len(), 1, "no working line after the end");
    // A stop by the person: no line now and none later.
    say(&t, &id, "fl-2", "try again").await;
    eventually("running again", || running(&t, &id)).await;
    command(
        &t,
        serde_json::json!({"type": "stop_thread", "reqId": "r", "clientRequestId": "fl-stop", "threadId": id}),
    )
    .await
    .unwrap();
    eventually("stopped", || !running(&t, &id)).await;
    tokio::time::sleep(Duration::from_millis(1_100)).await;
    assert_eq!(notified(&t, &id).len(), 1, "{:?}", notified(&t, &id));
}

#[tokio::test]
async fn runs_of_other_threads_keep_no_guard_state() {
    let t = setup().await;
    let created = command(
        &t,
        serde_json::json!({"type": "start_thread", "reqId": "r", "clientRequestId": "nb-0", "kind": "user", "title": "plain", "text": "one", "cwd": "/tmp", "modelSelection": {"instanceId": "codex", "model": "test-model"}}),
    )
    .await
    .unwrap();
    let thread = created.thread_id.unwrap();
    for i in 1..4 {
        eventually("running", || running(&t, &thread)).await;
        t.fake.finish_turn(&thread, "done");
        eventually("idle", || !running(&t, &thread)).await;
        say(&t, &thread, &format!("nb-{i}"), "again").await;
    }
    assert_eq!(goat2_host::bot::guards::tracked(&t.host), (0, 0));
}

#[tokio::test]
async fn a_bot_brief_declined_before_a_restart_is_sent_with_the_resend() {
    let t = setup().await;
    let (_, id) = bot(&t);
    t.fake.push_turn_result(
        &id,
        goat2_host::engine::TurnStartResult::Declined {
            reason: "busy".into(),
        },
    );
    say(&t, &id, "bd-1", "hello").await;
    let resend = |t: &T| {
        t.host
            .store()
            .fold(&id)
            .unwrap()
            .open_requests
            .iter()
            .find(|r| r.kind == goat2_contracts::RequestKind::Resend)
            .map(|r| r.request_id.clone())
    };
    eventually("resend offered", || resend(&t).is_some()).await;
    assert!(t.fake.turn_texts(&id).is_empty());
    let t = reopen(t).await;
    let request_id = resend(&t).expect("the resend survives the restart");
    t.host
        .command(ClientFrame::ResolveRequest {
            machine: None,
            req_id: "r".into(),
            client_request_id: "bd-resend".into(),
            thread_id: id.clone(),
            request_id,
            outcome: goat2_contracts::RequestOutcome::Resend,
            text: None,
            answers: None,
            option_id: None,
        })
        .await
        .unwrap();
    eventually("running", || running(&t, &id)).await;
    let first = t.fake.turn_texts(&id).remove(0);
    assert!(
        first.starts_with("## Identity\n") && first.ends_with("## Current message\nhello"),
        "the resent first turn carries the brief: {first}"
    );
}

#[tokio::test]
async fn a_steer_the_engine_cancels_keeps_its_guard_for_the_next_run() {
    let t = setup().await;
    let (_, id) = bot(&t);
    say(&t, &id, "sc-1", "start the long thing").await;
    eventually("running", || running(&t, &id)).await;
    say_default(&t, &id, "sc-2", "also, what time is it?").await;
    let steered = || {
        t.fake.calls().into_iter().find_map(|c| match c {
            FakeCall::Steer {
                thread_id,
                turn_id,
                input_ids,
                ..
            } if thread_id == id => Some((turn_id, input_ids)),
            _ => None,
        })
    };
    eventually("steered", || steered().is_some()).await;
    let (turn_id, input_ids) = steered().unwrap();
    let me = caller(&t, &id).await;
    assert!(
        send_to_user(&t, &me, NotifyKind::Ack, "Starting.")
            .await
            .is_ok()
    );
    // The engine drops the steer before reading it: it is queued for the next run.
    t.fake.emit(
        &id,
        EngineEvent::SteerUpdated {
            turn_id,
            input_ids: input_ids
                .into_iter()
                .map(goat2_contracts::InputId::new)
                .collect(),
            status: goat2_host::engine::SteerStatus::Cancelled {
                reason: "discarded".into(),
            },
        },
    );
    tokio::time::sleep(Duration::from_millis(100)).await;
    t.fake.finish_turn(&id, "Started the long thing.");
    // The requeued message runs next, and its guard still owes it a receipt.
    eventually("next run", || {
        t.fake
            .turn_texts(&id)
            .iter()
            .any(|x| x.contains("what time is it?"))
    })
    .await;
    // Its own host receipt (the queued line or the fixed line, whichever its timer reaches).
    eventually("the second message's own receipt", || {
        notified(&t, &id).iter().any(|n| {
            matches!(
                n.source,
                Some(
                    goat2_contracts::NotificationSource::Fallback
                        | goat2_contracts::NotificationSource::Fixed
                )
            )
        })
    })
    .await;
}

#[tokio::test]
async fn one_host_line_is_the_receipt_of_every_message_of_the_run() {
    let t = setup().await;
    let (_, id) = bot(&t);
    say(&t, &id, "tm-1", "think about it").await;
    eventually("running", || running(&t, &id)).await;
    tokio::time::sleep(Duration::from_millis(250)).await;
    say_default(&t, &id, "tm-2", "and this too").await;
    // No steps, no reply: the first 55 s line tells the person about both messages.
    let working = || {
        notified(&t, &id)
            .iter()
            .filter(|n| n.text == SESSION_WORKING)
            .count()
    };
    eventually("the fixed line", || working() == 1).await;
    // discipline-allow: test-fixed-sleep the assertion is that no second line follows in this window; no fake child, nothing it writes is read back
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    assert_eq!(working(), 1, "{:?}", notified(&t, &id));
}

#[tokio::test]
async fn a_guard_line_never_goes_out_for_a_run_the_message_left() {
    let t = setup().await;
    let (_, id) = bot(&t);
    say(&t, &id, "rc-1", "start the long thing").await;
    eventually("running", || running(&t, &id)).await;
    say_default(&t, &id, "rc-2", "also this").await;
    let steered = || {
        t.fake.calls().into_iter().find_map(|c| match c {
            FakeCall::Steer {
                thread_id,
                input_ids,
                ..
            } if thread_id == id => Some(input_ids),
            _ => None,
        })
    };
    eventually("steered", || steered().is_some()).await;
    let input = goat2_contracts::InputId::new(steered().unwrap().remove(0));
    // The guard's snapshot says the old run; the requeue unbinds before the line is written.
    assert!(
        !goat2_host::bot::guards::replay_commit_after_unbind(&t.host, &input),
        "no line for a run the message left"
    );
    assert!(notified(&t, &id).is_empty(), "{:?}", notified(&t, &id));
    // Its guard is still live: it gets its own receipt later.
    eventually("its own receipt", || !notified(&t, &id).is_empty()).await;
}

#[tokio::test]
async fn a_correction_without_a_request_key_still_replaces_the_note() {
    let t = setup().await;
    let (_, id) = bot(&t);
    say(&t, &id, "nk-1", "remember: drafts").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let change = |note: &str, replaces: Option<&str>| goat2_host::api::BotNotesChangeArgs {
        note: note.into(),
        replaces: replaces.map(str::to_owned),
        client_request_id: None,
    };
    assert!(
        t.host
            .mcp()
            .bot_notes_change(&me, change("Open PRs as drafts", None))
            .await
            .is_ok()
    );
    let fixed = t
        .host
        .mcp()
        .bot_notes_change(
            &me,
            change("Open PRs ready for review", Some("Open PRs as drafts")),
        )
        .await;
    assert!(
        matches!(&fixed, SurfaceResult::Ok { value, .. } if value["correction"] == "replaced"),
        "{fixed:?}"
    );
    let read = t
        .host
        .mcp()
        .bot_notes_read(&me, goat2_host::api::BotNotesReadArgs { query: None })
        .await;
    let SurfaceResult::Ok { value, .. } = read else {
        panic!("{read:?}")
    };
    let standing = value["standing"].as_str().unwrap();
    assert!(standing.contains("Open PRs ready for review"), "{standing}");
    assert!(
        !standing.contains(": Open PRs as drafts"),
        "the old note is out of force: {standing}"
    );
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

fn option(label: &str) -> goat2_contracts::UserInputOption {
    goat2_contracts::UserInputOption {
        label: label.into(),
        description: format!("about {label}"),
        value: None,
        preview: None,
    }
}

fn question(id: &str, labels: &[&str]) -> goat2_contracts::UserInputQuestion {
    goat2_contracts::UserInputQuestion {
        id: id.into(),
        header: id.into(),
        question: format!("Which {id}?"),
        options: labels.iter().map(|l| option(l)).collect(),
        multi_select: None,
        allow_custom_answer: None,
        initial_answer: None,
        required: None,
    }
}

async fn start_worker(t: &T, me: &Caller, task: &str) -> ThreadId {
    let started = t
        .host
        .mcp()
        .thread_start(
            me,
            goat2_host::api::ThreadStartMcpInput {
                capabilities: None,
                interaction_mode: None,
                task: task.into(),
                ..goat2_host::api::thread_start_input("")
            },
        )
        .await;
    let SurfaceResult::Ok { value, .. } = started else {
        panic!("{started:?}")
    };
    ThreadId::new(value["started"]["childThreadId"].as_str().unwrap())
}

fn decision_args(summary: &str) -> goat2_host::api::RequestAskArgs {
    let opt = |id: &str, label: &str| goat2_contracts::DecisionOption {
        id: id.into(),
        label: label.into(),
        consequence: format!("{label} it is"),
    };
    goat2_host::api::RequestAskArgs {
        kind: goat2_host::api::AskKind::Decision,
        summary: summary.into(),
        detail: None,
        options: vec![opt("a", "A"), opt("b", "B")],
        recommended: None,
        questions: Vec::new(),
        expires_at: None,
        non_blocking: None,
        client_request_id: None,
    }
}

async fn listed(t: &T, c: &Caller) -> Vec<serde_json::Value> {
    let r = t
        .host
        .mcp()
        .decision_list(c, goat2_host::bot::decisions::DecisionListArgs::default())
        .await;
    let SurfaceResult::Ok { value, .. } = r else {
        panic!("{r:?}")
    };
    value["items"].as_array().unwrap().clone()
}

fn ask_args(summary: &str, expires_at: Option<String>) -> goat2_host::api::RequestAskArgs {
    let mut a = decision_args(summary);
    a.expires_at = expires_at;
    a
}

#[tokio::test]
async fn a_bot_question_card_survives_a_restart_and_its_answer_wakes_the_bot() {
    let t = setup().await;
    let (_, id) = bot(&t);
    say(&t, &id, "d-1", "fix the tests").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let asked = t
        .host
        .mcp()
        .request_ask(
            &me,
            goat2_host::api::RequestAskArgs {
                kind: goat2_host::api::AskKind::Question,
                summary: "How should I fix the tests?".into(),
                detail: None,
                options: Vec::new(),
                recommended: None,
                questions: vec![
                    question("scope", &["Unit tests (Recommended)", "E2E tests"]),
                    question(
                        "delivery",
                        &["One PR (Recommended)", "Separate PRs", "Just tell me"],
                    ),
                ],
                expires_at: None,
                non_blocking: None,
                client_request_id: Some("plan-1".into()),
            },
        )
        .await;
    let request_id = match asked {
        SurfaceResult::NeedsHuman { handoff, .. } => handoff.handoff_id,
        other => panic!("{other:?}"),
    };
    assert!(request_id.starts_with("ask_"));
    let card = t.host.store().card(&id).unwrap();
    assert_eq!(
        card.needs_you.as_ref().map(|n| n.kind.clone()),
        Some(goat2_contracts::RequestKind::Question)
    );
    // The app quits while the bot's turn is still running.
    let t = reopen(t).await;
    let fold = t.host.store().fold(&id).unwrap();
    let open = fold
        .open_requests
        .iter()
        .find(|r| r.request_id.as_str() == request_id)
        .expect("the card survives the restart");
    let item = open
        .item_id
        .clone()
        .expect("the card points at its questions");
    let questions = t
        .host
        .store()
        .read_after(&id, 0)
        .unwrap()
        .into_iter()
        .find_map(|l| match l.event {
            LogEvent::ItemCompleted(done) if done.item.id == item => Some(done.item.body),
            _ => None,
        })
        .unwrap();
    assert!(
        matches!(questions, TurnItemBody::UserInputRequest { ref questions, .. } if questions.len() == 2)
    );
    let mut answers = serde_json::Map::new();
    answers.insert(
        "scope".into(),
        serde_json::json!("Unit tests (Recommended)"),
    );
    answers.insert("delivery".into(), serde_json::json!(["Separate PRs"]));
    t.host
        .command(ClientFrame::ResolveRequest {
            machine: None,
            req_id: "r".into(),
            client_request_id: "answer-1".into(),
            thread_id: id.clone(),
            request_id: goat2_contracts::RequestId::new(request_id.clone()),
            outcome: goat2_contracts::RequestOutcome::Answered,
            text: None,
            answers: Some(answers),
            option_id: None,
        })
        .await
        .unwrap();
    eventually("the bot works on with the answer", || {
        t.fake.turn_texts(&id).iter().any(|text| {
            text.contains(
                "- Which scope?: Unit tests (Recommended)\n- Which delivery?: Separate PRs",
            )
        })
    })
    .await;
    assert!(t.host.store().card(&id).unwrap().needs_you.is_none());
}

/// An agent's question that is only its summary has no question id. Released phones answer it under
/// the request's id and send no text (GoatBotQuestionModels.swift, ThreadPendingRequestModels.kt).
/// The asking thread, the thread log and the decision history all get the person's words.
#[tokio::test]
async fn an_answer_to_a_question_without_questions_reaches_the_agent_as_words() {
    let t = setup().await;
    let (_, id) = bot(&t);
    say(&t, &id, "so-1", "name the build").await;
    let own_id = "<request id>";
    let cases = [
        // (key, answers, text, what everybody reads)
        ("one", serde_json::json!({own_id: "Canary"}), None, "Canary"),
        (
            "several",
            serde_json::json!({own_id: ["Canary", "Nightly"]}),
            None,
            "Canary, Nightly",
        ),
        (
            "nested",
            serde_json::json!({own_id: {"answers": ["Edge"]}}),
            None,
            "Edge",
        ),
        (
            "two-ids",
            serde_json::json!({"a": "Canary", "b": " ", "c": "Edge"}),
            None,
            "a: Canary, c: Edge",
        ),
        // One key is the request's own: it is no name.
        (
            "one-with-words",
            serde_json::json!({own_id: "Canary", "b": null}),
            None,
            "Canary",
        ),
        (
            "blank-text",
            serde_json::json!({own_id: "Canary"}),
            Some("  "),
            "Canary",
        ),
        // Phones that send both send the same words: they are read once.
        (
            "both",
            serde_json::json!({own_id: "Canary"}),
            Some("Canary"),
            "Canary",
        ),
        // Text stays first.
        (
            "text",
            serde_json::json!({own_id: "Canary"}),
            Some("Canary, please"),
            "Canary, please",
        ),
    ];
    for (key, answers, text, words) in cases {
        eventually("running", || running(&t, &id)).await;
        let me = caller(&t, &id).await;
        let summary = format!("What should it be called ({key})?");
        let mut ask = ask_args(&summary, None);
        ask.kind = goat2_host::api::AskKind::Question;
        ask.options = Vec::new();
        let request_id = match t.host.mcp().request_ask(&me, ask).await {
            SurfaceResult::NeedsHuman { handoff, .. } => handoff.handoff_id,
            other => panic!("{other:?}"),
        };
        let answers = answers
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.replace(own_id, &request_id), v.clone()))
            .collect();
        t.host
            .command(ClientFrame::ResolveRequest {
                machine: None,
                req_id: "r".into(),
                client_request_id: format!("so-answer-{key}"),
                thread_id: id.clone(),
                request_id: goat2_contracts::RequestId::new(request_id.clone()),
                outcome: goat2_contracts::RequestOutcome::Answered,
                text: text.map(Into::into),
                answers: Some(answers),
                option_id: None,
            })
            .await
            .unwrap();
        t.fake.finish_turn(&id, "asked");
        let told = format!(
            "Decision answered: {summary}\nDecision id: pending:{id}:{request_id}\nAnswer: {words}\nAnswered by: the person"
        );
        eventually(&format!("the bot is told {told:?}"), || {
            t.fake.turn_texts(&id).iter().any(|x| x.contains(&told))
        })
        .await;
        let logged = t
            .host
            .store()
            .read_after(&id, 0)
            .unwrap()
            .into_iter()
            .find_map(|l| match l.event {
                LogEvent::RequestResolved(r) if r.request_id.as_str() == request_id => Some(r),
                _ => None,
            })
            .expect("resolved");
        assert_eq!(logged.text.as_deref(), Some(words), "{key}: the thread log");
        let card = t.host.store().card(&id).unwrap();
        let history = goat2_host::bot::decisions::closed(&t.host, &card).unwrap();
        let item = history.iter().find(|i| i.title == summary).unwrap();
        // No released client sends different words in the two. The history then keeps both.
        let shown = if key == "text" {
            "Canary\n- note: Canary, please"
        } else {
            words
        };
        assert_eq!(item.answer.as_deref(), Some(shown), "{key}: the history");
    }
}

/// A parent agent answers its worker's question that is only its summary with decision.answer. The
/// worker, the thread log and the decision history get the answer, and the reason as a note.
#[tokio::test]
async fn a_parents_answer_to_a_question_without_questions_brings_the_words_and_the_reason() {
    let t = setup().await;
    let (_, id) = bot(&t);
    say(&t, &id, "pa-1", "name the build").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let worker = start_worker(&t, &me, "Name the build").await;
    let cases = [
        // (key, answer, reason, what everybody reads)
        (
            "reason",
            serde_json::json!({"name": "Canary"}),
            "It is the first one",
            "Canary\n- note: It is the first one",
        ),
        (
            "several",
            serde_json::json!({"name": ["Canary", "Nightly"]}),
            "Both are free",
            "Canary, Nightly\n- note: Both are free",
        ),
        // An agent is given no question id and no type of value here.
        (
            "number",
            serde_json::json!({"retries": 7}),
            "The link is slow",
            "7\n- note: The link is slow",
        ),
        (
            "names",
            serde_json::json!({"channel": "beta", "signed": true, "version": 2, "other": null}),
            "As last time",
            "channel: beta, signed: true, version: 2\n- note: As last time",
        ),
        (
            "object",
            serde_json::json!({"size": {"height": 2, "width": 1}}),
            "It fits",
            "{\"height\":2,\"width\":1}\n- note: It fits",
        ),
        // The tool refuses a blank reason. A caller inside the host may have none.
        (
            "no-reason",
            serde_json::json!({"name": "Canary"}),
            "",
            "Canary",
        ),
        // Without words the reason is all there is.
        (
            "no-words",
            serde_json::json!({"name": " "}),
            "Ask the person",
            "Ask the person",
        ),
    ];
    for (key, answers, reason, words) in cases {
        eventually("worker running", || running(&t, &worker)).await;
        let wme = caller(&t, &worker).await;
        let summary = format!("What should it be called ({key})?");
        let mut ask = ask_args(&summary, None);
        ask.kind = goat2_host::api::AskKind::Question;
        ask.options = Vec::new();
        let request_id = match t.host.mcp().request_ask(&wme, ask).await {
            SurfaceResult::NeedsHuman { handoff, .. } => handoff.handoff_id,
            other => panic!("{other:?}"),
        };
        let item_id = format!("pending:{worker}:{request_id}");
        let done = t
            .host
            .mcp()
            .decision_answer(
                &me,
                goat2_contracts::DecisionAnswerInput {
                    id: item_id.clone(),
                    host: None,
                    option_id: None,
                    text: None,
                    answers: Some(answers.as_object().unwrap().clone()),
                    decision: None,
                    reason: reason.into(),
                },
            )
            .await;
        assert!(done.is_ok(), "{key}: {done:?}");
        t.fake.finish_turn(&worker, "asked");
        let told = format!(
            "Decision answered: {summary}\nDecision id: {item_id}\nAnswer: {words}\nAnswered by: GOAT"
        );
        eventually(&format!("the worker is told {told:?}"), || {
            t.fake.turn_texts(&worker).iter().any(|x| x.contains(&told))
        })
        .await;
        let card = t.host.store().card(&worker).unwrap();
        let history = goat2_host::bot::decisions::closed(&t.host, &card).unwrap();
        let item = history.iter().find(|i| i.id == item_id).unwrap();
        assert_eq!(item.answer.as_deref(), Some(words), "{key}: the history");
        let logged = t
            .host
            .store()
            .read_after(&worker, 0)
            .unwrap()
            .into_iter()
            .find_map(|l| match l.event {
                LogEvent::RequestResolved(r) if r.request_id.as_str() == request_id => Some(r),
                _ => None,
            })
            .expect("resolved");
        assert_eq!(logged.text.as_deref(), Some(words), "{key}: the thread log");
    }
}

/// The same answer to a question that let the agent work on is steered into the running turn.
#[tokio::test]
async fn an_answer_to_an_async_question_without_questions_is_steered_as_words() {
    let t = setup().await;
    let (_, id) = bot(&t);
    say(&t, &id, "sa-1", "name the build").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let mut ask = ask_args("What should it be called?", None);
    ask.kind = goat2_host::api::AskKind::Question;
    ask.options = Vec::new();
    ask.non_blocking = Some(true);
    let asked = t.host.mcp().request_ask(&me, ask).await;
    assert!(matches!(asked, SurfaceResult::Ok { .. }), "{asked:?}");
    let request_id = t.host.store().fold(&id).unwrap().open_requests[0]
        .request_id
        .clone();
    command(
        &t,
        serde_json::json!({
            "type": "resolve_request", "reqId": "r", "clientRequestId": "sa-answer",
            "threadId": id, "requestId": request_id, "outcome": "answered",
            "answers": {request_id.as_str(): "Canary"},
        }),
    )
    .await
    .unwrap();
    eventually("the running turn is told the words", || {
        t.fake.calls().iter().any(|c| {
            matches!(c, FakeCall::Steer { thread_id, texts, .. }
                if thread_id == &id
                    && texts.iter().any(|x| x.contains("Answer: Canary\nAnswered by: the person")))
        })
    })
    .await;
    assert!(running(&t, &id));
}

async fn ask_question(t: &T, who: &Caller, summary: &str, with_questions: bool) -> String {
    let mut ask = ask_args(summary, None);
    ask.kind = goat2_host::api::AskKind::Question;
    ask.options = Vec::new();
    if with_questions {
        ask.questions = vec![question("scope", &["Unit tests", "E2E tests"])];
    }
    match t.host.mcp().request_ask(who, ask).await {
        SurfaceResult::NeedsHuman { handoff, .. } => handoff.handoff_id,
        other => panic!("{other:?}"),
    }
}

/// An answer as a released phone sends it: answers alone, no text.
async fn answer_as_a_phone(
    t: &T,
    id: &ThreadId,
    request: &str,
    key: &str,
    answers: serde_json::Value,
) -> Result<goat2_contracts::CommandValue, goat2_contracts::CommandError> {
    command(
        t,
        serde_json::json!({
            "type": "resolve_request", "reqId": "r", "clientRequestId": key, "threadId": id,
            "requestId": request, "outcome": "answered", "answers": answers,
        }),
    )
    .await
}

async fn answer_as_a_parent(
    t: &T,
    me: &Caller,
    id: String,
    answers: serde_json::Value,
    reason: &str,
) {
    let done = t
        .host
        .mcp()
        .decision_answer(
            me,
            goat2_contracts::DecisionAnswerInput {
                id,
                host: None,
                option_id: None,
                text: None,
                answers: Some(answers.as_object().unwrap().clone()),
                decision: None,
                reason: reason.into(),
            },
        )
        .await;
    assert!(done.is_ok(), "{done:?}");
}

fn logged_answer_text(t: &T, id: &ThreadId, request: &str) -> Option<String> {
    t.host
        .store()
        .read_after(id, 0)
        .unwrap()
        .into_iter()
        .find_map(|l| match l.event {
            LogEvent::RequestResolved(r) if r.request_id.as_str() == request => Some(r),
            _ => None,
        })
        .expect("resolved")
        .text
}

/// A question with questions keeps its own form: its answer is not repeated as a note.
#[tokio::test]
async fn an_answer_to_named_questions_is_not_repeated_as_a_note() {
    let t = setup().await;
    let (_, id) = bot(&t);
    say(&t, &id, "pq-1", "fix the tests").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let request = ask_question(&t, &me, "How should I fix them?", true).await;
    let answers = serde_json::json!({"scope": "Unit tests"});
    answer_as_a_phone(&t, &id, &request, "pq-answer", answers)
        .await
        .unwrap();
    t.fake.finish_turn(&id, "asked");
    let told = "Answer:\n- Which scope?: Unit tests\nAnswered by: the person";
    eventually("the bot is told exactly this", || {
        t.fake.turn_texts(&id).iter().any(|x| x.contains(told))
    })
    .await;
    assert_eq!(logged_answer_text(&t, &id, &request), None);
}

/// A parent's answer to a question with questions: its reason stays the only note.
#[tokio::test]
async fn a_parents_answer_to_named_questions_keeps_one_note() {
    let t = setup().await;
    let (_, id) = bot(&t);
    say(&t, &id, "pn-1", "fix the tests").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let worker = start_worker(&t, &me, "Fix the tests").await;
    eventually("worker running", || running(&t, &worker)).await;
    let wme = caller(&t, &worker).await;
    let request = ask_question(&t, &wme, "How should I fix them?", true).await;
    let answers = serde_json::json!({"scope": "Unit tests"});
    let item = format!("pending:{worker}:{request}");
    answer_as_a_parent(&t, &me, item, answers, "Faster").await;
    t.fake.finish_turn(&worker, "asked");
    let told = "Answer:\n- Which scope?: Unit tests\n- note: Faster\nAnswered by: GOAT";
    eventually("the worker is told exactly this", || {
        t.fake.turn_texts(&worker).iter().any(|x| x.contains(told))
    })
    .await;
    assert_eq!(
        logged_answer_text(&t, &worker, &request).as_deref(),
        Some("Faster")
    );
}

/// After a restart the asking thread gets the words once, and a second answer is refused.
#[tokio::test]
async fn after_a_restart_an_answer_without_questions_arrives_once() {
    let t = setup().await;
    let (_, id) = bot(&t);
    say(&t, &id, "rs-1", "name the build").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let request = ask_question(&t, &me, "What should it be called?", false).await;
    let t = reopen(t).await;
    let first = serde_json::json!({request.as_str(): "Canary"});
    answer_as_a_phone(&t, &id, &request, "rs-first", first)
        .await
        .unwrap();
    let second = serde_json::json!({request.as_str(): "Nightly"});
    let refused = answer_as_a_phone(&t, &id, &request, "rs-second", second).await;
    assert!(refused.is_err(), "{refused:?}");
    let told = "Answer: Canary\nAnswered by: the person";
    eventually("the bot is told the words", || {
        t.fake.turn_texts(&id).iter().any(|x| x.contains(told))
    })
    .await;
    let texts = t.fake.turn_texts(&id);
    assert_eq!(texts.iter().filter(|x| x.contains(told)).count(), 1);
    assert!(!texts.iter().any(|x| x.contains("Nightly")));
}

/// Words now stand in the log line twice (text and answers), so about 32 KB fit. More is refused before anything is
/// recorded, and the question stays open for a shorter answer.
#[tokio::test]
async fn too_long_an_answer_is_refused_and_the_question_stays_open() {
    let t = setup().await;
    let (_, id) = bot(&t);
    say(&t, &id, "tl-1", "name the build").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let request = ask_question(&t, &me, "What should it be called?", false).await;
    let long = serde_json::json!({request.as_str(): "x".repeat(40 * 1024)});
    let refused = answer_as_a_phone(&t, &id, &request, "tl-long", long).await;
    assert!(refused.is_err(), "{refused:?}");
    let open = t.host.store().fold(&id).unwrap().open_requests;
    assert!(open.iter().any(|r| r.request_id.as_str() == request));
    let short = serde_json::json!({request.as_str(): "Canary"});
    answer_as_a_phone(&t, &id, &request, "tl-short", short)
        .await
        .unwrap();
    assert_eq!(
        logged_answer_text(&t, &id, &request).as_deref(),
        Some("Canary")
    );
}

#[tokio::test]
async fn a_bot_lists_and_answers_its_workers_decision() {
    let t = setup().await;
    let (_, id) = bot(&t);
    say(&t, &id, "dl-1", "pick a database and build it").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let started = t
        .host
        .mcp()
        .thread_start(
            &me,
            goat2_host::api::ThreadStartMcpInput {
                capabilities: None,
                interaction_mode: None,
                task: "Build the store".into(),
                ..goat2_host::api::thread_start_input("")
            },
        )
        .await;
    let SurfaceResult::Ok { value, .. } = started else {
        panic!("{started:?}")
    };
    let worker = ThreadId::new(value["started"]["childThreadId"].as_str().unwrap());
    eventually("worker running", || running(&t, &worker)).await;
    let wme = caller(&t, &worker).await;
    let opt = |id: &str, label: &str| goat2_contracts::DecisionOption {
        id: id.into(),
        label: label.into(),
        consequence: format!("{label} it is"),
    };
    let asked = t
        .host
        .mcp()
        .request_ask(
            &wme,
            goat2_host::api::RequestAskArgs {
                kind: goat2_host::api::AskKind::Decision,
                summary: "Pick a database".into(),
                detail: None,
                options: vec![opt("pg", "Postgres"), opt("sqlite", "SQLite")],
                recommended: Some("sqlite".into()),
                questions: Vec::new(),
                expires_at: None,
                non_blocking: None,
                client_request_id: None,
            },
        )
        .await;
    assert!(
        matches!(asked, SurfaceResult::NeedsHuman { .. }),
        "{asked:?}"
    );
    let listed = t
        .host
        .mcp()
        .decision_list(&me, goat2_host::bot::decisions::DecisionListArgs::default())
        .await;
    let SurfaceResult::Ok { value, .. } = listed else {
        panic!("{listed:?}")
    };
    let items = value["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{value}");
    let item_id = items[0]["id"].as_str().unwrap().to_owned();
    assert!(item_id.starts_with(&format!("decision:{worker}:")));
    assert_eq!(items[0]["recommended"], "sqlite");
    assert_eq!(items[0]["from"]["parentThreadId"], id.as_str());
    let answer = |option: &str| goat2_contracts::DecisionAnswerInput {
        id: item_id.clone(),
        host: None,
        text: None,
        option_id: Some(option.into()),
        answers: None,
        decision: None,
        reason: "The task says no new servers".into(),
    };
    // The asking worker cannot answer itself.
    let own = t.host.mcp().decision_answer(&wme, answer("pg")).await;
    assert!(
        matches!(own, SurfaceResult::Error { ref error } if error.reason == "not_allowed"),
        "{own:?}"
    );
    let done = t.host.mcp().decision_answer(&me, answer("sqlite")).await;
    assert!(done.is_ok(), "{done:?}");
    t.fake.finish_turn(&worker, "asked");
    eventually("worker gets the answer", || {
        t.fake
            .turn_texts(&worker)
            .iter()
            .any(|x| x.contains("Answer: SQLite\nAnswered by: GOAT"))
    })
    .await;
    let again = t.host.mcp().decision_answer(&me, answer("pg")).await;
    assert!(
        matches!(again, SurfaceResult::Error { ref error } if error.reason == "decision_not_found")
    );
}

/// Lane goat2_decision_free_text: a durable decision takes a typed answer as well as an option.
/// The parent answers with `decision.answer` `text` (or `optionId: "other"` plus text), the person
/// with `resolve_request` outcome `answered` and `text`; the asking thread is told the words as
/// the answer, the log records `answered` with the text and no option, and history shows them.
#[tokio::test]
async fn a_decision_takes_a_typed_answer_from_the_parent_or_the_person() {
    let t = setup().await;
    let (_, id) = bot(&t);
    say(&t, &id, "dft-1", "pick a database and build it").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let started = t
        .host
        .mcp()
        .thread_start(
            &me,
            goat2_host::api::ThreadStartMcpInput {
                capabilities: None,
                interaction_mode: None,
                task: "Build the store".into(),
                ..goat2_host::api::thread_start_input("")
            },
        )
        .await;
    let SurfaceResult::Ok { value, .. } = started else {
        panic!("{started:?}")
    };
    let worker = ThreadId::new(value["started"]["childThreadId"].as_str().unwrap());
    eventually("worker running", || running(&t, &worker)).await;
    let wme = caller(&t, &worker).await;
    let opt = |id: &str, label: &str| goat2_contracts::DecisionOption {
        id: id.into(),
        label: label.into(),
        consequence: format!("{label} it is"),
    };
    let ask = |summary: &str, key: &str| goat2_host::api::RequestAskArgs {
        kind: goat2_host::api::AskKind::Decision,
        summary: summary.into(),
        detail: None,
        options: vec![opt("pg", "Postgres"), opt("sqlite", "SQLite")],
        recommended: Some("sqlite".into()),
        questions: Vec::new(),
        expires_at: None,
        non_blocking: None,
        client_request_id: Some(key.into()),
    };
    let open_id = |t: &T| -> String {
        let fold = t.host.store().fold(&worker).unwrap();
        let r = fold
            .open_requests
            .iter()
            .find(|r| r.kind == goat2_contracts::RequestKind::Decision)
            .expect("an open decision");
        format!("decision:{worker}:{}", r.request_id)
    };
    let answer =
        |id: &str, option: Option<&str>, text: Option<&str>| goat2_contracts::DecisionAnswerInput {
            id: id.into(),
            host: None,
            option_id: option.map(Into::into),
            text: text.map(Into::into),
            answers: None,
            decision: None,
            reason: "the parent knows the plan".into(),
        };
    let error_reason = |r: SurfaceResult| match r {
        SurfaceResult::Error { error } => error.reason,
        other => panic!("expected an error, got {other:?}"),
    };

    // 1. The parent answers in its own words.
    let asked = t
        .host
        .mcp()
        .request_ask(&wme, ask("Pick a database", "dft-a"))
        .await;
    assert!(
        matches!(asked, SurfaceResult::NeedsHuman { .. }),
        "{asked:?}"
    );
    let first = open_id(&t);
    // Neither an option and words together, nor nothing at all.
    assert_eq!(
        error_reason(
            t.host
                .mcp()
                .decision_answer(&me, answer(&first, Some("pg"), Some("DuckDB")))
                .await
        ),
        "invalid_params"
    );
    assert_eq!(
        error_reason(
            t.host
                .mcp()
                .decision_answer(&me, answer(&first, None, None))
                .await
        ),
        "invalid_params"
    );
    let done = t
        .host
        .mcp()
        .decision_answer(
            &me,
            answer(&first, None, Some("Use DuckDB, it is embedded")),
        )
        .await;
    assert!(done.is_ok(), "{done:?}");
    t.fake.finish_turn(&worker, "asked");
    eventually("worker gets the typed answer", || {
        t.fake
            .turn_texts(&worker)
            .iter()
            .any(|x| x.contains("Answer: Use DuckDB, it is embedded\nAnswered by: GOAT"))
    })
    .await;
    let resolved = t
        .host
        .store()
        .read_after(&worker, 0)
        .unwrap()
        .into_iter()
        .find_map(|l| match l.event {
            LogEvent::RequestResolved(r) if first.ends_with(r.request_id.as_str()) => Some(r),
            _ => None,
        })
        .expect("resolved");
    assert_eq!(resolved.outcome, goat2_contracts::RequestOutcome::Answered);
    assert_eq!(resolved.option_id, None);
    assert_eq!(resolved.text.as_deref(), Some("Use DuckDB, it is embedded"));
    // History shows the words as the answer.
    let history = t
        .host
        .mcp()
        .decision_list(
            &me,
            serde_json::from_value(serde_json::json!({"status": "answered"})).unwrap(),
        )
        .await;
    let SurfaceResult::Ok { value, .. } = history else {
        panic!("{history:?}")
    };
    assert!(
        value["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["id"] == first.as_str() && i["answer"] == "Use DuckDB, it is embedded"),
        "{value}"
    );

    // 2. optionId "other" with words is a typed answer too (no option has that id).
    eventually("worker running again", || running(&t, &worker)).await;
    let wme = caller(&t, &worker).await;
    let asked = t
        .host
        .mcp()
        .request_ask(&wme, ask("Pick a cache", "dft-b"))
        .await;
    assert!(
        matches!(asked, SurfaceResult::NeedsHuman { .. }),
        "{asked:?}"
    );
    let second = open_id(&t);
    let done = t
        .host
        .mcp()
        .decision_answer(&me, answer(&second, Some("other"), Some("No cache yet")))
        .await;
    assert!(done.is_ok(), "{done:?}");
    t.fake.finish_turn(&worker, "asked again");
    eventually("worker gets the second typed answer", || {
        t.fake
            .turn_texts(&worker)
            .iter()
            .any(|x| x.contains("Answer: No cache yet\n"))
    })
    .await;

    // 3. The person answers in the dock with resolve_request answered + text.
    eventually("worker running a third time", || running(&t, &worker)).await;
    let wme = caller(&t, &worker).await;
    let asked = t
        .host
        .mcp()
        .request_ask(&wme, ask("Pick a queue", "dft-c"))
        .await;
    assert!(
        matches!(asked, SurfaceResult::NeedsHuman { .. }),
        "{asked:?}"
    );
    let third = open_id(&t);
    let request_id = goat2_contracts::RequestId::new(third.rsplit_once(':').unwrap().1);
    let person =
        |text: Option<&str>, option: Option<&str>, key: &str| ClientFrame::ResolveRequest {
            machine: None,
            req_id: "r".into(),
            client_request_id: key.into(),
            thread_id: worker.clone(),
            request_id: request_id.clone(),
            outcome: goat2_contracts::RequestOutcome::Answered,
            text: text.map(Into::into),
            answers: None,
            option_id: option.map(Into::into),
        };
    // A blank answer or an answer naming an option is refused; the decision stays open.
    assert!(
        t.host
            .command(person(Some("   "), None, "dft-p1"))
            .await
            .is_err()
    );
    assert!(
        t.host
            .command(person(Some("Kafka"), Some("pg"), "dft-p2"))
            .await
            .is_err()
    );
    assert!(t.host.command(person(None, None, "dft-p3")).await.is_err());
    assert_eq!(open_id(&t), third);
    t.host
        .command(person(Some("  Use Redis streams  "), None, "dft-p4"))
        .await
        .unwrap();
    t.fake.finish_turn(&worker, "asked a third time");
    eventually("worker gets the person's words", || {
        t.fake
            .turn_texts(&worker)
            .iter()
            .any(|x| x.contains("Answer: Use Redis streams\nAnswered by: the person"))
    })
    .await;
}

/// C5-21 (lane E): decision.list and decision.read return clamped items, but the parent can
/// still answer with an option the clamp left out (answers are checked against the full item).
#[tokio::test]
async fn an_option_beyond_the_wire_clamp_is_listed_cut_but_still_answerable() {
    let t = setup().await;
    let (_, id) = bot(&t);
    say(&t, &id, "cl-1", "plan it").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let worker = start_worker(&t, &me, "Pick one").await;
    eventually("worker running", || running(&t, &worker)).await;
    let wme = caller(&t, &worker).await;
    let mut ask = decision_args("Which of 25?");
    ask.options = (0..25)
        .map(|i| goat2_contracts::DecisionOption {
            id: format!("o{i}"),
            label: format!("Option {i}"),
            consequence: String::new(),
        })
        .collect();
    assert!(matches!(
        t.host.mcp().request_ask(&wme, ask).await,
        SurfaceResult::NeedsHuman { .. }
    ));
    let items = listed(&t, &me).await;
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["truncated"], true);
    assert_eq!(
        items[0]["options"].as_array().unwrap().len(),
        goat2_contracts::limits::DECISION_OPTIONS_MAX
    );
    let item_id = items[0]["id"].as_str().unwrap().to_owned();
    let read = t
        .host
        .mcp()
        .decision_read(
            &me,
            goat2_host::bot::decisions::DecisionReadArgs {
                id: item_id.clone(),
                host: None,
            },
        )
        .await;
    let SurfaceResult::Ok { value, .. } = read else {
        panic!("{read:?}")
    };
    assert_eq!(value["item"]["truncated"], true);
    assert!(
        !value["item"]["options"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["id"] == "o24")
    );
    let done = t
        .host
        .mcp()
        .decision_answer(
            &me,
            goat2_contracts::DecisionAnswerInput {
                id: item_id,
                host: None,
                text: None,
                option_id: Some("o24".into()),
                answers: None,
                decision: None,
                reason: "the last one".into(),
            },
        )
        .await;
    assert!(done.is_ok(), "{done:?}");
}

#[tokio::test]
async fn a_dismissed_bot_ask_tells_the_bot_it_was_withdrawn() {
    let t = setup().await;
    let (_, id) = bot(&t);
    say(&t, &id, "x-1", "pick one").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let asked = t
        .host
        .mcp()
        .request_ask(
            &me,
            goat2_host::api::RequestAskArgs {
                kind: goat2_host::api::AskKind::Question,
                summary: "Which branch?".into(),
                detail: None,
                options: Vec::new(),
                recommended: None,
                questions: vec![question("branch", &["main", "dev"])],
                expires_at: None,
                non_blocking: None,
                client_request_id: None,
            },
        )
        .await;
    let SurfaceResult::NeedsHuman { handoff, .. } = asked else {
        panic!("{asked:?}")
    };
    t.fake.finish_turn(&id, "Asked.");
    eventually("idle", || !running(&t, &id)).await;
    command(
        &t,
        serde_json::json!({
            "type": "resolve_request", "reqId": "r", "clientRequestId": "dismiss-1",
            "threadId": id, "requestId": handoff.handoff_id, "outcome": "cancel",
        }),
    )
    .await
    .unwrap();
    eventually("the bot hears it", || {
        t.fake.turn_texts(&id).iter().any(|x| {
            x.starts_with("Decision withdrawn: Which branch?\nDecision id: pending:")
                && x.ends_with(
                    "the person dismissed it without answering. A withdrawn item means no.",
                )
        })
    })
    .await;
    let input = t
        .host
        .store()
        .read_after(&id, 0)
        .unwrap()
        .into_iter()
        .rev()
        .find_map(|l| match l.event {
            LogEvent::InputAccepted(i) if i.text.starts_with("Decision withdrawn") => Some(i),
            _ => None,
        })
        .unwrap();
    assert!(matches!(input.from, goat2_contracts::InputSource::System));
}

/// Early review 4: decision.answer and decision.escalate are fenced like every MCP write: a
/// caller whose run has ended cannot answer.
#[tokio::test]
async fn a_caller_whose_run_ended_cannot_answer_a_decision() {
    let t = setup_quiet().await;
    let (_, id) = bot(&t);
    say(&t, &id, "fe-1", "plan it").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let worker = start_worker(&t, &me, "Pick").await;
    eventually("worker running", || running(&t, &worker)).await;
    let wme = caller(&t, &worker).await;
    t.host
        .mcp()
        .request_ask(&wme, decision_args("Which?"))
        .await;
    let item_id = loop {
        if let Some(i) = listed(&t, &me).await.first() {
            break i["id"].as_str().unwrap().to_owned();
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    // The bot's run ends; its caller is now stale (the wake may start a new run, with a new id).
    t.fake.finish_turn(&id, "Asked.");
    eventually("the run ended", || {
        t.host
            .store()
            .card(&id)
            .is_some_and(|c| c.active_run_id.as_ref() != Some(&me.run_id))
    })
    .await;
    let answer = t
        .host
        .mcp()
        .decision_answer(
            &me,
            goat2_contracts::DecisionAnswerInput {
                id: item_id.clone(),
                host: None,
                text: None,
                option_id: Some("a".into()),
                answers: None,
                decision: None,
                reason: "late".into(),
            },
        )
        .await;
    assert!(
        matches!(answer, SurfaceResult::Error { ref error } if error.reason == "no_active_run"),
        "{answer:?}"
    );
    let escalated = t
        .host
        .mcp()
        .decision_escalate(
            &me,
            goat2_contracts::DecisionEscalateInput {
                id: item_id,
                reason: "late".into(),
            },
        )
        .await;
    assert!(
        matches!(escalated, SurfaceResult::Error { ref error } if error.reason == "no_active_run"),
        "{escalated:?}"
    );
}

/// Early review 7: a main bot profile that exists but cannot be read is never overwritten by a
/// new main bot (it would lose its thread).
#[tokio::test]
async fn a_damaged_main_bot_profile_is_left_as_it_is() {
    let t = setup_prepared(
        |dir| {
            std::fs::create_dir_all(dir.join("bots")).unwrap();
            std::fs::write(dir.join("bots/goat.json"), b"{ not json").unwrap();
        },
        quiet,
    )
    .await;
    assert_eq!(
        std::fs::read(t.dir.path().join("bots/goat.json")).unwrap(),
        b"{ not json",
        "the damaged profile is not overwritten"
    );
    assert!(
        !t.host.bots().iter().any(|b| b.role == BotRole::Main),
        "no replacement main bot"
    );
}

#[tokio::test]
async fn a_workers_decision_goes_to_its_bot_first_until_the_bots_turn_ends() {
    let t = setup().await;
    let (_, id) = bot(&t);
    say(&t, &id, "r-1", "plan the release").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let worker = start_worker(&t, &me, "Prepare the release").await;
    eventually("worker running", || running(&t, &worker)).await;
    let wme = caller(&t, &worker).await;
    assert!(matches!(
        t.host
            .mcp()
            .request_ask(&wme, decision_args("Ship today?"))
            .await,
        SurfaceResult::NeedsHuman { .. }
    ));
    // The bot is woken (its wake waits behind the running turn) and asked first.
    eventually("routed to the bot", || {
        t.host.store().read_after(&id, 0).unwrap().iter().any(|l| matches!(&l.event,
            LogEvent::InputAccepted(i) if i.text.contains("asked you to decide \"Ship today?\"") && i.text.contains("goat_decision_escalate")))
    }).await;
    let items = listed(&t, &me).await;
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["routedTo"], "parent", "{}", items[0]);
    // The bot's current turn ends; the wake runs next and the item stays with the bot.
    t.fake.finish_turn(&id, "Working on it.");
    eventually("wake run", || {
        t.fake
            .turn_texts(&id)
            .iter()
            .any(|x| x.contains("asked you to decide"))
    })
    .await;
    eventually("running again", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    assert_eq!(listed(&t, &me).await[0]["routedTo"], "parent");
    // Only that parent may escalate; the first escalation is kept.
    let item_id = items[0]["id"].as_str().unwrap().to_owned();
    let esc = |reason: &str| goat2_contracts::DecisionEscalateInput {
        id: item_id.clone(),
        reason: reason.into(),
    };
    let refused = t.host.mcp().decision_escalate(&wme, esc("me")).await;
    assert!(
        matches!(refused, SurfaceResult::Error { ref error } if error.reason == "not_allowed"),
        "{refused:?}"
    );
    let done = t
        .host
        .mcp()
        .decision_escalate(&me, esc("Needs the person"))
        .await;
    let SurfaceResult::Ok { value, .. } = done else {
        panic!("{done:?}")
    };
    assert_eq!(value["item"]["routedTo"], "person");
    assert_eq!(value["item"]["escalation"]["reason"], "Needs the person");
    let again = t.host.mcp().decision_escalate(&me, esc("other")).await;
    let SurfaceResult::Ok { value, .. } = again else {
        panic!("{again:?}")
    };
    assert_eq!(value["escalation"]["reason"], "Needs the person");
}

#[tokio::test]
async fn an_unanswered_routed_item_goes_to_the_person_when_the_bots_turn_ends() {
    let t = setup().await;
    let (_, id) = bot(&t);
    say(&t, &id, "r2-1", "go").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let worker = start_worker(&t, &me, "Do it").await;
    eventually("worker running", || running(&t, &worker)).await;
    let wme = caller(&t, &worker).await;
    t.host
        .mcp()
        .request_ask(&wme, decision_args("Which way?"))
        .await;
    t.fake.finish_turn(&id, "ok");
    eventually("wake run", || {
        t.fake
            .turn_texts(&id)
            .iter()
            .any(|x| x.contains("asked you to decide"))
    })
    .await;
    eventually("running", || running(&t, &id)).await;
    t.fake.finish_turn(&id, "I'll leave it.");
    eventually("bot idle", || !running(&t, &id)).await;
    // Ask through the worker (it may list its own items).
    let start = Instant::now();
    loop {
        let items = listed(&t, &wme).await;
        if items.first().is_some_and(|i| i["routedTo"] == "person") {
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "still routed: {items:?}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Routed to the parent at open; when a person lowers the parent's mode below the worker's while
/// the wake is live, the item is the person's at once (decisions review round 1, finding 3).
#[tokio::test]
async fn a_parent_whose_mode_drops_below_the_workers_hands_the_item_to_the_person() {
    let t = setup().await;
    let (_, id) = bot(&t);
    say(&t, &id, "md-1", "go").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let worker = start_worker(&t, &me, "Do it").await;
    eventually("worker running", || running(&t, &worker)).await;
    let wme = caller(&t, &worker).await;
    t.host
        .mcp()
        .request_ask(&wme, decision_args("Ship today?"))
        .await;
    eventually("routed to the bot", || {
        t.host.store().read_after(&id, 0).unwrap().iter().any(|l| {
            matches!(&l.event, LogEvent::InputAccepted(i) if i.text.contains("asked you to decide"))
        })
    })
    .await;
    assert_eq!(listed(&t, &me).await[0]["routedTo"], "parent");
    command(&t, serde_json::json!({
        "type": "change_thread", "reqId": "r", "clientRequestId": "md-2", "threadId": id, "runtimeMode": "auto",
    })).await.unwrap();
    let items = listed(&t, &me).await;
    assert_eq!(items[0]["routedTo"], "person", "{}", items[0]);
}

/// A worker's ask whose route was never written (the host stopped before the routing task ran)
/// gets its route at the next start; the wake is the same idempotent input, never a second one.
#[tokio::test]
async fn an_open_worker_ask_without_a_route_is_routed_again_at_start() {
    use goat2_host::bot::routing;
    let t = setup().await;
    let (_, id) = bot(&t);
    say(&t, &id, "rr-1", "go").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let worker = start_worker(&t, &me, "Do it").await;
    eventually("worker running", || running(&t, &worker)).await;
    let wme = caller(&t, &worker).await;
    t.host
        .mcp()
        .request_ask(&wme, decision_args("Ship today?"))
        .await;
    let item = loop {
        if let Some(i) = listed(&t, &me).await.first() {
            break i["id"].as_str().unwrap().to_owned();
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    eventually("routed", || routing::route(&t.host, &item).is_some()).await;
    let wakes = |t: &T| {
        t.host
            .store()
            .read_after(&id, 0)
            .unwrap()
            .iter()
            .filter(|l| matches!(&l.event, LogEvent::InputAccepted(i) if i.text.contains("asked you to decide")))
            .count()
    };
    assert_eq!(wakes(&t), 1);
    t.fake.finish_turn(&id, "Working.");
    eventually("wake turn", || {
        running(&t, &id) && t.fake.turn_texts(&id).len() >= 2
    })
    .await;
    t.fake.finish_turn(&id, "Waiting.");
    eventually("bot idle again", || !running(&t, &id)).await;
    // As if the routing task never ran: no route on disk (nothing routes again before restart).
    let routes = t.dir.path().join("decision-routes.json");
    eventually("route on disk", || {
        std::fs::read_to_string(&routes).is_ok_and(|s| s.contains(&item))
    })
    .await;
    std::fs::remove_file(&routes).unwrap();
    let t = reopen(t).await;
    eventually("routed again", || routing::route(&t.host, &item).is_some()).await;
    assert_eq!(wakes(&t), 1, "the wake is not sent twice");
}

/// The other unrouted case: no wake was ever sent (here the parent's mode was too low at open,
/// then raised). At the next start the parent is woken once and asked first.
#[tokio::test]
async fn an_unrouted_ask_with_no_wake_wakes_the_parent_at_start() {
    use goat2_host::bot::routing;
    let t = setup().await;
    let (_, id) = bot(&t);
    say(&t, &id, "nw-1", "go").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let worker = start_worker(&t, &me, "Do it").await;
    eventually("worker running", || running(&t, &worker)).await;
    command(&t, serde_json::json!({
        "type": "change_thread", "reqId": "r", "clientRequestId": "nw-2", "threadId": id, "runtimeMode": "auto",
    })).await.unwrap();
    let wme = caller(&t, &worker).await;
    t.host
        .mcp()
        .request_ask(&wme, decision_args("Ship today?"))
        .await;
    let item = loop {
        if let Some(i) = listed(&t, &me).await.first() {
            break i["id"].as_str().unwrap().to_owned();
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert!(
        routing::route(&t.host, &item).is_none(),
        "too wide for the parent: not routed"
    );
    command(&t, serde_json::json!({
        "type": "change_thread", "reqId": "r", "clientRequestId": "nw-3", "threadId": id, "runtimeMode": "full-access",
    })).await.unwrap();
    t.fake.finish_turn(&id, "Working.");
    eventually("bot idle", || !running(&t, &id)).await;
    let t = reopen(t).await;
    eventually("routed at start", || {
        routing::route(&t.host, &item).is_some()
    })
    .await;
    eventually("the bot is woken", || {
        t.host.store().read_after(&id, 0).unwrap().iter().any(|l| {
            matches!(&l.event, LogEvent::InputAccepted(i) if i.text.contains("asked you to decide"))
        })
    })
    .await;
}

#[tokio::test]
async fn approvals_never_go_to_the_parent_and_a_wider_worker_needs_the_person() {
    let t = setup().await;
    let (_, id) = bot(&t);
    say(&t, &id, "h-1", "go").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let worker = start_worker(&t, &me, "Do it").await;
    eventually("worker running", || running(&t, &worker)).await;
    // The bot runs with less access than its worker.
    command(&t, serde_json::json!({
        "type": "change_thread", "reqId": "r", "clientRequestId": "cm-1", "threadId": id, "runtimeMode": "auto",
    })).await.unwrap();
    command(&t, serde_json::json!({
        "type": "change_thread", "reqId": "r", "clientRequestId": "cm-2", "threadId": worker, "runtimeMode": "full-access",
    })).await.unwrap();
    let wme = caller(&t, &worker).await;
    let mut ask = decision_args("unused");
    ask.kind = goat2_host::api::AskKind::Question;
    ask.options = Vec::new();
    ask.summary = "Delete the old branch?".into();
    ask.questions = vec![question("del", &["Yes", "No"])];
    t.host.mcp().request_ask(&wme, ask).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let items = listed(&t, &me).await;
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["humanRequired"], true, "{}", items[0]);
    assert_eq!(items[0]["routedTo"], "person");
    let mut answers = serde_json::Map::new();
    answers.insert("del".into(), serde_json::json!("Yes"));
    let refused = t
        .host
        .mcp()
        .decision_answer(
            &me,
            goat2_contracts::DecisionAnswerInput {
                id: items[0]["id"].as_str().unwrap().into(),
                host: None,
                text: None,
                option_id: None,
                answers: Some(answers),
                decision: None,
                reason: "fine".into(),
            },
        )
        .await;
    assert!(
        matches!(refused, SurfaceResult::Error { ref error } if error.reason == "human_required"),
        "{refused:?}"
    );
    assert!(
        !t.host
            .store()
            .read_after(&id, 0)
            .unwrap()
            .iter()
            .any(|l| matches!(&l.event,
        LogEvent::InputAccepted(i) if i.text.contains("asked you to decide"))),
        "no wake for a question the bot may not answer"
    );
}

/// Lane E (v1 DecisionFeed.ts:120 parity): a log that cannot be read makes the inbox an error,
/// never an item missing its question; a deleted thread is simply gone.
#[cfg(unix)]
#[tokio::test]
async fn an_unreadable_log_makes_the_inbox_an_error_not_a_wrong_item() {
    use std::os::unix::fs::PermissionsExt;
    let t = setup_quiet().await;
    let (_, id) = bot(&t);
    say(&t, &id, "ie-1", "ask me").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let mut ask = decision_args("unused");
    ask.kind = goat2_host::api::AskKind::Question;
    ask.options = Vec::new();
    ask.summary = "Which branch?".into();
    ask.questions = vec![question("branch", &["main", "dev"])];
    t.host.mcp().request_ask(&me, ask).await;
    eventually("the question is listed", || {
        goat2_host::bot::decisions::inbox(&t.host).is_ok_and(|read| read.items.len() == 1)
    })
    .await;
    let log = walk(t.dir.path())
        .into_iter()
        .find(|p| p.ends_with("goat.jsonl") && p.to_string_lossy().contains(id.as_str()))
        .expect("the bot thread's log");
    let mode = std::fs::metadata(&log).unwrap().permissions();
    std::fs::set_permissions(&log, std::fs::Permissions::from_mode(0o000)).unwrap();
    let read = goat2_host::bot::decisions::inbox(&t.host);
    std::fs::set_permissions(&log, mode).unwrap();
    assert!(read.is_err(), "an unreadable log is an error: {read:?}");
}

/// cc-03 P1: a thread the store holds as damaged (its log replaced outside the store) costs only
/// its own items: the inbox still lists the others and names the damaged thread.
#[tokio::test]
async fn a_damaged_thread_does_not_take_the_inbox_down() {
    let t = setup_quiet().await;
    let (_, id) = bot(&t);
    say(&t, &id, "dm-1", "go").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let question = |summary: &str| {
        let mut ask = decision_args("unused");
        ask.kind = goat2_host::api::AskKind::Question;
        ask.options = Vec::new();
        ask.summary = summary.into();
        ask.questions = vec![question("q", &["Yes", "No"])];
        ask
    };
    let worker = start_worker(&t, &me, "Do it").await;
    eventually("worker running", || running(&t, &worker)).await;
    let wme = caller(&t, &worker).await;
    t.host.mcp().request_ask(&me, question("Bot's?")).await;
    t.host.mcp().request_ask(&wme, question("Worker's?")).await;
    eventually("both listed", || {
        goat2_host::bot::decisions::inbox(&t.host).is_ok_and(|read| read.items.len() == 2)
    })
    .await;
    let log = walk(t.dir.path())
        .into_iter()
        .find(|p| p.ends_with("goat.jsonl") && p.to_string_lossy().contains(id.as_str()))
        .expect("the bot thread's log");
    // Replaced outside the store: the store quarantines the thread until a restart.
    std::fs::write(&log, b"").unwrap();
    let read = goat2_host::bot::decisions::inbox(&t.host).expect("the inbox still reads");
    let titles: Vec<_> = read.items.iter().map(|i| i.title.as_str()).collect();
    assert_eq!(titles, ["Worker's?"], "the other thread's item stays");
    assert_eq!(
        read.unreadable,
        std::slice::from_ref(&id),
        "the damaged thread is named"
    );
    // Again: the damage stays, the answer is the same (no all-or-nothing error).
    let again = goat2_host::bot::decisions::inbox(&t.host).unwrap();
    assert_eq!((again.items.len(), again.unreadable.len()), (1, 1));
}

fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            out.extend(walk(&path));
        } else {
            out.push(path);
        }
    }
    out
}

#[tokio::test]
async fn the_inbox_lists_resend_holds_and_routing_changes_signal_it() {
    let t = setup().await;
    let (_, id) = bot(&t);
    let mut inbox_gen = goat2_host::bot::decisions::watch(&t.host);
    say(&t, &id, "ib-1", "go").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let worker = start_worker(&t, &me, "Do it").await;
    eventually("worker running", || running(&t, &worker)).await;
    let wme = caller(&t, &worker).await;
    t.host
        .mcp()
        .request_ask(&wme, decision_args("Left or right?"))
        .await;
    tokio::time::timeout(Duration::from_secs(5), inbox_gen.changed())
        .await
        .unwrap()
        .unwrap();
    let items = goat2_host::bot::decisions::inbox(&t.host).unwrap().items;
    assert_eq!(items.len(), 1);
    assert_eq!(
        items[0].routed_to,
        Some(goat2_contracts::DecisionRoute::Parent)
    );
    // A run settled unknown waits for the person: listed in the inbox (O-2), never offered to agents.
    t.fake.push_turn_result(
        &worker,
        goat2_host::engine::TurnStartResult::Unknown {
            reason: "lost".into(),
        },
    );
    t.fake.finish_turn(&worker, "asked");
    eventually("worker idle", || !running(&t, &worker)).await;
    command(&t, serde_json::json!({
        "type": "send_input", "reqId": "r", "clientRequestId": "ib-2", "threadId": worker, "text": "more", "mode": "followup",
    })).await.unwrap();
    eventually("resend listed", || {
        goat2_host::bot::decisions::inbox(&t.host)
            .unwrap()
            .items
            .iter()
            .any(|i| i.id.starts_with(&format!("pending:{worker}:resend")))
    })
    .await;
    assert!(
        !listed(&t, &me)
            .await
            .iter()
            .any(|i| i["id"].as_str().unwrap().contains(":resend"))
    );
}

#[tokio::test]
async fn an_ask_past_its_expiry_closes_expired_and_the_bot_hears_it() {
    let t = setup().await;
    let (_, id) = bot(&t);
    say(&t, &id, "ex-1", "decide later").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let past = (chrono::Utc::now() - chrono::Duration::seconds(5)).to_rfc3339();
    let refused = t
        .host
        .mcp()
        .request_ask(&me, ask_args("Too late", Some(past)))
        .await;
    assert!(
        matches!(refused, SurfaceResult::Error { ref error } if error.reason == "invalid_params"),
        "{refused:?}"
    );
    let soon = (chrono::Utc::now() + chrono::Duration::milliseconds(800)).to_rfc3339();
    let asked = t
        .host
        .mcp()
        .request_ask(&me, ask_args("Ship tonight?", Some(soon)))
        .await;
    let SurfaceResult::NeedsHuman { handoff, .. } = asked else {
        panic!("{asked:?}")
    };
    let open = t.host.store().fold(&id).unwrap().open_requests;
    let r = open
        .iter()
        .find(|r| r.request_id.as_str() == handoff.handoff_id)
        .unwrap();
    assert_eq!(r.origin, Some(goat2_contracts::RequestOrigin::Agent));
    assert!(r.run_id.is_none());
    assert!(r.expires_at.is_some());
    t.fake.finish_turn(&id, "Asked.");
    eventually("expired", || {
        t.host.store().read_after(&id, 0).unwrap().iter().any(|l| matches!(&l.event,
            LogEvent::RequestResolved(d) if d.request_id.as_str() == handoff.handoff_id && d.outcome == goat2_contracts::RequestOutcome::Expired))
    }).await;
    eventually("the bot hears it", || {
        t.fake.turn_texts(&id).iter().any(|x| {
            x.starts_with("Decision expired: Ship tonight?")
                && x.ends_with("An expired item means no.")
        })
    })
    .await;
    // A person cannot close it as expired early: only the timer, after expiresAt.
    let later = (chrono::Utc::now() + chrono::Duration::hours(1)).to_rfc3339();
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let SurfaceResult::NeedsHuman { handoff: h2, .. } = t
        .host
        .mcp()
        .request_ask(&me, ask_args("Next week?", Some(later)))
        .await
    else {
        panic!()
    };
    let early = command(
        &t,
        serde_json::json!({
            "type": "resolve_request", "reqId": "r", "clientRequestId": "early-1",
            "threadId": id, "requestId": h2.handoff_id, "outcome": "expired",
        }),
    )
    .await;
    assert!(early.is_err(), "{early:?}");
}

#[tokio::test]
async fn history_lists_answered_expired_and_withdrawn_items() {
    use goat2_contracts::DecisionStatus;
    let t = setup().await;
    let (_, id) = bot(&t);
    say(&t, &id, "hs-1", "go").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let worker = start_worker(&t, &me, "Do it").await;
    eventually("worker running", || running(&t, &worker)).await;
    let wme = caller(&t, &worker).await;
    let SurfaceResult::NeedsHuman { handoff: a, .. } = t
        .host
        .mcp()
        .request_ask(&wme, decision_args("Answer me"))
        .await
    else {
        panic!()
    };
    let SurfaceResult::NeedsHuman { handoff: b, .. } = t
        .host
        .mcp()
        .request_ask(&wme, decision_args("Dismiss me"))
        .await
    else {
        panic!()
    };
    let soon = (chrono::Utc::now() + chrono::Duration::milliseconds(500)).to_rfc3339();
    let SurfaceResult::NeedsHuman { handoff: c, .. } = t
        .host
        .mcp()
        .request_ask(&wme, ask_args("Let me expire", Some(soon)))
        .await
    else {
        panic!()
    };
    let resolve = |key: &str, req: &str, outcome: &str, option: Option<&str>| {
        let mut f = serde_json::json!({"type": "resolve_request", "reqId": "r", "clientRequestId": key, "threadId": worker, "requestId": req, "outcome": outcome});
        if let Some(o) = option {
            f["optionId"] = serde_json::json!(o);
        }
        f
    };
    command(&t, resolve("h-a", &a.handoff_id, "decided", Some("a")))
        .await
        .unwrap();
    command(&t, resolve("h-b", &b.handoff_id, "cancel", None))
        .await
        .unwrap();
    eventually("expired", || {
        t.host
            .store()
            .fold(&worker)
            .unwrap()
            .open_requests
            .iter()
            .all(|r| r.request_id.as_str() != c.handoff_id)
    })
    .await;
    let list = |status: DecisionStatus| {
        let t = &t;
        let me = me.clone();
        async move {
            let r = t
                .host
                .mcp()
                .decision_list(
                    &me,
                    goat2_host::bot::decisions::DecisionListArgs {
                        status: Some(status),
                        ..Default::default()
                    },
                )
                .await;
            let SurfaceResult::Ok { value, .. } = r else {
                panic!("{r:?}")
            };
            value["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|i| i["title"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        }
    };
    assert_eq!(list(DecisionStatus::Answered).await, vec!["Answer me"]);
    assert_eq!(list(DecisionStatus::Withdrawn).await, vec!["Dismiss me"]);
    assert_eq!(list(DecisionStatus::Expired).await, vec!["Let me expire"]);
}

#[tokio::test]
async fn inbox_items_carry_kind_bot_counted_and_dock() {
    let t = setup().await;
    let (b, id) = bot(&t);
    say(&t, &id, "if-1", "go").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let SurfaceResult::NeedsHuman { handoff, .. } =
        t.host.mcp().request_ask(&me, decision_args("Mine?")).await
    else {
        panic!()
    };
    let items = goat2_host::bot::decisions::inbox(&t.host).unwrap().items;
    let item = items.iter().find(|i| i.title == "Mine?").unwrap();
    assert_eq!(item.kind, Some(goat2_contracts::RequestKind::Decision));
    assert_eq!(item.bot_id.as_ref(), Some(&b.bot_id));
    assert!(item.counted, "a bot's own ask is the person's and counted");
    let dock = item.dock.as_ref().unwrap();
    assert_eq!(dock.thread_id, id);
    assert_eq!(dock.request_id.as_str(), handoff.handoff_id);
}

#[tokio::test]
async fn an_answer_past_the_deadline_is_refused_and_the_ask_expires() {
    let t = setup_slow_expiry().await;
    let (_, id) = bot(&t);
    say(&t, &id, "dl-1", "decide").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let soon = (chrono::Utc::now() + chrono::Duration::milliseconds(300)).to_rfc3339();
    let SurfaceResult::NeedsHuman { handoff, .. } = t
        .host
        .mcp()
        .request_ask(&me, ask_args("Ship tonight?", Some(soon)))
        .await
    else {
        panic!()
    };
    t.fake.finish_turn(&id, "Asked.");
    tokio::time::sleep(Duration::from_millis(500)).await;
    // The timer has not run; the deadline still holds.
    assert!(
        listed(&t, &me).await.is_empty(),
        "an overdue ask is not listed open"
    );
    let late = command(
        &t,
        serde_json::json!({
            "type": "resolve_request", "reqId": "r", "clientRequestId": "late-1",
            "threadId": id, "requestId": handoff.handoff_id, "outcome": "decided", "optionId": "a",
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(late.reason, "not_allowed", "{late:?}");
    let resolved: Vec<goat2_contracts::RequestOutcome> = t
        .host
        .store()
        .read_after(&id, 0)
        .unwrap()
        .into_iter()
        .filter_map(|l| match l.event {
            LogEvent::RequestResolved(d) if d.request_id.as_str() == handoff.handoff_id => {
                Some(d.outcome)
            }
            _ => None,
        })
        .collect();
    assert_eq!(resolved, vec![goat2_contracts::RequestOutcome::Expired]);
    eventually("the bot hears it expired", || {
        t.fake
            .turn_texts(&id)
            .iter()
            .any(|x| x.starts_with("Decision expired: Ship tonight?"))
    })
    .await;
}

#[tokio::test]
async fn attention_events_for_new_asks_and_worker_results_with_dedupe_and_settings() {
    use goat2_contracts::{ChannelAttentionKind, GoatBotAlerts};
    use goat2_host::bot::alerts;
    let t = setup().await;
    let (b, id) = bot(&t);
    assert_eq!(
        alerts::alerts_mode(&t.host),
        GoatBotAlerts::NeedsYou,
        "v1 default (O-5)"
    );
    let mut feed = alerts::watch(&t.host);
    say(&t, &id, "at-1", "go").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let worker = start_worker(&t, &me, "Do it").await;
    eventually("worker running", || running(&t, &worker)).await;
    let wme = caller(&t, &worker).await;
    let mut ask = decision_args("Ship it?");
    ask.client_request_id = Some("ship-1".into());
    t.host.mcp().request_ask(&wme, ask.clone()).await;
    // A retry of the same ask writes no second event.
    t.host.mcp().request_ask(&wme, ask).await;
    tokio::time::timeout(Duration::from_secs(5), feed.changed())
        .await
        .unwrap()
        .unwrap();
    let events = alerts::events_after(&t.host, 0).unwrap();
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0].kind, ChannelAttentionKind::Question);
    assert_eq!(events[0].bot_id, b.bot_id);
    assert_eq!(events[0].thread_id, worker);
    assert_eq!(events[0].bot_name, "GOAT");
    let first = events[0].sequence;
    // The worker finishes: its report to the bot is a terminal result.
    t.fake.finish_turn(&worker, "Done.");
    eventually("finished event", || {
        alerts::events_after(&t.host, first)
            .unwrap()
            .iter()
            .any(|e| e.kind == ChannelAttentionKind::Finished && e.thread_id == worker)
    })
    .await;
    assert!(
        alerts::events_after(&t.host, 0)
            .unwrap()
            .windows(2)
            .all(|w| w[0].sequence < w[1].sequence)
    );
    // Events reach the file through the writer thread: wait for it before reading the file.
    alerts::flush(&t.host);
    let stored = std::fs::read_to_string(t.dir.path().join("attention.jsonl")).unwrap();
    assert_eq!(
        stored.lines().count(),
        alerts::events_after(&t.host, 0).unwrap().len()
    );
    alerts::set_alerts_mode(&t.host, GoatBotAlerts::Off).unwrap();
    assert_eq!(alerts::alerts_mode(&t.host), GoatBotAlerts::Off);
}

#[tokio::test]
async fn unread_follows_the_bots_messages_and_mark_read_survives_a_restart() {
    let t = setup_quiet().await;
    let (_, id) = bot(&t);
    let served = |t: &T| t.host.serve_card(t.host.store().card(&id).unwrap());
    say(&t, &id, "u-1", "hello").await;
    eventually("running", || running(&t, &id)).await;
    assert!(!served(&t).unread, "the person's own message is not news");
    t.fake.finish_turn(&id, "Hi!");
    eventually("answered", || !notified(&t, &id).is_empty()).await;
    eventually("unread", || served(&t).unread).await;
    let last = t.host.store().last_seq(&id).unwrap();
    let head = t.host.store().cards_after(None).cursor.card_seq;
    command(&t, serde_json::json!({
        "type": "mark_read", "reqId": "r", "clientRequestId": "mr-1", "threadId": id, "seq": last,
    })).await.unwrap();
    assert!(!served(&t).unread);
    // The mark moved no cardSeq: a cards subscription resuming at `head` gets this card again.
    assert_eq!(
        goat2_host::api::WsHost::read_refreshed_since(&t.host, head),
        vec![id.clone()]
    );
    assert!(goat2_host::api::WsHost::read_refreshed_since(&t.host, head + 1).is_empty());
    eventually("ui-state written", || {
        goat2_host::bot::attention::stored_marks(t.dir.path()).get(id.as_str()) == Some(&last)
    })
    .await;
    let t = reopen(t).await;
    assert!(!t.host.serve_card(t.host.store().card(&id).unwrap()).unread);
}

#[tokio::test]
async fn attention_events_survive_a_restart_and_sequences_continue() {
    use goat2_host::bot::alerts;
    let t = setup().await;
    let (_, id) = bot(&t);
    say(&t, &id, "ar-1", "ask me").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    assert!(matches!(
        t.host.mcp().request_ask(&me, decision_args("First?")).await,
        SurfaceResult::NeedsHuman { .. }
    ));
    eventually("one event", || {
        alerts::events_after(&t.host, 0).unwrap().len() == 1
    })
    .await;
    let first = alerts::events_after(&t.host, 0).unwrap()[0].clone();
    t.fake.finish_turn(&id, "Asked.");
    eventually("idle", || !running(&t, &id)).await;
    // Shutdown writes what the writer thread still holds.
    let t = reopen(t).await;
    let kept = alerts::events_after(&t.host, 0).unwrap();
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert_eq!(kept[0].event_id, first.event_id);
    say(&t, &id, "ar-2", "again").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    assert!(matches!(
        t.host
            .mcp()
            .request_ask(&me, decision_args("Second?"))
            .await,
        SurfaceResult::NeedsHuman { .. }
    ));
    eventually("two events", || {
        alerts::events_after(&t.host, 0).unwrap().len() == 2
    })
    .await;
    let events = alerts::events_after(&t.host, 0).unwrap();
    assert!(
        events[1].sequence > first.sequence,
        "the sequence never repeats"
    );
}

/// Lane E (C5-22): lost_through counts events retention removed (here at load), survives a
/// restart, and is not raised by the numbers a restart's reservation block skips.
#[tokio::test]
async fn lost_through_counts_retention_and_survives_a_restart_but_not_a_skipped_block() {
    use goat2_host::bot::alerts;
    let old = goat2_contracts::ChannelAttentionEvent {
        bot_id: goat2_contracts::BotId::new("goat"),
        thread_id: ThreadId::new("thr_old"),
        request_id: None,
        request: None,
        event_id: "thr_old:1:finished:r".into(),
        sequence: 5,
        kind: goat2_contracts::ChannelAttentionKind::Finished,
        generation: 1,
        occurred_at: "2000-01-01T00:00:00.000Z".into(),
        bot_name: "GOAT".into(),
    };
    let line = format!("{}\n", serde_json::to_string(&old).unwrap());
    let t = setup_prepared(
        move |dir| std::fs::write(dir.join("attention.jsonl"), &line).unwrap(),
        quiet,
    )
    .await;
    let b = alerts::bounds(&t.host).unwrap();
    assert_eq!((b.oldest_kept, b.newest, b.lost_through), (None, 5, 5));
    assert_eq!(*alerts::watch(&t.host).borrow(), 5);
    let t = reopen(t).await;
    let b = alerts::bounds(&t.host).unwrap();
    assert_eq!(b.lost_through, 5, "kept across the restart");
    // The lost range itself is kept: a client from the start is told 1..=5 is gone, in the
    // same page.
    let page = alerts::page_after(&t.host, 0).unwrap();
    assert_eq!(page.gap, Some((1, 5)));
    assert!(page.events.is_empty());
    let (_, id) = bot(&t);
    say(&t, &id, "lt-1", "ask me").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    t.host.mcp().request_ask(&me, decision_args("After?")).await;
    eventually("one event", || {
        alerts::events_after(&t.host, 0).unwrap().len() == 1
    })
    .await;
    let e = alerts::events_after(&t.host, 0).unwrap()[0].clone();
    assert!(
        e.sequence > 1000,
        "a restart skips a reserved block: {}",
        e.sequence
    );
    assert_eq!(
        alerts::bounds(&t.host).unwrap().lost_through,
        5,
        "a skipped block is not lost"
    );
    let page = alerts::page_after(&t.host, 5).unwrap();
    assert_eq!(page.gap, None, "the skipped block is no gap");
    assert_eq!(page.events.len(), 1);
}

/// Lane E P2: a store that loads after a failed preload moves the watch to its newest at once,
/// with no new event.
#[tokio::test]
async fn a_late_load_moves_the_watch_to_the_newest() {
    use goat2_host::bot::alerts;
    let t = setup_prepared(
        |dir| {
            std::fs::create_dir(dir.join("attention.jsonl")).unwrap();
            std::fs::write(dir.join("attention.seq"), r#"{"reserved":1000,"newest":7}"#).unwrap();
        },
        quiet,
    )
    .await;
    assert_eq!(*alerts::watch(&t.host).borrow(), 0, "preload failed");
    assert!(alerts::bounds(&t.host).is_err());
    std::fs::remove_dir(t.dir.path().join("attention.jsonl")).unwrap();
    assert_eq!(alerts::bounds(&t.host).unwrap().newest, 7);
    assert_eq!(*alerts::watch(&t.host).borrow(), 7);
}

/// Lane E: an event store that cannot be read at start loses no attention event: the ask waits
/// in memory, and once the file is readable the 2 s settle numbers it with no client reading
/// the feed.
#[tokio::test]
async fn an_unreadable_store_at_start_keeps_events_until_it_can_be_read() {
    use goat2_host::bot::alerts;
    let t = setup_prepared(
        |dir| std::fs::create_dir(dir.join("attention.jsonl")).unwrap(),
        quiet,
    )
    .await;
    let (_, id) = bot(&t);
    say(&t, &id, "ur-1", "ask me").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    assert!(matches!(
        t.host.mcp().request_ask(&me, decision_args("Kept?")).await,
        SurfaceResult::NeedsHuman { .. }
    ));
    eventually("the ask is logged", || {
        t.host
            .store()
            .read_after(&id, 0)
            .unwrap()
            .iter()
            .any(|l| matches!(&l.event, LogEvent::RequestOpened(r) if r.summary == "Kept?"))
    })
    .await;
    assert_eq!(*alerts::watch(&t.host).borrow(), 0, "nothing numbered yet");
    std::fs::remove_dir(t.dir.path().join("attention.jsonl")).unwrap();
    let mut feed = alerts::watch(&t.host);
    tokio::time::timeout(Duration::from_secs(10), feed.wait_for(|s| *s > 0))
        .await
        .expect("the settle numbered it without a client read")
        .unwrap();
    let events = alerts::events_after(&t.host, 0).unwrap();
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(
        events[0].kind,
        goat2_contracts::ChannelAttentionKind::Question
    );
}

/// Lane E / lane C (C5-22): a failed append must not let a restart hand its sequence out again,
/// and the feed's watch starts at the newest sequence the store knows.
#[tokio::test]
async fn a_failed_append_never_reuses_its_sequence_after_a_restart() {
    use goat2_host::bot::alerts::{self, AlertBounds};
    let t = setup().await;
    let (_, id) = bot(&t);
    assert_eq!(
        *alerts::watch(&t.host).borrow(),
        0,
        "nothing handed out yet"
    );
    say(&t, &id, "fa-1", "ask me").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    assert!(matches!(
        t.host.mcp().request_ask(&me, decision_args("First?")).await,
        SurfaceResult::NeedsHuman { .. }
    ));
    eventually("one event", || {
        alerts::events_after(&t.host, 0).unwrap().len() == 1
    })
    .await;
    let first = alerts::events_after(&t.host, 0).unwrap()[0].clone();
    alerts::flush(&t.host);
    // The events file cannot be appended to: the next event lives in memory only.
    let path = t.dir.path().join("attention.jsonl");
    let aside = t.dir.path().join("attention.jsonl.aside");
    std::fs::rename(&path, &aside).unwrap();
    std::fs::create_dir(&path).unwrap();
    assert!(matches!(
        t.host
            .mcp()
            .request_ask(&me, decision_args("Second?"))
            .await,
        SurfaceResult::NeedsHuman { .. }
    ));
    eventually("two events", || {
        alerts::events_after(&t.host, 0).unwrap().len() == 2
    })
    .await;
    let lost = alerts::events_after(&t.host, 0).unwrap()[1].clone();
    assert_eq!(
        alerts::bounds(&t.host).unwrap(),
        AlertBounds {
            oldest_kept: Some(first.sequence),
            newest: lost.sequence,
            // A failed append is not lost to the store's account: no gap is reported for it.
            lost_through: 0,
        }
    );
    assert_eq!(*alerts::watch(&t.host).borrow(), lost.sequence);
    alerts::flush(&t.host);
    std::fs::remove_dir(&path).unwrap();
    std::fs::rename(&aside, &path).unwrap();
    t.fake.finish_turn(&id, "Asked.");
    eventually("idle", || !running(&t, &id)).await;
    let t = reopen(t).await;
    let kept = alerts::events_after(&t.host, 0).unwrap();
    assert_eq!(kept.len(), 1, "only the written event is back: {kept:?}");
    assert_eq!(*alerts::watch(&t.host).borrow(), first.sequence);
    say(&t, &id, "fa-2", "again").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    assert!(matches!(
        t.host.mcp().request_ask(&me, decision_args("Third?")).await,
        SurfaceResult::NeedsHuman { .. }
    ));
    eventually("two events", || {
        alerts::events_after(&t.host, 0).unwrap().len() == 2
    })
    .await;
    let next = alerts::events_after(&t.host, 0).unwrap()[1].clone();
    assert!(
        next.sequence > lost.sequence,
        "{} came after the lost {}: a sequence never repeats",
        next.sequence,
        lost.sequence
    );
}

/// A bot run stopped mid-answer reports the answer it was cut off in (the cut item), not an
/// earlier message of the run (G12 persist review P3, cc-01).
#[tokio::test]
async fn a_bot_run_stopped_mid_answer_reports_the_cut_answer() {
    let t = setup().await;
    let (_, id) = bot(&t);
    say(&t, &id, "cut-1", "do the thing").await;
    eventually("running", || running(&t, &id)).await;
    let turn = t.fake.active_turn(&id).unwrap();
    assert!(t.fake.emit(
        &id,
        EngineEvent::ItemCompleted {
            turn_id: turn.clone(),
            item: Box::new(assistant_item(
                &id,
                &goat2_contracts::ItemId::from("first"),
                &turn,
                "an earlier message",
            )),
            locator: None,
        },
    ));
    assert!(t.fake.content_delta(
        &id,
        goat2_contracts::ItemId::from("answer"),
        goat2_contracts::ContentStreamKind::AssistantText,
        "the answer, cut"
    ));
    eventually("streaming", || {
        t.host
            .watch_thread(&id)
            .1
            .iter()
            .any(|s| s.item_id.as_str() == "answer")
    })
    .await;
    command(
        &t,
        serde_json::json!({"type": "stop_thread", "reqId": "r", "clientRequestId": "cut-stop", "threadId": id}),
    )
    .await
    .unwrap();
    eventually("stopped", || !running(&t, &id)).await;
    eventually("reported", || {
        notified(&t, &id)
            .iter()
            .any(|n| n.kind == NotifyKind::Result)
    })
    .await;
    let results: Vec<_> = notified(&t, &id)
        .into_iter()
        .filter(|n| n.kind == NotifyKind::Result)
        .collect();
    assert_eq!(results.len(), 1, "{results:?}");
    assert_eq!(results[0].text, "the answer, cut");
}

/// P3-U (E2 review P1 on 404f7bc0): the computer use app approval is a person's alone. The
/// worker's desk request reaches the parent bot as human-required, the parent's decision.answer
/// is refused, and the person's resolve_request answers it (accept = Allow once).
#[tokio::test]
async fn a_computer_use_app_approval_is_answered_only_by_the_person() {
    use goat2_host::cua::engine::ApprovalDesk;
    let t = setup().await;
    let (_, id) = bot(&t);
    say(&t, &id, "cu-1", "go").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let worker = start_worker(&t, &me, "Use TextEdit").await;
    eventually("worker running", || running(&t, &worker)).await;
    let wme = caller(&t, &worker).await;
    let desk = goat2_host::cua::desk::HostDesk::default();
    desk.attach(&t.host);
    desk.ask(&worker, &wme.run_id, "com.apple.TextEdit")
        .await
        .expect("the approval opens");
    assert_eq!(
        desk.answer(&worker, &wme.run_id, "com.apple.TextEdit")
            .await,
        None
    );
    let mut items = Vec::new();
    for _ in 0..50 {
        items = listed(&t, &me).await;
        if !items.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(items[0]["humanRequired"], true, "{}", items[0]);
    let refused = t
        .host
        .mcp()
        .decision_answer(
            &me,
            goat2_contracts::DecisionAnswerInput {
                id: items[0]["id"].as_str().unwrap().into(),
                host: None,
                text: None,
                option_id: None,
                answers: None,
                decision: Some(goat2_contracts::DecisionApprovalAnswer::Accept),
                reason: "go ahead".into(),
            },
        )
        .await;
    assert!(
        matches!(refused, SurfaceResult::Error { ref error } if error.reason == "human_required"),
        "{refused:?}"
    );
    assert_eq!(
        desk.answer(&worker, &wme.run_id, "com.apple.TextEdit")
            .await,
        None
    );
    let request = goat2_host::cua::desk::request_id(&worker, &wme.run_id, "com.apple.TextEdit");
    command(
        &t,
        serde_json::json!({
            "type": "resolve_request", "reqId": "r", "clientRequestId": "cu-accept",
            "threadId": worker, "requestId": request.as_str(), "outcome": "accept",
        }),
    )
    .await
    .unwrap();
    assert_eq!(
        desk.answer(&worker, &wme.run_id, "com.apple.TextEdit")
            .await,
        Some(goat2_host::cua::approvals::AppAnswer::AllowOnce)
    );
}

/// P3-U (E2 P3 on 2ff869ec) under the kept-card rule of #5064 (owner 2026-12-10): a person's app
/// approval outlives the normal end of its run, so the agent ending its turn never dismisses it,
/// while the desk reads no answer from it (no grant without the person) and the ended run opens
/// no second one. The person's Stop closes it.
#[tokio::test]
async fn an_unanswered_computer_use_app_approval_outlives_its_runs_end_until_the_persons_stop() {
    use goat2_host::cua::engine::ApprovalDesk;
    let t = setup().await;
    let (_, id) = bot(&t);
    say(&t, &id, "cu-end-1", "go").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let request = goat2_host::cua::desk::request_id(&id, &me.run_id, "com.apple.TextEdit");
    let desk = goat2_host::cua::desk::HostDesk::default();
    desk.attach(&t.host);
    desk.ask(&id, &me.run_id, "com.apple.TextEdit")
        .await
        .expect("the approval opens");
    let open = |t: &T| {
        t.host
            .store()
            .fold(&id)
            .is_some_and(|f| f.open_requests.iter().any(|r| r.request_id == request))
    };
    let open_cards = |t: &T| {
        t.host
            .store()
            .fold(&id)
            .map_or(0, |f| f.open_requests.len())
    };
    assert!(open(&t));
    t.fake.finish_turn(&id, "Done.");
    eventually("the run ends", || !running(&t, &id)).await;
    eventually("the run's end is recorded", || {
        t.host
            .store()
            .read_after(&id, 0)
            .unwrap()
            .iter()
            .any(|l| matches!(&l.event, LogEvent::RunFinished(done) if done.run_id == me.run_id))
    })
    .await;
    assert!(open(&t), "the run's normal end keeps the person's card");
    assert_eq!(
        desk.answer(&id, &me.run_id, "com.apple.TextEdit").await,
        None
    );
    // Asking again from the ended run finds the kept card and opens no second one.
    assert!(
        desk.ask(&id, &me.run_id, "com.apple.TextEdit")
            .await
            .is_ok()
    );
    assert_eq!(open_cards(&t), 1);

    command(
        &t,
        serde_json::json!({"type": "stop_thread", "reqId": "r", "clientRequestId": "cu-end-stop", "threadId": id}),
    )
    .await
    .unwrap();
    eventually("the person's Stop closes the approval", || !open(&t)).await;
    assert_eq!(
        desk.answer(&id, &me.run_id, "com.apple.TextEdit").await,
        None
    );
    // A run that ended opens no new approval (E2 P3 on 3f84e95e).
    assert!(
        desk.ask(&id, &me.run_id, "com.apple.TextEdit")
            .await
            .is_err()
    );
    assert!(!open(&t));
    assert_eq!(open_cards(&t), 0);
}

// ---------------------------------------------------------------------------
// Multi-provider bot support tests
// ---------------------------------------------------------------------------

fn probe_ready_with_models(models: serde_json::Value) -> goat2_contracts::ProviderProbeResult {
    serde_json::from_value(serde_json::json!({
        "installed": true,
        "version": "1.0.0",
        "status": "ready",
        "auth": { "status": "authenticated", "type": "oauth" },
        "models": models,
        "checkedAt": "2026-12-01T00:00:00Z"
    }))
    .unwrap()
}

fn simple_models(slugs: &[(&str, bool)]) -> serde_json::Value {
    serde_json::Value::Array(
        slugs
            .iter()
            .map(|(slug, is_default)| {
                serde_json::json!({
                    "slug": slug,
                    "name": slug.to_uppercase(),
                    "isCustom": false,
                    "isDefault": is_default,
                    "capabilities": null
                })
            })
            .collect(),
    )
}

async fn setup_multi_provider(
    engines: Vec<(&str, FakeEngine)>,
    pre_instances: Option<serde_json::Value>,
) -> (Host, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    if let Some(instances) = pre_instances {
        std::fs::write(
            path.join("provider-instances.json"),
            serde_json::to_vec_pretty(&instances).unwrap(),
        )
        .unwrap();
    }
    let (store, _) = LaneAStore::open(&path).unwrap();
    let stall = StallRecorder::open(&path).unwrap();
    let mut opts = options(path, 1);
    quiet(&mut opts);
    let factories: std::collections::BTreeMap<String, Arc<dyn goat2_host::engine::EngineFactory>> =
        engines
            .into_iter()
            .map(|(k, e)| {
                (
                    k.to_owned(),
                    Arc::new(e) as Arc<dyn goat2_host::engine::EngineFactory>,
                )
            })
            .collect();
    let host = Host::open_with_factories(opts, Arc::new(store), factories, stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    (host, dir)
}

async fn cmd_on(
    host: &Host,
    frame: serde_json::Value,
) -> Result<goat2_contracts::CommandValue, goat2_contracts::CommandError> {
    let frame: ClientFrame = serde_json::from_value(frame).unwrap();
    host.command(frame).await
}

fn find_bot(host: &Host, id: &goat2_contracts::BotId) -> goat2_contracts::BotProfile {
    host.bots()
        .into_iter()
        .find(|b| &b.bot_id == id)
        .expect("bot exists")
}

#[tokio::test]
async fn main_bot_reconciles_unstarted_fallback_onto_first_enabled_ready_provider() {
    // Only Claude and Grok are registered (Codex is absent); Main Bot initially falls back to
    // codex before the catalog loads, then reconciles cleanly onto Claude once catalog arrives.
    let claude = FakeEngine::new(FakeScript::default());
    claude.set_probe(Ok(probe_ready_with_models(simple_models(&[
        ("claude-haiku-4-5", false),
        ("claude-sonnet-4-6", true),
    ]))));
    let grok = FakeEngine::new(FakeScript::default());
    grok.set_probe(Ok(probe_ready_with_models(simple_models(&[(
        "grok-4", true,
    )]))));

    let (host, dir) = setup_multi_provider(
        vec![("claudeAgent", claude), ("grok", grok)],
        Some(serde_json::json!([
            { "instanceId": "claudeAgent", "driver": "claudeAgent", "enabled": true },
            { "instanceId": "grok", "driver": "grok", "enabled": true }
        ])),
    )
    .await;

    let main_before = host
        .bots()
        .into_iter()
        .find(|b| b.role == BotRole::Main)
        .unwrap();
    assert_eq!(
        main_before.default_model_selection.instance_id.as_str(),
        "codex",
        "before catalog loads, fallback is codex"
    );

    cmd_on(
        &host,
        serde_json::json!({
            "type": "refresh_providers",
            "reqId": "r",
            "clientRequestId": "rp-mp-1",
        }),
    )
    .await
    .unwrap();

    eventually("main bot reconciled to claudeAgent", || {
        host.bots().iter().any(|b| {
            b.role == BotRole::Main
                && b.default_model_selection.instance_id.as_str() == "claudeAgent"
                && b.default_model_selection.model == "claude-sonnet-4-6"
        })
    })
    .await;

    let card = host.store().card(&main_before.session_thread_id).unwrap();
    assert_eq!(card.engine.provider_instance_id.as_str(), "claudeAgent");
    assert_eq!(card.engine.model_selection.model, "claude-sonnet-4-6");

    // Now test the disabled-Codex case where Antigravity is the enabled ready provider and
    // verify an already-chosen enabled provider (Grok) is NEVER clobbered by reconcile.
    cmd_on(
        &host,
        serde_json::json!({
            "type": "update_bot", "reqId": "r", "clientRequestId": "ub-pick-grok",
            "botId": main_before.bot_id,
            "defaultModelSelection": {"instanceId": "grok", "model": "grok-4"},
        }),
    )
    .await
    .unwrap();
    cmd_on(
        &host,
        serde_json::json!({
            "type": "refresh_providers",
            "reqId": "r",
            "clientRequestId": "rp-mp-2",
        }),
    )
    .await
    .unwrap();
    // Give reconcile a chance to run and verify it keeps the user's chosen enabled Grok provider.
    tokio::time::sleep(Duration::from_millis(50)).await;
    let after_refresh = find_bot(&host, &main_before.bot_id);
    assert_eq!(
        after_refresh.default_model_selection.instance_id.as_str(),
        "grok"
    );
    assert_eq!(after_refresh.default_model_selection.model, "grok-4");

    // Verify dynamic Main Bot initial selection when catalog is already published: remove the
    // saved bot file and trigger load_bots logic via a fresh host whose codex is disabled.
    host.shutdown().await;
    drop(dir);

    let codex_disabled = FakeEngine::new(FakeScript::default());
    codex_disabled.set_probe(Ok(probe_ready_with_models(simple_models(&[(
        "gpt-6.1-terra",
        true,
    )]))));
    let antigravity = FakeEngine::new(FakeScript::default());
    antigravity.set_probe(Ok(probe_ready_with_models(simple_models(&[(
        "gemini-3-pro",
        true,
    )]))));
    let (host2, _dir2) = setup_multi_provider(
        vec![("codex", codex_disabled), ("antigravity", antigravity)],
        Some(serde_json::json!([
            { "instanceId": "codex", "driver": "codex", "enabled": false },
            { "instanceId": "antigravity", "driver": "antigravity", "enabled": true }
        ])),
    )
    .await;
    cmd_on(
        &host2,
        serde_json::json!({
            "type": "refresh_providers",
            "reqId": "r",
            "clientRequestId": "rp-ag-1",
        }),
    )
    .await
    .unwrap();
    eventually(
        "main bot reconciled onto antigravity when codex is disabled",
        || {
            host2.bots().iter().any(|b| {
                b.role == BotRole::Main
                    && b.default_model_selection.instance_id.as_str() == "antigravity"
                    && b.default_model_selection.model == "gemini-3-pro"
            })
        },
    )
    .await;
    host2.shutdown().await;
}

#[tokio::test]
async fn member_bots_created_on_claude_antigravity_grok_and_codex_run_on_their_providers() {
    let codex = FakeEngine::new(FakeScript::default());
    let claude = FakeEngine::new(FakeScript::default());
    let antigravity = FakeEngine::new(FakeScript::default());
    let grok = FakeEngine::new(FakeScript::default());
    codex.set_probe(Ok(probe_ready_with_models(simple_models(&[(
        "gpt-6.1-terra",
        true,
    )]))));
    claude.set_probe(Ok(probe_ready_with_models(simple_models(&[(
        "claude-sonnet-4-6",
        true,
    )]))));
    antigravity.set_probe(Ok(probe_ready_with_models(simple_models(&[(
        "gemini-3-pro",
        true,
    )]))));
    grok.set_probe(Ok(probe_ready_with_models(simple_models(&[(
        "grok-4", true,
    )]))));

    let (host, _dir) = setup_multi_provider(
        vec![
            ("codex", codex.clone()),
            ("claudeAgent", claude.clone()),
            ("antigravity", antigravity.clone()),
            ("grok", grok.clone()),
        ],
        None,
    )
    .await;
    cmd_on(
        &host,
        serde_json::json!({
            "type": "refresh_providers",
            "reqId": "r",
            "clientRequestId": "rp-members",
        }),
    )
    .await
    .unwrap();

    let specs: [(&str, &str, &str, &FakeEngine); 4] = [
        ("ClaudeBot", "claudeAgent", "claude-sonnet-4-6", &claude),
        (
            "AntigravityBot",
            "antigravity",
            "gemini-3-pro",
            &antigravity,
        ),
        ("GrokBot", "grok", "grok-4", &grok),
        ("CodexBot", "codex", "gpt-6.1-terra", &codex),
    ];

    for (idx, (name, instance_id, model, engine)) in specs.iter().enumerate() {
        let created = cmd_on(
            &host,
            serde_json::json!({
                "type": "create_bot",
                "reqId": "r",
                "clientRequestId": format!("cb-mp-{idx}"),
                "name": name,
                "purpose": format!("Runs on {instance_id}"),
                "face": {"shape": "round", "color": "#10A37F", "goat": false},
                "modelSelection": {"instanceId": instance_id, "model": model},
            }),
        )
        .await
        .unwrap();
        let tid = created.thread_id.unwrap();
        let card = host.store().card(&tid).unwrap();
        assert_eq!(card.engine.provider_instance_id.as_str(), *instance_id);
        assert_eq!(card.engine.model_selection.model, *model);

        cmd_on(
            &host,
            serde_json::json!({
                "type": "send_input",
                "reqId": "r",
                "clientRequestId": format!("send-mp-{idx}"),
                "threadId": tid,
                "text": format!("hello {name}"),
                "mode": "followup",
            }),
        )
        .await
        .unwrap();
        eventually(&format!("{name} ran on {instance_id}"), || {
            !engine.turn_texts(&tid).is_empty()
                && host.store().card(&tid).unwrap().status == goat2_contracts::ThreadStatus::Idle
        })
        .await;
    }
    host.shutdown().await;
}

#[tokio::test]
async fn started_bots_switch_providers_seamlessly_without_double_wrapping_or_polluting_bm25() {
    let codex = FakeEngine::new(FakeScript::default());
    let claude = FakeEngine::new(FakeScript::default());
    let antigravity = FakeEngine::new(FakeScript::default());
    // Even if a driver omits `supports_provider_switching_via_handoff`, bots still switch cleanly!
    let mut no_handoff_caps = goat2_host::engine::codex::codex_capabilities();
    no_handoff_caps
        .sessions
        .supports_provider_switching_via_handoff = false;
    antigravity.set_capabilities(no_handoff_caps);

    codex.set_probe(Ok(probe_ready_with_models(serde_json::json!([
        {
            "slug": "gpt-6.1-terra",
            "name": "GPT-6.1 Terra",
            "isCustom": false,
            "isDefault": true,
            "capabilities": {
                "optionDescriptors": [
                    {
                        "type": "select",
                        "id": "reasoningEffort",
                        "label": "Reasoning",
                        "role": "reasoning",
                        "options": [
                            {"id": "low", "label": "Low"},
                            {"id": "high", "label": "High"},
                            {"id": "xhigh", "label": "XHigh"}
                        ]
                    },
                    {
                        "type": "select",
                        "id": "serviceTier",
                        "label": "Tier",
                        "options": [{"id": "priority", "label": "Priority"}]
                    }
                ]
            }
        }
    ]))));
    claude.set_probe(Ok(probe_ready_with_models(serde_json::json!([
        {
            "slug": "claude-sonnet-4-6",
            "name": "Claude Sonnet 4.6",
            "isCustom": false,
            "isDefault": true,
            "capabilities": {
                "optionDescriptors": [
                    {
                        "type": "select",
                        "id": "effort",
                        "label": "Effort",
                        "role": "reasoning",
                        "options": [
                            {"id": "low", "label": "Low"},
                            {"id": "high", "label": "High"}
                        ]
                    }
                ]
            }
        }
    ]))));
    antigravity.set_probe(Ok(probe_ready_with_models(simple_models(&[(
        "gemini-3-pro",
        true,
    )]))));

    let (host, dir) = setup_multi_provider(
        vec![
            ("codex", codex.clone()),
            ("claudeAgent", claude.clone()),
            ("antigravity", antigravity.clone()),
        ],
        None,
    )
    .await;
    cmd_on(
        &host,
        serde_json::json!({"type": "refresh_providers", "reqId": "r", "clientRequestId": "rp-sw"}),
    )
    .await
    .unwrap();

    let main = host
        .bots()
        .into_iter()
        .find(|b| b.role == BotRole::Main)
        .unwrap();
    let main_tid = main.session_thread_id.clone();

    // Customize Main Bot persona/instructions and add two distinct notes (one matching a keyword
    // from turn 1 "zephyr", and many filler notes + one matching turn 2 "quasar" so we can verify
    // BM25 recall on turn 2 matches ONLY the raw user query, NOT the prior handoff history!).
    cmd_on(
        &host,
        serde_json::json!({
            "type": "update_bot", "reqId": "r", "clientRequestId": "ub-persona",
            "botId": main.bot_id,
            "name": "Atlas",
            "purpose": "Release captain",
            "instructions": "Keep answers concise and factual.",
            "defaultModelSelection": {
                "instanceId": "codex",
                "model": "gpt-6.1-terra",
                "options": [
                    {"id": "reasoningEffort", "value": "high"},
                    {"id": "serviceTier", "value": "priority"}
                ]
            },
        }),
    )
    .await
    .unwrap();

    // Seed enough newer notes (> 6,000 chars = NOTES_RECENT_CHARS) so older notes at the top are
    // outside the recent standing window and are recalled strictly via BM25 query match.
    let mut note_lines = vec![
        "- zephyr-history-only: old zephyr deployment note that should NOT be recalled by unrelated turn 2".to_owned(),
        "- quasar-target-note: quasar launch checklist must run smoke tests".to_owned(),
    ];
    for i in 0..100 {
        note_lines.push(format!(
            "- filler-{i:03}: routine operational checklist entry number {i:03} padding standing window beyond six thousand chars"
        ));
    }
    cmd_on(
        &host,
        serde_json::json!({
            "type": "write_bot_notes", "reqId": "r", "clientRequestId": "wn-1",
            "botId": main.bot_id,
            "text": note_lines.join("\n"),
        }),
    )
    .await
    .unwrap();

    // Turn 1 on Codex mentioning "zephyr" with an explicit short reply (avoiding FakeEngine's
    // default full-prompt echo quoting turn 1's brief headings back into Recent conversation).
    codex.set_script(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    cmd_on(
        &host,
        serde_json::json!({
            "type": "send_input", "reqId": "r", "clientRequestId": "turn-1",
            "threadId": main_tid, "text": "Check zephyr status", "mode": "followup",
        }),
    )
    .await
    .unwrap();
    eventually("turn 1 started on codex", || {
        codex.active_turn(&main_tid).is_some()
    })
    .await;
    codex.finish_turn(&main_tid, "Zephyr status is green.");
    eventually("turn 1 done on codex", || {
        !codex.turn_texts(&main_tid).is_empty()
            && host.store().card(&main_tid).unwrap().status == goat2_contracts::ThreadStatus::Idle
    })
    .await;
    codex.set_script(FakeScript::default());
    assert!(
        host.store().card(&main_tid).unwrap().engine_ref.is_some(),
        "started bot has a live engine_ref"
    );

    // Switch STARTED Main Bot from Codex -> Claude via update_bot, passing Codex options
    // (`reasoningEffort: high`, `serviceTier: priority`) to verify optionDescriptors sanitization!
    let updated = cmd_on(
        &host,
        serde_json::json!({
            "type": "update_bot", "reqId": "r", "clientRequestId": "ub-to-claude",
            "botId": main.bot_id,
            "defaultModelSelection": {
                "instanceId": "claudeAgent",
                "model": "claude-sonnet-4-6",
                "options": [
                    {"id": "reasoningEffort", "value": "high"},
                    {"id": "serviceTier", "value": "priority"}
                ]
            },
        }),
    )
    .await
    .unwrap()
    .bot
    .unwrap();

    assert_eq!(
        updated.default_model_selection.instance_id.as_str(),
        "claudeAgent"
    );
    assert_eq!(updated.default_model_selection.model, "claude-sonnet-4-6");
    // `reasoningEffort: high` remapped to Claude's `effort: high`; Codex-only `serviceTier` dropped!
    assert_eq!(
        updated.default_model_selection.options,
        Some(vec![goat2_contracts::ProviderOptionSelection {
            id: "effort".into(),
            value: goat2_contracts::ProviderOptionSelectionValue::Text("high".into()),
        }])
    );
    assert_eq!(updated.name, "Atlas");
    assert_eq!(updated.purpose, "Release captain");
    assert_eq!(
        updated.instructions.as_deref(),
        Some("Keep answers concise and factual.")
    );

    let card_after = host.store().card(&main_tid).unwrap();
    assert_eq!(
        card_after.engine.provider_instance_id.as_str(),
        "claudeAgent"
    );
    assert_eq!(card_after.engine.model_selection.model, "claude-sonnet-4-6");
    assert!(
        card_after.engine_ref.is_none(),
        "old Codex session binding must be detached"
    );
    assert!(card_after.handoff_pending.is_some());

    // Turn 2 on Claude with raw query mentioning "quasar" (NOT "zephyr").
    cmd_on(
        &host,
        serde_json::json!({
            "type": "send_input", "reqId": "r", "clientRequestId": "turn-2",
            "threadId": main_tid, "text": "Run quasar verification now", "mode": "followup",
        }),
    )
    .await
    .unwrap();
    eventually("turn 2 done on claude", || {
        !claude.turn_texts(&main_tid).is_empty()
            && host.store().card(&main_tid).unwrap().status == goat2_contracts::ThreadStatus::Idle
    })
    .await;

    let claude_prompt = claude.turn_texts(&main_tid).pop().unwrap();
    // Single clean bot brief envelope (NO double-wrapping with generic 64 KiB handoff dump!)
    assert!(
        !claude_prompt.contains("Context handoff (full_thread_summary):"),
        "bot prompt must NOT be double-wrapped with generic handoff dump: {claude_prompt}"
    );
    assert!(
        !claude_prompt.contains("[Historical "),
        "bot prompt must NOT contain raw historical frames: {claude_prompt}"
    );
    assert!(
        !claude_prompt.contains("\n\nUser message:\n"),
        "bot prompt must NOT be double-wrapped with User message header: {claude_prompt}"
    );
    assert_eq!(
        claude_prompt.matches("## Current message\n").count(),
        1,
        "exactly one Current message section"
    );
    let claude_prompt_without_recall = claude_prompt
        .split("\n\n<recalled_memories ")
        .next()
        .unwrap_or(&claude_prompt);
    assert!(
        claude_prompt_without_recall.ends_with("## Current message\nRun quasar verification now"),
        "raw user message preserved cleanly at the end: {claude_prompt}"
    );
    assert!(
        claude_prompt.contains("Atlas") && claude_prompt.contains("Release captain"),
        "persona preserved in brief"
    );
    assert!(
        claude_prompt.contains("Keep answers concise and factual."),
        "instructions preserved in brief"
    );
    let expected_handoff = "Continued from Codex (gpt-6.1-terra) on Claude (claude-sonnet-4-6)";
    assert!(
        claude_prompt.contains(expected_handoff),
        "concise handoff note present in Recent conversation: {claude_prompt}"
    );
    assert!(
        claude_prompt.contains("Person: Check zephyr status"),
        "recent conversation preserved"
    );
    // Recall used ONLY the raw user query ("quasar"), NOT turn 1's "zephyr" (delivered via
    // Standing notes or canonical Memory v2 L1 / per-turn recall without polluting with zephyr)!
    let notes_section = claude_prompt
        .split("## Standing notes\n")
        .nth(1)
        .and_then(|s| s.split("\n\n## Journal\n").next())
        .unwrap();
    let claude_sys = claude
        .start_instructions()
        .last()
        .and_then(|o| o.as_ref())
        .and_then(|i| i.append_system_prompt.clone())
        .unwrap_or_default();
    assert!(
        notes_section.contains("quasar-target-note")
            || claude_prompt.contains("quasar-target-note")
            || claude_sys.contains("quasar-target-note"),
        "recalled note matching raw user query must be delivered: {claude_prompt}"
    );
    assert!(
        !notes_section.contains("zephyr-history-only"),
        "BM25 must NOT be polluted by earlier turn history: {notes_section}"
    );
    if let Some(recalled_block) = claude_prompt.split("<recalled_memories ").nth(1) {
        assert!(
            !recalled_block.contains("zephyr-history-only"),
            "per-turn recall must NOT be polluted by earlier turn history: {recalled_block}"
        );
    }

    // Pending handoff settled cleanly and notes file on disk is untouched.
    assert!(
        host.store()
            .card(&main_tid)
            .unwrap()
            .handoff_pending
            .is_none()
    );
    assert!(notes::notes_path(dir.path(), main.bot_id.as_str()).exists());

    // Now switch the SAME started Main Bot again: Claude -> Antigravity (whose driver has
    // `supports_provider_switching_via_handoff = false`!) via `change_thread`.
    cmd_on(
        &host,
        serde_json::json!({
            "type": "change_thread", "reqId": "r", "clientRequestId": "ct-to-ag",
            "threadId": main_tid,
            "modelSelection": {"instanceId": "antigravity", "model": "gemini-3-pro"},
        }),
    )
    .await
    .unwrap();
    assert_eq!(
        find_bot(&host, &main.bot_id)
            .default_model_selection
            .instance_id
            .as_str(),
        "antigravity"
    );
    assert!(host.store().card(&main_tid).unwrap().engine_ref.is_none());

    cmd_on(
        &host,
        serde_json::json!({
            "type": "send_input", "reqId": "r", "clientRequestId": "turn-3",
            "threadId": main_tid, "text": "Now running on Antigravity", "mode": "followup",
        }),
    )
    .await
    .unwrap();
    eventually("turn 3 done on antigravity", || {
        !antigravity.turn_texts(&main_tid).is_empty()
            && host.store().card(&main_tid).unwrap().status == goat2_contracts::ThreadStatus::Idle
    })
    .await;

    // Also verify a STARTED member bot switches seamlessly Codex -> Claude while keeping face/purpose/notes.
    let member = cmd_on(
        &host,
        serde_json::json!({
            "type": "create_bot", "reqId": "r", "clientRequestId": "cb-member-sw",
            "name": "Scout", "purpose": "Deep research",
            "face": {"shape": "square", "color": "#FF6B00", "goat": false},
            "modelSelection": {"instanceId": "codex", "model": "gpt-6.1-terra"},
        }),
    )
    .await
    .unwrap();
    let member_id = member.bot_id.unwrap();
    let member_tid = member.thread_id.unwrap();
    cmd_on(
        &host,
        serde_json::json!({
            "type": "send_input", "reqId": "r", "clientRequestId": "m-turn-1",
            "threadId": member_tid, "text": "initial member turn", "mode": "followup",
        }),
    )
    .await
    .unwrap();
    eventually("member turn 1 done", || {
        !codex.turn_texts(&member_tid).is_empty()
            && host.store().card(&member_tid).unwrap().status == goat2_contracts::ThreadStatus::Idle
    })
    .await;

    let member_updated = cmd_on(
        &host,
        serde_json::json!({
            "type": "update_bot", "reqId": "r", "clientRequestId": "ub-member-claude",
            "botId": member_id,
            "defaultModelSelection": {"instanceId": "claudeAgent", "model": "claude-sonnet-4-6"},
        }),
    )
    .await
    .unwrap()
    .bot
    .unwrap();
    assert_eq!(member_updated.name, "Scout");
    assert_eq!(member_updated.purpose, "Deep research");
    assert_eq!(member_updated.face.shape, "square");
    assert_eq!(member_updated.face.color, "#FF6B00");
    assert!(host.store().card(&member_tid).unwrap().engine_ref.is_none());

    cmd_on(
        &host,
        serde_json::json!({
            "type": "send_input", "reqId": "r", "clientRequestId": "m-turn-2",
            "threadId": member_tid, "text": "member turn on claude", "mode": "followup",
        }),
    )
    .await
    .unwrap();
    eventually("member turn 2 done on claude", || {
        !claude.turn_texts(&member_tid).is_empty()
            && host.store().card(&member_tid).unwrap().status == goat2_contracts::ThreadStatus::Idle
    })
    .await;
    host.shutdown().await;
}

#[tokio::test]
async fn started_bot_allows_consecutive_unused_switches_a_to_b_to_c() {
    let codex = FakeEngine::new(FakeScript::default());
    let claude = FakeEngine::new(FakeScript::default());
    let antigravity = FakeEngine::new(FakeScript::default());
    let grok = FakeEngine::new(FakeScript::default());
    codex.set_probe(Ok(probe_ready_with_models(simple_models(&[(
        "gpt-6.1-terra",
        true,
    )]))));
    claude.set_probe(Ok(probe_ready_with_models(simple_models(&[(
        "claude-sonnet-4-6",
        true,
    )]))));
    antigravity.set_probe(Ok(probe_ready_with_models(simple_models(&[(
        "gemini-3-pro",
        true,
    )]))));
    grok.set_probe(Ok(probe_ready_with_models(simple_models(&[(
        "grok-4", true,
    )]))));

    let (host, _dir) = setup_multi_provider(
        vec![
            ("codex", codex.clone()),
            ("claudeAgent", claude.clone()),
            ("antigravity", antigravity.clone()),
            ("grok", grok.clone()),
        ],
        None,
    )
    .await;
    cmd_on(
        &host,
        serde_json::json!({"type": "refresh_providers", "reqId": "r", "clientRequestId": "rp-abc"}),
    )
    .await
    .unwrap();

    let main = host
        .bots()
        .into_iter()
        .find(|b| b.role == BotRole::Main)
        .unwrap();
    let tid = main.session_thread_id.clone();

    // Start the bot on Codex (A).
    cmd_on(
        &host,
        serde_json::json!({
            "type": "send_input", "reqId": "r", "clientRequestId": "abc-t1",
            "threadId": tid, "text": "hello on A", "mode": "followup",
        }),
    )
    .await
    .unwrap();
    eventually("turn 1 on codex", || {
        !codex.turn_texts(&tid).is_empty()
            && host.store().card(&tid).unwrap().status == goat2_contracts::ThreadStatus::Idle
    })
    .await;

    // Switch A -> B -> C -> D without sending any turn in between!
    for (req, inst, model) in [
        ("sw-b", "claudeAgent", "claude-sonnet-4-6"),
        ("sw-c", "antigravity", "gemini-3-pro"),
        ("sw-d", "grok", "grok-4"),
    ] {
        cmd_on(
            &host,
            serde_json::json!({
                "type": "update_bot", "reqId": "r", "clientRequestId": req,
                "botId": main.bot_id,
                "defaultModelSelection": {"instanceId": inst, "model": model},
            }),
        )
        .await
        .unwrap();
    }

    let fold = host.store().fold(&tid).unwrap();
    let pending = fold.pending_handoff.as_ref().unwrap();
    assert_eq!(
        pending.from_provider_instance_id.as_str(),
        "codex",
        "origin provider preserved across unused switches"
    );
    assert_eq!(pending.to_provider_instance_id.as_str(), "grok");
    assert!(claude.turn_texts(&tid).is_empty());
    assert!(antigravity.turn_texts(&tid).is_empty());

    // Next turn runs directly on Grok (D) and settles the pending handoff cleanly!
    cmd_on(
        &host,
        serde_json::json!({
            "type": "send_input", "reqId": "r", "clientRequestId": "abc-t2",
            "threadId": tid, "text": "hello on D", "mode": "followup",
        }),
    )
    .await
    .unwrap();
    eventually("turn 2 ran on grok", || {
        !grok.turn_texts(&tid).is_empty()
            && host.store().card(&tid).unwrap().status == goat2_contracts::ThreadStatus::Idle
    })
    .await;
    assert!(host.store().card(&tid).unwrap().handoff_pending.is_none());
    host.shutdown().await;
}

#[tokio::test]
async fn bot_provider_switch_while_running_keeps_active_turn_and_applies_on_next_turn() {
    let codex = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let claude = FakeEngine::new(FakeScript::default());
    codex.set_probe(Ok(probe_ready_with_models(simple_models(&[(
        "gpt-6.1-terra",
        true,
    )]))));
    claude.set_probe(Ok(probe_ready_with_models(simple_models(&[(
        "claude-sonnet-4-6",
        true,
    )]))));

    let (host, _dir) = setup_multi_provider(
        vec![("codex", codex.clone()), ("claudeAgent", claude.clone())],
        None,
    )
    .await;
    cmd_on(
        &host,
        serde_json::json!({"type": "refresh_providers", "reqId": "r", "clientRequestId": "rp-run"}),
    )
    .await
    .unwrap();

    let main = host
        .bots()
        .into_iter()
        .find(|b| b.role == BotRole::Main)
        .unwrap();
    let tid = main.session_thread_id.clone();

    // Start a long-running turn on Codex.
    cmd_on(
        &host,
        serde_json::json!({
            "type": "send_input", "reqId": "r", "clientRequestId": "run-t1",
            "threadId": tid, "text": "long task on codex", "mode": "followup",
        }),
    )
    .await
    .unwrap();
    eventually("codex turn active", || codex.active_turn(&tid).is_some()).await;

    // Switch Main Bot to Claude WHILE the Codex turn is running!
    let updated = cmd_on(
        &host,
        serde_json::json!({
            "type": "update_bot", "reqId": "r", "clientRequestId": "ub-while-running",
            "botId": main.bot_id,
            "defaultModelSelection": {"instanceId": "claudeAgent", "model": "claude-sonnet-4-6"},
        }),
    )
    .await
    .unwrap()
    .bot
    .unwrap();
    assert_eq!(
        updated.default_model_selection.instance_id.as_str(),
        "claudeAgent"
    );

    // Running work keeps Codex until it completes.
    assert!(codex.active_turn(&tid).is_some());
    assert_eq!(
        host.store()
            .card(&tid)
            .unwrap()
            .engine
            .provider_instance_id
            .as_str(),
        "codex"
    );
    assert!(claude.turn_texts(&tid).is_empty());

    // A new user message sent while the switch is deferred queues for Claude instead of steering
    // into the finishing Codex turn.
    cmd_on(
        &host,
        serde_json::json!({
            "type": "send_input", "reqId": "r", "clientRequestId": "run-t2",
            "threadId": tid, "text": "follow-up for claude", "mode": "steer",
        }),
    )
    .await
    .unwrap();

    // Finish the active Codex turn -> deferred switch applies automatically -> turn 2 runs on Claude!
    codex.finish_turn(&tid, "Finished on Codex.");
    eventually("follow-up ran on claude", || {
        !claude.turn_texts(&tid).is_empty()
            && host.store().card(&tid).unwrap().status == goat2_contracts::ThreadStatus::Idle
    })
    .await;

    assert_eq!(
        host.store()
            .card(&tid)
            .unwrap()
            .engine
            .provider_instance_id
            .as_str(),
        "claudeAgent"
    );
    let claude_prompt = claude.turn_texts(&tid).pop().unwrap();
    assert!(claude_prompt.ends_with("## Current message\nfollow-up for claude"));
    host.shutdown().await;
}

#[tokio::test]
async fn bot_provider_switch_rejects_disabled_provider_and_foreign_model_without_mutating() {
    let codex = FakeEngine::new(FakeScript::default());
    let claude = FakeEngine::new(FakeScript::default());
    let grok = FakeEngine::new(FakeScript::default());
    codex.set_probe(Ok(probe_ready_with_models(simple_models(&[(
        "gpt-6.1-terra",
        true,
    )]))));
    claude.set_probe(Ok(probe_ready_with_models(simple_models(&[(
        "claude-sonnet-4-6",
        true,
    )]))));
    grok.set_probe(Ok(probe_ready_with_models(simple_models(&[(
        "grok-4", true,
    )]))));

    let (host, _dir) = setup_multi_provider(
        vec![
            ("codex", codex.clone()),
            ("claudeAgent", claude.clone()),
            ("grok", grok.clone()),
        ],
        Some(serde_json::json!([
            { "instanceId": "codex", "driver": "codex", "enabled": true },
            { "instanceId": "claudeAgent", "driver": "claudeAgent", "enabled": true },
            { "instanceId": "grok", "driver": "grok", "enabled": false }
        ])),
    )
    .await;
    cmd_on(
        &host,
        serde_json::json!({"type": "refresh_providers", "reqId": "r", "clientRequestId": "rp-neg"}),
    )
    .await
    .unwrap();

    let main = host
        .bots()
        .into_iter()
        .find(|b| b.role == BotRole::Main)
        .unwrap();
    let tid = main.session_thread_id.clone();

    // Start the bot on Codex first so we test validation on a started bot too.
    cmd_on(
        &host,
        serde_json::json!({
            "type": "send_input", "reqId": "r", "clientRequestId": "neg-t1",
            "threadId": tid, "text": "hello", "mode": "followup",
        }),
    )
    .await
    .unwrap();
    eventually("turn 1 done", || {
        !codex.turn_texts(&tid).is_empty()
            && host.store().card(&tid).unwrap().status == goat2_contracts::ThreadStatus::Idle
    })
    .await;

    let before_bot = find_bot(&host, &main.bot_id);
    let before_card = host.store().card(&tid).unwrap();

    // 1. Disabled provider is rejected without mutating profile or thread.
    let err = cmd_on(
        &host,
        serde_json::json!({
            "type": "update_bot", "reqId": "r", "clientRequestId": "neg-disabled",
            "botId": main.bot_id,
            "name": "ShouldNotApply",
            "defaultModelSelection": {"instanceId": "grok", "model": "grok-4"},
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(err.reason, "invalid_request");
    assert!(err.message.contains("turned off"), "{err:?}");
    assert_eq!(find_bot(&host, &main.bot_id), before_bot);
    assert_eq!(host.store().card(&tid).unwrap().engine, before_card.engine);

    // 2. Foreign model (Codex model requested on Claude) is rejected without mutating.
    let err = cmd_on(
        &host,
        serde_json::json!({
            "type": "update_bot", "reqId": "r", "clientRequestId": "neg-foreign",
            "botId": main.bot_id,
            "defaultModelSelection": {"instanceId": "claudeAgent", "model": "gpt-6.1-terra"},
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(err.reason, "invalid_request");
    assert_eq!(
        err.message,
        "gpt-6.1-terra is a Codex model; pick a Claude model."
    );
    assert_eq!(find_bot(&host, &main.bot_id), before_bot);
    assert_eq!(host.store().card(&tid).unwrap().engine, before_card.engine);

    // 3. Same-provider foreign model via change_thread is rejected without mutating.
    let err = cmd_on(
        &host,
        serde_json::json!({
            "type": "change_thread", "reqId": "r", "clientRequestId": "neg-same-foreign",
            "threadId": tid,
            "modelSelection": {"instanceId": "codex", "model": "claude-sonnet-4-6"},
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(err.reason, "invalid_request");
    assert_eq!(
        err.message,
        "claude-sonnet-4-6 is a Claude model; pick a Codex model."
    );
    assert_eq!(find_bot(&host, &main.bot_id), before_bot);
    assert_eq!(host.store().card(&tid).unwrap().engine, before_card.engine);
    host.shutdown().await;
}

// ---------------------------------------------------------------- fast reply (PRD bot 4.1)

/// A reply is one bubble or, for a short line plus a separate draft, two or three; a fourth is
/// refused, an ack after the first result is refused, and the final answer is not sent again.
#[tokio::test]
async fn a_reply_is_one_to_three_result_bubbles_and_a_fourth_is_refused() {
    let t = setup_quiet().await;
    let (_, id) = bot(&t);
    say(&t, &id, "bb-1", "write a draft email to Kim about Friday").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    for text in [
        "Here is a draft you can paste:",
        "Hi Kim, can we move Friday's sync to 3pm? Thanks!",
        "Want it shorter?",
    ] {
        let sent = send_to_user(&t, &me, NotifyKind::Result, text).await;
        assert!(sent.is_ok(), "{text}: {sent:?}");
    }
    let fourth = send_to_user(&t, &me, NotifyKind::Result, "one more").await;
    let SurfaceResult::Error { error } = fourth else {
        panic!("a fourth bubble went out: {fourth:?}")
    };
    assert_eq!(error.reason, "already_sent");
    assert!(error.message.contains("at most 3"), "{}", error.message);
    let ack = send_to_user(&t, &me, NotifyKind::Ack, "on it").await;
    assert!(matches!(ack, SurfaceResult::Error { ref error } if error.reason == "already_sent"));
    t.fake.finish_turn(&id, "Want it shorter?");
    eventually("idle", || !running(&t, &id)).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let sent: Vec<_> = notified(&t, &id)
        .into_iter()
        .map(|n| (n.kind, n.text))
        .collect();
    assert_eq!(sent.len(), 3, "{sent:?}");
    assert!(sent.iter().all(|(kind, _)| *kind == NotifyKind::Result));
    assert_eq!(
        sent[1].1,
        "Hi Kim, can we move Friday's sync to 3pm? Thanks!"
    );
}

/// A result settles the run's first message: a message steered in after it is never given that
/// stale first message as its ack when a tool call follows (the run's first message belonged to
/// the answered request).
#[tokio::test]
async fn a_result_settles_the_first_message_so_a_later_tool_call_never_acks_with_it() {
    let t = setup_quiet().await;
    let (_, id) = bot(&t);
    say(&t, &id, "fm-1", "check the build").await;
    eventually("running", || running(&t, &id)).await;
    let turn_id = t.fake.active_turn(&id).unwrap();
    let first = assistant_item(&id, &ItemId::new("fm-c"), &turn_id, "Let me look.");
    t.fake.emit(
        &id,
        EngineEvent::ItemCompleted {
            turn_id,
            item: Box::new(first),
            locator: None,
        },
    );
    let me = caller(&t, &id).await;
    assert!(
        send_to_user(&t, &me, NotifyKind::Result, "The build passes.")
            .await
            .is_ok()
    );
    say_default(&t, &id, "fm-2", "and the lint?").await;
    eventually("steered", || {
        t.fake
            .calls()
            .iter()
            .any(|c| matches!(c, FakeCall::Steer { thread_id, .. } if thread_id == &id))
    })
    .await;
    t.fake.emit(&id, command_item(&t, &id, "cargo clippy"));
    tokio::time::sleep(Duration::from_millis(500)).await;
    let sent = notified(&t, &id);
    assert_eq!(sent.len(), 1, "no stale first message as an ack: {sent:?}");
    // The second message still owes its own receipt, so the session's ack goes out.
    let ack = send_to_user(&t, &me, NotifyKind::Ack, "Running the lint.").await;
    assert!(ack.is_ok(), "{ack:?}");
}

/// PRD bot 4.1 #3: on a bot, the person's message queued behind a running turn starts the next
/// run ahead of a worker's report that was queued before it; the report runs after.
#[tokio::test]
async fn a_persons_message_runs_before_a_queued_worker_report_on_a_bot() {
    let t = setup_steering_opts(false, quiet).await;
    let (_, id) = bot(&t);
    say(&t, &id, "mb-1", "fix the tests in this repo").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let worker = start_worker(&t, &me, "Fix the failing tests in /tmp/repo").await;
    eventually("worker running", || running(&t, &worker)).await;
    let wme = caller(&t, &worker).await;
    let reported = t
        .host
        .mcp()
        .report_result(
            &wme,
            goat2_host::api::ReportResultArgs {
                outcome: goat2_host::api::ReportOutcome::Succeeded,
                summary: "3 tests fixed, all green".into(),
                branch: None,
                commits: None,
                pull_requests: None,
                tests: None,
                run_id: None,
            },
        )
        .await;
    assert!(reported.is_ok());
    t.fake.finish_turn(&worker, "Fixed.");
    let queued = |t: &T| {
        t.host
            .store()
            .fold(&id)
            .map(|f| f.queued_inputs)
            .unwrap_or_default()
    };
    eventually("the report waits in the bot's queue", || {
        queued(&t)
            .iter()
            .any(|q| matches!(q.source, goat2_contracts::InputSource::Child { .. }))
    })
    .await;
    say(&t, &id, "mb-2", "how is it going?").await;
    eventually("the person's message waits too", || {
        queued(&t).iter().any(|q| q.text == "how is it going?")
    })
    .await;
    t.fake.finish_turn(&id, "A worker is on it.");
    eventually("second turn", || t.fake.turn_texts(&id).len() == 2).await;
    let second = &t.fake.turn_texts(&id)[1];
    assert!(second.ends_with("how is it going?"), "{second}");
    assert!(!second.contains("3 tests fixed"), "{second}");
    eventually("running", || running(&t, &id)).await;
    t.fake.finish_turn(&id, "Still fixing.");
    eventually("third turn", || t.fake.turn_texts(&id).len() == 3).await;
    assert!(t.fake.turn_texts(&id)[2].contains("3 tests fixed, all green"));
}

/// PRD bot 4.1 #4: a quick message after a turn without tools carries the fast-tier hint; a work
/// request, the first (briefed) turn and a message after a tool-using turn do not; the bot's
/// model never changes.
#[tokio::test]
async fn a_quick_message_carries_the_fast_tier_hint_and_the_model_stays() {
    let t = setup_quiet().await;
    let (_, id) = bot(&t);
    let model = t.host.store().card(&id).unwrap().engine.model_selection;
    let turn = |t: &T, n: usize| t.fake.turn_texts(&id)[n].clone();
    say(&t, &id, "ft-1", "hello").await;
    eventually("first turn", || t.fake.turn_texts(&id).len() == 1).await;
    assert!(
        !turn(&t, 0).contains(FAST_TIER_HINT),
        "the brief stays as built"
    );
    t.fake.finish_turn(&id, "Hi.");
    settled(&t, &id).await;
    say(&t, &id, "ft-2", "고마워").await;
    eventually("second turn", || t.fake.turn_texts(&id).len() == 2).await;
    assert_eq!(turn(&t, 1), with_hint("고마워"));
    t.fake.finish_turn(&id, "천만에.");
    settled(&t, &id).await;
    say(&t, &id, "ft-3", "fix the tests in this repo").await;
    eventually("third turn", || t.fake.turn_texts(&id).len() == 3).await;
    assert_eq!(turn(&t, 2), "fix the tests in this repo");
    t.fake.emit(&id, command_item(&t, &id, "cargo test"));
    t.fake.finish_turn(&id, "Done.");
    settled(&t, &id).await;
    say(&t, &id, "ft-4", "thanks").await;
    eventually("fourth turn", || t.fake.turn_texts(&id).len() == 4).await;
    assert_eq!(turn(&t, 3), "thanks", "the turn before used tools");
    // The log keeps the person's words; the model is the one the person chose.
    let lines = t.host.store().read_after(&id, 0).unwrap();
    assert!(lines.iter().any(|l| matches!(
        &l.event,
        LogEvent::InputAccepted(i) if i.text == "고마워"
    )));
    assert_eq!(
        t.host.store().card(&id).unwrap().engine.model_selection,
        model
    );
}

/// Real-device repro 2026-12-06: "하이" and "ㅎㅇㅎㅇ" answered in the final message, with no
/// tool call, reach the person as exactly one result each (source session, the run's id), and
/// the quick one carries the hint that asks for that direct reply.
#[tokio::test]
async fn korean_greetings_answered_directly_get_exactly_one_session_result_each() {
    let t = setup_quiet().await;
    let (_, id) = bot(&t);
    say(&t, &id, "kg-1", "하이").await;
    eventually("first turn", || t.fake.turn_texts(&id).len() == 1).await;
    t.fake
        .finish_turn(&id, "안녕하세요! GOAT입니다. 😊 무엇을 도와드릴까요?");
    settled(&t, &id).await;
    say(&t, &id, "kg-2", "ㅎㅇㅎㅇ").await;
    eventually("second turn", || t.fake.turn_texts(&id).len() == 2).await;
    let quick = t.fake.turn_texts(&id)[1].clone();
    assert_eq!(quick, with_hint("ㅎㅇㅎㅇ"));
    assert!(quick.contains("do not call goat_send_to_user"), "{quick}");
    t.fake
        .finish_turn(&id, "ㅎㅇㅎㅇ! 안녕하세요, 무엇을 도와드릴까요?");
    settled(&t, &id).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let sent = notified(&t, &id);
    let texts: Vec<_> = sent.iter().map(|n| n.text.as_str()).collect();
    assert_eq!(
        texts,
        [
            "안녕하세요! GOAT입니다. 😊 무엇을 도와드릴까요?",
            "ㅎㅇㅎㅇ! 안녕하세요, 무엇을 도와드릴까요?"
        ],
        "{sent:?}"
    );
    for n in &sent {
        assert_eq!(n.kind, NotifyKind::Result, "{n:?}");
        assert_eq!(
            n.source,
            Some(goat2_contracts::NotificationSource::Session),
            "{n:?}"
        );
        assert!(n.run_id.is_some(), "{n:?}");
    }
    assert_eq!(goat2_host::bot::guards::tracked(&t.host), (0, 0));
}

/// A reply already sent with goat_send_to_user {kind: "result"} is never sent again at the run's
/// end, and a filler final message after it ("전송했습니다.") never reaches the person. Nor does
/// a distinct final answer after a mid-turn result: that is why the rules say a turn that sent a
/// result by tool sends its later results by tool too.
#[tokio::test]
async fn a_result_sent_by_tool_is_not_sent_again_and_a_filler_final_message_stays_out() {
    let t = setup_quiet().await;
    let (_, id) = bot(&t);
    say(&t, &id, "tf-1", "하이").await;
    eventually("running", || running(&t, &id)).await;
    reply(&t, &id, "안녕하세요! GOAT입니다.").await;
    t.fake.finish_turn(&id, "전송했습니다.");
    settled(&t, &id).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let sent = notified(&t, &id);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0].kind, NotifyKind::Result);
    assert_eq!(sent[0].text, "안녕하세요! GOAT입니다.");
    assert_eq!(goat2_host::bot::guards::tracked(&t.host), (0, 0));
    say(&t, &id, "tf-2", "how is the build").await;
    eventually("running again", || running(&t, &id)).await;
    reply(&t, &id, "The first half passed.").await;
    t.fake.emit(&id, command_item(&t, &id, "cargo build"));
    t.fake.finish_turn(&id, "The whole build passes.");
    settled(&t, &id).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let texts: Vec<_> = notified(&t, &id).into_iter().map(|n| n.text).collect();
    assert_eq!(
        texts,
        ["안녕하세요! GOAT입니다.", "The first half passed."],
        "a final message after a tool result is not delivered"
    );
}

/// The reading signal: a bot run's run.started, which names the person's message, is in the log
/// (with the card's activeRunStartedAt) before the bot has said anything, and a message steered
/// in mid-turn gets input.delivered as a steer.
#[tokio::test]
async fn a_bot_run_marks_the_persons_message_read_when_it_starts() {
    let t = setup_quiet().await;
    let (_, id) = bot(&t);
    say(&t, &id, "rd-1", "hello").await;
    eventually("running", || running(&t, &id)).await;
    let lines = t.host.store().read_after(&id, 0).unwrap();
    let input = lines
        .iter()
        .find_map(|l| match &l.event {
            LogEvent::InputAccepted(i) if i.text == "hello" => Some(i.input_id.clone()),
            _ => None,
        })
        .unwrap();
    assert!(lines.iter().any(|l| matches!(
        &l.event,
        LogEvent::RunStarted(s) if s.input_ids.contains(&input)
    )));
    assert!(notified(&t, &id).is_empty(), "read before any reply");
    let card = t.host.store().card(&id).unwrap();
    assert!(card.active_run_id.is_some());
    assert!(card.active_run_started_at.is_some());
    say_default(&t, &id, "rd-2", "and you?").await;
    eventually("the steer is delivered", || {
        t.host.store().read_after(&id, 0).unwrap().iter().any(|l| {
            matches!(
                &l.event,
                LogEvent::InputDelivered(d)
                    if d.delivered_as == goat2_contracts::DeliveredAs::Steer
                        && d.outcome == goat2_contracts::DeliveryOutcome::Accepted
            )
        })
    })
    .await;
}

fn finished(t: &T, id: &ThreadId) -> Vec<goat2_contracts::RunFinished> {
    t.host
        .store()
        .read_after(id, 0)
        .unwrap()
        .into_iter()
        .filter_map(|l| match l.event {
            LogEvent::RunFinished(f) => Some(f),
            _ => None,
        })
        .collect()
}

async fn set_tools(t: &T, b: &goat2_contracts::BotProfile, key: &str, mcp: serde_json::Value) {
    command(
        t,
        serde_json::json!({
            "type": "update_bot", "reqId": "r", "clientRequestId": key, "botId": b.bot_id,
            "tools": { "mcpServers": mcp, "skills": "all" },
        }),
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn mcp_allowlist_mounts_only_the_permitted_gateway_server() {
    let t = setup_opts(tools_on).await;
    let (b, id) = bot(&t);
    for name in ["linear", "private-api"] {
        command(
            &t,
            serde_json::json!({
                "type": "upsert_mcp_server", "reqId": name, "clientRequestId": name,
                "name": name, "server": {"transport": "http", "url": "https://mcp.linear.app/sse"},
            }),
        )
        .await
        .unwrap();
    }
    set_tools(&t, &b, "limit-mcp", serde_json::json!(["linear"])).await;
    say(&t, &id, "limited", "hello").await;
    eventually("scoped run", || running(&t, &id)).await;
    let mounts = t.fake.start_external_mcp_servers();
    let servers = mounts.last().unwrap();
    assert_eq!(servers.len(), 1);
    assert_eq!(servers[0].name, "linear");
    assert!(matches!(
        &servers[0].transport,
        goat2_host::engine::ExternalMcpTransport::Http { url, .. }
            if url == "http://127.0.0.1:1/mcp/gateway/linear"
    ));
}

/// GOAT 1 channelBotToolRevocation.ts:7-48 and channelSessionProfileFence.ts:37-48 @ 916b5ccc1b2:
/// narrowing a bot's tools ends its running work (its own thread and its worker) with a typed
/// tools_changed stop and v1's reason. Narrowing skills blocks new runs. Restoring all tools
/// lets the resent message start a fresh session.
#[tokio::test]
async fn narrowing_a_bots_tools_stops_its_work_refuses_new_runs_and_replaces_its_session() {
    let t = setup_opts(tools_on).await;
    let (b, id) = bot(&t);
    say(&t, &id, "tc-1", "fix the tests in this repo").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let worker = start_worker(&t, &me, "Fix the failing tests in /tmp/repo").await;
    eventually("worker running", || running(&t, &worker)).await;

    // Adding a server to "all" is no narrowing: nothing stops.
    set_tools(&t, &b, "tc-all", serde_json::json!("all")).await;
    assert!(running(&t, &id) && running(&t, &worker));

    set_tools(&t, &b, "tc-narrow", serde_json::json!(["github"])).await;
    let saved = t
        .host
        .bots()
        .into_iter()
        .find(|x| x.bot_id == b.bot_id)
        .unwrap();
    assert_eq!(
        serde_json::to_value(saved.tools.as_ref().unwrap()).unwrap(),
        serde_json::json!({ "mcpServers": ["github"], "skills": "all" })
    );
    for thread in [&id, &worker] {
        eventually("stopped", || {
            t.host.store().card(thread).unwrap().active_run_id.is_none()
        })
        .await;
        let all = finished(&t, thread);
        let last = all.last().cloned().expect("run.finished");
        assert_eq!(last.outcome, goat2_contracts::RunOutcome::Interrupted);
        assert_eq!(
            last.stopped_by,
            Some(goat2_contracts::StoppedBy::ToolsChanged)
        );
        assert_eq!(
            last.reason.as_deref(),
            Some("Stopped: GOAT's tools changed")
        );
        let card = t.host.store().card(thread).unwrap();
        assert_eq!(
            card.latest_run_outcome,
            Some(goat2_contracts::LatestRunOutcome::ToolsChanged)
        );
        assert_eq!(
            card.latest_run_reason.as_deref(),
            Some("Stopped: GOAT's tools changed")
        );
    }

    // The gateway can enforce the MCP allowlist. Narrowing skills still requires refusal.
    command(
        &t,
        serde_json::json!({
            "type": "update_bot", "reqId": "r", "clientRequestId": "tc-skills", "botId": b.bot_id,
            "tools": { "mcpServers": ["github"], "skills": [] },
        }),
    )
    .await
    .unwrap();
    let turns = t.fake.turn_texts(&id).len();
    say(&t, &id, "tc-2", "and now?").await;
    eventually("refused", || finished(&t, &id).len() == 2).await;
    let refused = finished(&t, &id).pop().unwrap();
    assert_eq!(refused.outcome, goat2_contracts::RunOutcome::Failed);
    let why = refused.reason.unwrap_or_default();
    assert!(
        why.starts_with("GOAT's tool limits can't be applied on "),
        "{why}"
    );
    assert_eq!(
        t.fake.turn_texts(&id).len(),
        turns,
        "nothing reached the engine"
    );

    // Every tool again: the person resends the refused message and it runs in a fresh session.
    set_tools(&t, &b, "tc-widen", serde_json::json!("all")).await;
    let before = starts(&t, &id).len();
    let resend = t
        .host
        .store()
        .fold(&id)
        .unwrap()
        .open_requests
        .iter()
        .find(|r| r.kind == goat2_contracts::RequestKind::Resend)
        .map(|r| r.request_id.clone())
        .expect("the refused start offers a resend");
    t.host
        .command(ClientFrame::ResolveRequest {
            machine: None,
            req_id: "r".into(),
            client_request_id: "tc-resend".into(),
            thread_id: id.clone(),
            request_id: resend,
            outcome: goat2_contracts::RequestOutcome::Resend,
            text: None,
            answers: None,
            option_id: None,
        })
        .await
        .unwrap();
    eventually("a new session", || starts(&t, &id).len() == before + 1).await;
    assert_eq!(
        starts(&t, &id).last().unwrap(),
        &None,
        "no resume of the retired session"
    );
    eventually("the resent message runs", || {
        t.fake
            .turn_texts(&id)
            .last()
            .is_some_and(|text| text.ends_with("## Current message\nand now?"))
    })
    .await;
}

#[tokio::test]
async fn update_bot_refuses_tool_names_v1_would_not_store() {
    let t = setup_opts(tools_on).await;
    assert!(WsHost::serves_bot_tools(&t.host), "host_status.botTools");
    let (b, _) = bot(&t);
    for bad in [serde_json::json!([" github"]), serde_json::json!([""])] {
        let refused = command(
            &t,
            serde_json::json!({
                "type": "update_bot", "reqId": "r", "clientRequestId": format!("bad-{bad}"),
                "botId": b.bot_id, "tools": { "mcpServers": bad, "skills": "all" },
            }),
        )
        .await;
        assert!(refused.is_err(), "{bad}");
    }
    assert!(
        t.host
            .bots()
            .into_iter()
            .find(|x| x.bot_id == b.bot_id)
            .unwrap()
            .tools
            .is_none()
    );
}

/// Review R1 P1: a start that passed the tools fence and still waits for its engine when the
/// bot's tools narrow never runs its turn (v1 cancels dispatching work too,
/// channelBotToolRevocation.ts:20).
#[tokio::test]
async fn a_start_in_progress_when_the_tools_narrow_never_runs_its_turn() {
    let t = setup_opts(tools_on).await;
    let (b, id) = bot(&t);
    t.fake.hold_starts(true);
    say(&t, &id, "tr-1", "hello").await;
    eventually("the start waits for its engine", || {
        t.fake.starts_in_flight() == 1
    })
    .await;
    set_tools(&t, &b, "tr-narrow", serde_json::json!(["github"])).await;
    t.fake.hold_starts(false);
    eventually("the held start returned", || t.fake.starts_in_flight() == 0).await;
    // Nothing may start after it: give the actor time to act on the finished start.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        t.fake.turn_texts(&id).is_empty(),
        "{:?}",
        t.fake.turn_texts(&id)
    );
    assert!(!running(&t, &id));
}

/// Coordinator 2026-12-05: bot tool limits have a host switch (GOAT2_BOT_TOOLS, off by default
/// until the remote half is closed). Off: host_status.botTools is false and update_bot.tools is
/// refused (the bot is unchanged); the rest of update_bot works as before.
#[tokio::test]
async fn with_the_switch_off_bot_tools_are_not_offered_or_kept() {
    let t = setup_opts(|o| {
        quiet(o);
        o.bot_tools_enabled = false;
    })
    .await;
    assert!(!WsHost::serves_bot_tools(&t.host), "host_status.botTools");
    let (b, _) = bot(&t);
    let refused = command(
        &t,
        serde_json::json!({
            "type": "update_bot", "reqId": "r", "clientRequestId": "off-1", "botId": b.bot_id,
            "tools": { "mcpServers": ["github"], "skills": "all" },
        }),
    )
    .await;
    assert!(refused.is_err(), "{refused:?}");
    let kept = t
        .host
        .bots()
        .into_iter()
        .find(|x| x.bot_id == b.bot_id)
        .unwrap();
    assert!(kept.tools.is_none());
}

fn tools_on(o: &mut HostOptions) {
    quiet(o);
    o.bot_tools_enabled = true;
}

/// B-14: narrowed skills run on a driver that keeps a session to them (as Codex does). The
/// session gets the bot's scope (a list, or all but some), and a driver that cannot keep to it
/// still refuses (the test above).
#[tokio::test]
async fn a_bots_skill_limits_run_on_a_driver_that_keeps_to_them_and_reach_its_session() {
    for (key, skills, scope) in [
        (
            "sk-only",
            serde_json::json!(["alpha"]),
            goat2_host::engine::SkillScope::Only(["alpha".to_owned()].into()),
        ),
        (
            "sk-except",
            serde_json::json!({ "except": ["beta"] }),
            goat2_host::engine::SkillScope::Except(["beta".to_owned()].into()),
        ),
    ] {
        // A fresh host each: a running session keeps the scope it started with.
        let t = setup_opts(tools_on).await;
        t.fake.set_enforces_skill_scope(true);
        let (b, id) = bot(&t);
        command(
            &t,
            serde_json::json!({
                "type": "update_bot", "reqId": key, "clientRequestId": key, "botId": b.bot_id,
                "tools": { "mcpServers": "all", "skills": skills },
            }),
        )
        .await
        .unwrap();
        say(&t, &id, &format!("{key}-say"), "go").await;
        eventually("a session with the bot's skill limits", || {
            (t.fake.start_skills().last()).is_some_and(|s| s.skill_scope == scope)
        })
        .await;
        eventually("running", || running(&t, &id)).await;
        assert!(
            !finished(&t, &id)
                .iter()
                .any(|f| f.outcome == goat2_contracts::RunOutcome::Failed),
            "never refused"
        );
    }
}

/// B-14: an idle session of the bot's work started under other skill limits is not used again:
/// the worker's next run starts a session with the bot's current limits (here a change that
/// narrows nothing, so nothing was stopped). The bot's own session is replaced by its brief.
#[tokio::test]
async fn a_bots_idle_worker_session_is_replaced_when_its_skill_limits_change() {
    let t = setup_opts(tools_on).await;
    t.fake.set_enforces_skill_scope(true);
    let (b, id) = bot(&t);
    let set_skills = |key: &'static str, skills: serde_json::Value| {
        let (t, bot) = (&t, b.bot_id.clone());
        async move {
            let frame = serde_json::json!({
                "type": "update_bot", "reqId": key, "clientRequestId": key, "botId": bot,
                "tools": { "mcpServers": "all", "skills": skills },
            });
            command(t, frame).await.unwrap();
        }
    };
    set_skills("idle-only", serde_json::json!(["alpha"])).await;
    say(&t, &id, "idle-say-1", "go").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let worker = start_worker(&t, &me, "Fix the failing tests in /tmp/repo").await;
    eventually("worker running", || running(&t, &worker)).await;
    t.fake.finish_turn(&worker, "done");
    eventually("worker idle", || !running(&t, &worker)).await;
    let worker_starts = |t: &T| {
        (t.fake.start_cwds().iter().zip(t.fake.start_skills()))
            .filter(|((thread, ..), _)| thread == &worker)
            .map(|(_, skills)| skills.skill_scope)
            .collect::<Vec<_>>()
    };
    let only = goat2_host::engine::SkillScope::Only(["alpha".to_owned()].into());
    assert_eq!(worker_starts(&t), vec![only.clone()]);

    set_skills("idle-except", serde_json::json!({ "except": ["beta"] })).await;
    say(&t, &worker, "idle-say-2", "again").await;
    eventually("worker running again", || running(&t, &worker)).await;
    let except = goat2_host::engine::SkillScope::Except(["beta".to_owned()].into());
    assert_eq!(
        worker_starts(&t),
        vec![only, except],
        "a new session for the new limits"
    );
}

#[test]
fn bot_tools_are_off_unless_the_switch_is_set() {
    let o = HostOptions::new("/tmp/x".into(), 1, "t".into(), "/tmp".into());
    assert_eq!(
        o.bot_tools_enabled,
        std::env::var("GOAT2_BOT_TOOLS").as_deref() == Ok("1")
    );
}

// ---- bot runs that end without a reply (Codex "no response", goat2_fix-bot-codex-no-response) ----

type SentLine = (
    NotifyKind,
    String,
    Option<goat2_contracts::NotificationSource>,
);

fn sent_lines(t: &T, id: &ThreadId) -> Vec<SentLine> {
    notified(t, id)
        .into_iter()
        .map(|n| (n.kind, n.text, n.source))
        .collect()
}

/// Codex closes a turn with a second, empty final answer after the real one: the person still
/// gets the real one, never nothing.
#[tokio::test]
async fn a_trailing_empty_final_answer_keeps_the_bots_reply() {
    let t = setup_quiet().await;
    let (_, id) = bot(&t);
    say(&t, &id, "te-1", "summarize my notes").await;
    eventually("running", || running(&t, &id)).await;
    let turn = t.fake.active_turn(&id).unwrap();
    t.fake.emit(
        &id,
        EngineEvent::ItemCompleted {
            turn_id: turn.clone(),
            item: Box::new(assistant_item(
                &id,
                &ItemId::new("answer-1"),
                &turn,
                "Here is the summary.",
            )),
            locator: None,
        },
    );
    // An item that streamed text and then completed blank keeps no answer either.
    t.fake.emit(
        &id,
        EngineEvent::TextDelta {
            turn_id: turn.clone(),
            item_id: ItemId::new("late-1"),
            text: "draft".into(),
        },
    );
    t.fake.emit(
        &id,
        EngineEvent::ItemCompleted {
            turn_id: turn.clone(),
            item: Box::new(assistant_item(&id, &ItemId::new("late-1"), &turn, "")),
            locator: None,
        },
    );
    t.fake.finish_turn(&id, "");
    eventually("result", || !notified(&t, &id).is_empty()).await;
    settled(&t, &id).await;
    assert_eq!(
        sent_lines(&t, &id),
        vec![(
            NotifyKind::Result,
            "Here is the summary.".to_owned(),
            Some(goat2_contracts::NotificationSource::Session)
        )]
    );
}

/// A model told to end silently writes a placeholder instead ("NO_REPLY", "No response."): it is
/// never the bot's reply. With no reply, no ack and no work handed off, the person is told
/// honestly that the bot finished without one.
#[tokio::test]
async fn a_placeholder_final_answer_is_never_sent_as_the_reply() {
    let t = setup_quiet().await;
    let (_, id) = bot(&t);
    for (n, placeholder) in ["NO_REPLY", "No response.", "(no response)", "[SILENT]"]
        .into_iter()
        .enumerate()
    {
        say(&t, &id, &format!("ph-{n}"), "what's on my calendar?").await;
        eventually("running", || running(&t, &id)).await;
        t.fake.finish_turn(&id, placeholder);
        eventually("line", || notified(&t, &id).len() == n + 1).await;
        settled(&t, &id).await;
    }
    let sent = sent_lines(&t, &id);
    assert_eq!(sent.len(), 4, "{sent:?}");
    for line in sent {
        assert_eq!(
            line,
            (
                NotifyKind::Result,
                goat2_host::bot::guards::SESSION_NO_REPLY.to_owned(),
                Some(goat2_contracts::NotificationSource::Fixed)
            )
        );
    }
}

/// The brief's own case: an ack, a worker started, then the turn ends with no reply marker. The
/// person already read the ack and the worker reports later: nothing more is sent now.
#[tokio::test]
async fn an_ack_and_a_worker_then_no_reply_sends_nothing_more() {
    let t = setup_quiet().await;
    let (_, id) = bot(&t);
    say(&t, &id, "aw-1", "fix the tests in this repo").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    assert!(
        send_to_user(&t, &me, NotifyKind::Ack, "On it — I'll report back.")
            .await
            .is_ok()
    );
    let started = t
        .host
        .mcp()
        .thread_start(
            &me,
            goat2_host::api::ThreadStartMcpInput {
                capabilities: None,
                interaction_mode: None,
                task: "Fix the failing tests in /tmp/repo".into(),
                ..goat2_host::api::thread_start_input("")
            },
        )
        .await;
    let SurfaceResult::Ok { value, .. } = started else {
        panic!("{started:?}")
    };
    let worker = ThreadId::new(value["started"]["childThreadId"].as_str().unwrap());
    eventually("worker running", || running(&t, &worker)).await;
    t.fake.finish_turn(&id, "NO_REPLY");
    settled(&t, &id).await;
    assert_eq!(
        sent_lines(&t, &id),
        vec![(
            NotifyKind::Ack,
            "On it — I'll report back.".to_owned(),
            Some(goat2_contracts::NotificationSource::Session)
        )]
    );
}

/// A run that completes with no reply and nothing handed off never leaves the person with
/// silence, also after an ack that promised one.
#[tokio::test]
async fn a_completed_run_with_no_reply_and_no_work_says_so() {
    let t = setup_quiet().await;
    let (_, id) = bot(&t);
    say(&t, &id, "nr-1", "check the build").await;
    eventually("running", || running(&t, &id)).await;
    t.fake.emit(&id, command_item(&t, &id, "cargo build"));
    t.fake.finish_turn(&id, "");
    eventually("line", || notified(&t, &id).len() == 1).await;
    settled(&t, &id).await;
    say(&t, &id, "nr-2", "check it again").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    assert!(
        send_to_user(&t, &me, NotifyKind::Ack, "Checking.")
            .await
            .is_ok()
    );
    t.fake.finish_turn(&id, "");
    eventually("lines", || notified(&t, &id).len() == 3).await;
    settled(&t, &id).await;
    let fixed = Some(goat2_contracts::NotificationSource::Fixed);
    let no_reply = goat2_host::bot::guards::SESSION_NO_REPLY.to_owned();
    assert_eq!(
        sent_lines(&t, &id),
        vec![
            (NotifyKind::Result, no_reply.clone(), fixed.clone()),
            (
                NotifyKind::Ack,
                "Checking.".to_owned(),
                Some(goat2_contracts::NotificationSource::Session)
            ),
            (NotifyKind::Result, no_reply, fixed),
        ]
    );
}

async fn scheduled_bot_result(answer: Option<&str>, explicit: Option<&str>) -> Vec<UserNotified> {
    use goat2_host::scheduled_tasks::{
        CreateTaskRequest, LastRunStatus, StoredNotificationPolicy, StoredSchedule,
    };

    let t = setup_opts(|opts| {
        quiet(opts);
        opts.scheduler_runner = Some(Arc::new(goat2_host_scheduler::SchedulerDispatch));
    })
    .await;
    let (_, id) = bot(&t);
    let task = t
        .host
        .scheduled_tasks()
        .create_task(CreateTaskRequest {
            project_id: "default".into(),
            title: "Report".into(),
            prompt: "Report progress".into(),
            enabled: true,
            bound_thread_id: Some(id.to_string()),
            schedule: StoredSchedule::Interval {
                every_ms: 3_600_000,
            },
            notification_policy: StoredNotificationPolicy::AllRuns,
            ..Default::default()
        })
        .unwrap();
    let task_id = task.scheduled_task_id;
    let firing = t.host.run_scheduled_task_now(&task_id, None).await.unwrap();
    assert_eq!(firing.dispatch_status, "accepted");
    eventually("scheduled turn", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    if let Some(text) = explicit {
        assert!(
            send_to_user(&t, &me, NotifyKind::Result, text)
                .await
                .is_ok()
        );
        let again = send_to_user(&t, &me, NotifyKind::Result, "Duplicate").await;
        assert!(
            matches!(again, SurfaceResult::Error { ref error } if error.reason == "already_sent")
        );
    }
    match answer {
        Some(text) => assert!(t.fake.finish_turn(&id, text)),
        None => assert!(t.fake.crash(&id, "test failure")),
    }
    let view = || {
        t.host
            .scheduled_tasks()
            .get_task_view(&task_id)
            .unwrap()
            .unwrap()
    };
    eventually("watcher settlement", || {
        !matches!(
            view().last_run_status,
            LastRunStatus::Never | LastRunStatus::Running
        )
    })
    .await;
    // Wait for both writers, even if the watcher settled first.
    let guard = t.host.fence_lock(&id).lock_owned().await;
    let sent = notified(&t, &id);
    drop(guard);
    let settled = view().last_run.unwrap();
    assert_eq!(settled.run_id.as_deref(), Some(me.run_id.as_str()));
    assert_eq!(
        settled.notification_suppressed,
        Some(answer.is_some_and(goat2_host_kit::push::silence::is_silent_reply))
    );
    for n in &sent {
        assert_eq!(n.run_id.as_ref(), Some(&me.run_id));
        assert_eq!(n.kind, NotifyKind::Result);
    }
    t.host.shutdown().await;
    sent
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn scheduled_bot_delivers_one_complete_table() {
    let text = format!(
        "| Task | Status |\n|---|---|\n{}End of report.",
        "| 점검 | Completed |\n".repeat(100)
    );
    let sent = scheduled_bot_result(Some(&text), None).await;
    let lengths: Vec<_> = sent
        .iter()
        .map(|n| (&n.source, n.text.chars().count()))
        .collect();
    assert_eq!(sent.len(), 1, "{lengths:?}");
    assert_eq!(sent[0].text, text);
    assert_eq!(
        sent[0].source,
        Some(goat2_contracts::NotificationSource::Session)
    );
}

#[tokio::test]
async fn scheduled_bot_explicit_result_wins_over_final_answer() {
    let sent = scheduled_bot_result(Some("Closing commentary"), Some("Published")).await;
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].text, "Published");
}

#[tokio::test]
async fn scheduled_bot_failed_and_empty_runs_still_report_once() {
    let failed = scheduled_bot_result(None, None).await;
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].text, goat2_host::bot::guards::SESSION_FAILED);
    let empty = scheduled_bot_result(Some(""), None).await;
    assert_eq!(empty.len(), 1);
    assert_eq!(empty[0].text, "Scheduled task 'Report' completed.");
    let work = empty[0]
        .work
        .as_ref()
        .expect("the host's own line names its task");
    assert_eq!(work.kind, goat2_contracts::NotifiedWorkKind::Schedule);
    assert_eq!(work.title, "Report");
}

#[tokio::test]
async fn scheduled_bot_quiet_endings_stay_silent() {
    for marker in ["NO_REPLY", "nothing_to_do", "[SILENT] unchanged"] {
        assert!(scheduled_bot_result(Some(marker), None).await.is_empty());
    }
}

// ---- Production run run_56738d69 (2026-12-25): one burst, one receipt, one answer ----

/// Steers `text` into the running turn. Returns its input id once the engine took it.
async fn steer_in(t: &T, id: &ThreadId, key: &str, text: &str) -> goat2_contracts::InputId {
    say_default(t, id, key, text).await;
    let accepted = || {
        let lines = t.host.store().read_after(id, 0).unwrap();
        let input = lines.iter().find_map(|l| match &l.event {
            LogEvent::InputAccepted(i) if i.text == text => Some(i.input_id.clone()),
            _ => None,
        })?;
        lines
            .iter()
            .any(|l| {
                matches!(&l.event, LogEvent::InputDelivered(d)
                    if d.input_id == input
                        && d.outcome == goat2_contracts::DeliveryOutcome::Accepted)
            })
            .then_some(input)
    };
    eventually("steer accepted", || accepted().is_some()).await;
    accepted().unwrap()
}

/// The engine reports that it read these steers into the turn.
async fn steers_read(t: &T, id: &ThreadId, inputs: &[goat2_contracts::InputId]) {
    t.fake.emit(
        id,
        EngineEvent::SteerUpdated {
            turn_id: t.fake.active_turn(id).unwrap(),
            input_ids: inputs.to_vec(),
            status: goat2_host::engine::SteerStatus::Completed,
        },
    );
    eventually("steers read", || {
        let lines = t.host.store().read_after(id, 0).unwrap();
        inputs.iter().all(|input| {
            lines
                .iter()
                .any(|l| matches!(&l.event, LogEvent::InputSteerRead(r) if &r.input_id == input))
        })
    })
    .await;
}

fn session_line(kind: NotifyKind, text: &str) -> SentLine {
    (
        kind,
        text.to_owned(),
        Some(goat2_contracts::NotificationSource::Session),
    )
}

/// Three messages the bot read, answered together, then a silent end: no "I finished without
/// writing a reply" under the answer.
#[tokio::test]
async fn a_combined_result_answers_every_message_the_bot_had_read() {
    let t = setup_quiet().await;
    let (_, id) = bot(&t);
    say(&t, &id, "cb-1", "find a cafe for Saturday").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let car = steer_in(&t, &id, "cb-2", "we are going by car").await;
    let ok = steer_in(&t, &id, "cb-3", "ok").await;
    steers_read(&t, &id, &[car, ok]).await;
    let answer = "By car, then: three cafes with parking.";
    let sent = send_to_user(&t, &me, NotifyKind::Result, answer).await;
    assert!(sent.is_ok(), "{sent:?}");
    t.fake.finish_turn(&id, "NO_REPLY");
    settled(&t, &id).await;
    assert_eq!(
        sent_lines(&t, &id),
        vec![session_line(NotifyKind::Result, answer)]
    );
}

/// An engine may report a steer read only when the turn ends. The result still keeps the fixed
/// line away, and a real final answer after it still reaches the person.
#[tokio::test]
async fn a_result_before_the_read_report_neither_complains_nor_drops_the_final_answer() {
    for (n, (last, expected)) in [("NO_REPLY", None), ("It is noon.", Some("It is noon."))]
        .into_iter()
        .enumerate()
    {
        let t = setup_quiet().await;
        let (_, id) = bot(&t);
        say(&t, &id, &format!("ur-{n}"), "start the long thing").await;
        eventually("running", || running(&t, &id)).await;
        let me = caller(&t, &id).await;
        let steer = steer_in(&t, &id, &format!("us-{n}"), "also, what time is it?").await;
        let sent = send_to_user(&t, &me, NotifyKind::Result, "The long thing is done.").await;
        assert!(sent.is_ok(), "{sent:?}");
        steers_read(&t, &id, &[steer]).await;
        t.fake.finish_turn(&id, last);
        settled(&t, &id).await;
        let mut lines = vec![session_line(NotifyKind::Result, "The long thing is done.")];
        lines.extend(expected.map(|text| session_line(NotifyKind::Result, text)));
        assert_eq!(sent_lines(&t, &id), lines, "{last}");
    }
}

/// A message steered in after the last result is still owed its own answer.
#[tokio::test]
async fn a_steer_after_the_last_result_is_still_owed_an_answer() {
    let t = setup_quiet().await;
    let (_, id) = bot(&t);
    say(&t, &id, "ls-1", "check the build").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let sent = send_to_user(&t, &me, NotifyKind::Result, "The build passes.").await;
    assert!(sent.is_ok(), "{sent:?}");
    let late = steer_in(&t, &id, "ls-2", "and the lint?").await;
    steers_read(&t, &id, &[late]).await;
    t.fake.finish_turn(&id, "NO_REPLY");
    settled(&t, &id).await;
    assert_eq!(
        sent_lines(&t, &id),
        vec![
            session_line(NotifyKind::Result, "The build passes."),
            (
                NotifyKind::Result,
                goat2_host::bot::guards::SESSION_NO_REPLY.to_owned(),
                Some(goat2_contracts::NotificationSource::Fixed)
            ),
        ]
    );
}

fn fixed_soon(o: &mut HostOptions) {
    o.bot_guards.ack_after = Duration::from_millis(1_500);
    o.bot_guards.fixed_after = Duration::from_millis(1_500);
    o.bot_guards.check_every = Duration::from_millis(50);
}

/// Two quick steers whose timers end together get one "working on it" line, not one each.
#[tokio::test]
async fn a_burst_of_steers_gets_one_fixed_receipt() {
    let t = setup_opts(fixed_soon).await;
    let (_, id) = bot(&t);
    say(&t, &id, "bu-1", "find a cafe for Saturday").await;
    eventually("running", || running(&t, &id)).await;
    steer_in(&t, &id, "bu-2", "we are going by car").await;
    steer_in(&t, &id, "bu-3", "ok").await;
    eventually("the fixed line", || !notified(&t, &id).is_empty()).await;
    // discipline-allow: test-fixed-sleep the assertion is that no second line follows in this window; no fake child, nothing it writes is read back
    tokio::time::sleep(Duration::from_millis(2_500)).await;
    let sent = sent_lines(&t, &id);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0].0, NotifyKind::Ack);
    assert_eq!(sent[0].2, Some(goat2_contracts::NotificationSource::Fixed));
}

/// A line the session sent to the whole burst leaves no host receipt to write.
#[tokio::test]
async fn a_session_line_is_the_receipt_of_every_message_the_run_carries() {
    for kind in [NotifyKind::Ack, NotifyKind::Result] {
        let t = setup_opts(fixed_soon).await;
        let (_, id) = bot(&t);
        say(&t, &id, "sr-1", "find a cafe for Saturday").await;
        eventually("running", || running(&t, &id)).await;
        let me = caller(&t, &id).await;
        steer_in(&t, &id, "sr-2", "we are going by car").await;
        steer_in(&t, &id, "sr-3", "ok").await;
        let sent = send_to_user(&t, &me, kind.clone(), "By car, got it.").await;
        assert!(sent.is_ok(), "{sent:?}");
        // discipline-allow: test-fixed-sleep the assertion is that no second line follows in this window; no fake child, nothing it writes is read back
        tokio::time::sleep(Duration::from_millis(3_000)).await;
        assert_eq!(
            sent_lines(&t, &id),
            vec![session_line(kind, "By car, got it.")]
        );
    }
}

/// Engine directives are never the bot speaking: not as its first line, not as its answer.
#[tokio::test]
async fn a_leaked_directive_is_neither_an_ack_nor_an_answer() {
    let t = setup_quiet().await;
    let (_, id) = bot(&t);
    say(&t, &id, "ld-1", "is the browser free?").await;
    eventually("running", || running(&t, &id)).await;
    let turn_id = t.fake.active_turn(&id).unwrap();
    let leak = "::browser-complete{title=\"Checked browser availability only\"}";
    let item = assistant_item(&id, &ItemId::new("ld-c"), &turn_id, leak);
    t.fake.emit(
        &id,
        EngineEvent::ItemCompleted {
            turn_id,
            item: Box::new(item),
            locator: None,
        },
    );
    t.fake.emit(&id, command_item(&t, &id, "true"));
    t.fake.finish_turn(&id, &format!("It is free.\n{leak}"));
    settled(&t, &id).await;
    assert_eq!(
        sent_lines(&t, &id),
        vec![session_line(NotifyKind::Result, "It is free.")]
    );
}

/// A result that answered the steer does not speak for the older work when that work fails.
#[tokio::test]
async fn a_run_that_fails_after_a_result_for_a_steer_still_says_so() {
    let t = setup_quiet().await;
    let (_, id) = bot(&t);
    say(&t, &id, "fs-1", "write the long report").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let steer = steer_in(&t, &id, "fs-2", "what time is it?").await;
    steers_read(&t, &id, &[steer]).await;
    let sent = send_to_user(&t, &me, NotifyKind::Result, "It is noon.").await;
    assert!(sent.is_ok(), "{sent:?}");
    t.fake.crash(&id, "engine died");
    eventually("failure line", || notified(&t, &id).len() == 2).await;
    assert_eq!(
        sent_lines(&t, &id)[1],
        (
            NotifyKind::Result,
            goat2_host::bot::guards::SESSION_FAILED.to_owned(),
            Some(goat2_contracts::NotificationSource::Fixed)
        )
    );
}

/// The burst already has its one receipt when the run ends with a worker still at work.
#[tokio::test]
async fn a_burst_with_a_receipt_gets_no_second_one_when_work_is_handed_on() {
    let t = setup_opts(fixed_soon).await;
    let (_, id) = bot(&t);
    say(&t, &id, "bw-1", "fix the tests in this repo").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let lint = steer_in(&t, &id, "bw-2", "and the lint").await;
    let worker = start_worker(&t, &me, "Fix the failing tests in /tmp/repo").await;
    eventually("worker running", || running(&t, &worker)).await;
    eventually("the host's receipt", || !notified(&t, &id).is_empty()).await;
    steers_read(&t, &id, &[lint]).await;
    t.fake.finish_turn(&id, "NO_REPLY");
    settled(&t, &id).await;
    // discipline-allow: test-fixed-sleep the assertion is that no second line follows in this window; no fake child, nothing it writes is read back
    tokio::time::sleep(Duration::from_millis(2_000)).await;
    let sent = sent_lines(&t, &id);
    assert_eq!(sent.len(), 1, "{sent:?}");
}

/// An assistant message with the phase the engine gave it.
fn phased(
    id: &ThreadId,
    item: &str,
    turn: &str,
    text: &str,
    said_as: goat2_contracts::AssistantMessagePhase,
) -> Box<goat2_contracts::TurnItem> {
    let mut item = assistant_item(id, &ItemId::new(item), turn, text);
    if let TurnItemBody::AssistantMessage { phase, .. } = &mut item.body {
        *phase = Some(said_as);
    }
    Box::new(item)
}

/// A provider retry cuts a note and goes on with another message: the note is not kept as an answer.
#[tokio::test]
async fn commentary_cut_by_a_provider_retry_never_becomes_an_answer() {
    let t = setup_quiet().await;
    let (_, id) = bot(&t);
    say(&t, &id, "cr-1", "is the browser free?").await;
    eventually("running", || running(&t, &id)).await;
    let turn_id = t.fake.active_turn(&id).unwrap();
    let commentary = goat2_contracts::AssistantMessagePhase::Commentary;
    t.fake.emit(
        &id,
        EngineEvent::ItemStarted {
            turn_id: turn_id.clone(),
            item: phased(&id, "cr-note", &turn_id, "", commentary),
        },
    );
    let text = goat2_contracts::ContentStreamKind::AssistantText;
    assert!(
        t.fake
            .content_delta(&id, ItemId::new("cr-note"), text, "Looking at the browser")
    );
    t.fake.emit(
        &id,
        EngineEvent::ProviderRetry {
            turn_id,
            failure: goat2_contracts::ProviderFailure {
                class: goat2_contracts::ProviderFailureClass::TransportError,
                message: "stream disconnected before completion".into(),
                code: None,
                retryable: Some(true),
                reset_at: None,
                log: None,
            },
            retry: goat2_contracts::ProviderRetry {
                attempt: 1,
                max_attempts: Some(5),
                retry_delay_ms: None,
            },
        },
    );
    t.fake.finish_turn(&id, "It is free.");
    settled(&t, &id).await;
    let said: Vec<String> = t
        .host
        .store()
        .read_after(&id, 0)
        .unwrap()
        .into_iter()
        .filter_map(|line| match line.event {
            LogEvent::ItemCompleted(done) => match done.item.body {
                TurnItemBody::AssistantMessage { text, .. } => Some(text),
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert_eq!(said, ["It is free."]);
}

/// A run that dies after a partial answer says that it failed; the part is not sent as the reply.
#[tokio::test]
async fn a_partial_answer_is_not_the_reply_of_a_failed_run() {
    let t = setup_quiet().await;
    let (_, id) = bot(&t);
    say(&t, &id, "pa-1", "is the browser free?").await;
    eventually("running", || running(&t, &id)).await;
    let turn_id = t.fake.active_turn(&id).unwrap();
    let partial = goat2_contracts::AssistantMessagePhase::PartialAnswer;
    let item = phased(&id, "pa-part", &turn_id, "It is", partial);
    t.fake.emit(
        &id,
        EngineEvent::ItemCompleted {
            turn_id,
            item,
            locator: None,
        },
    );
    t.fake.crash(&id, "engine died");
    eventually("failure line", || !notified(&t, &id).is_empty()).await;
    assert_eq!(
        sent_lines(&t, &id),
        vec![(
            NotifyKind::Result,
            goat2_host::bot::guards::SESSION_FAILED.to_owned(),
            Some(goat2_contracts::NotificationSource::Fixed)
        )]
    );
}

/// A resumed goal runs without a message, also right after a run that had one.
#[tokio::test]
async fn a_resumed_goal_does_not_stream_into_a_bot_chat() {
    let t = setup_quiet().await;
    let (_, id) = bot(&t);
    say(&t, &id, "gr-1", "keep the build green").await;
    eventually("running", || running(&t, &id)).await;
    t.fake.finish_turn(&id, "It is green.");
    settled(&t, &id).await;
    t.host
        .command(ClientFrame::GoalControl {
            req_id: "gr-req".into(),
            client_request_id: "gr-resume".into(),
            thread_id: id.clone(),
            action: goat2_contracts::GoalControlAction::Resume,
            machine: None,
        })
        .await
        .expect("resume goal");
    eventually("resumed", || running(&t, &id)).await;
    let text = goat2_contracts::ContentStreamKind::AssistantText;
    assert!(
        t.fake
            .content_delta(&id, ItemId::new("gr-text"), text, "Checking")
    );
    // Events are handled in order, so the text was handled when this one shows.
    let thinking = goat2_contracts::ContentStreamKind::ReasoningText;
    assert!(
        t.fake
            .content_delta(&id, ItemId::new("gr-think"), thinking, "Hm")
    );
    let live = || {
        let streams = t.host.watch_thread(&id).1;
        streams.into_iter().map(|s| s.text).collect::<Vec<_>>()
    };
    eventually("the reasoning streams", || !live().is_empty()).await;
    assert_eq!(live(), ["Hm"]);
}

/// Commentary the engine names as such never streams into a bot chat; an answer does.
#[tokio::test]
async fn named_commentary_never_streams_into_a_bot_chat() {
    let t = setup_quiet().await;
    let (_, id) = bot(&t);
    say(&t, &id, "cs-1", "is the browser free?").await;
    eventually("running", || running(&t, &id)).await;
    let turn_id = t.fake.active_turn(&id).unwrap();
    let commentary = goat2_contracts::AssistantMessagePhase::Commentary;
    let note = phased(&id, "cs-note", &turn_id, "", commentary);
    t.fake.emit(
        &id,
        EngineEvent::ItemStarted {
            turn_id,
            item: note,
        },
    );
    let text = goat2_contracts::ContentStreamKind::AssistantText;
    assert!(
        t.fake
            .content_delta(&id, ItemId::new("cs-note"), text, "::browser-comp")
    );
    assert!(
        t.fake
            .content_delta(&id, ItemId::new("cs-answer"), text, "It is")
    );
    let live = || {
        let streams = t.host.watch_thread(&id).1;
        streams.into_iter().map(|s| s.text).collect::<Vec<_>>()
    };
    eventually("the answer streams", || !live().is_empty()).await;
    assert_eq!(live(), ["It is"]);
}
