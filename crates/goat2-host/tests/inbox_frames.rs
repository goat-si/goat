//! Step 3h-2 frames through the real server: the inbox feed (lane E) answers with the host's open
//! items, the attention feed (lane E) is accepted and sends nothing while there is no event,
//! update_settings and answer_secret_request answer a not_available command_result, and a secret
//! answer never appears in any frame (refused before the dedupe cache, generic bad_frame when
//! malformed). The fleet feed (lane R-E) answers with this device's live sample.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use goat2_host::config::{EngineChoice, HostConfig};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

const SENTINEL: &str = "SENTINEL-3h2-do-not-echo";

#[tokio::test]
async fn stop_agents_for_a_missing_parent_is_refused_keyed_and_never_echoes() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = HostConfig {
        data_dir: dir.path().to_path_buf(),
        port: 0,
        ui_token: Some("ui-secret".into()),
        engine: EngineChoice::Fake,
        codex_bin: None,
        claude_bin: None,
        grok_bin: None,
        fx_bin: None,
        antigravity_bin: None,
        exit_on_stdin_close: false,
        owner: Default::default(),
        owner_id: None,
    };
    let running = goat2_host::server::start_with_engine(
        cfg,
        Some(Arc::new(FakeEngine::new(FakeScript::default()))),
    )
    .await
    .unwrap();
    let (mut ws, _) =
        tokio_tungstenite::connect_async(format!("{}?token=ui-secret", running.ready.ws_url))
            .await
            .unwrap();
    let mut all = Vec::new();
    let mut replies = Vec::new();
    for (req, subagent) in [("r1", "task-1"), ("r2", "task-1"), ("r3", SENTINEL)] {
        let f = json!({"type":"stop_agents", "reqId":req, "clientRequestId":"key", "threadId":"parent",
            "targets":[{"kind":"thread","threadId":"child","expectedRunId":"run-c"},
                {"kind":"native","driver":"claudeAgent","subagentId":subagent,"expectedRunId":"run-p"}]});
        ws.send(Message::text(f.to_string())).await.unwrap();
        replies.push(until(&mut ws, &mut all, |f| f["reqId"] == req).await);
    }
    // C5-12: a parent that does not exist answers thread_not_found and stops nothing; the key
    // keeps its arguments (a repeat runs again, other arguments conflict).
    assert_eq!(replies[0]["ok"], false);
    assert_eq!(replies[0]["error"]["reason"], "thread_not_found");
    assert_eq!(replies[1]["error"], replies[0]["error"]);
    assert_eq!(replies[2]["error"]["reason"], "idempotency_conflict");
    // A target with a field the contract does not know is a malformed frame, never echoed.
    let bad = json!({"type":"stop_agents", "reqId":"r4", "clientRequestId":"bad", "threadId":"parent",
        "targets":[{"kind":"thread","threadId":"child","expectedRunId":"run-c","note":SENTINEL}]});
    ws.send(Message::text(bad.to_string())).await.unwrap();
    let ping = json!({"type":"stop_agents", "reqId":"r5", "clientRequestId":"after", "threadId":"parent",
        "targets":[{"kind":"thread","threadId":"child","expectedRunId":"run-c"}]});
    ws.send(Message::text(ping.to_string())).await.unwrap();
    let after = until(&mut ws, &mut all, |f| f["reqId"] == "r5").await;
    assert_eq!(after["error"]["reason"], "thread_not_found");
    assert!(!format!("{all:?}").contains(SENTINEL));
}

#[tokio::test]
async fn delete_thread_refusal_is_deduplicated_and_never_echoes() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = HostConfig {
        data_dir: dir.path().to_path_buf(),
        port: 0,
        ui_token: Some("ui-secret".into()),
        engine: EngineChoice::Fake,
        codex_bin: None,
        claude_bin: None,
        grok_bin: None,
        fx_bin: None,
        antigravity_bin: None,
        exit_on_stdin_close: false,
        owner: Default::default(),
        owner_id: None,
    };
    let running = goat2_host::server::start_with_engine(
        cfg,
        Some(Arc::new(FakeEngine::new(FakeScript::default()))),
    )
    .await
    .unwrap();
    let (mut ws, _) =
        tokio_tungstenite::connect_async(format!("{}?token=ui-secret", running.ready.ws_url))
            .await
            .unwrap();
    let mut all = Vec::new();
    let mut replies = Vec::new();
    for (req, thread) in [("r1", "thread"), ("r2", "thread"), ("r3", SENTINEL)] {
        let f = json!({"type":"delete_thread", "reqId":req, "clientRequestId":"key", "threadId":thread});
        ws.send(Message::text(f.to_string())).await.unwrap();
        replies.push(until(&mut ws, &mut all, |f| f["reqId"] == req).await);
    }
    // P5-T wired delete_thread: deleting a thread that does not exist is refused (it answered
    // not_available before); the refusal is still deduplicated and never echoes the id.
    assert_eq!(replies[0]["error"]["reason"], "thread_not_found");
    assert_eq!(replies[1]["error"], replies[0]["error"]);
    assert_eq!(replies[2]["error"]["reason"], "idempotency_conflict");
    assert!(!format!("{all:?}").contains(SENTINEL));
}

