use super::{ImageRedactionError, validate_decoded_dims};

const PNG_SIG: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn adler32(bytes: &[u8]) -> u32 {
    const MOD: u32 = 65_521;
    let mut a = 1u32;
    let mut b = 0u32;
    for &byte in bytes {
        a = (a + u32::from(byte)) % MOD;
        b = (b + a) % MOD;
    }
    (b << 16) | a
}

struct LsbReader<'a> {
    data: &'a [u8],
    pos: usize,
    buf: u32,
    bits: u8,
}

impl<'a> LsbReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            buf: 0,
            bits: 0,
        }
    }
    fn read_bits(&mut self, n: u8) -> Result<u32, ImageRedactionError> {
        while self.bits < n {
            let b = *self
                .data
                .get(self.pos)
                .ok_or(ImageRedactionError::DecodeFailed("deflate_eof"))?;
            self.pos += 1;
            self.buf |= u32::from(b) << self.bits;
            self.bits += 8;
        }
        let mask = if n == 32 { u32::MAX } else { (1u32 << n) - 1 };
        let val = self.buf & mask;
        self.buf >>= n;
        self.bits -= n;
        Ok(val)
    }
    fn align_byte(&mut self) {
        let drop = self.bits & 7;
        self.buf >>= drop;
        self.bits -= drop;
    }
    fn read_u16_le_aligned(&mut self) -> Result<u16, ImageRedactionError> {
        self.align_byte();
        let lo = self.read_bits(8)? as u16;
        let hi = self.read_bits(8)? as u16;
        Ok(lo | (hi << 8))
    }
    fn read_bytes_aligned(&mut self, n: usize) -> Result<Vec<u8>, ImageRedactionError> {
        self.align_byte();
        let mut out = Vec::with_capacity(n);
        for _ in 0..n {
            out.push(self.read_bits(8)? as u8);
        }
        Ok(out)
    }
    fn read_u32_be_trailer(&mut self) -> Result<u32, ImageRedactionError> {
        self.align_byte();
        let b0 = self.read_bits(8)?;
        let b1 = self.read_bits(8)?;
        let b2 = self.read_bits(8)?;
        let b3 = self.read_bits(8)?;
        Ok((b0 << 24) | (b1 << 16) | (b2 << 8) | b3)
    }
}

struct InflateHuffman {
    counts: [u16; 16],
    symbols: Vec<u16>,
    max_bits: u8,
}

impl InflateHuffman {
    fn from_lengths(lengths: &[u8]) -> Result<Self, ImageRedactionError> {
        let mut counts = [0u16; 16];
        let mut max_bits = 0u8;
        for &len in lengths {
            if len > 15 {
                return Err(ImageRedactionError::DecodeFailed("deflate_huff_len"));
            }
            if len > 0 {
                counts[len as usize] += 1;
                max_bits = max_bits.max(len);
            }
        }
        if max_bits == 0 {
            return Ok(Self {
                counts,
                symbols: Vec::new(),
                max_bits: 0,
            });
        }
        let mut left = 1i32;
        for &count in &counts[1..=max_bits as usize] {
            left = (left << 1) - i32::from(count);
            if left < 0 {
                return Err(ImageRedactionError::DecodeFailed("deflate_huff_over"));
            }
        }
        let mut offsets = [0usize; 16];
        let mut total = 0usize;
        for bits in 1..=15 {
            offsets[bits] = total;
            total += counts[bits] as usize;
        }
        let mut symbols = vec![0u16; total];
        for (sym, &len) in lengths.iter().enumerate() {
            if len > 0 {
                let idx = offsets[len as usize];
                symbols[idx] = sym as u16;
                offsets[len as usize] += 1;
            }
        }
        Ok(Self {
            counts,
            symbols,
            max_bits,
        })
    }

