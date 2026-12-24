//! The 8-byte `Z1` header of a compressed WebSocket frame and the limits around decoding it.
//!
//! | bytes | field |
//! |---|---|
//! | 0..2 | magic `Z1` |
//! | 2 | tag: 0 identity, 1 zstd, 2 zstd with the pinned dictionary |
//! | 3 | reserved, zero |
//! | 4..8 | decoded length, big-endian `u32` |
//!
//! Compression itself stays with the caller. [DecodeBudget] tells it when to stop, so a small frame cannot grow past the size
//! it declared.

pub const MAGIC: [u8; 2] = *b"Z1";
pub const HEADER_LEN: usize = 8;
/// The largest decoded frame.
pub const FRAME_CAP: usize = 8 * 1024 * 1024;
/// Shorter frames are not worth compressing without the dictionary.
pub const MIN_BYTES_RAW: usize = 512;
/// The same with the dictionary.
pub const MIN_BYTES_DICT: usize = 64;

/// What both sides agreed on for a connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Off,
    Raw,
    Dict,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tag {
    Identity,
    ZstdRaw,
    ZstdDict,
}

impl Tag {
    pub const fn byte(self) -> u8 {
        match self {
            Self::Identity => 0,
            Self::ZstdRaw => 1,
            Self::ZstdDict => 2,
        }
    }

    pub const fn from_byte(byte: u8) -> Option<Self> {
        match byte {
            0 => Some(Self::Identity),
            1 => Some(Self::ZstdRaw),
            2 => Some(Self::ZstdDict),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    pub tag: Tag,
    pub decoded_len: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodeError {
    Truncated,
    InvalidHeader,
    NotNegotiated,
    TooLarge,
    /// The payload is corrupt or does not decode to the declared size.
    BadCompression,
}

pub fn encode_header(tag: Tag, decoded_len: usize) -> Result<[u8; HEADER_LEN], DecodeError> {
    if decoded_len > FRAME_CAP {
        return Err(DecodeError::TooLarge);
    }
    let len = u32::try_from(decoded_len).map_err(|_| DecodeError::TooLarge)?;
    let [m0, m1] = MAGIC;
    let [a, b, c, d] = len.to_be_bytes();
    Ok([m0, m1, tag.byte(), 0, a, b, c, d])
}

/// Splits a frame into its checked header and payload. `max_decoded` can only lower [FRAME_CAP].
pub fn parse_header(
    bytes: &[u8],
    mode: Mode,
    max_decoded: usize,
) -> Result<(Header, &[u8]), DecodeError> {
    let [m0, m1, tag, flags, a, b, c, d, payload @ ..] = bytes else {
        return Err(if mode == Mode::Off && bytes.starts_with(&MAGIC) {
            DecodeError::NotNegotiated
        } else {
            DecodeError::Truncated
        });
    };
    if [*m0, *m1] != MAGIC {
        return Err(DecodeError::InvalidHeader);
    }
    if mode == Mode::Off {
        return Err(DecodeError::NotNegotiated);
    }
    let tag = match Tag::from_byte(*tag) {
        Some(tag) if *flags == 0 => tag,
        _ => return Err(DecodeError::InvalidHeader),
    };
    if tag == Tag::ZstdDict && mode == Mode::Raw {
        return Err(DecodeError::NotNegotiated);
    }
    let decoded_len =
        usize::try_from(u32::from_be_bytes([*a, *b, *c, *d])).map_err(|_| DecodeError::TooLarge)?;
    if decoded_len > max_decoded.min(FRAME_CAP) {
        return Err(DecodeError::TooLarge);
    }
    if tag == Tag::Identity && payload.len() != decoded_len {
        return Err(DecodeError::InvalidHeader);
    }
    Ok((Header { tag, decoded_len }, payload))
}

/// Counts decoded bytes against the size a header declared. The first refusal is final.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodeBudget {
    declared: usize,
    produced: usize,
    failed: bool,
}

impl DecodeBudget {
    pub const fn new(declared: usize) -> Self {
        Self {
            declared,
            produced: 0,
            failed: false,
        }
    }

    /// The most bytes to read from the decoder: one more than declared shows that a frame is too long.
    pub const fn read_limit(&self) -> usize {
        self.declared.saturating_add(1)
    }

    /// The decoder produced `n` more bytes.
    pub const fn accept(&mut self, n: usize) -> Result<(), DecodeError> {
        if self.failed || n > self.declared.saturating_sub(self.produced) {
            self.failed = true;
            return Err(DecodeError::BadCompression);
        }
        self.produced = self.produced.saturating_add(n);
        Ok(())
    }

    /// The decoder is done. The output must have exactly the declared size.
    pub const fn finish(&mut self) -> Result<(), DecodeError> {
        if self.failed || self.produced != self.declared {
            self.failed = true;
            return Err(DecodeError::BadCompression);
        }
        Ok(())
    }

    /// Whether a chunk or the end was refused.
    pub const fn failed(&self) -> bool {
        self.failed
    }

    pub const fn produced(&self) -> usize {
        self.produced
    }
}

/// The tag to send a frame of `raw_len` bytes with, or None to send it as plain text. `compressible` is the caller's
/// check that the frame may be compressed at all (it holds no secret).
pub const fn outbound_tag(
    mode: Mode,
    compressible: bool,
    raw_len: usize,
    packed_len: usize,
) -> Option<Tag> {
    let (tag, min) = match mode {
        Mode::Off => return None,
        Mode::Raw => (Tag::ZstdRaw, MIN_BYTES_RAW),
        Mode::Dict => (Tag::ZstdDict, MIN_BYTES_DICT),
    };
    let smaller = packed_len.saturating_add(HEADER_LEN) < raw_len;
    if compressible && raw_len >= min && raw_len <= FRAME_CAP && smaller {
        Some(tag)
    } else {
        None
    }
}

#[cfg(kani)]
#[path = "proofs/ws_z1_codec.rs"]
mod proofs;
