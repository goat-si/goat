//! Binary `/ws/device-stream` framing (`D1` envelope + raw PNG/JPEG/WebP + serve-sim control
//! tags), simulator/emulator input encoding, and `/ws/speech/live/v2/` PCM16/control helpers
//! on [`PenTransportManager`].

use std::sync::atomic::Ordering;

use goat2_mobile_transport::pen::client::{
    InboundBinaryOutcome, MAX_WS_FRAME_BYTES, OutboundWsFrame,
};
use goat2_mobile_transport::pen::wire::close_code;
use serde_json::json;

use super::codec::{is_device_stream_route, is_live_voice_v2_route};
use super::manager::guard_ffi;
use super::{PenTransportError, PenTransportManager};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum FfiDeviceStreamImageFormat {
    Jpeg,
    Png,
    Webp,
    H264,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiDeviceStreamBinaryFrame {
    pub seq: u64,
    pub width: u32,
    pub height: u32,
    pub timestamp_ms: u64,
    pub format: FfiDeviceStreamImageFormat,
    pub keyframe: bool,
    /// Raw untouched image/video frame bytes (no base64 or lossy UTF-8 conversion).
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum FfiDeviceStreamTouchPhase {
    Begin,
    Move,
    End,
    Cancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum FfiDeviceStreamButton {
    Home,
    Back,
    Recents,
    AppSwitcher,
    Power,
    Rotate,
    VolumeUp,
    VolumeDown,
}

/// Simulator/emulator interactive input crossing UniFFI for `/ws/device-stream`.
/// Custom `Debug` redacts `Key` and `Text` payloads so keystrokes never leak.
#[derive(Clone, PartialEq, uniffi::Enum)]
pub enum FfiDeviceStreamInput {
    Tap {
        x: f64,
        y: f64,
    },
    Swipe {
        start_x: f64,
        start_y: f64,
        end_x: f64,
        end_y: f64,
        duration_ms: u32,
    },
    Touch {
        phase: FfiDeviceStreamTouchPhase,
        x: f64,
        y: f64,
    },
    Key {
        key: String,
        down: bool,
    },
    Text {
        text: String,
    },
    Button {
        button: FfiDeviceStreamButton,
    },
    SetOrientation {
        orientation: String,
    },
    ReleaseHid,
}

impl std::fmt::Debug for FfiDeviceStreamInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Tap { x, y } => f.debug_struct("Tap").field("x", x).field("y", y).finish(),
            Self::Swipe {
                start_x,
                start_y,
                end_x,
                end_y,
                duration_ms,
            } => f
                .debug_struct("Swipe")
                .field("start_x", start_x)
                .field("start_y", start_y)
                .field("end_x", end_x)
                .field("end_y", end_y)
                .field("duration_ms", duration_ms)
                .finish(),
            Self::Touch { phase, x, y } => f
                .debug_struct("Touch")
                .field("phase", phase)
                .field("x", x)
                .field("y", y)
                .finish(),
            Self::Key { down, .. } => f
                .debug_struct("Key")
                .field("key", &"<redacted>")
                .field("down", down)
                .finish(),
            Self::Text { text } => write!(f, "Text {{ len: {} }}", text.len()),
            Self::Button { button } => f.debug_struct("Button").field("button", button).finish(),
            Self::SetOrientation { orientation } => f
                .debug_struct("SetOrientation")
                .field("orientation", orientation)
                .finish(),
            Self::ReleaseHid => f.write_str("ReleaseHid"),
        }
    }
}

/// Returns `true` when `ws_path` targets `/ws/device-stream`.
#[uniffi::export]
pub fn pen_is_device_stream_route(ws_path: String) -> bool {
    is_device_stream_route(&ws_path)
}

/// Returns `true` when `ws_path` targets `/ws/speech/live/v2/<valid_session_id>`.
#[uniffi::export]
pub fn pen_is_live_voice_v2_route(ws_path: String) -> bool {
    is_live_voice_v2_route(&ws_path)
}

/// Returns `true` when `data` is a recognized `/ws/device-stream` binary image or control packet.
#[uniffi::export]
pub fn pen_is_device_stream_binary_frame(data: Vec<u8>) -> bool {
    is_device_stream_binary_frame(&data)
}

/// Encodes one `D1` framed binary device-stream packet (round-trip / test harness support).
#[uniffi::export]
pub fn pen_encode_device_stream_frame(
    seq: u64,
    width: u32,
    height: u32,
    timestamp_ms: u64,
    format: FfiDeviceStreamImageFormat,
    keyframe: bool,
    data: Vec<u8>,
) -> Result<Vec<u8>, PenTransportError> {
    guard_ffi(None, || {
        encode_device_stream_frame(seq, width, height, timestamp_ms, format, keyframe, &data)
    })
}

