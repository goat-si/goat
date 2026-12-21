use super::*;
use crate::probe::{
    CODEX_AUDIO_MIME_TYPES, CODEX_MAX_AUDIO_ATTACHMENT_BYTES, CODEX_MAX_INLINE_AUDIO_URL_BYTES,
};
use goat2_engine_api::audio::{AUDIO_HEADER_BYTES, canonical_audio_mime, is_valid_audio_header};
use std::io::{Read, Seek, SeekFrom};

/// Codex decodes audio attachments to 24 kHz mono PCM16 (48,000 bytes/sec) with a 64 MiB cap.
pub(crate) const CODEX_MAX_DECODED_PCM16_BYTES: u64 = 64 * 1024 * 1024;
const PCM16_TARGET_SAMPLE_RATE: u64 = 24_000;
const PCM16_BYTES_PER_SAMPLE: u64 = 2;
const PCM16_BYTES_PER_SEC: u64 = PCM16_TARGET_SAMPLE_RATE * PCM16_BYTES_PER_SAMPLE;

const MAX_BMFF_BOXES: usize = 256;
const MAX_OGG_PAGES: usize = 32;
const MAX_EBML_ELEMENTS: usize = 256;
const MAX_WAV_CHUNKS: usize = 64;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct ContainerInfo {
    decoded_pcm16_bytes: Option<u64>,
}

fn candidates(inputs: &[EngineInput]) -> impl Iterator<Item = (&ChatAttachment, &'static str)> {
    inputs
        .iter()
        .flat_map(|i| &i.attachments)
        .filter(|a| a.kind == ChatAttachmentType::File)
        .filter_map(|a| {
            canonical_audio_mime(&a.mime_type, &a.name, true)
                .filter(|mime| CODEX_AUDIO_MIME_TYPES.contains(mime))
                .map(|mime| (a, mime))
        })
}

pub(crate) fn has_audio_candidate(inputs: &[EngineInput]) -> bool {
    candidates(inputs).next().is_some()
}

