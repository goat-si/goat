use std::io::{Read, Seek};

use super::*;

// ============================================================================
// ISO BMFF (MP4 / MOV) bounded parser
// ============================================================================

pub(super) fn looks_like_iso_bmff(probe: &[u8]) -> bool {
    if probe.len() < 8 {
        return false;
    }
    let size = u32::from_be_bytes([probe[0], probe[1], probe[2], probe[3]]);
    if size != 0 && size != 1 && size < 8 {
        return false;
    }
    let fourcc = &probe[4..8];
    if fourcc == b"ftyp" {
        if probe.len() >= 12 {
            // Reject image-only ISO BMFF containers (HEIC/HEIF/AVIF).
            let brand = &probe[8..12];
            if matches!(
                brand,
                b"avif"
                    | b"avis"
                    | b"heic"
                    | b"heix"
                    | b"hevc"
                    | b"hevx"
                    | b"mif1"
                    | b"msf1"
                    | b"heif"
            ) {
                return false;
            }
        }
        return true;
    }
    matches!(
        fourcc,
        b"moov" | b"mdat" | b"wide" | b"free" | b"skip" | b"pnot" | b"uuid"
    )
}

#[derive(Debug, Clone, Copy)]
struct IsoBoxHeader {
    fourcc: [u8; 4],
    payload_start: u64,
    end: u64,
}

impl IsoBoxHeader {
    fn payload_len(self) -> u64 {
        self.end.saturating_sub(self.payload_start)
    }
}

struct IsoBudget {
    boxes_left: usize,
}

impl IsoBudget {
    fn new() -> Self {
        Self {
            boxes_left: MAX_ISO_BOXES,
        }
    }

    fn take_box(&mut self) -> bool {
        if self.boxes_left == 0 {
            return false;
        }
        self.boxes_left -= 1;
        true
    }
}

fn read_iso_box_header<R: Read + Seek>(
    reader: &mut BoundedReader<'_, R>,
    parent_end: u64,
    budget: &mut IsoBudget,
) -> Option<IsoBoxHeader> {
    if !budget.take_box() {
        return None;
    }
    let box_start = reader.pos;
    if box_start.checked_add(8)? > parent_end {
        return None;
    }
    let mut hdr = [0u8; 8];
    reader.read_exact(&mut hdr)?;
    let size32 = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
    let fourcc = [hdr[4], hdr[5], hdr[6], hdr[7]];
    let (payload_start, end) = match size32 {
        0 => (box_start.checked_add(8)?, parent_end),
        1 => {
            if box_start.checked_add(16)? > parent_end {
                return None;
            }
            let mut ext = [0u8; 8];
            reader.read_exact(&mut ext)?;
            let size64 = u64::from_be_bytes(ext);
            if size64 < 16 {
                return None;
            }
            let end = box_start.checked_add(size64)?;
            (box_start.checked_add(16)?, end)
        }
        2..=7 => return None,
        n => {
            let end = box_start.checked_add(u64::from(n))?;
            (box_start.checked_add(8)?, end)
        }
    };
    if end > parent_end || end <= box_start || payload_start > end {
        return None;
    }
    Some(IsoBoxHeader {
        fourcc,
        payload_start,
        end,
    })
}

fn ticks_to_ms(duration: u64, timescale: u32) -> Option<u64> {
    if duration == 0 || timescale == 0 {
        return None;
    }
    let ts = u128::from(timescale);
    let num = u128::from(duration)
        .checked_mul(1000)?
        .checked_add(ts / 2)?;
    let ms = num / ts;
    let ms = u64::try_from(ms).ok()?;
    (ms > 0 && ms <= MAX_VIDEO_DURATION_MS).then_some(ms)
}

pub(super) fn parse_iso_bmff<R: Read + Seek>(
    reader: &mut BoundedReader<'_, R>,
) -> Option<VideoMetadata> {
    let mut budget = IsoBudget::new();
    let file_end = reader.file_len;
    let mut pos = 0u64;

    while pos < file_end {
        reader.seek_to(pos)?;
        let Some(bx) = read_iso_box_header(reader, file_end, &mut budget) else {
            break;
        };
        if &bx.fourcc == b"ftyp" && bx.payload_len() >= 4 {
            let mut brand = [0u8; 4];
            if reader.read_exact(&mut brand).is_some()
                && matches!(
                    &brand,
                    b"avif"
                        | b"avis"
                        | b"heic"
                        | b"heix"
                        | b"hevc"
                        | b"hevx"
                        | b"mif1"
                        | b"msf1"
                        | b"heif"
                )
            {
                return None;
            }
        } else if &bx.fourcc == b"moov" {
            return parse_moov(reader, bx.payload_start, bx.end, 1, &mut budget);
        }
        // Seek straight past `mdat` and all other top-level boxes without reading payloads.
        pos = bx.end;
    }
    None
}

