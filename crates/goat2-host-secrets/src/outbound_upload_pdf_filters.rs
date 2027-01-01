//! Bounded PDF stream filter decoders, predictor reversal, and shared container/slack checks
//! for `outbound_upload_pdf` and `outbound_upload_pdf_image`.

use std::collections::{HashMap, HashSet};

use flate2::{Decompress, FlushDecompress, Status};
use goat2_secret_redaction::SecretMatchScope;

use crate::outbound_upload_archive::{
    MAX_ARCHIVE_DEPTH, MAX_ARCHIVE_MEMBER_BYTES, MAX_ARCHIVE_TOTAL_BYTES, MAX_COMPRESSION_RATIO,
    RATIO_GUARD_MIN_BYTES, archive_violation, inspect_payload_bytes,
};
use crate::outbound_upload_binary::has_zip_magic;
use crate::outbound_upload_compressed::{
    detect_uninspectable_compressed_magic, has_gzip_magic, has_tar_header,
};
use crate::outbound_upload_guard::{
    OutboundUploadFindingKind, OutboundUploadViolation, scan_bytes_in_scope,
};
use crate::outbound_upload_pdf_syntax::{ObjId, Pv, resolve_strict};

const MAX_PDF_FILTER_STAGES: usize = 4;

pub(crate) fn resolve_filters(
    objects: &HashMap<ObjId, Pv>,
    ambiguous: &HashSet<ObjId>,
    dict: &HashMap<String, Pv>,
    member: Option<&str>,
) -> Result<Vec<PdfFilter>, OutboundUploadViolation> {
    let resolved = match resolve_strict(objects, ambiguous, dict.get("Filter")) {
        Ok(v) => v,
        Err(()) => {
            return Err(pdf_violation(
                "unscannable_pdf_stream",
                member,
                "unresolved or ambiguous PDF /Filter reference cannot be scanned safely",
            ));
        }
    };
    match resolved {
        None | Some(Pv::Null) => Ok(Vec::new()),
        Some(Pv::Name(name)) => Ok(vec![PdfFilter::from_name(name)]),
        Some(Pv::Arr(items)) => {
            if items.len() > MAX_PDF_FILTER_STAGES {
                return Err(pdf_violation(
                    "pdf_limit_exceeded",
                    member,
                    "PDF stream filter chain exceeds safe depth",
                ));
            }
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                let f = match resolve_strict(objects, ambiguous, Some(item)) {
                    Ok(Some(Pv::Name(n))) => PdfFilter::from_name(n),
                    _ => PdfFilter::Unsupported,
                };
                out.push(f);
            }
            Ok(out)
        }
        _ => Ok(vec![PdfFilter::Unsupported]),
    }
}

pub(crate) fn resolve_decode_parms<'a>(
    objects: &'a HashMap<ObjId, Pv>,
    ambiguous: &HashSet<ObjId>,
    dict: &'a HashMap<String, Pv>,
    stage_idx: usize,
) -> Result<Option<&'a HashMap<String, Pv>>, ()> {
    match resolve_strict(objects, ambiguous, dict.get("DecodeParms"))? {
        None | Some(Pv::Null) => Ok(None),
        Some(Pv::Dict(d)) => Ok(Some(d)),
        Some(Pv::Arr(items)) => match resolve_strict(objects, ambiguous, items.get(stage_idx))? {
            None | Some(Pv::Null) => Ok(None),
            Some(Pv::Dict(d)) => Ok(Some(d)),
            _ => Err(()),
        },
        _ => Err(()),
    }
}

pub(crate) fn parse_predictor_parms(
    objects: &HashMap<ObjId, Pv>,
    ambiguous: &HashSet<ObjId>,
    parms: Option<&HashMap<String, Pv>>,
) -> Result<PredictorParams, ()> {
    let mut p = PredictorParams::default();
    let Some(d) = parms else { return Ok(p) };
    if let Some(v) = resolve_strict(objects, ambiguous, d.get("Predictor"))? {
        let Pv::Int(n) = v else { return Err(()) };
        p.predictor = u32::try_from(*n).map_err(|_| ())?;
    }
    if let Some(v) = resolve_strict(objects, ambiguous, d.get("Colors"))? {
        let Pv::Int(n) = v else { return Err(()) };
        p.colors = usize::try_from(*n).map_err(|_| ())?;
    }
    if let Some(v) = resolve_strict(objects, ambiguous, d.get("BitsPerComponent"))? {
        let Pv::Int(n) = v else { return Err(()) };
        p.bpc = usize::try_from(*n).map_err(|_| ())?;
    }
    if let Some(v) = resolve_strict(objects, ambiguous, d.get("Columns"))? {
        let Pv::Int(n) = v else { return Err(()) };
        p.columns = usize::try_from(*n).map_err(|_| ())?;
    }
    if let Some(v) = resolve_strict(objects, ambiguous, d.get("EarlyChange"))? {
        let Pv::Int(n) = v else { return Err(()) };
        p.early_change = *n != 0;
    }
    Ok(p)
}

