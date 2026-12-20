use std::io::{Read, Seek};

use super::*;

// ============================================================================
// WebM / Matroska (EBML) bounded parser
// ============================================================================

const EBML_ID_HEADER: u32 = 0x1A45_DFA3;
const EBML_ID_SEGMENT: u32 = 0x1853_8067;
const EBML_ID_INFO: u32 = 0x1549_A966;
const EBML_ID_TIMESTAMP_SCALE: u32 = 0x002A_D7B1;
const EBML_ID_DURATION: u32 = 0x0000_4489;
const EBML_ID_TRACKS: u32 = 0x1654_AE6B;
const EBML_ID_TRACK_ENTRY: u32 = 0x0000_00AE;
const EBML_ID_TRACK_TYPE: u32 = 0x0000_0083;
const EBML_ID_VIDEO: u32 = 0x0000_00E0;
const EBML_ID_PIXEL_WIDTH: u32 = 0x0000_00B0;
const EBML_ID_PIXEL_HEIGHT: u32 = 0x0000_00BA;
const EBML_ID_CLUSTER: u32 = 0x1F43_B675;
const EBML_ID_SEEK_HEAD: u32 = 0x114D_9B74;
const EBML_ID_CUES: u32 = 0x1C53_BB6B;
const EBML_ID_TAGS: u32 = 0x1254_C367;
const EBML_ID_ATTACHMENTS: u32 = 0x1941_A469;
const EBML_ID_CHAPTERS: u32 = 0x1043_A770;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EbmlSize {
    Known(u64),
    Unknown,
}

#[derive(Debug, Clone, Copy)]
struct EbmlElement {
    start: u64,
    id: u32,
    payload_start: u64,
    size: EbmlSize,
}

struct EbmlBudget {
    elements_left: usize,
}

impl EbmlBudget {
    fn new() -> Self {
        Self {
            elements_left: MAX_EBML_ELEMENTS,
        }
    }

    fn take_element(&mut self) -> bool {
        if self.elements_left == 0 {
            return false;
        }
        self.elements_left -= 1;
        true
    }
}

/// Reads an EBML Element ID (1..=4 bytes, retaining the VINT marker bit).
fn read_ebml_id<R: Read + Seek>(reader: &mut BoundedReader<'_, R>) -> Option<u32> {
    let b0 = reader.read_u8()?;
    if b0 == 0 {
        return None;
    }
    let width = b0.leading_zeros() as usize + 1;
    if !(1..=4).contains(&width) {
        return None;
    }
    let mut id = u32::from(b0);
    for _ in 1..width {
        let next = reader.read_u8()?;
        id = (id << 8) | u32::from(next);
    }
    Some(id)
}

/// Reads an EBML VINT data size (1..=8 bytes), detecting the all-ones unknown-size sentinel.
fn read_ebml_size<R: Read + Seek>(reader: &mut BoundedReader<'_, R>) -> Option<EbmlSize> {
    let b0 = reader.read_u8()?;
    if b0 == 0 {
        return None;
    }
    let width = b0.leading_zeros() as usize + 1;
    if !(1..=8).contains(&width) {
        return None;
    }
    let mask = if width == 8 { 0u8 } else { 0xFFu8 >> width };
    let mut val = u64::from(b0 & mask);
    for _ in 1..width {
        let next = reader.read_u8()?;
        val = (val << 8) | u64::from(next);
    }
    let unknown_sentinel = (1u64 << (7 * width)) - 1;
    if val == unknown_sentinel {
        Some(EbmlSize::Unknown)
    } else {
        Some(EbmlSize::Known(val))
    }
}

fn read_ebml_element<R: Read + Seek>(
    reader: &mut BoundedReader<'_, R>,
    parent_end: u64,
    budget: &mut EbmlBudget,
) -> Option<EbmlElement> {
    if !budget.take_element() || reader.pos >= parent_end {
        return None;
    }
    let start = reader.pos;
    let id = read_ebml_id(reader)?;
    let size = read_ebml_size(reader)?;
    let payload_start = reader.pos;
    if payload_start > parent_end {
        return None;
    }
    if let EbmlSize::Known(sz) = size {
        let end = payload_start.checked_add(sz)?;
        if end > parent_end {
            return None;
        }
    }
    Some(EbmlElement {
        start,
        id,
        payload_start,
        size,
    })
}