/// The text already names every path. Charge only items actually admitted.
pub(crate) fn append_codex_audio_inputs(
    thread: &ThreadId,
    inputs: &[EngineInput],
    resolver: Option<&AttachmentResolver>,
    items: &mut Vec<UserInput>,
) -> Result<(), String> {
    let mut remaining = CODEX_MAX_AUDIO_ATTACHMENT_BYTES;
    let mut decoded_remaining = CODEX_MAX_DECODED_PCM16_BYTES;
    for (attachment, mime) in candidates(inputs) {
        let unreadable = || format!("Failed to read attachment '{}'.", attachment.id);
        let path = resolver
            .and_then(|r| r(thread, attachment, false))
            .filter(|r| r.path.is_absolute())
            .ok_or_else(unreadable)?
            .path;
        let mut file = std::fs::File::open(&path).map_err(|_| unreadable())?;
        let info = file.metadata().map_err(|_| unreadable())?;
        if !info.is_file() {
            return Err(unreadable());
        }
        let size = info.len();
        if size == 0 {
            continue;
        }
        let mut bytes = Vec::new();
        file.by_ref()
            .take(AUDIO_HEADER_BYTES as u64)
            .read_to_end(&mut bytes)
            .map_err(|_| unreadable())?;
        if !is_valid_audio_header(mime, &bytes) {
            continue;
        }
        let Ok(container) = validate_audio_container(mime, &mut file, size) else {
            continue;
        };
        let meta_decoded = attachment
            .duration_ms
            .filter(|&ms| ms > 0)
            .map(|ms| ceil_div_u64(u128::from(ms) * u128::from(PCM16_BYTES_PER_SEC), 1_000));
        let decoded_bytes = match (container.decoded_pcm16_bytes, meta_decoded) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
        if let Some(decoded) = decoded_bytes {
            if decoded > CODEX_MAX_DECODED_PCM16_BYTES {
                return Err(format!(
                    "Audio attachment '{}' exceeds the 64 MiB decoded 24 kHz PCM16 limit ({:.1} MiB decoded). Trim or shorten the audio and try again.",
                    attachment.name,
                    decoded as f64 / (1024.0 * 1024.0)
                ));
            }
            if decoded > decoded_remaining {
                return Err(format!(
                    "Audio attachments exceed the 64 MiB decoded 24 kHz PCM16 limit (cannot add '{}'). Attach fewer or shorter audio files and try again.",
                    attachment.name
                ));
            }
        }
        if size > remaining {
            continue;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if matches!(ext.as_str(), "wav" | "mp3" | "m4a" | "webm" | "ogg") {
            items.push(UserInput::LocalAudio { path });
            remaining -= size;
            decoded_remaining = decoded_remaining.saturating_sub(decoded_bytes.unwrap_or(0));
        } else if size <= CODEX_MAX_INLINE_AUDIO_URL_BYTES {
            file.rewind().map_err(|_| unreadable())?;
            bytes.clear();
            file.take(size + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| unreadable())?;
            let len = bytes.len() as u64;
            if len == 0
                || len > size
                || len > remaining
                || len > CODEX_MAX_INLINE_AUDIO_URL_BYTES
                || !is_valid_audio_header(mime, &bytes)
            {
                continue;
            }
            items.push(UserInput::Audio {
                url: format!("data:{mime};base64,{}", base64(&bytes)),
            });
            remaining -= len;
            decoded_remaining = decoded_remaining.saturating_sub(decoded_bytes.unwrap_or(0));
        }
    }
    Ok(())
}

fn ceil_div_u64(num: u128, den: u128) -> u64 {
    if den == 0 {
        return u64::MAX;
    }
    let q = num.saturating_add(den - 1) / den;
    u64::try_from(q).unwrap_or(u64::MAX)
}

fn validate_audio_container(
    mime: &str,
    file: &mut std::fs::File,
    file_size: u64,
) -> Result<ContainerInfo, ()> {
    match mime {
        "audio/mp4" => validate_bmff_audio(file, file_size),
        "audio/ogg" => validate_ogg_audio(file, file_size),
        "audio/webm" => validate_webm_audio(file, file_size),
        "audio/wav" => Ok(ContainerInfo {
            decoded_pcm16_bytes: wav_decoded_pcm16_bytes(file, file_size),
        }),
        _ => Ok(ContainerInfo::default()),
    }
}

fn read_exact_at(file: &mut std::fs::File, pos: u64, buf: &mut [u8]) -> Option<()> {
    file.seek(SeekFrom::Start(pos)).ok()?;
    file.read_exact(buf).ok()?;
    Some(())
}

// ---- ISO BMFF (.mp4 / .m4a) ----

struct BmffBox {
    kind: [u8; 4],
    payload_start: u64,
    box_end: u64,
}

fn read_bmff_box(file: &mut std::fs::File, pos: u64, end: u64) -> Option<BmffBox> {
    if end.saturating_sub(pos) < 8 {
        return None;
    }
    let mut header = [0u8; 8];
    read_exact_at(file, pos, &mut header)?;
    let size32 = u32::from_be_bytes([header[0], header[1], header[2], header[3]]);
    let kind = [header[4], header[5], header[6], header[7]];
    let (payload_start, box_end) = match size32 {
        0 => (pos.checked_add(8)?, end),
        1 => {
            if end.saturating_sub(pos) < 16 {
                return None;
            }
            let mut ext = [0u8; 8];
            read_exact_at(file, pos + 8, &mut ext)?;
            let size64 = u64::from_be_bytes(ext);
            if size64 < 16 {
                return None;
            }
            (pos.checked_add(16)?, pos.checked_add(size64)?)
        }
        2..=7 => return None,
        n => (pos.checked_add(8)?, pos.checked_add(u64::from(n))?),
    };
    if box_end <= pos || box_end > end || payload_start > box_end {
        return None;
    }
    Some(BmffBox {
        kind,
        payload_start,
        box_end,
    })
}

fn validate_bmff_audio(file: &mut std::fs::File, file_size: u64) -> Result<ContainerInfo, ()> {
    let mut pos = 0u64;
    let mut moov: Option<(u64, u64)> = None;
    for _ in 0..MAX_BMFF_BOXES {
        if pos >= file_size {
            break;
        }
        let Some(b) = read_bmff_box(file, pos, file_size) else {
            return Err(());
        };
        if &b.kind == b"moov" {
            moov = Some((b.payload_start, b.box_end));
            break;
        }
        pos = b.box_end;
    }
    let (moov_start, moov_end) = moov.ok_or(())?;
    let mut has_audio = false;
    let mut decoded_pcm16_bytes = None;
    let mut mpos = moov_start;
    for _ in 0..MAX_BMFF_BOXES {
        if mpos >= moov_end {
            break;
        }
        let Some(child) = read_bmff_box(file, mpos, moov_end) else {
            return Err(());
        };
        match &child.kind {
            b"mvhd" => {
                decoded_pcm16_bytes =
                    parse_bmff_mvhd_decoded_bytes(file, child.payload_start, child.box_end);
            }
            b"trak" => match inspect_bmff_trak_handler(file, child.payload_start, child.box_end)? {
                Some(b"vide") => return Err(()),
                Some(b"soun") => has_audio = true,
                _ => {}
            },
            _ => {}
        }
        mpos = child.box_end;
    }
    if has_audio {
        Ok(ContainerInfo {
            decoded_pcm16_bytes,
        })
    } else {
        Err(())
    }
}

fn inspect_bmff_trak_handler(
    file: &mut std::fs::File,
    start: u64,
    end: u64,
) -> Result<Option<&'static [u8; 4]>, ()> {
    let mut tpos = start;
    for _ in 0..MAX_BMFF_BOXES {
        if tpos >= end {
            break;
        }
        let Some(child) = read_bmff_box(file, tpos, end) else {
            return Err(());
        };
        if &child.kind == b"mdia" {
            let mut mdpos = child.payload_start;
            for _ in 0..MAX_BMFF_BOXES {
                if mdpos >= child.box_end {
                    break;
                }
                let Some(md_child) = read_bmff_box(file, mdpos, child.box_end) else {
                    return Err(());
                };
                if &md_child.kind == b"hdlr" {
                    if md_child.box_end.saturating_sub(md_child.payload_start) < 12 {
                        return Err(());
                    }
                    let mut hdlr = [0u8; 12];
                    read_exact_at(file, md_child.payload_start, &mut hdlr).ok_or(())?;
                    return Ok(match &hdlr[8..12] {
                        b"vide" => Some(b"vide"),
                        b"soun" => Some(b"soun"),
                        _ => None,
                    });
                }
                mdpos = md_child.box_end;
            }
        }
        tpos = child.box_end;
    }
    Ok(None)
}

