//! #7088: the next-prompt suggestion of a thread or a bot chat opened from another machine.

use super::*;
use goat2_host::engine::EngineEvent;

/// A thread of B whose first turn is running.
async fn started(owner: &TestHost, kind: ThreadKind) -> ThreadId {
    let bot = kind == ThreadKind::Bot;
    let mut frame = json!({
        "type": "start_thread", "reqId": "start", "clientRequestId": "start", "kind": kind,
        "title": "Release", "text": "Write the release notes", "cwd": "/tmp",
        "modelSelection": {"instanceId": "codex", "model": "test-model"}
    });
    if bot {
        frame["botId"] = json!("goat");
    }
    let frame: ClientFrame = serde_json::from_value(frame).unwrap();
    owner.host.command(frame).await.unwrap().thread_id.unwrap()
}

/// Ends the thread's running turn; the engine then suggests `text`, as Claude does after its answer.
async fn finish_and_suggest(owner: &TestHost, id: &ThreadId, text: &str) {
    let turn = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(turn) = owner.fake.active_turn(id) {
                return turn;
            }
            // discipline-allow: test-fixed-sleep poll interval of a bounded wait for the fake engine's turn
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the turn started");
    assert!(owner.fake.finish_turn(id, "The release notes are ready."));
    assert!(owner.fake.emit(
        id,
        EngineEvent::PromptSuggestion {
            turn_id: turn,
            text: text.to_owned(),
        },
    ));
}

async fn ask_again(owner: &TestHost, id: &ThreadId, key: &str) {
    let frame: ClientFrame = serde_json::from_value(json!({
        "type": "send_input", "reqId": key, "clientRequestId": key, "threadId": id,
        "text": "Shorten them", "mode": "followup"
    }))
    .unwrap();
    owner.host.command(frame).await.unwrap();
}

async fn set_suggestions(host: &TestHost, on: bool, key: &str) {
    let frame: ClientFrame = serde_json::from_value(json!({
        "type": "update_settings", "reqId": key, "clientRequestId": key, "promptSuggestions": on
    }))
    .unwrap();
    host.host.command(frame).await.unwrap();
}

async fn open(ws: &mut UiSocket, sub: &str, id: &ThreadId, after: Value) -> Value {
    send(ws, json!({"type":"subscribe_thread","subId":sub,"threadId":id,"machine":remote(),"after":after})).await;
    caught_up(ws, sub).await["cursor"].clone()
}

/// The next suggestion frame of `sub`: its text, or None when it says there is none any more.
async fn next_suggestion(ws: &mut UiSocket, sub: &str) -> Option<String> {
    loop {
        let frame = receive(ws).await;
        assert_ne!(frame["type"], "error", "{frame}");
        if frame["subId"] == sub && frame["type"] == "prompt_suggestion" {
            assert_eq!(frame["machine"]["nodeId"], "device-b", "{frame}");
            return frame["suggestion"]["text"].as_str().map(str::to_owned);
        }
    }
}

/// Reads `sub` until the line that renames the thread to `title`; no suggestion may come before it.
async fn no_suggestion_before_rename(ws: &mut UiSocket, sub: &str, title: &str) {
    loop {
        let frame = receive(ws).await;
        assert_ne!(frame["type"], "error", "{frame}");
        if frame["subId"] != sub {
            continue;
        }
        assert_ne!(frame["type"], "prompt_suggestion", "{frame}");
        if frame.to_string().contains(title) {
            return;
        }
    }
}

#[tokio::test]
async fn a_remote_thread_and_a_remote_bot_chat_show_the_suggestion_until_the_next_input() {
    for kind in [ThreadKind::User, ThreadKind::Bot] {
        let mesh = Mesh::new().await;
        let id = started(&mesh.b, kind).await;
        let mut ws = mesh.connect().await;
        open(&mut ws, "s", &id, json!(null)).await;
        finish_and_suggest(&mesh.b, &id, "Post them to the team").await;
        assert_eq!(
            next_suggestion(&mut ws, "s").await.as_deref(),
            Some("Post them to the team")
        );
        // A second view opened later gets it with its replay.
        open(&mut ws, "late", &id, json!(null)).await;
        assert_eq!(
            next_suggestion(&mut ws, "late").await.as_deref(),
            Some("Post them to the team")
        );
        ask_again(&mesh.b, &id, "again").await;
        assert_eq!(next_suggestion(&mut ws, "s").await, None);
        drop(ws);
        mesh.close().await;
    }
}

