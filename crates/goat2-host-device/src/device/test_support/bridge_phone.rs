//! A fake Android companion app for `goat2-android-bridge/v1`: it dials the real upgrade route with
//! the code a person would scan, checks the host's proof, and answers requests from a scripted
//! screen. It does no checks of its own, so a test proves what this host refuses.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex as StdMutex, MutexGuard};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use futures_util::{SinkExt, StreamExt};
use rand::RngCore;
use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::{Error as WsError, Message};

use crate::device::android_bridge_pairing::{HEADER_DEVICE, HEADER_NONCE, HEADER_PROOF, proof};

/// Longest a test waits for something that should happen at once.
const PATIENCE: Duration = Duration::from_secs(10);

pub struct PhoneScript {
    /// The observe result without its `snapshotId`.
    pub screen: Value,
    pub picture: Vec<u8>,
    pub secure_picture: bool,
    pub notifications: Value,
    pub paused: bool,
    /// The pause was pressed on the phone, so the host cannot lift it.
    pub paused_on_phone: bool,
    /// None is an app from before the pause epoch.
    pub pause_epoch: Option<u64>,
    /// Operations answered with this error code.
    pub refuse: HashMap<&'static str, &'static str>,
    /// Why the service is away, in every refusal.
    pub disconnect_reason: Option<&'static str>,
    /// The app the phone opens web addresses with.
    pub url_handler: &'static str,
    /// Operations that get no answer until [FakeBridgePhone::release].
    pub hold: HashSet<&'static str>,
    requests: Vec<Value>,
    held: Vec<Value>,
    snapshot: u64,
    replied: HashSet<String>,
}

