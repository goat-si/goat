//! The paired person's live view shows the page as it is (owner report 2026-12-16: naver.com was
//! blanked with "Hidden while the page shows private content"), while the agent's screenshot of the
//! same page stays masked.

use super::test_support::*;
use base64::Engine as _;
use serde_json::{Value, json};
use std::sync::Arc;

/// A portal with a sign-in box: a filled password field (red on red), a cross-origin sign-in
/// frame (green), more than 256 KiB of text below the fold, a running CSS animation and a script
/// that mutates the DOM every 5 ms and records how far the animation timeline fell behind the
/// wall clock (`drift:<ms>`): a capture that pauses scripts and animations makes it grow.
const PORTAL_PAGE: &str = r#"<html><head><style>@keyframes spin{from{transform:rotate(0deg)}to{transform:rotate(360deg)}}</style></head>
<body style="margin:0;background:#fff">
<input id="pw" type="password" value="hunter2hunter2" style="position:absolute;left:20px;top:20px;width:300px;height:80px;background:#f00;border:0;color:#f00;font-size:40px;outline:none">
<iframe src="__FRAME__" style="position:absolute;left:400px;top:20px;width:300px;height:200px;border:0"></iframe>
<div style="position:absolute;left:800px;top:20px;width:100px;height:100px;background:#00f;animation:spin 2s linear infinite"></div>
<p id="tick" style="position:absolute;left:20px;top:300px">0</p>
<p id="drift" style="position:absolute;left:20px;top:340px">drift:0</p>
<div id="bulk" style="position:absolute;left:0;top:1200px;width:1400px;font-size:2px;color:#ddd"></div>
<script>
var bulk = []; for (var i = 0; i < 6000; i++) bulk.push('portal headline item ' + i + ' lorem ipsum dolor sit amet consectetur');
document.getElementById('bulk').textContent = bulk.join(' ');
var start = performance.now() - document.timeline.currentTime, worst = 0, n = 0;
setInterval(function () {
  document.getElementById('tick').textContent = String(++n);
  var drift = performance.now() - document.timeline.currentTime - start;
  if (drift > worst) { worst = drift; document.getElementById('drift').textContent = 'drift:' + Math.round(worst); }
}, 5);
</script></body></html>"#;

const SIGNIN_FRAME: &str = r#"<html><body style="margin:0;background:#0f0">
<form><input type="email" value="owner@example.com"><input type="password" value="frame-secret"></form></body></html>"#;

/// The portal on one loopback server and its sign-in frame on another (a different origin).
async fn portal() -> (Server, Server) {
    let frame = Server::start(html(SIGNIN_FRAME)).await;
    let page = PORTAL_PAGE.replace("__FRAME__", &frame.url("/signin"));
    let route: Route = Arc::new(move |_path| ("text/html".to_owned(), Vec::new(), page.clone()));
    (Server::start(route).await, frame)
}

fn near(pixel: [u8; 3], want: [u8; 3]) -> bool {
    pixel.iter().zip(want).all(|(c, w)| c.abs_diff(w) <= 40)
}

fn decode(value: &Value, format: image::ImageFormat) -> image::RgbImage {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(value["base64"].as_str().unwrap())
        .unwrap();
    image::load_from_memory_with_format(&bytes, format)
        .unwrap()
        .to_rgb8()
}

async fn live_frame(port: &super::port::DirectCdpTabPort, tab: &Value, owner: bool) -> Value {
    let mut request = json!({"op": "live_frame", "tabRef": tab, "maxWidth": 720, "quality": 80});
    if owner {
        request["allowHumanOwner"] = json!(true);
    }
    let (_, frame) = ok_parts(send(port, request).await);
    frame.unwrap()
}