/// Decodes one `D1` framed packet or raw PNG/JPEG/WebP binary frame from `/ws/device-stream`.
#[uniffi::export]
pub fn pen_decode_device_stream_frame(
    data: Vec<u8>,
) -> Result<FfiDeviceStreamBinaryFrame, PenTransportError> {
    guard_ffi(None, || decode_device_stream_frame(&data))
}

/// Encodes one simulator/emulator input action as a canonical `/ws/device-stream` JSON frame.
#[uniffi::export]
pub fn pen_encode_device_stream_input_json(
    input: FfiDeviceStreamInput,
) -> Result<String, PenTransportError> {
    guard_ffi(None, || encode_device_stream_input_json(&input))
}

/// Builds a validated canonical `/ws/device-stream` WebSocket path with optional query params.
#[uniffi::export]
pub fn pen_normalize_device_stream_ws_path(
    device_id: Option<String>,
    host_id: Option<String>,
    platform: Option<String>,
) -> Result<String, PenTransportError> {
    guard_ffi(None, || {
        normalize_device_stream_ws_path(
            device_id.as_deref(),
            host_id.as_deref(),
            platform.as_deref(),
        )
    })
}

/// Validates a PCM16 audio chunk for `/ws/speech/live/v2/` and returns its sample count.
#[uniffi::export]
pub fn pen_validate_live_voice_pcm16(data: Vec<u8>) -> Result<i32, PenTransportError> {
    guard_ffi(None, || validate_live_voice_pcm16(&data))
}

/// 2-byte magic prefix for framed `/ws/device-stream` binary image packets (`D1`).
pub const DEVICE_STREAM_BINARY_MAGIC: &[u8; 2] = b"D1";
/// Fixed 20-byte `D1` header:
/// `[0..2] "D1" | [2] format | [3] flags | [4..8] seq (BE u32) | [8..10] width (BE u16) | [10..12] height (BE u16) | [12..20] timestamp_ms (BE u64)`.
pub const DEVICE_STREAM_D1_HEADER_BYTES: usize = 20;
pub const DEVICE_STREAM_D1_FLAG_KEYFRAME: u8 = 0x01;
/// Hard cap on inbound binary device-stream frames (8 MiB, matching `MAX_WS_FRAME_BYTES`).
pub const MAX_DEVICE_STREAM_BINARY_FRAME_BYTES: usize = MAX_WS_FRAME_BYTES;
/// Hard cap on outbound binary device-stream input frames (serve-sim tagged binary messages).
pub const MAX_DEVICE_STREAM_INPUT_BINARY_BYTES: usize = 64 * 1024;
/// Hard cap on outbound simulator/emulator text input length (UTF-8 chars).
pub const MAX_DEVICE_STREAM_TEXT_CHARS: usize = 2048;
/// Coordinate scaling factor matching `goat2_contracts::PhoneRelayInput::SCALE`.
pub const DEVICE_STREAM_COORD_SCALE: f64 = 10_000.0;
pub const MAX_DEVICE_STREAM_SWIPE_MS: u32 = 5_000;

/// Serve-sim tagged binary message prefixes (`packages/client-runtime/src/device/stream.ts`).
pub const IOS_SIM_MSG_TOUCH: u8 = 0x03;
pub const IOS_SIM_MSG_BUTTON: u8 = 0x04;
pub const IOS_SIM_MSG_KEY: u8 = 0x06;
pub const IOS_SIM_MSG_ORIENTATION: u8 = 0x07;
pub const IOS_SIM_TAG_SCREEN_CONFIG: u8 = 0x82;
pub const IOS_SIM_TAG_INPUT_ADMITTED: u8 = 0x83;
const SEMU_MAGIC: &[u8; 4] = b"SEMU";
const PNG_MAGIC: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

/// Maximum single outbound PCM16 speech WS frame (16 KiB, matching Go `SendSpeech`).
pub const MAX_LIVE_VOICE_PCM_CHUNK_BYTES: usize = 16 * 1024;
/// Maximum total PCM16 buffer accepted in one `send_live_voice_pcm16` call (4 x 16 KiB).
pub const MAX_LIVE_VOICE_PCM_BATCH_BYTES: usize = 64 * 1024;
/// Maximum Live Voice v2 JSON control frame size (32 KiB, matching `LIVE_V2_CLIENT_MAX_BYTES`).
pub const MAX_LIVE_VOICE_CONTROL_BYTES: usize = 32 * 1024;

