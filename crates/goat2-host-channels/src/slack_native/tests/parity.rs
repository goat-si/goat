//! Differential parity: the same scripted conversation with Slack runs once through the native
//! runtime and once through the engine-helper's TypeScript `SlackIpc` (Node, via
//! `parity_harness.ts` on the real JSONL transport), each against its own mock Slack. Every
//! answer, error, event, ACK and request Slack received must be the same.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use goat2_engine_sdk::HelperLaunch;
use serde_json::{Map, Value, json};
use tokio::sync::mpsc;

use super::mock::{APP_TOKEN, Answer, BOT_TOKEN, Mock, USER_TOKEN, WAIT, dm, events_api};
use crate::slack_helper::{SlackBridgeEvent, SlackHelperProcess, SlackTransport};
use crate::slack_native::sidecar::ReconnectPolicy;
use crate::slack_native::transport::{NativeSlackOptions, NativeSlackTransport};

/// Keys whose values depend on the clock or on random ids.
const VOLATILE: [&str; 4] = ["receivedAt", "lastConnectedAt", "expiresAtMs", "handoffId"];

fn normalize(value: &Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .filter(|(k, _)| !VOLATILE.contains(&k.as_str()))
                .map(|(k, v)| (k.clone(), normalize(v)))
                .collect::<Map<_, _>>(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(normalize).collect()),
        other => other.clone(),
    }
}

struct Side {
    mock: Mock,
    transport: Arc<dyn SlackTransport>,
    events: mpsc::UnboundedReceiver<SlackBridgeEvent>,
    log: Vec<Value>,
    handoff: String,
}

impl Side {
    async fn native() -> Self {
        let mock = Mock::start().await;
        let (tx, events) = mpsc::unbounded_channel();
        let options = NativeSlackOptions {
            api_base_url: format!("{}/api", mock.origin),
            handoff_timeout: Duration::from_secs(5),
            reconnect: ReconnectPolicy {
                initial_ms: 10,
                max_ms: 50,
                multiplier: 2.0,
                jitter_ratio: 0.0,
            },
            host_rewrite: Some(mock.origin.clone()),
        };
        let transport = NativeSlackTransport::new(tx, options).expect("native transport");
        Self {
            mock,
            transport,
            events,
            log: Vec::new(),
            handoff: String::new(),
        }
    }

    async fn helper() -> Self {
        let mock = Mock::start().await;
        let (tx, events) = mpsc::unbounded_channel();
        let entry = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("src/slack_native/tests/parity_harness.ts");
        let mut launch = HelperLaunch::new("node", entry);
        launch
            .env
            .push(("SLACK_PARITY_ORIGIN".into(), mock.origin.clone().into()));
        let transport = SlackHelperProcess::spawn(&launch, tx).expect("node harness starts");
        Self {
            mock,
            transport,
            events,
            log: Vec::new(),
            handoff: String::new(),
        }
    }

    async fn call(&mut self, method: &str, params: Value) {
        let answer = match self.transport.request(method, params, WAIT).await {
            Ok(value) => json!({ "ok": normalize(&value) }),
            Err(error) => json!({ "err": format!("{error:?}") }),
        };
        self.log.push(json!({ "call": method, "answer": answer }));
    }

    async fn next_event(&mut self) -> SlackBridgeEvent {
        tokio::time::timeout(WAIT, self.events.recv())
            .await
            .expect("event in time")
            .expect("events open")
    }

    /// Logs every event up to and including the first sidecar event of `kind`.
    async fn until(&mut self, kind: &str) {
        loop {
            match self.next_event().await {
                SlackBridgeEvent::Sidecar { event, .. } => {
                    let found = event["type"] == kind;
                    self.log.push(json!({ "event": normalize(&event) }));
                    if found {
                        return;
                    }
                }
                other => panic!("unexpected {other:?} while waiting for {kind}"),
            }
        }
    }

    /// Logs events up to the next inbound handoff and keeps its id.
    async fn inbound(&mut self) {
        loop {
            match self.next_event().await {
                SlackBridgeEvent::Inbound {
                    handoff_id,
                    envelope,
                    ..
                } => {
                    self.log.push(json!({ "inbound": normalize(&envelope) }));
                    self.handoff = handoff_id;
                    return;
                }
                SlackBridgeEvent::Sidecar { event, .. } => {
                    self.log.push(json!({ "event": normalize(&event) }))
                }
                other => panic!("unexpected {other:?}"),
            }
        }
    }

