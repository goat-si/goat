//! One server that answers as Discord and as the channels bridge, and tells every call in the same words whichever way it
//! came.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use axum::http::{Method, StatusCode, Uri};
use axum::{Json, Router};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

/// Must appear in no file and no log.
pub(crate) const TOKEN: &str = "tok-CANARY-0123456789";
pub(crate) const APP: &str = "app-1";

/// Discord's answer to one call: status, error code and retry_after in seconds.
pub(crate) type Refusal = (u16, u64, Option<u64>);

pub(crate) struct FakeDiscord {
    calls: mpsc::UnboundedSender<String>,
    refusals: Mutex<VecDeque<Refusal>>,
    /// For the next call that writes a message.
    write_refusal: Mutex<Option<Refusal>>,
    /// The next call that writes a message is answered once this resolves.
    gate: Mutex<Option<oneshot::Receiver<()>>>,
    /// The bridge knows the delete actions.
    pub(crate) bridge_deletes: AtomicBool,
    /// The bridge refuses this host.
    pub(crate) bridge_refuses: AtomicBool,
    pub(crate) stop_id: Mutex<Option<String>>,
}

impl FakeDiscord {
    pub(crate) fn new() -> (Arc<Self>, mpsc::UnboundedReceiver<String>) {
        let (calls, seen) = mpsc::unbounded_channel();
        let fake = Self {
            calls,
            refusals: Mutex::default(),
            write_refusal: Mutex::default(),
            gate: Mutex::default(),
            bridge_deletes: AtomicBool::new(true),
            bridge_refuses: AtomicBool::new(false),
            stop_id: Mutex::default(),
        };
        (Arc::new(fake), seen)
    }

    pub(crate) fn router(self: &Arc<Self>) -> Router {
        let fake = self.clone();
        Router::new().fallback(move |method: Method, uri: Uri, body: String| {
            let fake = fake.clone();
            async move { fake.answer(&method, uri.path(), &body).await }
        })
    }