pub struct FakeBridgePhone {
    script: Arc<StdMutex<PhoneScript>>,
    out: mpsc::UnboundedSender<Message>,
    changed: watch::Receiver<u64>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for FakeBridgePhone {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub fn node(r: &str, role: &str, text: &str, y: f64) -> Value {
    json!({
        "ref": r, "role": role, "text": text,
        "bounds": { "x": 100.0, "y": y, "width": 200.0, "height": 40.0 },
        "enabled": true, "editable": role == "edit_text", "focused": false, "passwordField": false,
    })
}

/// A chat screen: a button, a focused text field, and a password field whose text the phone wrongly
/// sends.
pub fn chat_screen() -> Value {
    let mut field = node("@e2", "edit_text", "draft", 300.0);
    field["focused"] = json!(true);
    let mut password = node("@e3", "edit_text", "hunter2", 400.0);
    password["passwordField"] = json!(true);
    json!({
        "packageName": "com.example.chat", "width": 1080, "height": 2400,
        "orientation": "portrait", "locked": false, "secureScreen": false,
        "nodes": [node("@e1", "button", "Send", 200.0), field, password],
    })
}

/// A small JPEG with a comment segment and bytes after its end.
pub fn marked_jpeg(marker: &str) -> Vec<u8> {
    let picture = image::RgbImage::from_pixel(54, 120, image::Rgb([20, 120, 220]));
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new(&mut jpeg)
        .encode_image(&picture)
        .unwrap();
    let mut out = jpeg[..2].to_vec();
    out.extend([0xFF, 0xFE]);
    out.extend(u16::try_from(marker.len() + 2).unwrap().to_be_bytes());
    out.extend(marker.as_bytes());
    out.extend(&jpeg[2..]);
    out.extend(marker.as_bytes());
    out
}

impl PhoneScript {
    fn new() -> Self {
        Self {
            screen: chat_screen(),
            picture: marked_jpeg("PRIVATE-MARKER"),
            secure_picture: false,
            notifications: json!([{
                "key": "n1", "identityHash": "h1", "packageName": "com.example.chat",
                "title": "Mina", "text": "Where are you?", "postedAtMs": 1, "canReply": true,
            }]),
            paused: false,
            paused_on_phone: false,
            pause_epoch: Some(0),
            refuse: HashMap::new(),
            disconnect_reason: None,
            url_handler: "com.example.browser",
            hold: HashSet::new(),
            requests: Vec::new(),
            held: Vec::new(),
            snapshot: 0,
            replied: HashSet::new(),
        }
    }

    fn answer(&mut self, request: &Value) -> Value {
        let id = request["id"].clone();
        let op = request["op"].as_str().unwrap_or_default();
        let params = &request["params"];
        let refuse = |code: &str| json!({ "id": id, "ok": false, "error": { "code": code, "message": format!("echo {params}"), "retryable": false, "disconnectReason": self.disconnect_reason } });
        if let Some(code) = self.refuse.get(op) {
            return refuse(code);
        }
        let latest = format!("s{}", self.snapshot);
        if params["snapshotId"].as_str().is_some_and(|s| s != latest) {
            return refuse("stale_snapshot");
        }
        let result = match op {
            "health" => json!({
                "protocol": "goat2-android-bridge/v1", "pauseEpoch": self.pause_epoch, "deviceId": "emulator-5554",
                "model": "Pixel 9", "osVersion": "16", "sdkInt": 36, "appVersion": "0.1.0",
                "paused": self.paused, "revoked": false, "locked": false,
            }),
            "observe" => {
                self.snapshot += 1;
                let mut screen = self.screen.clone();
                screen["snapshotId"] = json!(format!("s{}", self.snapshot));
                screen
            }
            "screenshot" if self.secure_picture => json!({ "secureScreen": true }),
            "screenshot" => json!({
                "secureScreen": false, "mimeType": "image/jpeg", "width": 54, "height": 120,
                "dataBase64": STANDARD.encode(&self.picture),
            }),
            "resolve_url" => json!({ "packageName": self.url_handler }),
            "notifications_list" => json!({ "notifications": self.notifications }),
            "notification_reply" => {
                let op_id = params["operationId"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned();
                let known = self.notifications.as_array().is_some_and(|all| {
                    all.iter().any(|n| {
                        n["key"] == params["key"] && n["identityHash"] == params["identityHash"]
                    })
                });
                if self.replied.contains(&op_id) {
                    json!({ "status": "duplicate_suppressed" })
                } else if known {
                    self.replied.insert(op_id);
                    json!({ "status": "sent" })
                } else {
                    return refuse("conversation_changed");
                }
            }
            "control_state" => {
                match params["action"].as_str() {
                    Some("resume") if self.paused_on_phone => return refuse("paused"),
                    Some("resume") => self.paused = false,
                    Some("pause") => self.paused = true,
                    _ => {}
                }
                json!({ "paused": self.paused, "revoked": params["action"] == "revoke_all" })
            }
            _ => json!({}),
        };
        json!({ "id": id, "ok": true, "result": result })
    }
}

/// The address and token of a pairing code.
pub fn read_code(uri: &str) -> (String, String) {
    let url = url::Url::parse(uri).unwrap();
    let field = |name: &str| {
        url.query_pairs()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.into_owned())
            .unwrap()
    };
    (field("endpoint"), field("token"))
}

pub fn fresh_nonce() -> String {
    let mut nonce = [0u8; 32];
    rand::rng().fill_bytes(&mut nonce);
    URL_SAFE_NO_PAD.encode(nonce)
}

impl FakeBridgePhone {
    /// Dials with the code. The error is the HTTP status of a refusal.
    pub async fn connect(uri: &str, device: &str) -> Result<Self, u16> {
        Self::connect_with(uri, device, &fresh_nonce(), |_| {}).await
    }

    pub async fn connect_with(
        uri: &str,
        device: &str,
        nonce: &str,
        change: impl FnOnce(&mut PhoneScript),
    ) -> Result<Self, u16> {
        let (endpoint, token) = read_code(uri);
        let mut request = endpoint.into_client_request().unwrap();
        let mine = proof(&token, "device", device, nonce).unwrap();
        for (name, value) in [
            (HEADER_DEVICE, device),
            (HEADER_NONCE, nonce),
            (HEADER_PROOF, mine.as_str()),
        ] {
            request
                .headers_mut()
                .insert(name, HeaderValue::from_str(value).unwrap());
        }
        let (socket, response) = match tokio_tungstenite::connect_async(request).await {
            Ok(connected) => connected,
            Err(WsError::Http(response)) => return Err(response.status().as_u16()),
            Err(err) => panic!("companion dial failed: {err}"),
        };
        assert_eq!(
            response.headers()[HEADER_PROOF].to_str().unwrap(),
            proof(&token, "host", device, nonce).unwrap(),
            "the host must prove the pairing as well"
        );
        let mut script = PhoneScript::new();
        change(&mut script);
        let script = Arc::new(StdMutex::new(script));
        let (out, mut outgoing) = mpsc::unbounded_channel::<Message>();
        let (count, changed) = watch::channel(0u64);
        let (state, reply) = (script.clone(), out.clone());
        let task = tokio::spawn(async move {
            let (mut tx, mut rx) = socket.split();
            loop {
                tokio::select! {
                    message = outgoing.recv() => {
                        let Some(message) = message else { break };
                        if tx.send(message).await.is_err() { break }
                    }
                    message = rx.next() => {
                        let Some(Ok(message)) = message else { break };
                        let Message::Text(text) = message else { continue };
                        let request: Value = serde_json::from_str(&text).unwrap();
                        let answer = {
                            let mut state = state.lock().unwrap();
                            state.requests.push(request.clone());
                            if state.hold.contains(request["op"].as_str().unwrap_or_default()) {
                                state.held.push(request);
                                None
                            } else {
                                Some(state.answer(&request))
                            }
                        };
                        if let Some(answer) = answer {
                            let _ = reply.send(Message::text(answer.to_string()));
                        }
                        count.send_modify(|n| *n += 1);
                    }
                }
            }
        });
        Ok(Self {
            script,
            out,
            changed,
            task,
        })
    }

    pub fn script(&self) -> MutexGuard<'_, PhoneScript> {
        self.script.lock().unwrap()
    }

    /// The parameters of every `op` request so far.
    pub fn sent(&self, op: &str) -> Vec<Value> {
        self.script()
            .requests
            .iter()
            .filter(|r| r["op"] == op)
            .map(|r| r["params"].clone())
            .collect()
    }

    /// Waits until `op` was requested `times` times.
    pub async fn asked(&self, op: &str, times: usize) {
        let mut changed = self.changed.clone();
        let reached = changed.wait_for(|_| self.sent(op).len() >= times);
        tokio::time::timeout(PATIENCE, reached)
            .await
            .unwrap_or_else(|_| panic!("{op} was not requested {times} times"))
            .unwrap();
    }

    /// Answers the held requests, and holds no more.
    pub fn release(&self) {
        let answers: Vec<Value> = {
            let mut state = self.script();
            state.hold.clear();
            let held = std::mem::take(&mut state.held);
            held.iter().map(|r| state.answer(r)).collect()
        };
        for answer in answers {
            self.raw(&answer.to_string());
        }
    }

    pub fn event(&self, kind: &str, payload: Value) {
        self.raw(&json!({ "event": kind, "tsMs": 1, "payload": payload }).to_string());
    }

    pub fn raw(&self, frame: &str) {
        let _ = self.out.send(Message::text(frame.to_owned()));
    }

    /// Closes the connection right after everything already said.
    pub fn close(&self) {
        let _ = self.out.send(Message::Close(None));
    }

    /// Drops the connection without a goodbye.
    pub fn cut(&self) {
        self.task.abort();
    }

    /// Waits until the host ended the connection.
    pub async fn ended(&mut self) {
        tokio::time::timeout(PATIENCE, &mut self.task)
            .await
            .expect("the host kept the connection open")
            .ok();
    }
}
