//! live_frame and a paired person's take control of a headless tab (liveControl.ts parity).

use super::test_support::*;
use base64::Engine as _;
use goat2_contracts::screen_relay::ScreenTabOutcome;
use serde_json::{Value, json};

const LIVE_PAGE: &str = r#"<html><body style="margin:0;background:#fff">
<input type="password" value="hunter2hunter2" style="position:absolute;left:20px;top:20px;width:300px;height:40px;background:#fff;border:0;color:#000;font-size:30px">
<button id="b" style="position:absolute;left:400px;top:10px;width:120px;height:40px"
  onclick="document.getElementById('out').textContent='clicked'+event.detail">Press me</button>
<p id="out" style="position:absolute;left:400px;top:60px">none</p>
<input id="name" aria-label="Name" style="position:absolute;left:400px;top:100px;width:200px;height:30px"
  oninput="document.getElementById('mirror').textContent='typed:'+this.value">
<p id="mirror" style="position:absolute;left:400px;top:140px">-</p>
<p id="ups" style="position:absolute;left:400px;top:180px">-</p>
<script>
document.addEventListener('keyup', e => { document.getElementById('ups').textContent = 'up:' + e.key; });
</script></body></html>"#;

fn human_input(tab: &Value, event: Value) -> Value {
    json!({"op": "human_input", "tabRef": tab, "event": event})
}

fn mouse(action: &str, x: i32, y: i32, buttons: u8) -> Value {
    json!({"type": "mouse", "action": action, "x": x, "y": y, "button": "left", "buttons": buttons, "clickCount": 1, "modifiers": 0})
}

fn near(pixel: [u8; 3], want: u8) -> bool {
    pixel.iter().all(|c| c.abs_diff(want) <= 16)
}

#[test]
fn host_and_devtools_shortcuts_are_forbidden_like_the_helper() {
    use super::ops_live::is_forbidden_live_key as forbidden;
    assert!(forbidden("F12", 0, "", None));
    assert!(forbidden("x", 0, "x", Some(123)));
    assert!(forbidden("F4", 1, "F4", None));
    assert!(!forbidden("F4", 0, "F4", None));
    for (key, code) in [
        ("q", "KeyQ"),
        ("w", "KeyW"),
        ("n", "KeyN"),
        ("h", "KeyH"),
        ("m", "KeyM"),
        (",", "Comma"),
    ] {
        assert!(forbidden(key, 4, code, None), "{key}");
        assert!(!forbidden(key, 2, code, None), "{key}");
    }
    // Code alone is enough (a remapped layout cannot slip the shortcut through).
    assert!(forbidden("Dead", 4, "KeyQ", None));
    for key in ["i", "j", "c"] {
        assert!(forbidden(key, 2 | 8, "", None), "{key}");
        assert!(forbidden(key, 4 | 1, "", None), "{key}");
        assert!(!forbidden(key, 2, "", None), "{key}");
    }
    assert!(!forbidden("a", 0, "KeyA", Some(65)));
}

#[test]
fn ime_placeholder_keys_are_recognized() {
    use super::ops_live::is_ime_placeholder_key as ime;
    assert!(ime("Process", None));
    assert!(ime("Dead", None));
    assert!(ime("a", Some(229)));
    assert!(!ime("Enter", Some(13)));
    assert!(!ime("\u{3131}", None));
}

#[test]
fn editing_shortcuts_map_to_commands_like_the_helper() {
    use super::ops_live::editing_command as command;
    assert_eq!(command("c", 2), Some("copy"));
    assert_eq!(command("X", 4), Some("cut"));
    assert_eq!(command("a", 4), Some("selectAll"));
    assert_eq!(command("a", 2), None);
    assert_eq!(command("z", 4), Some("undo"));
    assert_eq!(command("z", 4 | 8), Some("redo"));
    assert_eq!(command("c", 6), None);
    assert_eq!(command("c", 0), None);
}

#[test]
fn a_capture_over_the_decode_limit_is_not_decoded() {
    let jpeg = |width: u32| {
        let mut out = Vec::new();
        image::DynamicImage::ImageRgb8(image::RgbImage::new(width, 1))
            .write_to(
                &mut std::io::Cursor::new(&mut out),
                image::ImageFormat::Jpeg,
            )
            .unwrap();
        out
    };
    assert!(super::ops_live::decode_capture(&jpeg(16_384)).is_some());
    assert!(super::ops_live::decode_capture(&jpeg(16_385)).is_none());
}

