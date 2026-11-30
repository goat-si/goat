//! Bot runtime on the fake engine (PRD part2/bot.md): the bot registry and main bot, the face
//! rule (owner, PRD Part 6), `update_bot` and a bot's default model against the live catalog.

use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{BotRole, ClientFrame, InputMode, ThreadId};
use goat2_host::api::{Caller, McpHost, SurfaceResult, WsHost};
use goat2_host::bot::notes;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};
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
    eventually("idle", || !running(&t, &id)).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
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
    eventually("idle", || !running(&t, &id)).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    // Same notes: the live session takes the next message as is.
    say(&t, &id, "n-2", "thanks").await;
    eventually("second turn", || t.fake.turn_texts(&id).len() == 2).await;
    assert_eq!(t.fake.turn_texts(&id)[1], "thanks");
    assert_eq!(starts(&t, &id).len(), 1);
    reply(&t, &id, "Any time.").await;
    t.fake.finish_turn(&id, "Any time.");
    eventually("idle", || !running(&t, &id)).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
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
    eventually("idle", || !running(&t, &id)).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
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
    eventually("idle", || !running(&t, &id)).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    say(&t, &id, "rw-2", "again").await;
    eventually("second turn", || t.fake.turn_texts(&id).len() == 2).await;
    assert_eq!(t.fake.turn_texts(&id)[1], "again");
    assert_eq!(starts(&t, &id).len(), 1, "the live session keeps its brief");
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
