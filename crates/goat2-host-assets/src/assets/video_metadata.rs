//! Bounded, zero-dependency header-only video metadata parser (MP4 / MOV ISO BMFF and
//! WebM / Matroska EBML) for thread video attachments (Discussion #3940).
//!
//! Security & resource invariants:
//! - Never reads `mdat` or `Cluster` media payloads; seeks past non-container boxes/elements.
//! - Hard total bytes-read cap ([MAX_VIDEO_HEADER_READ_BYTES]), box/element visit caps, and
//!   nesting depth caps prevent CPU/memory amplification on adversarial or malformed files.
//! - Zero panics (`unwrap`/`expect` forbidden); all malformed, truncated, or unsupported inputs
//!   return `None`.

mod ebml;
mod iso_bmff;
#[cfg(test)]
mod tests;

use std::io::{Cursor, Read, Seek, SeekFrom};

/// Hard upper bound on total header bytes read while inspecting one video file.
pub const MAX_VIDEO_HEADER_READ_BYTES: usize = 512 * 1024;
/// Maximum number of ISO BMFF boxes visited across the whole file.
const MAX_ISO_BOXES: usize = 512;
/// Maximum ISO BMFF container nesting depth.
const MAX_ISO_DEPTH: usize = 8;
/// Maximum bytes read from any single ISO BMFF leaf box (`mvhd`, `tkhd`, `hdlr`, `stsd`, `mehd`).
const MAX_ISO_LEAF_BYTES: usize = 16 * 1024;
/// Maximum number of EBML elements visited across the whole file.
const MAX_EBML_ELEMENTS: usize = 1024;
/// Maximum EBML container nesting depth.
const MAX_EBML_DEPTH: usize = 8;
/// Maximum number of EBML `Cluster` elements to skip before stopping.
const MAX_EBML_SKIPPED_CLUSTERS: usize = 4;
/// Reject bogus zero or absurd pixel dimensions from corrupt headers (matches `dimensions.rs`).
const MAX_VIDEO_DIMENSION: u32 = 65_535;
/// Reject bogus corrupt durations beyond 100 years (well within JS `MAX_SAFE_INTEGER`).
const MAX_VIDEO_DURATION_MS: u64 = 100 * 365 * 24 * 3600 * 1000;
/// Default Matroska / WebM `TimestampScale` in nanoseconds per tick (1 ms).
const DEFAULT_EBML_TIMESTAMP_SCALE_NS: u64 = 1_000_000;

/// Duration and natural display frame dimensions extracted from a video container header.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VideoMetadata {
    pub duration_ms: Option<u64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

impl VideoMetadata {
    fn from_parts(duration_ms: Option<u64>, dims: Option<(u32, u32)>) -> Option<Self> {
        let (width, height) = match dims {
            Some((w, h)) if valid_dimension(w) && valid_dimension(h) => (Some(w), Some(h)),
            _ => (None, None),
        };
        let duration_ms = duration_ms.filter(|&d| d > 0 && d <= MAX_VIDEO_DURATION_MS);
        if duration_ms.is_none() && width.is_none() {
            return None;
        }
        Some(Self {
            duration_ms,
            width,
            height,
        })
    }
}

fn valid_dimension(v: u32) -> bool {
    v > 0 && v <= MAX_VIDEO_DIMENSION
}

/// True when an attachment's declared MIME type or filename extension indicates an MP4/MOV/WebM/MKV
/// video container whose headers may carry duration and frame dimensions.
pub fn is_video_attachment_candidate(mime_type: &str, name: &str) -> bool {
    let base = mime_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if matches!(
        base.as_str(),
        "video/mp4" | "video/x-m4v" | "video/quicktime" | "video/webm" | "video/x-matroska"
    ) {
        return true;
    }
    let is_generic = matches!(
        base.as_str(),
        "" | "application/octet-stream" | "binary/octet-stream" | "application/unknown"
    );
    if !is_generic {
        return false;
    }
    let lower = name.trim().to_ascii_lowercase();
    matches!(
        lower.rsplit_once('.').map(|(_, ext)| ext),
        Some("mp4" | "m4v" | "mov" | "webm" | "mkv")
    )
}

