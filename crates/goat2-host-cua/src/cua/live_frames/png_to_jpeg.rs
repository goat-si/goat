//! Pure-Rust PNG-to-baseline-JPEG transcoder for cross-OS live preview frames.
//!
//! Windows and Linux `cua-driver` `get_window_state` calls return lossless PNG screenshots while
//! the host live-preview contract (`PreviewFrameMime::ImageJpeg`, `<= 256 KiB`, `<= 480px`) serves
//! bounded baseline JPEGs. This module implements a small, dependency-free RFC 1950/1951 DEFLATE
//! inflater, PNG 1.2 decoder (8-bit Gray/RGB/Palette/GrayAlpha/RGBA, non-interlaced), optional
//! width downscaler, and ITU-T T.81 baseline JFIF 4:4:4 JPEG encoder.

use super::jpeg_encode::encode_baseline_jpeg;

use std::collections::VecDeque;
use std::sync::{Mutex, PoisonError};

use sha2::{Digest, Sha256};

/// Maximum pixel dimension accepted from a capture source (matches `PREVIEW_FRAME_MAX_HEIGHT`).
const MAX_PNG_DIM: u32 = 4_096;
/// Maximum raw uncompressed PNG payload accepted (64 MiB + filter bytes).
const MAX_INFLATE_BYTES: usize = 68 * 1024 * 1024;
/// JPEG quality ladder tried when fitting within `max_bytes`.
const QUALITY_LADDER: [u8; 3] = [75, 55, 35];
/// Recent transcodes kept for reuse (one per live target, a few targets at once).
const MEMO_ENTRIES: usize = 8;
/// Largest PNG kept for reuse; larger screenshots are transcoded every time.
const MEMO_MAX_PNG_BYTES: usize = 8 * 1024 * 1024;

/// A transcode result: the JPEG and its size, or `None` when the PNG could not be transcoded.
type Transcoded = Option<(Vec<u8>, u32, u32)>;

/// One remembered transcode: cryptographic SHA-256 digest + byte length of the PNG input and the
/// bounds it was made from, plus its compact JPEG result (never retaining multi-MiB raw PNGs).
struct MemoEntry {
    png_sha256: [u8; 32],
    png_len: usize,
    max_width: u32,
    max_bytes: usize,
    result: Transcoded,
}

/// Recent PNG-to-JPEG transcodes, newest last. A still window sends the same screenshot on every
/// capture tick, and the same PNG under the same bounds always gives the same JPEG, so the decode,
/// downscale and encode run once per distinct picture. Keying by SHA-256 + byte length avoids
/// retaining up to 64 MiB of raw PNG buffers in memory while staying collision-resistant.
pub(crate) struct TranscodeMemo {
    entries: Mutex<VecDeque<MemoEntry>>,
}

impl TranscodeMemo {
    pub(crate) const fn new() -> Self {
        Self {
            entries: Mutex::new(VecDeque::new()),
        }
    }

    pub(crate) fn clear(&self) {
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }

    /// [`transcode_png_to_jpeg_bounded`], reusing the result of an identical earlier call.
    pub(crate) fn transcode(
        &self,
        png_bytes: &[u8],
        max_width: u32,
        max_bytes: usize,
    ) -> Transcoded {
        if png_bytes.len() > MEMO_MAX_PNG_BYTES {
            return transcode_uncached(png_bytes, max_width, max_bytes);
        }
        let png_sha256: [u8; 32] = Sha256::digest(png_bytes).into();
        let png_len = png_bytes.len();
        {
            let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(at) = entries.iter().position(|entry| {
                entry.max_width == max_width
                    && entry.max_bytes == max_bytes
                    && entry.png_len == png_len
                    && entry.png_sha256 == png_sha256
            }) && let Some(entry) = entries.remove(at)
            {
                let result = entry.result.clone();
                entries.push_back(entry);
                return result;
            }
        }
        // Transcode outside the lock: other targets keep their own hits meanwhile.
        let result = transcode_uncached(png_bytes, max_width, max_bytes);
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        // Another caller may have transcoded the same picture meanwhile: keep one entry.
        if entries.iter().any(|entry| {
            entry.max_width == max_width
                && entry.max_bytes == max_bytes
                && entry.png_len == png_len
                && entry.png_sha256 == png_sha256
        }) {
            return result;
        }
        if entries.len() >= MEMO_ENTRIES {
            entries.pop_front();
        }
        entries.push_back(MemoEntry {
            png_sha256,
            png_len,
            max_width,
            max_bytes,
            result: result.clone(),
        });
        result
    }
}

