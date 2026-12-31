//! Simulator before alpha.30, with a dropped Cmd+V at the 32-byte boundary (#7409).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_contracts::{RunId, ThreadId};
use goat2_phone::Goat2PhoneAdapter;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;

use super::*;

const DEVICE: &str = "sim-1";
const APP: &str = "si.goat.goat2.mobile.dev";
const DRIVER_LIMIT: usize = 31;

/// What goes wrong on the phone, counted in pieces sent after the first.
#[derive(Clone, Copy, PartialEq)]
enum Fault {
    None,
    /// The app keeps only this many characters.
    KeepsOnly(usize),
    /// Another app comes to the front after this many pieces.
    OtherAppAfter(usize),
    /// A password screen shows after this many pieces.
    SecureAfter(usize),
    /// The driver does not know whether this piece landed.
    UnknownAt(usize),
    /// The driver never answers this piece.
    HangsAt(usize),
    /// The focus goes to a second field after this many pieces. It holds the same text already.
    TwinField,
    ConflictingFocus,
    LostFocusAfter(usize),
    /// The text shows up in a field of another place after this many pieces.
    MovesAsideAfter(usize),
    /// Another app with the same field comes to the front as soon as the first piece is in.
    OtherAppAtOnce,
    /// The app drops white space at the end.
    Trims,
    /// The tree shows the last piece only on the second look.
    ShowsLate,
}

struct Sim {
    platform: &'static str,
    fault: Fault,
    filled: bool,
    field: String,
    pieces: usize,
    looks_since_input: usize,
    before_input: String,
    /// fill, text or observe, with the text that was sent.
    calls: Vec<(String, String)>,
}

impl Sim {
    fn screen(&mut self) -> Value {
        let after = |n: usize| self.pieces >= n;
        let app = match self.fault {
            Fault::OtherAppAfter(n) if after(n) => "com.example.chat",
            Fault::OtherAppAtOnce if self.filled => "com.example.chat",
            _ => APP,
        };
        let secure = matches!(self.fault, Fault::SecureAfter(n) if after(n));
        let shown = match self.fault {
            Fault::ShowsLate if self.looks_since_input == 0 => self.before_input.clone(),
            _ => self.field.clone(),
        };
        let x = match self.fault {
            Fault::MovesAsideAfter(n) if after(n) => 60.0,
            _ => 20.0,
        };
        let field = |id: &str, x: f64, y: f64| {
            json!({
                "elementRef": { "snapshotId": "s", "refId": id }, "role": "text_field",
                "label": "Pairing link", "value": shown, "enabled": true, "isSecure": false,
                "bounds": { "x": x, "y": y, "width": 360.0, "height": 44.0 }
            })
        };
        let mut elements = vec![field("@e1", x, 200.0)];
        // The daemon serializes only positive focus. A lost focus has no key at all.
        if self.filled && !matches!(self.fault, Fault::LostFocusAfter(n) if after(n)) {
            elements[0]["focused"] = json!(true);
        }
        if self.fault == Fault::TwinField {
            elements.push(field("@e2", x, 300.0));
        }
        if self.fault == Fault::ConflictingFocus {
            let mut other = field("@e2", x, 300.0);
            other["value"] = json!("");
            other["focused"] = json!(true);
            elements.push(other);
        }
        json!({
            "deviceId": DEVICE, "platform": self.platform, "orientation": "portrait",
            "foregroundBundle": app, "locked": false, "secureScreenDetected": secure,
            "privacyCurtainActive": false, "hasPasswordField": secure, "surfaceAttested": true,
            "viewportWidth": 402.0, "viewportHeight": 874.0,
            "elements": elements
        })
    }

    fn fill(&mut self, text: &str) -> Value {
        self.calls.push(("fill".to_owned(), text.to_owned()));
        self.before_input = std::mem::take(&mut self.field);
        self.looks_since_input = 0;
        let keyed = text.bytes().all(|b| (0x20..0x7f).contains(&b));
        if self.platform == "ios_simulator" && keyed && text.len() > DRIVER_LIMIT {
            return json!({
                "verdict": "unverifiable", "effect": "unknown", "snapshotId": null,
                "errorCode": "unknown_action_effect", "nothingSent": false, "detail": {}
            });
        }
        self.field = text.to_owned();
        self.filled = true;
        confirmed(json!({ "method": "phone.fill" }))
    }

