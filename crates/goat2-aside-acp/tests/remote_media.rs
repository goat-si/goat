//! Images of a Remote Control turn, both ways, over a mock Aside host.

mod support;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use goat2_aside_acp::config::AsideAcpConfig;
use goat2_engine_api::tool_media::image_block;
use serde_json::{Value, json};
use support::TestClient;
use tokio::sync::{Mutex, Notify};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nfirst";
const JPEG: &[u8] = b"\xFF\xD8\xFF\xE0second";
const WEBP: &[u8] = b"RIFF\x10\0\0\0WEBPthird";

/// What the host sends after a submit, and its reply to each media request.
#[derive(Default)]
struct Host {
    frames: Vec<Value>,
    media: HashMap<String, Value>,
    hangs_up_when_asked: bool,
    /// Sends its frames without reading the message, which then does not fit the socket.
    never_reads: bool,
    submitted: Mutex<Vec<Value>>,
    requested: Mutex<Vec<String>>,
    asked: Notify,
    released: Notify,
}

async fn trpc(Path((_, name)): Path<(String, String)>) -> Json<Value> {
    Json(match name.as_str() {
        "models.listAvailable" => json!({ "result": [{
            "id": "normal", "name": "Normal", "provider": "aside", "reasoning": true,
            "contextWindow": 200000, "availableThinkingLevels": ["low", "high"]
        }] }),
        "projects.list" => json!({ "result": [] }),
        _ => json!({ "result": { "id": "ses_media" } }),
    })
}

async fn send(socket: &mut WebSocket, frame: &Value) {
    let _ = socket.send(Message::Text(frame.to_string().into())).await;
}

async fn stream(mut socket: WebSocket, host: Arc<Host>) {
    if host.never_reads {
        for frame in &host.frames {
            send(&mut socket, frame).await;
        }
        host.released.notified().await;
        return;
    }
    while let Some(Ok(Message::Text(raw))) = socket.recv().await {
        let frame: Value = serde_json::from_str(&raw).expect("client frame");
        match frame["op"].as_str() {
            Some("submit") => {
                host.submitted.lock().await.push(frame["message"].clone());
                for frame in &host.frames {
                    send(&mut socket, frame).await;
                }
            }
            Some("media") => {
                let name = frame["ref"].as_str().expect("ref").to_owned();
                send(&mut socket, &text_draft("between ")).await;
                if let Some(reply) = host.media.get(&name) {
                    send(&mut socket, reply).await;
                }
                host.requested.lock().await.push(name);
                host.asked.notify_one();
                if host.hangs_up_when_asked {
                    return;
                }
            }
            _ => {}
        }
    }
}

struct Run {
    client: TestClient,
    session: String,
    host: Arc<Host>,
    server: tokio::task::JoinHandle<()>,
    _dir: tempfile::TempDir,
}

impl Run {
    async fn start(host: Host) -> Self {
        let host = Arc::new(host);
        let online = json!({ "hosts": [{
            "id": "host-1", "deviceName": "Mac", "online": true, "remoteControlEnabled": true
        }] });
        let app = Router::new()
            .route("/remote/hosts", get(move || async move { Json(online) }))
            .route("/remote/hosts/{host}/trpc/{name}", post(trpc))
            .route(
                "/remote/hosts/{host}/bayside/sessions/{session}",
                get(
                    |State(host): State<Arc<Host>>, ws: WebSocketUpgrade| async move {
                        ws.max_message_size(64 << 20)
                            .max_frame_size(64 << 20)
                            .on_upgrade(move |socket| stream(socket, host))
                    },
                ),
            )
            .with_state(Arc::clone(&host));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let dir = tempfile::tempdir().expect("tempdir");
        let mut client = TestClient::start(AsideAcpConfig {
            aside_bin: PathBuf::from("nonexistent-aside-cli"),
            api_token: Some("test-rc-token".to_owned()),
            api_url: format!("http://{addr}"),
            account: None,
            profile: None,
            host: None,
            caller_agent: "other".to_owned(),
            state_dir: dir.path().join("state"),
            models_config_path: dir.path().join("missing.toml"),
            aside_home: None,
        });
        let (created, _) = client.call("session/new", json!({ "cwd": "" })).await;
        let session = created["result"]["sessionId"]
            .as_str()
            .expect("session")
            .to_owned();
        Self {
            client,
            session,
            host,
            server,
            _dir: dir,
        }
    }