fn parse_bmff_mvhd_decoded_bytes(file: &mut std::fs::File, start: u64, end: u64) -> Option<u64> {
    let len = end.saturating_sub(start);
    if len < 20 {
        return None;
    }
    let mut head = [0u8; 32];
    let to_read = (len as usize).min(head.len());
    read_exact_at(file, start, &mut head[..to_read])?;
    let (timescale, duration) = match head[0] {
        0 => {
            let ts = u32::from_be_bytes([head[12], head[13], head[14], head[15]]);
            let dur = u32::from_be_bytes([head[16], head[17], head[18], head[19]]);
            if dur == u32::MAX {
                return None;
            }
            (u64::from(ts), u64::from(dur))
        }
        1 if to_read >= 32 => {
            let ts = u32::from_be_bytes([head[20], head[21], head[22], head[23]]);
            let dur = u64::from_be_bytes([
                head[24], head[25], head[26], head[27], head[28], head[29], head[30], head[31],
            ]);
            if dur == u64::MAX {
                return None;
            }
            (u64::from(ts), dur)
        }
        _ => return None,
    };
    if timescale == 0 || duration == 0 {
        return None;
    }
    Some(ceil_div_u64(
        u128::from(duration) * u128::from(PCM16_BYTES_PER_SEC),
        u128::from(timescale),
    ))
}

// ---- Ogg (.ogg / .oga / .opus) ----

