//! Pen 2 phone relay, owner side (`ui_remote_settings.devices.phone_relay/1`): one latest picture of a
//! device and one complete input to it, for a person's remote Device tab on another machine.
//!
//! Pixels never leave while the device is locked or shows a secure screen, or while that cannot be
//! ruled out. Every picture is decoded and re-encoded as a bare JPEG, so nothing but pixels (no PNG
//! text chunks, no trailing bytes) crosses. Input is complete per request: a tap is down and up in
//! one call and the input socket closes after it, so nothing stays pressed between requests.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{PhoneRelayButton, PhoneRelayFrame, PhoneRelayImage, PhoneRelayInput};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

use super::{DeviceError, DevicePlatform, DeviceService, DeviceSummary, operations};
use crate::physical_ios::PhysicalIosError;

/// Largest screenshot read from a device before decoding.
const RELAY_SOURCE_MAX_BYTES: usize = 16 * 1024 * 1024;
/// Largest re-encoded picture sent back (base64 and the frame envelope stay under the 8 MiB
/// Pen 2 / UI socket message limit).
pub const RELAY_FRAME_MAX_BYTES: usize = 4 * 1024 * 1024;
/// Largest picture side accepted from a device.
const RELAY_MAX_SIDE: u32 = 8192;
const RELAY_JPEG_QUALITY: u8 = 80;
/// How long the relay waits for a hub input socket to open and admit input.
const RELAY_INPUT_CONNECT: Duration = Duration::from_secs(5);
/// How long the relay primes serve-sim's helper before it opens the input socket.
const RELAY_IOS_PRIME: Duration = Duration::from_secs(2);

const IOS_MSG_TOUCH: u8 = 0x03;
const IOS_MSG_BUTTON: u8 = 0x04;
const IOS_MSG_KEY: u8 = 0x06;
const IOS_TAG_INPUT_ADMITTED: u8 = 0x83;
const HID_LEFT_SHIFT: u16 = 225;

/// The owner who sends a person's relayed input to a physical iPhone (the operator, as the local
/// Device tab does).
const RELAY_OWNER: &str = "operator";

fn withheld(reason: &str) -> PhoneRelayFrame {
    PhoneRelayFrame {
        secure_screen: true,
        reason: Some(reason.to_owned()),
        frame: None,
    }
}

fn relay_error(reason: &str, message: impl Into<String>, retryable: bool) -> DeviceError {
    DeviceError::operation_failed("phone relay", reason, message, retryable)
}

/// Decode a device screenshot (PNG) and re-encode its pixels alone as a JPEG.
pub(crate) fn reencode_frame(raw: &[u8]) -> Result<PhoneRelayImage, DeviceError> {
    if raw.len() > RELAY_SOURCE_MAX_BYTES {
        return Err(relay_error(
            "frame_too_large",
            "The device picture is too large to relay.",
            false,
        ));
    }
    let png = operations::extract_png(raw).ok_or_else(|| {
        relay_error(
            "frame_unreadable",
            "The device answered without a readable picture.",
            true,
        )
    })?;
    let mut reader =
        image::ImageReader::with_format(std::io::Cursor::new(png), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(RELAY_MAX_SIDE);
    limits.max_image_height = Some(RELAY_MAX_SIDE);
    limits.max_alloc = Some(512 * 1024 * 1024);
    reader.limits(limits);
    let decoded = reader.decode().map_err(|_| {
        relay_error(
            "frame_unreadable",
            "The device picture could not be decoded.",
            true,
        )
    })?;
    let rgb = decoded.to_rgb8();
    let (width, height) = rgb.dimensions();
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, RELAY_JPEG_QUALITY)
        .encode_image(&rgb)
        .map_err(|_| {
            relay_error(
                "frame_unreadable",
                "The picture could not be encoded.",
                true,
            )
        })?;
    if out.len() > RELAY_FRAME_MAX_BYTES {
        return Err(relay_error(
            "frame_too_large",
            "The device picture is too large to relay.",
            false,
        ));
    }
    Ok(PhoneRelayImage {
        mime_type: "image/jpeg".to_owned(),
        width,
        height,
        data_base64: base64::engine::general_purpose::STANDARD.encode(out),
    })
}