    /// The reply to one prompt, and the updates that came before it.
    async fn prompt(&mut self, blocks: Value) -> (Value, Vec<Value>) {
        let params = json!({ "sessionId": self.session, "prompt": blocks });
        let (reply, notes) = self.client.call("session/prompt", params).await;
        let updates = notes
            .into_iter()
            .map(|note| note["params"]["update"].clone())
            .collect();
        (reply, updates)
    }

    async fn finish(self) {
        self.client.shutdown().await;
        self.server.abort();
    }
}

fn text_draft(chunk: &str) -> Value {
    json!({ "t": "draft", "key": "m1", "channel": "block:0:text", "op": "append", "chunk": chunk })
}

fn turn_end() -> Value {
    json!({ "t": "event", "event": { "kind": "turnEnd", "status": "completed" } })
}

fn message(message: Value) -> Value {
    json!({ "t": "event", "event": { "kind": "message", "message": message } })
}

fn tool_result(id: &str, content: Value) -> Value {
    message(json!({ "role": "toolResult", "toolCallId": id, "content": content, "isError": false }))
}

fn acp_image(mime: &str, bytes: &[u8]) -> Value {
    json!({ "type": "content", "content": image_block(mime, bytes) })
}

/// The last update of a tool call.
fn last_update<'a>(updates: &'a [Value], id: &str) -> &'a Value {
    updates
        .iter()
        .rfind(|u| u["sessionUpdate"] == "tool_call_update" && u["toolCallId"] == id)
        .unwrap_or_else(|| panic!("no update for {id}: {updates:?}"))
}

fn images(update: &Value) -> Vec<Value> {
    let content = update["content"].as_array().cloned().unwrap_or_default();
    content
        .into_iter()
        .filter(|entry| entry["content"]["type"] == "image")
        .collect()
}

fn text(update: &Value) -> String {
    let content = update["content"].as_array().cloned().unwrap_or_default();
    content
        .iter()
        .filter_map(|entry| entry["content"]["text"].as_str())
        .collect()
}

#[tokio::test]
async fn initialize_advertises_image_prompts() {
    let mut run = Run::start(Host::default()).await;
    let (reply, _) = run
        .client
        .call("initialize", json!({ "protocolVersion": 1 }))
        .await;
    let prompt = &reply["result"]["agentCapabilities"]["promptCapabilities"];
    assert_eq!(prompt["image"], true);
    assert_eq!(prompt["embeddedContext"], true);
    run.finish().await;
}

#[tokio::test]
async fn a_prompt_carries_its_text_and_images_and_an_image_alone_is_enough() {
    let mut run = Run::start(Host {
        frames: vec![turn_end()],
        ..Host::default()
    })
    .await;
    let (png, webp) = (
        image_block("image/png", PNG),
        image_block("image/webp", WEBP),
    );
    let words = json!({ "type": "text", "text": "What is this?" });
    let (reply, _) = run.prompt(json!([words, png, webp])).await;
    assert_eq!(reply["result"]["stopReason"], "end_turn", "{reply}");
    let (reply, _) = run.prompt(json!([png])).await;
    assert_eq!(reply["result"]["stopReason"], "end_turn", "{reply}");
    let submitted = run.host.submitted.lock().await.clone();
    assert_eq!(submitted[0]["content"], json!([words, png, webp]));
    assert_eq!(submitted[1]["content"], json!([png]));
    run.finish().await;
}

#[tokio::test]
async fn an_unusable_image_is_named_and_a_message_of_only_such_images_is_refused() {
    let mut run = Run::start(Host {
        frames: vec![turn_end()],
        ..Host::default()
    })
    .await;
    let too_large = "A".repeat(14 * 1024 * 1024);
    let bad = json!([
        { "type": "image", "mimeType": "image/svg+xml", "data": "PHN2Zz4=" },
        { "type": "image", "mimeType": "image/png", "data": "" },
        { "type": "image", "mimeType": "image/png", "data": "not base64!" },
        { "type": "image", "mimeType": "image/png", "data": too_large },
    ]);
    let (reply, _) = run.prompt(bad.clone()).await;
    let error = reply["error"]["message"].as_str().expect("refused");
    assert!(error.contains("10 MiB"), "{error}");
    assert!(run.host.submitted.lock().await.is_empty());

    let mut blocks = vec![json!({ "type": "text", "text": "Look" })];
    blocks.extend(bad.as_array().expect("blocks").clone());
    blocks.extend(std::iter::repeat_n(image_block("image/png", PNG), 9));
    let (reply, _) = run.prompt(Value::Array(blocks)).await;
    assert_eq!(reply["result"]["stopReason"], "end_turn", "{reply}");
    let submitted = run.host.submitted.lock().await[0]["content"].clone();
    let sent = submitted.as_array().expect("content");
    assert_eq!(sent.len(), 1 + 8, "the text and the most images allowed");
    let words = sent[0]["text"].as_str().expect("text");
    assert!(words.starts_with("Look\n"), "{words}");
    assert_eq!(words.matches("was not passed on").count(), 5, "{words}");
    run.finish().await;
}

