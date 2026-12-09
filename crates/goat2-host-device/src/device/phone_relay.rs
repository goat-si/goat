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
const IOS_TAG_SCREEN_CONFIG: u8 = 0x82;
const IOS_TAG_INPUT_ADMITTED: u8 = 0x83;
const HID_LEFT_SHIFT: u16 = 225;

/// One adb read the phone relay makes on an Android device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AndroidRead {
    /// `adb shell dumpsys window windows` (text).
    Windows,
    /// `adb exec-out screencap -p` (PNG).
    Screencap,
}

/// Answers the phone relay's adb reads for one device serial (`None`: adb gave no answer).
/// Tests set a fake; the host uses adb.
pub type AndroidAdbProbe = Arc<dyn Fn(&str, AndroidRead) -> Option<Vec<u8>> + Send + Sync>;

/// The owner who sends a person's relayed input to a physical iPhone (the operator, as the local
/// Device tab does).
const RELAY_OWNER: &str = "operator";

/// Refuses with the fence's reason when the remote live access ticket lost its admission.
pub(crate) fn fence_check(
    ticket: Option<&goat2_host_kit::live_access::LiveAccessTicket>,
) -> Result<(), DeviceError> {
    match ticket.map(goat2_host_kit::live_access::LiveAccessTicket::check) {
        Some(Err(denied)) => Err(relay_error(denied.reason(), denied.message(), false)),
        _ => Ok(()),
    }
}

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

/// Aborts a task when the caller waiting for it is dropped.
struct AbortOnDrop(tokio::task::AbortHandle);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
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

/// What `dumpsys window windows` says about an Android device's windows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AndroidWindows {
    /// Any window, focused or not, carries `FLAG_SECURE` (a secure overlay need not hold focus).
    pub(crate) secure: bool,
    /// Each window record's header line, in order: two reads with equal lists saw the same windows.
    pub(crate) windows: Vec<String>,
}

/// Parse `dumpsys window windows`: one record per `Window #N Window{...}:` header, each with its
/// `fl=` flags (symbolic names or `#hex`). `None` (nothing can be ruled out) when no window is
/// listed, a record has no flags, or a flag list is in a form this does not know.
pub(crate) fn android_windows(dumpsys: &str) -> Option<AndroidWindows> {
    const FLAG_SECURE: u64 = 0x2000;
    let mut windows: Vec<String> = Vec::new();
    let mut flags_seen: Vec<bool> = Vec::new();
    let mut secure = false;
    for line in dumpsys.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("Window #") && trimmed.contains("Window{") {
            windows.push(trimmed.trim_end().to_owned());
            flags_seen.push(false);
            continue;
        }
        // `fl=` as its own field: at the start of the trimmed line or after whitespace (never
        // the tail of `pfl=` or `sysuifl=`).
        let at = if trimmed.starts_with("fl=") {
            Some(line.len() - trimmed.len())
        } else {
            line.find(" fl=").map(|i| i + 1)
        };
        let Some(at) = at else {
            continue;
        };
        let seen = flags_seen.last_mut()?;
        *seen = true;
        let rest = &line[at + 3..];
        if let Some(hex) = rest.strip_prefix('#') {
            let digits: String = hex.chars().take_while(char::is_ascii_hexdigit).collect();
            let bits = u64::from_str_radix(&digits, 16).ok()?;
            secure |= bits & FLAG_SECURE != 0;
            continue;
        }
        let mut any = false;
        for token in rest.split_whitespace() {
            if token.contains('=') || token.starts_with('}') {
                break;
            }
            let token = token.trim_end_matches('}');
            if token.is_empty()
                || !token
                    .chars()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
            {
                return None;
            }
            any = true;
            secure |= token == "SECURE" || token == "FLAG_SECURE";
        }
        if !any {
            return None;
        }
    }
    if windows.is_empty() || flags_seen.iter().any(|seen| !seen) {
        return None;
    }
    Some(AndroidWindows { secure, windows })
}

