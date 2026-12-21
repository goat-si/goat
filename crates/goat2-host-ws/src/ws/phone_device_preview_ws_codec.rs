//! Pure wire codec and frame validators for paired-phone device-preview WebSockets
//! (`/ws/device-stream` and `/api/device-hub/vendor/serve-emu/ws`).

use std::time::Duration;

use base64::Engine as _;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message as TungMsg;

use super::input::{DeviceInputPlatform, DeviceOrientation};

pub(super) const MAX_WS_CLIENT_FRAME_BYTES: usize = 64 * 1024;
const MAX_ANDROID_TEXT_BYTES: usize = 300;
const SWIPE_MAX_STEPS: usize = 12;
const SWIPE_MIN_STEPS: usize = 2;
const MAX_HELD_KEYS: usize = 32;
const IOS_HID_USAGE_MIN: u16 = 0x04;
const IOS_HID_USAGE_MAX: u16 = 0xE7;

const IOS_MSG_TOUCH: u8 = 0x03;
const IOS_MSG_BUTTON: u8 = 0x04;
const IOS_MSG_KEY: u8 = 0x06;
const IOS_MSG_ORIENTATION: u8 = 0x07;
const IOS_TAG_SCREEN_CONFIG: u8 = 0x82;
const IOS_TAG_INPUT_ADMITTED: u8 = 0x83;
const HID_LEFT_SHIFT: u16 = 225;

/// Tracks currently held live pointer touch and iOS HID keys on one `/ws/device-stream` socket
/// so lowering `Control -> View`, revoking access, `releaseHid`, or client disconnect flushes
/// owed release frames (`end` / `up`) and never leaves a pointer or key stuck pressed.
#[derive(Debug, Default)]
pub(super) struct HeldInputState {
    active_touch: Option<(f64, f64)>,
    held_ios_keys: Vec<u16>,
}

impl HeldInputState {
    pub(super) fn drain_release_frames(&mut self, platform: DeviceInputPlatform) -> Vec<TungMsg> {
        let mut out = Vec::new();
        if let Some((x, y)) = self.active_touch.take()
            && let Some(msg) = encode_touch(platform, "end", x, y)
        {
            out.push(msg);
        }
        if platform == DeviceInputPlatform::Ios {
            for usage in self.held_ios_keys.drain(..) {
                out.push(tagged_ios_binary(
                    IOS_MSG_KEY,
                    json!({ "type": "up", "usage": usage }),
                ));
            }
        } else {
            self.held_ios_keys.clear();
        }
        out
    }

    fn record_touch(&mut self, phase: &str, x: f64, y: f64) {
        match phase {
            "begin" | "down" | "move" => self.active_touch = Some((x, y)),
            "end" | "up" => self.active_touch = None,
            _ => {}
        }
    }

    fn record_ios_key(&mut self, phase: &str, usage: u16) {
        match phase {
            "down"
                if !self.held_ios_keys.contains(&usage)
                    && self.held_ios_keys.len() < MAX_HELD_KEYS =>
            {
                self.held_ios_keys.push(usage);
            }
            "up" => {
                self.held_ios_keys.retain(|&u| u != usage);
            }
            _ => {}
        }
    }
}

fn is_unit_coord(v: f64) -> bool {
    v.is_finite() && (0.0..=1.0).contains(&v)
}

pub(super) fn validate_serve_emu_client_text(text: &str) -> Option<String> {
    if text.len() > MAX_WS_CLIENT_FRAME_BYTES {
        return None;
    }
    let value: Value = serde_json::from_str(text).ok()?;
    let obj = value.as_object()?;
    let kind = obj.get("type")?.as_str()?;
    match kind {
        "home" | "back" | "recents" | "power" => Some(json!({ "type": kind }).to_string()),
        "touch" => {
            let action = obj.get("action")?.as_str()?;
            if !matches!(action, "down" | "move" | "up") {
                return None;
            }
            let x = obj.get("x")?.as_f64()?;
            let y = obj.get("y")?.as_f64()?;
            if !is_unit_coord(x) || !is_unit_coord(y) {
                return None;
            }
            Some(json!({ "type": "touch", "action": action, "x": x, "y": y }).to_string())
        }
        "key" => {
            let keycode = obj.get("keycode")?.as_i64()?;
            if !(1..=1000).contains(&keycode) {
                return None;
            }
            Some(json!({ "type": "key", "keycode": keycode }).to_string())
        }
        "text" => {
            let s = obj.get("text")?.as_str()?;
            if s.is_empty() || s.len() > MAX_ANDROID_TEXT_BYTES {
                return None;
            }
            Some(json!({ "type": "text", "text": s }).to_string())
        }
        _ => None,
    }
}