/// C5-15 on the real host (lane P5-P): the UI's project commands run against projects.json through the
/// normal dedupe (same key and arguments: the same answer; other arguments: idempotency_conflict), their
/// changes reach subscribe_projects, refusals carry v1's tags, and a malformed frame quotes nothing.
#[tokio::test]
async fn project_commands_work_on_the_real_host() {
    let dir = tempfile::tempdir().unwrap();
    let folders = tempfile::tempdir().unwrap();
    let notes = folders.path().join("notes");
    let other = folders.path().join("other-app");
    std::fs::create_dir_all(&notes).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    let notes = std::fs::canonicalize(&notes).unwrap().display().to_string();
    let other = std::fs::canonicalize(&other).unwrap().display().to_string();
    let cfg = HostConfig {
        data_dir: dir.path().to_path_buf(),
        port: 0,
        ui_token: Some("ui-secret".into()),
        engine: EngineChoice::Fake,
        codex_bin: None,
        claude_bin: None,
        grok_bin: None,
        fx_bin: None,
        antigravity_bin: None,
        exit_on_stdin_close: false,
        owner: Default::default(),
        owner_id: None,
    };
    let running = goat2_host::server::start_with_engine(
        cfg,
        Some(Arc::new(FakeEngine::new(FakeScript::default()))),
    )
    .await
    .unwrap();
    let (mut ws, _) =
        tokio_tungstenite::connect_async(format!("{}?token=ui-secret", running.ready.ws_url))
            .await
            .unwrap();
    let mut all = Vec::new();
    // A malformed project frame is refused without quoting its input.
    let malformed = json!({"type":"create_project","reqId":"bad","clientRequestId":"bad","title":"notes","extra":SENTINEL});
    ws.send(Message::text(malformed.to_string())).await.unwrap();
    let bad = until(&mut ws, &mut all, |f| f["code"] == "bad_frame").await;
    assert_eq!(bad["type"], "error", "{bad}");
    assert!(!format!("{all:?}").contains(SENTINEL));

    ws.send(Message::text(
        json!({"type":"subscribe_projects","subId":"p"}).to_string(),
    ))
    .await
    .unwrap();
    let first = until(&mut ws, &mut all, |f| f["type"] == "projects").await;
    assert_eq!(first["projects"], json!([]));

    let mut n = 0;
    let mut send = async |ws: &mut _, all: &mut Vec<String>, mut f: Value| -> Value {
        n += 1;
        let req = format!("r{n}");
        f["reqId"] = json!(req);
        ws_send(ws, &f).await;
        until(ws, all, |r| {
            r["type"] == "command_result" && r["reqId"] == req
        })
        .await
    };

    // create, its replay, and the key reused with other arguments
    let create = json!({"type":"create_project","clientRequestId":"k-create","title":"Notes","workspaceRoot":notes});
    let created = send(&mut ws, &mut all, create.clone()).await;
    assert_eq!(created["ok"], true, "{created}");
    let project = created["value"]["projectCreated"].clone();
    assert_eq!(project["title"], "Notes");
    assert_eq!(project["workspaceRoot"], notes);
    let id = project["id"].as_str().unwrap().to_owned();
    let again = send(&mut ws, &mut all, create.clone()).await;
    assert_eq!(again["value"]["projectCreated"], project);
    assert_eq!(again["value"]["deduped"], true);
    let mut changed = create.clone();
    changed["title"] = json!("Other");
    let conflict = send(&mut ws, &mut all, changed).await;
    assert_eq!(
        conflict["error"]["reason"], "idempotency_conflict",
        "{conflict}"
    );
    let listed = seen_or_until(&mut ws, &mut all, |f| {
        f["type"] == "projects"
            && f["projects"]
                .as_array()
                .is_some_and(|p| p.len() == 1 && p[0]["id"] == id.as_str())
    })
    .await;
    assert_eq!(listed["projects"][0]["id"], id);

    // refusals with v1's tags
    let taken = send(&mut ws, &mut all, json!({"type":"create_project","clientRequestId":"k-taken","title":"Again","workspaceRoot":notes})).await;
    assert_eq!(taken["error"]["reason"], "project_conflict", "{taken}");
    let title_only = send(
        &mut ws,
        &mut all,
        json!({"type":"create_project","clientRequestId":"k-title","title":"Scratch"}),
    )
    .await;
    assert_eq!(title_only["ok"], true, "{title_only}");
    let scratch_id = title_only["value"]["projectCreated"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(title_only["value"]["projectCreated"]["title"], "Scratch");
    let scratch_deleted = send(
        &mut ws,
        &mut all,
        json!({"type":"delete_project","clientRequestId":"k-title-del","projectId":scratch_id}),
    )
    .await;
    assert_eq!(scratch_deleted["ok"], true, "{scratch_deleted}");
    let with_model = send(&mut ws, &mut all, json!({"type":"create_project","clientRequestId":"k-model","title":"M","workspaceRoot":other,"defaultModelSelection":{"instanceId":"codex","model":"gpt"}})).await;
    assert_eq!(
        with_model["error"]["reason"], "project_invalid",
        "{with_model}"
    );
    let missing = send(&mut ws, &mut all, json!({"type":"update_project","clientRequestId":"k-missing","projectId":"nope","title":"X"})).await;
    assert_eq!(missing["error"]["reason"], "project_not_found", "{missing}");

    // update, then archive and open again: the same project comes back unarchived
    let renamed = send(&mut ws, &mut all, json!({"type":"update_project","clientRequestId":"k-rename","projectId":id,"title":"Notebook"})).await;
    assert_eq!(
        renamed["value"]["project"]["title"], "Notebook",
        "{renamed}"
    );
    let archived = send(&mut ws, &mut all, json!({"type":"update_project","clientRequestId":"k-archive","projectId":id,"archived":true})).await;
    assert!(
        archived["value"]["project"]["archivedAt"].is_string(),
        "{archived}"
    );
    let reopened = send(
        &mut ws,
        &mut all,
        json!({"type":"open_project_folder","clientRequestId":"k-open1","workspaceRoot":notes}),
    )
    .await;
    assert_eq!(
        reopened["value"]["projectOpened"]["created"], false,
        "{reopened}"
    );
    assert_eq!(reopened["value"]["projectOpened"]["project"]["id"], id);
    assert!(
        reopened["value"]["projectOpened"]["project"]
            .get("archivedAt")
            .is_none_or(Value::is_null)
    );

    // open a new folder: created and titled after it
    let opened = send(&mut ws, &mut all, json!({"type":"open_project_folder","clientRequestId":"k-open2","workspaceRoot":format!("{other}/")})).await;
    assert_eq!(
        opened["value"]["projectOpened"]["created"], true,
        "{opened}"
    );
    assert_eq!(
        opened["value"]["projectOpened"]["project"]["title"],
        "other-app"
    );

    // delete (no threads): answered with deletedAt, then gone from the feed
    let deleted = send(
        &mut ws,
        &mut all,
        json!({"type":"delete_project","clientRequestId":"k-del","projectId":id}),
    )
    .await;
    assert!(
        deleted["value"]["project"]["deletedAt"].is_string(),
        "{deleted}"
    );
    // The state after the delete by name (lane G flake fix): the deleted project gone AND the
    // other-app project there. "Deleted id absent" alone also matched an earlier empty list.
    let after = seen_or_until(&mut ws, &mut all, |f| after_delete(f, &id)).await;
    assert_eq!(after["projects"].as_array().unwrap().len(), 1);
}

/// The projects frame after the delete: the deleted project absent and exactly the other-app
/// project listed.
fn after_delete(f: &Value, deleted: &str) -> bool {
    f["type"] == "projects"
        && f["projects"].as_array().is_some_and(|p| {
            p.iter().all(|p| p["id"] != deleted) && p.len() == 1 && p[0]["title"] == "other-app"
        })
}

// lane G: an empty projects frame received before the opens must not be taken as the state after
// the delete (it was, 2 of 4 runs on pen-linux).
#[test]
fn an_earlier_empty_project_list_is_not_the_state_after_the_delete() {
    let empty = json!({"type":"projects","subId":"p","projects":[]});
    let only_other =
        json!({"type":"projects","subId":"p","projects":[{"id":"other","title":"other-app"}]});
    let both = json!({"type":"projects","subId":"p","projects":[{"id":"gone","title":"Notebook"},{"id":"other","title":"other-app"}]});
    let old = |f: &Value| {
        f["type"] == "projects"
            && f["projects"]
                .as_array()
                .is_some_and(|p| p.iter().all(|p| p["id"] != "gone"))
    };
    assert!(old(&empty), "the old predicate took the empty list");
    assert!(!after_delete(&empty, "gone"));
    assert!(!after_delete(&both, "gone"));
    assert!(after_delete(&only_other, "gone"));
}

/// A frame already received (feed frames may arrive before the command_result that caused them), or
/// the next one that matches.
async fn seen_or_until(
    ws: &mut (impl StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin),
    all: &mut Vec<String>,
    pred: impl Fn(&Value) -> bool,
) -> Value {
    if let Some(found) = all
        .iter()
        .rev()
        .filter_map(|t| serde_json::from_str::<Value>(t).ok())
        .find(|f| pred(f))
    {
        return found;
    }
    until(ws, all, pred).await
}

async fn ws_send(
    ws: &mut (impl SinkExt<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin),
    frame: &Value,
) {
    ws.send(Message::text(frame.to_string())).await.unwrap();
}

async fn next_text(
    ws: &mut (impl StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin),
) -> String {
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(30), ws.next())
            .await
            .expect("frame in time")
            .expect("open")
            .expect("ok");
        if let Message::Text(text) = msg {
            return text.to_string();
        }
    }
}

