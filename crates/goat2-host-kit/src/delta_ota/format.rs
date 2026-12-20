//! Compact, self-describing `G2DT` binary delta wire format and canonical LEB128 varints.

use super::DeltaError;
use std::io::Read;

/// 4-byte magic prefix identifying a GOAT 2 binary delta stream.
pub const DELTA_MAGIC: [u8; 4] = *b"G2DT";
/// Current supported binary delta format version.
pub const DELTA_FORMAT_VERSION: u16 = 1;
/// Fixed byte length of an encoded [`DeltaHeader`] (little-endian).
pub const DELTA_HEADER_LEN: usize = 104;

/// Copy `len` bytes from `base[base_offset..base_offset + len]`.
pub const OP_COPY: u8 = 0x01;
/// Insert `len` literal bytes from the op stream.
pub const OP_INSERT: u8 = 0x02;
/// Add `len` residual bytes modulo 256 to `base[base_offset..base_offset + len]`.
pub const OP_ADD: u8 = 0x03;

/// Compression algorithm wrapping the encoded delta op stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum CompressionKind {
    /// Raw uncompressed op stream.
    None = 0,
    /// RFC 1950 zlib-framed DEFLATE stream (pure-Rust `flate2` backend).
    Zlib = 1,
}

impl CompressionKind {
    pub fn from_u8(raw: u8) -> Result<Self, DeltaError> {
        match raw {
            0 => Ok(Self::None),
            1 => Ok(Self::Zlib),
            other => Err(DeltaError::CorruptPatch(format!(
                "unsupported delta compression kind: {other}"
            ))),
        }
    }

    pub fn as_u8(self) -> u8 {
        self as u8
    }
}

/// Fixed 104-byte little-endian header at the start of every `G2DT` patch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeltaHeader {
    pub format_version: u16,
    pub compression: CompressionKind,
    pub flags: u8,
    pub base_sha256: [u8; 32],
    pub base_size: u64,
    pub target_sha256: [u8; 32],
    pub target_size: u64,
    pub op_count: u64,
    pub payload_len: u64,
}

impl DeltaHeader {
    /// Serializes this header into its fixed 104-byte little-endian wire layout.
    pub fn encode(&self) -> [u8; DELTA_HEADER_LEN] {
        let mut out = [0u8; DELTA_HEADER_LEN];
        out[0..4].copy_from_slice(&DELTA_MAGIC);
        out[4..6].copy_from_slice(&self.format_version.to_le_bytes());
        out[6] = self.compression.as_u8();
        out[7] = self.flags;
        out[8..40].copy_from_slice(&self.base_sha256);
        out[40..48].copy_from_slice(&self.base_size.to_le_bytes());
        out[48..80].copy_from_slice(&self.target_sha256);
        out[80..88].copy_from_slice(&self.target_size.to_le_bytes());
        out[88..96].copy_from_slice(&self.op_count.to_le_bytes());
        out[96..104].copy_from_slice(&self.payload_len.to_le_bytes());
        out
    }

    /// Parses and validates a fixed 104-byte wire header.
    pub fn decode(bytes: &[u8; DELTA_HEADER_LEN]) -> Result<Self, DeltaError> {
        if bytes[0..4] != DELTA_MAGIC {
            return Err(DeltaError::CorruptPatch(
                "invalid delta header magic bytes".into(),
            ));
        }
        let format_version = read_le_u16(&bytes[4..6])?;
        if format_version != DELTA_FORMAT_VERSION {
            return Err(DeltaError::UnsupportedVersion(format_version));
        }
        let compression = CompressionKind::from_u8(bytes[6])?;
        let flags = bytes[7];
        if flags != 0 {
            return Err(DeltaError::CorruptPatch(format!(
                "unsupported non-zero delta header flags: {flags:#x}"
            )));
        }
        let base_sha256 = read_fixed_32(&bytes[8..40])?;
        let base_size = read_le_u64(&bytes[40..48])?;
        let target_sha256 = read_fixed_32(&bytes[48..80])?;
        let target_size = read_le_u64(&bytes[80..88])?;
        let op_count = read_le_u64(&bytes[88..96])?;
        let payload_len = read_le_u64(&bytes[96..104])?;

        Ok(Self {
            format_version,
            compression,
            flags,
            base_sha256,
            base_size,
            target_sha256,
            target_size,
            op_count,
            payload_len,
        })
    }