/// The page's worst timeline drift so far, in ms.
async fn drift(port: &super::port::DirectCdpTabPort, tab: &Value) -> u64 {
    let (_, page) = ok_parts(send(port, json!({"op": "read_page", "tabRef": tab})).await);
    let text = page.unwrap().to_string();
    let at = text.find("drift:").expect("drift line") + "drift:".len();
    text[at..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect::<String>()
        .parse()
        .unwrap()
}

#[tokio::test]
async fn live_frames_show_a_sign_in_portal_as_the_person_sees_it() {
    let Some(port) = port_or_skip() else { return };
    let (server, _frame) = portal().await;
    let tab = open(&port, &server.url("/")).await;
    assert!(read_until(&port, &tab, "portal headline item 1 lorem").await);
    let before = drift(&port, &tab).await;
    let mut frame = Value::Null;
    for _ in 0..8 {
        frame = live_frame(&port, &tab, false).await;
    }
    // Eight frames did not pause the page's scripts or animations: the timeline kept pace.
    let after = drift(&port, &tab).await;
    assert!(
        after.saturating_sub(before) < 100,
        "timeline fell {before} -> {after} ms behind during live frames"
    );
    assert_eq!(frame["mimeType"], "image/jpeg");
    assert_eq!(
        (frame["width"].as_u64(), frame["height"].as_u64()),
        (Some(720), Some(450))
    );
    assert_eq!(
        (
            frame["viewportWidth"].as_u64(),
            frame["viewportHeight"].as_u64()
        ),
        (Some(1440), Some(900))
    );
    assert!(frame.get("url").is_none() && frame.get("title").is_none());
    let jpeg = base64::engine::general_purpose::STANDARD
        .decode(frame["base64"].as_str().unwrap())
        .unwrap();
    assert!(jpeg.len() <= super::ops_live::LIVE_FRAME_MAX_BYTES);
    let image = decode(&frame, image::ImageFormat::Jpeg);
    // Half scale: the password box (20..320, 20..100 CSS px), the sign-in frame (400..700,
    // 20..220) and blank page (1000, 600) are drawn as they are, not masked gray.
    let pixel = |x, y| image.get_pixel(x, y).0;
    assert!(
        near(pixel(85, 30), [255, 0, 0]),
        "password box {:?}",
        pixel(85, 30)
    );
    assert!(
        near(pixel(275, 60), [0, 255, 0]),
        "sign-in frame {:?}",
        pixel(275, 60)
    );
    assert!(
        near(pixel(500, 300), [255, 255, 255]),
        "page {:?}",
        pixel(500, 300)
    );
    port.shutdown().await;
}

#[tokio::test]
async fn the_agent_screenshot_of_the_same_portal_stays_masked() {
    let Some(port) = port_or_skip() else { return };
    let (server, _frame) = portal().await;
    let tab = open(&port, &server.url("/")).await;
    assert!(read_until(&port, &tab, "portal headline item 1 lorem").await);
    let outcome = send(&port, json!({"op": "screenshot", "tabRef": tab})).await;
    if let goat2_contracts::screen_relay::ScreenTabOutcome::Refused { .. } = outcome {
        assert_eq!(refusal(outcome), "redaction_refused");
    } else {
        let (_, shot) = ok_parts(outcome);
        let image = decode(&shot.unwrap(), image::ImageFormat::Png);
        let pixel = |x, y| image.get_pixel(x, y).0;
        assert!(
            !near(pixel(170, 60), [255, 0, 0]),
            "password box {:?}",
            pixel(170, 60)
        );
        assert!(
            !near(pixel(550, 120), [0, 255, 0]),
            "sign-in frame {:?}",
            pixel(550, 120)
        );
    }
    port.shutdown().await;
}

const LOGIN_PAGE: &str = r#"<html><body style="margin:0;background:#fff">
<form id="f" onsubmit="event.preventDefault(); document.getElementById('out').textContent = 'signed-in:' + document.getElementById('email').value + ':' + document.getElementById('pw').value.length + ':' + document.getElementById('name').value;">
<input id="email" type="email" style="position:absolute;left:20px;top:20px;width:400px;height:40px">
<input id="pw" type="password" style="position:absolute;left:20px;top:80px;width:400px;height:40px;background:#f00;color:#f00;border:0;outline:none">
<input id="name" style="position:absolute;left:20px;top:140px;width:400px;height:40px">
<button type="submit" style="position:absolute;left:440px;top:20px;width:100px;height:40px">Sign in</button>
</form><p id="out" style="position:absolute;left:20px;top:200px">-</p></body></html>"#;

fn input(tab: &Value, event: Value) -> Value {
    json!({"op": "human_input", "tabRef": tab, "event": event})
}

fn click(x: i32, y: i32) -> [Value; 2] {
    let at = |action: &str, buttons: u8| json!({"type": "mouse", "action": action, "x": x, "y": y, "button": "left", "buttons": buttons, "clickCount": 1, "modifiers": 0});
    [at("down", 1), at("up", 0)]
}

#[tokio::test]
async fn a_person_signs_in_while_live_frames_stream() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(html(LOGIN_PAGE)).await;
    let tab = open(&port, &server.url("/")).await;
    ok_parts(send(&port, json!({"op": "human_take_control", "tabRef": tab})).await);
    let text = |text: &str| json!({"type": "text", "text": text});
    let key = |action: &str, key: &str, code: &str, key_code: u32, text: Option<&str>| {
        let mut event = json!({"type": "key", "action": action, "key": key, "code": code, "keyCode": key_code, "modifiers": 0});
        if let Some(text) = text {
            event["text"] = json!(text);
        }
        event
    };
    let [email_down, email_up] = click(100, 40);
    let [pw_down, pw_up] = click(100, 100);
    let [name_down, name_up] = click(100, 160);
    let steps = [
        email_down,
        email_up,
        text("owner@example.com"),
        pw_down,
        pw_up,
        text("hunter2"),
        name_down,
        name_up,
        // A Korean IME: the pre-edit key is dropped, the committed syllables arrive as text.
        key("down", "Process", "KeyR", 229, None),
        key("up", "Process", "KeyR", 229, None),
        text("김병준"),
        key("down", "Enter", "Enter", 13, Some("\r")),
        key("up", "Enter", "Enter", 13, None),
    ];
    for event in steps {
        let (_, value) = ok_parts(send(&port, input(&tab, event.clone())).await);
        assert!(value.is_some(), "{event}");
        // Frames keep streaming to the person between every input.
        assert_eq!(
            live_frame(&port, &tab, true).await["mimeType"],
            "image/jpeg"
        );
    }
    // The person's live view shows the password box they typed into (red), not a mask.
    let image = decode(
        &live_frame(&port, &tab, true).await,
        image::ImageFormat::Jpeg,
    );
    assert!(
        near(image.get_pixel(150, 50).0, [255, 0, 0]),
        "{:?}",
        image.get_pixel(150, 50)
    );
    ok_parts(send(&port, json!({"op": "human_release_control", "tabRef": tab})).await);
    assert!(read_until(&port, &tab, "signed-in:owner@example.com:7:김병준").await);
    port.shutdown().await;
}