#[tokio::test]
async fn the_viewing_machine_s_own_setting_hides_the_suggestions_of_other_machines() {
    let mesh = Mesh::new().await;
    let id = started(&mesh.b, ThreadKind::User).await;
    let mut ws = mesh.connect().await;
    open(&mut ws, "s", &id, json!(null)).await;
    finish_and_suggest(&mesh.b, &id, "Post them to the team").await;
    assert!(next_suggestion(&mut ws, "s").await.is_some());
    // Switched off here: what is shown goes at once, and the next one is not sent.
    set_suggestions(&mesh.a, false, "off").await;
    assert_eq!(next_suggestion(&mut ws, "s").await, None);
    ask_again(&mesh.b, &id, "second").await;
    finish_and_suggest(&mesh.b, &id, "Open a pull request").await;
    wait_offered(&mesh.b, &id, "Open a pull request").await;
    rename(&mesh.b.host, &id, "Marker one", "marker-1").await;
    no_suggestion_before_rename(&mut ws, "s", "Marker one").await;
    // On again: the next finished turn is suggested for.
    set_suggestions(&mesh.a, true, "on").await;
    ask_again(&mesh.b, &id, "third").await;
    finish_and_suggest(&mesh.b, &id, "Tag the release").await;
    assert_eq!(
        next_suggestion(&mut ws, "s").await.as_deref(),
        Some("Tag the release")
    );
    drop(ws);
    mesh.close().await;
}

async fn wait_offered(owner: &TestHost, id: &ThreadId, text: &str) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while owner
            .host
            .prompt_suggestion(id)
            .is_none_or(|s| s.text != text)
        {
            // discipline-allow: test-fixed-sleep poll interval of a bounded wait for the owner's suggestion
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the owner offers it");
}

/// The clear is lost with the stream: the view that resumes must not keep the old suggestion.
#[tokio::test]
async fn a_suggestion_withdrawn_while_the_stream_was_down_goes_with_the_resume() {
    use std::sync::atomic::Ordering;
    let mesh = Mesh::new().await;
    let id = started(&mesh.b, ThreadKind::User).await;
    let mut ws = mesh.connect().await;
    open(&mut ws, "s", &id, json!(null)).await;
    finish_and_suggest(&mesh.b, &id, "Post them to the team").await;
    assert!(next_suggestion(&mut ws, "s").await.is_some());
    mesh.dialer.online.store(false, Ordering::SeqCst);
    mesh.dialer.cut();
    set_suggestions(&mesh.b, false, "owner-off").await;
    mesh.dialer.online.store(true, Ordering::SeqCst);
    assert_eq!(next_suggestion(&mut ws, "s").await, None);
    drop(ws);
    mesh.close().await;
}

/// A UI that reconnects resubscribes after its cursor and still holds what it showed.
#[tokio::test]
async fn a_view_that_resubscribes_after_its_cursor_is_told_the_suggestion_is_gone() {
    let mesh = Mesh::new().await;
    let id = started(&mesh.b, ThreadKind::User).await;
    finish_and_suggest(&mesh.b, &id, "Post them to the team").await;
    wait_offered(&mesh.b, &id, "Post them to the team").await;
    let mut ws = mesh.connect().await;
    let cursor = open(&mut ws, "s", &id, json!(null)).await;
    assert!(next_suggestion(&mut ws, "s").await.is_some());
    drop(ws);
    set_suggestions(&mesh.b, false, "owner-off").await;
    let mut ws = mesh.connect().await;
    open(&mut ws, "again", &id, cursor).await;
    assert_eq!(next_suggestion(&mut ws, "again").await, None);
    drop(ws);
    mesh.close().await;
}