fn read_ebml_uint<R: Read + Seek>(
    reader: &mut BoundedReader<'_, R>,
    size: EbmlSize,
) -> Option<u64> {
    let EbmlSize::Known(sz) = size else {
        return None;
    };
    if sz == 0 || sz > 8 {
        return None;
    }
    let mut buf = [0u8; 8];
    let len = sz as usize;
    reader.read_exact(&mut buf[8 - len..8])?;
    Some(u64::from_be_bytes(buf))
}

fn read_ebml_float<R: Read + Seek>(
    reader: &mut BoundedReader<'_, R>,
    size: EbmlSize,
) -> Option<f64> {
    let EbmlSize::Known(sz) = size else {
        return None;
    };
    match sz {
        4 => {
            let mut buf = [0u8; 4];
            reader.read_exact(&mut buf)?;
            Some(f64::from(f32::from_be_bytes(buf)))
        }
        8 => {
            let mut buf = [0u8; 8];
            reader.read_exact(&mut buf)?;
            Some(f64::from_be_bytes(buf))
        }
        _ => None,
    }
}

fn is_segment_level_id(id: u32) -> bool {
    matches!(
        id,
        EBML_ID_HEADER
            | EBML_ID_SEGMENT
            | EBML_ID_INFO
            | EBML_ID_TRACKS
            | EBML_ID_CLUSTER
            | EBML_ID_SEEK_HEAD
            | EBML_ID_CUES
            | EBML_ID_TAGS
            | EBML_ID_ATTACHMENTS
            | EBML_ID_CHAPTERS
    )
}

pub(super) fn parse_ebml<R: Read + Seek>(
    reader: &mut BoundedReader<'_, R>,
) -> Option<VideoMetadata> {
    let mut budget = EbmlBudget::new();
    let file_end = reader.file_len;

    // 1. Validate and skip top-level EBML header element.
    let header = read_ebml_element(reader, file_end, &mut budget)?;
    if header.id != EBML_ID_HEADER {
        return None;
    }
    let EbmlSize::Known(hdr_size) = header.size else {
        return None;
    };
    let mut pos = header.payload_start.checked_add(hdr_size)?;
    if pos > file_end {
        return None;
    }

    // 2. Locate the first Segment element.
    while pos < file_end {
        reader.seek_to(pos)?;
        let Some(el) = read_ebml_element(reader, file_end, &mut budget) else {
            break;
        };
        if el.id == EBML_ID_SEGMENT {
            let seg_end = match el.size {
                EbmlSize::Known(sz) => el.payload_start.checked_add(sz)?.min(file_end),
                EbmlSize::Unknown => file_end,
            };
            return parse_ebml_segment(reader, el.payload_start, seg_end, 1, &mut budget);
        }
        match el.size {
            EbmlSize::Known(sz) => {
                let next = el.payload_start.checked_add(sz)?;
                if next <= el.start {
                    break;
                }
                pos = next;
            }
            EbmlSize::Unknown => break,
        }
    }
    None
}