fn parse_moov<R: Read + Seek>(
    reader: &mut BoundedReader<'_, R>,
    start: u64,
    end: u64,
    depth: usize,
    budget: &mut IsoBudget,
) -> Option<VideoMetadata> {
    if depth >= MAX_ISO_DEPTH {
        return None;
    }
    let mut mvhd_timescale: Option<u32> = None;
    let mut mvhd_duration_ms: Option<u64> = None;
    let mut mehd_duration_ticks: Option<u64> = None;
    let mut fallback_mdhd_duration_ms: Option<u64> = None;
    let mut video_dims: Option<(u32, u32)> = None;

    let mut pos = start;
    while pos < end {
        reader.seek_to(pos)?;
        let Some(bx) = read_iso_box_header(reader, end, budget) else {
            break;
        };
        match &bx.fourcc {
            b"mvhd" => {
                if let Some((ts, dur_ms)) = parse_mvhd(reader, bx.payload_len()) {
                    mvhd_timescale = Some(ts);
                    mvhd_duration_ms = dur_ms;
                }
            }
            b"mvex" if mehd_duration_ticks.is_none() => {
                mehd_duration_ticks =
                    parse_mvex_mehd(reader, bx.payload_start, bx.end, depth + 1, budget);
            }
            b"trak"
                if video_dims.is_none()
                    || (mvhd_duration_ms.is_none() && fallback_mdhd_duration_ms.is_none()) =>
            {
                let track = parse_trak(reader, bx.payload_start, bx.end, depth + 1, budget);
                if track.is_video {
                    if video_dims.is_none() {
                        video_dims = track.resolved_dims();
                    }
                    if fallback_mdhd_duration_ms.is_none() {
                        fallback_mdhd_duration_ms = track.mdhd_duration_ms;
                    }
                }
            }
            _ => {}
        }
        if mvhd_duration_ms.is_some() && video_dims.is_some() {
            break;
        }
        pos = bx.end;
    }

    let duration_ms = mvhd_duration_ms
        .or_else(|| {
            let ticks = mehd_duration_ticks?;
            let ts = mvhd_timescale?;
            ticks_to_ms(ticks, ts)
        })
        .or(fallback_mdhd_duration_ms);

    VideoMetadata::from_parts(duration_ms, video_dims)
}

/// Parses `mvhd` or `mdhd` FullBox (both share the exact v0/v1 timescale+duration layout).
/// Returns `(timescale, Option<duration_ms>)`.
fn parse_mvhd<R: Read + Seek>(
    reader: &mut BoundedReader<'_, R>,
    payload_len: u64,
) -> Option<(u32, Option<u64>)> {
    let want = payload_len.min(32) as usize;
    if want < 20 {
        return None;
    }
    let buf = reader.read_vec(want)?;
    let version = buf[0];
    match version {
        0 => {
            let timescale = read_be_u32(&buf, 12)?;
            let duration = read_be_u32(&buf, 16)?;
            if timescale == 0 {
                return None;
            }
            let dur_ms = if duration == 0 || duration == u32::MAX {
                None
            } else {
                ticks_to_ms(u64::from(duration), timescale)
            };
            Some((timescale, dur_ms))
        }
        1 => {
            if buf.len() < 32 {
                return None;
            }
            let timescale = read_be_u32(&buf, 20)?;
            let duration = read_be_u64(&buf, 24)?;
            if timescale == 0 {
                return None;
            }
            let dur_ms = if duration == 0 || duration == u64::MAX {
                None
            } else {
                ticks_to_ms(duration, timescale)
            };
            Some((timescale, dur_ms))
        }
        _ => None,
    }
}