    async fn answer_inbound(&mut self, ok: bool) {
        let handoff = self.handoff.clone();
        self.call(
            "slack/inbound_result",
            json!({ "handoffId": handoff, "ok": ok, "reason": "busy" }),
        )
        .await;
    }

    async fn ack(&mut self) {
        let ack = self.mock.next_ack().await;
        self.log.push(json!({ "ack": ack }));
    }

    async fn start(&mut self) {
        self.call(
            "slack/start",
            json!({ "connectionId": "slack-main", "appToken": APP_TOKEN,
            "botToken": BOT_TOKEN, "botUserId": "U0BOT", "teamId": "T0123", "leaseSeq": 1,
            "channelScope": "listed", "allowedChannelIds": ["C0OPEN"], "trackedThreadKeys": [],
            "agentEvents": true }),
        )
        .await;
        self.until("status").await;
        self.mock.wait_sockets(1).await;
        self.mock.push(
            json!({ "type": "hello", "connection_info": { "approximate_connection_time": 3600 } }),
        );
        self.until("status").await;
    }

    /// Everything Slack received, with tokens named by kind.
    fn slack_log(&self) -> Vec<Value> {
        self.mock
            .all_calls()
            .into_iter()
            .map(|call| {
                let auth = match call.auth.as_deref() {
                    None => "none".to_owned(),
                    Some(a) if a == format!("Bearer {BOT_TOKEN}") => "bot".into(),
                    Some(a) if a == format!("Bearer {APP_TOKEN}") => "app".into(),
                    Some(a) if a == format!("Bearer {USER_TOKEN}") => "user".into(),
                    Some(other) => format!("other:{}", other.len()),
                };
                json!({ "method": call.method, "auth": auth, "body": call.body })
            })
            .collect()
    }

    async fn finish(self) -> (Vec<Value>, Vec<Value>) {
        let slack = self.slack_log();
        self.transport.close().await;
        (self.log, slack)
    }
}

fn leased(extra: Value) -> Value {
    let mut params = json!({ "connectionId": "slack-main", "leaseSeq": 1 });
    if let (Some(target), Some(more)) = (params.as_object_mut(), extra.as_object()) {
        target.extend(more.clone());
    }
    params
}