/// Maximum decompressed size for a single non-image PDF stream (64 MiB).
pub(crate) const MAX_PDF_STREAM_BYTES: usize = 64 * 1024 * 1024;
/// Maximum decompressed size for a single validated PDF image stream (128 MiB, streamed O(1) RAM).
pub(crate) const MAX_PDF_IMAGE_BYTES: u64 = MAX_ARCHIVE_MEMBER_BYTES;
/// Streaming scan window for decoded image pixel chunks (256 KiB with 1 KiB overlap).
pub(crate) const IMAGE_SCAN_CHUNK: usize = 256 * 1024;
pub(crate) const IMAGE_SCAN_OVERLAP: usize = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PdfFilter {
    FlateDecode,
    AsciiHexDecode,
    Ascii85Decode,
    RunLengthDecode,
    LzwDecode,
    DctDecode,
    JpxDecode,
    CcittFaxDecode,
    Crypt,
    Unsupported,
}

impl PdfFilter {
    pub(crate) fn from_name(name: &str) -> Self {
        match name {
            "FlateDecode" | "Fl" => Self::FlateDecode,
            "ASCIIHexDecode" | "AHx" => Self::AsciiHexDecode,
            "ASCII85Decode" | "A85" => Self::Ascii85Decode,
            "RunLengthDecode" | "RL" => Self::RunLengthDecode,
            "LZWDecode" | "LZW" => Self::LzwDecode,
            "DCTDecode" | "DCT" => Self::DctDecode,
            "JPXDecode" => Self::JpxDecode,
            "CCITTFaxDecode" | "CCF" => Self::CcittFaxDecode,
            "Crypt" => Self::Crypt,
            _ => Self::Unsupported,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PredictorParams {
    pub(crate) predictor: u32,
    pub(crate) colors: usize,
    pub(crate) bpc: usize,
    pub(crate) columns: usize,
    pub(crate) early_change: bool,
}

impl Default for PredictorParams {
    fn default() -> Self {
        Self {
            predictor: 1,
            colors: 1,
            bpc: 8,
            columns: 1,
            early_change: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CcittParams {
    pub(crate) k: i32,
    pub(crate) columns: usize,
    pub(crate) rows: usize,
    pub(crate) end_of_line: bool,
    pub(crate) encoded_byte_align: bool,
    pub(crate) end_of_block: bool,
    pub(crate) black_is_1: bool,
}

impl Default for CcittParams {
    fn default() -> Self {
        Self {
            k: 0,
            columns: 1728,
            rows: 0,
            end_of_line: false,
            encoded_byte_align: false,
            end_of_block: true,
            black_is_1: false,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct ImageSpec {
    pub(crate) width: usize,
    pub(crate) height: usize,
    pub(crate) components: usize,
    pub(crate) bpc: usize,
}

impl ImageSpec {
    pub(crate) fn row_bytes(self) -> Option<usize> {
        let bits = self
            .width
            .checked_mul(self.components)?
            .checked_mul(self.bpc)?;
        bits.checked_add(7).map(|b| b / 8)
    }

    pub(crate) fn expected_raster_bytes(self) -> Option<u64> {
        let row = u64::try_from(self.row_bytes()?).ok()?;
        let h = u64::try_from(self.height).ok()?;
        row.checked_mul(h)
    }
}

#[derive(Debug)]
pub(crate) enum DecodeErr {
    Corrupt(Vec<u8>),
    LimitExceeded,
}

pub(crate) fn pdf_violation(
    pattern: &'static str,
    member: Option<&str>,
    detail: &str,
) -> OutboundUploadViolation {
    archive_violation(
        OutboundUploadFindingKind::SensitivePath,
        pattern,
        member.map(str::to_owned),
        detail,
    )
}

pub(crate) fn is_pdf_ws_slice(bytes: &[u8]) -> bool {
    bytes
        .iter()
        .all(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n' | 0x0C))
}

pub(crate) fn check_embedded_container_prefix(
    prefix: &[u8],
    member: Option<&str>,
    depth: usize,
    total_decompressed: &mut u64,
) -> Result<(), OutboundUploadViolation> {
    if prefix.is_empty() {
        return Ok(());
    }
    let has_container = detect_uninspectable_compressed_magic(prefix).is_some()
        || has_zip_magic(prefix)
        || has_gzip_magic(prefix)
        || (prefix.len() >= 512 && has_tar_header(&prefix[..512]))
        || prefix.starts_with(b"%PDF-");
    if has_container {
        if depth >= MAX_ARCHIVE_DEPTH {
            return Err(pdf_violation(
                "archive_depth_exceeded",
                member,
                "nested container depth limit exceeded inside PDF image",
            ));
        }
        inspect_payload_bytes(prefix, member, depth + 1, total_decompressed)?;
        return Err(pdf_violation(
            "corrupt_pdf_stream",
            member,
            "embedded container header detected inside PDF image payload",
        ));
    }
    Ok(())
}

pub(crate) fn inspect_trailing_slack(
    slack: &[u8],
    member: Option<&str>,
    depth: usize,
    total_decompressed: &mut u64,
) -> Result<(), OutboundUploadViolation> {
    if is_pdf_ws_slice(slack) {
        return Ok(());
    }
    if depth >= MAX_ARCHIVE_DEPTH {
        return Err(pdf_violation(
            "archive_depth_exceeded",
            member,
            "nested PDF stream slack exceeded depth limit",
        ));
    }
    inspect_payload_bytes(slack, member, depth + 1, total_decompressed)
}

/// Inflates RFC 1950 zlib bytes with strict per-stream, total, and optional compression-ratio caps.
/// Returns `(decompressed, unconsumed_trailing_slice)`.
pub(crate) fn inflate_zlib_bounded<'a>(
    input: &'a [u8],
    max_out: usize,
    enforce_ratio: bool,
    total_decompressed: &mut u64,
) -> Result<(Vec<u8>, &'a [u8]), DecodeErr> {
    let mut dec = Decompress::new(true);
    let mut out = Vec::new();
    let mut chunk = [0u8; 32 * 1024];
    let ratio_base = (input.len() as u64).max(1);
    loop {
        let in_before = dec.total_in();
        let out_before = dec.total_out();
        let consumed = usize::try_from(in_before)
            .unwrap_or(input.len())
            .min(input.len());
        let status = match dec.decompress(&input[consumed..], &mut chunk, FlushDecompress::Sync) {
            Ok(s) => s,
            Err(_) => return Err(DecodeErr::Corrupt(out)),
        };
        let produced = usize::try_from(dec.total_out().saturating_sub(out_before))
            .unwrap_or(usize::MAX)
            .min(chunk.len());
        let next_len = out.len().saturating_add(produced);
        let next_total = total_decompressed.saturating_add(produced as u64);
        if next_len > max_out
            || next_total > MAX_ARCHIVE_TOTAL_BYTES
            || (enforce_ratio
                && next_len as u64 >= RATIO_GUARD_MIN_BYTES
                && (next_len as u64) / ratio_base > MAX_COMPRESSION_RATIO)
        {
            return Err(DecodeErr::LimitExceeded);
        }
        *total_decompressed = next_total;
        out.extend_from_slice(&chunk[..produced]);
        if status == Status::StreamEnd {
            let end_in = usize::try_from(dec.total_in())
                .unwrap_or(input.len())
                .min(input.len());
            return Ok((out, &input[end_in..]));
        }
        if dec.total_in() == in_before && dec.total_out() == out_before {
            return Err(DecodeErr::Corrupt(out));
        }
    }
}

pub(crate) fn decode_ascii_hex<'a>(
    input: &'a [u8],
    max_out: usize,
    total_decompressed: &mut u64,
) -> Result<(Vec<u8>, &'a [u8]), DecodeErr> {
    let mut out = Vec::new();
    let mut hi: Option<u8> = None;
    let mut idx = 0usize;
    while idx < input.len() {
        let b = input[idx];
        idx += 1;
        if b == b'>' {
            if let Some(h) = hi {
                if out.len() >= max_out || *total_decompressed >= MAX_ARCHIVE_TOTAL_BYTES {
                    return Err(DecodeErr::LimitExceeded);
                }
                out.push(h << 4);
                *total_decompressed += 1;
            }
            return Ok((out, &input[idx..]));
        }
        if matches!(b, 0 | 9 | 10 | 12 | 13 | 32) {
            continue;
        }
        let d = match b {
            b'0'..=b'9' => b - b'0',
            b'A'..=b'F' => b - b'A' + 10,
            b'a'..=b'f' => b - b'a' + 10,
            _ => return Err(DecodeErr::Corrupt(out)),
        };
        match hi.take() {
            None => hi = Some(d),
            Some(h) => {
                if out.len() >= max_out || *total_decompressed >= MAX_ARCHIVE_TOTAL_BYTES {
                    return Err(DecodeErr::LimitExceeded);
                }
                out.push((h << 4) | d);
                *total_decompressed += 1;
            }
        }
    }
    if let Some(h) = hi {
        if out.len() >= max_out || *total_decompressed >= MAX_ARCHIVE_TOTAL_BYTES {
            return Err(DecodeErr::LimitExceeded);
        }
        out.push(h << 4);
        *total_decompressed += 1;
    }
    Ok((out, &[]))
}

pub(crate) fn decode_ascii85<'a>(
    input: &'a [u8],
    max_out: usize,
    total_decompressed: &mut u64,
) -> Result<(Vec<u8>, &'a [u8]), DecodeErr> {
    let mut out = Vec::new();
    let mut group = [0u64; 5];
    let mut glen = 0usize;
    let mut idx = 0usize;
    while idx < input.len() {
        let b = input[idx];
        idx += 1;
        if b == b'~' {
            if input.get(idx) == Some(&b'>') {
                idx += 1;
            } else {
                return Err(DecodeErr::Corrupt(out));
            }
            break;
        }
        if matches!(b, 0 | 9 | 10 | 12 | 13 | 32) {
            continue;
        }
        if b == b'z' {
            if glen != 0 {
                return Err(DecodeErr::Corrupt(out));
            }
            if out.len().saturating_add(4) > max_out
                || total_decompressed.saturating_add(4) > MAX_ARCHIVE_TOTAL_BYTES
            {
                return Err(DecodeErr::LimitExceeded);
            }
            out.extend_from_slice(&[0, 0, 0, 0]);
            *total_decompressed += 4;
            continue;
        }
        if !(0x21..=0x75).contains(&b) {
            return Err(DecodeErr::Corrupt(out));
        }
        group[glen] = u64::from(b - 0x21);
        glen += 1;
        if glen == 5 {
            let v = group.iter().fold(0u64, |acc, &g| acc * 85 + g);
            if v > u64::from(u32::MAX) {
                return Err(DecodeErr::Corrupt(out));
            }
            if out.len().saturating_add(4) > max_out
                || total_decompressed.saturating_add(4) > MAX_ARCHIVE_TOTAL_BYTES
            {
                return Err(DecodeErr::LimitExceeded);
            }
            out.extend_from_slice(&(v as u32).to_be_bytes());
            *total_decompressed += 4;
            glen = 0;
        }
    }
    if glen == 1 {
        return Err(DecodeErr::Corrupt(out));
    }
    if glen > 1 {
        let emit = glen - 1;
        for slot in &mut group[glen..5] {
            *slot = 84;
        }
        let v = group.iter().fold(0u64, |acc, &g| acc * 85 + g);
        if v > u64::from(u32::MAX) {
            return Err(DecodeErr::Corrupt(out));
        }
        if out.len().saturating_add(emit) > max_out
            || total_decompressed.saturating_add(emit as u64) > MAX_ARCHIVE_TOTAL_BYTES
        {
            return Err(DecodeErr::LimitExceeded);
        }
        out.extend_from_slice(&(v as u32).to_be_bytes()[..emit]);
        *total_decompressed += emit as u64;
    }
    Ok((out, &input[idx..]))
}

pub(crate) fn decode_run_length<'a>(
    input: &'a [u8],
    max_out: usize,
    enforce_ratio: bool,
    total_decompressed: &mut u64,
) -> Result<(Vec<u8>, &'a [u8]), DecodeErr> {
    let mut out = Vec::new();
    let ratio_base = (input.len() as u64).max(1);
    let mut idx = 0usize;
    while idx < input.len() {
        let len = input[idx];
        idx += 1;
        if len == 128 {
            return Ok((out, &input[idx..]));
        }
        let emit = if len < 128 {
            usize::from(len) + 1
        } else {
            257 - usize::from(len)
        };
        let next_len = out.len().saturating_add(emit);
        let next_total = total_decompressed.saturating_add(emit as u64);
        if next_len > max_out
            || next_total > MAX_ARCHIVE_TOTAL_BYTES
            || (enforce_ratio
                && next_len as u64 >= RATIO_GUARD_MIN_BYTES
                && (next_len as u64) / ratio_base > MAX_COMPRESSION_RATIO)
        {
            return Err(DecodeErr::LimitExceeded);
        }
        if len < 128 {
            let Some(slice) = input.get(idx..idx + emit) else {
                return Err(DecodeErr::Corrupt(out));
            };
            out.extend_from_slice(slice);
            idx += emit;
        } else {
            let Some(&val) = input.get(idx) else {
                return Err(DecodeErr::Corrupt(out));
            };
            idx += 1;
            out.resize(next_len, val);
        }
        *total_decompressed = next_total;
    }
    Ok((out, &[]))
}

pub(crate) fn decode_lzw<'a>(
    input: &'a [u8],
    early_change: bool,
    max_out: usize,
    enforce_ratio: bool,
    total_decompressed: &mut u64,
) -> Result<(Vec<u8>, &'a [u8]), DecodeErr> {
    const CLEAR: usize = 256;
    const EOD: usize = 257;
    let ratio_base = (input.len() as u64).max(1);
    let mut out = Vec::new();
    let mut table: Vec<Vec<u8>> = (0..=255u8).map(|b| vec![b]).collect();
    table.push(Vec::new());
    table.push(Vec::new());
    let mut bit_pos = 0usize;
    let total_bits = input.len().saturating_mul(8);
    let mut code_width = 9usize;
    let mut prev: Option<Vec<u8>> = None;
    let early = usize::from(early_change);

    let read_code = |bit_pos: &mut usize, width: usize| -> Option<usize> {
        if bit_pos.checked_add(width)? > total_bits {
            return None;
        }
        let mut val = 0usize;
        for _ in 0..width {
            let byte = input[*bit_pos / 8];
            let bit = (byte >> (7 - (*bit_pos % 8))) & 1;
            val = (val << 1) | usize::from(bit);
            *bit_pos += 1;
        }
        Some(val)
    };

    while let Some(code) = read_code(&mut bit_pos, code_width) {
        if code == EOD {
            let consumed_bytes = bit_pos.div_ceil(8).min(input.len());
            return Ok((out, &input[consumed_bytes..]));
        }
        if code == CLEAR {
            table.truncate(258);
            code_width = 9;
            prev = None;
            continue;
        }
        let entry = if code < table.len() {
            table[code].clone()
        } else if code == table.len() {
            let Some(ref p) = prev else {
                return Err(DecodeErr::Corrupt(out));
            };
            let mut next = p.clone();
            next.push(p[0]);
            next
        } else {
            return Err(DecodeErr::Corrupt(out));
        };
        let next_len = out.len().saturating_add(entry.len());
        let next_total = total_decompressed.saturating_add(entry.len() as u64);
        if next_len > max_out
            || next_total > MAX_ARCHIVE_TOTAL_BYTES
            || (enforce_ratio
                && next_len as u64 >= RATIO_GUARD_MIN_BYTES
                && (next_len as u64) / ratio_base > MAX_COMPRESSION_RATIO)
        {
            return Err(DecodeErr::LimitExceeded);
        }
        out.extend_from_slice(&entry);
        *total_decompressed = next_total;
        if let Some(ref p) = prev
            && table.len() < 4096
        {
            let mut added = p.clone();
            added.push(entry[0]);
            table.push(added);
            let limit = (1usize << code_width).saturating_sub(early);
            if table.len() >= limit && code_width < 12 {
                code_width += 1;
            }
        }
        prev = Some(entry);
    }
    Err(DecodeErr::Corrupt(out))
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let (a, b, c) = (i32::from(a), i32::from(b), i32::from(c));
    let p = a + b - c;
    let pa = (p - a).abs();
    let pb = (p - b).abs();
    let pc = (p - c).abs();
    if pa <= pb && pa <= pc {
        a as u8
    } else if pb <= pc {
        b as u8
    } else {
        c as u8
    }
}

pub(crate) fn unfilter_png_row(
    filter: u8,
    src: &[u8],
    prev: &[u8],
    dst: &mut [u8],
    bpp: usize,
) -> bool {
    match filter {
        0 => dst.copy_from_slice(src),
        1 => {
            for i in 0..src.len() {
                let left = if i >= bpp { dst[i - bpp] } else { 0 };
                dst[i] = src[i].wrapping_add(left);
            }
        }
        2 => {
            for i in 0..src.len() {
                dst[i] = src[i].wrapping_add(prev[i]);
            }
        }
        3 => {
            for i in 0..src.len() {
                let left = if i >= bpp { u16::from(dst[i - bpp]) } else { 0 };
                let up = u16::from(prev[i]);
                dst[i] = src[i].wrapping_add(((left + up) / 2) as u8);
            }
        }
        4 => {
            for i in 0..src.len() {
                let left = if i >= bpp { dst[i - bpp] } else { 0 };
                let up = prev[i];
                let up_left = if i >= bpp { prev[i - bpp] } else { 0 };
                dst[i] = src[i].wrapping_add(paeth(left, up, up_left));
            }
        }
        _ => return false,
    }
    true
}

pub(crate) fn unfilter_tiff_row(src: &[u8], dst: &mut [u8], colors: usize, bpc: usize) -> bool {
    match bpc {
        8 => {
            for i in 0..src.len() {
                let left = if i >= colors { dst[i - colors] } else { 0 };
                dst[i] = src[i].wrapping_add(left);
            }
            true
        }
        16 => {
            let stride = colors.saturating_mul(2);
            if !src.len().is_multiple_of(2) {
                return false;
            }
            for i in (0..src.len()).step_by(2) {
                let cur = u16::from_be_bytes([src[i], src[i + 1]]);
                let left = if i >= stride {
                    u16::from_be_bytes([dst[i - stride], dst[i - stride + 1]])
                } else {
                    0
                };
                let sum = cur.wrapping_add(left).to_be_bytes();
                dst[i] = sum[0];
                dst[i + 1] = sum[1];
            }
            true
        }
        _ => false,
    }
}

pub(crate) fn apply_predictor(data: &[u8], parms: PredictorParams) -> Option<Vec<u8>> {
    if parms.predictor <= 1 {
        return Some(data.to_vec());
    }
    if parms.colors == 0 || parms.colors > 16 || parms.columns == 0 || parms.bpc == 0 {
        return None;
    }
    let row_bits = parms
        .columns
        .checked_mul(parms.colors)?
        .checked_mul(parms.bpc)?;
    let row_bytes = row_bits.checked_add(7)? / 8;
    if row_bytes == 0 || row_bytes > MAX_PDF_STREAM_BYTES {
        return None;
    }
    if parms.predictor == 2 {
        if !data.len().is_multiple_of(row_bytes) {
            return None;
        }
        let mut out = vec![0u8; data.len()];
        for (src, dst) in data
            .chunks_exact(row_bytes)
            .zip(out.chunks_exact_mut(row_bytes))
        {
            if !unfilter_tiff_row(src, dst, parms.colors, parms.bpc) {
                return None;
            }
        }
        return Some(out);
    }
    if (10..=15).contains(&parms.predictor) {
        let stride = row_bytes.checked_add(1)?;
        if !data.len().is_multiple_of(stride) {
            return None;
        }
        let rows = data.len() / stride;
        let bpp = parms.colors.checked_mul(parms.bpc)?.div_ceil(8).max(1);
        let mut out = vec![0u8; rows.checked_mul(row_bytes)?];
        let mut prev = vec![0u8; row_bytes];
        for r in 0..rows {
            let filter = data[r * stride];
            let src = &data[r * stride + 1..(r + 1) * stride];
            let dst = &mut out[r * row_bytes..(r + 1) * row_bytes];
            if !unfilter_png_row(filter, src, &prev, dst, bpp) {
                return None;
            }
            prev.copy_from_slice(dst);
        }
        return Some(out);
    }
    None
}

/// Decodes a non-image PDF stream's filter chain strictly bounded, scanning trailing slack and
/// every intermediate stage (`HighConfidenceOnly`) before failing closed on corrupt/unsupported stages.
#[allow(clippy::too_many_arguments)] // reason: filter decoder needs object table, ambiguity set, and shared budgets
pub(crate) fn decode_non_image_stream(
    raw: &[u8],
    filters: &[PdfFilter],
    objects: &HashMap<ObjId, Pv>,
    ambiguous: &HashSet<ObjId>,
    dict: &HashMap<String, Pv>,
    member: Option<&str>,
    depth: usize,
    total_decompressed: &mut u64,
) -> Result<Vec<u8>, OutboundUploadViolation> {
    let mut data = raw.to_vec();
    for (stage_idx, &filter) in filters.iter().enumerate() {
        let Ok(parms_dict) = resolve_decode_parms(objects, ambiguous, dict, stage_idx) else {
            scan_bytes_in_scope(&data, SecretMatchScope::AllText, member, 0, true)?;
            return Err(pdf_violation(
                "corrupt_pdf_stream",
                member,
                "unresolved or ambiguous PDF DecodeParms reference",
            ));
        };
        let Ok(parms) = parse_predictor_parms(objects, ambiguous, parms_dict) else {
            scan_bytes_in_scope(&data, SecretMatchScope::AllText, member, 0, true)?;
            return Err(pdf_violation(
                "corrupt_pdf_stream",
                member,
                "unresolved or ambiguous PDF predictor parameters",
            ));
        };
        let decoded = match filter {
            PdfFilter::Crypt => {
                return Err(pdf_violation(
                    "encrypted_pdf",
                    member,
                    "encrypted PDF stream cannot be scanned safely",
                ));
            }
            PdfFilter::FlateDecode => {
                inflate_zlib_bounded(&data, MAX_PDF_STREAM_BYTES, true, total_decompressed)
            }
            PdfFilter::AsciiHexDecode => {
                decode_ascii_hex(&data, MAX_PDF_STREAM_BYTES, total_decompressed)
            }
            PdfFilter::Ascii85Decode => {
                decode_ascii85(&data, MAX_PDF_STREAM_BYTES, total_decompressed)
            }
            PdfFilter::RunLengthDecode => {
                decode_run_length(&data, MAX_PDF_STREAM_BYTES, true, total_decompressed)
            }
            PdfFilter::LzwDecode => decode_lzw(
                &data,
                parms.early_change,
                MAX_PDF_STREAM_BYTES,
                true,
                total_decompressed,
            ),
            PdfFilter::DctDecode
            | PdfFilter::JpxDecode
            | PdfFilter::CcittFaxDecode
            | PdfFilter::Unsupported => {
                scan_bytes_in_scope(&data, SecretMatchScope::AllText, member, 0, true)?;
                return Err(pdf_violation(
                    "unscannable_pdf_stream",
                    member,
                    "unsupported PDF stream filter cannot be scanned safely",
                ));
            }
        };
        let (stage_out, slack) = match decoded {
            Ok((out, slack)) => (out, slack.to_vec()),
            Err(DecodeErr::LimitExceeded) => {
                return Err(pdf_violation(
                    "pdf_limit_exceeded",
                    member,
                    "PDF stream decompression exceeded safe scan budget",
                ));
            }
            Err(DecodeErr::Corrupt(partial)) => {
                if !partial.is_empty() {
                    scan_bytes_in_scope(&partial, SecretMatchScope::AllText, member, 0, true)?;
                }
                scan_bytes_in_scope(&data, SecretMatchScope::AllText, member, 0, true)?;
                return Err(pdf_violation(
                    "corrupt_pdf_stream",
                    member,
                    "corrupt PDF compressed stream cannot be scanned safely",
                ));
            }
        };
        inspect_trailing_slack(&slack, member, depth, total_decompressed)?;
        data = if matches!(filter, PdfFilter::FlateDecode | PdfFilter::LzwDecode)
            && parms.predictor > 1
        {
            match apply_predictor(&stage_out, parms) {
                Some(unfiltered) => unfiltered,
                None => {
                    scan_bytes_in_scope(&stage_out, SecretMatchScope::AllText, member, 0, true)?;
                    return Err(pdf_violation(
                        "corrupt_pdf_stream",
                        member,
                        "invalid PDF stream predictor parameters",
                    ));
                }
            }
        } else {
            stage_out
        };
        if stage_idx + 1 < filters.len() {
            scan_bytes_in_scope(
                &data,
                SecretMatchScope::HighConfidenceOnly,
                member,
                0,
                false,
            )?;
        }
    }
    Ok(data)
}