    fn append(&mut self, text: &str) -> Value {
        self.calls.push(("text".to_owned(), text.to_owned()));
        self.pieces += 1;
        self.before_input = self.field.clone();
        self.looks_since_input = 0;
        self.field.push_str(text);
        if let Fault::KeepsOnly(n) = self.fault {
            self.field.truncate(n);
        }
        if self.fault == Fault::Trims {
            self.field.truncate(self.field.trim_end().len());
        }
        json!({ "effect": if self.fault == Fault::UnknownAt(self.pieces) { "unknown" } else { "done" } })
    }
}

fn confirmed(detail: Value) -> Value {
    json!({
        "verdict": "confirmed", "effect": "done", "snapshotId": null, "errorCode": null,
        "nothingSent": false, "detail": detail
    })
}

struct Phone {
    engine: Goat2PhoneEngine,
    adapter: Arc<Goat2PhoneAdapter>,
    /// Told when the driver has a piece it never answers.
    unanswered: Arc<tokio::sync::Notify>,
    sim: Arc<Mutex<Sim>>,
    server: tokio::task::JoinHandle<()>,
    _dir: tempfile::TempDir,
}

impl Drop for Phone {
    fn drop(&mut self) {
        self.server.abort();
    }
}

fn phone_on(platform: &'static str, fault: Fault) -> Phone {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("s.sock");
    let listener = UnixListener::bind(&sock).unwrap();
    let sim = Arc::new(Mutex::new(Sim {
        platform,
        fault,
        filled: false,
        field: "https://old.example.com".to_owned(),
        pieces: 0,
        looks_since_input: 0,
        before_input: String::new(),
        calls: Vec::new(),
    }));
    let state = Arc::clone(&sim);
    let hung: Arc<tokio::sync::Notify> = Arc::default();
    let hangs_now = Arc::clone(&hung);
    let server = tokio::spawn(async move {
        let mut looks = 0;
        let mut unanswered = Vec::new();
        while let Ok((stream, _)) = listener.accept().await {
            let (read, mut write) = stream.into_split();
            let mut line = String::new();
            if BufReader::new(read).read_line(&mut line).await.unwrap_or(0) == 0 {
                continue;
            }
            let req: Value = serde_json::from_str(line.trim()).unwrap();
            let params = &req["params"];
            let mut hangs = false;
            let result = {
                let mut sim = state.lock().unwrap();
                match req["method"].as_str().unwrap_or_default() {
                    "status" => Some(
                        json!({ "capabilities": { "tapPoint": true, "foregroundBinding": true } }),
                    ),
                    "observe" => {
                        let mut reply = confirmed(sim.screen());
                        if params["background"] != true {
                            looks += 1;
                            sim.looks_since_input += 1;
                            sim.calls.push(("observe".to_owned(), String::new()));
                        }
                        reply["snapshotId"] = json!(format!("snap_{looks}"));
                        Some(reply)
                    }
                    "act" => Some(sim.fill(params["command"]["text"].as_str().unwrap())),
                    "live_input" => {
                        assert_eq!(params["expectedForegroundBundle"], APP);
                        let reply = sim.append(params["event"]["text"].as_str().unwrap());
                        hangs = sim.fault == Fault::HangsAt(sim.pieces);
                        Some(reply)
                    }
                    "clear_taint" => Some(json!(true)),
                    _ => None,
                }
            };
            if hangs {
                unanswered.push(write);
                hangs_now.notify_one();
                continue;
            }
            let out = match result {
                Some(result) => json!({ "id": req["id"], "ok": true, "result": result }),
                None => {
                    json!({ "id": req["id"], "ok": false, "error": { "code": "method_not_found", "message": "no" } })
                }
            };
            let _ = write.write_all(format!("{out}\n").as_bytes()).await;
        }
    });
    let adapter = Arc::new(Goat2PhoneAdapter::with_sidecar_socket(&sock));
    Phone {
        engine: Goat2PhoneEngine::with_access_policy(
            Arc::clone(&adapter),
            Arc::new(AllowAllPhonePolicy),
        ),
        adapter,
        unanswered: hung,
        sim,
        server,
        _dir: dir,
    }
}

impl Phone {
    async fn call(
        &self,
        method: PhoneMethod,
        args: Value,
        time: Duration,
    ) -> Result<PhoneReply, PhoneError> {
        let ctx = PhoneCallCtx {
            thread: ThreadId::new("t-long-text"),
            run_id: RunId::new("run-1"),
            turn_id: "turn-1".to_owned(),
            cell_id: "cell-1".to_owned(),
            call_id: 1,
            binding: Some(PhoneBinding {
                device_id: DEVICE.to_owned(),
                control_epoch: Some(1),
                host: None,
            }),
            target_ref: None,
            limits: AppLimits::default(),
            deadline: tokio::time::Instant::now() + time,
            secret_requests: None,
            cursor_batch_hook: None,
            upload_roots: Default::default(),
        };
        self.engine.call(ctx, method, args).await
    }