    fn decode(&self, reader: &mut LsbReader<'_>) -> Result<u16, ImageRedactionError> {
        if self.max_bits == 0 {
            return Err(ImageRedactionError::DecodeFailed("deflate_huff_empty"));
        }
        let mut code = 0i32;
        let mut first = 0i32;
        let mut index = 0usize;
        for len in 1..=self.max_bits {
            code |= reader.read_bits(1)? as i32;
            let count = i32::from(self.counts[len as usize]);
            if code - count < first {
                return self
                    .symbols
                    .get(index + (code - first) as usize)
                    .copied()
                    .ok_or(ImageRedactionError::DecodeFailed("deflate_huff_sym"));
            }
            index += count as usize;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err(ImageRedactionError::DecodeFailed("deflate_huff_bad"))
    }
}

fn inflate_zlib(data: &[u8], expected_len: usize) -> Result<Vec<u8>, ImageRedactionError> {
    if data.len() < 6 {
        return Err(ImageRedactionError::DecodeFailed("zlib_short"));
    }
    let cmf = data[0];
    let flg = data[1];
    if (u16::from(cmf) * 256 + u16::from(flg)) % 31 != 0 {
        return Err(ImageRedactionError::DecodeFailed("zlib_header_check"));
    }
    if (cmf & 0x0F) != 8 || (flg & 0x20) != 0 {
        return Err(ImageRedactionError::DecodeFailed("zlib_unsupported"));
    }
    let mut reader = LsbReader::new(&data[2..]);
    let mut out = Vec::with_capacity(expected_len.min(1024 * 1024));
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

    loop {
        let bfinal = reader.read_bits(1)?;
        let btype = reader.read_bits(2)?;
        match btype {
            0 => {
                let len = reader.read_u16_le_aligned()?;
                let nlen = reader.read_u16_le_aligned()?;
                if len != !nlen {
                    return Err(ImageRedactionError::DecodeFailed("deflate_stored_nlen"));
                }
                if out.len().saturating_add(len as usize) > expected_len {
                    return Err(ImageRedactionError::DecodeFailed("deflate_overflow"));
                }
                let raw = reader.read_bytes_aligned(len as usize)?;
                out.extend_from_slice(&raw);
            }
            1 | 2 => {
                let (lit_tree, dist_tree) = if btype == 1 {
                    let mut lit_lens = [0u8; 288];
                    lit_lens[0..144].fill(8);
                    lit_lens[144..256].fill(9);
                    lit_lens[256..280].fill(7);
                    lit_lens[280..288].fill(8);
                    let dist_lens = [5u8; 32];
                    (
                        InflateHuffman::from_lengths(&lit_lens)?,
                        InflateHuffman::from_lengths(&dist_lens)?,
                    )
                } else {
                    let hlit = reader.read_bits(5)? as usize + 257;
                    let hdist = reader.read_bits(5)? as usize + 1;
                    let hclen = reader.read_bits(4)? as usize + 4;
                    if hlit > 286 || hdist > 30 {
                        return Err(ImageRedactionError::DecodeFailed("deflate_dyn_counts"));
                    }
                    let mut cl_lens = [0u8; 19];
                    for &slot in &CL_ORDER[..hclen] {
                        cl_lens[slot] = reader.read_bits(3)? as u8;
                    }
                    let cl_tree = InflateHuffman::from_lengths(&cl_lens)?;
                    let total = hlit + hdist;
                    let mut lens = Vec::with_capacity(total);
                    while lens.len() < total {
                        let sym = cl_tree.decode(&mut reader)?;
                        match sym {
                            0..=15 => lens.push(sym as u8),
                            16 => {
                                let prev = *lens.last().ok_or(
                                    ImageRedactionError::DecodeFailed("deflate_repeat_empty"),
                                )?;
                                let rep = reader.read_bits(2)? as usize + 3;
                                if lens.len() + rep > total {
                                    return Err(ImageRedactionError::DecodeFailed(
                                        "deflate_repeat_over",
                                    ));
                                }
                                lens.extend(std::iter::repeat_n(prev, rep));
                            }
                            17 => {
                                let rep = reader.read_bits(3)? as usize + 3;
                                if lens.len() + rep > total {
                                    return Err(ImageRedactionError::DecodeFailed(
                                        "deflate_zero_over",
                                    ));
                                }
                                lens.extend(std::iter::repeat_n(0, rep));
                            }
                            18 => {
                                let rep = reader.read_bits(7)? as usize + 11;
                                if lens.len() + rep > total {
                                    return Err(ImageRedactionError::DecodeFailed(
                                        "deflate_zero_over",
                                    ));
                                }
                                lens.extend(std::iter::repeat_n(0, rep));
                            }
                            _ => {
                                return Err(ImageRedactionError::DecodeFailed("deflate_cl_sym"));
                            }
                        }
                    }
                    (
                        InflateHuffman::from_lengths(&lens[..hlit])?,
                        InflateHuffman::from_lengths(&lens[hlit..])?,
                    )
                };
                loop {
                    let sym = lit_tree.decode(&mut reader)?;
                    if sym < 256 {
                        if out.len() >= expected_len {
                            return Err(ImageRedactionError::DecodeFailed("deflate_overflow"));
                        }
                        out.push(sym as u8);
                    } else if sym == 256 {
                        break;
                    } else if (257..=285).contains(&sym) {
                        let li = (sym - 257) as usize;
                        let length =
                            usize::from(LEN_BASE[li]) + reader.read_bits(LEN_EXTRA[li])? as usize;
                        let dsym = dist_tree.decode(&mut reader)? as usize;
                        if dsym >= DIST_BASE.len() {
                            return Err(ImageRedactionError::DecodeFailed("deflate_dist_sym"));
                        }
                        let dist = usize::from(DIST_BASE[dsym])
                            + reader.read_bits(DIST_EXTRA[dsym])? as usize;
                        if dist == 0 || dist > out.len() {
                            return Err(ImageRedactionError::DecodeFailed("deflate_dist_range"));
                        }
                        if out.len().saturating_add(length) > expected_len {
                            return Err(ImageRedactionError::DecodeFailed("deflate_overflow"));
                        }
                        for _ in 0..length {
                            let b = out[out.len() - dist];
                            out.push(b);
                        }
                    } else {
                        return Err(ImageRedactionError::DecodeFailed("deflate_lit_sym"));
                    }
                }
            }
            _ => return Err(ImageRedactionError::DecodeFailed("deflate_bad_btype")),
        }
        if bfinal == 1 {
            break;
        }
    }
    let expected_adler = reader.read_u32_be_trailer()?;
    if adler32(&out) != expected_adler {
        return Err(ImageRedactionError::DecodeFailed("zlib_adler_mismatch"));
    }
    Ok(out)
}

struct LsbWriter {
    out: Vec<u8>,
    buf: u32,
    bits: u8,
}

impl LsbWriter {
    fn new(cap: usize) -> Self {
        Self {
            out: Vec::with_capacity(cap),
            buf: 0,
            bits: 0,
        }
    }
    fn write_bits(&mut self, value: u32, n: u8) {
        self.buf |= value << self.bits;
        self.bits += n;
        while self.bits >= 8 {
            self.out.push((self.buf & 0xFF) as u8);
            self.buf >>= 8;
            self.bits -= 8;
        }
    }
    fn write_huff_msb(&mut self, code: u32, len: u8) {
        let mut rev = 0u32;
        for i in 0..len {
            if (code >> (len - 1 - i)) & 1 != 0 {
                rev |= 1 << i;
            }
        }
        self.write_bits(rev, len);
    }
    fn write_fixed_lit(&mut self, sym: u16) {
        match sym {
            0..=143 => self.write_huff_msb(0x30 + u32::from(sym), 8),
            144..=255 => self.write_huff_msb(0x190 + u32::from(sym - 144), 9),
            256..=279 => self.write_huff_msb(u32::from(sym - 256), 7),
            280..=287 => self.write_huff_msb(0xC0 + u32::from(sym - 280), 8),
            _ => {}
        }
    }
    fn finish(mut self) -> Vec<u8> {
        if self.bits > 0 {
            self.out.push((self.buf & 0xFF) as u8);
        }
        self.out
    }
}

fn deflate_zlib_fixed_rle(raw: &[u8]) -> Vec<u8> {
    const LEN_BASE: [usize; 29] = [
        3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115,
        131, 163, 195, 227, 258,
    ];
    const LEN_EXTRA: [u8; 29] = [
        0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
    ];
    let mut w = LsbWriter::new(raw.len() / 2 + 16);
    w.out.push(0x78);
    w.out.push(0x01);
    // BFINAL = 1, BTYPE = 01 (fixed Huffman)
    w.write_bits(1, 1);
    w.write_bits(1, 2);
    let mut i = 0usize;
    while i < raw.len() {
        if i > 0 {
            let prev = raw[i - 1];
            let mut run = 0usize;
            while run < 258 && i + run < raw.len() && raw[i + run] == prev {
                run += 1;
            }
            if run >= 3 {
                let mut li = 0usize;
                while li + 1 < LEN_BASE.len() && LEN_BASE[li + 1] <= run {
                    li += 1;
                }
                w.write_fixed_lit(257 + li as u16);
                let extra = LEN_EXTRA[li];
                if extra > 0 {
                    w.write_bits((run - LEN_BASE[li]) as u32, extra);
                }
                // Distance 1 => code 0 (5 bits of 0)
                w.write_huff_msb(0, 5);
                i += run;
                continue;
            }
        }
        w.write_fixed_lit(u16::from(raw[i]));
        i += 1;
    }
    w.write_fixed_lit(256);
    let mut out = w.finish();
    out.extend_from_slice(&adler32(raw).to_be_bytes());
    out
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let a = i32::from(a);
    let b = i32::from(b);
    let c = i32::from(c);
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

pub(crate) fn decode_png_rgba(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), ImageRedactionError> {
    if bytes.len() < 33 || !bytes.starts_with(&PNG_SIG) {
        return Err(ImageRedactionError::DecodeFailed("png_signature"));
    }
    let mut pos = 8usize;
    let mut ihdr: Option<(u32, u32, u8, u8)> = None;
    let mut palette: Option<Vec<[u8; 3]>> = None;
    let mut trns: Option<Vec<u8>> = None;
    let mut idat = Vec::new();
    let mut saw_iend = false;

    while pos + 12 <= bytes.len() {
        let len = u32::from_be_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]])
            as usize;
        let chunk_type = &bytes[pos + 4..pos + 8];
        let data_start = pos + 8;
        let Some(data_end) = data_start.checked_add(len) else {
            return Err(ImageRedactionError::DecodeFailed("png_chunk_overflow"));
        };
        let Some(crc_end) = data_end.checked_add(4) else {
            return Err(ImageRedactionError::DecodeFailed("png_chunk_overflow"));
        };
        if crc_end > bytes.len() {
            return Err(ImageRedactionError::DecodeFailed("png_truncated"));
        }
        let expected_crc = u32::from_be_bytes([
            bytes[data_end],
            bytes[data_end + 1],
            bytes[data_end + 2],
            bytes[data_end + 3],
        ]);
        if crc32(&bytes[pos + 4..data_end]) != expected_crc {
            return Err(ImageRedactionError::DecodeFailed("png_bad_crc"));
        }
        let data = &bytes[data_start..data_end];
        match chunk_type {
            b"IHDR" => {
                if ihdr.is_some() || data.len() != 13 {
                    return Err(ImageRedactionError::DecodeFailed("png_bad_ihdr"));
                }
                let w = u32::from_be_bytes([data[0], data[1], data[2], data[3]]);
                let h = u32::from_be_bytes([data[4], data[5], data[6], data[7]]);
                let bit_depth = data[8];
                let color_type = data[9];
                let compression = data[10];
                let filter = data[11];
                let interlace = data[12];
                if compression != 0 || filter != 0 {
                    return Err(ImageRedactionError::DecodeFailed("png_unsupported_method"));
                }
                if interlace != 0 {
                    return Err(ImageRedactionError::DecodeFailed(
                        "png_interlaced_unsupported",
                    ));
                }
                validate_decoded_dims(w, h, None)?;
                ihdr = Some((w, h, bit_depth, color_type));
            }
            b"PLTE" => {
                if !data.len().is_multiple_of(3) || data.is_empty() || data.len() > 256 * 3 {
                    return Err(ImageRedactionError::DecodeFailed("png_bad_plte"));
                }
                palette = Some(data.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect());
            }
            b"tRNS" => {
                trns = Some(data.to_vec());
            }
            b"IDAT" => {
                if ihdr.is_none() {
                    return Err(ImageRedactionError::DecodeFailed("png_idat_before_ihdr"));
                }
                idat.extend_from_slice(data);
            }
            b"IEND" => {
                saw_iend = true;
                break;
            }
            _ => {}
        }
        pos = crc_end;
    }

    let Some((width, height, bit_depth, color_type)) = ihdr else {
        return Err(ImageRedactionError::DecodeFailed("png_missing_ihdr"));
    };
    if !saw_iend || idat.is_empty() {
        return Err(ImageRedactionError::DecodeFailed("png_incomplete"));
    }
    let channels: usize = match (color_type, bit_depth) {
        (0, 1 | 2 | 4 | 8 | 16) => 1,
        (2, 8 | 16) => 3,
        (3, 1 | 2 | 4 | 8) => 1,
        (4, 8 | 16) => 2,
        (6, 8 | 16) => 4,
        _ => return Err(ImageRedactionError::DecodeFailed("png_unsupported_color")),
    };
    let bits_per_pixel = channels * usize::from(bit_depth);
    let stride = (width as usize * bits_per_pixel).div_ceil(8);
    let filter_bpp = bits_per_pixel.div_ceil(8).max(1);
    let expected_raw = (stride + 1)
        .checked_mul(height as usize)
        .ok_or(ImageRedactionError::InvalidImageDimensions)?;
    let raw = inflate_zlib(&idat, expected_raw)?;
    if raw.len() != expected_raw {
        return Err(ImageRedactionError::DecodeFailed("png_raw_size_mismatch"));
    }

    let mut prev_row = vec![0u8; stride];
    let mut cur_row = vec![0u8; stride];
    let mut rgba = Vec::with_capacity((width as usize) * (height as usize) * 4);
    for y in 0..height as usize {
        let row_start = y * (stride + 1);
        let filter_type = raw[row_start];
        let src = &raw[row_start + 1..row_start + 1 + stride];
        match filter_type {
            0 => cur_row.copy_from_slice(src),
            1 => {
                for i in 0..stride {
                    let left = if i >= filter_bpp {
                        cur_row[i - filter_bpp]
                    } else {
                        0
                    };
                    cur_row[i] = src[i].wrapping_add(left);
                }
            }
            2 => {
                for i in 0..stride {
                    cur_row[i] = src[i].wrapping_add(prev_row[i]);
                }
            }
            3 => {
                for i in 0..stride {
                    let left = if i >= filter_bpp {
                        cur_row[i - filter_bpp]
                    } else {
                        0
                    };
                    let up = prev_row[i];
                    let avg = ((u16::from(left) + u16::from(up)) >> 1) as u8;
                    cur_row[i] = src[i].wrapping_add(avg);
                }
            }
            4 => {
                for i in 0..stride {
                    let left = if i >= filter_bpp {
                        cur_row[i - filter_bpp]
                    } else {
                        0
                    };
                    let up = prev_row[i];
                    let up_left = if i >= filter_bpp {
                        prev_row[i - filter_bpp]
                    } else {
                        0
                    };
                    cur_row[i] = src[i].wrapping_add(paeth(left, up, up_left));
                }
            }
            _ => return Err(ImageRedactionError::DecodeFailed("png_bad_filter")),
        }

        match (color_type, bit_depth) {
            (6, 8) => rgba.extend_from_slice(&cur_row),
            (6, 16) => {
                for px in cur_row.chunks_exact(8) {
                    rgba.extend_from_slice(&[px[0], px[2], px[4], px[6]]);
                }
            }
            (2, 8) => {
                for px in cur_row.chunks_exact(3) {
                    rgba.extend_from_slice(&[px[0], px[1], px[2], 255]);
                }
            }
            (2, 16) => {
                for px in cur_row.chunks_exact(6) {
                    rgba.extend_from_slice(&[px[0], px[2], px[4], 255]);
                }
            }
            (4, 8) => {
                for px in cur_row.chunks_exact(2) {
                    rgba.extend_from_slice(&[px[0], px[0], px[0], px[1]]);
                }
            }
            (4, 16) => {
                for px in cur_row.chunks_exact(4) {
                    rgba.extend_from_slice(&[px[0], px[0], px[0], px[2]]);
                }
            }
            (0, 8) => {
                for &g in &cur_row {
                    rgba.extend_from_slice(&[g, g, g, 255]);
                }
            }
            (0, 16) => {
                for px in cur_row.chunks_exact(2) {
                    rgba.extend_from_slice(&[px[0], px[0], px[0], 255]);
                }
            }
            (0, 1 | 2 | 4) => {
                let mask = (1u8 << bit_depth) - 1;
                let scale = 255u8 / mask;
                let ppb = 8 / usize::from(bit_depth);
                for x in 0..width as usize {
                    let byte = cur_row[x / ppb];
                    let shift = 8 - usize::from(bit_depth) * (1 + (x % ppb));
                    let g = ((byte >> shift) & mask) * scale;
                    rgba.extend_from_slice(&[g, g, g, 255]);
                }
            }
            (3, 1 | 2 | 4 | 8) => {
                let pal = palette
                    .as_ref()
                    .ok_or(ImageRedactionError::DecodeFailed("png_missing_plte"))?;
                let mask = if bit_depth == 8 {
                    0xFF
                } else {
                    (1u8 << bit_depth) - 1
                };
                let ppb = 8 / usize::from(bit_depth);
                for x in 0..width as usize {
                    let idx = if bit_depth == 8 {
                        cur_row[x] as usize
                    } else {
                        let byte = cur_row[x / ppb];
                        let shift = 8 - usize::from(bit_depth) * (1 + (x % ppb));
                        ((byte >> shift) & mask) as usize
                    };
                    let [r, g, b] = *pal
                        .get(idx)
                        .ok_or(ImageRedactionError::DecodeFailed("png_plte_oob"))?;
                    let a = trns
                        .as_ref()
                        .and_then(|t| t.get(idx).copied())
                        .unwrap_or(255);
                    rgba.extend_from_slice(&[r, g, b, a]);
                }
            }
            _ => return Err(ImageRedactionError::DecodeFailed("png_unsupported_color")),
        }
        std::mem::swap(&mut prev_row, &mut cur_row);
    }
    Ok((width, height, rgba))
}

