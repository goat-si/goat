//! ITU-T T.4 (Group 3 1D) and T.6 (Group 4 2D) CCITT fax decoder and validator for
//! `/Subtype /Image` `/Filter /CCITTFaxDecode` PDF streams.

use goat2_secret_redaction::SecretMatchScope;

use crate::outbound_upload_archive::MAX_ARCHIVE_TOTAL_BYTES;
use crate::outbound_upload_guard::{OutboundUploadViolation, scan_bytes_in_scope};
use crate::outbound_upload_pdf_filters::{
    CcittParams, IMAGE_SCAN_CHUNK, IMAGE_SCAN_OVERLAP, ImageSpec, MAX_PDF_IMAGE_BYTES,
    check_embedded_container_prefix, inspect_trailing_slack, pdf_violation,
};
use crate::outbound_upload_pdf_syntax::PdfBudget;

// ITU-T T.4 / T.6 CCITT Huffman tables: `(code, bit_length)` indexed by run value.
const WHITE_TERM: [(u16, u8); 64] = [
    (0x35, 8),
    (0x07, 6),
    (0x07, 4),
    (0x08, 4),
    (0x0B, 4),
    (0x0C, 4),
    (0x0E, 4),
    (0x0F, 4),
    (0x13, 5),
    (0x14, 5),
    (0x07, 5),
    (0x08, 5),
    (0x08, 6),
    (0x03, 6),
    (0x34, 6),
    (0x35, 6),
    (0x2A, 6),
    (0x2B, 6),
    (0x27, 7),
    (0x0C, 7),
    (0x08, 7),
    (0x17, 7),
    (0x03, 7),
    (0x04, 7),
    (0x28, 7),
    (0x2B, 7),
    (0x13, 7),
    (0x24, 7),
    (0x18, 7),
    (0x02, 8),
    (0x03, 8),
    (0x1A, 8),
    (0x1B, 8),
    (0x12, 8),
    (0x13, 8),
    (0x14, 8),
    (0x15, 8),
    (0x16, 8),
    (0x17, 8),
    (0x28, 8),
    (0x29, 8),
    (0x2A, 8),
    (0x2B, 8),
    (0x2C, 8),
    (0x2D, 8),
    (0x04, 8),
    (0x05, 8),
    (0x0A, 8),
    (0x0B, 8),
    (0x52, 8),
    (0x53, 8),
    (0x54, 8),
    (0x55, 8),
    (0x24, 8),
    (0x25, 8),
    (0x58, 8),
    (0x59, 8),
    (0x5A, 8),
    (0x5B, 8),
    (0x4A, 8),
    (0x4B, 8),
    (0x32, 8),
    (0x33, 8),
    (0x34, 8),
];
const WHITE_MAKEUP: [(u16, u8); 27] = [
    (0x1B, 5),
    (0x12, 5),
    (0x17, 6),
    (0x37, 7),
    (0x36, 8),
    (0x37, 8),
    (0x64, 8),
    (0x65, 8),
    (0x68, 8),
    (0x67, 8),
    (0xCC, 9),
    (0xCD, 9),
    (0xD2, 9),
    (0xD3, 9),
    (0xD4, 9),
    (0xD5, 9),
    (0xD6, 9),
    (0xD7, 9),
    (0xD8, 9),
    (0xD9, 9),
    (0xDA, 9),
    (0xDB, 9),
    (0x98, 9),
    (0x99, 9),
    (0x9A, 9),
    (0x18, 6),
    (0x9B, 9),
];
const SHARED_MAKEUP: [(u16, u8); 13] = [
    (0x08, 11),
    (0x0C, 11),
    (0x0D, 11),
    (0x12, 12),
    (0x13, 12),
    (0x14, 12),
    (0x15, 12),
    (0x16, 12),
    (0x17, 12),
    (0x1C, 12),
    (0x1D, 12),
    (0x1E, 12),
    (0x1F, 12),
];
const BLACK_TERM: [(u16, u8); 64] = [
    (0x37, 10),
    (0x02, 3),
    (0x03, 2),
    (0x02, 2),
    (0x03, 3),
    (0x03, 4),
    (0x02, 4),
    (0x03, 5),
    (0x05, 6),
    (0x04, 6),
    (0x04, 7),
    (0x05, 7),
    (0x07, 7),
    (0x04, 8),
    (0x07, 8),
    (0x18, 9),
    (0x17, 10),
    (0x18, 10),
    (0x08, 10),
    (0x67, 11),
    (0x68, 11),
    (0x6C, 11),
    (0x37, 11),
    (0x28, 11),
    (0x17, 11),
    (0x18, 11),
    (0xCA, 12),
    (0xCB, 12),
    (0xCC, 12),
    (0xCD, 12),
    (0x68, 12),
    (0x69, 12),
    (0x6A, 12),
    (0x6B, 12),
    (0xD2, 12),
    (0xD3, 12),
    (0xD4, 12),
    (0xD5, 12),
    (0xD6, 12),
    (0xD7, 12),
    (0x6C, 12),
    (0x6D, 12),
    (0xDA, 12),
    (0xDB, 12),
    (0x54, 12),
    (0x55, 12),
    (0x56, 12),
    (0x57, 12),
    (0x64, 12),
    (0x65, 12),
    (0x52, 12),
    (0x53, 12),
    (0x24, 12),
    (0x37, 12),
    (0x38, 12),
    (0x27, 12),
    (0x28, 12),
    (0x58, 12),
    (0x59, 12),
    (0x2B, 12),
    (0x2C, 12),
    (0x5A, 12),
    (0x66, 12),
    (0x67, 12),
];
const BLACK_MAKEUP: [(u16, u8); 27] = [
    (0x0F, 10),
    (0xC8, 12),
    (0xC9, 12),
    (0x5B, 12),
    (0x33, 12),
    (0x34, 12),
    (0x35, 12),
    (0x6C, 13),
    (0x6D, 13),
    (0x4A, 13),
    (0x4B, 13),
    (0x4C, 13),
    (0x4D, 13),
    (0x72, 13),
    (0x73, 13),
    (0x74, 13),
    (0x75, 13),
    (0x76, 13),
    (0x77, 13),
    (0x52, 13),
    (0x53, 13),
    (0x54, 13),
    (0x55, 13),
    (0x5A, 13),
    (0x5B, 13),
    (0x64, 13),
    (0x65, 13),
];