/// The host's shared transcode memo (live preview capture loops of every target).
static TRANSCODE_MEMO: TranscodeMemo = TranscodeMemo::new();

/// Clears the shared live-frame transcode memo when capture stops or disconnects.
pub(crate) fn clear_transcode_memo() {
    TRANSCODE_MEMO.clear();
}

/// Decoded 8-bit RGB image (3 bytes per pixel, row-major).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RgbImage {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// Transcodes a PNG screenshot into a baseline JFIF JPEG bounded by `max_width` and `max_bytes`.
///
/// Returns `Some((jpeg_bytes, width, height))` on success, or `None` if the input is invalid,
/// unsupported, or cannot fit within `max_bytes`. An unchanged screenshot reuses its earlier
/// result ([`TranscodeMemo`]).
pub(crate) fn transcode_png_to_jpeg_bounded(
    png_bytes: &[u8],
    max_width: u32,
    max_bytes: usize,
) -> Transcoded {
    TRANSCODE_MEMO.transcode(png_bytes, max_width, max_bytes)
}

fn transcode_uncached(png_bytes: &[u8], max_width: u32, max_bytes: usize) -> Transcoded {
    if max_width == 0 || max_bytes < 4 {
        return None;
    }
    #[cfg(test)]
    tests::note_transcode();
    let decoded = decode_png_rgb(png_bytes)?;
    let image = if decoded.width > max_width {
        downscale_to_max_width(&decoded, max_width)?
    } else {
        decoded
    };
    for &quality in &QUALITY_LADDER {
        let jpeg = encode_baseline_jpeg(&image, quality);
        if jpeg.len() <= max_bytes && jpeg.starts_with(&[0xFF, 0xD8]) {
            return Some((jpeg, image.width, image.height));
        }
    }
    None
}

/// Downscales an RGB image proportionally so `width <= max_width` using nearest/box sampling.
fn downscale_to_max_width(src: &RgbImage, max_width: u32) -> Option<RgbImage> {
    if src.width == 0 || src.height == 0 || max_width == 0 {
        return None;
    }
    if src.width <= max_width {
        return Some(src.clone());
    }
    let dst_w = max_width;
    let dst_h = ((u64::from(src.height) * u64::from(dst_w) + u64::from(src.width) / 2)
        / u64::from(src.width))
    .max(1) as u32;
    let mut pixels = vec![0u8; (dst_w as usize) * (dst_h as usize) * 3];
    for dy in 0..dst_h {
        let y0 = (u64::from(dy) * u64::from(src.height) / u64::from(dst_h)) as u32;
        let y1 = (u64::from(dy + 1) * u64::from(src.height))
            .div_ceil(u64::from(dst_h))
            .min(u64::from(src.height))
            .max(u64::from(y0 + 1)) as u32;
        for dx in 0..dst_w {
            let x0 = (u64::from(dx) * u64::from(src.width) / u64::from(dst_w)) as u32;
            let x1 = (u64::from(dx + 1) * u64::from(src.width))
                .div_ceil(u64::from(dst_w))
                .min(u64::from(src.width))
                .max(u64::from(x0 + 1)) as u32;
            let mut r_sum = 0u64;
            let mut g_sum = 0u64;
            let mut b_sum = 0u64;
            let mut count = 0u64;
            for sy in y0..y1 {
                let row_off = (sy as usize) * (src.width as usize) * 3;
                for sx in x0..x1 {
                    let off = row_off + (sx as usize) * 3;
                    r_sum += u64::from(src.pixels[off]);
                    g_sum += u64::from(src.pixels[off + 1]);
                    b_sum += u64::from(src.pixels[off + 2]);
                    count += 1;
                }
            }
            let dst_off = ((dy as usize) * (dst_w as usize) + (dx as usize)) * 3;
            pixels[dst_off] = (r_sum / count) as u8;
            pixels[dst_off + 1] = (g_sum / count) as u8;
            pixels[dst_off + 2] = (b_sum / count) as u8;
        }
    }
    Some(RgbImage {
        width: dst_w,
        height: dst_h,
        pixels,
    })
}

