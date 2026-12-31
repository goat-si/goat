//! Field reports from iOS Build 31 against `screen.phone()`: typing into a chat bubble, Korean text
//! typed while the keyboard was closed, refusals without a cause, and pictures lost in a batch.

use std::sync::{Arc, Mutex};

use base64::Engine as _;
use goat2_contracts::{RunId, ThreadId};
use goat2_phone::Goat2PhoneAdapter;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;

use super::*;

const DEVICE: &str = "sim-1";
const APP: &str = "si.goat.goat2.mobile.dev";
const COMPOSER: &str = "GOAT에게 메시지 보내기";
const BUBBLE: &str = "Replay (dev) answered this prompt with its default turn.";

fn el(id: &str, role: &str, label: &str, value: &str, bounds: [f64; 4]) -> Value {
    json!({
        "elementRef": { "snapshotId": "snap_1", "refId": id }, "role": role, "label": label, "value": value,
        "bounds": { "x": bounds[0], "y": bounds[1], "width": bounds[2], "height": bounds[3] },
        "enabled": true, "isSecure": false
    })
}

/// The bot chat as the field report recorded it, with the keyboard closed.
fn chat() -> Value {
    screen(
        APP,
        json!([
            el("@e1", "text_view", "", BUBBLE, [30.0, 711.0, 292.0, 43.0]),
            el("@e2", "text_view", BUBBLE, "", [30.0, 711.0, 291.0, 42.0]),
            el("@e3", "text_view", COMPOSER, "", [58.0, 790.0, 236.0, 36.0]),
            el("@e4", "button", "Send", "", [340.0, 790.0, 36.0, 36.0]),
        ]),
    )
}

/// The same chat after the keyboard moved the composer to `y`.
fn chat_with_keyboard(y: f64) -> Value {
    let mut detail = screen(
        APP,
        json!([
            el("@e7", "text_view", COMPOSER, "", [26.0, y, 350.0, 56.0]),
            el(
                "@e8",
                "keyboard_key",
                "Next keyboard",
                "",
                [8.0, 800.0, 45.0, 45.0]
            ),
            el("@e9", "keyboard_key", "q", "", [8.0, 560.0, 30.0, 42.0]),
        ]),
    );
    detail["keyboardSummary"] = json!({ "visible": true, "omittedKeyCount": 30 });
    detail
}

fn screen(app: &str, elements: Value) -> Value {
    json!({
        "deviceId": DEVICE, "platform": "ios_simulator", "orientation": "portrait",
        "foregroundBundle": app, "locked": false, "secureScreenDetected": false,
        "privacyCurtainActive": false, "hasPasswordField": false, "surfaceAttested": true,
        "viewportWidth": 402.0, "viewportHeight": 874.0, "elements": elements
    })
}

fn done() -> Value {
    json!({
        "verdict": "confirmed", "effect": "done", "snapshotId": null, "errorCode": null,
        "nothingSent": false, "detail": {}
    })
}

type Calls = Arc<Mutex<Vec<(String, Value)>>>;

struct Phone {
    engine: Goat2PhoneEngine,
    /// Input and foreground reads in order: `tap`, `observe` or `fill`, with the parameters.
    calls: Calls,
    server: tokio::task::JoinHandle<()>,
    _dir: tempfile::TempDir,
}

impl Drop for Phone {
    fn drop(&mut self) {
        self.server.abort();
    }
}