#[tokio::test]
async fn images_of_tool_results_and_replies_are_shown_whatever_arrives_between() {
    let reply = |name: &str, mime: &str, bytes: &[u8]| {
        let mut frame = image_block(mime, bytes);
        frame["t"] = json!("media");
        frame["ref"] = json!(name);
        (name.to_owned(), frame)
    };
    let mut run = Run::start(Host {
        frames: vec![
            json!({ "t": "draft", "key": "m1", "channel": "block:0:toolCall", "op": "replace",
                "value": { "id": "shot", "name": "browser_screenshot" } }),
            json!({ "t": "draft", "key": "call:shot", "channel": "output", "op": "replace",
                "value": { "content": [
                    { "type": "text", "text": "one" }, image_block("image/png", PNG)
                ] } }),
            tool_result("shot", json!([
                { "type": "text", "text": "two pictures" },
                image_block("image/png", PNG),
                { "type": "image", "ref": "media/ab/second.jpg", "mimeType": "image/jpeg", "data": "" },
            ])),
            text_draft("before the media "),
            message(json!({ "role": "assistant", "content": [
                { "type": "text", "text": "done" },
                { "type": "image", "ref": "media/ab/second.jpg", "mimeType": "image/jpeg" },
                { "type": "image", "ref": "media/third.webp", "mimeType": "image/webp" },
            ] })),
            turn_end(),
        ],
        media: HashMap::from([
            reply("media/ab/second.jpg", "image/jpeg", JPEG),
            reply("media/third.webp", "image/webp", WEBP),
        ]),
        ..Host::default()
    })
    .await;
    let (reply, updates) = run.prompt(json!([{ "type": "text", "text": "go" }])).await;
    assert_eq!(reply["result"]["stopReason"], "end_turn", "{reply}");

    let running = updates
        .iter()
        .find(|u| u["sessionUpdate"] == "tool_call_update" && u["status"] == "in_progress")
        .expect("running output");
    assert_eq!(text(running), "one");
    assert_eq!(images(running), [acp_image("image/png", PNG)]);

    let shot = last_update(&updates, "shot");
    assert_eq!(shot["status"], "completed");
    assert_eq!(text(shot), "two pictures");
    assert_eq!(
        images(shot),
        [acp_image("image/png", PNG), acp_image("image/jpeg", JPEG)]
    );
    // GOAT draws images only in the row of a tool of kind "other" or "read".
    assert_eq!(shot["kind"], "other");

    let calls: Vec<&Value> = updates
        .iter()
        .filter(|u| u["sessionUpdate"] == "tool_call" && u["toolCallId"] != "shot")
        .collect();
    assert_eq!(calls.len(), 1, "one row for the image of the reply");
    let own = last_update(&updates, calls[0]["toolCallId"].as_str().expect("id"));
    assert_eq!(own["status"], "completed");
    assert_eq!(images(own), [acp_image("image/webp", WEBP)]);

    let said: String = updates
        .iter()
        .filter(|u| u["sessionUpdate"] == "agent_message_chunk")
        .filter_map(|u| u["content"]["text"].as_str())
        .collect();
    assert!(said.starts_with("before the media "), "{said}");
    run.finish().await;
}