/// Whether `dumpsys window windows` shows any window with `FLAG_SECURE`: `Some(true)` when one does,
/// `Some(false)` when windows are listed with their flags and none is secure, `None` when the
/// output lists no window flags (nothing can be ruled out). Any secure window counts, focused or not:
/// a secure overlay need not hold focus.
pub(crate) fn android_windows_secure(dumpsys: &str) -> Option<bool> {
    const FLAG_SECURE: u64 = 0x2000;
    let mut saw_flags = false;
    for line in dumpsys.lines() {
        let Some(at) = line.find("fl=") else {
            continue;
        };
        saw_flags = true;
        let rest = &line[at + 3..];
        if let Some(hex) = rest.strip_prefix('#') {
            let digits: String = hex.chars().take_while(char::is_ascii_hexdigit).collect();
            match u64::from_str_radix(&digits, 16) {
                Ok(bits) if bits & FLAG_SECURE != 0 => return Some(true),
                Ok(_) => {}
                Err(_) => return None,
            }
            continue;
        }
        // Symbolic flags run until the next `key=` field.
        for token in rest.split_whitespace() {
            if token.contains('=') {
                break;
            }
            if token == "SECURE" || token == "FLAG_SECURE" {
                return Some(true);
            }
        }
    }
    saw_flags.then_some(false)
}

async fn android_secure_state(serial: &str) -> Option<bool> {
    let out = super::actions_android::read_shell(serial, &["dumpsys", "window", "windows"]).await?;
    android_windows_secure(&out)
}

fn unit(v: u16) -> f64 {
    f64::from(v.min(PhoneRelayInput::SCALE)) / f64::from(PhoneRelayInput::SCALE)
}

/// HID usage (and whether Shift is held) of a DOM key name or one printable ASCII character, as
/// serve-sim's helper takes it.
fn ios_hid_usage(key: &str) -> Option<(u16, bool)> {
    let named = match key {
        "Escape" | "Esc" => Some(41),
        "Enter" => Some(40),
        "Backspace" => Some(42),
        "Tab" => Some(43),
        " " | "Space" | "Spacebar" => Some(44),
        "Delete" => Some(76),
        "ArrowRight" => Some(79),
        "ArrowLeft" => Some(80),
        "ArrowDown" => Some(81),
        "ArrowUp" => Some(82),
        _ => None,
    };
    if let Some(usage) = named {
        return Some((usage, false));
    }
    let mut chars = key.chars();
    let (Some(c), None) = (chars.next(), chars.next()) else {
        return None;
    };
    match c {
        'a'..='z' => Some((4 + (c as u16 - 'a' as u16), false)),
        'A'..='Z' => Some((4 + (c as u16 - 'A' as u16), true)),
        '1'..='9' => Some((30 + (c as u16 - '1' as u16), false)),
        '0' => Some((39, false)),
        _ => None,
    }
}

/// The serve-emu message for a key, as the web client sends it (Escape is Android back).
fn android_key_message(key: &str) -> Option<Value> {
    let keycode = match key {
        "Escape" | "Esc" => return Some(json!({"type": "back"})),
        " " | "Space" | "Spacebar" => return Some(json!({"type": "text", "text": " "})),
        "ArrowUp" => 19,
        "ArrowDown" => 20,
        "ArrowLeft" => 21,
        "ArrowRight" => 22,
        "Tab" => 61,
        "Enter" => 66,
        "Backspace" => 67,
        "Delete" => 112,
        "Home" => 122,
        "End" => 123,
        "PageUp" => 92,
        "PageDown" => 93,
        _ => {
            let mut chars = key.chars();
            return match (chars.next(), chars.next()) {
                (Some(c), None) if c.is_ascii_graphic() => {
                    Some(json!({"type": "text", "text": c.to_string()}))
                }
                _ => None,
            };
        }
    };
    Some(json!({"type": "key", "keycode": keycode}))
}