#[test]
fn live_jpegs_shrink_to_the_byte_budget() {
    use super::ops_live::{LIVE_FRAME_MAX_BYTES, encode_live_jpeg};
    // Noise compresses badly: a 1440x900 frame of it at quality 90 must come down to the budget.
    let mut seed = 0x2545_f491_u32;
    let noise = image::RgbImage::from_fn(1440, 900, |_, _| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        image::Rgb([seed as u8, (seed >> 8) as u8, (seed >> 16) as u8])
    });
    let frame = encode_live_jpeg(&image::DynamicImage::ImageRgb8(noise), 1440, 960, 90).unwrap();
    assert!(frame.jpeg.len() <= LIVE_FRAME_MAX_BYTES);
    assert!(
        frame.width <= 960 && frame.width * 900 / 1440 == frame.height,
        "{}x{}",
        frame.width,
        frame.height
    );
    // A device-scale-2 capture is sized in CSS pixels.
    let white = image::RgbImage::from_pixel(2880, 1800, image::Rgb([255, 255, 255]));
    let frame = encode_live_jpeg(&image::DynamicImage::ImageRgb8(white), 1440, 960, 70).unwrap();
    assert_eq!((frame.width, frame.height), (960, 600));
}

#[tokio::test]
async fn live_frames_are_scaled_jpegs() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(html(LIVE_PAGE)).await;
    let tab = open(&port, &server.url("/")).await;
    let (_, frame) = ok_parts(
        send(
            &port,
            json!({"op": "live_frame", "tabRef": tab, "maxWidth": 720, "quality": 80}),
        )
        .await,
    );
    let frame = frame.unwrap();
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
    assert!(frame["capturedAt"].as_u64().is_some_and(|t| t > 0));
    let jpeg = base64::engine::general_purpose::STANDARD
        .decode(frame["base64"].as_str().unwrap())
        .unwrap();
    assert_eq!(&jpeg[..2], &[0xff, 0xd8]);
    assert!(jpeg.len() <= 256 * 1024);
    let image = image::load_from_memory_with_format(&jpeg, image::ImageFormat::Jpeg)
        .unwrap()
        .to_rgb8();
    assert_eq!((image.width(), image.height()), (720, 450));
    // Far from anything: white. The person's frame is not masked (ops_live_human_tests.rs).
    assert!(
        near(image.get_pixel(500, 300).0, 255),
        "{:?}",
        image.get_pixel(500, 300)
    );
    for bad in [
        json!({"maxWidth": 8}),
        json!({"maxWidth": 961}),
        json!({"quality": 0}),
        json!({"quality": 101}),
    ] {
        let mut request = json!({"op": "live_frame", "tabRef": tab});
        for (key, value) in bad.as_object().unwrap() {
            request[key] = value.clone();
        }
        // The contract refuses some of these before the port sees them; either way nothing is captured.
        match port
            .send(
                &thread(),
                serde_json::from_value(request.clone()).unwrap_or_else(|_| request_unknown()),
                soon(),
                &[],
            )
            .await
        {
            crate::screen::relay::TabSend::Answered(ScreenTabOutcome::Refused { .. }) => {}
            other => panic!("{bad}: {other:?}"),
        }
    }
    port.shutdown().await;
}

fn request_unknown() -> goat2_contracts::screen_relay::ScreenTabRequest {
    serde_json::from_value(json!({"op": "live_frame_bad_params"})).unwrap()
}