fn format_to_wire(fmt: FfiDeviceStreamImageFormat) -> u8 {
    match fmt {
        FfiDeviceStreamImageFormat::Jpeg => 1,
        FfiDeviceStreamImageFormat::Png => 2,
        FfiDeviceStreamImageFormat::Webp => 3,
        FfiDeviceStreamImageFormat::H264 => 4,
    }
}

fn format_from_wire(code: u8) -> Option<FfiDeviceStreamImageFormat> {
    match code {
        1 => Some(FfiDeviceStreamImageFormat::Jpeg),
        2 => Some(FfiDeviceStreamImageFormat::Png),
        3 => Some(FfiDeviceStreamImageFormat::Webp),
        4 => Some(FfiDeviceStreamImageFormat::H264),
        _ => None,
    }
}

/// Returns `true` when `payload` is a recognized `/ws/device-stream` binary frame
/// (`D1` framed envelope, raw PNG, raw JPEG, raw WebP, `SEMU` H.264 packet, or serve-sim
/// `0x82`/`0x83` control packet).
pub fn is_device_stream_binary_frame(payload: &[u8]) -> bool {
    if payload.len() >= 2 && &payload[0..2] == DEVICE_STREAM_BINARY_MAGIC {
        return true;
    }
    if payload.len() >= 8 && &payload[0..8] == PNG_MAGIC {
        return true;
    }
    if payload.len() >= 3 && payload[0] == 0xFF && payload[1] == 0xD8 && payload[2] == 0xFF {
        return true;
    }
    if payload.len() >= 12 && &payload[0..4] == b"RIFF" && &payload[8..12] == b"WEBP" {
        return true;
    }
    if payload.len() >= 16 && &payload[0..4] == SEMU_MAGIC && payload[4] == 1 {
        return true;
    }
    if payload.first() == Some(&IOS_SIM_TAG_SCREEN_CONFIG)
        && payload.len() >= 3
        && payload[1] == b'{'
    {
        return true;
    }
    if payload.first() == Some(&IOS_SIM_TAG_INPUT_ADMITTED) && payload.len() <= 256 {
        return true;
    }
    false
}

/// Parses `(width, height)` from a PNG IHDR chunk without allocations or panics.
pub fn parse_png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 24 || &bytes[0..8] != PNG_MAGIC || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    if width == 0 || height == 0 {
        return None;
    }
    Some((width, height))
}

/// Parses `(width, height)` from a JPEG SOF marker safely.
pub fn parse_jpeg_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return None;
    }
    let mut offset = 2usize;
    while offset + 4 <= bytes.len() {
        if bytes[offset] != 0xFF {
            offset += 1;
            continue;
        }
        while offset < bytes.len() && bytes[offset] == 0xFF {
            offset += 1;
        }
        if offset >= bytes.len() {
            break;
        }
        let marker = bytes[offset];
        offset += 1;
        if marker == 0xD9 || marker == 0xDA {
            break;
        }
        if marker == 0x00 || marker == 0x01 || (0xD0..=0xD8).contains(&marker) {
            continue;
        }
        if offset + 2 > bytes.len() {
            break;
        }
        let seg_len = u16::from_be_bytes([bytes[offset], bytes[offset + 1]]) as usize;
        if seg_len < 2 || offset + seg_len > bytes.len() {
            break;
        }
        let is_sof = matches!(
            marker,
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF
        );
        if is_sof {
            if seg_len < 7 || offset + 7 > bytes.len() {
                break;
            }
            let height = u16::from_be_bytes([bytes[offset + 3], bytes[offset + 4]]) as u32;
            let width = u16::from_be_bytes([bytes[offset + 5], bytes[offset + 6]]) as u32;
            if width > 0 && height > 0 {
                return Some((width, height));
            }
            return None;
        }
        offset += seg_len;
    }
    None
}