/// Frames until one matches; every frame text is kept for the sentinel check.
async fn until(
    ws: &mut (impl StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin),
    all: &mut Vec<String>,
    pred: impl Fn(&Value) -> bool,
) -> Value {
    loop {
        let text = next_text(ws).await;
        all.push(text.clone());
        let frame: Value = serde_json::from_str(&text).unwrap();
        if pred(&frame) {
            return frame;
        }
    }
}

#[tokio::test]
async fn inbox_frames_answer_or_refuse_and_never_echo_a_secret() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeEngine::new(FakeScript::default());
    let cfg = HostConfig {
        data_dir: dir.path().to_path_buf(),
        port: 0,
        ui_token: Some("ui-secret".into()),
        engine: EngineChoice::Fake,
        codex_bin: None,
        claude_bin: None,
        grok_bin: None,
        fx_bin: None,
        antigravity_bin: None,
        exit_on_stdin_close: false,
        owner: Default::default(),
        owner_id: None,
    };
    let running = goat2_host::server::start_with_engine(cfg, Some(Arc::new(fake)))
        .await
        .unwrap();
    let ready = running.ready.clone();
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("{}?token=ui-secret", ready.ws_url))
        .await
        .unwrap();
    let mut all = Vec::new();

    for (req, frame) in [
        (
            "open-machine",
            json!({"type":"open_machine","reqId":"open-machine","clientRequestId":"rc2-open","machine":{"nodeId":"remote","name":"Remote"}}),
        ),
        (
            "interest",
            json!({"type":"set_machine_interest","reqId":"interest","clientRequestId":"rc2-interest","machine":{"nodeId":"remote","name":"Remote"},"level":"visible"}),
        ),
        (
            "remote-start",
            json!({"type":"start_thread","reqId":"remote-start","clientRequestId":"rc2-start","kind":"user","modelSelection":{"instanceId":"codex","model":"example"},"machine":{"nodeId":"remote","name":"Remote"}}),
        ),
        (
            "project-start",
            json!({"type":"start_thread","reqId":"project-start","clientRequestId":"c522-project","kind":"user","modelSelection":{"instanceId":"codex","model":"example"},"projectId":"proj-1"}),
        ),
    ] {
        ws.send(Message::text(frame.to_string())).await.unwrap();
        let res = until(&mut ws, &mut all, |f| {
            f["type"] == "command_result" && f["reqId"] == req
        })
        .await;
        assert_eq!(res["ok"], false, "{res}");
        // P5-W wired start_thread projectId: an unknown project is project_not_found (C5-22).
        let expected = if req == "project-start" {
            "project_not_found"
        } else {
            "not_available"
        };
        assert_eq!(res["error"]["reason"], expected, "{res}");
        assert!(!res.to_string().contains("Remote"), "{res}");
        let mut same = frame.clone();
        same["reqId"] = json!(format!("{req}-same"));
        ws.send(Message::text(same.to_string())).await.unwrap();
        let replay = until(&mut ws, &mut all, |f| {
            f["type"] == "command_result" && f["reqId"] == format!("{req}-same")
        })
        .await;
        assert_eq!(replay["error"], res["error"]);
        assert!(replay.get("value").is_none());
        let mut different = frame;
        different["reqId"] = json!(format!("{req}-different"));
        if different.get("machine").is_some() {
            different["machine"]["name"] = json!("sentinel-secret-arguments");
        } else {
            different["projectId"] = json!("sentinel-secret-arguments");
        }
        ws.send(Message::text(different.to_string())).await.unwrap();
        let conflict = until(&mut ws, &mut all, |f| {
            f["type"] == "command_result" && f["reqId"] == format!("{req}-different")
        })
        .await;
        assert_eq!(
            conflict["error"]["reason"], "idempotency_conflict",
            "{conflict}"
        );
        assert!(!conflict.to_string().contains("sentinel-secret-arguments"));
    }
    // R-D forget_machine: not_available (passing) on a host without the mesh, the same on a resend.
    for (req, frame) in [
        (
            "forget",
            json!({"type":"forget_machine","reqId":"forget","clientRequestId":"rd-forget","nodeId":"device-a"}),
        ),
        (
            "forget-same",
            json!({"type":"forget_machine","reqId":"forget-same","clientRequestId":"rd-forget","nodeId":"device-a"}),
        ),
        (
            "trust",
            json!({"type":"trust_machine","reqId":"trust","clientRequestId":"rd-trust","penNodeId":"bbbbbbbbbbbbbbbbbbbbbbbbbb","deviceId":"device-a"}),
        ),
        (
            "trust-same",
            json!({"type":"trust_machine","reqId":"trust-same","clientRequestId":"rd-trust","penNodeId":"bbbbbbbbbbbbbbbbbbbbbbbbbb","deviceId":"device-a"}),
        ),
        // R-D phones: a test host has no Pen registration, so an invite passes (not_available), the same on a resend
        (
            "invite",
            json!({"type":"create_phone_invite","reqId":"invite","clientRequestId":"rd-invite"}),
        ),
        (
            "invite-same",
            json!({"type":"create_phone_invite","reqId":"invite-same","clientRequestId":"rd-invite"}),
        ),
    ] {
        ws.send(Message::text(frame.to_string())).await.unwrap();
        let res = until(&mut ws, &mut all, |f| {
            f["type"] == "command_result" && f["reqId"] == req
        })
        .await;
        assert_eq!(res["error"]["reason"], "not_available", "{res}");
    }
    // cancel_phone_invite: this host keeps a phone list, and an invite id that is not its live invite changes
    // nothing and succeeds (R-D contract: cancelling is idempotent), the same on a resend
    for req in ["cancel", "cancel-same"] {
        let frame = json!({"type":"cancel_phone_invite","reqId":req,"clientRequestId":"rd-cancel","inviteId":"0Fh_z1uKAGoODu_-"});
        ws.send(Message::text(frame.to_string())).await.unwrap();
        let res = until(&mut ws, &mut all, |f| {
            f["type"] == "command_result" && f["reqId"] == req
        })
        .await;
        assert_eq!(res["ok"], true, "{res}");
    }
    for (kind, app) in [
        ("list_computer_use_apps", None),
        ("revoke_computer_use_app", Some("Notes")),
    ] {
        for req in ["c547-first", "c547-again"] {
            let mut frame =
                json!({"type":kind,"reqId":req,"clientRequestId":kind,"threadId":"thread-1"});
            if let Some(app) = app {
                frame["app"] = json!(app);
            }
            ws.send(Message::text(frame.to_string())).await.unwrap();
            let res = until(&mut ws, &mut all, |f| {
                f["type"] == "command_result" && f["reqId"] == req
            })
            .await;
            assert_eq!(res["error"]["reason"], "not_available", "{res}");
        }
    }
    // A read's reservation conflicts with changed arguments and with a revoke in either order.
    for (req, kind, key, thread, app) in [
        (
            "c547-other",
            "list_computer_use_apps",
            "list_computer_use_apps",
            "thread-2",
            false,
        ),
        (
            "c547-read-revoke",
            "revoke_computer_use_app",
            "list_computer_use_apps",
            "thread-1",
            true,
        ),
        (
            "c547-revoke-read",
            "list_computer_use_apps",
            "revoke_computer_use_app",
            "thread-1",
            false,
        ),
    ] {
        let mut frame = json!({"type":kind,"reqId":req,"clientRequestId":key,"threadId":thread});
        if app {
            frame["app"] = json!("Notes");
        }
        ws.send(Message::text(frame.to_string())).await.unwrap();
        let res = until(&mut ws, &mut all, |f| {
            f["type"] == "command_result" && f["reqId"] == req
        })
        .await;
        assert_eq!(res["error"]["reason"], "idempotency_conflict", "{res}");
    }
    // C5-36: a first message's attachments must be uploads (tests/attachment_upload.rs): an id
    // nothing uploaded is attachment_not_uploaded, checked before any thread is made
    let frame = json!({"type":"start_thread","reqId":"start-attached","clientRequestId":"c536-start","kind":"user",
        "text":"see attached","attachments":[{"type":"file","id":"att-1","name":"notes.txt","mimeType":"text/plain","sizeBytes":12}]});
    ws.send(Message::text(frame.to_string())).await.unwrap();
    let res = until(&mut ws, &mut all, |f| {
        f["type"] == "command_result" && f["reqId"] == "start-attached"
    })
    .await;
    assert_eq!(res["error"]["reason"], "attachment_not_uploaded", "{res}");
    // C5-38: computer use permissions. On supported OSes (macOS, Windows, Linux — see
    // `goat2_host::cua::status::serves`) the host answers (P3-U, crate::cua::status) and a
    // resend under the same key asks again: a read, never a replay of a cached answer; the key is
    // reserved, so another command under it conflicts. Elsewhere it passes as not_available.
    let serves_cua = goat2_host::cua::status::serves();
    let expected_platform = match std::env::consts::OS {
        "windows" => "windows",
        "linux" => "linux",
        _ => "macos",
    };
    let mut checked = Vec::new();
    for req in ["cup", "cup-same"] {
        ws.send(Message::text(
            json!({"type":"computer_use_permissions","reqId":req,"clientRequestId":"c538"})
                .to_string(),
        ))
        .await
        .unwrap();
        let res = until(&mut ws, &mut all, |f| {
            f["type"] == "command_result" && f["reqId"] == req
        })
        .await;
        if serves_cua {
            let answer = &res["value"]["computerUsePermissions"];
            assert_eq!(answer["platform"], expected_platform, "{res}");
            assert!(answer["state"].is_string(), "{res}");
            assert!(res["value"]["deduped"].is_null(), "{res}");
            checked.push(answer["checkedAt"].as_u64().expect("checkedAt"));
        } else {
            assert_eq!(res["error"]["reason"], "not_available", "{res}");
        }
    }
    if serves_cua {
        assert!(checked[1] >= checked[0], "{checked:?}");
        ws.send(Message::text(
            json!({"type":"create_phone_invite","reqId":"cup-other","clientRequestId":"c538"})
                .to_string(),
        ))
        .await
        .unwrap();
        let other = until(&mut ws, &mut all, |f| {
            f["type"] == "command_result" && f["reqId"] == "cup-other"
        })
        .await;
        assert_eq!(other["error"]["reason"], "idempotency_conflict", "{other}");
    }
    // get_thread_workspace_status answers (P5-W A4): missing thread reports state "none", and
    // identical repeats with the same key re-read cleanly without caching.
    for attempt in 0..2 {
        let req = format!("get_thread_workspace_status-{attempt}");
        ws.send(Message::text(
            json!({
                "type": "get_thread_workspace_status",
                "reqId": req,
                "clientRequestId": "get_thread_workspace_status",
                "threadId": "t"
            })
            .to_string(),
        ))
        .await
        .unwrap();
        let response = until(&mut ws, &mut all, |f| {
            f["type"] == "command_result" && f["reqId"] == req
        })
        .await;
        assert_eq!(response["ok"], true, "{response}");
        assert_eq!(
            response["value"]["threadWorkspaceStatus"],
            json!({
                "threadId": "t",
                "state": "none",
                "worktreePath": null,
                "branch": null,
                "snapshot": null
            }),
            "{response}"
        );
    }
    // restore_thread_workspace answers (P5-W A4): missing thread is refused thread_not_found
    // (a passing refusal, so the same key runs again rather than replaying a cached failure).
    for attempt in 0..2 {
        let req = format!("restore_thread_workspace-{attempt}");
        ws.send(Message::text(
            json!({
                "type": "restore_thread_workspace",
                "reqId": req,
                "clientRequestId": "restore_thread_workspace",
                "threadId": "t",
                "mode": "restore"
            })
            .to_string(),
        ))
        .await
        .unwrap();
        let response = until(&mut ws, &mut all, |f| {
            f["type"] == "command_result" && f["reqId"] == req
        })
        .await;
        assert_eq!(response["ok"], false, "{response}");
        assert_eq!(response["error"]["code"], "not_found", "{response}");
        assert_eq!(
            response["error"]["reason"], "thread_not_found",
            "{response}"
        );
    }
    // list_worktrees answers (P5-W): no project, so an empty inventory, each use scanned again.
    for attempt in 0..2 {
        let req = format!("list-{attempt}");
        ws.send(Message::text(
            json!({"type":"list_worktrees","reqId":req,"clientRequestId":"list_worktrees"})
                .to_string(),
        ))
        .await
        .unwrap();
        let response = until(&mut ws, &mut all, |f| {
            f["type"] == "command_result" && f["reqId"] == req
        })
        .await;
        assert_eq!(response["ok"], true, "{response}");
        assert_eq!(
            response["value"]["worktreeInventory"],
            json!({"worktrees": [], "snapshots": [], "truncated": false}),
            "{response}"
        );
    }
    // remove_worktree answers (P5-W): a path that is no worktree is refused not_a_worktree, a
    // passing refusal, so the same key is refused again rather than replayed as cached.
    for attempt in 0..2 {
        let req = format!("remove-{attempt}");
        ws.send(Message::text(json!({"type":"remove_worktree","reqId":req,"clientRequestId":"remove_worktree","path":"/repo/worktree"}).to_string())).await.unwrap();
        let response = until(&mut ws, &mut all, |f| {
            f["type"] == "command_result" && f["reqId"] == req
        })
        .await;
        assert_eq!(response["error"]["reason"], "not_a_worktree", "{response}");
    }
    ws.send(Message::text(json!({"type":"remove_worktree","reqId":"list-as-remove","clientRequestId":"list_worktrees","path":"/repo/worktree"}).to_string())).await.unwrap();
    let as_remove = until(&mut ws, &mut all, |f| {
        f["type"] == "command_result" && f["reqId"] == "list-as-remove"
    })
    .await;
    assert_eq!(
        as_remove["error"]["reason"], "idempotency_conflict",
        "{as_remove}"
    );
    ws.send(Message::text(json!({"type":"list_worktrees","reqId":"list-other-repo","clientRequestId":"list_worktrees","repo":"/another"}).to_string())).await.unwrap();
    let other_repo = until(&mut ws, &mut all, |f| {
        f["type"] == "command_result" && f["reqId"] == "list-other-repo"
    })
    .await;
    assert_eq!(
        other_repo["error"]["reason"], "idempotency_conflict",
        "{other_repo}"
    );
    for (kind, field) in [("list_worktrees", "repo"), ("remove_worktree", "path")] {
        let req = format!("{kind}-long-path");
        let mut request = json!({"type":kind,"reqId":req,"clientRequestId":req});
        request[field] = json!(format!("/{}", "x".repeat(4096)));
        ws.send(Message::text(request.to_string())).await.unwrap();
        let result = until(&mut ws, &mut all, |f| {
            f["type"] == "command_result" && f["reqId"] == req
        })
        .await;
        assert_eq!(result["error"]["reason"], "invalid_request", "{result}");
        assert_eq!(
            result["error"]["message"], "worktree path is too long",
            "{result}"
        );
    }
    // A workspace status read reserves its key with its arguments (C5-37 review P1): the same key
    // for another thread, or for a command, is an idempotency_conflict; an identical read reran above.
    ws.send(Message::text(json!({"type":"get_thread_workspace_status","reqId":"status-other","clientRequestId":"get_thread_workspace_status","threadId":"another"}).to_string())).await.unwrap();
    let other_status = until(&mut ws, &mut all, |f| {
        f["type"] == "command_result" && f["reqId"] == "status-other"
    })
    .await;
    assert_eq!(
        other_status["error"]["reason"], "idempotency_conflict",
        "{other_status}"
    );
    ws.send(Message::text(json!({"type":"run_storage_cleanup","reqId":"status-as-run","clientRequestId":"get_thread_workspace_status"}).to_string())).await.unwrap();
    let as_run = until(&mut ws, &mut all, |f| {
        f["type"] == "command_result" && f["reqId"] == "status-as-run"
    })
    .await;
    assert_eq!(
        as_run["error"]["reason"], "idempotency_conflict",
        "{as_run}"
    );
    // P5-W A2b: run_storage_cleanup answers with the run's report (no project: no entries).
    ws.send(Message::text(json!({"type":"run_storage_cleanup","reqId":"run-1","clientRequestId":"run_storage_cleanup"}).to_string())).await.unwrap();
    let run = until(&mut ws, &mut all, |f| {
        f["type"] == "command_result" && f["reqId"] == "run-1"
    })
    .await;
    assert_eq!(run["ok"], true, "{run}");
    assert_eq!(
        run["value"]["storageCleanupReport"]["trigger"], "manual",
        "{run}"
    );
    ws.send(Message::text(json!({"type":"get_thread_workspace_status","reqId":"run-as-status","clientRequestId":"run_storage_cleanup","threadId":"t"}).to_string())).await.unwrap();
    let as_status = until(&mut ws, &mut all, |f| {
        f["type"] == "command_result" && f["reqId"] == "run-as-status"
    })
    .await;
    assert_eq!(
        as_status["error"]["reason"], "idempotency_conflict",
        "{as_status}"
    );
    ws.send(Message::text(
        json!({"type":"subscribe_storage_cleanup","subId":"cleanup"}).to_string(),
    ))
    .await
    .unwrap();
    // P5-W A1/A2b: the feed answers with the latest report: the manual run's above.
    let cleanup = until(&mut ws, &mut all, |f| f["subId"] == "cleanup").await;
    assert_eq!(cleanup["type"], "storage_cleanup_report", "{cleanup}");
    assert_eq!(cleanup["report"]["trigger"], "manual", "{cleanup}");
    // Lane WC: then the latest run (that manual run, finished) in its own frame, after the report.
    let last_run = until(&mut ws, &mut all, |f| f["subId"] == "cleanup").await;
    assert_eq!(last_run["type"], "storage_cleanup_run", "{last_run}");
    assert_eq!(last_run["run"]["state"], "finished", "{last_run}");
    assert_eq!(last_run["run"]["trigger"], "manual", "{last_run}");
    // A background run answers with the run it accepted; its end follows on the feed.
    ws.send(Message::text(json!({"type":"run_storage_cleanup","reqId":"run-bg","clientRequestId":"run_storage_cleanup_bg","background":true}).to_string())).await.unwrap();
    let bg = until(&mut ws, &mut all, |f| {
        f["type"] == "command_result" && f["reqId"] == "run-bg"
    })
    .await;
    assert_eq!(bg["ok"], true, "{bg}");
    let bg_id = bg["value"]["storageCleanupRun"]["runId"].clone();
    assert!(bg_id.is_string(), "{bg}");
    assert_ne!(bg_id, last_run["run"]["runId"], "{bg}");
    assert_eq!(
        bg["value"]["storageCleanupReport"]["trigger"], "manual",
        "the latest finished report: {bg}"
    );
    let ended = until(&mut ws, &mut all, |f| {
        f["type"] == "storage_cleanup_run"
            && f["subId"] == "cleanup"
            && f["run"]["runId"] == bg_id
            && f["run"]["state"] == "finished"
    })
    .await;
    assert!(ended["run"]["error"].is_null(), "{ended}");
    // Update merges nullable storage fields and custom rules, then null clears the override.
    ws.send(Message::text(json!({"type":"update_settings","reqId":"cleanup-update","clientRequestId":"cleanup-update","storageCleanup":{"worktreeAfterDays":null},"worktreeCleanup":{"mode":"custom","rules":{"worktreeOnMerge":false}}}).to_string())).await.unwrap();
    let updated = until(&mut ws, &mut all, |f| {
        f["type"] == "command_result" && f["reqId"] == "cleanup-update"
    })
    .await;
    assert_eq!(updated["ok"], true, "{updated}");
    ws.send(Message::text(
        json!({"type":"subscribe_settings","subId":"cleanup-settings"}).to_string(),
    ))
    .await
    .unwrap();
    let settings = until(&mut ws, &mut all, |f| {
        f["type"] == "settings" && f["subId"] == "cleanup-settings"
    })
    .await;
    assert!(settings["settings"]["storageCleanup"]["worktreeAfterDays"].is_null());
    assert_eq!(
        settings["settings"]["storageCleanup"]["worktreeKeepRecent"],
        15
    );
    assert_eq!(
        settings["settings"]["worktreeCleanup"]["rules"]["worktreeOnMerge"],
        false
    );
    assert!(settings["settings"]["worktreeCleanup"]["rules"]["worktreeAfterDays"].is_null());
    ws.send(Message::text(json!({"type":"update_settings","reqId":"cleanup-clear","clientRequestId":"cleanup-clear","worktreeCleanup":null}).to_string())).await.unwrap();
    let cleared = until(&mut ws, &mut all, |f| {
        f["type"] == "command_result" && f["reqId"] == "cleanup-clear"
    })
    .await;
    assert_eq!(cleared["ok"], true, "{cleared}");
    ws.send(Message::text(
        json!({"type":"subscribe_settings","subId":"cleanup-cleared"}).to_string(),
    ))
    .await
    .unwrap();
    let settings = until(&mut ws, &mut all, |f| {
        f["type"] == "settings" && f["subId"] == "cleanup-cleared"
    })
    .await;
    assert!(settings["settings"].get("worktreeCleanup").is_none());
    // C5-36: attachment uploads are served (tests/attachment_upload.rs); a thread this host does
    // not hold is thread_not_found, the same on a resend
    for req in ["upload", "upload-same"] {
        let frame = json!({"type":"create_attachment_upload_url","reqId":req,"clientRequestId":"c536-upload","threadId":"t1",
            "attachment":{"type":"file","name":"notes.txt","mimeType":"text/plain","sizeBytes":12}});
        ws.send(Message::text(frame.to_string())).await.unwrap();
        let res = until(&mut ws, &mut all, |f| {
            f["type"] == "command_result" && f["reqId"] == req
        })
        .await;
        assert_eq!(res["error"]["reason"], "thread_not_found", "{res}");
    }
    // R-D phones slice 3b: an answer for a pairing that does not wait is pairing_not_found, replayed on a resend
    for req in ["answer", "answer-same"] {
        let frame = json!({"type":"answer_phone_pairing","reqId":req,"clientRequestId":"rd-answer","pairingId":"cccccccccccccccccccccccccc","accept":false});
        ws.send(Message::text(frame.to_string())).await.unwrap();
        let res = until(&mut ws, &mut all, |f| {
            f["type"] == "command_result" && f["reqId"] == req
        })
        .await;
        assert_eq!(res["error"]["reason"], "pairing_not_found", "{res}");
    }
    // R-D phones slice 3b: this host keeps a phone list, so remove_phones is served (an id not listed is ignored)
    // and a resend with the same clientRequestId gets the same answer.
    for req in ["remove", "remove-same"] {
        let frame = json!({"type":"remove_phones","reqId":req,"clientRequestId":"rd-remove","phoneIds":["aaaaaaaaaaaaaaaaaaaaaaaaaa"]});
        ws.send(Message::text(frame.to_string())).await.unwrap();
        let res = until(&mut ws, &mut all, |f| {
            f["type"] == "command_result" && f["reqId"] == req
        })
        .await;
        assert_eq!(res["ok"], true, "{res}");
    }
    // and the local UI's phone feed: the whole list (none on a fresh host)
    ws.send(Message::text(
        json!({"type":"subscribe_phones","subId":"phones"}).to_string(),
    ))
    .await
    .unwrap();
    let phones = until(&mut ws, &mut all, |f| f["type"] == "phones").await;
    assert_eq!(phones["subId"], "phones");
    assert_eq!(phones["phones"], json!([]));

    // Lane E's inbox feed: the host's open items at once (none on a fresh host).
    ws.send(Message::text(
        json!({"type":"subscribe_inbox","subId":"inbox"}).to_string(),
    ))
    .await
    .unwrap();
    let inbox = until(&mut ws, &mut all, |f| f["subId"] == "inbox").await;
    assert_eq!(inbox["type"], "inbox", "{inbox}");
    assert_eq!(inbox["items"], json!([]), "{inbox}");
    ws.send(Message::text(
        json!({"type":"subscribe_attention","subId":"att","afterSequence":3}).to_string(),
    ))
    .await
    .unwrap();
    // Lane E's attention feed: accepted (no refusal); a fresh host has no event after 3, so no
    // frame comes for it before the next answer.
    tokio::time::sleep(Duration::from_millis(200)).await;
    ws.send(Message::text(
        json!({"type":"subscribe_inbox","subId":"barrier"}).to_string(),
    ))
    .await
    .unwrap();
    until(&mut ws, &mut all, |f| f["subId"] == "barrier").await;
    let to_att = |f: &String| serde_json::from_str::<Value>(f).is_ok_and(|v| v["subId"] == "att");
    assert!(!all.iter().any(to_att), "{all:?}");

    // Lane R-E's fleet feed: this device alone, online, with its real reading once it is taken.
    ws.send(Message::text(
        json!({"type":"subscribe_fleet","subId":"fleet"}).to_string(),
    ))
    .await
    .unwrap();
    let fleet = until(&mut ws, &mut all, |f| {
        f["type"] == "fleet"
            && f["subId"] == "fleet"
            && f["snapshot"]["machines"][0]["sample"].is_object()
    })
    .await;
    let parsed: goat2_contracts::HostFrame = serde_json::from_value(fleet.clone()).unwrap();
    let goat2_contracts::HostFrame::Fleet { snapshot, .. } = parsed else {
        panic!("{fleet}")
    };
    assert_eq!(snapshot.machines.len(), 1, "{fleet}");
    let machine = &snapshot.machines[0];
    assert_eq!(machine.status.state, goat2_contracts::MachineState::Online);
    assert_eq!(
        machine.status.version.as_deref(),
        Some(goat2_host::server::version().as_str())
    );
    assert!(!machine.status.machine.name.is_empty());
    // The id is the persisted device id (v1 environment-id in the data dir), not the hostname.
    let device_id = std::fs::read_to_string(dir.path().join("environment-id")).unwrap();
    assert_eq!(machine.status.machine.node_id, device_id.trim());
    if cfg!(any(target_os = "macos", target_os = "linux")) {
        let sample = machine.sample.as_ref().unwrap();
        assert!(sample.cpu_percent <= 100, "{fleet}");
        assert!(sample.memory_total_bytes > 0, "{fleet}");
        assert!(
            sample.memory_used_bytes <= sample.memory_total_bytes,
            "{fleet}"
        );
        assert!(sample.load_per_core.is_some(), "{fleet}");
        assert!(sample.disk.total_bytes > 0, "{fleet}");
        assert_eq!(sample.admission.running, 0, "{fleet}");
    }

    // Lane E's host status feed: the whole value at once (no fixed run cap on the real host).
    ws.send(Message::text(
        json!({"type":"subscribe_host_status","subId":"host"}).to_string(),
    ))
    .await
    .unwrap();
    let status = until(&mut ws, &mut all, |f| {
        f["type"] == "host_status" && f["subId"] == "host"
    })
    .await;
    assert!(status["pressure"]["level"].is_string(), "{status}");
    assert!(status["disk"]["totalBytes"].as_u64().is_some(), "{status}");
    assert!(status["admission"]["maxRuns"].is_null(), "{status}");
    assert_eq!(status["admission"]["running"], 0, "{status}");
    // this host serves subscribe_phones (above), so host_status says so: the desktop's pairing controls key on it
    assert_eq!(status["phones"]["max"], 8, "{status}");
    if goat2_host::keep_awake::supports_keep_awake(std::env::consts::OS) {
        assert_eq!(status["keepAwakeWhileAgentsWork"], true, "{status}");
    } else {
        assert!(status.get("keepAwakeWhileAgentsWork").is_none(), "{status}");
    }

    // Host settings are served (lane E): the default at once, a change pushed after it.
    ws.send(Message::text(
        json!({"type":"subscribe_settings","subId":"set"}).to_string(),
    ))
    .await
    .unwrap();
    let first = until(&mut ws, &mut all, |f| {
        f["type"] == "settings" && f["subId"] == "set"
    })
    .await;
    assert_eq!(first["settings"]["goatBotAlerts"], "needs_you", "{first}");
    assert_eq!(
        first["settings"]["newWorktreesStartFromOrigin"], true,
        "{first}"
    );
    assert_eq!(
        first["settings"]["textGenerationModelSelection"]["model"], "gpt-6-luna",
        "{first}"
    );
    ws.send(Message::text(
        json!({"type":"update_settings","reqId":"u1","clientRequestId":"cu1","goatBotAlerts":"off",
            "newWorktreesStartFromOrigin":false, "threadTitleInstructions":"  Be brief "})
        .to_string(),
    ))
    .await
    .unwrap();
    let res = until(&mut ws, &mut all, |f| {
        f["type"] == "command_result" && f["reqId"] == "u1"
    })
    .await;
    assert_eq!(res["ok"], true, "{res}");
    let changed = until(&mut ws, &mut all, |f| {
        f["type"] == "settings" && f["subId"] == "set" && f["settings"]["goatBotAlerts"] == "off"
    })
    .await;
    assert_eq!(changed["settings"]["goatBotAlerts"], "off");
    assert_eq!(
        changed["settings"]["newWorktreesStartFromOrigin"], false,
        "{changed}"
    );
    assert_eq!(
        changed["settings"]["threadTitleInstructions"], "Be brief",
        "{changed}"
    );
    let saved = std::fs::read_to_string(dir.path().join("settings.json")).unwrap();
    assert!(saved.contains("\"off\""), "{saved}");
    assert!(
        saved.contains("\"newWorktreesStartFromOrigin\": false")
            || saved.contains("\"newWorktreesStartFromOrigin\":false"),
        "{saved}"
    );

    // A real answer to a missing request, twice with the same clientRequestId: refused both times
    // with not_found and never cached under that id (a cached reply would come back deduped).
    for req in ["a1", "a2"] {
        ws.send(Message::text(
            json!({"type":"answer_secret_request","reqId":req,"clientRequestId":"ca","threadId":"t1",
                "requestId":"rq1","answer":{"type":"save","secret":SENTINEL}})
            .to_string(),
        ))
        .await
        .unwrap();
        let res = until(&mut ws, &mut all, |f| {
            f["type"] == "command_result" && f["reqId"] == req
        })
        .await;
        assert_eq!(res["ok"], false, "{res}");
        assert_eq!(res["error"]["reason"], "not_found", "{res}");
        assert!(
            res.get("value").is_none_or(|v| v.get("deduped").is_none()),
            "{res}"
        );
    }
    // Malformed: the answer type is wrong, and the sentinel sits in a field serde rejects.
    ws.send(Message::text(
        json!({"type":"answer_secret_request","reqId":"a3","clientRequestId":"cb","threadId":"t1",
            "requestId":"rq1","answer":{"type":"save","secret":SENTINEL,"extra":SENTINEL}})
        .to_string(),
    ))
    .await
    .unwrap();
    let bad = until(&mut ws, &mut all, |f| {
        f["type"] == "error" && f["code"] == "bad_frame"
    })
    .await;
    assert_eq!(
        bad["message"], "not a valid answer_secret_request frame",
        "{bad}"
    );

    for text in &all {
        assert!(
            !text.contains(SENTINEL),
            "a frame echoed the secret: {text}"
        );
    }
}