fn swipe_points(x1: u16, y1: u16, x2: u16, y2: u16) -> Vec<(f64, f64)> {
    const STEPS: i32 = 8;
    let lerp = |a: u16, b: u16, i: i32| {
        let (a, b) = (i32::from(a), i32::from(b));
        u16::try_from(a + (b - a) * i / STEPS).unwrap_or(PhoneRelayInput::SCALE)
    };
    (1..STEPS)
        .map(|i| (unit(lerp(x1, x2, i)), unit(lerp(y1, y2, i))))
        .collect()
}

fn tagged(tag: u8, payload: &Value) -> Message {
    let mut out = vec![tag];
    out.extend_from_slice(payload.to_string().as_bytes());
    Message::Binary(out.into())
}

fn unsupported(what: &str) -> DeviceError {
    DeviceError::invalid_input(format!("{what} is not supported on this device."))
}

/// The hub input messages for one relayed input, with the pause between them.
fn hub_messages(
    platform: DevicePlatform,
    input: &PhoneRelayInput,
) -> Result<(Vec<Message>, Duration), DeviceError> {
    let ios = platform == DevicePlatform::Ios;
    let touch = |phase: &str, x: f64, y: f64| {
        if ios {
            tagged(IOS_MSG_TOUCH, &json!({"type": phase, "x": x, "y": y}))
        } else {
            let action = match phase {
                "begin" => "down",
                "move" => "move",
                _ => "up",
            };
            Message::Text(
                json!({"type": "touch", "action": action, "x": x, "y": y})
                    .to_string()
                    .into(),
            )
        }
    };
    let mut out = Vec::new();
    let mut gap = Duration::ZERO;
    match input {
        PhoneRelayInput::Tap { x, y } => {
            out.push(touch("begin", unit(*x), unit(*y)));
            out.push(touch("end", unit(*x), unit(*y)));
        }
        PhoneRelayInput::Swipe {
            x1,
            y1,
            x2,
            y2,
            duration_ms,
        } => {
            let points = swipe_points(*x1, *y1, *x2, *y2);
            gap = Duration::from_millis(duration_ms.unwrap_or(300) / (points.len() as u64 + 1));
            out.push(touch("begin", unit(*x1), unit(*y1)));
            out.extend(points.into_iter().map(|(x, y)| touch("move", x, y)));
            out.push(touch("end", unit(*x2), unit(*y2)));
        }
        PhoneRelayInput::PressKey { key } if ios => {
            let (usage, shift) = ios_hid_usage(key).ok_or_else(|| unsupported("This key"))?;
            let key_msg = |phase: &str, usage: u16| {
                tagged(IOS_MSG_KEY, &json!({"type": phase, "usage": usage}))
            };
            if shift {
                out.push(key_msg("down", HID_LEFT_SHIFT));
            }
            out.push(key_msg("down", usage));
            out.push(key_msg("up", usage));
            if shift {
                out.push(key_msg("up", HID_LEFT_SHIFT));
            }
        }
        PhoneRelayInput::PressKey { key } => {
            let msg = android_key_message(key).ok_or_else(|| unsupported("This key"))?;
            out.push(Message::Text(msg.to_string().into()));
        }
        PhoneRelayInput::Button { name } if ios => {
            let button = match name {
                PhoneRelayButton::Home => "home",
                PhoneRelayButton::AppSwitcher => "app_switcher",
                PhoneRelayButton::Back => return Err(unsupported("Back")),
            };
            out.push(tagged(IOS_MSG_BUTTON, &json!({"button": button})));
        }
        PhoneRelayInput::Button { name } => {
            let kind = match name {
                PhoneRelayButton::Home => "home",
                PhoneRelayButton::Back => "back",
                PhoneRelayButton::AppSwitcher => "recents",
            };
            out.push(Message::Text(json!({"type": kind}).to_string().into()));
        }
        // Each relayed input is complete within its own socket, so nothing is held to release.
        PhoneRelayInput::ReleaseHid => {}
    }
    Ok((out, gap))
}

fn ws_origin(origin: &str) -> String {
    if let Some(rest) = origin.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = origin.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        origin.to_owned()
    }
}