struct BitReader<'a> {
    bytes: &'a [u8],
    bit_pos: usize,
}

impl<'a> BitReader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, bit_pos: 0 }
    }
    fn total_bits(&self) -> usize {
        self.bytes.len().saturating_mul(8)
    }
    fn next_bit(&mut self) -> Option<u8> {
        if self.bit_pos >= self.total_bits() {
            return None;
        }
        let b = (self.bytes[self.bit_pos / 8] >> (7 - (self.bit_pos % 8))) & 1;
        self.bit_pos += 1;
        Some(b)
    }
    fn align_byte(&mut self) {
        let rem = self.bit_pos % 8;
        if rem != 0 {
            self.bit_pos += 8 - rem;
        }
    }
    fn read_run(&mut self, white: bool) -> Option<usize> {
        let term = if white { &WHITE_TERM } else { &BLACK_TERM };
        let makeup = if white { &WHITE_MAKEUP } else { &BLACK_MAKEUP };
        let mut total = 0usize;
        loop {
            let mut code = 0u16;
            let mut matched: Option<(usize, bool)> = None;
            for len in 1..=13u8 {
                let bit = self.next_bit()?;
                code = (code << 1) | u16::from(bit);
                if let Some(v) = term.iter().position(|&(c, l)| l == len && c == code) {
                    matched = Some((v, false));
                    break;
                }
                if let Some(i) = makeup.iter().position(|&(c, l)| l == len && c == code) {
                    matched = Some(((i + 1) * 64, true));
                    break;
                }
                if let Some(i) = SHARED_MAKEUP
                    .iter()
                    .position(|&(c, l)| l == len && c == code)
                {
                    matched = Some((1792 + i * 64, true));
                    break;
                }
            }
            let (val, is_makeup) = matched?;
            total = total.checked_add(val)?;
            if !is_makeup {
                return Some(total);
            }
        }
    }
    fn read_2d_mode(&mut self) -> Option<i8> {
        let mut code = 0u16;
        for len in 1..=12u8 {
            let bit = self.next_bit()?;
            code = (code << 1) | u16::from(bit);
            match (len, code) {
                (1, 0b1) => return Some(0),
                (3, 0b011) => return Some(1),
                (3, 0b010) => return Some(-1),
                (3, 0b001) => return Some(11),
                (4, 0b0001) => return Some(10),
                (6, 0b000011) => return Some(2),
                (6, 0b000010) => return Some(-2),
                (7, 0b0000011) => return Some(3),
                (7, 0b0000010) => return Some(-3),
                (12, 0b000000000001) => return Some(12),
                _ => {}
            }
        }
        None
    }
    fn consume_eol(&mut self) -> bool {
        let mut zeros = 0usize;
        while let Some(b) = self.next_bit() {
            if b == 0 {
                zeros += 1;
            } else {
                return zeros >= 11;
            }
        }
        false
    }
}