/// Decodes a non-interlaced 8-bit PNG into contiguous RGB8 pixels.
pub(crate) fn decode_png_rgb(bytes: &[u8]) -> Option<RgbImage> {
    const PNG_SIG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if bytes.len() < 33 || !bytes.starts_with(PNG_SIG) {
        return None;
    }
    let mut pos = 8usize;
    let mut width = 0u32;
    let mut height = 0u32;
    let mut color_type = 0u8;
    let mut seen_ihdr = false;
    let mut palette: Vec<[u8; 3]> = Vec::new();
    let mut idat = Vec::new();

    while pos + 12 <= bytes.len() {
        let len = u32::from_be_bytes(bytes[pos..pos + 4].try_into().ok()?) as usize;
        let kind = &bytes[pos + 4..pos + 8];
        let data_start = pos + 8;
        let data_end = data_start.checked_add(len)?;
        let crc_end = data_end.checked_add(4)?;
        if crc_end > bytes.len() {
            return None;
        }
        let chunk = &bytes[data_start..data_end];
        match kind {
            b"IHDR" => {
                if seen_ihdr || chunk.len() != 13 {
                    return None;
                }
                width = u32::from_be_bytes(chunk[0..4].try_into().ok()?);
                height = u32::from_be_bytes(chunk[4..8].try_into().ok()?);
                let bit_depth = chunk[8];
                color_type = chunk[9];
                let compression = chunk[10];
                let filter = chunk[11];
                let interlace = chunk[12];
                if width == 0
                    || height == 0
                    || width > MAX_PNG_DIM
                    || height > MAX_PNG_DIM
                    || bit_depth != 8
                    || compression != 0
                    || filter != 0
                    || interlace != 0
                {
                    return None;
                }
                seen_ihdr = true;
            }
            b"PLTE" => {
                if !chunk.len().is_multiple_of(3) || chunk.len() > 256 * 3 {
                    return None;
                }
                palette.clear();
                for rgb in chunk.chunks_exact(3) {
                    palette.push([rgb[0], rgb[1], rgb[2]]);
                }
            }
            b"IDAT" => {
                if !seen_ihdr {
                    return None;
                }
                idat.extend_from_slice(chunk);
            }
            b"IEND" => break,
            _ => {}
        }
        pos = crc_end;
    }

    if !seen_ihdr || idat.is_empty() {
        return None;
    }
    let bpp: usize = match color_type {
        0 => 1, // Grayscale
        2 => 3, // Truecolor RGB
        3 => 1, // Indexed palette
        4 => 2, // Grayscale + Alpha
        6 => 4, // Truecolor RGBA
        _ => return None,
    };
    if color_type == 3 && palette.is_empty() {
        return None;
    }

    let row_bytes = (width as usize).checked_mul(bpp)?;
    let expected_raw = row_bytes.checked_add(1)?.checked_mul(height as usize)?;
    if expected_raw > MAX_INFLATE_BYTES {
        return None;
    }

    let raw = inflate_zlib(&idat, expected_raw)?;
    if raw.len() != expected_raw {
        return None;
    }

    let mut prev = vec![0u8; row_bytes];
    let mut curr = vec![0u8; row_bytes];
    let mut pixels = Vec::with_capacity((width as usize) * (height as usize) * 3);
    let stride = row_bytes + 1;

    for row in 0..(height as usize) {
        let base = row * stride;
        let filter_type = raw[base];
        let src_row = &raw[base + 1..base + stride];
        match filter_type {
            0 => curr.copy_from_slice(src_row),
            1 => {
                for i in 0..row_bytes {
                    let left = if i >= bpp { curr[i - bpp] } else { 0 };
                    curr[i] = src_row[i].wrapping_add(left);
                }
            }
            2 => {
                for i in 0..row_bytes {
                    curr[i] = src_row[i].wrapping_add(prev[i]);
                }
            }
            3 => {
                for i in 0..row_bytes {
                    let left = if i >= bpp {
                        u16::from(curr[i - bpp])
                    } else {
                        0
                    };
                    let up = u16::from(prev[i]);
                    curr[i] = src_row[i].wrapping_add(((left + up) >> 1) as u8);
                }
            }
            4 => {
                for i in 0..row_bytes {
                    let left = if i >= bpp { curr[i - bpp] } else { 0 };
                    let up = prev[i];
                    let up_left = if i >= bpp { prev[i - bpp] } else { 0 };
                    curr[i] = src_row[i].wrapping_add(paeth_predictor(left, up, up_left));
                }
            }
            _ => return None,
        }

        match color_type {
            0 => {
                for &g in &curr {
                    pixels.extend_from_slice(&[g, g, g]);
                }
            }
            2 => pixels.extend_from_slice(&curr),
            3 => {
                for &idx in &curr {
                    let rgb = *palette.get(usize::from(idx))?;
                    pixels.extend_from_slice(&rgb);
                }
            }
            4 => {
                for ga in curr.chunks_exact(2) {
                    pixels.extend_from_slice(&[ga[0], ga[0], ga[0]]);
                }
            }
            6 => {
                for rgba in curr.chunks_exact(4) {
                    pixels.extend_from_slice(&[rgba[0], rgba[1], rgba[2]]);
                }
            }
            _ => return None,
        }
        std::mem::swap(&mut prev, &mut curr);
    }

    Some(RgbImage {
        width,
        height,
        pixels,
    })
}