fn physical_ios_input(
    input: &PhoneRelayInput,
) -> Result<Option<crate::physical_ios::PhysicalInputCommand>, DeviceError> {
    use crate::physical_ios::PhysicalInputCommand as C;
    Ok(Some(match input {
        PhoneRelayInput::Tap { x, y } => C::Tap {
            x: unit(*x),
            y: unit(*y),
        },
        PhoneRelayInput::Swipe {
            x1,
            y1,
            x2,
            y2,
            duration_ms,
        } => C::Swipe {
            x1: unit(*x1),
            y1: unit(*y1),
            x2: unit(*x2),
            y2: unit(*y2),
            duration_ms: duration_ms.unwrap_or(300),
        },
        PhoneRelayInput::PressKey { key } => C::KeyPress {
            key: crate::physical_ios::sidecar::normalize_hid_key(key),
            modifiers: Vec::new(),
        },
        PhoneRelayInput::Button { name } => C::Button {
            name: match name {
                PhoneRelayButton::Home => "home",
                PhoneRelayButton::AppSwitcher => "app_switcher",
                PhoneRelayButton::Back => return Err(unsupported("Back")),
            }
            .to_owned(),
        },
        PhoneRelayInput::ReleaseHid => return Ok(None),
    }))
}

fn physical_lock_error(err: PhysicalIosError, host: &str, id: &str) -> DeviceError {
    match err {
        PhysicalIosError::DeviceLocked => relay_error(
            "device_locked",
            "device_locked: the device is locked or shows a secure screen; input was not sent.",
            false,
        ),
        PhysicalIosError::LockStateUnknown => relay_error(
            "secure_screen_active",
            "secure_screen_active: the device's lock state could not be confirmed; input was not sent.",
            true,
        ),
        other => DeviceService::map_physical_ios_error("phone relay", host, id, other),
    }
}

impl DeviceService {
    /// One latest picture of a device here for a person on another machine.
    pub async fn relay_phone_frame(
        self: &Arc<Self>,
        host_id: Option<&str>,
        device_id: &str,
    ) -> Result<PhoneRelayFrame, DeviceError> {
        if !self.is_enabled_and_active() {
            return Err(DeviceError::host_unavailable(
                super::LOCAL_DEVICE_HOST_ID,
                "Device support is off on this machine.",
            ));
        }
        let host = Self::ensure_local_host_id(host_id)?;
        operations::validate_udid(device_id)?;
        if let Some((phys, device)) = self
            .lookup_physical_ios_device("phone relay", host, device_id)
            .await?
        {
            return match phys.screenshot_png(&device.id).await {
                Ok(png) => Ok(PhoneRelayFrame {
                    secure_screen: false,
                    reason: None,
                    frame: Some(reencode_frame(&png)?),
                }),
                Err(PhysicalIosError::DeviceLocked) => Ok(withheld("device_locked")),
                Err(PhysicalIosError::LockStateUnknown) => Ok(withheld("secure_state_unknown")),
                Err(err) => Err(Self::map_physical_ios_error(
                    "phone relay",
                    host,
                    &device.id,
                    err,
                )),
            };
        }
        let _hub_lease = self.acquire_hub_lease().await;
        let (ready, device) = self.resolve_device(host_id, device_id).await?;
        if device.platform == DevicePlatform::Android {
            // FLAG_SECURE before and after the capture: a picture is sent only when neither check
            // saw a secure window (Android also blanks secure layers in its own capture).
            let before = android_secure_state(&device.id).await;
            if before != Some(false) {
                return Ok(secure_or_unknown(before));
            }
            let shot = operations::screenshot(self.host.http(), &ready.origin, &device).await?;
            return match android_secure_state(&device.id).await {
                Some(false) => Ok(PhoneRelayFrame {
                    secure_screen: false,
                    reason: None,
                    frame: Some(reencode_frame(&shot.bytes)?),
                }),
                state => Ok(secure_or_unknown(state)),
            };
        }
        let shot = operations::screenshot(self.host.http(), &ready.origin, &device).await?;
        Ok(PhoneRelayFrame {
            secure_screen: false,
            reason: None,
            frame: Some(reencode_frame(&shot.bytes)?),
        })
    }