/// A sidecar that shows `frames` in turn on foreground reads and keeps the last. Reads in the
/// background show the current one again.
fn phone(frames: Vec<Value>) -> Phone {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("s.sock");
    let listener = UnixListener::bind(&sock).unwrap();
    let calls: Calls = Arc::default();
    let seen = Arc::clone(&calls);
    let server = tokio::spawn(async move {
        let mut at = 0usize;
        while let Ok((stream, _)) = listener.accept().await {
            let (read, mut write) = stream.into_split();
            let mut line = String::new();
            if BufReader::new(read).read_line(&mut line).await.unwrap_or(0) == 0 {
                continue;
            }
            let req: Value = serde_json::from_str(line.trim()).unwrap();
            let params = req["params"].clone();
            let note = |what: &str| seen.lock().unwrap().push((what.to_owned(), params.clone()));
            let result = match req["method"].as_str().unwrap_or_default() {
                "status" => {
                    json!({ "capabilities": { "tapPoint": true, "foregroundBinding": true } })
                }
                "observe" => {
                    let background = params["background"] == true;
                    if !background {
                        note("observe");
                        at += 1;
                    }
                    let shown = at.max(1);
                    let frame = &frames[(shown - 1).min(frames.len() - 1)];
                    let mut reply = done();
                    reply["snapshotId"] = json!(format!("snap_{shown}"));
                    reply["detail"] = frame.clone();
                    reply
                }
                "tap_point" => {
                    note("tap");
                    done()
                }
                "act" => {
                    note(params["command"]["type"].as_str().unwrap_or("act"));
                    done()
                }
                "clear_taint" => json!(true),
                _ => {
                    let error = json!({ "code": "method_not_found", "message": "no" });
                    let out = json!({ "id": req["id"], "ok": false, "error": error });
                    let _ = write.write_all(format!("{out}\n").as_bytes()).await;
                    continue;
                }
            };
            let out = json!({ "id": req["id"], "ok": true, "result": result });
            let _ = write.write_all(format!("{out}\n").as_bytes()).await;
        }
    });
    let adapter = Arc::new(Goat2PhoneAdapter::with_sidecar_socket(&sock));
    Phone {
        engine: Goat2PhoneEngine::with_access_policy(adapter, Arc::new(AllowAllPhonePolicy)),
        calls,
        server,
        _dir: dir,
    }
}

impl Phone {
    async fn call(&self, method: PhoneMethod, args: Value) -> Result<PhoneReply, PhoneError> {
        let ctx = PhoneCallCtx {
            thread: ThreadId::new("t-build31"),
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
            deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(60),
            secret_requests: None,
            cursor_batch_hook: None,
            upload_roots: Default::default(),
        };
        self.engine.call(ctx, method, args).await
    }

    async fn observe(&self) -> Result<PhoneReply, PhoneError> {
        self.call(PhoneMethod::PhoneObserve, json!({})).await
    }

    async fn type_into(&self, id: &str, text: &str) -> Result<PhoneReply, PhoneError> {
        let args = json!({ "ref": id, "text": text });
        self.call(PhoneMethod::PhoneType, args).await
    }

    fn order(&self) -> Vec<String> {
        let calls = self.calls.lock().unwrap();
        calls.iter().map(|(what, _)| what.clone()).collect()
    }

    fn last(&self, what: &str) -> Value {
        let calls = self.calls.lock().unwrap();
        let found = calls.iter().rev().find(|(w, _)| w == what);
        found.map(|(_, params)| params.clone()).unwrap_or_default()
    }
}

#[tokio::test]
async fn typing_into_a_bubble_or_a_button_is_refused_before_anything_is_sent() {
    let phone = phone(vec![chat()]);
    phone.observe().await.unwrap();
    for id in ["@e1", "@e2", "@e4"] {
        for text in ["hello", "안녕"] {
            let refused = phone.type_into(id, text).await.unwrap_err();
            assert_eq!(refused.code(), "not_editable", "{id}");
            assert_eq!(refused.effect(), Effect::NotSent, "{id}");
        }
    }
    assert_eq!(phone.order(), ["observe"]);

    phone.type_into("@e3", "hello").await.unwrap();
    assert_eq!(phone.order(), ["observe", "fill"]);
}

/// Safari's address button becomes a text field when it is tapped.
#[tokio::test]
async fn a_button_in_safari_is_still_typed_into() {
    let address = el("@e1", "button", "Address", "", [20.0, 780.0, 300.0, 44.0]);
    let phone = phone(vec![screen("com.apple.mobilesafari", json!([address]))]);
    phone.observe().await.unwrap();
    phone.type_into("@e1", "example.com").await.unwrap();
    assert_eq!(phone.order(), ["observe", "fill"]);
}