/// True when the MIME type is empty or generic octet-stream (upload may still be a video container).
pub(crate) fn is_generic_mime(mime_type: &str) -> bool {
    let base = mime_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    matches!(
        base.as_str(),
        "" | "application/octet-stream" | "binary/octet-stream" | "application/unknown"
    )
}

/// Sniffs video duration and resolution from an already-opened file descriptor, reading at most
/// [MAX_VIDEO_HEADER_READ_BYTES] of header bytes (seeking past media payloads) and seeking back to
/// offset 0 afterwards.
pub fn sniff_video_metadata_from_file(file: &mut std::fs::File) -> Option<VideoMetadata> {
    let meta = sniff_video_metadata_from_reader(file);
    let _ = file.seek(SeekFrom::Start(0));
    meta
}

/// Sniffs video duration and resolution from any seekable byte stream within strict byte, depth,
/// and element caps.
pub fn sniff_video_metadata_from_reader<R: Read + Seek>(reader: &mut R) -> Option<VideoMetadata> {
    let mut bounded = BoundedReader::new(reader)?;
    if bounded.file_len < 8 {
        return None;
    }
    let mut probe = [0u8; 12];
    let probe_len = bounded.file_len.min(probe.len() as u64) as usize;
    bounded.read_exact(&mut probe[..probe_len])?;
    bounded.seek_to(0)?;

    if probe_len >= 4 && probe[0..4] == [0x1A, 0x45, 0xDF, 0xA3] {
        return ebml::parse_ebml(&mut bounded);
    }
    if iso_bmff::looks_like_iso_bmff(&probe[..probe_len]) {
        return iso_bmff::parse_iso_bmff(&mut bounded);
    }
    None
}

/// Pure header-only video metadata sniffer over an in-memory byte slice.
pub fn sniff_video_metadata(bytes: &[u8]) -> Option<VideoMetadata> {
    let mut cursor = Cursor::new(bytes);
    sniff_video_metadata_from_reader(&mut cursor)
}

struct BoundedReader<'a, R: Read + Seek> {
    inner: &'a mut R,
    pos: u64,
    file_len: u64,
    bytes_read: usize,
}

impl<'a, R: Read + Seek> BoundedReader<'a, R> {
    fn new(inner: &'a mut R) -> Option<Self> {
        let file_len = inner.seek(SeekFrom::End(0)).ok()?;
        inner.seek(SeekFrom::Start(0)).ok()?;
        Some(Self {
            inner,
            pos: 0,
            file_len,
            bytes_read: 0,
        })
    }

    fn seek_to(&mut self, offset: u64) -> Option<()> {
        if offset > self.file_len {
            return None;
        }
        let landed = self.inner.seek(SeekFrom::Start(offset)).ok()?;
        if landed != offset {
            return None;
        }
        self.pos = offset;
        Some(())
    }

    fn read_exact(&mut self, mut buf: &mut [u8]) -> Option<()> {
        let new_total = self.bytes_read.checked_add(buf.len())?;
        if new_total > MAX_VIDEO_HEADER_READ_BYTES {
            return None;
        }
        let end = self.pos.checked_add(buf.len() as u64)?;
        if end > self.file_len {
            return None;
        }
        while !buf.is_empty() {
            match self.inner.read(buf) {
                Ok(0) => return None,
                Ok(n) => {
                    self.bytes_read = self.bytes_read.saturating_add(n);
                    self.pos = self.pos.saturating_add(n as u64);
                    let (_, rest) = buf.split_at_mut(n);
                    buf = rest;
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => return None,
            }
        }
        Some(())
    }

    fn read_u8(&mut self) -> Option<u8> {
        let mut b = [0u8; 1];
        self.read_exact(&mut b)?;
        Some(b[0])
    }

    fn read_vec(&mut self, len: usize) -> Option<Vec<u8>> {
        if len > MAX_ISO_LEAF_BYTES {
            return None;
        }
        let mut buf = vec![0u8; len];
        self.read_exact(&mut buf)?;
        Some(buf)
    }
}