fn parse_ebml_segment<R: Read + Seek>(
    reader: &mut BoundedReader<'_, R>,
    start: u64,
    end: u64,
    depth: usize,
    budget: &mut EbmlBudget,
) -> Option<VideoMetadata> {
    if depth >= MAX_EBML_DEPTH {
        return None;
    }
    let mut duration_ms: Option<u64> = None;
    let mut video_dims: Option<(u32, u32)> = None;
    let mut skipped_clusters = 0usize;
    let mut pos = start;

    while pos < end {
        reader.seek_to(pos)?;
        let Some(el) = read_ebml_element(reader, end, budget) else {
            break;
        };
        match el.id {
            EBML_ID_INFO => {
                let (info_end, known) = match el.size {
                    EbmlSize::Known(sz) => (el.payload_start.checked_add(sz)?, true),
                    EbmlSize::Unknown => (end, false),
                };
                let (dur, landed) =
                    parse_ebml_info(reader, el.payload_start, info_end, known, depth + 1, budget);
                if duration_ms.is_none() {
                    duration_ms = dur;
                }
                pos = if known { info_end } else { landed };
            }
            EBML_ID_TRACKS => {
                let (tracks_end, known) = match el.size {
                    EbmlSize::Known(sz) => (el.payload_start.checked_add(sz)?, true),
                    EbmlSize::Unknown => (end, false),
                };
                let (dims, landed) = parse_ebml_tracks(
                    reader,
                    el.payload_start,
                    tracks_end,
                    known,
                    depth + 1,
                    budget,
                );
                if video_dims.is_none() {
                    video_dims = dims;
                }
                pos = if known { tracks_end } else { landed };
            }
            EBML_ID_CLUSTER => {
                if duration_ms.is_some() && video_dims.is_some() {
                    break;
                }
                skipped_clusters += 1;
                if skipped_clusters > MAX_EBML_SKIPPED_CLUSTERS {
                    break;
                }
                match el.size {
                    EbmlSize::Known(sz) => {
                        let next = el.payload_start.checked_add(sz)?;
                        if next <= el.start {
                            break;
                        }
                        pos = next;
                    }
                    EbmlSize::Unknown => break,
                }
            }
            _ => match el.size {
                EbmlSize::Known(sz) => {
                    let next = el.payload_start.checked_add(sz)?;
                    if next <= el.start {
                        break;
                    }
                    pos = next;
                }
                EbmlSize::Unknown => break,
            },
        }
        if duration_ms.is_some() && video_dims.is_some() {
            break;
        }
    }

    VideoMetadata::from_parts(duration_ms, video_dims)
}

fn parse_ebml_info<R: Read + Seek>(
    reader: &mut BoundedReader<'_, R>,
    start: u64,
    end: u64,
    known_size: bool,
    depth: usize,
    budget: &mut EbmlBudget,
) -> (Option<u64>, u64) {
    if depth >= MAX_EBML_DEPTH {
        return (None, end);
    }
    let mut timestamp_scale: u64 = DEFAULT_EBML_TIMESTAMP_SCALE_NS;
    let mut raw_duration: Option<f64> = None;
    let mut pos = start;

    while pos < end {
        if reader.seek_to(pos).is_none() {
            break;
        }
        let Some(el) = read_ebml_element(reader, end, budget) else {
            break;
        };
        if !known_size && is_segment_level_id(el.id) {
            return (ebml_duration_ms(raw_duration, timestamp_scale), el.start);
        }
        match el.id {
            EBML_ID_TIMESTAMP_SCALE => {
                if let Some(scale) = read_ebml_uint(reader, el.size)
                    && scale > 0
                {
                    timestamp_scale = scale;
                }
            }
            EBML_ID_DURATION => {
                if let Some(d) = read_ebml_float(reader, el.size) {
                    raw_duration = Some(d);
                }
            }
            _ => {}
        }
        match el.size {
            EbmlSize::Known(sz) => match el.payload_start.checked_add(sz) {
                Some(next) if next > el.start => pos = next,
                _ => break,
            },
            EbmlSize::Unknown => break,
        }
    }

    (ebml_duration_ms(raw_duration, timestamp_scale), pos)
}

fn ebml_duration_ms(raw_duration: Option<f64>, timestamp_scale_ns: u64) -> Option<u64> {
    let raw = raw_duration?;
    if !raw.is_finite() || raw <= 0.0 || timestamp_scale_ns == 0 {
        return None;
    }
    let ms = (raw * (timestamp_scale_ns as f64) / 1_000_000.0).round();
    if !ms.is_finite() || ms < 1.0 || ms > MAX_VIDEO_DURATION_MS as f64 {
        return None;
    }
    Some(ms as u64)
}

