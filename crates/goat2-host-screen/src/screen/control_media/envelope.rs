//! 17-byte binary frame envelope (`ControlMediaFrameEnvelope`) for zero-`/ws` dedicated binary
//! control media streaming across Desktop, Browser, and Phone surfaces.
//!
//! Wire layout (17-byte big-endian header followed by raw media payload):
//! - `[0]`      `version: u8` (`1`)
//! - `[1]`      `surface: u8` (`0 = Desktop`, `1 = Browser`, `2 = Phone`)
//! - `[2]`      `codec: u8` (`0 = Jpeg`, `1 = Png`, `2 = Webp`, `3 = Signal`)
//! - `[3]`      `flags: u8` (bit 0 = `KEYFRAME`, bit 1 = `DEDUP_REPEAT`,
//!   bit 2 = `PRIVATE_WIPE`, bit 3 = `TAKEOVER_ACTIVE`)
//! - `[4..8]`   `seq: u32` (big-endian monotonic frame sequence)
//! - `[8..10]`  `width: u16` (big-endian frame width px, `<= 4096`)
//! - `[10..12]` `height: u16` (big-endian frame height px, `<= 4096`)
//! - `[12..16]` `timestamp_delta_ms: u32` (big-endian ms since stream epoch or frame age)
//! - `[16]`     `cadence_stage: u8` (`0..=3` adaptive cadence stage)
//! - `[17..]`   raw payload bytes (`<= MAX_BINARY_MEDIA_PAYLOAD_BYTES`, 0 bytes for `Signal`)

use std::fmt;

/// Exact byte length of the fixed binary header.
pub const CONTROL_MEDIA_HEADER_BYTES: usize = 17;

/// Current binary envelope protocol version.
pub const CONTROL_MEDIA_PROTOCOL_VERSION: u8 = 1;

/// Maximum raw image payload size carried in a single binary frame (512 KiB).
pub const MAX_BINARY_MEDIA_PAYLOAD_BYTES: usize = 512 * 1024;

/// Maximum valid frame dimension (width or height) in pixels.
pub const MAX_BINARY_MEDIA_DIMENSION: u16 = 4_096;

/// Maximum adaptive cadence stage index (`0..=3`).
pub const MAX_CADENCE_STAGE: u8 = 3;

/// Envelope bitflag: frame is a full keyframe.
pub const FLAG_KEYFRAME: u8 = 1 << 0;
/// Envelope bitflag: payload is a deduplicated repeat (e.g. initial join / refresh).
pub const FLAG_DEDUP_REPEAT: u8 = 1 << 1;
/// Envelope bitflag: privacy wipe signal (client must clear its canvas immediately).
pub const FLAG_PRIVATE_WIPE: u8 = 1 << 2;
/// Envelope bitflag: human takeover lease is currently active on this stream.
pub const FLAG_TAKEOVER_ACTIVE: u8 = 1 << 3;
/// Mask of all recognized flag bits.
pub const VALID_FLAGS_MASK: u8 =
    FLAG_KEYFRAME | FLAG_DEDUP_REPEAT | FLAG_PRIVATE_WIPE | FLAG_TAKEOVER_ACTIVE;

/// Control surface carried by a binary media frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
#[repr(u8)]
pub enum ControlMediaSurface {
    Desktop = 0,
    Browser = 1,
    Phone = 2,
}

impl ControlMediaSurface {
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Desktop => "desktop",
            Self::Browser => "browser",
            Self::Phone => "phone",
        }
    }

    pub const fn from_u8(raw: u8) -> Option<Self> {
        match raw {
            0 => Some(Self::Desktop),
            1 => Some(Self::Browser),
            2 => Some(Self::Phone),
            _ => None,
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "desktop" | "computer" | "app" => Some(Self::Desktop),
            "browser" | "tab" => Some(Self::Browser),
            "phone" | "device" => Some(Self::Phone),
            _ => None,
        }
    }
}

/// Payload media codec or signal marker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum ControlMediaCodec {
    Jpeg = 0,
    Png = 1,
    Webp = 2,
    Signal = 3,
}

impl ControlMediaCodec {
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    pub const fn from_u8(raw: u8) -> Option<Self> {
        match raw {
            0 => Some(Self::Jpeg),
            1 => Some(Self::Png),
            2 => Some(Self::Webp),
            3 => Some(Self::Signal),
            _ => None,
        }
    }

    pub const fn mime_type(self) -> Option<&'static str> {
        match self {
            Self::Jpeg => Some("image/jpeg"),
            Self::Png => Some("image/png"),
            Self::Webp => Some("image/webp"),
            Self::Signal => None,
        }
    }
}