/// Parses `(width, height)` from a WebP RIFF container (VP8X / VP8L / VP8).
pub fn parse_webp_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 30 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WEBP" {
        return None;
    }
    match &bytes[12..16] {
        b"VP8X" => {
            let w = 1
                + (u32::from(bytes[24])
                    | (u32::from(bytes[25]) << 8)
                    | (u32::from(bytes[26]) << 16));
            let h = 1
                + (u32::from(bytes[27])
                    | (u32::from(bytes[28]) << 8)
                    | (u32::from(bytes[29]) << 16));
            Some((w, h))
        }
        b"VP8L" if bytes.len() >= 25 && bytes[20] == 0x2F => {
            let bits = u32::from_le_bytes([bytes[21], bytes[22], bytes[23], bytes[24]]);
            let w = (bits & 0x3FFF) + 1;
            let h = ((bits >> 14) & 0x3FFF) + 1;
            Some((w, h))
        }
        b"VP8 "
            if bytes.len() >= 30 && bytes[23] == 0x9D && bytes[24] == 0x01 && bytes[25] == 0x2A =>
        {
            let w = u32::from(u16::from_le_bytes([bytes[26], bytes[27]]) & 0x3FFF);
            let h = u32::from(u16::from_le_bytes([bytes[28], bytes[29]]) & 0x3FFF);
            if w > 0 && h > 0 { Some((w, h)) } else { None }
        }
        _ => None,
    }
}

fn infer_image_dimensions(format: FfiDeviceStreamImageFormat, data: &[u8]) -> (u32, u32) {
    match format {
        FfiDeviceStreamImageFormat::Png => parse_png_dimensions(data).unwrap_or((0, 0)),
        FfiDeviceStreamImageFormat::Jpeg => parse_jpeg_dimensions(data).unwrap_or((0, 0)),
        FfiDeviceStreamImageFormat::Webp => parse_webp_dimensions(data).unwrap_or((0, 0)),
        FfiDeviceStreamImageFormat::H264 => (0, 0),
    }
}

/// Encodes one `D1` framed binary device-stream packet.
pub fn encode_device_stream_frame(
    seq: u64,
    width: u32,
    height: u32,
    timestamp_ms: u64,
    format: FfiDeviceStreamImageFormat,
    keyframe: bool,
    data: &[u8],
) -> Result<Vec<u8>, PenTransportError> {
    if data.is_empty() {
        return Err(PenTransportError::InvalidArgument {
            reason: "device stream frame data must not be empty".into(),
        });
    }
    let total = DEVICE_STREAM_D1_HEADER_BYTES.saturating_add(data.len());
    if total > MAX_DEVICE_STREAM_BINARY_FRAME_BYTES {
        return Err(PenTransportError::InvalidArgument {
            reason: format!(
                "device stream frame exceeds {MAX_DEVICE_STREAM_BINARY_FRAME_BYTES} bytes"
            ),
        });
    }
    let seq_u32 = u32::try_from(seq).map_err(|_| PenTransportError::InvalidArgument {
        reason: "device stream frame seq exceeds u32".into(),
    })?;
    let w_u16 = u16::try_from(width).map_err(|_| PenTransportError::InvalidArgument {
        reason: "device stream frame width exceeds u16".into(),
    })?;
    let h_u16 = u16::try_from(height).map_err(|_| PenTransportError::InvalidArgument {
        reason: "device stream frame height exceeds u16".into(),
    })?;

    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(DEVICE_STREAM_BINARY_MAGIC);
    out.push(format_to_wire(format));
    out.push(if keyframe {
        DEVICE_STREAM_D1_FLAG_KEYFRAME
    } else {
        0
    });
    out.extend_from_slice(&seq_u32.to_be_bytes());
    out.extend_from_slice(&w_u16.to_be_bytes());
    out.extend_from_slice(&h_u16.to_be_bytes());
    out.extend_from_slice(&timestamp_ms.to_be_bytes());
    out.extend_from_slice(data);
    Ok(out)
}