pub(super) fn translate_upstream_binary(
    platform: DeviceInputPlatform,
    bytes: &[u8],
    can_control: bool,
    upstream_input_unavailable: &mut bool,
) -> Option<String> {
    if platform == DeviceInputPlatform::Ios
        && let Some((&tag, payload)) = bytes.split_first()
    {
        if tag == IOS_TAG_INPUT_ADMITTED {
            let connected = can_control && !*upstream_input_unavailable;
            return Some(json!({ "type": "input", "connected": connected }).to_string());
        }
        if tag == IOS_TAG_SCREEN_CONFIG {
            let obj: Value = serde_json::from_slice(payload).ok()?;
            let width = obj.get("width")?.as_f64()?;
            let height = obj.get("height")?.as_f64()?;
            let orientation = obj.get("orientation")?.as_str()?;
            if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
                return None;
            }
            let unavail = obj
                .get("inputUnavailable")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            *upstream_input_unavailable = unavail;
            return Some(
                json!({
                    "type": "screen",
                    "width": width,
                    "height": height,
                    "orientation": orientation,
                    "inputUnavailable": unavail || !can_control,
                })
                .to_string(),
            );
        }
    }
    // Raw PNG/JPEG frame fallback -> base64 text-JSON frame for text-only Pen sockets.
    let is_png = bytes.starts_with(&[0x89, b'P', b'N', b'G']);
    let is_jpeg = bytes.starts_with(&[0xFF, 0xD8, 0xFF]);
    if is_png || is_jpeg {
        let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
        return Some(json!({ "type": "frame", "data": b64 }).to_string());
    }
    None
}