/// An iOS Simulator screen as serve-sim's helper reports it (tag `0x82`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct IosScreen {
    width: f64,
    height: f64,
    orientation: IosOrientation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IosOrientation {
    Portrait,
    PortraitUpsideDown,
    LandscapeLeft,
    LandscapeRight,
}

impl IosScreen {
    pub(crate) const PORTRAIT: IosScreen = IosScreen {
        width: 1.0,
        height: 2.0,
        orientation: IosOrientation::Portrait,
    };

    /// The helper's screen config, and whether it says input is unavailable.
    fn parse(payload: &[u8]) -> Option<(Self, bool)> {
        let value: Value = serde_json::from_slice(payload).ok()?;
        let width = value.get("width")?.as_f64().filter(|w| *w > 0.0)?;
        let height = value.get("height")?.as_f64().filter(|h| *h > 0.0)?;
        let orientation = match value.get("orientation")?.as_str()? {
            "portrait" => IosOrientation::Portrait,
            "portrait_upside_down" => IosOrientation::PortraitUpsideDown,
            "landscape_left" => IosOrientation::LandscapeLeft,
            "landscape_right" => IosOrientation::LandscapeRight,
            _ => return None,
        };
        let unavailable = value.get("inputUnavailable").and_then(Value::as_bool) == Some(true);
        Some((
            Self {
                width,
                height,
                orientation,
            },
            unavailable,
        ))
    }