fn validate_ogg_audio(file: &mut std::fs::File, file_size: u64) -> Result<ContainerInfo, ()> {
    let mut pos = 0u64;
    let mut has_audio = false;
    let mut saw_bos = false;
    for _ in 0..MAX_OGG_PAGES {
        if file_size.saturating_sub(pos) < 27 {
            break;
        }
        let mut hdr = [0u8; 27];
        if read_exact_at(file, pos, &mut hdr).is_none() || &hdr[0..4] != b"OggS" || hdr[4] != 0 {
            return Err(());
        }
        let is_bos = hdr[5] & 0x02 != 0;
        let seg_count = hdr[26] as usize;
        let seg_start = pos + 27;
        let payload_start = seg_start + seg_count as u64;
        if payload_start > file_size {
            return Err(());
        }
        let mut lacing = [0u8; 255];
        if seg_count > 0 && read_exact_at(file, seg_start, &mut lacing[..seg_count]).is_none() {
            return Err(());
        }
        let payload_len: u64 = lacing[..seg_count].iter().map(|&b| u64::from(b)).sum();
        let next_pos = payload_start.checked_add(payload_len).ok_or(())?;
        if next_pos > file_size {
            return Err(());
        }
        if is_bos {
            saw_bos = true;
            let probe_len = (payload_len as usize).min(32);
            let mut payload = [0u8; 32];
            if probe_len > 0
                && read_exact_at(file, payload_start, &mut payload[..probe_len]).is_none()
            {
                return Err(());
            }
            let p = &payload[..probe_len];
            let is_video = p.starts_with(b"\x80theora")
                || p.starts_with(b"BBCD\0")
                || p.starts_with(b"\x80daala")
                || p.starts_with(b"OVP80")
                || p.starts_with(b"YUV4MPEG2")
                || p.starts_with(b"\x8aMNG")
                || (p.len() >= 9 && p[0] == 0x01 && &p[1..9] == b"video\0\0\0");
            if is_video {
                return Err(());
            }
            let is_audio = p.starts_with(b"OpusHead")
                || p.starts_with(b"\x01vorbis")
                || p.starts_with(b"\x7fFLAC")
                || p.starts_with(b"Speex   ")
                || p.starts_with(b"PCM     ");
            if is_audio {
                has_audio = true;
            }
        } else if saw_bos {
            // Per RFC 3533, all BOS pages precede non-BOS pages.
            break;
        }
        pos = next_pos;
    }
    if has_audio {
        Ok(ContainerInfo::default())
    } else {
        Err(())
    }
}

// ---- WebM / EBML (.webm / .weba) ----

const EBML_HEADER_ID: u32 = 0x1A45_DFA3;
const EBML_SEGMENT_ID: u32 = 0x1853_8067;
const EBML_INFO_ID: u32 = 0x1549_A966;
const EBML_TIMESTAMP_SCALE_ID: u32 = 0x002A_D7B1;
const EBML_DURATION_ID: u32 = 0x4489;
const EBML_TRACKS_ID: u32 = 0x1654_AE6B;
const EBML_TRACK_ENTRY_ID: u32 = 0xAE;
const EBML_TRACK_TYPE_ID: u32 = 0x83;

struct EbmlElement {
    id: u32,
    payload_start: u64,
    known_end: Option<u64>,
}

fn read_ebml_id(file: &mut std::fs::File, pos: u64, end: u64) -> Option<(u32, u64)> {
    if pos >= end {
        return None;
    }
    let mut b0 = [0u8; 1];
    read_exact_at(file, pos, &mut b0)?;
    let lz = b0[0].leading_zeros() as usize;
    if lz > 3 {
        return None;
    }
    let len = lz + 1;
    if end.saturating_sub(pos) < len as u64 {
        return None;
    }
    let mut buf = [0u8; 4];
    buf[0] = b0[0];
    if len > 1 {
        read_exact_at(file, pos + 1, &mut buf[1..len])?;
    }
    let mut id = 0u32;
    for &b in &buf[..len] {
        id = (id << 8) | u32::from(b);
    }
    Some((id, pos + len as u64))
}

fn read_ebml_size(file: &mut std::fs::File, pos: u64, end: u64) -> Option<(Option<u64>, u64)> {
    if pos >= end {
        return None;
    }
    let mut b0 = [0u8; 1];
    read_exact_at(file, pos, &mut b0)?;
    let lz = b0[0].leading_zeros() as usize;
    if lz > 7 {
        return None;
    }
    let len = lz + 1;
    if end.saturating_sub(pos) < len as u64 {
        return None;
    }
    let mut buf = [0u8; 8];
    buf[0] = b0[0];
    if len > 1 {
        read_exact_at(file, pos + 1, &mut buf[1..len])?;
    }
    let mask = if lz == 7 { 0 } else { 0x7fu8 >> lz };
    let mut val = u64::from(buf[0] & mask);
    for &b in &buf[1..len] {
        val = (val << 8) | u64::from(b);
    }
    let all_ones = if len == 8 {
        (1u64 << 56) - 1
    } else {
        (1u64 << (7 * len)) - 1
    };
    let size = (val != all_ones).then_some(val);
    Some((size, pos + len as u64))
}

