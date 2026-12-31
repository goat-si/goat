//! Which id counts when: steers, later turns, restarts, wrong ids, and what a caller is told.

use goat2_contracts::{InputMode, ThreadId};
use goat2_host::auth::ClientTokenMode;
use serde_json::{Value, json};

use super::rig::{Rig, eventually, report};

#[tokio::test]
async fn a_steer_stays_in_its_turn_and_the_next_turn_has_an_id_of_its_own() {
    let (rig, token) = Rig::shared().await;
    let thread = rig.start("aside", "steer").await;
    let id = rig.goat_turn(&thread);
    rig.say(&thread, "also this", InputMode::Steer).await;
    eventually("the steer arrived", || {
        !rig.aside.steer_inputs(&thread).is_empty()
    })
    .await;
    assert_eq!(rig.goat_turn(&thread), id);
    rig.ok_in(&token, &id, "queue.list", json!({})).await;

    let thread = rig.start("aside", "again").await;
    let id = rig.goat_turn(&thread);
    rig.finish(&thread).await;
    rig.say(&thread, "next", InputMode::Followup).await;
    rig.runs(&thread).await;
    let next = rig.goat_turn(&thread);
    assert_ne!(next, id);
    rig.is_no_turn(&token, json!(id), "the id of the turn before")
        .await;
    rig.ok_in(&token, &next, "queue.list", json!({})).await;
}

#[tokio::test]
async fn a_wrong_id_runs_nothing_even_when_one_turn_runs() {
    let (rig, token) = Rig::shared().await;
    let worker = rig.worker("only").await;
    let id = rig.goat_turn(&worker);
    for wrong in [
        json!(""),
        json!("goat-turn-"),
        json!("none"),
        json!(format!("{id}0")),
        json!(id.replace("goat-turn-", "")),
        json!(format!("goat-turn-{}", "0".repeat(32))),
        json!(worker),
        Value::Null,
        json!(7),
        json!([id]),
        json!({ "id": id }),
    ] {
        rig.is_no_turn(&token, wrong.clone(), &wrong.to_string())
            .await;
    }
    // Inside args nothing would read it, so the call must not go on as an outside client's.
    for key in ["args", "arguments", "input"] {
        let mut arguments = json!({ "path": "thread.launch" });
        arguments[key] = json!({ "title": "x", "clientRequestId": "x", "goatTurn": id });
        let mut in_both = arguments.clone();
        in_both["goatTurn"] = json!(id);
        for arguments in [arguments, in_both] {
            let refused = rig.tool(&token, "goat_call", arguments, &[]).await.value;
            assert_eq!(refused["error"]["reason"], "goat_turn_invalid", "{refused}");
            assert!(!refused.to_string().contains(&id), "{refused}");
        }
    }
    assert_eq!(rig.reported(&worker), None);
}

#[tokio::test]
async fn after_a_restart_an_old_id_runs_nothing_and_the_connection_still_works() {
    let (rig, token) = Rig::shared().await;
    let thread = rig.start("aside", "before").await;
    let id = rig.goat_turn(&thread);
    let session = rig.connect(&token, "aside-browser").await.expect("an id");
    let before = rig.tools(&token, Some(&session)).await;

    let rig = rig.restart().await;
    rig.is_no_turn(&token, json!(id), "the host restarted")
        .await;
    assert_eq!(rig.tools(&token, Some(&session)).await, before);
    let worker = rig.worker("after").await;
    let same_connection = [("mcp-session-id", session.as_str())];
    let arguments = json!({ "path": "thread.report_result", "args": report("after"),
        "goatTurn": rig.goat_turn(&worker) });
    let ok = rig
        .tool(&token, "goat_call", arguments, &same_connection)
        .await
        .value;
    assert_eq!(ok["status"], "ok", "{ok}");
    assert_eq!(rig.reported(&worker).as_deref(), Some("after"));
    // The session id of the connection never says who calls.
    rig.is_outside_with(&token, None, &same_connection, "only a session id")
        .await;
}

#[tokio::test]
async fn a_write_that_names_no_turn_is_told_so_while_an_aside_turn_runs() {
    let rig = Rig::new().await;
    let (token, _) = rig.token(ClientTokenMode::FullAccess, None);
    let (weaker, _) = rig.token(ClientTokenMode::Auto, None);
    rig.share(Some("true")).await;
    let project = rig.project().await;
    let launch = |key: &str| {
        let args = json!({ "title": key, "projectId": project, "runtimeMode": "full-access",
            "clientRequestId": key });
        json!({ "path": "thread.launch", "args": args })
    };
    let quiet = rig.tool(&token, "goat_call", launch("quiet"), &[]).await;
    assert_eq!(quiet.notes, Vec::<String>::new(), "no turn runs");

    let one = rig.start("aside", "one").await;
    let two = rig.start("aside", "two").await;
    let told = rig.tool(&token, "goat_call", launch("told"), &[]).await;
    assert_eq!(told.value["status"], "ok", "{}", told.value);
    let launched = ThreadId::from(told.value["value"]["threadId"].as_str().unwrap());
    let card = rig.host.store().card(&launched).unwrap();
    assert!(card.launched_by.is_none(), "{:?}", card.launched_by);
    let refused = json!({ "path": "task.create", "args": { "task": "x", "clientRequestId": "r" } });
    let refused = rig.tool(&token, "goat_call", refused, &[]).await;
    for answer in [&told, &refused] {
        let [note] = &answer.notes[..] else {
            panic!("one note: {:?}", answer.notes)
        };
        assert!(
            note.contains("outside") && note.contains("goatTurn"),
            "{note}"
        );
        for secret in [one.as_str(), two.as_str(), "goat-turn-", "2"] {
            assert!(!note.contains(secret), "{note}");
        }
    }
    // A read changes nothing, and a client that could not act as a thread gets no hint.
    let read = json!({ "path": "thread.list", "args": {} });
    assert!(
        rig.tool(&token, "goat_call", read, &[])
            .await
            .notes
            .is_empty()
    );
    let weaker = rig.tool(&weaker, "goat_call", launch("weak"), &[]).await;
    assert!(weaker.notes.is_empty(), "{:?}", weaker.notes);
    // The call that names its turn is the thread's.
    let mut named = launch("named");
    named["goatTurn"] = json!(rig.goat_turn(&one));
    let named = rig.tool(&token, "goat_call", named, &[]).await;
    assert!(named.notes.is_empty(), "{:?}", named.notes);
}