    /// One complete input to a device here from a person on another machine.
    pub async fn relay_phone_input(
        self: &Arc<Self>,
        host_id: Option<&str>,
        device_id: &str,
        input: &PhoneRelayInput,
    ) -> Result<Value, DeviceError> {
        if !input.is_valid() {
            return Err(DeviceError::invalid_input(
                "Points must be within the picture (0..=10000) and keys short and printable.",
            ));
        }
        if !self.is_enabled_and_active() {
            return Err(DeviceError::host_unavailable(
                super::LOCAL_DEVICE_HOST_ID,
                "Device support is off on this machine.",
            ));
        }
        let host = Self::ensure_local_host_id(host_id)?;
        operations::validate_udid(device_id)?;
        if let Some((phys, device)) = self
            .lookup_physical_ios_device("phone relay", host, device_id)
            .await?
        {
            match physical_ios_input(input)? {
                Some(command) => {
                    phys.send_input(&device.id, RELAY_OWNER, command)
                        .await
                        .map_err(|e| physical_lock_error(e, host, &device.id))?;
                }
                None => phys
                    .release_hid(&device.id)
                    .await
                    .map_err(|e| physical_lock_error(e, host, &device.id))?,
            }
            return Ok(json!({ "accepted": true }));
        }
        let _hub_lease = self.acquire_hub_lease().await;
        let (ready, device) = self.resolve_device(host_id, device_id).await?;
        if device.physical {
            // Physical Android control rides its operator grants on that machine's own screen.
            return Err(DeviceError::action_unavailable(
                "phone relay",
                device.platform,
                "unsupported",
            ));
        }
        let (messages, gap) = hub_messages(device.platform, input)?;
        if !messages.is_empty() {
            Box::pin(self.send_hub_input(&ready.origin, &device, messages, gap)).await?;
        }
        Ok(json!({ "accepted": true }))
    }

    async fn send_hub_input(
        &self,
        origin: &str,
        device: &DeviceSummary,
        messages: Vec<Message>,
        gap: Duration,
    ) -> Result<(), DeviceError> {
        let encoded: String = url::form_urlencoded::byte_serialize(device.id.as_bytes()).collect();
        let ios = device.platform == DevicePlatform::Ios;
        if ios {
            // serve-sim starts a device's helper on its first stream request, as the web client does.
            let prime = format!("{origin}/vendor/serve-sim/helper/{encoded}/stream.mjpeg");
            let _ =
                tokio::time::timeout(RELAY_IOS_PRIME, self.host.http().get(&prime).send()).await;
        }
        let url = if ios {
            format!(
                "{}/vendor/serve-sim/helper/ws?device={encoded}",
                ws_origin(origin)
            )
        } else {
            format!(
                "{}/vendor/serve-emu/ws?device={encoded}&video=0",
                ws_origin(origin)
            )
        };
        let unavailable = || {
            relay_error(
                "input_unavailable",
                "The device's input is not available.",
                true,
            )
        };
        let connect = async {
            let (mut ws, _) = tokio_tungstenite::connect_async(&url)
                .await
                .map_err(|_| unavailable())?;
            if ios {
                loop {
                    match ws.next().await {
                        Some(Ok(Message::Binary(bytes)))
                            if bytes.first() == Some(&IOS_TAG_INPUT_ADMITTED) =>
                        {
                            break;
                        }
                        Some(Ok(_)) => continue,
                        _ => return Err(unavailable()),
                    }
                }
            }
            Ok(ws)
        };
        let mut ws = tokio::time::timeout(RELAY_INPUT_CONNECT, connect)
            .await
            .map_err(|_| unavailable())??;
        let total = messages.len();
        for (i, message) in messages.into_iter().enumerate() {
            if ws.send(message).await.is_err() {
                return Err(relay_error(
                    "unknown_outcome",
                    "The device's input socket closed mid-input; part of it may have reached the device.",
                    true,
                ));
            }
            if !gap.is_zero() && i + 1 < total {
                tokio::time::sleep(gap).await;
            }
        }
        // Close and wait for the hub's close answer: it reads in order, so once it answers every
        // input above has reached it.
        let _ = ws.close(None).await;
        let _ = tokio::time::timeout(RELAY_INPUT_CONNECT, async {
            while let Some(Ok(_)) = ws.next().await {}
        })
        .await;
        Ok(())
    }
}