#[tokio::test]
async fn an_invalid_device_id_turns_the_fleet_feed_off_with_its_reason() {
    let dir = tempfile::tempdir().unwrap();
    // A hand-edited id lane C refuses: never rewritten, the feed says why it is off.
    std::fs::write(dir.path().join("environment-id"), "not a valid id\n").unwrap();
    let cfg = HostConfig {
        data_dir: dir.path().to_path_buf(),
        port: 0,
        ui_token: Some("ui-secret".into()),
        engine: EngineChoice::Fake,
        codex_bin: None,
        claude_bin: None,
        grok_bin: None,
        fx_bin: None,
        antigravity_bin: None,
        exit_on_stdin_close: false,
        owner: Default::default(),
        owner_id: None,
    };
    let fake = FakeEngine::new(FakeScript::default());
    let running = goat2_host::server::start_with_engine(cfg, Some(Arc::new(fake)))
        .await
        .unwrap();
    let (mut ws, _) =
        tokio_tungstenite::connect_async(format!("{}?token=ui-secret", running.ready.ws_url))
            .await
            .unwrap();
    ws.send(Message::text(
        json!({"type":"subscribe_fleet","subId":"fleet"}).to_string(),
    ))
    .await
    .unwrap();
    let mut all = Vec::new();
    let err = until(&mut ws, &mut all, |f| f["subId"] == "fleet").await;
    assert_eq!(err["type"], "error", "{err}");
    assert_eq!(err["code"], "not_available", "{err}");
    assert!(
        err["message"].as_str().unwrap().contains("device id"),
        "{err}"
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("environment-id")).unwrap(),
        "not a valid id\n"
    );
}