/// Validation or decoding failure for [`ControlMediaFrameEnvelope`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnvelopeError {
    TooShort { len: usize },
    UnsupportedVersion { version: u8 },
    UnknownSurface { raw: u8 },
    UnknownCodec { raw: u8 },
    InvalidFlags { flags: u8 },
    InvalidDimensions { width: u16, height: u16 },
    InvalidCadenceStage { stage: u8 },
    PayloadTooLarge { len: usize },
    SignalWithPayload { len: usize },
    PrivateWipeWithPayload { len: usize },
    MediaWithoutPayload,
}

impl fmt::Display for EnvelopeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooShort { len } => write!(
                f,
                "binary frame shorter than {CONTROL_MEDIA_HEADER_BYTES} bytes ({len} B)"
            ),
            Self::UnsupportedVersion { version } => {
                write!(f, "unsupported control media envelope version {version}")
            }
            Self::UnknownSurface { raw } => write!(f, "unknown control media surface {raw}"),
            Self::UnknownCodec { raw } => write!(f, "unknown control media codec {raw}"),
            Self::InvalidFlags { flags } => write!(f, "unknown control media flags 0x{flags:02x}"),
            Self::InvalidDimensions { width, height } => {
                write!(f, "invalid frame dimensions {width}x{height}")
            }
            Self::InvalidCadenceStage { stage } => {
                write!(f, "invalid cadence stage {stage} (max {MAX_CADENCE_STAGE})")
            }
            Self::PayloadTooLarge { len } => write!(
                f,
                "binary frame payload {len} B exceeds max {MAX_BINARY_MEDIA_PAYLOAD_BYTES} B"
            ),
            Self::SignalWithPayload { len } => {
                write!(f, "signal frame must have empty payload, got {len} B")
            }
            Self::PrivateWipeWithPayload { len } => {
                write!(f, "private-wipe frame must have empty payload, got {len} B")
            }
            Self::MediaWithoutPayload => write!(f, "media frame requires non-empty payload"),
        }
    }
}

impl std::error::Error for EnvelopeError {}

/// Decoded 17-byte binary header + raw payload bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControlMediaFrameEnvelope {
    pub version: u8,
    pub surface: ControlMediaSurface,
    pub codec: ControlMediaCodec,
    pub flags: u8,
    pub seq: u32,
    pub width: u16,
    pub height: u16,
    pub timestamp_delta_ms: u32,
    pub cadence_stage: u8,
    pub payload: Vec<u8>,
}