/// The driver kept the place the composer had before the keyboard opened, and held the language key
/// that is there now.
#[tokio::test]
async fn korean_text_goes_to_the_field_where_the_keyboard_left_it() {
    // The first look still finds the field where the keyboard is now.
    let phone = phone(vec![
        chat(),
        chat_with_keyboard(790.0),
        chat_with_keyboard(432.0),
    ]);
    phone.observe().await.unwrap();
    let typed = phone
        .type_into("@e3", "배포 상태를 정리해서")
        .await
        .unwrap();
    let looks = ["observe", "observe", "observe"];
    assert_eq!(phone.order()[..2], ["observe", "tap"]);
    assert_eq!(phone.order()[2..5], looks);
    assert_eq!(phone.order()[5..], ["fill"]);
    // The tap goes by ref, so the driver checks that the element is still there.
    let tapped = phone.last("tap").to_string();
    assert!(
        tapped.contains("@e3") && tapped.contains("snap_1"),
        "{tapped}"
    );
    let filled = phone.last("fill").to_string();
    assert!(
        filled.contains("@e7") && filled.contains("snap_4"),
        "{filled}"
    );
    // A top-level snapshotId would become the one that plain refs belong to.
    assert!(typed.value.get("snapshotId").is_none(), "{}", typed.value);
    let into = json!({ "refId": "@e7", "snapshotId": "snap_4" });
    assert_eq!(typed.value["typedInto"], into);
}

/// The agent numbers elements by the last screen it was shown. GOAT's own looks must not change that.
#[tokio::test]
async fn a_plain_ref_after_typing_never_means_an_element_the_agent_did_not_see() {
    let phone = phone(vec![chat(), chat_with_keyboard(432.0)]);
    phone.observe().await.unwrap();
    phone.type_into("@e3", "안녕").await.unwrap();
    let sent = phone.order().len();
    let args = json!({ "ref": "@e7" });
    let refused = phone.call(PhoneMethod::PhoneTap, args).await.unwrap_err();
    assert_eq!(refused.code(), "stale_reference");
    assert_eq!(refused.effect(), Effect::NotSent);
    assert!(phone.type_into("@e7", "hello").await.is_err());
    assert_eq!(phone.order().len(), sent);

    phone.observe().await.unwrap();
    phone.type_into("@e7", "hello").await.unwrap();
}

/// After an input the screen may be another one: the driver judges the old ref, and GOAT taps nothing.
#[tokio::test]
async fn korean_text_after_another_input_leaves_the_old_ref_to_the_driver() {
    let phone = phone(vec![chat()]);
    phone.observe().await.unwrap();
    let args = json!({ "ref": "@e4" });
    phone.call(PhoneMethod::PhoneTap, args).await.unwrap();
    phone.type_into("@e3", "안녕").await.unwrap();
    assert_eq!(phone.order(), ["observe", "tap", "fill"]);
    let filled = phone.last("fill").to_string();
    assert!(filled.contains("snap_1"), "{filled}");
}

#[tokio::test]
async fn korean_text_is_not_typed_while_the_keyboard_covers_the_field_or_it_is_gone() {
    let gone = screen(
        APP,
        json!([el("@e1", "button", "Send", "", [0.0, 0.0, 9.0, 9.0])]),
    );
    for after in [chat_with_keyboard(790.0), gone] {
        let phone = phone(vec![chat(), after]);
        phone.observe().await.unwrap();
        let stopped = phone.type_into("@e3", "안녕").await.unwrap_err();
        assert_eq!(stopped.code(), "field_not_ready");
        assert_eq!(stopped.effect(), Effect::Started, "the tap was sent");
        assert!(!phone.order().contains(&"fill".to_owned()));
    }
}

/// Another allowed app with the same field came to the front after the tap.
#[tokio::test]
async fn korean_text_never_goes_to_an_app_that_came_to_the_front() {
    let mut other = chat_with_keyboard(432.0);
    other["foregroundBundle"] = json!("com.example.chat");
    let phone = phone(vec![chat(), other]);
    phone.observe().await.unwrap();
    let stopped = phone.type_into("@e3", "안녕").await.unwrap_err();
    assert_eq!(stopped.code(), "foreground_changed");
    assert_eq!(stopped.effect(), Effect::Started);
    assert!(!stopped.message().contains("nothing was sent"));
    assert_eq!(phone.order(), ["observe", "tap", "observe"]);
}