fn read_ebml_element(file: &mut std::fs::File, pos: u64, end: u64) -> Option<EbmlElement> {
    let (id, after_id) = read_ebml_id(file, pos, end)?;
    let (size, payload_start) = read_ebml_size(file, after_id, end)?;
    let known_end = match size {
        Some(len) => {
            let elem_end = payload_start.checked_add(len)?;
            if elem_end > end {
                return None;
            }
            Some(elem_end)
        }
        None => None,
    };
    Some(EbmlElement {
        id,
        payload_start,
        known_end,
    })
}

fn read_ebml_uint(file: &mut std::fs::File, start: u64, end: u64) -> Option<u64> {
    let len = usize::try_from(end.saturating_sub(start)).ok()?;
    if len == 0 || len > 8 {
        return None;
    }
    let mut buf = [0u8; 8];
    read_exact_at(file, start, &mut buf[..len])?;
    let mut val = 0u64;
    for &b in &buf[..len] {
        val = (val << 8) | u64::from(b);
    }
    Some(val)
}

fn read_ebml_float(file: &mut std::fs::File, start: u64, end: u64) -> Option<f64> {
    let len = end.saturating_sub(start);
    match len {
        4 => {
            let mut buf = [0u8; 4];
            read_exact_at(file, start, &mut buf)?;
            Some(f64::from(f32::from_be_bytes(buf)))
        }
        8 => {
            let mut buf = [0u8; 8];
            read_exact_at(file, start, &mut buf)?;
            Some(f64::from_be_bytes(buf))
        }
        _ => None,
    }
}

fn validate_webm_audio(file: &mut std::fs::File, file_size: u64) -> Result<ContainerInfo, ()> {
    let ebml = read_ebml_element(file, 0, file_size).ok_or(())?;
    if ebml.id != EBML_HEADER_ID {
        return Err(());
    }
    let mut pos = ebml.known_end.ok_or(())?;
    let mut segment: Option<(u64, u64)> = None;
    for _ in 0..16 {
        if pos >= file_size {
            break;
        }
        let elem = read_ebml_element(file, pos, file_size).ok_or(())?;
        let elem_end = elem.known_end.unwrap_or(file_size);
        if elem.id == EBML_SEGMENT_ID {
            segment = Some((elem.payload_start, elem_end));
            break;
        }
        pos = elem.known_end.ok_or(())?;
    }
    let (seg_start, seg_end) = segment.ok_or(())?;
    let mut has_audio = false;
    let mut decoded_pcm16_bytes = None;
    let mut spos = seg_start;
    for _ in 0..MAX_EBML_ELEMENTS {
        if spos >= seg_end {
            break;
        }
        let Some(child) = read_ebml_element(file, spos, seg_end) else {
            break;
        };
        let child_end = child.known_end.unwrap_or(seg_end);
        match child.id {
            EBML_TRACKS_ID if inspect_webm_tracks(file, child.payload_start, child_end)? => {
                has_audio = true;
            }
            EBML_INFO_ID => {
                decoded_pcm16_bytes =
                    parse_webm_info_decoded_bytes(file, child.payload_start, child_end);
            }
            _ => {}
        }
        let Some(next) = child.known_end else {
            break;
        };
        spos = next;
    }
    if has_audio {
        Ok(ContainerInfo {
            decoded_pcm16_bytes,
        })
    } else {
        Err(())
    }
}

fn inspect_webm_tracks(file: &mut std::fs::File, start: u64, end: u64) -> Result<bool, ()> {
    let mut has_audio = false;
    let mut pos = start;
    for _ in 0..64 {
        if pos >= end {
            break;
        }
        let entry = read_ebml_element(file, pos, end).ok_or(())?;
        let entry_end = entry.known_end.ok_or(())?;
        if entry.id == EBML_TRACK_ENTRY_ID {
            let mut epos = entry.payload_start;
            for _ in 0..64 {
                if epos >= entry_end {
                    break;
                }
                let field = read_ebml_element(file, epos, entry_end).ok_or(())?;
                let field_end = field.known_end.ok_or(())?;
                if field.id == EBML_TRACK_TYPE_ID {
                    match read_ebml_uint(file, field.payload_start, field_end) {
                        Some(1 | 3) => return Err(()),
                        Some(2) => has_audio = true,
                        _ => {}
                    }
                }
                epos = field_end;
            }
        }
        pos = entry_end;
    }
    Ok(has_audio)
}