fn parse_ebml_tracks<R: Read + Seek>(
    reader: &mut BoundedReader<'_, R>,
    start: u64,
    end: u64,
    known_size: bool,
    depth: usize,
    budget: &mut EbmlBudget,
) -> (Option<(u32, u32)>, u64) {
    if depth >= MAX_EBML_DEPTH {
        return (None, end);
    }
    let mut video_dims: Option<(u32, u32)> = None;
    let mut pos = start;

    while pos < end {
        if reader.seek_to(pos).is_none() {
            break;
        }
        let Some(el) = read_ebml_element(reader, end, budget) else {
            break;
        };
        if !known_size && is_segment_level_id(el.id) {
            return (video_dims, el.start);
        }
        if el.id == EBML_ID_TRACK_ENTRY {
            let (entry_end, entry_known) = match el.size {
                EbmlSize::Known(sz) => match el.payload_start.checked_add(sz) {
                    Some(e) => (e, true),
                    None => break,
                },
                EbmlSize::Unknown => (end, false),
            };
            let (dims, landed) = parse_ebml_track_entry(
                reader,
                el.payload_start,
                entry_end,
                entry_known,
                depth + 1,
                budget,
            );
            if video_dims.is_none() {
                video_dims = dims;
            }
            if video_dims.is_some() {
                return (video_dims, if known_size { end } else { landed });
            }
            pos = if entry_known { entry_end } else { landed };
            continue;
        }
        match el.size {
            EbmlSize::Known(sz) => match el.payload_start.checked_add(sz) {
                Some(next) if next > el.start => pos = next,
                _ => break,
            },
            EbmlSize::Unknown => break,
        }
    }

    (video_dims, pos)
}

fn parse_ebml_track_entry<R: Read + Seek>(
    reader: &mut BoundedReader<'_, R>,
    start: u64,
    end: u64,
    known_size: bool,
    depth: usize,
    budget: &mut EbmlBudget,
) -> (Option<(u32, u32)>, u64) {
    if depth >= MAX_EBML_DEPTH {
        return (None, end);
    }
    let mut track_type: Option<u64> = None;
    let mut video_dims: Option<(u32, u32)> = None;
    let mut pos = start;

    while pos < end {
        if reader.seek_to(pos).is_none() {
            break;
        }
        let Some(el) = read_ebml_element(reader, end, budget) else {
            break;
        };
        if !known_size && (el.id == EBML_ID_TRACK_ENTRY || is_segment_level_id(el.id)) {
            let dims = (track_type == Some(1)).then_some(video_dims).flatten();
            return (dims, el.start);
        }
        match el.id {
            EBML_ID_TRACK_TYPE => {
                track_type = read_ebml_uint(reader, el.size);
            }
            EBML_ID_VIDEO => {
                if let EbmlSize::Known(sz) = el.size
                    && let Some(video_end) = el.payload_start.checked_add(sz)
                {
                    video_dims =
                        parse_ebml_video(reader, el.payload_start, video_end, depth + 1, budget);
                }
            }
            _ => {}
        }
        match el.size {
            EbmlSize::Known(sz) => match el.payload_start.checked_add(sz) {
                Some(next) if next > el.start => pos = next,
                _ => break,
            },
            EbmlSize::Unknown => break,
        }
    }

    let dims = (track_type == Some(1)).then_some(video_dims).flatten();
    (dims, pos)
}

fn parse_ebml_video<R: Read + Seek>(
    reader: &mut BoundedReader<'_, R>,
    start: u64,
    end: u64,
    depth: usize,
    budget: &mut EbmlBudget,
) -> Option<(u32, u32)> {
    if depth >= MAX_EBML_DEPTH {
        return None;
    }
    let mut width: Option<u32> = None;
    let mut height: Option<u32> = None;
    let mut pos = start;

    while pos < end {
        reader.seek_to(pos)?;
        let Some(el) = read_ebml_element(reader, end, budget) else {
            break;
        };
        match el.id {
            EBML_ID_PIXEL_WIDTH => {
                if let Some(w) = read_ebml_uint(reader, el.size).and_then(|v| u32::try_from(v).ok())
                    && valid_dimension(w)
                {
                    width = Some(w);
                }
            }
            EBML_ID_PIXEL_HEIGHT => {
                if let Some(h) = read_ebml_uint(reader, el.size).and_then(|v| u32::try_from(v).ok())
                    && valid_dimension(h)
                {
                    height = Some(h);
                }
            }
            _ => {}
        }
        match el.size {
            EbmlSize::Known(sz) => {
                let next = el.payload_start.checked_add(sz)?;
                if next <= el.start {
                    break;
                }
                pos = next;
            }
            EbmlSize::Unknown => break,
        }
    }

    match (width, height) {
        (Some(w), Some(h)) => Some((w, h)),
        _ => None,
    }
}