pub(super) fn translate_upstream_text(
    text: &str,
    can_control: bool,
    upstream_input_unavailable: &mut bool,
) -> Option<String> {
    let mut val: Value = serde_json::from_str(text).ok()?;
    let obj = val.as_object_mut()?;
    let kind = obj.get("type")?.as_str()?.to_ascii_lowercase();
    match kind.as_str() {
        "screen" | "config" => {
            let unavail = obj
                .get("inputUnavailable")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            *upstream_input_unavailable = unavail;
            obj.insert("type".into(), json!("screen"));
            obj.insert("inputUnavailable".into(), json!(unavail || !can_control));
            Some(val.to_string())
        }
        "input" => {
            let upstream_conn = obj
                .get("connected")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            obj.insert("connected".into(), json!(upstream_conn && can_control));
            Some(val.to_string())
        }
        "status" | "frame" | "unauthorized" => Some(val.to_string()),
        _ => None,
    }
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
enum UnifiedClientMessage {
    Touch {
        phase: String,
        x: f64,
        y: f64,
    },
    Tap {
        x: f64,
        y: f64,
    },
    Swipe {
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
        #[serde(default, rename = "durationMs")]
        duration_ms: Option<u64>,
    },
    Button {
        #[serde(alias = "name")]
        button: String,
    },
    Key {
        #[serde(default)]
        phase: Option<String>,
        #[serde(default)]
        usage: Option<u16>,
        #[serde(default)]
        keycode: Option<i64>,
    },
    PressKey {
        key: String,
    },
    Text {
        text: String,
    },
    Orientation {
        orientation: DeviceOrientation,
    },
    Rotate {
        #[serde(alias = "value")]
        orientation: DeviceOrientation,
    },
    ReleaseHid,
}

fn tagged_ios_binary(tag: u8, payload: Value) -> TungMsg {
    let json = payload.to_string();
    let mut bytes = Vec::with_capacity(1 + json.len());
    bytes.push(tag);
    bytes.extend_from_slice(json.as_bytes());
    TungMsg::Binary(bytes.into())
}

fn encode_touch(platform: DeviceInputPlatform, phase: &str, x: f64, y: f64) -> Option<TungMsg> {
    if !is_unit_coord(x) || !is_unit_coord(y) {
        return None;
    }
    match platform {
        DeviceInputPlatform::Ios => {
            if !matches!(phase, "begin" | "move" | "end") {
                return None;
            }
            Some(tagged_ios_binary(
                IOS_MSG_TOUCH,
                json!({ "type": phase, "x": x, "y": y }),
            ))
        }
        DeviceInputPlatform::Android => {
            let action = match phase {
                "begin" | "down" => "down",
                "move" => "move",
                "end" | "up" => "up",
                _ => return None,
            };
            Some(TungMsg::Text(
                json!({ "type": "touch", "action": action, "x": x, "y": y })
                    .to_string()
                    .into(),
            ))
        }
    }
}

pub(super) fn encode_unified_client_message(
    platform: DeviceInputPlatform,
    text: &str,
    held: &mut HeldInputState,
) -> Option<(Vec<TungMsg>, Duration)> {
    if text.len() > MAX_WS_CLIENT_FRAME_BYTES {
        return None;
    }
    let parsed: UnifiedClientMessage = serde_json::from_str(text).ok()?;
    let mut gap = Duration::ZERO;
    let out = match parsed {
        UnifiedClientMessage::Touch { phase, x, y } => {
            let msg = encode_touch(platform, &phase, x, y)?;
            held.record_touch(&phase, x, y);
            vec![msg]
        }
        UnifiedClientMessage::Tap { x, y } => vec![
            encode_touch(platform, "begin", x, y)?,
            encode_touch(platform, "end", x, y)?,
        ],
        UnifiedClientMessage::Swipe {
            x1,
            y1,
            x2,
            y2,
            duration_ms,
        } => {
            if !is_unit_coord(x1) || !is_unit_coord(y1) || !is_unit_coord(x2) || !is_unit_coord(y2)
            {
                return None;
            }
            let dur = duration_ms.unwrap_or(300).clamp(50, 5_000);
            let steps = ((dur / 25) as usize).clamp(SWIPE_MIN_STEPS, SWIPE_MAX_STEPS);
            gap = Duration::from_millis((dur / (steps as u64 + 1)).max(1));
            let mut frames = Vec::with_capacity(steps + 2);
            frames.push(encode_touch(platform, "begin", x1, y1)?);
            for step in 1..=steps {
                let t = step as f64 / steps as f64;
                let mx = x1 + (x2 - x1) * t;
                let my = y1 + (y2 - y1) * t;
                frames.push(encode_touch(platform, "move", mx, my)?);
            }
            frames.push(encode_touch(platform, "end", x2, y2)?);
            frames
        }
        UnifiedClientMessage::Button { button } => match platform {
            DeviceInputPlatform::Ios => {
                let mapped = match button.as_str() {
                    "home" => "home",
                    "lock" => "lock",
                    "siri" => "siri",
                    "app_switcher" | "appSwitcher" => "app_switcher",
                    _ => return None,
                };
                vec![tagged_ios_binary(
                    IOS_MSG_BUTTON,
                    json!({ "button": mapped }),
                )]
            }
            DeviceInputPlatform::Android => {
                let mapped = match button.as_str() {
                    "home" => "home",
                    "back" => "back",
                    "recents" | "app_switcher" | "appSwitcher" => "recents",
                    "power" => "power",
                    _ => return None,
                };
                vec![TungMsg::Text(json!({ "type": mapped }).to_string().into())]
            }
        },
        UnifiedClientMessage::Key {
            phase,
            usage,
            keycode,
        } => match platform {
            DeviceInputPlatform::Ios => {
                let phase = phase.as_deref()?;
                let usage = usage?;
                if !matches!(phase, "down" | "up")
                    || !(IOS_HID_USAGE_MIN..=IOS_HID_USAGE_MAX).contains(&usage)
                {
                    return None;
                }
                held.record_ios_key(phase, usage);
                vec![tagged_ios_binary(
                    IOS_MSG_KEY,
                    json!({ "type": phase, "usage": usage }),
                )]
            }
            DeviceInputPlatform::Android => {
                let code = keycode?;
                if !(1..=1000).contains(&code) {
                    return None;
                }
                vec![TungMsg::Text(
                    json!({ "type": "key", "keycode": code }).to_string().into(),
                )]
            }
        },
        UnifiedClientMessage::PressKey { key } => encode_press_key(platform, &key)?,
        UnifiedClientMessage::Text { text } => {
            if platform != DeviceInputPlatform::Android
                || text.is_empty()
                || text.len() > MAX_ANDROID_TEXT_BYTES
            {
                return None;
            }
            vec![TungMsg::Text(
                json!({ "type": "text", "text": text }).to_string().into(),
            )]
        }
        UnifiedClientMessage::Orientation { orientation }
        | UnifiedClientMessage::Rotate { orientation } => {
            if platform != DeviceInputPlatform::Ios {
                return None;
            }
            vec![tagged_ios_binary(
                IOS_MSG_ORIENTATION,
                json!({ "orientation": orientation.as_str() }),
            )]
        }
        UnifiedClientMessage::ReleaseHid => held.drain_release_frames(platform),
    };
    Some((out, gap))
}

fn encode_press_key(platform: DeviceInputPlatform, key: &str) -> Option<Vec<TungMsg>> {
    if key.is_empty() || key.len() > 32 || key.chars().any(char::is_control) {
        return None;
    }
    match platform {
        DeviceInputPlatform::Ios => {
            let (usage, shift) = ios_hid_usage(key)?;
            let mut frames = Vec::with_capacity(if shift { 4 } else { 2 });
            if shift {
                frames.push(tagged_ios_binary(
                    IOS_MSG_KEY,
                    json!({ "type": "down", "usage": HID_LEFT_SHIFT }),
                ));
            }
            frames.push(tagged_ios_binary(
                IOS_MSG_KEY,
                json!({ "type": "down", "usage": usage }),
            ));
            frames.push(tagged_ios_binary(
                IOS_MSG_KEY,
                json!({ "type": "up", "usage": usage }),
            ));
            if shift {
                frames.push(tagged_ios_binary(
                    IOS_MSG_KEY,
                    json!({ "type": "up", "usage": HID_LEFT_SHIFT }),
                ));
            }
            Some(frames)
        }
        DeviceInputPlatform::Android => {
            if key == "Escape" || key == "Esc" {
                return Some(vec![TungMsg::Text(
                    json!({ "type": "back" }).to_string().into(),
                )]);
            }
            if let Some(code) = android_keycode(key) {
                return Some(vec![TungMsg::Text(
                    json!({ "type": "key", "keycode": code }).to_string().into(),
                )]);
            }
            let text = if key == "Space" || key == "Spacebar" {
                " "
            } else if key.chars().count() == 1 && key.is_ascii() {
                key
            } else {
                return None;
            };
            Some(vec![TungMsg::Text(
                json!({ "type": "text", "text": text }).to_string().into(),
            )])
        }
    }
}

fn ios_hid_usage(key: &str) -> Option<(u16, bool)> {
    match key {
        "Enter" => Some((0x28, false)),
        "Escape" | "Esc" => Some((0x29, false)),
        "Backspace" => Some((0x2A, false)),
        "Tab" => Some((0x2B, false)),
        "Space" | "Spacebar" | " " => Some((0x2C, false)),
        "Home" => Some((0x4A, false)),
        "PageUp" => Some((0x4B, false)),
        "Delete" => Some((0x4C, false)),
        "End" => Some((0x4D, false)),
        "PageDown" => Some((0x4E, false)),
        "ArrowRight" => Some((0x4F, false)),
        "ArrowLeft" => Some((0x50, false)),
        "ArrowDown" => Some((0x51, false)),
        "ArrowUp" => Some((0x52, false)),
        s if s.len() == 1 => match s.as_bytes()[0] {
            b'a'..=b'z' => Some((u16::from(s.as_bytes()[0] - b'a') + 0x04, false)),
            b'A'..=b'Z' => Some((u16::from(s.as_bytes()[0] - b'A') + 0x04, true)),
            b'1'..=b'9' => Some((u16::from(s.as_bytes()[0] - b'1') + 0x1E, false)),
            b'0' => Some((0x27, false)),
            b'-' => Some((0x2D, false)),
            b'_' => Some((0x2D, true)),
            b'=' => Some((0x2E, false)),
            b'+' => Some((0x2E, true)),
            b'[' => Some((0x2F, false)),
            b'{' => Some((0x2F, true)),
            b']' => Some((0x30, false)),
            b'}' => Some((0x30, true)),
            b'\\' => Some((0x31, false)),
            b'|' => Some((0x31, true)),
            b';' => Some((0x33, false)),
            b':' => Some((0x33, true)),
            b'\'' => Some((0x34, false)),
            b'"' => Some((0x34, true)),
            b'`' => Some((0x35, false)),
            b'~' => Some((0x35, true)),
            b',' => Some((0x36, false)),
            b'<' => Some((0x36, true)),
            b'.' => Some((0x37, false)),
            b'>' => Some((0x37, true)),
            b'/' => Some((0x38, false)),
            b'?' => Some((0x38, true)),
            b'!' => Some((0x1E, true)),
            b'@' => Some((0x1F, true)),
            b'#' => Some((0x20, true)),
            b'$' => Some((0x21, true)),
            b'%' => Some((0x22, true)),
            b'^' => Some((0x23, true)),
            b'&' => Some((0x24, true)),
            b'*' => Some((0x25, true)),
            b'(' => Some((0x26, true)),
            b')' => Some((0x27, true)),
            _ => None,
        },
        _ => None,
    }
}

fn android_keycode(key: &str) -> Option<i64> {
    match key {
        "ArrowUp" => Some(19),
        "ArrowDown" => Some(20),
        "ArrowLeft" => Some(21),
        "ArrowRight" => Some(22),
        "Tab" => Some(61),
        "Enter" => Some(66),
        "Backspace" => Some(67),
        "Delete" => Some(112),
        "PageUp" => Some(92),
        "PageDown" => Some(93),
        "Home" => Some(122),
        "End" => Some(123),
        _ => None,
    }
}

pub(super) fn is_release_frame(msg: &TungMsg) -> bool {
    let bytes: &[u8] = match msg {
        TungMsg::Text(t) => t.as_bytes(),
        TungMsg::Binary(b) => b,
        _ => return false,
    };
    [
        &br#""type":"up""#[..],
        br#""type":"end""#,
        br#""action":"up""#,
    ]
    .iter()
    .any(|needle| bytes.windows(needle.len()).any(|w| w == *needle))
}