/// Runs `scenario` on both sides and compares them entry by entry.
async fn compare<F>(scenario: F)
where
    F: for<'a> Fn(
        &'a mut Side,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>>,
{
    let mut native = Side::native().await;
    scenario(&mut native).await;
    let mut helper = Side::helper().await;
    scenario(&mut helper).await;
    let (native_log, native_slack) = native.finish().await;
    let (helper_log, helper_slack) = helper.finish().await;
    for (index, (n, t)) in native_log.iter().zip(&helper_log).enumerate() {
        assert_eq!(
            n, t,
            "transcript entry {index} differs (left native, right TypeScript)"
        );
    }
    assert_eq!(native_log.len(), helper_log.len(), "transcript length");
    for (index, (n, t)) in native_slack.iter().zip(&helper_slack).enumerate() {
        assert_eq!(
            n, t,
            "Slack request {index} differs (left native, right TypeScript)"
        );
    }
    assert_eq!(
        native_slack.len(),
        helper_slack.len(),
        "Slack request count"
    );
    assert!(!native_slack.is_empty(), "the scenario reached Slack");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn parity_of_token_checks_validation_and_one_shot_calls() {
    compare(|s| Box::pin(async move {
        s.call("slack/auth_test", json!({ "appToken": APP_TOKEN, "botToken": BOT_TOKEN })).await;
        s.mock.answer("auth.test", Answer::json(json!({ "ok": false, "error": "invalid_auth" })));
        s.call("slack/auth_test", json!({ "appToken": APP_TOKEN, "botToken": BOT_TOKEN })).await;
        s.mock.answer("apps.connections.open", Answer::json(json!({ "ok": false, "error": "not_allowed_token_type" })));
        s.call("slack/auth_test", json!({ "appToken": APP_TOKEN, "botToken": BOT_TOKEN })).await;
        s.call("slack/auth_test", json!({ "botToken": BOT_TOKEN })).await;
        s.call("slack/manifest", json!({ "appName": "GOAT" })).await;
        s.call("slack/manifest", json!({ "appName": "GOAT", "profile": "minimal", "description": "Agents" })).await;
        s.call("slack/manifest", json!({ "appName": "" })).await;
        s.call("slack/nope", json!({})).await;
        s.call("slack/status", json!({ "connectionId": "slack-main" })).await;
        s.call("slack/stop", json!({ "connectionId": "slack-main" })).await;
        s.call("slack/post", json!({ "connectionId": "slack-main" })).await;
        s.call("slack/set_status", json!({ "mode": "robot" })).await;
        s.call("slack/inbound_result", json!({ "handoffId": "nope", "ok": true })).await;
        s.mock.answer("conversations.list", Answer::json(json!({ "ok": true,
            "channels": [{ "id": "C0A", "name": "general", "is_member": true }, { "id": "x" }],
            "response_metadata": { "next_cursor": "p2" } })));
        s.mock.answer("conversations.list", Answer::json(json!({ "ok": true,
            "channels": [{ "id": "C0B", "is_private": true }], "response_metadata": { "next_cursor": "p2" } })));
        s.call("slack/list_channels", json!({ "botToken": BOT_TOKEN })).await;
        s.mock.answer("conversations.list", Answer::json(json!({ "ok": false, "error": "missing_scope" })));
        s.call("slack/list_channels", json!({ "botToken": BOT_TOKEN })).await;
    }))
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn parity_of_the_socket_mode_conversation() {
    compare(|s| Box::pin(async move {
        s.start().await;
        s.mock.push(events_api("env-1", "Ev0001", dm("hi <@U0BOT>", "1700000001.000100")));
        s.inbound().await;
        s.answer_inbound(true).await;
        s.ack().await;
        s.mock.push(events_api("env-1", "Ev0001", dm("hi <@U0BOT>", "1700000001.000100")));
        s.ack().await;
        let chatter = json!({ "type": "message", "channel": "C0OPEN", "channel_type": "channel",
            "user": "U0ALICE", "text": "chatter", "ts": "1.000002" });
        s.mock.push(events_api("env-2", "Ev0002", chatter));
        s.ack().await;
        let mention = json!({ "type": "app_mention", "channel": "C0OPEN", "user": "U0ALICE",
            "text": "<@U0BOT|goat> ship **it**", "ts": "1.000003",
            "files": [{ "id": "F1", "name": "log.txt", "mimetype": "text/plain", "size": 12,
                        "url_private_download": "https://files.slack.com/files-pri/T1-F1/log.txt" },
                      { "id": "F2", "name": "run.exe", "mimetype": "application/x-msdownload", "size": 1,
                        "url_private": "https://files.slack.com/files-pri/T1-F2/run.exe" }] });
        s.mock.push(events_api("env-3", "Ev0003", mention));
        s.inbound().await;
        s.answer_inbound(false).await;
        s.until("error").await;
        s.call("slack/track", json!({ "connectionId": "slack-main", "conversationKeys": ["T0123:C0OPEN:1.000003"] })).await;
        let reply = json!({ "type": "message", "channel": "C0OPEN", "channel_type": "channel",
            "user": "U0ALICE", "text": "more", "ts": "1.000004", "thread_ts": "1.000003" });
        s.mock.push(events_api("env-4", "Ev0004", reply));
        s.inbound().await;
        s.answer_inbound(true).await;
        s.ack().await;
        let stopped = json!({ "type": "agent_session_stopped", "channel": "D0DM", "user": "U0ALICE",
            "thread_ts": "1.000001", "streaming_message_ts": ["1.000002"] });
        s.mock.push(events_api("env-5", "Ev0005", stopped));
        s.ack().await;
        s.until("agent_session_stopped").await;
        s.mock.push(json!({ "type": "interactive", "envelope_id": "env-6", "payload": {
            "type": "block_actions", "trigger_id": "trig", "team": { "id": "T0123" },
            "user": { "id": "U0ALICE" }, "channel": { "id": "C0OPEN" }, "message": { "ts": "1.000010" },
            "actions": [{ "action_id": "goat.approve", "value": "req-1" }] } }));
        s.ack().await;
        s.until("interaction").await;
        s.mock.push(json!({ "type": "slash_commands", "envelope_id": "env-7", "payload": {} }));
        s.ack().await;
        let revoked = json!({ "type": "app_uninstalled" });
        s.mock.push(events_api("env-8", "Ev0008", revoked));
        s.until("revocation").await;
        s.ack().await;
        s.call("slack/lease", json!({ "connectionId": "slack-main", "leaseSeq": 2 })).await;
        s.until("status").await;
        s.call("slack/lease", json!({ "connectionId": "slack-main", "leaseSeq": 1 })).await;
        s.mock.push(json!({ "type": "disconnect", "reason": "refresh_requested" }));
        s.until("status").await;
        s.mock.wait_sockets(2).await;
        s.mock.push(json!({ "type": "hello" }));
        s.until("status").await;
        s.call("slack/status", json!({ "connectionId": "slack-main" })).await;
        s.call("slack/stop", json!({ "connectionId": "slack-main", "reason": "done" })).await;
        s.until("status").await;
    }))
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn parity_of_posts_agent_surfaces_and_streams() {
    compare(|s| Box::pin(async move {
        s.start().await;
        let post = |text: &str, extra: Value| {
            let mut p = leased(json!({ "replyAddress": { "channelId": "C0OPEN", "threadTs": "1.000001" }, "text": text }));
            if let (Some(t), Some(m)) = (p.as_object_mut(), extra.as_object()) {
                t.extend(m.clone());
            }
            p
        };
        s.call("slack/post", post("# Title\n**bold** ~~gone~~ `code **x**` [a](https://a.io)", json!({ "useMarkdownBlock": true }))).await;
        s.mock.answer("chat.postMessage", Answer::json(json!({ "ok": false, "error": "invalid_blocks" })));
        s.call("slack/post", post("**fallback** & <tags>", json!({ "useMarkdownBlock": true, "username": "Bot" }))).await;
        s.call("slack/post", post(&format!("```rust\n{}```\n{}", "let x = 1;\n".repeat(400), "tail ".repeat(300)), json!({}))).await;
        s.mock.answer("chat.postMessage", Answer::json(json!({ "ok": false, "error": "channel_not_found" })));
        s.call("slack/post", post("x", json!({}))).await;
        s.call("slack/post", post("x", json!({ "leaseSeq": 9 }))).await;
        s.call("slack/post", post("x", json!({ "iconEmoji": "bad" }))).await;
        s.mock.answer("agents.sessions.setStatus", Answer::json(json!({ "ok": false, "error": "missing_scope" })));
        s.call("slack/set_status", leased(json!({ "mode": "agent", "channelId": "D0DM", "threadTs": "1.000001",
            "status": "processing", "fallbackReaction": { "timestamp": "1.000001", "name": "hourglass" } }))).await;
        s.call("slack/set_status", leased(json!({ "mode": "assistant", "channelId": "D0DM", "threadTs": "1.000001",
            "status": "is reading", "loadingMessages": ["a", "b"] }))).await;
        s.call("slack/set_status", leased(json!({ "mode": "assistant", "channelId": "D0DM", "status": "x" }))).await;
        s.call("slack/set_suggested_prompts", leased(json!({ "channelId": "D0DM", "title": "Try",
            "prompts": [{ "title": "Status", "message": "What runs?" }] }))).await;
        s.call("slack/set_suggested_prompts", leased(json!({ "channelId": "D0DM", "prompts": [] }))).await;
        s.mock.answer("agents.sessions.rename", Answer::json(json!({ "ok": false, "error": "not_allowed" })));
        s.call("slack/rename_session", leased(json!({ "channelId": "D0DM", "threadTs": "1.000001", "title": "Fix" }))).await;
        s.call("slack/react", leased(json!({ "action": "add", "channelId": "C0OPEN", "timestamp": "1.000001", "name": ":white_check_mark:" }))).await;
        s.mock.answer("reactions.remove", Answer::json(json!({ "ok": false, "error": "no_reaction" })));
        s.call("slack/react", leased(json!({ "action": "remove", "channelId": "C0OPEN", "timestamp": "1.000001", "name": "eyes" }))).await;
        s.call("slack/react", leased(json!({ "action": "toggle" }))).await;
        s.call("slack/stream_start", leased(json!({ "channelId": "C0OPEN", "threadTs": "1.000001",
            "recipientTeamId": "T0123", "recipientUserId": "U0ALICE", "taskDisplayMode": "plan" }))).await;
        let ts = "1700000000.000200";
        s.call("slack/stream_append", leased(json!({ "channelId": "C0OPEN", "ts": ts, "chunks": [{ "type": "task_update", "id": "1" }] }))).await;
        s.call("slack/stream_append", leased(json!({ "channelId": "C0OPEN", "ts": ts, "markdownText": "text" }))).await;
        s.call("slack/stream_stop", leased(json!({ "channelId": "C0OPEN", "ts": ts, "markdownText": "done",
            "blocks": [{ "type": "divider" }], "metadata": { "event_type": "x" } }))).await;
        s.call("slack/stream_stop", leased(json!({ "channelId": "C0OPEN", "ts": ts, "metadata": 3 }))).await;
        s.call("slack/update_message", leased(json!({ "channelId": "C0OPEN", "ts": "1.000001", "text": "Approved",
            "blocks": [{ "type": "section", "text": { "type": "mrkdwn", "text": "ok" } }] }))).await;
        s.mock.answer("chat.update", Answer::status(429, json!({})).header("retry-after", "0"));
        s.call("slack/update_message", leased(json!({ "channelId": "C0OPEN", "ts": "1.000001", "text": "Again" }))).await;
    }))
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn parity_of_tool_methods_and_files() {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("notes.md");
    std::fs::write(&file, b"# notes").expect("write");
    let file = file.to_str().expect("utf8").to_owned();
    let dest = dir.path().to_str().expect("utf8").to_owned();
    compare(move |s| {
        let file = file.clone();
        let dest = dest.clone();
        Box::pin(async move {
            s.start().await;
            s.mock.answer("conversations.replies", Answer::json(json!({ "ok": true, "messages": [
                { "ts": "1.000001", "user": "U0A", "text": "root", "reply_count": 1 },
                { "ts": "1.000002", "bot_id": "B0BOT", "username": "goat", "text": "",
                  "files": [{ "name": "x.png" }, { "id": "noname" }] }] })));
            s.call("slack/thread_read", leased(json!({ "channelId": "C0OPEN", "threadTs": "1.000001", "limit": 10 }))).await;
            s.call("slack/channel_history", leased(json!({ "channelId": "C0OPEN", "oldest": "1.000000", "latest": "bad" }))).await;
            s.mock.answer("conversations.members", Answer::json(json!({ "ok": true, "members": ["U0A", 3] })));
            s.mock.answer("users.info", Answer::json(json!({ "ok": true, "user": { "id": "U0A", "name": "a", "real_name": "A", "is_bot": true } })));
            s.call("slack/members", leased(json!({ "channelId": "C0OPEN", "limit": 5 }))).await;
            s.mock.answer("users.lookupByEmail", Answer::json(json!({ "ok": false, "error": "users_not_found" })));
            s.call("slack/user_lookup", leased(json!({ "email": "a@b.c" }))).await;
            s.call("slack/user_lookup", leased(json!({}))).await;
            s.mock.answer("search.messages", Answer::json(json!({ "ok": true, "messages": { "matches": [{ "ts": "1.1", "text": "t" }] } })));
            s.call("slack/search", leased(json!({ "query": "  deploy  ", "count": 3, "userToken": USER_TOKEN }))).await;
            s.call("slack/tool_post", leased(json!({ "channelId": "C0OPEN", "text": "hi", "username": "Bot", "iconUrl": "https://i.io/x.png" }))).await;
            s.call("slack/delete_message", leased(json!({ "channelId": "C0OPEN", "ts": "1.000002" }))).await;
            s.mock.answer("files.getUploadURLExternal", Answer::json(json!({ "ok": true,
                "upload_url": "https://files.slack.com/upload/v1/abc", "file_id": "F0N" })));
            s.call("slack/upload", leased(json!({ "channelId": "C0OPEN", "path": file, "title": "Notes" }))).await;
            s.mock.answer("file:/files-pri/T1-F1/a.txt", Answer {
                status: 301,
                body: Vec::new(),
                headers: vec![("location".into(), "/files-pri/T1-F1/b.txt".into())],
            });
            s.mock.answer("file:/files-pri/T1-F1/b.txt", Answer {
                status: 200,
                body: b"abc".to_vec(),
                headers: vec![("content-type".into(), "Text/Plain".into())],
            });
            s.call("slack/download_file", leased(json!({ "url": "https://files.slack.com/files-pri/T1-F1/a.txt",
                "destPath": format!("{dest}/a.txt") }))).await;
            s.mock.answer("file:/files-pri/T1-F1/c.txt", Answer {
                status: 302,
                body: Vec::new(),
                headers: vec![("location".into(), "http://files.slack.com/c".into())],
            });
            s.call("slack/download_file", leased(json!({ "url": "https://files.slack.com/files-pri/T1-F1/c.txt",
                "destPath": format!("{dest}/c.txt") }))).await;
        })
    })
    .await;
}