/// Decodes either a `D1` framed packet OR raw PNG/JPEG/WebP binary frame into an
/// [`FfiDeviceStreamBinaryFrame`] without lossy UTF-8 conversion or base64 overhead.
pub fn decode_device_stream_frame(
    payload: &[u8],
) -> Result<FfiDeviceStreamBinaryFrame, PenTransportError> {
    if payload.is_empty() {
        return Err(PenTransportError::InvalidArgument {
            reason: "empty device stream binary frame".into(),
        });
    }
    if payload.len() > MAX_DEVICE_STREAM_BINARY_FRAME_BYTES {
        return Err(PenTransportError::InvalidArgument {
            reason: format!(
                "device stream binary frame exceeds {MAX_DEVICE_STREAM_BINARY_FRAME_BYTES} bytes"
            ),
        });
    }

    if payload.len() >= 2 && &payload[0..2] == DEVICE_STREAM_BINARY_MAGIC {
        if payload.len() <= DEVICE_STREAM_D1_HEADER_BYTES {
            return Err(PenTransportError::InvalidArgument {
                reason: "truncated D1 device stream frame".into(),
            });
        }
        let format =
            format_from_wire(payload[2]).ok_or_else(|| PenTransportError::InvalidArgument {
                reason: "unsupported D1 image format code".into(),
            })?;
        let flags = payload[3];
        if (flags & !DEVICE_STREAM_D1_FLAG_KEYFRAME) != 0 {
            return Err(PenTransportError::InvalidArgument {
                reason: "unknown D1 device stream frame flags".into(),
            });
        }
        let seq = u32::from_be_bytes([payload[4], payload[5], payload[6], payload[7]]) as u64;
        let mut width = u16::from_be_bytes([payload[8], payload[9]]) as u32;
        let mut height = u16::from_be_bytes([payload[10], payload[11]]) as u32;
        let timestamp_ms = u64::from_be_bytes([
            payload[12],
            payload[13],
            payload[14],
            payload[15],
            payload[16],
            payload[17],
            payload[18],
            payload[19],
        ]);
        let body = &payload[DEVICE_STREAM_D1_HEADER_BYTES..];
        if width == 0 || height == 0 {
            let (inferred_w, inferred_h) = infer_image_dimensions(format, body);
            if width == 0 {
                width = inferred_w;
            }
            if height == 0 {
                height = inferred_h;
            }
        }
        return Ok(FfiDeviceStreamBinaryFrame {
            seq,
            width,
            height,
            timestamp_ms,
            format,
            keyframe: (flags & DEVICE_STREAM_D1_FLAG_KEYFRAME) != 0,
            data: body.to_vec(),
        });
    }

    if payload.len() >= 8 && &payload[0..8] == PNG_MAGIC {
        let (width, height) = parse_png_dimensions(payload).unwrap_or((0, 0));
        return Ok(FfiDeviceStreamBinaryFrame {
            seq: 0,
            width,
            height,
            timestamp_ms: 0,
            format: FfiDeviceStreamImageFormat::Png,
            keyframe: true,
            data: payload.to_vec(),
        });
    }
    if payload.len() >= 3 && payload[0] == 0xFF && payload[1] == 0xD8 && payload[2] == 0xFF {
        let (width, height) = parse_jpeg_dimensions(payload).unwrap_or((0, 0));
        return Ok(FfiDeviceStreamBinaryFrame {
            seq: 0,
            width,
            height,
            timestamp_ms: 0,
            format: FfiDeviceStreamImageFormat::Jpeg,
            keyframe: true,
            data: payload.to_vec(),
        });
    }
    if payload.len() >= 12 && &payload[0..4] == b"RIFF" && &payload[8..12] == b"WEBP" {
        let (width, height) = parse_webp_dimensions(payload).unwrap_or((0, 0));
        return Ok(FfiDeviceStreamBinaryFrame {
            seq: 0,
            width,
            height,
            timestamp_ms: 0,
            format: FfiDeviceStreamImageFormat::Webp,
            keyframe: true,
            data: payload.to_vec(),
        });
    }

    Err(PenTransportError::InvalidArgument {
        reason: "unrecognized device stream binary image payload".into(),
    })
}

/// Fail-closed inbound binary validator for `/ws/device-stream` sockets in the Pen reader loop.
pub(super) fn decode_device_stream_inbound_binary(payload: &[u8]) -> InboundBinaryOutcome {
    if payload.is_empty() {
        return InboundBinaryOutcome::Reject {
            close_code: 1002,
            reason: "empty device-stream binary frame".into(),
        };
    }
    if payload.len() > MAX_DEVICE_STREAM_BINARY_FRAME_BYTES {
        return InboundBinaryOutcome::Reject {
            close_code: 1009,
            reason: "device-stream binary frame exceeds size limit".into(),
        };
    }
    if payload.len() >= 2 && &payload[0..2] == DEVICE_STREAM_BINARY_MAGIC {
        return match decode_device_stream_frame(payload) {
            Ok(_) => InboundBinaryOutcome::PassThroughBinary(payload.to_vec()),
            Err(err) => InboundBinaryOutcome::Reject {
                close_code: 1002,
                reason: err.to_string(),
            },
        };
    }
    if is_device_stream_binary_frame(payload) {
        return InboundBinaryOutcome::PassThroughBinary(payload.to_vec());
    }
    InboundBinaryOutcome::Reject {
        close_code: close_code::UNSUPPORTED_DATA,
        reason: "unrecognized binary frame on device-stream socket".into(),
    }
}

fn clamp_unit_coord(name: &str, value: f64) -> Result<f64, PenTransportError> {
    if !value.is_finite() {
        return Err(PenTransportError::InvalidArgument {
            reason: format!("device input `{name}` must be finite"),
        });
    }
    Ok(value.clamp(0.0, 1.0))
}

