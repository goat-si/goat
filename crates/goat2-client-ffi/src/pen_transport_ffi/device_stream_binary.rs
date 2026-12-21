//! UniFFI types, simulator/emulator input encoding, and `/ws/device-stream` + `/ws/speech/live/v2/`
//! outbound helpers on [`PenTransportManager`]. Binary frame codecs live in `device_stream_codec.rs`.

use std::sync::atomic::Ordering;

use goat2_mobile_transport::pen::client::{
    MAX_OUTBOUND_QUEUE_BYTES, MAX_OUTBOUND_QUEUE_FRAMES, MAX_WS_FRAME_BYTES, OutboundWsFrame,
};
use serde_json::json;

use super::codec::{is_device_stream_route, is_live_voice_v2_route};
pub(super) use super::device_stream_codec::decode_device_stream_inbound_binary;
pub use super::device_stream_codec::{
    decode_device_stream_frame, encode_device_stream_frame, is_device_stream_binary_frame,
};
use super::manager::guard_ffi;
use super::{PenTransportError, PenTransportManager};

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

/// Maximum single outbound PCM16 speech WS frame (16 KiB, matching Go `SendSpeech`).
pub const MAX_LIVE_VOICE_PCM_CHUNK_BYTES: usize = 16 * 1024;
/// Maximum total PCM16 buffer accepted in one `send_live_voice_pcm16` call (4 x 16 KiB).
pub const MAX_LIVE_VOICE_PCM_BATCH_BYTES: usize = 64 * 1024;
/// Maximum Live Voice v2 JSON control frame size (32 KiB, matching `LIVE_V2_CLIENT_MAX_BYTES`).
pub const MAX_LIVE_VOICE_CONTROL_BYTES: usize = 32 * 1024;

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

/// Decodes one `D1` framed packet, raw PNG/JPEG/WebP, or `SEMU` H.264 frame from `/ws/device-stream`.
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
            json!({ "type": "tap", "x": scale_coord(cx), "y": scale_coord(cy) })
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
            json!({ "type": "touch", "phase": phase_str, "x": cx, "y": cy })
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
        params.append_pair("device", &check_id("device_id", dev)?);
        has_any = true;
    }
    if let Some(host) = host_id {
        params.append_pair("hostId", &check_id("host_id", host)?);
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
            let _write_guard = slot
                .outbound_write_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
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
            if !matches!(
                data[0],
                IOS_SIM_MSG_TOUCH | IOS_SIM_MSG_BUTTON | IOS_SIM_MSG_KEY | IOS_SIM_MSG_ORIENTATION
            ) {
                return Err(PenTransportError::InvalidArgument {
                    reason: "unsupported device stream binary input tag".into(),
                });
            }
            let _write_guard = slot
                .outbound_write_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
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
    /// WebSocket binary frames on an active `/ws/speech/*` socket. Checks queue headroom atomically
    /// under `outbound_write_lock` so a multi-chunk batch never leaves a partial write on QueueFull.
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
            let chunks_needed = pcm16.len().div_ceil(MAX_LIVE_VOICE_PCM_CHUNK_BYTES);
            let _write_guard = slot
                .outbound_write_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if slot.outbound.queued_frames().saturating_add(chunks_needed)
                > MAX_OUTBOUND_QUEUE_FRAMES
                || slot.outbound.queued_bytes().saturating_add(pcm16.len())
                    > MAX_OUTBOUND_QUEUE_BYTES
            {
                return Err(PenTransportError::QueueFull {
                    reason: "outbound queue lacks headroom for PCM16 batch".into(),
                });
            }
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
            let _write_guard = slot
                .outbound_write_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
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
    pub(crate) fn insert_test_pending_speech_slot(&self, socket_id: &str, generation: u64) {
        use std::sync::atomic::AtomicBool;
        use std::sync::{Arc, Mutex};
        use tokio::sync::{Notify, watch};

        struct NoopListener;
        impl super::PenSocketListener for NoopListener {
            fn on_open(
                &self,
                _: String,
                _: u64,
                _: super::PenPathKind,
            ) -> Result<(), super::PenListenerError> {
                Ok(())
            }
            fn on_text_frame(
                &self,
                _: String,
                _: u64,
                _: String,
            ) -> Result<(), super::PenListenerError> {
                Ok(())
            }
            fn on_binary_frame(
                &self,
                _: String,
                _: u64,
                _: Vec<u8>,
            ) -> Result<(), super::PenListenerError> {
                Ok(())
            }
            fn on_close(&self, _: super::PenCloseEvent) -> Result<(), super::PenListenerError> {
                Ok(())
            }
        }
        let (cancel_tx, cancel_rx) = watch::channel(false);
        let (redial_tx, redial_rx) = watch::channel(false);
        let slot = Arc::new(super::manager::SocketSlot {
            socket_id: socket_id.to_owned(),
            generation,
            is_speech: true,
            is_device_stream: false,
            listener: Arc::new(NoopListener),
            phase: Mutex::new(super::manager::SlotPhase::Pending),
            path_kind: Mutex::new(super::PenPathKind::Unknown),
            callback_gate: Mutex::new(super::callback_dispatch::CallbackOrderGate::default()),
            closed: AtomicBool::new(false),
            cancel: Arc::new(Notify::new()),
            canceled_flag: Arc::new(AtomicBool::new(false)),
            cancel_tx,
            cancel_rx,
            outbound: Arc::new(goat2_mobile_transport::pen::client::BoundedOutboundQueue::new()),
            outbound_write_lock: Mutex::new(()),
            negotiation: Arc::new(Mutex::new(
                goat2_mobile_transport::pen::client::SocketNegotiationState::default(),
            )),
            terminal_binary: Mutex::new(
                super::terminal_binary::TerminalBinaryNegotiation::default(),
            ),
            relay: Mutex::new(None),
            redial_tx,
            redial_rx,
            terminal: Mutex::new(None),
        });
        let mut st = self.inner.state.lock().expect("manager state lock");
        st.slots.insert(socket_id.to_owned(), slot);
        st.pending_opens += 1;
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