/// C5-23 served by P3-F: browse_directory lists a folder through the real host; a missing folder
/// refuses without echoing the path; the key is reserved like a workspace read (an identical repeat
/// runs again, other arguments on it are a conflict).
#[tokio::test]
async fn browse_directory_lists_a_folder_and_never_echoes_a_missing_path() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeEngine::new(FakeScript::default());
    let cfg = HostConfig {
        data_dir: dir.path().to_path_buf(),
        port: 0,
        ui_token: Some("ui-secret".into()),
        engine: EngineChoice::Fake,
        codex_bin: None,
        claude_bin: None,
        grok_bin: None,
        fx_bin: None,
        antigravity_bin: None,
        exit_on_stdin_close: false,
        owner: Default::default(),
        owner_id: None,
    };
    let running = goat2_host::server::start_with_engine(cfg, Some(Arc::new(fake)))
        .await
        .unwrap();
    let ready = running.ready.clone();
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("{}?token=ui-secret", ready.ws_url))
        .await
        .unwrap();
    let mut all = Vec::new();
    let work = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(work.path()).unwrap();
    std::fs::create_dir(root.join("alpha")).unwrap();
    std::fs::create_dir(root.join("beta")).unwrap();
    let root = root.to_str().unwrap().to_owned();
    let mut ask = async |req: &str, key: &str, partial: &str| {
        let frame = json!({"type":"browse_directory","reqId":req,"clientRequestId":key,"partialPath":partial});
        ws.send(Message::text(frame.to_string())).await.unwrap();
        until(&mut ws, &mut all, |f| {
            f["type"] == "command_result" && f["reqId"] == req
        })
        .await
    };
    let listed = ask("browse-1", "c523-browse", &format!("{root}/")).await;
    assert_eq!(listed["ok"], true, "{listed}");
    assert_eq!(
        listed["value"]["directoryBrowse"]["parentPath"],
        root.as_str()
    );
    let names: Vec<_> = listed["value"]["directoryBrowse"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["name"].clone())
        .collect();
    assert_eq!(names, [json!("alpha"), json!("beta")]);
    std::fs::create_dir(std::path::Path::new(&root).join("gamma")).unwrap();
    let again = ask("browse-2", "c523-browse", &format!("{root}/")).await;
    assert_eq!(
        again["value"]["directoryBrowse"]["entries"]
            .as_array()
            .map(Vec::len),
        Some(3),
        "{again}"
    );
    let other = ask("browse-3", "c523-browse", "~/").await;
    assert_eq!(other["error"]["reason"], "idempotency_conflict", "{other}");
    let missing = ask("browse-4", "c523-missing", "~/sentinel-secret-folder/").await;
    assert_eq!(missing["ok"], false, "{missing}");
    assert_eq!(missing["error"]["reason"], "path_missing", "{missing}");
    assert!(
        !missing.to_string().contains("sentinel-secret-folder"),
        "{missing}"
    );
}