fn scale_coord(unit: f64) -> u16 {
    (unit * DEVICE_STREAM_COORD_SCALE)
        .round()
        .clamp(0.0, DEVICE_STREAM_COORD_SCALE) as u16
}

fn validate_key_name(key: &str) -> Result<&str, PenTransportError> {
    if key.is_empty() || key.len() > 32 || key.chars().any(char::is_control) {
        return Err(PenTransportError::InvalidArgument {
            reason: "device key must be 1..=32 non-control bytes".into(),
        });
    }
    Ok(key)
}

fn validate_orientation(orientation: &str) -> Result<&str, PenTransportError> {
    match orientation {
        "portrait" | "portrait_upside_down" | "landscape_left" | "landscape_right" => {
            Ok(orientation)
        }
        _ => Err(PenTransportError::InvalidArgument {
            reason: "orientation must be portrait, portrait_upside_down, landscape_left, or landscape_right".into(),
        }),
    }
}

/// Encodes one simulator/emulator input action as a canonical `/ws/device-stream` JSON text frame.
///
/// Tap, Swipe, PressKey (key down), Button (`home`/`back`/`appSwitcher`), and ReleaseHid match
/// `goat2_contracts::PhoneRelayInput` byte-for-byte (with `deny_unknown_fields`).
pub fn encode_device_stream_input_json(
    input: &FfiDeviceStreamInput,
) -> Result<String, PenTransportError> {
    let val = match input {
        FfiDeviceStreamInput::Tap { x, y } => {
            let cx = clamp_unit_coord("x", *x)?;
            let cy = clamp_unit_coord("y", *y)?;
            json!({
                "type": "tap",
                "x": scale_coord(cx),
                "y": scale_coord(cy),
            })
        }
        FfiDeviceStreamInput::Swipe {
            start_x,
            start_y,
            end_x,
            end_y,
            duration_ms,
        } => {
            if *duration_ms == 0 || *duration_ms > MAX_DEVICE_STREAM_SWIPE_MS {
                return Err(PenTransportError::InvalidArgument {
                    reason: format!("swipe duration_ms must be 1..={MAX_DEVICE_STREAM_SWIPE_MS}"),
                });
            }
            let x1 = scale_coord(clamp_unit_coord("start_x", *start_x)?);
            let y1 = scale_coord(clamp_unit_coord("start_y", *start_y)?);
            let x2 = scale_coord(clamp_unit_coord("end_x", *end_x)?);
            let y2 = scale_coord(clamp_unit_coord("end_y", *end_y)?);
            json!({
                "type": "swipe",
                "x1": x1,
                "y1": y1,
                "x2": x2,
                "y2": y2,
                "durationMs": *duration_ms,
            })
        }
        FfiDeviceStreamInput::Touch { phase, x, y } => {
            let cx = clamp_unit_coord("x", *x)?;
            let cy = clamp_unit_coord("y", *y)?;
            let phase_str = match phase {
                FfiDeviceStreamTouchPhase::Begin => "begin",
                FfiDeviceStreamTouchPhase::Move => "move",
                FfiDeviceStreamTouchPhase::End => "end",
                FfiDeviceStreamTouchPhase::Cancel => "cancel",
            };
            json!({
                "type": "touch",
                "phase": phase_str,
                "x": cx,
                "y": cy,
            })
        }
        FfiDeviceStreamInput::Key { key, down } => {
            let k = validate_key_name(key)?;
            if *down {
                json!({ "type": "pressKey", "key": k })
            } else {
                json!({ "type": "keyUp", "key": k })
            }
        }
        FfiDeviceStreamInput::Text { text } => {
            if text.is_empty()
                || text.chars().count() > MAX_DEVICE_STREAM_TEXT_CHARS
                || text.contains('\0')
            {
                return Err(PenTransportError::InvalidArgument {
                    reason: format!(
                        "device text must be 1..={MAX_DEVICE_STREAM_TEXT_CHARS} chars without NUL"
                    ),
                });
            }
            json!({ "type": "text", "text": text })
        }
        FfiDeviceStreamInput::Button { button } => {
            let name = match button {
                FfiDeviceStreamButton::Home => "home",
                FfiDeviceStreamButton::Back => "back",
                FfiDeviceStreamButton::Recents => "recents",
                FfiDeviceStreamButton::AppSwitcher => "appSwitcher",
                FfiDeviceStreamButton::Power => "power",
                FfiDeviceStreamButton::Rotate => "rotate",
                FfiDeviceStreamButton::VolumeUp => "volumeUp",
                FfiDeviceStreamButton::VolumeDown => "volumeDown",
            };
            json!({ "type": "button", "name": name })
        }
        FfiDeviceStreamInput::SetOrientation { orientation } => {
            let orient = validate_orientation(orientation)?;
            json!({ "type": "setOrientation", "value": orient })
        }
        FfiDeviceStreamInput::ReleaseHid => json!({ "type": "releaseHid" }),
    };
    Ok(val.to_string())
}