#[tokio::test]
async fn a_person_in_control_drives_the_tab_and_the_agent_waits() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(html(LIVE_PAGE)).await;
    let tab = open(&port, &server.url("/")).await;
    // Input before take control is refused: nobody holds the tab.
    assert_eq!(
        refusal(send(&port, human_input(&tab, mouse("move", 1, 1, 0))).await),
        "not_in_control"
    );
    let (_, taken) =
        ok_parts(send(&port, json!({"op": "human_take_control", "tabRef": tab})).await);
    let taken = taken.unwrap();
    assert_eq!(
        (
            taken["viewportWidth"].as_u64(),
            taken["viewportHeight"].as_u64()
        ),
        (Some(1440), Some(900))
    );
    // Every agent op waits while the person holds the tab, the close included.
    for op in [
        json!({"op": "click", "tabRef": tab, "target": {"kind": "point", "point": {"x": 460, "y": 30}}}),
        json!({"op": "observe", "tabRef": tab}),
        json!({"op": "close", "tabRef": tab}),
        json!({"op": "live_frame", "tabRef": tab}),
    ] {
        assert_eq!(
            refusal(send(&port, op.clone()).await),
            "user_in_control",
            "{op}"
        );
    }
    // The person's own live view keeps its frames.
    let (_, frame) = ok_parts(
        send(
            &port,
            json!({"op": "live_frame", "tabRef": tab, "allowHumanOwner": true}),
        )
        .await,
    );
    assert_eq!(frame.unwrap()["mimeType"], "image/jpeg");
    // Click the button, focus the field and type, hold Shift.
    for event in [
        mouse("move", 460, 30, 0),
        mouse("down", 460, 30, 1),
        mouse("up", 460, 30, 0),
        mouse("down", 450, 115, 1),
        mouse("up", 450, 115, 0),
        json!({"type": "text", "text": "hello"}),
        json!({"type": "key", "action": "down", "key": "Shift", "code": "ShiftLeft", "modifiers": 8}),
    ] {
        let (_, value) = ok_parts(send(&port, human_input(&tab, event.clone())).await);
        assert_eq!(value, Some(json!({})), "{event}");
    }
    let probe = |x: i32, y: i32| human_input(&tab, json!({"type": "probe", "x": x, "y": y}));
    let (_, editable) = ok_parts(send(&port, probe(450, 115)).await);
    assert_eq!(editable, Some(json!({"editable": true})));
    let (_, plain) = ok_parts(send(&port, probe(1000, 600)).await);
    assert_eq!(plain, Some(json!({"editable": false})));
    // Malformed events and host or DevTools shortcuts are refused.
    for event in [
        json!({"type": "mouse", "action": "down", "x": -1, "y": 0, "button": "left", "buttons": 1, "clickCount": 1, "modifiers": 0}),
        json!({"type": "key", "action": "down", "key": "q", "code": "KeyQ", "modifiers": 4}),
        json!({"type": "key", "action": "down", "key": "F12", "code": "F12", "modifiers": 0}),
        json!({"type": "key", "action": "down", "key": "i", "code": "KeyI", "modifiers": 10}),
        json!({"type": "teleport"}),
    ] {
        let sent = port
            .send(
                &thread(),
                serde_json::from_value(human_input(&tab, event.clone()))
                    .unwrap_or_else(|_| request_unknown()),
                soon(),
                &[],
            )
            .await;
        assert!(
            matches!(
                sent,
                crate::screen::relay::TabSend::Answered(ScreenTabOutcome::Refused { .. })
            ),
            "{event}"
        );
    }
    // Release lets go of the held key, and the agent must claim and look again before it acts.
    let (_, released) =
        ok_parts(send(&port, json!({"op": "human_release_control", "tabRef": tab})).await);
    assert_eq!(released.unwrap()["viewportWidth"].as_u64(), Some(1440));
    assert!(read_until(&port, &tab, "clicked1").await);
    assert!(read_until(&port, &tab, "typed:hello").await);
    assert!(read_until(&port, &tab, "up:Shift").await);
    let click = json!({"op": "click", "tabRef": tab, "target": {"kind": "point", "point": {"x": 460, "y": 30}}});
    assert_eq!(refusal(send(&port, click.clone()).await), "user_in_control");
    ok_parts(send(&port, json!({"op": "claim", "tabRef": tab})).await);
    assert_eq!(
        refusal(send(&port, click.clone()).await),
        "stale_generation"
    );
    ok_parts(send(&port, json!({"op": "observe", "tabRef": tab})).await);
    ok_parts(send(&port, click).await);
    assert!(read_until(&port, &tab, "clicked1").await);
    assert_eq!(
        refusal(send(&port, human_input(&tab, mouse("move", 1, 1, 0))).await),
        "not_in_control"
    );
    port.shutdown().await;
}