fn parse_mvex_mehd<R: Read + Seek>(
    reader: &mut BoundedReader<'_, R>,
    start: u64,
    end: u64,
    depth: usize,
    budget: &mut IsoBudget,
) -> Option<u64> {
    if depth >= MAX_ISO_DEPTH {
        return None;
    }
    let mut pos = start;
    while pos < end {
        reader.seek_to(pos)?;
        let Some(bx) = read_iso_box_header(reader, end, budget) else {
            break;
        };
        if &bx.fourcc == b"mehd" {
            let want = bx.payload_len().min(12) as usize;
            if want >= 8
                && let Some(buf) = reader.read_vec(want)
            {
                match buf[0] {
                    0 => {
                        let d = read_be_u32(&buf, 4)?;
                        if d > 0 && d != u32::MAX {
                            return Some(u64::from(d));
                        }
                    }
                    1 if buf.len() >= 12 => {
                        let d = read_be_u64(&buf, 4)?;
                        if d > 0 && d != u64::MAX {
                            return Some(d);
                        }
                    }
                    _ => {}
                }
            }
        }
        pos = bx.end;
    }
    None
}

#[derive(Default)]
struct TrackInfo {
    is_video: bool,
    tkhd_dims: Option<(u32, u32)>,
    stsd_dims: Option<(u32, u32)>,
    swaps_axes: bool,
    mdhd_duration_ms: Option<u64>,
}

impl TrackInfo {
    fn resolved_dims(&self) -> Option<(u32, u32)> {
        let (w, h) = self.tkhd_dims.or(self.stsd_dims)?;
        let (w, h) = if self.swaps_axes { (h, w) } else { (w, h) };
        (valid_dimension(w) && valid_dimension(h)).then_some((w, h))
    }
}

fn parse_trak<R: Read + Seek>(
    reader: &mut BoundedReader<'_, R>,
    start: u64,
    end: u64,
    depth: usize,
    budget: &mut IsoBudget,
) -> TrackInfo {
    let mut info = TrackInfo::default();
    if depth >= MAX_ISO_DEPTH {
        return info;
    }
    let mut pos = start;
    while pos < end {
        if reader.seek_to(pos).is_none() {
            break;
        }
        let Some(bx) = read_iso_box_header(reader, end, budget) else {
            break;
        };
        match &bx.fourcc {
            b"tkhd" => {
                if let Some((dims, swaps)) = parse_tkhd(reader, bx.payload_len()) {
                    info.tkhd_dims = dims;
                    info.swaps_axes = swaps;
                }
            }
            b"mdia" => {
                parse_mdia(
                    reader,
                    bx.payload_start,
                    bx.end,
                    depth + 1,
                    budget,
                    &mut info,
                );
            }
            _ => {}
        }
        pos = bx.end;
    }
    info
}

fn parse_tkhd<R: Read + Seek>(
    reader: &mut BoundedReader<'_, R>,
    payload_len: u64,
) -> Option<(Option<(u32, u32)>, bool)> {
    let want = payload_len.min(96) as usize;
    if want < 84 {
        return None;
    }
    let buf = reader.read_vec(want)?;
    let (matrix_off, width_off, height_off) = match buf[0] {
        0 => (40usize, 76usize, 80usize),
        1 if buf.len() >= 96 => (52usize, 88usize, 92usize),
        _ => return None,
    };
    let a = read_be_i32(&buf, matrix_off)?;
    let b = read_be_i32(&buf, matrix_off + 4)?;
    let c = read_be_i32(&buf, matrix_off + 12)?;
    let d = read_be_i32(&buf, matrix_off + 16)?;
    let swaps_axes = a == 0 && d == 0 && b != 0 && c != 0;

    let raw_w = read_be_u32(&buf, width_off)?;
    let raw_h = read_be_u32(&buf, height_off)?;
    // 16.16 fixed-point display width/height rounded to nearest integer pixel.
    let w = u32::try_from((u64::from(raw_w) + 0x8000) >> 16).ok()?;
    let h = u32::try_from((u64::from(raw_h) + 0x8000) >> 16).ok()?;
    let dims = (valid_dimension(w) && valid_dimension(h)).then_some((w, h));
    Some((dims, swaps_axes))
}