fn find_b1_b2(ref_line: &[u8], a0: isize, color: u8, width: usize) -> (usize, usize) {
    let start = if a0 < 0 { 0 } else { (a0 as usize) + 1 };
    let mut i = start;
    if a0 >= 0 && i < width && ref_line[i] != color && ref_line[a0 as usize] == ref_line[i] {
        while i < width && ref_line[i] != color {
            i += 1;
        }
    }
    while i < width && ref_line[i] == color {
        i += 1;
    }
    let b1 = i.min(width);
    let mut j = b1;
    while j < width && ref_line[j] != color {
        j += 1;
    }
    (b1, j.min(width))
}

/// Decodes and validates a CCITT Group 4 (`K < 0`) or Group 3 1D (`K == 0`) 1-bit image stream.
#[allow(clippy::too_many_arguments)] // reason: CCITT decoder needs image geometry, filter params, and shared budgets
pub(crate) fn inspect_validated_ccitt_image(
    bytes: &[u8],
    spec: ImageSpec,
    ccitt: CcittParams,
    member: Option<&str>,
    base_offset: u64,
    depth: usize,
    total_decompressed: &mut u64,
    budget: &mut PdfBudget,
) -> Result<bool, OutboundUploadViolation> {
    if spec.bpc != 1 || spec.components != 1 || ccitt.k > 0 {
        return Ok(false);
    }
    if ccitt.columns != spec.width || (ccitt.rows > 0 && ccitt.rows != spec.height) {
        return Ok(false);
    }
    let Some(expected_pixels) = spec.expected_raster_bytes() else {
        return Ok(false);
    };
    if expected_pixels == 0 || expected_pixels > MAX_PDF_IMAGE_BYTES {
        return Err(pdf_violation(
            "pdf_limit_exceeded",
            member,
            "CCITT image exceeds safe scan budget",
        ));
    }
    if total_decompressed.saturating_add(expected_pixels) > MAX_ARCHIVE_TOTAL_BYTES {
        return Err(pdf_violation(
            "pdf_limit_exceeded",
            member,
            "PDF decompression exceeded safe scan budget",
        ));
    }
    scan_bytes_in_scope(
        bytes,
        SecretMatchScope::HighConfidenceOnly,
        member,
        base_offset,
        false,
    )?;

    let width = spec.width;
    let row_bytes = width.div_ceil(8);
    let mut reader = BitReader::new(bytes);
    let mut ref_line = vec![0u8; width];
    let mut cur_line = vec![0u8; width];
    let mut packed_chunk = Vec::with_capacity(IMAGE_SCAN_CHUNK + IMAGE_SCAN_OVERLAP);
    let mut prefix_buf = Vec::with_capacity(512);
    let mut decoded_rows = 0usize;

    while decoded_rows < spec.height {
        if ccitt.encoded_byte_align && decoded_rows > 0 {
            reader.align_byte();
        }
        cur_line.fill(0);
        if ccitt.k < 0 {
            let mut a0: isize = -1;
            let mut color = 0u8;
            let mut saw_eob = false;
            loop {
                budget.spend(1, member)?;
                let cur_x = if a0 < 0 { 0 } else { a0 as usize };
                if cur_x >= width {
                    break;
                }
                let Some(mode) = reader.read_2d_mode() else {
                    return Ok(false);
                };
                if mode == 12 {
                    if a0 != -1 || !ccitt.end_of_block || !reader.consume_eol() {
                        return Ok(false);
                    }
                    saw_eob = true;
                    break;
                }
                match mode {
                    10 => {
                        let (_, b2) = find_b1_b2(&ref_line, a0, color, width);
                        if b2 <= cur_x || b2 > width {
                            return Ok(false);
                        }
                        cur_line[cur_x..b2].fill(color);
                        a0 = b2 as isize;
                    }
                    11 => {
                        let Some(r1) = reader.read_run(color == 0) else {
                            return Ok(false);
                        };
                        let Some(r2) = reader.read_run(color != 0) else {
                            return Ok(false);
                        };
                        if r1 == 0 && r2 == 0 {
                            return Ok(false);
                        }
                        let Some(end) = cur_x.checked_add(r1).and_then(|m| m.checked_add(r2))
                        else {
                            return Ok(false);
                        };
                        if end > width {
                            return Ok(false);
                        }
                        let mid = cur_x + r1;
                        cur_line[cur_x..mid].fill(color);
                        cur_line[mid..end].fill(1 - color);
                        a0 = end as isize;
                    }
                    delta @ -3..=3 => {
                        let (b1, _) = find_b1_b2(&ref_line, a0, color, width);
                        let target = (b1 as isize) + isize::from(delta);
                        let valid_progress = target > cur_x as isize || (a0 < 0 && target == 0);
                        if !valid_progress || target > width as isize {
                            return Ok(false);
                        }
                        cur_line[cur_x..target as usize].fill(color);
                        a0 = target;
                        color = 1 - color;
                    }
                    _ => return Ok(false),
                }
            }
            if saw_eob {
                break;
            }
            ref_line.copy_from_slice(&cur_line);
        } else {
            if ccitt.end_of_line && !reader.consume_eol() {
                return Ok(false);
            }
            let mut x = 0usize;
            let mut color = 0u8;
            while x < width {
                budget.spend(1, member)?;
                let Some(run) = reader.read_run(color == 0) else {
                    return Ok(false);
                };
                if run == 0 && x > 0 {
                    return Ok(false);
                }
                let Some(end) = x.checked_add(run) else {
                    return Ok(false);
                };
                if end > width {
                    return Ok(false);
                }
                cur_line[x..end].fill(color);
                x = end;
                color = 1 - color;
            }
        }
        for bx in 0..row_bytes {
            let mut byte = 0u8;
            for bit in 0..8 {
                let px = bx * 8 + bit;
                let v = if px < width {
                    let raw_bit = cur_line[px];
                    if ccitt.black_is_1 {
                        raw_bit
                    } else {
                        1 - raw_bit
                    }
                } else {
                    0
                };
                byte = (byte << 1) | v;
            }
            if prefix_buf.len() < 512 {
                prefix_buf.push(byte);
            }
            packed_chunk.push(byte);
        }
        decoded_rows += 1;
        *total_decompressed = total_decompressed.saturating_add(row_bytes as u64);
        if *total_decompressed > MAX_ARCHIVE_TOTAL_BYTES {
            return Err(pdf_violation(
                "pdf_limit_exceeded",
                member,
                "CCITT decompression exceeded safe scan budget",
            ));
        }
        if packed_chunk.len() >= IMAGE_SCAN_CHUNK {
            scan_bytes_in_scope(
                &packed_chunk,
                SecretMatchScope::HighConfidenceOnly,
                member,
                0,
                false,
            )?;
            let keep = packed_chunk.len().min(IMAGE_SCAN_OVERLAP);
            packed_chunk.drain(..packed_chunk.len() - keep);
        }
    }

    if decoded_rows == 0 || (!ccitt.end_of_block && decoded_rows != spec.height) {
        return Ok(false);
    }
    if ccitt.k < 0 && ccitt.end_of_block && decoded_rows == spec.height {
        let save = reader.bit_pos;
        if !(reader.consume_eol() && reader.consume_eol()) {
            reader.bit_pos = save;
        }
    }
    check_embedded_container_prefix(&prefix_buf, member, depth, total_decompressed)?;
    if !packed_chunk.is_empty() {
        scan_bytes_in_scope(
            &packed_chunk,
            SecretMatchScope::HighConfidenceOnly,
            member,
            0,
            false,
        )?;
    }
    reader.align_byte();
    let tail_start = (reader.bit_pos / 8).min(bytes.len());
    let tail = &bytes[tail_start..];
    if !tail
        .iter()
        .all(|&b| b == 0 || matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
    {
        inspect_trailing_slack(tail, member, depth, total_decompressed)?;
    }
    Ok(true)
}