/// The screen locks, or the phone cannot be checked, between the tap and the text.
#[tokio::test]
async fn korean_text_stops_when_the_next_look_is_refused() {
    for (key, value) in [("locked", true), ("secureScreenDetected", true)] {
        let mut after = chat_with_keyboard(432.0);
        after[key] = json!(value);
        let phone = phone(vec![chat(), after]);
        phone.observe().await.unwrap();
        let stopped = phone.type_into("@e3", "안녕").await.unwrap_err();
        assert_ne!(stopped.effect(), Effect::NotSent, "{key}");
        assert!(!phone.order().contains(&"fill".to_owned()), "{key}");
    }
}

/// With a hardware keyboard nothing opens and nothing moves. A slow keyboard looks the same at first,
/// so one look is not enough.
#[tokio::test]
async fn korean_text_waits_for_a_second_look_when_no_keyboard_shows() {
    let hardware = phone(vec![chat()]);
    hardware.observe().await.unwrap();
    hardware.type_into("@e3", "안녕").await.unwrap();
    assert_eq!(
        hardware.order(),
        ["observe", "tap", "observe", "observe", "fill"]
    );

    let slow = phone(vec![chat(), chat(), chat_with_keyboard(432.0)]);
    slow.observe().await.unwrap();
    slow.type_into("@e3", "안녕").await.unwrap();
    let filled = slow.last("fill").to_string();
    assert!(filled.contains("@e7"), "{filled}");
}

#[tokio::test]
async fn an_unattested_screen_names_its_cause_to_the_agent() {
    let mut detail = chat();
    detail["surfaceAttested"] = json!(false);
    detail["truncated"] = json!(true);
    detail["allBundles"] = json!([APP, "com.apple.springboard"]);
    let refused = phone(vec![detail]).observe().await.unwrap_err();
    assert_eq!(refused.code(), "surface_metadata_invalid");
    let token = refused.detail().map(|d| d.as_str().to_owned());
    assert_eq!(token.as_deref(), Some("system_layer_unread"));
    assert!(
        refused.message().contains("system dialog"),
        "{}",
        refused.message()
    );
    assert!(!refused.message().contains(BUBBLE));

    let mut gap = chat();
    gap["surfaceAttested"] = json!(false);
    gap["surfaceGaps"] = json!([BUBBLE, "window_position_unproven"]);
    gap["secureScreenDetected"] = json!(true);
    gap["privacyCurtainActive"] = json!(true);
    let err = phone(vec![gap]).observe().await.unwrap_err();
    assert_eq!(err.code(), "surface_metadata_invalid");
    assert_eq!(err.detail().unwrap().as_str(), "security_finding_reported");
    assert!(err.message().contains("window position"));
    assert!(!err.message().contains(BUBBLE));
}

fn picture(red: u8) -> String {
    use image::ImageEncoder as _;
    let pixels = image::RgbaImage::from_pixel(402, 874, image::Rgba([red, 40, 60, 255]));
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(&pixels, 402, 874, image::ExtendedColorType::Rgba8)
        .unwrap();
    base64::engine::general_purpose::STANDARD.encode(png)
}

/// A step names an `imageRef` only when the batch carries that picture.
#[tokio::test]
async fn a_batch_says_which_step_lost_its_picture() {
    let shot = |red| {
        let mut detail = chat();
        detail["screenshotBase64"] = json!(picture(red));
        detail["maskedRegions"] = json!([]);
        detail
    };
    let phone = phone(vec![shot(10), shot(200)]);
    let look = json!({ "method": "observe", "args": { "screenshot": true } });
    let reply = phone
        .call(
            PhoneMethod::PhoneBatch,
            json!({ "steps": [look.clone(), look] }),
        )
        .await
        .unwrap();
    let kept = reply
        .image
        .unwrap_or_else(|| panic!("no picture: {}", reply.value));
    let kept = kept.image_ref;
    let steps = &reply.value["steps"];
    assert_eq!(
        steps[1]["value"]["imageRef"],
        json!(kept),
        "{}",
        reply.value
    );
    assert!(steps[0]["value"].get("imageRef").is_none(), "{steps}");
    assert!(steps[0]["value"]["imageOmitted"].is_string(), "{steps}");
}