fn parse_mdia<R: Read + Seek>(
    reader: &mut BoundedReader<'_, R>,
    start: u64,
    end: u64,
    depth: usize,
    budget: &mut IsoBudget,
    info: &mut TrackInfo,
) {
    if depth >= MAX_ISO_DEPTH {
        return;
    }
    let mut pos = start;
    while pos < end {
        if reader.seek_to(pos).is_none() {
            break;
        }
        let Some(bx) = read_iso_box_header(reader, end, budget) else {
            break;
        };
        match &bx.fourcc {
            b"mdhd" => {
                if let Some((_, dur_ms)) = parse_mvhd(reader, bx.payload_len()) {
                    info.mdhd_duration_ms = dur_ms;
                }
            }
            b"hdlr" => {
                let want = bx.payload_len().min(12) as usize;
                if want >= 12
                    && let Some(buf) = reader.read_vec(want)
                    && &buf[8..12] == b"vide"
                {
                    info.is_video = true;
                }
            }
            b"minf" if info.tkhd_dims.is_none() => {
                parse_minf(reader, bx.payload_start, bx.end, depth + 1, budget, info);
            }
            _ => {}
        }
        pos = bx.end;
    }
}

fn parse_minf<R: Read + Seek>(
    reader: &mut BoundedReader<'_, R>,
    start: u64,
    end: u64,
    depth: usize,
    budget: &mut IsoBudget,
    info: &mut TrackInfo,
) {
    if depth >= MAX_ISO_DEPTH {
        return;
    }
    let mut pos = start;
    while pos < end {
        if reader.seek_to(pos).is_none() {
            break;
        }
        let Some(bx) = read_iso_box_header(reader, end, budget) else {
            break;
        };
        if &bx.fourcc == b"stbl" {
            parse_stbl(reader, bx.payload_start, bx.end, depth + 1, budget, info);
            if info.stsd_dims.is_some() {
                return;
            }
        }
        pos = bx.end;
    }
}

fn parse_stbl<R: Read + Seek>(
    reader: &mut BoundedReader<'_, R>,
    start: u64,
    end: u64,
    depth: usize,
    budget: &mut IsoBudget,
    info: &mut TrackInfo,
) {
    if depth >= MAX_ISO_DEPTH {
        return;
    }
    let mut pos = start;
    while pos < end {
        if reader.seek_to(pos).is_none() {
            break;
        }
        let Some(bx) = read_iso_box_header(reader, end, budget) else {
            break;
        };
        if &bx.fourcc == b"stsd" {
            info.stsd_dims = parse_stsd_visual(reader, bx.payload_len());
            return;
        }
        pos = bx.end;
    }
}

/// Reads width & height from the first `VisualSampleEntry` inside `stsd`.
fn parse_stsd_visual<R: Read + Seek>(
    reader: &mut BoundedReader<'_, R>,
    payload_len: u64,
) -> Option<(u32, u32)> {
    // FullBox header (4) + entry_count (4) + VisualSampleEntry up to height (36) = 44 bytes.
    let want = payload_len.min(64) as usize;
    if want < 44 {
        return None;
    }
    let buf = reader.read_vec(want)?;
    let entry_count = read_be_u32(&buf, 4)?;
    if entry_count == 0 {
        return None;
    }
    let entry_size = read_be_u32(&buf, 8)?;
    if entry_size < 36 {
        return None;
    }
    let w = u32::from(read_be_u16(&buf, 40)?);
    let h = u32::from(read_be_u16(&buf, 42)?);
    (valid_dimension(w) && valid_dimension(h)).then_some((w, h))
}

fn read_be_u16(buf: &[u8], off: usize) -> Option<u16> {
    let slice: [u8; 2] = buf.get(off..off.checked_add(2)?)?.try_into().ok()?;
    Some(u16::from_be_bytes(slice))
}

fn read_be_u32(buf: &[u8], off: usize) -> Option<u32> {
    let slice: [u8; 4] = buf.get(off..off.checked_add(4)?)?.try_into().ok()?;
    Some(u32::from_be_bytes(slice))
}

fn read_be_i32(buf: &[u8], off: usize) -> Option<i32> {
    let slice: [u8; 4] = buf.get(off..off.checked_add(4)?)?.try_into().ok()?;
    Some(i32::from_be_bytes(slice))
}

fn read_be_u64(buf: &[u8], off: usize) -> Option<u64> {
    let slice: [u8; 8] = buf.get(off..off.checked_add(8)?)?.try_into().ok()?;
    Some(u64::from_be_bytes(slice))
}