/// Validates and builds a canonical `/ws/device-stream` path with optional query parameters.
pub fn normalize_device_stream_ws_path(
    device_id: Option<&str>,
    host_id: Option<&str>,
    platform: Option<&str>,
) -> Result<String, PenTransportError> {
    let check_id = |field: &str, raw: &str| -> Result<String, PenTransportError> {
        let trimmed = raw.trim();
        if trimmed.is_empty()
            || trimmed.len() > 128
            || trimmed.contains("..")
            || trimmed.starts_with('.')
            || !trimmed
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
        {
            return Err(PenTransportError::InvalidArgument {
                reason: format!("invalid device-stream `{field}` parameter"),
            });
        }
        Ok(trimmed.to_owned())
    };

    let mut params = url::form_urlencoded::Serializer::new(String::new());
    let mut has_any = false;
    if let Some(dev) = device_id {
        let v = check_id("device_id", dev)?;
        params.append_pair("device", &v);
        has_any = true;
    }
    if let Some(host) = host_id {
        let v = check_id("host_id", host)?;
        params.append_pair("hostId", &v);
        has_any = true;
    }
    if let Some(plat) = platform {
        let norm = plat.trim().to_ascii_lowercase();
        if norm != "ios" && norm != "android" {
            return Err(PenTransportError::InvalidArgument {
                reason: "platform must be `ios` or `android`".into(),
            });
        }
        params.append_pair("platform", &norm);
        has_any = true;
    }
    let query = params.finish();
    if has_any {
        Ok(format!("/ws/device-stream?{query}"))
    } else {
        Ok("/ws/device-stream".to_owned())
    }
}

/// Validates one PCM16 audio buffer and returns its sample count (`bytes / 2`).
pub fn validate_live_voice_pcm16(data: &[u8]) -> Result<i32, PenTransportError> {
    if data.is_empty()
        || data.len() > MAX_LIVE_VOICE_PCM_BATCH_BYTES
        || !data.len().is_multiple_of(2)
    {
        return Err(PenTransportError::InvalidArgument {
            reason: format!(
                "PCM16 audio must be non-empty, even-byte, and <= {MAX_LIVE_VOICE_PCM_BATCH_BYTES} bytes"
            ),
        });
    }
    Ok((data.len() / 2) as i32)
}

impl PenTransportManager {
    pub(super) fn send_device_stream_input_inner(
        &self,
        socket_id: String,
        input: FfiDeviceStreamInput,
    ) -> Result<(), PenTransportError> {
        guard_ffi(Some(&self.inner.panics_caught), || {
            let slot = self.lookup_active_slot(&socket_id)?;
            if !slot.is_device_stream {
                return Err(PenTransportError::InvalidArgument {
                    reason: "device stream input requires a /ws/device-stream socket".into(),
                });
            }
            let frame = encode_device_stream_input_json(&input)?;
            if frame.len() > MAX_WS_FRAME_BYTES {
                return Err(PenTransportError::InvalidArgument {
                    reason: format!("device input frame exceeds {MAX_WS_FRAME_BYTES} bytes"),
                });
            }
            slot.outbound
                .try_push(OutboundWsFrame::Text(frame))
                .map_err(|e| PenTransportError::QueueFull {
                    reason: e.to_string(),
                })?;
            self.inner.total_frames_out.fetch_add(1, Ordering::Relaxed);
            Ok(())
        })
    }