fn push_png_chunk(out: &mut Vec<u8>, chunk_type: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let crc_start = out.len();
    out.extend_from_slice(chunk_type);
    out.extend_from_slice(data);
    let crc = crc32(&out[crc_start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

pub(crate) fn encode_png_rgba(
    width: u32,
    height: u32,
    rgba: &[u8],
) -> Result<Vec<u8>, ImageRedactionError> {
    validate_decoded_dims(width, height, None)?;
    if rgba.len() != (width as usize) * (height as usize) * 4 {
        return Err(ImageRedactionError::EncodeFailed("png_buffer_len"));
    }
    let opaque = rgba.chunks_exact(4).all(|px| px[3] == 255);
    let (color_type, bpp): (u8, usize) = if opaque { (2, 3) } else { (6, 4) };
    let stride = (width as usize) * bpp;
    let mut filtered = Vec::with_capacity((stride + 1) * (height as usize));
    let mut row_buf = vec![0u8; stride];
    for y in 0..height as usize {
        let src_row = &rgba[y * (width as usize) * 4..(y + 1) * (width as usize) * 4];
        if opaque {
            for (dst, px) in row_buf.chunks_exact_mut(3).zip(src_row.chunks_exact(4)) {
                dst[0] = px[0];
                dst[1] = px[1];
                dst[2] = px[2];
            }
        } else {
            row_buf.copy_from_slice(src_row);
        }
        // Filter type 1 (Sub): turns solid colors & blacked-out rects into long zero runs.
        filtered.push(1);
        for i in 0..stride {
            let left = if i >= bpp { row_buf[i - bpp] } else { 0 };
            filtered.push(row_buf[i].wrapping_sub(left));
        }
    }
    let compressed = deflate_zlib_fixed_rle(&filtered);
    let mut out = Vec::with_capacity(compressed.len() + 64);
    out.extend_from_slice(&PNG_SIG);
    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8] = 8;
    ihdr[9] = color_type;
    push_png_chunk(&mut out, b"IHDR", &ihdr);
    push_png_chunk(&mut out, b"IDAT", &compressed);
    push_png_chunk(&mut out, b"IEND", &[]);
    Ok(out)
}