#[inline]
fn paeth_predictor(a: u8, b: u8, c: u8) -> u8 {
    let ai = i32::from(a);
    let bi = i32::from(b);
    let ci = i32::from(c);
    let p = ai + bi - ci;
    let pa = (p - ai).abs();
    let pb = (p - bi).abs();
    let pc = (p - ci).abs();
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

// ── RFC 1950 zlib + RFC 1951 DEFLATE inflater ─────────────────────────────

struct BitReader<'a> {
    data: &'a [u8],
    byte_pos: usize,
    bit_buf: u32,
    bit_count: u8,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            byte_pos: 0,
            bit_buf: 0,
            bit_count: 0,
        }
    }

    fn read_bits(&mut self, n: u8) -> Option<u32> {
        while self.bit_count < n {
            let b = *self.data.get(self.byte_pos)?;
            self.byte_pos += 1;
            self.bit_buf |= u32::from(b) << self.bit_count;
            self.bit_count += 8;
        }
        let val = self.bit_buf & ((1u32 << n) - 1);
        self.bit_buf >>= n;
        self.bit_count -= n;
        Some(val)
    }

    fn align_byte(&mut self) {
        let discard = self.bit_count % 8;
        if discard > 0 {
            self.bit_buf >>= discard;
            self.bit_count -= discard;
        }
    }

    fn read_aligned_u16_le(&mut self) -> Option<u16> {
        let lo = self.read_bits(8)? as u16;
        let hi = self.read_bits(8)? as u16;
        Some(lo | (hi << 8))
    }

    fn read_aligned_bytes(&mut self, len: usize, out: &mut Vec<u8>) -> Option<()> {
        let mut remaining = len;
        while remaining > 0 && self.bit_count >= 8 {
            out.push((self.bit_buf & 0xFF) as u8);
            self.bit_buf >>= 8;
            self.bit_count -= 8;
            remaining -= 1;
        }
        let end = self.byte_pos.checked_add(remaining)?;
        let slice = self.data.get(self.byte_pos..end)?;
        out.extend_from_slice(slice);
        self.byte_pos = end;
        Some(())
    }
}