    pub(crate) async fn serve(app: Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await });
        url
    }

    pub(crate) fn refuse(&self, refusal: Refusal) {
        self.refusals.lock().unwrap().push_back(refusal);
    }

    pub(crate) fn refuse_write(&self, refusal: Refusal) {
        *self.write_refusal.lock().unwrap() = Some(refusal);
    }

    /// Holds the next message call open until the sender is used or dropped.
    pub(crate) fn hold_next(&self) -> oneshot::Sender<()> {
        let (release, gate) = oneshot::channel();
        *self.gate.lock().unwrap() = Some(gate);
        release
    }

    async fn answer(&self, method: &Method, path: &str, body: &str) -> (StatusCode, Json<Value>) {
        let body: Value = serde_json::from_str(body).unwrap_or(Value::Null);
        let bridge = path == "/v1/channels/discord/send";
        if path == "/users/@me" {
            let me = json!({"id": "9001", "username": "GoatDiscord"});
            return (StatusCode::OK, Json(me));
        }
        // The bridge's event socket: nothing arrives there.
        if method == Method::GET {
            return (StatusCode::NOT_FOUND, Json(Value::Null));
        }
        if bridge && self.bridge_refuses.load(Ordering::SeqCst) {
            let refused = json!({"error": "invalid_entitlement", "message": "expired"});
            return (StatusCode::UNAUTHORIZED, Json(refused));
        }
        let (call, id) = if bridge {
            self.bridge_call(&body)
        } else {
            direct_call(method, path, &body)
        };
        if let Some(button) = body["components"][0]["components"][0]["custom_id"].as_str() {
            *self.stop_id.lock().unwrap() = Some(button.to_owned());
        }
        let _ = self.calls.send(call.clone());
        if let Some(unknown) = call.strip_prefix("unknown ") {
            return (StatusCode::BAD_REQUEST, Json(json!({"error": unknown})));
        }
        let writes = call.contains(": ");
        let gate = if writes {
            self.gate.lock().unwrap().take()
        } else {
            None
        };
        if let Some(gate) = gate {
            let _released = gate.await;
        }
        let lost = if writes {
            self.write_refusal.lock().unwrap().take()
        } else {
            None
        };
        let refusal = lost.or_else(|| self.refusals.lock().unwrap().pop_front());
        if let Some((status, code, wait)) = refusal {
            let status = StatusCode::from_u16(status).unwrap();
            let refusal = if bridge {
                json!({"error": "discord_upstream_error", "upstreamStatus": status.as_u16(),
                       "upstreamCode": code, "retryAfterSecs": wait, "detail": "refused"})
            } else {
                json!({"code": code, "message": "refused", "retry_after": wait})
            };
            return (status, Json(refusal));
        }
        match (bridge, writes) {
            (true, true) => (StatusCode::OK, Json(json!({"ok": true, "messageId": id}))),
            (true, false) => (StatusCode::OK, Json(json!({"ok": true}))),
            (false, true) => (StatusCode::OK, Json(json!({"id": id}))),
            (false, false) => (StatusCode::NO_CONTENT, Json(Value::Null)),
        }
    }

    /// As packages/channels-bridge/src/outbound.ts reads a request.
    fn bridge_call(&self, body: &Value) -> (String, String) {
        let action = body["action"].as_str().unwrap_or("send_message");
        let field = |name: &str| body[name].as_str().unwrap_or_default();
        let interaction = matches!(
            action,
            "edit_interaction_original"
                | "send_interaction_followup"
                | "delete_interaction_original"
        );
        let deletes = self.bridge_deletes.load(Ordering::SeqCst);
        if interaction && (deletes || action != "delete_interaction_original") {
            assert_eq!(field("interactionToken"), TOKEN);
            assert_eq!(field("applicationId"), APP);
            assert!(!field("externalScopeId").is_empty());
        } else if field("guildId").is_empty() || field("channelId").is_empty() {
            return ("unknown missing_target".into(), String::new());
        } else {
            assert_eq!(field("guildId"), "G1");
        }
        let message = field("messageId");
        match action {
            "typing" => (format!("typing {}", field("channelId")), String::new()),
            "send_message" => (
                format!("post {}: {}", field("channelId"), shown(body)),
                "500".into(),
            ),
            "edit_message" => (format!("edit {message}: {}", shown(body)), message.into()),
            "delete_message" if deletes => (format!("delete {message}"), String::new()),
            "edit_interaction_original" => (format!("reply: {}", shown(body)), "700".into()),
            "delete_interaction_original" => ("delete reply".into(), String::new()),
            "send_interaction_followup" => (format!("follow-up: {}", shown(body)), "800".into()),
            _ => ("unknown unsupported_action".into(), String::new()),
        }
    }
}

fn direct_call(method: &Method, path: &str, body: &Value) -> (String, String) {
    let parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    let call = match (method.as_str(), parts.as_slice()) {
        ("POST", ["channels", channel, "typing"]) => format!("typing {channel}"),
        ("POST", ["channels", channel, "messages"]) => format!("post {channel}: {}", shown(body)),
        ("PATCH", ["channels", _, "messages", id]) => format!("edit {id}: {}", shown(body)),
        ("DELETE", ["channels", _, "messages", id]) => format!("delete {id}"),
        ("PATCH", ["webhooks", APP, TOKEN, "messages", "@original"]) => {
            format!("reply: {}", shown(body))
        }
        ("DELETE", ["webhooks", APP, TOKEN, "messages", "@original"]) => "delete reply".into(),
        ("POST", ["webhooks", APP, TOKEN]) => format!("follow-up: {}", shown(body)),
        ("POST", ["interactions", _, _, "callback"]) => format!("ack {}", body["type"]),
        other => panic!("unexpected call {other:?}"),
    };
    let id = match call.split(' ').next() {
        Some("post") => "500",
        Some("edit") => parts[3],
        Some("reply:") => "700",
        _ => "800",
    };
    (call, id.to_owned())
}

/// The message as a person sees it. An edit that does not say which buttons it has keeps the old ones: that is a bug.
fn shown(body: &Value) -> String {
    let mut text = body["content"].as_str().unwrap_or_default().to_owned();
    match body["components"].as_array() {
        Some(rows) if !rows.is_empty() => {
            let button = &rows[0]["components"][0];
            text.push_str(&format!(
                " [{}]",
                button["label"].as_str().unwrap_or_default()
            ));
        }
        Some(_) => {}
        None => text.push_str(" [unchanged]"),
    }
    if body["flags"] == json!(64) || body["ephemeral"] == json!(true) {
        text.push_str(" (private)");
    }
    text
}