fn parse_webm_info_decoded_bytes(file: &mut std::fs::File, start: u64, end: u64) -> Option<u64> {
    let mut timestamp_scale: u64 = 1_000_000;
    let mut duration: Option<f64> = None;
    let mut pos = start;
    for _ in 0..64 {
        if pos >= end {
            break;
        }
        let field = read_ebml_element(file, pos, end)?;
        let field_end = field.known_end?;
        match field.id {
            EBML_TIMESTAMP_SCALE_ID => {
                if let Some(scale) = read_ebml_uint(file, field.payload_start, field_end)
                    && scale > 0
                {
                    timestamp_scale = scale;
                }
            }
            EBML_DURATION_ID => {
                duration = read_ebml_float(file, field.payload_start, field_end);
            }
            _ => {}
        }
        pos = field_end;
    }
    let dur = duration.filter(|d| d.is_finite() && *d > 0.0)?;
    let secs = dur * (timestamp_scale as f64) / 1_000_000_000.0;
    if !secs.is_finite() || secs <= 0.0 {
        return None;
    }
    let bytes = (secs * PCM16_BYTES_PER_SEC as f64).ceil();
    if bytes >= u64::MAX as f64 {
        Some(u64::MAX)
    } else {
        Some(bytes as u64)
    }
}

// ---- WAV (RIFF / WAVE) decoded 24 kHz PCM16 estimate ----

fn wav_decoded_pcm16_bytes(file: &mut std::fs::File, file_size: u64) -> Option<u64> {
    if file_size < 20 {
        return None;
    }
    let mut pos = 12u64;
    let mut sample_rate: Option<u32> = None;
    let mut byte_rate: Option<u32> = None;
    let mut block_align: Option<u16> = None;
    let mut data_bytes: Option<u64> = None;

    for _ in 0..MAX_WAV_CHUNKS {
        if file_size.saturating_sub(pos) < 8 {
            break;
        }
        let mut hdr = [0u8; 8];
        read_exact_at(file, pos, &mut hdr)?;
        let chunk_size = u64::from(u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]));
        let payload_start = pos + 8;
        match &hdr[0..4] {
            b"fmt " if chunk_size >= 16 && payload_start + 16 <= file_size => {
                let mut fmt = [0u8; 16];
                read_exact_at(file, payload_start, &mut fmt)?;
                sample_rate = Some(u32::from_le_bytes([fmt[4], fmt[5], fmt[6], fmt[7]]));
                byte_rate = Some(u32::from_le_bytes([fmt[8], fmt[9], fmt[10], fmt[11]]));
                block_align = Some(u16::from_le_bytes([fmt[12], fmt[13]]));
            }
            b"data" => {
                data_bytes = Some(chunk_size);
                if sample_rate.is_some() {
                    break;
                }
            }
            _ => {}
        }
        let padded = chunk_size.checked_add(chunk_size & 1)?;
        let next = payload_start.checked_add(padded)?;
        if next <= pos || next > file_size {
            break;
        }
        pos = next;
    }

    let data = data_bytes?;
    if let (Some(sr), Some(ba)) = (sample_rate, block_align)
        && sr > 0
        && ba > 0
    {
        let frames = u128::from(data) / u128::from(ba);
        let target_samples = ceil_div_u64(
            frames * u128::from(PCM16_TARGET_SAMPLE_RATE),
            u128::from(sr),
        );
        return Some(target_samples.saturating_mul(PCM16_BYTES_PER_SAMPLE));
    }
    if let Some(br) = byte_rate
        && br > 0
    {
        return Some(ceil_div_u64(
            u128::from(data) * u128::from(PCM16_BYTES_PER_SEC),
            u128::from(br),
        ));
    }
    None
}

#[cfg(test)]
#[path = "attachments_audio_tests.rs"]
mod tests;