#[tokio::test]
async fn unusable_images_leave_the_rest_of_the_turn_as_it_was() {
    let mut run = Run::start(Host {
        frames: vec![
            tool_result("refs", json!([
                { "type": "text", "text": "kept" },
                { "type": "image", "ref": "media/../secret.png", "mimeType": "image/png" },
                { "type": "image", "ref": "/etc/passwd", "mimeType": "image/png" },
                { "type": "image", "ref": "media/gone.png", "mimeType": "image/png" },
            ])),
            // Larger than one WebSocket frame may be by default.
            tool_result("large", json!([
                { "type": "text", "text": "large" },
                { "type": "image", "mimeType": "image/png", "data": "A".repeat(17 * 1024 * 1024) },
                { "type": "image", "mimeType": "image/svg+xml", "data": "PHN2Zz4=" },
            ])),
            turn_end(),
        ],
        media: HashMap::from([(
            "media/gone.png".to_owned(),
            json!({ "t": "media", "ref": "media/gone.png", "data": "" }),
        )]),
        ..Host::default()
    })
    .await;
    let (reply, updates) = run.prompt(json!([{ "type": "text", "text": "go" }])).await;
    assert_eq!(reply["result"]["stopReason"], "end_turn", "{reply}");
    for (id, kept) in [("refs", "kept"), ("large", "large")] {
        let update = last_update(&updates, id);
        assert_eq!(update["status"], "completed");
        assert!(text(update).starts_with(kept));
        assert!(text(update).contains("could not be shown"), "{update}");
        assert!(images(update).is_empty());
    }
    assert_eq!(*run.host.requested.lock().await, ["media/gone.png"]);
    run.finish().await;
}

/// A finished turn whose tool result names an image the host does not send.
fn missing_image() -> Vec<Value> {
    let image = json!({ "type": "image", "ref": "media/gone.png", "mimeType": "image/png" });
    let words = json!({ "type": "text", "text": "kept" });
    vec![tool_result("t", json!([words, image])), turn_end()]
}

fn assert_finished_without_the_image(reply: &Value, updates: &[Value]) {
    assert_eq!(reply["result"]["stopReason"], "end_turn", "{reply}");
    let update = last_update(updates, "t");
    assert_eq!(update["status"], "completed");
    assert!(text(update).starts_with("kept"), "{update}");
    assert!(text(update).contains("could not be shown"), "{update}");
}

#[tokio::test]
async fn a_host_that_never_sends_an_image_does_not_hold_the_turn() {
    let mut run = Run::start(Host {
        frames: missing_image(),
        ..Host::default()
    })
    .await;
    let host = Arc::clone(&run.host);
    let pass_the_wait = async {
        host.asked.notified().await;
        // A running blocking task keeps the paused clock from advancing by itself.
        let (hold, held) = std::sync::mpsc::channel::<()>();
        let holder = tokio::task::spawn_blocking(move || {
            let _ = held.recv();
        });
        tokio::time::pause();
        tokio::time::advance(std::time::Duration::from_millis(10_100)).await;
        tokio::time::resume();
        drop(hold);
        holder.await.expect("holder");
    };
    let blocks = json!([{ "type": "text", "text": "go" }]);
    let ((reply, updates), ()) = tokio::join!(run.prompt(blocks), pass_the_wait);
    assert_finished_without_the_image(&reply, &updates);
    run.finish().await;
}

#[tokio::test]
async fn a_socket_closed_after_the_end_of_a_turn_does_not_fail_it() {
    let mut run = Run::start(Host {
        frames: missing_image(),
        hangs_up_when_asked: true,
        ..Host::default()
    })
    .await;
    let (reply, updates) = run.prompt(json!([{ "type": "text", "text": "go" }])).await;
    assert_finished_without_the_image(&reply, &updates);
    run.finish().await;
}

#[tokio::test]
async fn a_turn_is_followed_and_cancelled_while_its_images_are_still_being_sent() {
    let mut run = Run::start(Host {
        frames: vec![text_draft("already working")],
        never_reads: true,
        ..Host::default()
    })
    .await;
    let mut large = PNG.to_vec();
    large.resize(9 * 1024 * 1024, 0);
    let image = image_block("image/png", &large);
    let params = json!({ "sessionId": run.session, "prompt": [image, image] });
    let prompt = run.client.send_request("session/prompt", params).await;
    loop {
        let message = run.client.read_msg().await;
        if message["params"]["update"]["content"]["text"] == "already working" {
            break;
        }
    }
    let cancel = json!({ "sessionId": run.session });
    run.client.send_request("session/cancel", cancel).await;
    let reply = loop {
        let message = run.client.read_msg().await;
        if message["id"] == prompt {
            break message;
        }
    };
    assert_eq!(reply["result"]["stopReason"], "cancelled", "{reply}");
    run.host.released.notify_one();
    run.finish().await;
}