impl ControlMediaFrameEnvelope {
    /// Construct a validated media frame envelope.
    #[allow(
        clippy::too_many_arguments,
        reason = "mirrors the exact 17-byte binary header fields plus payload"
    )]
    pub fn media(
        surface: ControlMediaSurface,
        codec: ControlMediaCodec,
        flags: u8,
        seq: u32,
        width: u16,
        height: u16,
        timestamp_delta_ms: u32,
        cadence_stage: u8,
        payload: Vec<u8>,
    ) -> Result<Self, EnvelopeError> {
        let env = Self {
            version: CONTROL_MEDIA_PROTOCOL_VERSION,
            surface,
            codec,
            flags,
            seq,
            width,
            height,
            timestamp_delta_ms,
            cadence_stage,
            payload,
        };
        env.validate()?;
        Ok(env)
    }

    /// Construct a zero-payload privacy wipe signal frame (never carries pixel bytes).
    pub fn private_wipe(
        surface: ControlMediaSurface,
        seq: u32,
        timestamp_delta_ms: u32,
        cadence_stage: u8,
    ) -> Self {
        Self {
            version: CONTROL_MEDIA_PROTOCOL_VERSION,
            surface,
            codec: ControlMediaCodec::Signal,
            flags: FLAG_PRIVATE_WIPE,
            seq,
            width: 0,
            height: 0,
            timestamp_delta_ms,
            cadence_stage: cadence_stage.min(MAX_CADENCE_STAGE),
            payload: Vec::new(),
        }
    }

    /// Construct a zero-payload unavailable/paused signal frame.
    pub fn unavailable_signal(
        surface: ControlMediaSurface,
        seq: u32,
        timestamp_delta_ms: u32,
        cadence_stage: u8,
    ) -> Self {
        Self {
            version: CONTROL_MEDIA_PROTOCOL_VERSION,
            surface,
            codec: ControlMediaCodec::Signal,
            flags: 0,
            seq,
            width: 0,
            height: 0,
            timestamp_delta_ms,
            cadence_stage: cadence_stage.min(MAX_CADENCE_STAGE),
            payload: Vec::new(),
        }
    }

    pub const fn is_private_wipe(&self) -> bool {
        (self.flags & FLAG_PRIVATE_WIPE) != 0
    }

    pub const fn is_media_pixels(&self) -> bool {
        !matches!(self.codec, ControlMediaCodec::Signal) && !self.is_private_wipe()
    }

    pub fn validate(&self) -> Result<(), EnvelopeError> {
        if self.version != CONTROL_MEDIA_PROTOCOL_VERSION {
            return Err(EnvelopeError::UnsupportedVersion {
                version: self.version,
            });
        }
        if (self.flags & !VALID_FLAGS_MASK) != 0 {
            return Err(EnvelopeError::InvalidFlags { flags: self.flags });
        }
        if self.cadence_stage > MAX_CADENCE_STAGE {
            return Err(EnvelopeError::InvalidCadenceStage {
                stage: self.cadence_stage,
            });
        }
        if self.payload.len() > MAX_BINARY_MEDIA_PAYLOAD_BYTES {
            return Err(EnvelopeError::PayloadTooLarge {
                len: self.payload.len(),
            });
        }
        if self.is_private_wipe() {
            if !self.payload.is_empty() {
                return Err(EnvelopeError::PrivateWipeWithPayload {
                    len: self.payload.len(),
                });
            }
            return Ok(());
        }
        match self.codec {
            ControlMediaCodec::Signal => {
                if !self.payload.is_empty() {
                    return Err(EnvelopeError::SignalWithPayload {
                        len: self.payload.len(),
                    });
                }
            }
            ControlMediaCodec::Jpeg | ControlMediaCodec::Png | ControlMediaCodec::Webp => {
                if self.payload.is_empty() {
                    return Err(EnvelopeError::MediaWithoutPayload);
                }
                if self.width == 0
                    || self.height == 0
                    || self.width > MAX_BINARY_MEDIA_DIMENSION
                    || self.height > MAX_BINARY_MEDIA_DIMENSION
                {
                    return Err(EnvelopeError::InvalidDimensions {
                        width: self.width,
                        height: self.height,
                    });
                }
            }
        }
        Ok(())
    }

    /// Encode this envelope into a single contiguous binary WebSocket payload.
    pub fn encode(&self) -> Result<Vec<u8>, EnvelopeError> {
        self.validate()?;
        let mut out = Vec::with_capacity(CONTROL_MEDIA_HEADER_BYTES + self.payload.len());
        out.push(self.version);
        out.push(self.surface.as_u8());
        out.push(self.codec.as_u8());
        out.push(self.flags);
        out.extend_from_slice(&self.seq.to_be_bytes());
        out.extend_from_slice(&self.width.to_be_bytes());
        out.extend_from_slice(&self.height.to_be_bytes());
        out.extend_from_slice(&self.timestamp_delta_ms.to_be_bytes());
        out.push(self.cadence_stage);
        debug_assert_eq!(out.len(), CONTROL_MEDIA_HEADER_BYTES);
        out.extend_from_slice(&self.payload);
        Ok(out)
    }

    /// Decode and strictly validate a binary WebSocket payload.
    pub fn decode(bytes: &[u8]) -> Result<Self, EnvelopeError> {
        if bytes.len() < CONTROL_MEDIA_HEADER_BYTES {
            return Err(EnvelopeError::TooShort { len: bytes.len() });
        }
        let version = bytes[0];
        if version != CONTROL_MEDIA_PROTOCOL_VERSION {
            return Err(EnvelopeError::UnsupportedVersion { version });
        }
        let surface = ControlMediaSurface::from_u8(bytes[1])
            .ok_or(EnvelopeError::UnknownSurface { raw: bytes[1] })?;
        let codec = ControlMediaCodec::from_u8(bytes[2])
            .ok_or(EnvelopeError::UnknownCodec { raw: bytes[2] })?;
        let flags = bytes[3];
        let seq = u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
        let width = u16::from_be_bytes([bytes[8], bytes[9]]);
        let height = u16::from_be_bytes([bytes[10], bytes[11]]);
        let timestamp_delta_ms = u32::from_be_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
        let cadence_stage = bytes[16];
        let payload = bytes[CONTROL_MEDIA_HEADER_BYTES..].to_vec();
        let env = Self {
            version,
            surface,
            codec,
            flags,
            seq,
            width,
            height,
            timestamp_delta_ms,
            cadence_stage,
            payload,
        };
        env.validate()?;
        Ok(env)
    }
}