struct HuffmanTable {
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl HuffmanTable {
    fn from_lengths(lengths: &[u8]) -> Option<Self> {
        let mut counts = [0u16; 16];
        for &len in lengths {
            if usize::from(len) >= counts.len() {
                return None;
            }
            if len > 0 {
                counts[usize::from(len)] += 1;
            }
        }
        let mut offsets = [0usize; 16];
        let mut total = 0usize;
        for bits in 1..16 {
            offsets[bits] = total;
            total += usize::from(counts[bits]);
        }
        let mut symbols = vec![0u16; total];
        for (sym, &len) in lengths.iter().enumerate() {
            if len > 0 {
                let idx = offsets[usize::from(len)];
                symbols[idx] = sym as u16;
                offsets[usize::from(len)] += 1;
            }
        }
        Some(Self { counts, symbols })
    }

    fn decode(&self, br: &mut BitReader<'_>) -> Option<u16> {
        let mut code = 0i32;
        let mut first = 0i32;
        let mut index = 0usize;
        for len in 1..16 {
            code |= br.read_bits(1)? as i32;
            let count = i32::from(self.counts[len]);
            if code - count < first {
                return self.symbols.get(index + (code - first) as usize).copied();
            }
            index += count as usize;
            first = (first + count) << 1;
            code <<= 1;
        }
        None
    }
}

fn inflate_zlib(input: &[u8], max_out: usize) -> Option<Vec<u8>> {
    if input.len() < 6 {
        return None;
    }
    let cmf = input[0];
    let flg = input[1];
    if (cmf & 0x0F) != 8 || (cmf >> 4) > 7 || (flg & 0x20) != 0 {
        return None;
    }
    if ((u16::from(cmf) << 8) | u16::from(flg)) % 31 != 0 {
        return None;
    }
    inflate_deflate(&input[2..], max_out)
}

fn inflate_deflate(input: &[u8], max_out: usize) -> Option<Vec<u8>> {
    const LEN_BASE: [u16; 29] = [
        3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115,
        131, 163, 195, 227, 258,
    ];
    const LEN_EXTRA: [u8; 29] = [
        0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
    ];
    const DIST_BASE: [u16; 30] = [
        1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
        2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
    ];
    const DIST_EXTRA: [u8; 30] = [
        0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12,
        13, 13,
    ];
    const CL_ORDER: [usize; 19] = [
        16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
    ];

    let mut br = BitReader::new(input);
    let mut out = Vec::with_capacity(max_out.min(262_144));

    loop {
        let bfinal = br.read_bits(1)?;
        let btype = br.read_bits(2)?;
        match btype {
            0 => {
                br.align_byte();
                let len = br.read_aligned_u16_le()?;
                let nlen = br.read_aligned_u16_le()?;
                if len != !nlen {
                    return None;
                }
                if out.len().checked_add(usize::from(len))? > max_out {
                    return None;
                }
                br.read_aligned_bytes(usize::from(len), &mut out)?;
            }
            1 | 2 => {
                let (lit_table, dist_table) = if btype == 1 {
                    let mut lit_lens = [0u8; 288];
                    lit_lens[..=143].fill(8);
                    lit_lens[144..=255].fill(9);
                    lit_lens[256..=279].fill(7);
                    lit_lens[280..=287].fill(8);
                    let dist_lens = [5u8; 32];
                    (
                        HuffmanTable::from_lengths(&lit_lens)?,
                        HuffmanTable::from_lengths(&dist_lens)?,
                    )
                } else {
                    let hlit = br.read_bits(5)? as usize + 257;
                    let hdist = br.read_bits(5)? as usize + 1;
                    let hclen = br.read_bits(4)? as usize + 4;
                    if hlit > 286 || hdist > 30 {
                        return None;
                    }
                    let mut cl_lens = [0u8; 19];
                    for &slot in &CL_ORDER[..hclen] {
                        cl_lens[slot] = br.read_bits(3)? as u8;
                    }
                    let cl_table = HuffmanTable::from_lengths(&cl_lens)?;
                    let total = hlit + hdist;
                    let mut lengths = Vec::with_capacity(total);
                    while lengths.len() < total {
                        let sym = cl_table.decode(&mut br)?;
                        match sym {
                            0..=15 => lengths.push(sym as u8),
                            16 => {
                                let prev = *lengths.last()?;
                                let repeat = br.read_bits(2)? as usize + 3;
                                for _ in 0..repeat {
                                    lengths.push(prev);
                                }
                            }
                            17 => {
                                let repeat = br.read_bits(3)? as usize + 3;
                                lengths.resize(lengths.len() + repeat, 0);
                            }
                            18 => {
                                let repeat = br.read_bits(7)? as usize + 11;
                                lengths.resize(lengths.len() + repeat, 0);
                            }
                            _ => return None,
                        }
                    }
                    if lengths.len() != total {
                        return None;
                    }
                    (
                        HuffmanTable::from_lengths(&lengths[..hlit])?,
                        HuffmanTable::from_lengths(&lengths[hlit..])?,
                    )
                };

                loop {
                    let sym = lit_table.decode(&mut br)?;
                    match sym {
                        0..=255 => {
                            if out.len() >= max_out {
                                return None;
                            }
                            out.push(sym as u8);
                        }
                        256 => break,
                        257..=285 => {
                            let idx = usize::from(sym - 257);
                            let length =
                                usize::from(LEN_BASE[idx]) + br.read_bits(LEN_EXTRA[idx])? as usize;
                            let dsym = usize::from(dist_table.decode(&mut br)?);
                            if dsym >= DIST_BASE.len() {
                                return None;
                            }
                            let dist = usize::from(DIST_BASE[dsym])
                                + br.read_bits(DIST_EXTRA[dsym])? as usize;
                            if dist == 0 || dist > out.len() || out.len() + length > max_out {
                                return None;
                            }
                            for _ in 0..length {
                                let b = out[out.len() - dist];
                                out.push(b);
                            }
                        }
                        _ => return None,
                    }
                }
            }
            _ => return None,
        }
        if bfinal != 0 {
            break;
        }
    }
    Some(out)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::cua::driver::image_size;
    use std::cell::Cell;

    thread_local! {
        static TRANSCODES: Cell<usize> = const { Cell::new(0) };
    }

    /// Counts one real decode-and-encode on this thread.
    pub(super) fn note_transcode() {
        TRANSCODES.with(|count| count.set(count.get() + 1));
    }

    fn take_transcodes() -> usize {
        TRANSCODES.with(|count| count.replace(0))
    }

    #[test]
    fn an_unchanged_screenshot_is_transcoded_once() {
        let memo = TranscodeMemo::new();
        let still = make_test_png_rgba(203, 61, 2);
        let changed = make_test_png_rgba(203, 61, 4);
        take_transcodes();
        let first = memo.transcode(&still, 480, 256 * 1024).unwrap();
        let again = memo.transcode(&still, 480, 256 * 1024).unwrap();
        assert_eq!(first, again, "a reused JPEG is the same JPEG");
        assert_eq!(
            take_transcodes(),
            1,
            "the unchanged screenshot is decoded and encoded once"
        );
        // Other pixels or other bounds are a new transcode.
        assert!(memo.transcode(&changed, 480, 256 * 1024).is_some());
        let narrow = memo.transcode(&still, 100, 256 * 1024).unwrap();
        assert_eq!((narrow.1, narrow.2), (100, 30));
        assert_eq!(take_transcodes(), 2);
        // The host's capture path goes through the shared memo and answers the same JPEG.
        assert_eq!(
            transcode_png_to_jpeg_bounded(&still, 480, 256 * 1024),
            Some(first)
        );
    }

    #[test]
    fn transcode_memo_keeps_the_recent_pictures_and_never_mixes_them_up() {
        let memo = TranscodeMemo::new();
        let pngs: Vec<Vec<u8>> = (0..=MEMO_ENTRIES as u32)
            .map(|n| make_test_png_rgba(8 + n, 8, 0))
            .collect();
        take_transcodes();
        let results: Vec<_> = pngs
            .iter()
            .map(|png| memo.transcode(png, 480, 256 * 1024))
            .collect();
        assert_eq!(take_transcodes(), pngs.len());
        // The newest MEMO_ENTRIES are hits, each with its own picture.
        for (png, result) in pngs.iter().zip(&results).skip(1) {
            assert_eq!(&memo.transcode(png, 480, 256 * 1024), result);
        }
        assert_eq!(take_transcodes(), 0);
        // The oldest was evicted; an invalid PNG is remembered as `None`.
        assert_eq!(memo.transcode(&pngs[0], 480, 256 * 1024), results[0]);
        assert_eq!(take_transcodes(), 1);
        assert_eq!(memo.transcode(b"not a png at all", 480, 256 * 1024), None);
        assert_eq!(memo.transcode(b"not a png at all", 480, 256 * 1024), None);
        assert_eq!(take_transcodes(), 1);
        memo.clear();
        assert_eq!(memo.transcode(&pngs[1], 480, 256 * 1024), results[1]);
        assert_eq!(take_transcodes(), 1, "clear drops cached transcodes");
    }

    fn crc32(bytes: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &b in bytes {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = if crc & 1 != 0 {
                    (crc >> 1) ^ 0xEDB8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }

    fn adler32(bytes: &[u8]) -> u32 {
        let mut s1 = 1u32;
        let mut s2 = 0u32;
        for &b in bytes {
            s1 = (s1 + u32::from(b)) % 65_521;
            s2 = (s2 + s1) % 65_521;
        }
        (s2 << 16) | s1
    }

    fn push_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        let mut crc_input = Vec::with_capacity(4 + data.len());
        crc_input.extend_from_slice(kind);
        crc_input.extend_from_slice(data);
        out.extend_from_slice(&crc32(&crc_input).to_be_bytes());
    }

    fn zlib_stored(raw: &[u8]) -> Vec<u8> {
        let mut z = vec![0x78, 0x01];
        let mut offset = 0usize;
        while offset < raw.len() || offset == 0 {
            let end = (offset + 65_535).min(raw.len());
            let chunk = &raw[offset..end];
            let is_final = end == raw.len();
            z.push(u8::from(is_final));
            let len = chunk.len() as u16;
            z.extend_from_slice(&len.to_le_bytes());
            z.extend_from_slice(&(!len).to_le_bytes());
            z.extend_from_slice(chunk);
            offset = end;
            if is_final {
                break;
            }
        }
        z.extend_from_slice(&adler32(raw).to_be_bytes());
        z
    }

    pub(crate) fn make_test_png_rgba(width: u32, height: u32, filter_type: u8) -> Vec<u8> {
        let mut raw = Vec::new();
        let row_bytes = (width as usize) * 4;
        let mut prev = vec![0u8; row_bytes];
        for y in 0..height {
            let mut row = Vec::with_capacity(row_bytes);
            for x in 0..width {
                row.push(((x * 7 + y * 3) & 0xFF) as u8);
                row.push(((x * 3 + y * 11) & 0xFF) as u8);
                row.push(((x + y * 5) & 0xFF) as u8);
                row.push(255);
            }
            raw.push(filter_type);
            match filter_type {
                0 => raw.extend_from_slice(&row),
                1 => {
                    for i in 0..row_bytes {
                        let left = if i >= 4 { row[i - 4] } else { 0 };
                        raw.push(row[i].wrapping_sub(left));
                    }
                }
                2 => {
                    for i in 0..row_bytes {
                        raw.push(row[i].wrapping_sub(prev[i]));
                    }
                }
                3 => {
                    for i in 0..row_bytes {
                        let left = if i >= 4 { u16::from(row[i - 4]) } else { 0 };
                        let up = u16::from(prev[i]);
                        raw.push(row[i].wrapping_sub(((left + up) >> 1) as u8));
                    }
                }
                4 => {
                    for i in 0..row_bytes {
                        let left = if i >= 4 { row[i - 4] } else { 0 };
                        let up = prev[i];
                        let up_left = if i >= 4 { prev[i - 4] } else { 0 };
                        raw.push(row[i].wrapping_sub(paeth_predictor(left, up, up_left)));
                    }
                }
                _ => unreachable!(),
            }
            prev = row;
        }
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut ihdr = Vec::with_capacity(13);
        ihdr.extend_from_slice(&width.to_be_bytes());
        ihdr.extend_from_slice(&height.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        push_chunk(&mut png, b"IHDR", &ihdr);
        push_chunk(&mut png, b"IDAT", &zlib_stored(&raw));
        push_chunk(&mut png, b"IEND", &[]);
        png
    }

    #[test]
    fn decodes_all_five_png_scanline_filters_and_encodes_valid_jfif_jpeg() {
        for filter in 0..=4 {
            let png = make_test_png_rgba(32, 24, filter);
            let (jpeg, w, h) = transcode_png_to_jpeg_bounded(&png, 480, 256 * 1024)
                .expect("png should transcode cleanly");
            assert_eq!((w, h), (32, 24), "filter {filter}");
            assert!(jpeg.starts_with(&[0xFF, 0xD8]), "missing SOI");
            assert!(jpeg.ends_with(&[0xFF, 0xD9]), "missing EOI");
            assert_eq!(image_size(&jpeg), Some((32, 24)), "SOF0 dimensions");
        }
    }

    #[test]
    fn downscales_wide_png_to_requested_max_width_and_honors_byte_cap() {
        let png = make_test_png_rgba(640, 320, 4);
        let (jpeg, w, h) = transcode_png_to_jpeg_bounded(&png, 320, 256 * 1024)
            .expect("wide png should downscale and transcode");
        assert_eq!((w, h), (320, 160));
        assert_eq!(image_size(&jpeg), Some((320, 160)));
        assert!(jpeg.len() <= 256 * 1024);
    }

    #[test]
    fn rejects_invalid_or_truncated_png() {
        assert!(transcode_png_to_jpeg_bounded(b"not a png", 480, 256 * 1024).is_none());
        let png = make_test_png_rgba(16, 16, 0);
        assert!(transcode_png_to_jpeg_bounded(&png[..20], 480, 256 * 1024).is_none());
    }

    #[test]
    fn decodes_fixed_and_dynamic_huffman_zlib_png_payloads() {
        // 4x4 RGBA gradient `[(x*60, y*60, (x+y)*30, 255)]` compressed with fixed & dynamic DEFLATE.
        const FIXED_IDAT: &[u8] = &[
            120, 1, 99, 96, 96, 96, 248, 111, 195, 32, 247, 191, 130, 193, 230, 255, 22, 134, 168,
            255, 12, 12, 54, 114, 255, 109, 108, 108, 254, 87, 216, 68, 253, 223, 98, 83, 1, 20,
            168, 176, 249, 111, 83, 17, 245, 191, 162, 162, 226, 255, 150, 138, 105, 64, 129, 45,
            81, 255, 109, 182, 84, 252, 175, 216, 50, 237, 255, 150, 45, 91, 254, 3, 0, 184, 241,
            32, 209,
        ];
        const DYNAMIC_IDAT: &[u8] = &[
            120, 156, 13, 200, 65, 1, 0, 48, 12, 2, 49, 148, 84, 9, 74, 170, 4, 37, 83, 130, 191,
            91, 243, 140, 36, 97, 13, 145, 169, 22, 201, 131, 109, 226, 165, 206, 69, 140, 179, 36,
            161, 121, 23, 93, 220, 144, 62, 218, 242, 1, 184, 241, 32, 209,
        ];
        let mut expected_rgb = Vec::with_capacity(4 * 4 * 3);
        for y in 0..4u8 {
            for x in 0..4u8 {
                expected_rgb.extend_from_slice(&[x * 60, y * 60, (x + y) * 30]);
            }
        }
        for (label, idat) in [("fixed", FIXED_IDAT), ("dynamic", DYNAMIC_IDAT)] {
            let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
            let mut ihdr = Vec::with_capacity(13);
            ihdr.extend_from_slice(&4u32.to_be_bytes());
            ihdr.extend_from_slice(&4u32.to_be_bytes());
            ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
            push_chunk(&mut png, b"IHDR", &ihdr);
            push_chunk(&mut png, b"IDAT", idat);
            push_chunk(&mut png, b"IEND", &[]);

            let rgb = decode_png_rgb(&png).unwrap_or_else(|| panic!("{label} PNG decode failed"));
            assert_eq!((rgb.width, rgb.height), (4, 4), "{label} dims");
            assert_eq!(rgb.pixels, expected_rgb, "{label} RGB pixels");

            let (jpeg, w, h) = transcode_png_to_jpeg_bounded(&png, 480, 256 * 1024)
                .unwrap_or_else(|| panic!("{label} JPEG transcode failed"));
            assert_eq!((w, h), (4, 4));
            assert_eq!(image_size(&jpeg), Some((4, 4)));
        }
    }
}