fn secure_or_unknown(state: Option<bool>) -> PhoneRelayFrame {
    match state {
        Some(true) => withheld("secure_screen_active"),
        _ => withheld("secure_state_unknown"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn android_secure_windows_are_seen_in_symbolic_and_hex_flags() {
        let plain = "  Window #3 Window{a u0 com.example/.Main}:\n    mAttrs={(0,0)(fillxfill) ty=BASE_APPLICATION fmt=TRANSLUCENT\n      fl=LAYOUT_IN_SCREEN LAYOUT_INSET_DECOR SPLIT_TOUCH HARDWARE_ACCELERATED\n      pfl=FORCE_DRAW_STATUS_BAR_BACKGROUND}\n";
        assert_eq!(android_windows_secure(plain), Some(false));
        let secure = "    fl=LAYOUT_IN_SCREEN SECURE HARDWARE_ACCELERATED pfl=0x0\n";
        assert_eq!(
            android_windows_secure(&format!("{plain}{secure}")),
            Some(true)
        );
        assert_eq!(
            android_windows_secure("    fl=#81812100 pfl=0x0"),
            Some(true)
        );
        assert_eq!(
            android_windows_secure("    fl=#81810100 pfl=0x0"),
            Some(false)
        );
        // Nothing listed (adb missing, a device that answered something else): unknown.
        assert_eq!(android_windows_secure(""), None);
        assert_eq!(android_windows_secure("error: device offline"), None);
        // A secure token after the flag list belongs to another field, not the flags.
        assert_eq!(
            android_windows_secure("    fl=LAYOUT_IN_SCREEN pfl=SECURE"),
            Some(false)
        );
    }

    #[test]
    fn hub_messages_match_the_web_client_protocols() {
        let text = |m: &Message| match m {
            Message::Text(t) => t.to_string(),
            Message::Binary(b) => format!("bin:{:02x}:{}", b[0], String::from_utf8_lossy(&b[1..])),
            _ => String::new(),
        };
        let escape = PhoneRelayInput::PressKey {
            key: "Escape".into(),
        };
        let (ios, _) = hub_messages(DevicePlatform::Ios, &escape).unwrap();
        assert_eq!(
            ios.iter().map(text).collect::<Vec<_>>(),
            [
                r#"bin:06:{"type":"down","usage":41}"#,
                r#"bin:06:{"type":"up","usage":41}"#
            ]
        );
        let (android, _) = hub_messages(DevicePlatform::Android, &escape).unwrap();
        assert_eq!(text(&android[0]), r#"{"type":"back"}"#);
        let upper = PhoneRelayInput::PressKey { key: "A".into() };
        let (shifted, _) = hub_messages(DevicePlatform::Ios, &upper).unwrap();
        assert_eq!(shifted.len(), 4, "Shift down, A down, A up, Shift up");
        assert!(text(&shifted[0]).contains("225"));
        let back = PhoneRelayInput::Button {
            name: PhoneRelayButton::Back,
        };
        assert!(hub_messages(DevicePlatform::Ios, &back).is_err());
        let (release, _) = hub_messages(DevicePlatform::Ios, &PhoneRelayInput::ReleaseHid).unwrap();
        assert!(release.is_empty(), "nothing is held between relayed inputs");
        let unknown = PhoneRelayInput::PressKey { key: "F13".into() };
        assert!(hub_messages(DevicePlatform::Ios, &unknown).is_err());
    }

    #[test]
    fn reencode_keeps_pixels_only_and_refuses_unreadable_pictures() {
        let png = crate::device::test_support::real_png(12, 24, "secret-in-metadata");
        let image = reencode_frame(&png).unwrap();
        assert_eq!((image.width, image.height), (12, 24));
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(&image.data_base64)
            .unwrap();
        assert_eq!(&bytes[..2], &[0xFF, 0xD8]);
        assert!(!bytes.windows(6).any(|w| w == b"secret"));
        // A header-only PNG (no pixel data) and plain text never become a frame.
        assert!(reencode_frame(&crate::device::test_support::fake_png(10, 10)).is_err());
        assert!(reencode_frame(b"Device is locked").is_err());
    }
}