    /// serve-sim takes touches in the raw framebuffer; a rotated device's picture point is
    /// remapped into it (the web client's `rawPoint`).
    fn raw_point(&self, x: f64, y: f64) -> (f64, f64) {
        if self.width > self.height {
            return (x, y);
        }
        match self.orientation {
            IosOrientation::LandscapeLeft => (y, 1.0 - x),
            IosOrientation::LandscapeRight => (1.0 - y, x),
            IosOrientation::PortraitUpsideDown => (1.0 - x, 1.0 - y),
            IosOrientation::Portrait => (x, y),
        }
    }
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
    screen: IosScreen,
) -> Result<(Vec<Message>, Duration), DeviceError> {
    let ios = platform == DevicePlatform::Ios;
    let touch = |phase: &str, x: f64, y: f64| {
        if ios {
            let (x, y) = screen.raw_point(x, y);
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
            // The picture is taken with `screencap` as the adb shell user: Android itself blanks
            // every FLAG_SECURE layer in such a capture, at the moment it is taken, so a secure
            // window that appears mid-capture never shows. The window reads before and after only
            // report the state: a secure or unreadable state, or windows that changed during the
            // capture, withhold the picture.
            let _ = ready;
            let before = match self.android_windows(&device.id).await {
                Some(w) if !w.secure => w,
                state => return Ok(secure_or_unknown(state.map(|w| w.secure))),
            };
            let png = self
                .android_read(&device.id, AndroidRead::Screencap)
                .await
                .ok_or_else(|| {
                    relay_error(
                        "frame_unavailable",
                        "The device's picture could not be taken.",
                        true,
                    )
                })?;
            return match self.android_windows(&device.id).await {
                Some(after) if !after.secure && after.windows == before.windows => {
                    Ok(PhoneRelayFrame {
                        secure_screen: false,
                        reason: None,
                        frame: Some(reencode_frame(&png)?),
                    })
                }
                Some(after) if after.secure => Ok(withheld("secure_screen_active")),
                _ => Ok(withheld("secure_state_unknown")),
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
        self.relay_phone_input_fenced(host_id, device_id, input, None)
            .await
    }

    /// [Self::relay_phone_input] for a request admitted under the remote live access fence: the
    /// ticket is checked again right before the input leaves (no await between the check and the
    /// first byte to the device), so an opt-out that lands while the input waits stops it. A
    /// `releaseHid` only lets go of the device and is never fenced.
    pub async fn relay_phone_input_fenced(
        self: &Arc<Self>,
        host_id: Option<&str>,
        device_id: &str,
        input: &PhoneRelayInput,
        ticket: Option<goat2_host_kit::live_access::LiveAccessTicket>,
    ) -> Result<Value, DeviceError> {
        let ticket = ticket.filter(|_| !matches!(input, PhoneRelayInput::ReleaseHid));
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
                    fence_check(ticket.as_ref())?;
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
        let hub_lease = self.acquire_hub_lease().await;
        let (ready, device) = self.resolve_device(host_id, device_id).await?;
        if device.physical {
            // Physical Android control rides its operator grants on that machine's own screen.
            return Err(DeviceError::action_unavailable(
                "phone relay",
                device.platform,
                "unsupported",
            ));
        }
        // Refuse what the device cannot take before anything is sent.
        let (messages, _) = hub_messages(device.platform, input, IosScreen::PORTRAIT)?;
        if messages.is_empty() {
            return Ok(json!({ "accepted": true }));
        }
        if device.platform == DevicePlatform::Android {
            match self.android_windows(&device.id).await {
                Some(w) if !w.secure => {}
                Some(_) => {
                    return Err(relay_error(
                        "secure_screen_active",
                        "secure_screen_active: the device shows a secure screen; input was not sent.",
                        false,
                    ));
                }
                None => {
                    return Err(relay_error(
                        "secure_state_unknown",
                        "secure_screen_active: the device's secure state could not be read; input was not sent.",
                        true,
                    ));
                }
            }
        }
        // The hub exchange runs as its own task. Polled at the end of a peer command's await chain,
        // its websocket handshake took that chain past a 2 MB thread stack in debug builds (Full CI
        // 48229849411); its own task starts at the runtime's base. It keeps the hub lease until it
        // ends, and a caller that stops waiting (a cancelled command) aborts it, as dropping the
        // future did before.
        let service = Arc::clone(self);
        let input = input.clone();
        let exchange = tokio::spawn(async move {
            let _hub_lease = hub_lease;
            service
                .send_hub_input(&ready.origin, &device, &input, ticket.as_ref())
                .await
        });
        let _abort = AbortOnDrop(exchange.abort_handle());
        match exchange.await {
            Ok(sent) => sent?,
            Err(e) if e.is_panic() => std::panic::resume_unwind(e.into_panic()),
            // Only a runtime that is shutting down cancels it: the input may have been sent in part.
            Err(_) => {
                return Err(relay_error(
                    "unknown_outcome",
                    "The device's input stopped with this machine's host; part of it may have reached the device.",
                    true,
                ));
            }
        }
        Ok(json!({ "accepted": true }))
    }

    async fn android_read(&self, serial: &str, read: AndroidRead) -> Option<Vec<u8>> {
        let probe = self
            .android_adb_probe
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        if let Some(probe) = probe {
            return probe(serial, read);
        }
        match read {
            AndroidRead::Windows => {
                super::actions_android::read_shell(serial, &["dumpsys", "window", "windows"])
                    .await
                    .map(String::into_bytes)
            }
            AndroidRead::Screencap => super::actions_android::screencap_png(serial).await,
        }
    }

    async fn android_windows(&self, serial: &str) -> Option<AndroidWindows> {
        let out = self.android_read(serial, AndroidRead::Windows).await?;
        android_windows(&String::from_utf8_lossy(&out))
    }

    /// Replace the phone relay's adb reads (tests: a fake `dumpsys` and `screencap`).
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_android_adb_probe_for_test(&self, probe: AndroidAdbProbe) {
        *self
            .android_adb_probe
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = Some(probe);
    }

    async fn send_hub_input(
        &self,
        origin: &str,
        device: &DeviceSummary,
        input: &PhoneRelayInput,
        ticket: Option<&goat2_host_kit::live_access::LiveAccessTicket>,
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
            // serve-sim admits input (0x83) and reports its screen (0x82: orientation, input
            // availability); touches need the orientation, so both must arrive.
            let mut screen = IosScreen::PORTRAIT;
            if ios {
                let (mut admitted, mut configured) = (false, None);
                while !(admitted && configured.is_some()) {
                    match ws.next().await {
                        Some(Ok(Message::Binary(bytes))) => match bytes.split_first() {
                            Some((&IOS_TAG_INPUT_ADMITTED, _)) => admitted = true,
                            Some((&IOS_TAG_SCREEN_CONFIG, payload)) => {
                                configured =
                                    Some(IosScreen::parse(payload).ok_or_else(unavailable)?);
                            }
                            _ => {}
                        },
                        Some(Ok(_)) => {}
                        _ => return Err(unavailable()),
                    }
                }
                let (config, input_unavailable) = configured.ok_or_else(unavailable)?;
                if input_unavailable {
                    return Err(unavailable());
                }
                screen = config;
            }
            Ok((ws, screen))
        };
        let (mut ws, screen) = tokio::time::timeout(RELAY_INPUT_CONNECT, connect)
            .await
            .map_err(|_| unavailable())??;
        let (messages, gap) = hub_messages(device.platform, input, screen)?;
        let unknown = || {
            relay_error(
                "unknown_outcome",
                "The device's input socket closed mid-input; part of it may have reached the device.",
                true,
            )
        };
        let total = messages.len();
        // The last check before the device: nothing awaits between it and the first message.
        fence_check(ticket)?;
        for (i, message) in messages.into_iter().enumerate() {
            if ws.send(message).await.is_err() {
                return Err(unknown());
            }
            if !gap.is_zero() && i + 1 < total {
                tokio::time::sleep(gap).await;
            }
        }
        // Close and wait for the hub's close answer: it reads in order, so once it answers every
        // input above has reached it. No answer (a timeout, a reset, a connection that just ends)
        // leaves the outcome unknown.
        if ws.close(None).await.is_err() {
            return Err(unknown());
        }
        let confirmed = tokio::time::timeout(RELAY_INPUT_CONNECT, async {
            while let Some(message) = ws.next().await {
                match message {
                    Ok(Message::Close(_)) => return true,
                    Ok(_) => {}
                    Err(_) => return false,
                }
            }
            false
        })
        .await;
        match confirmed {
            Ok(true) => Ok(()),
            _ => Err(unknown()),
        }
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

    const PLAIN: &str = "  Window #3 Window{a1 u0 com.example/.Main}:\n    mAttrs={(0,0)(fillxfill) ty=BASE_APPLICATION fmt=TRANSLUCENT\n      fl=LAYOUT_IN_SCREEN LAYOUT_INSET_DECOR SPLIT_TOUCH HARDWARE_ACCELERATED\n      pfl=FORCE_DRAW_STATUS_BAR_BACKGROUND}\n";

    #[test]
    fn android_windows_read_every_record_and_fail_closed() {
        let plain = android_windows(PLAIN).unwrap();
        assert!(!plain.secure);
        assert_eq!(plain.windows.len(), 1);
        // A secure overlay that is not focused still counts.
        let overlay = format!(
            "{PLAIN}  Window #4 Window{{b2 u0 com.bank/.Pin}}:\n    fl=LAYOUT_IN_SCREEN SECURE HARDWARE_ACCELERATED pfl=0x0\n"
        );
        assert!(android_windows(&overlay).unwrap().secure);
        let hex = |fl: &str| format!("  Window #0 Window{{c3 u0 x}}:\n    fl=#{fl} pfl=0x0\n");
        assert!(android_windows(&hex("81812100")).unwrap().secure);
        assert!(!android_windows(&hex("81810100")).unwrap().secure);
        // Unknown: nothing listed, a record without flags, only `pfl=`, unknown flag forms.
        assert_eq!(android_windows(""), None);
        assert_eq!(android_windows("error: device offline"), None);
        assert_eq!(
            android_windows("  Window #1 Window{d4 u0 x}:\n    pfl=SECURE\n"),
            None
        );
        assert_eq!(
            android_windows(&format!(
                "{PLAIN}  Window #5 Window{{e5 u0 y}}:\n    ty=TOAST\n"
            )),
            None
        );
        assert_eq!(
            android_windows("  Window #1 Window{d4 u0 x}:\n    fl=layout_in_screen\n"),
            None
        );
        assert_eq!(
            android_windows("  Window #1 Window{d4 u0 x}:\n    fl=#zz\n"),
            None
        );
        // Flags before any window header belong to no record.
        assert_eq!(android_windows("    fl=LAYOUT_IN_SCREEN\n"), None);
        // A secure token in another field is not a flag.
        assert!(
            !android_windows("  Window #1 Window{d4 u0 x}:\n    fl=LAYOUT_IN_SCREEN pfl=SECURE\n")
                .unwrap()
                .secure
        );
    }

    fn text(m: &Message) -> String {
        match m {
            Message::Text(t) => t.to_string(),
            Message::Binary(b) => format!("bin:{:02x}:{}", b[0], String::from_utf8_lossy(&b[1..])),
            _ => String::new(),
        }
    }

    #[test]
    fn hub_messages_match_the_web_client_protocols() {
        let portrait = IosScreen::PORTRAIT;
        let escape = PhoneRelayInput::PressKey {
            key: "Escape".into(),
        };
        let (ios, _) = hub_messages(DevicePlatform::Ios, &escape, portrait).unwrap();
        assert_eq!(
            ios.iter().map(text).collect::<Vec<_>>(),
            [
                r#"bin:06:{"type":"down","usage":41}"#,
                r#"bin:06:{"type":"up","usage":41}"#
            ]
        );
        let (android, _) = hub_messages(DevicePlatform::Android, &escape, portrait).unwrap();
        assert_eq!(text(&android[0]), r#"{"type":"back"}"#);
        let upper = PhoneRelayInput::PressKey { key: "A".into() };
        let (shifted, _) = hub_messages(DevicePlatform::Ios, &upper, portrait).unwrap();
        assert_eq!(shifted.len(), 4, "Shift down, A down, A up, Shift up");
        assert!(text(&shifted[0]).contains("225"));
        let back = PhoneRelayInput::Button {
            name: PhoneRelayButton::Back,
        };
        assert!(hub_messages(DevicePlatform::Ios, &back, portrait).is_err());
        let (release, _) =
            hub_messages(DevicePlatform::Ios, &PhoneRelayInput::ReleaseHid, portrait).unwrap();
        assert!(release.is_empty(), "nothing is held between relayed inputs");
        let unknown = PhoneRelayInput::PressKey { key: "F13".into() };
        assert!(hub_messages(DevicePlatform::Ios, &unknown, portrait).is_err());
    }

    #[test]
    fn rotated_simulator_touches_are_remapped_like_the_web_client() {
        let tap = PhoneRelayInput::Tap { x: 5000, y: 2500 };
        let at = |orientation: &str| {
            let (screen, unavailable) = IosScreen::parse(
                format!(r#"{{"width":390,"height":844,"orientation":"{orientation}"}}"#).as_bytes(),
            )
            .unwrap();
            assert!(!unavailable);
            let (messages, _) = hub_messages(DevicePlatform::Ios, &tap, screen).unwrap();
            text(&messages[0])
        };
        assert_eq!(
            at("portrait"),
            r#"bin:03:{"type":"begin","x":0.5,"y":0.25}"#
        );
        assert_eq!(
            at("landscape_left"),
            r#"bin:03:{"type":"begin","x":0.25,"y":0.5}"#
        );
        assert_eq!(
            at("landscape_right"),
            r#"bin:03:{"type":"begin","x":0.75,"y":0.5}"#
        );
        assert_eq!(
            at("portrait_upside_down"),
            r#"bin:03:{"type":"begin","x":0.5,"y":0.75}"#
        );
        // A landscape framebuffer is already in picture space.
        let (wide, _) =
            IosScreen::parse(br#"{"width":844,"height":390,"orientation":"landscape_left"}"#)
                .unwrap();
        let (messages, _) = hub_messages(DevicePlatform::Ios, &tap, wide).unwrap();
        assert_eq!(
            text(&messages[0]),
            r#"bin:03:{"type":"begin","x":0.5,"y":0.25}"#
        );
        let (_, unavailable) = IosScreen::parse(
            br#"{"width":390,"height":844,"orientation":"portrait","inputUnavailable":true}"#,
        )
        .unwrap();
        assert!(unavailable);
        assert!(
            IosScreen::parse(br#"{"width":390,"height":844,"orientation":"sideways"}"#).is_none()
        );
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
