//! Binary frame codecs (`D1` envelope, raw PNG/JPEG/WebP, `SEMU` H.264, serve-sim `0x82`/`0x83`)
//! and fail-closed inbound binary validation for `/ws/device-stream`.

use goat2_mobile_transport::pen::client::{InboundBinaryOutcome, MAX_WS_FRAME_BYTES};
use goat2_mobile_transport::pen::wire::close_code;

use super::PenTransportError;
use super::device_stream_binary::{
    FfiDeviceStreamBinaryFrame, FfiDeviceStreamImageFormat, IOS_SIM_TAG_INPUT_ADMITTED,
    IOS_SIM_TAG_SCREEN_CONFIG,
};

/// 2-byte magic prefix for framed `/ws/device-stream` binary image packets (`D1`).
pub const DEVICE_STREAM_BINARY_MAGIC: &[u8; 2] = b"D1";
/// Fixed 20-byte `D1` header:
/// `[0..2] "D1" | [2] format | [3] flags | [4..8] seq (BE u32) | [8..10] width (BE u16) | [10..12] height (BE u16) | [12..20] timestamp_ms (BE u64)`.
pub const DEVICE_STREAM_D1_HEADER_BYTES: usize = 20;
pub const DEVICE_STREAM_D1_FLAG_KEYFRAME: u8 = 0x01;
/// Hard cap on inbound binary device-stream frames (8 MiB, matching `MAX_WS_FRAME_BYTES`).
pub const MAX_DEVICE_STREAM_BINARY_FRAME_BYTES: usize = MAX_WS_FRAME_BYTES;

const SEMU_MAGIC: &[u8; 4] = b"SEMU";
const PNG_MAGIC: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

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
    if payload.len() > 16 && &payload[0..4] == SEMU_MAGIC && payload[4] == 1 {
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
    if bytes.len() < 25 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WEBP" {
        return None;
    }
    match &bytes[12..16] {
        b"VP8X" if bytes.len() >= 30 => {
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
        b"VP8L" if bytes[20] == 0x2F => {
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

/// Decodes a `D1` framed packet, raw PNG/JPEG/WebP binary frame, or `SEMU` H.264 packet into an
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
    if payload.len() > 16 && &payload[0..4] == SEMU_MAGIC && payload[4] == 1 {
        let keyframe = (payload[5] & 0x01) != 0;
        let timestamp_ms = u64::from_be_bytes([
            payload[8],
            payload[9],
            payload[10],
            payload[11],
            payload[12],
            payload[13],
            payload[14],
            payload[15],
        ]);
        return Ok(FfiDeviceStreamBinaryFrame {
            seq: 0,
            width: 0,
            height: 0,
            timestamp_ms,
            format: FfiDeviceStreamImageFormat::H264,
            keyframe,
            data: payload[16..].to_vec(),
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