/// The id is gone before the call is checked, keyed, logged or shown to the person.
#[tokio::test]
async fn the_id_is_not_in_keys_or_approval_cards() {
    let (rig, token) = Rig::shared().await;
    let thread = rig.start("aside", "keys").await;
    let id = rig.goat_turn(&thread);
    let task = json!({ "task": format!("look, {id}"), "clientRequestId": "same",
        "target": { "providerInstanceId": "codex", "model": "test-model" } });
    let first = rig.ok_in(&token, &id, "task.create", task.clone()).await;
    let page = json!({ "kind": "markdown", "title": "t", "text": id, "clientRequestId": "page" });
    for (path, args) in [
        (
            "thread.launch",
            json!({ "title": id, "message": id, "clientRequestId": "launch" }),
        ),
        ("artifact.create", page),
        ("thread.read", json!({ "threadId": id })),
        ("nothing.here", json!({ "a": [{ &id: id }] })),
    ] {
        let call = json!({ "path": path, "args": args, "goatTurn": id });
        let answer = rig.tool(&token, "goat_call", call, &[]).await;
        assert!(!answer.value.to_string().contains(&id), "{}", answer.value);
        assert!(answer.notes[0].contains("replaced by a turnref-"), "{path}");
    }
    // A key made from the id is one key in this turn and another one in the next.
    let to = rig.start("codex", "to").await;
    let send = async |id: &str, key: &str| {
        let send = json!({ "threadId": to, "text": "the same", "clientRequestId": key });
        let sent = rig.ok_in(&token, id, "thread.send", send).await;
        sent["value"]["inputId"].as_str().expect("sent").to_owned()
    };
    let digits = id.trim_start_matches("goat-turn-");
    let (key, bare) = (format!("{id}-1"), format!("{digits}-2"));
    let (sent, sent_bare) = (send(&id, &key).await, send(&id, &bare).await);
    assert_eq!(send(&id, &key).await, sent);
    rig.finish(&thread).await;
    rig.say(&thread, "next", InputMode::Followup).await;
    rig.runs(&thread).await;
    // Another id, the same thread, key and arguments: the same call.
    let next = rig.goat_turn(&thread);
    assert_ne!(send(&next, &format!("{next}-1")).await, sent);
    // The same key again in the next turn, with the prefix and without it.
    assert_eq!(
        (send(&next, &key).await, send(&next, &bare).await),
        (sent, sent_bare)
    );
    let again = rig.call_in(&token, &next, "task.create", task).await;
    assert_eq!(
        again["value"]["childThreadId"], first["value"]["childThreadId"],
        "{again}"
    );
    let ask = json!({ "instanceId": "aside", "displayName": "x", "shareActiveThreadMcp": true,
        "clientRequestId": "ask" });
    rig.share(Some("true")).await;
    let asked = rig.call_in(&token, &next, "provider.update", ask).await;
    assert!(!asked.to_string().contains("goat-turn-"), "{asked}");
    let mut files = vec![rig.data_dir()];
    let mut read = 0;
    while let Some(path) = files.pop() {
        if path.is_dir() {
            files.extend(std::fs::read_dir(&path).unwrap().map(|e| e.unwrap().path()));
        } else if let Ok(bytes) = std::fs::read(&path) {
            read += 1;
            let text = String::from_utf8_lossy(&bytes);
            assert!(!text.contains("goat-turn-"), "{}", path.display());
        }
    }
    assert!(read > 0);
}

/// A child of an Aside turn wakes its thread when it ends, as a child of any other engine's turn does.
#[tokio::test]
async fn a_finished_child_wakes_its_aside_parent() {
    for parent_engine in ["aside", "codex"] {
        let (rig, token) = Rig::shared().await;
        let parent = rig.start(parent_engine, "parent").await;
        let task = json!({ "task": "look", "clientRequestId": "child",
            "target": { "providerInstanceId": "codex", "model": "test-model" } });
        let child = if parent_engine == "aside" {
            let id = rig.goat_turn(&parent);
            rig.call_in(&token, &id, "task.create", task).await
        } else {
            let agent = super::agent_token(&rig.codex, &parent);
            rig.call(&agent, "task.create", task).await
        };
        let next = child["value"]["next"].as_str().expect("what comes next");
        assert!(next.contains("Completion wakes this thread"), "{next}");
        let child = ThreadId::from(child["value"]["childThreadId"].as_str().unwrap());
        eventually("the child runs", || rig.codex.active_turn(&child).is_some()).await;
        let engine = if parent_engine == "aside" {
            &rig.aside
        } else {
            &rig.codex
        };
        let before = rig.active_run(&parent);
        assert!(engine.finish_turn(&parent, "waiting"));
        eventually("the parent is idle", || rig.active_run(&parent).is_none()).await;
        assert!(rig.codex.finish_turn(&child, "found it"));
        eventually("the parent runs again", || {
            rig.active_run(&parent).is_some()
        })
        .await;
        assert_ne!(rig.active_run(&parent), before, "{parent_engine}");
    }
}
