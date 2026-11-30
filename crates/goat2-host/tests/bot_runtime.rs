//! Bot runtime on the fake engine (PRD part2/bot.md): the bot registry and main bot, the face
//! rule (owner, PRD Part 6), `update_bot` and a bot's default model against the live catalog.

use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{
    BotRole, ClientFrame, InputMode, ItemId, LogEvent, NotifyKind, ThreadId, TurnItemBody,
    UserNotified,
};
use goat2_host::api::{Caller, McpHost, SurfaceResult, UserSendArgs, WsHost};
use goat2_host::bot::guards::{GuardOptions, SESSION_WORKING};
use goat2_host::bot::notes;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::EngineEvent;
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript, assistant_item};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;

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
    }
}

fn options(path: std::path::PathBuf, generation: u64) -> HostOptions {
    HostOptions {
        idle_stop: Duration::from_secs(30),
        bot_guards: guards(),
        ..HostOptions::new(path, generation, "ui-token".into(), "/tmp".into())
    }
}

async fn setup() -> T {
    setup_with(true).await
}

async fn setup_with(steering: bool) -> T {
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

async fn say(t: &T, id: &ThreadId, key: &str, text: &str) {
    t.host
        .command(ClientFrame::SendInput {
            req_id: format!("r-{key}"),
            client_request_id: key.into(),
            thread_id: id.clone(),
            text: text.into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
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
        req_id: format!("r-{key}"),
        client_request_id: key.into(),
        thread_id: id.clone(),
        text: text.into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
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

fn running(t: &T, id: &ThreadId) -> bool {
    t.fake.active_turn(id).is_some()
}

async fn caller(t: &T, id: &ThreadId) -> Caller {
    let token = t
        .fake
        .calls()
        .into_iter()
        .rev()
        .find_map(|c| match c {
            FakeCall::Start {
                thread_id,
                mcp_token,
                ..
            } if &thread_id == id => Some(mcp_token),
            _ => None,
        })
        .unwrap();
    let grant = t.host.grant(&token).unwrap();
    let start = Instant::now();
    loop {
        if let Ok(c) = t.host.caller(&grant).await {
            return c;
        }
        assert!(start.elapsed() < Duration::from_secs(5));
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
        .bot_notes_change(&me, change("Open PRs as drafts", None, "k1"))
        .await;
    assert!(
        matches!(&saved, SurfaceResult::Ok { value, .. } if value["saved"] == true),
        "{saved:?}"
    );
    let again = t
        .host
        .bot_notes_change(&me, change("Open PRs as drafts", None, "k1"))
        .await;
    assert!(
        matches!(&again, SurfaceResult::Ok { value, .. } if value["saved"] == false && value["reason"] == "already_saved")
    );
    let fixed = t
        .host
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
        "and now?",
        "the live session takes later messages as they are"
    );
    assert_eq!(starts(&t, &id).len(), 1);
}

#[tokio::test]
async fn notes_are_in_the_brief_and_a_changed_note_rotates_the_session() {
    let t = setup().await;
    let (b, id) = bot(&t);
    let path = notes::notes_path(t.dir.path(), b.bot_id.as_str());
    notes::append(&path, "The person's name is Jun", "2026-11-28", None, None).unwrap();
    say(&t, &id, "n-1", "who am I?").await;
    eventually("running", || running(&t, &id)).await;
    assert!(
        t.fake.turn_texts(&id)[0].contains("## Standing notes\nA note line ending in (replaces")
    );
    assert!(t.fake.turn_texts(&id)[0].contains("- 2026-11-28: The person's name is Jun"));
    reply(&t, &id, "You are Jun.").await;
    t.fake.finish_turn(&id, "You are Jun.");
    settled(&t, &id).await;
    // Same notes: the live session takes the next message as is.
    say(&t, &id, "n-2", "thanks").await;
    eventually("second turn", || t.fake.turn_texts(&id).len() == 2).await;
    assert_eq!(t.fake.turn_texts(&id)[1], "thanks");
    assert_eq!(starts(&t, &id).len(), 1);
    reply(&t, &id, "Any time.").await;
    t.fake.finish_turn(&id, "Any time.");
    settled(&t, &id).await;
    // A new note: the next message starts a fresh, briefed session.
    notes::append(&path, "Jun prefers short answers", "2026-11-28", None, None).unwrap();
    say(&t, &id, "n-3", "hello again").await;
    eventually("third turn", || t.fake.turn_texts(&id).len() == 3).await;
    let s = starts(&t, &id);
    assert_eq!(s.len(), 2, "{s:?}");
    assert_eq!(s[1], None, "rotation starts without resume");
    let third = &t.fake.turn_texts(&id)[2];
    assert!(third.contains("Jun prefers short answers"));
    assert!(third.contains("## Recent conversation\nPerson: who am I?\nGOAT Bot: You are Jun.\nPerson: thanks\nGOAT Bot: Any time."), "{third}");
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

#[tokio::test]
async fn a_worker_the_bot_starts_gets_the_v1_worker_brief() {
    let t = setup().await;
    let (_, id) = bot(&t);
    say(&t, &id, "w-1", "fix the tests in this repo").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let started = t
        .host
        .thread_start(
            &me,
            goat2_host::api::ThreadStartArgs {
                task: "Fix the failing tests in /tmp/repo".into(),
                ..Default::default()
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
    let t = setup().await;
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
}

#[tokio::test]
async fn ack_first_then_result_and_no_second_ack() {
    let t = setup().await;
    let (_, id) = bot(&t);
    say(&t, &id, "fix-1", "fix the tests in this repo").await;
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
    assert_eq!(sent[0].text, "Still on it. So far I ran cargo build.");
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
    say(&t, &id, "quiet-1", "think about it").await;
    eventually("running", || running(&t, &id)).await;
    // Composing (nothing done yet): no 20 s line.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(notified(&t, &id).is_empty());
    eventually("fixed line", || !notified(&t, &id).is_empty()).await;
    let sent = notified(&t, &id);
    assert_eq!(sent[0].text, SESSION_WORKING);
    assert!(sent[0].run_id.is_some());
}

#[tokio::test]
async fn the_sessions_own_ack_stops_both_guards() {
    let t = setup().await;
    let (_, id) = bot(&t);
    say(&t, &id, "ok-1", "look at the logs").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    assert!(
        send_to_user(&t, &me, NotifyKind::Ack, "Reading the logs.")
            .await
            .is_ok()
    );
    t.fake.emit(&id, command_item(&t, &id, "tail log"));
    tokio::time::sleep(Duration::from_millis(1_100)).await;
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
    for kind in [NotifyKind::Ack, NotifyKind::Result] {
        let third = send_to_user(&t, &me, kind, "again").await;
        assert!(
            matches!(third, SurfaceResult::Error { ref error } if error.reason == "already_sent")
        );
    }
    t.fake.finish_turn(&id, "It is noon.");
    eventually("idle", || !running(&t, &id)).await;
    tokio::time::sleep(Duration::from_millis(1_000)).await;
    assert_eq!(
        notified(&t, &id).len(),
        4,
        "no host line for answered messages"
    );
}

#[tokio::test]
async fn without_steering_a_queued_message_gets_the_queued_line_at_20s() {
    let t = setup_with(false).await;
    let (_, id) = bot(&t);
    say(&t, &id, "q-1", "start the long thing").await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    assert!(
        send_to_user(&t, &me, NotifyKind::Ack, "Starting.")
            .await
            .is_ok()
    );
    say_default(&t, &id, "q-2", "and another thing").await;
    eventually("queued line", || notified(&t, &id).len() == 2).await;
    let sent = notified(&t, &id);
    assert!(
        sent[1].text.contains("finish the one before it"),
        "{sent:?}"
    );
    assert!(sent[1].run_id.is_none());
    assert!(
        !t.fake
            .calls()
            .iter()
            .any(|c| matches!(c, FakeCall::Steer { .. }))
    );
}

#[tokio::test]
async fn fix_tests_acks_starts_a_briefed_worker_and_reports_the_result() {
    let t = setup().await;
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
        .thread_start(
            &me,
            goat2_host::api::ThreadStartArgs {
                task: "Fix the failing tests in /tmp/repo".into(),
                ..Default::default()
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
        .report_result(
            &wme,
            goat2_host::api::ReportResultArgs {
                outcome: goat2_host::api::ReportOutcome::Succeeded,
                summary: "3 tests fixed, all green".into(),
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
        .thread_start(
            &me,
            goat2_host::api::ThreadStartArgs {
                task: "Fix the failing tests in /tmp/repo".into(),
                ..Default::default()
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
    let t = setup().await;
    let (b, id) = bot(&t);
    say(&t, &id, "tl-1", "who am I?").await;
    eventually("running", || running(&t, &id)).await;
    reply(&t, &id, "You are Jun.").await;
    let me = caller(&t, &id).await;
    let started = t
        .host
        .thread_start(
            &me,
            goat2_host::api::ThreadStartArgs {
                task: "Watch the deploy".into(),
                ..Default::default()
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
    assert_eq!(t.fake.turn_texts(&id)[1], "again");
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

#[tokio::test]
async fn commentary_counts_as_answering_like_v1() {
    let t = setup().await;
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
    t.fake.emit(&id, command_item(&t, &id, "cargo build"));
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(notified(&t, &id).is_empty(), "no 20 s line while answering");
    eventually("fixed line", || !notified(&t, &id).is_empty()).await;
    assert_eq!(notified(&t, &id)[0].text, SESSION_WORKING);
}

#[tokio::test]
async fn a_failed_run_without_an_answer_says_so_and_a_stopped_one_says_nothing() {
    let t = setup().await;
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
async fn each_message_keeps_its_own_receipt_timer() {
    let t = setup().await;
    let (_, id) = bot(&t);
    say(&t, &id, "tm-1", "think about it").await;
    eventually("running", || running(&t, &id)).await;
    tokio::time::sleep(Duration::from_millis(250)).await;
    say_default(&t, &id, "tm-2", "and this too").await;
    // No steps, no reply: each message gets its own 55 s line at its own time.
    eventually("two fixed lines", || {
        notified(&t, &id)
            .iter()
            .filter(|n| n.text == SESSION_WORKING)
            .count()
            == 2
    })
    .await;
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
            .bot_notes_change(&me, change("Open PRs as drafts", None))
            .await
            .is_ok()
    );
    let fixed = t
        .host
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