    async fn type_text(&self, text: &str) -> Result<PhoneReply, PhoneError> {
        self.type_within(text, Duration::from_secs(60)).await
    }

    async fn type_within(&self, text: &str, time: Duration) -> Result<PhoneReply, PhoneError> {
        self.call(
            PhoneMethod::PhoneObserve,
            json!({}),
            Duration::from_secs(60),
        )
        .await
        .unwrap();
        let args = json!({ "ref": "@e1", "text": text });
        self.call(PhoneMethod::PhoneType, args, time).await
    }

    fn field(&self) -> String {
        self.sim.lock().unwrap().field.clone()
    }

    fn sent(&self) -> Vec<(String, String)> {
        let calls = self.sim.lock().unwrap().calls.clone();
        calls
            .into_iter()
            .filter(|(what, _)| what != "observe")
            .collect()
    }
}

/// As long as the pairing link in the report.
fn pairing_link() -> String {
    let link = format!("goat2-dev://pair?pen={}", "Ab1_-9xY".repeat(27));
    assert_eq!(link.len(), 237);
    link
}

#[tokio::test]
async fn a_pairing_link_is_typed_whole() {
    let phone = phone_on("ios_simulator", Fault::None);
    let link = pairing_link();
    let reply = phone.type_text(&link).await.unwrap();
    assert_eq!(phone.field(), link);
    assert_eq!(reply.value["screenVerified"], true, "{}", reply.value);
    assert_eq!(reply.effect, Effect::Started);
    // The first piece replaces the old text, the others follow it.
    let sent = phone.sent();
    assert_eq!(sent[0].0, "fill");
    assert!(sent[1..].iter().all(|(what, _)| what == "text"));
    assert!(sent.iter().all(|(_, text)| text.len() <= DRIVER_LIMIT));
    let all: String = sent.into_iter().map(|(_, text)| text).collect();
    assert_eq!(all, link);
    // The link lets a phone in: the reply does not repeat it.
    assert!(!reply.value.to_string().contains("Ab1_"), "{}", reply.value);
}

#[tokio::test]
async fn every_length_around_the_limit_arrives() {
    for length in [1, 24, 30, 31, 32, 38, 48, 49, 72] {
        let phone = phone_on("ios_simulator", Fault::None);
        let text: String = ('a'..='z').cycle().take(length).collect();
        phone.type_text(&text).await.unwrap();
        assert_eq!(phone.field(), text, "{length}");
        assert_eq!(phone.sent().len() == 1, length <= DRIVER_LIMIT, "{length}");
    }
}

/// Text up to the limit, text the driver pastes, and other phones keep the one fill.
#[tokio::test]
async fn everything_else_is_still_one_fill() {
    let long = pairing_link();
    let pasted = "배포 상태를 정리해서 알려 주세요. ".repeat(4);
    let lines = "first line of a note\nsecond line of a note\n";
    for (platform, text) in [
        ("ios_simulator", "a text of just thirty letters."),
        ("ios_simulator", lines),
        ("physical_ios", long.as_str()),
        ("android_emulator", long.as_str()),
        ("physical_android", pasted.as_str()),
    ] {
        let phone = phone_on(platform, Fault::None);
        phone.type_text(text).await.unwrap();
        assert_eq!(phone.sent(), [("fill".to_owned(), text.to_owned())]);
    }
}

#[tokio::test]
async fn text_the_app_does_not_keep_is_reported_and_no_more_is_sent() {
    let phone = phone_on("ios_simulator", Fault::KeepsOnly(40));
    let stopped = phone.type_text(&pairing_link()).await.unwrap_err();
    assert_eq!(stopped.code(), "text_not_confirmed");
    assert_eq!(stopped.effect(), Effect::Started);
    assert!(!stopped.message().contains("nothing was sent"));
    assert_eq!(phone.sent().len(), 2, "24 fit, the second piece did not");
    // The session is not tainted: what is in the field is known to differ, and typing again replaces it.
    phone.type_text("short").await.unwrap();
    assert_eq!(phone.field(), "short");
}