    /// Reads and validates a [`DeltaHeader`] from a stream.
    pub fn read_from<R: Read>(reader: &mut R) -> Result<Self, DeltaError> {
        let mut buf = [0u8; DELTA_HEADER_LEN];
        read_exact_or_corrupt(reader, &mut buf, "truncated delta header")?;
        Self::decode(&buf)
    }
}

/// Encodes `value` as a canonical unsigned LEB128 varint (1 to 10 bytes).
pub fn encode_varint_u64(mut value: u64, out: &mut Vec<u8>) {
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        if value == 0 {
            out.push(byte);
            break;
        }
        out.push(byte | 0x80);
    }
}

/// Decodes a canonical unsigned LEB128 `u64` varint, rejecting truncation, overflow, and
/// non-canonical overlong encodings.
pub fn read_varint_u64<R: Read>(reader: &mut R) -> Result<u64, DeltaError> {
    let mut value: u64 = 0;
    for i in 0..10u32 {
        let mut byte = [0u8; 1];
        read_exact_or_corrupt(reader, &mut byte, "truncated varint in delta op stream")?;
        let b = byte[0];
        if i == 9 {
            // 10th byte contributes only bit 63: must terminate with value 0x01.
            // 0x00 is overlong; >= 0x02 or continuation bit overflows u64.
            if b != 0x01 {
                return Err(DeltaError::CorruptPatch(
                    "non-canonical or overflowing u64 varint".into(),
                ));
            }
            return Ok(value | (1u64 << 63));
        }
        let chunk = u64::from(b & 0x7f);
        if (b & 0x80) == 0 {
            if i > 0 && b == 0 {
                return Err(DeltaError::CorruptPatch(
                    "non-canonical overlong varint encoding".into(),
                ));
            }
            return Ok(value | (chunk << (7 * i)));
        }
        value |= chunk << (7 * i);
    }
    Err(DeltaError::CorruptPatch("varint exceeded 10 bytes".into()))
}

pub(crate) fn read_exact_or_corrupt<R: Read>(
    reader: &mut R,
    mut buf: &mut [u8],
    eof_msg: &str,
) -> Result<(), DeltaError> {
    while !buf.is_empty() {
        match reader.read(buf) {
            Ok(0) => return Err(DeltaError::CorruptPatch(eof_msg.into())),
            Ok(n) => buf = &mut buf[n..],
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(classify_stream_io_error(err)),
        }
    }
    Ok(())
}

pub(crate) fn classify_stream_io_error(err: std::io::Error) -> DeltaError {
    match err.kind() {
        std::io::ErrorKind::InvalidData
        | std::io::ErrorKind::InvalidInput
        | std::io::ErrorKind::UnexpectedEof => DeltaError::CorruptPatch(err.to_string()),
        std::io::ErrorKind::Other if err.to_string().contains("decompressed limit exceeded") => {
            DeltaError::LimitExceeded(err.to_string())
        }
        _ => DeltaError::Io(err),
    }
}

fn read_le_u16(slice: &[u8]) -> Result<u16, DeltaError> {
    let arr: [u8; 2] = slice
        .try_into()
        .map_err(|_| DeltaError::CorruptPatch("short u16 header field".into()))?;
    Ok(u16::from_le_bytes(arr))
}

fn read_le_u64(slice: &[u8]) -> Result<u64, DeltaError> {
    let arr: [u8; 8] = slice
        .try_into()
        .map_err(|_| DeltaError::CorruptPatch("short u64 header field".into()))?;
    Ok(u64::from_le_bytes(arr))
}

fn read_fixed_32(slice: &[u8]) -> Result<[u8; 32], DeltaError> {
    slice
        .try_into()
        .map_err(|_| DeltaError::CorruptPatch("short 32-byte header field".into()))
}