    pub(super) fn send_device_stream_binary_inner(
        &self,
        socket_id: String,
        data: Vec<u8>,
    ) -> Result<(), PenTransportError> {
        guard_ffi(Some(&self.inner.panics_caught), || {
            let slot = self.lookup_active_slot(&socket_id)?;
            if !slot.is_device_stream {
                return Err(PenTransportError::InvalidArgument {
                    reason: "device stream binary send requires a /ws/device-stream socket".into(),
                });
            }
            if data.is_empty() || data.len() > MAX_DEVICE_STREAM_INPUT_BINARY_BYTES {
                return Err(PenTransportError::InvalidArgument {
                    reason: format!(
                        "device stream binary input must be 1..={MAX_DEVICE_STREAM_INPUT_BINARY_BYTES} bytes"
                    ),
                });
            }
            let tag = data[0];
            if !matches!(
                tag,
                IOS_SIM_MSG_TOUCH | IOS_SIM_MSG_BUTTON | IOS_SIM_MSG_KEY | IOS_SIM_MSG_ORIENTATION
            ) {
                return Err(PenTransportError::InvalidArgument {
                    reason: "unsupported device stream binary input tag".into(),
                });
            }
            slot.outbound
                .try_push(OutboundWsFrame::Binary(data))
                .map_err(|e| PenTransportError::QueueFull {
                    reason: e.to_string(),
                })?;
            self.inner.total_frames_out.fetch_add(1, Ordering::Relaxed);
            Ok(())
        })
    }

    /// Validates and chunks a PCM16 audio uplink buffer (`<= 64 KiB`, even-byte) into `<= 16 KiB`
    /// WebSocket binary frames on an active `/ws/speech/*` socket. Returns frame count queued.
    pub(super) fn send_live_voice_pcm16_inner(
        &self,
        socket_id: String,
        pcm16: Vec<u8>,
    ) -> Result<u32, PenTransportError> {
        guard_ffi(Some(&self.inner.panics_caught), || {
            let slot = self.lookup_active_slot(&socket_id)?;
            if !slot.is_speech {
                return Err(PenTransportError::InvalidArgument {
                    reason: "PCM16 uplink requires a /ws/speech/ socket".into(),
                });
            }
            validate_live_voice_pcm16(&pcm16)?;
            let mut frames_queued = 0u32;
            for chunk in pcm16.chunks(MAX_LIVE_VOICE_PCM_CHUNK_BYTES) {
                slot.outbound
                    .try_push(OutboundWsFrame::Binary(chunk.to_vec()))
                    .map_err(|e| PenTransportError::QueueFull {
                        reason: e.to_string(),
                    })?;
                self.inner.total_frames_out.fetch_add(1, Ordering::Relaxed);
                frames_queued += 1;
            }
            Ok(frames_queued)
        })
    }

    /// Validates and queues one JSON control/barge-in text frame (`<= 32 KiB`) on an active
    /// `/ws/speech/*` socket.
    pub(super) fn send_live_voice_control_inner(
        &self,
        socket_id: String,
        control_json: String,
    ) -> Result<(), PenTransportError> {
        guard_ffi(Some(&self.inner.panics_caught), || {
            let slot = self.lookup_active_slot(&socket_id)?;
            if !slot.is_speech {
                return Err(PenTransportError::InvalidArgument {
                    reason: "live voice control requires a /ws/speech/ socket".into(),
                });
            }
            if control_json.is_empty() || control_json.len() > MAX_LIVE_VOICE_CONTROL_BYTES {
                return Err(PenTransportError::InvalidArgument {
                    reason: format!(
                        "live voice control frame must be 1..={MAX_LIVE_VOICE_CONTROL_BYTES} bytes"
                    ),
                });
            }
            let parsed: serde_json::Value = serde_json::from_str(&control_json).map_err(|_| {
                PenTransportError::InvalidArgument {
                    reason: "live voice control frame must be valid JSON".into(),
                }
            })?;
            if !parsed.is_object() {
                return Err(PenTransportError::InvalidArgument {
                    reason: "live voice control frame must be a JSON object".into(),
                });
            }
            slot.outbound
                .try_push(OutboundWsFrame::Text(control_json))
                .map_err(|e| PenTransportError::QueueFull {
                    reason: e.to_string(),
                })?;
            self.inner.total_frames_out.fetch_add(1, Ordering::Relaxed);
            Ok(())
        })
    }

    #[cfg(test)]
    pub(crate) fn insert_test_device_stream_slot(&self, socket_id: &str) {
        self.insert_test_slot_with_flags(socket_id, false, true);
    }

    #[cfg(test)]
    pub(crate) fn drain_test_outbound_frames(&self, socket_id: &str) -> Vec<OutboundWsFrame> {
        use futures_util::FutureExt as _;
        let slot = self
            .lookup_active_slot(socket_id)
            .expect("test active slot");
        let count = slot.outbound.queued_frames();
        let mut out = Vec::with_capacity(count);
        for _ in 0..count {
            if let Some(Some(frame)) = slot.outbound.pop().now_or_never() {
                out.push(frame);
            }
        }
        out
    }
}