#[tokio::test]
async fn the_rest_never_goes_to_an_app_or_a_password_screen_that_came_up() {
    for (fault, code) in [
        (Fault::OtherAppAfter(1), "foreground_changed"),
        (Fault::OtherAppAtOnce, "foreground_changed"),
        (Fault::SecureAfter(1), "secure_screen_detected"),
    ] {
        let phone = phone_on("ios_simulator", fault);
        let stopped = phone.type_text(&pairing_link()).await.unwrap_err();
        assert_eq!(stopped.code(), code);
        assert_eq!(stopped.effect(), Effect::Started, "{code}");
        assert!(!stopped.message().contains("nothing was sent"), "{code}");
        let sent = if fault == Fault::OtherAppAtOnce { 1 } else { 2 };
        assert_eq!(phone.sent().len(), sent, "{code}");
    }
}

/// Text in some field is not proof that the field it belongs to has it, nor that this one has the focus.
#[tokio::test]
async fn the_rest_goes_only_to_the_field_that_got_the_beginning() {
    for (fault, sent) in [
        (Fault::TwinField, 1),
        (Fault::ConflictingFocus, 1),
        (Fault::LostFocusAfter(0), 1),
        (Fault::LostFocusAfter(1), 2),
        (Fault::MovesAsideAfter(1), 2),
    ] {
        let phone = phone_on("ios_simulator", fault);
        let stopped = phone.type_text(&pairing_link()).await.unwrap_err();
        assert_eq!(stopped.code(), "text_not_confirmed");
        assert_eq!(phone.sent().len(), sent);
    }
}

#[tokio::test]
async fn an_unknown_piece_ends_the_call_as_unknown() {
    let phone = phone_on("ios_simulator", Fault::UnknownAt(2));
    let stopped = phone.type_text(&pairing_link()).await.unwrap_err();
    assert_eq!(stopped.code(), "unknown_outcome");
    assert_eq!(stopped.effect(), Effect::Unknown);
    assert_eq!(phone.sent().len(), 3);
    assert!(phone.adapter.is_tainted(DEVICE).await.unwrap());
}

/// The cell ends while a piece is on its way: it may still land, so the next input waits for a look.
#[tokio::test]
async fn a_call_cut_off_in_a_piece_leaves_the_session_tainted() {
    let phone = phone_on("ios_simulator", Fault::HangsAt(1));
    let link = pairing_link();
    tokio::select! {
        ended = phone.type_text(&link) => panic!("no answer came, but the call ended: {ended:?}"),
        () = phone.unanswered.notified() => {}
    }
    assert!(phone.adapter.is_tainted(DEVICE).await.unwrap());
}

#[tokio::test]
async fn a_tree_that_is_late_is_read_again() {
    let phone = phone_on("ios_simulator", Fault::ShowsLate);
    let link = pairing_link();
    phone.type_text(&link).await.unwrap();
    assert_eq!(phone.field(), link);
}

/// An app that keeps 210 of 320 characters must not get the rest, and the text is not called whole.
#[tokio::test]
async fn a_long_beginning_is_not_the_text() {
    let phone = phone_on("ios_simulator", Fault::KeepsOnly(210));
    let stopped = phone.type_text(&"abcdefgh".repeat(40)).await.unwrap_err();
    assert_eq!(stopped.code(), "text_not_confirmed");
    assert_eq!(phone.field().len(), 210);
    assert_eq!(
        phone.sent().len(),
        9,
        "nine pieces are the first to pass 210"
    );
}

/// Drivers and apps may drop white space at the end. That is said, not hidden.
#[tokio::test]
async fn white_space_that_does_not_show_at_the_end_is_not_called_verified() {
    let text = format!("{}  ", "word and ".repeat(8).trim_end());
    let phone = phone_on("ios_simulator", Fault::Trims);
    let reply = phone.type_text(&text).await.unwrap();
    assert_eq!(phone.field(), text.trim_end());
    assert_eq!(reply.value["screenVerified"], false, "{}", reply.value);
    assert_eq!(reply.value["verdict"], "delivered");
    let phone = phone_on("ios_simulator", Fault::None);
    let reply = phone.type_text(&text).await.unwrap();
    assert_eq!(reply.value["screenVerified"], true, "{}", reply.value);
}

#[tokio::test]
async fn too_little_time_for_the_whole_text_sends_none_of_it() {
    let phone = phone_on("ios_simulator", Fault::None);
    let time = Duration::from_secs(5);
    let refused = phone.type_within(&pairing_link(), time).await.unwrap_err();
    assert_eq!(refused.code(), "deadline_exceeded");
    assert_eq!(refused.effect(), Effect::NotSent);
    assert!(phone.sent().is_empty());
    assert_eq!(phone.field(), "https://old.example.com");
}
