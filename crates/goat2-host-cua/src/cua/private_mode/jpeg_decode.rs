use super::{ImageRedactionError, validate_decoded_dims};

pub(super) const JPEG_ZIGZAG: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20,
    13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59,
    52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

#[derive(Clone)]
struct JpegHuffDec {
    counts: [u16; 17],
    symbols: Vec<u8>,
}

impl JpegHuffDec {
    fn decode(&self, reader: &mut JpegBitReader<'_>) -> Result<u8, ImageRedactionError> {
        let mut code = 0i32;
        let mut first = 0i32;
        let mut index = 0usize;
        for bits in 1..=16 {
            code = (code << 1) | reader.read_bit()? as i32;
            let count = i32::from(self.counts[bits]);
            if code - count < first {
                return self
                    .symbols
                    .get(index + (code - first) as usize)
                    .copied()
                    .ok_or(ImageRedactionError::DecodeFailed("jpeg_huff_sym"));
            }
            index += count as usize;
            first = (first + count) << 1;
        }
        Err(ImageRedactionError::DecodeFailed("jpeg_huff_bad"))
    }
}

struct JpegBitReader<'a> {
    data: &'a [u8],
    pos: usize,
    buf: u32,
    bits: u8,
}

impl<'a> JpegBitReader<'a> {
    fn new(data: &'a [u8], pos: usize) -> Self {
        Self {
            data,
            pos,
            buf: 0,
            bits: 0,
        }
    }
    fn next_entropy_byte(&mut self) -> Result<u8, ImageRedactionError> {
        let b = *self
            .data
            .get(self.pos)
            .ok_or(ImageRedactionError::DecodeFailed("jpeg_entropy_eof"))?;
        self.pos += 1;
        if b == 0xFF {
            let next = *self
                .data
                .get(self.pos)
                .ok_or(ImageRedactionError::DecodeFailed("jpeg_stuff_eof"))?;
            if next == 0x00 {
                self.pos += 1;
                return Ok(0xFF);
            }
            return Err(ImageRedactionError::DecodeFailed("jpeg_unexpected_marker"));
        }
        Ok(b)
    }
    fn read_bit(&mut self) -> Result<u32, ImageRedactionError> {
        if self.bits == 0 {
            let b = self.next_entropy_byte()?;
            self.buf = u32::from(b);
            self.bits = 8;
        }
        self.bits -= 1;
        Ok((self.buf >> self.bits) & 1)
    }
    fn read_bits(&mut self, n: u8) -> Result<u32, ImageRedactionError> {
        let mut val = 0u32;
        for _ in 0..n {
            val = (val << 1) | self.read_bit()?;
        }
        Ok(val)
    }
    fn consume_restart_marker(&mut self) -> Result<(), ImageRedactionError> {
        self.bits = 0;
        self.buf = 0;
        while self.data.get(self.pos) == Some(&0xFF) && self.data.get(self.pos + 1) == Some(&0xFF) {
            self.pos += 1;
        }
        if self.data.get(self.pos) == Some(&0xFF)
            && self
                .data
                .get(self.pos + 1)
                .is_some_and(|m| (0xD0..=0xD7).contains(m))
        {
            self.pos += 2;
            Ok(())
        } else {
            Err(ImageRedactionError::DecodeFailed("jpeg_missing_rst"))
        }
    }
}

fn jpeg_extend(v: u32, n: u8) -> i32 {
    if n == 0 {
        return 0;
    }
    let threshold = 1u32 << (n - 1);
    if v < threshold {
        (v as i32) - ((1i32 << n) - 1)
    } else {
        v as i32
    }
}

fn idct_8x8(block: &[i32; 64]) -> [u8; 64] {
    let mut cos_tbl = [[0.0f64; 8]; 8];
    for (u, row) in cos_tbl.iter_mut().enumerate() {
        for (x, cell) in row.iter_mut().enumerate() {
            *cell = (((2 * x + 1) as f64) * (u as f64) * std::f64::consts::PI / 16.0).cos();
        }
    }
    let alpha = |k: usize| {
        if k == 0 {
            std::f64::consts::FRAC_1_SQRT_2
        } else {
            1.0
        }
    };
    let mut tmp = [0.0f64; 64];
    for y in 0..8 {
        for x in 0..8 {
            let mut sum = 0.0;
            for u in 0..8 {
                sum += alpha(u) * f64::from(block[y * 8 + u]) * cos_tbl[u][x];
            }
            tmp[y * 8 + x] = sum * 0.5;
        }
    }
    let mut out = [0u8; 64];
    for x in 0..8 {
        for y in 0..8 {
            let mut sum = 0.0;
            for v in 0..8 {
                sum += alpha(v) * tmp[v * 8 + x] * cos_tbl[v][y];
            }
            let val = (sum * 0.5 + 128.0).round().clamp(0.0, 255.0);
            out[y * 8 + x] = val as u8;
        }
    }
    out
}

pub(super) fn fdct_8x8(block: &[f64; 64]) -> [f64; 64] {
    let mut cos_tbl = [[0.0f64; 8]; 8];
    for (u, row) in cos_tbl.iter_mut().enumerate() {
        for (x, cell) in row.iter_mut().enumerate() {
            *cell = (((2 * x + 1) as f64) * (u as f64) * std::f64::consts::PI / 16.0).cos();
        }
    }
    let alpha = |k: usize| {
        if k == 0 {
            std::f64::consts::FRAC_1_SQRT_2
        } else {
            1.0
        }
    };
    let mut tmp = [0.0f64; 64];
    for y in 0..8 {
        for u in 0..8 {
            let mut sum = 0.0;
            for x in 0..8 {
                sum += block[y * 8 + x] * cos_tbl[u][x];
            }
            tmp[y * 8 + u] = sum * alpha(u) * 0.5;
        }
    }
    let mut out = [0.0f64; 64];
    for u in 0..8 {
        for v in 0..8 {
            let mut sum = 0.0;
            for y in 0..8 {
                sum += tmp[y * 8 + u] * cos_tbl[v][y];
            }
            out[v * 8 + u] = sum * alpha(v) * 0.5;
        }
    }
    out
}

pub(crate) fn decode_jpeg_rgb(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), ImageRedactionError> {
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return Err(ImageRedactionError::DecodeFailed("jpeg_soi"));
    }
    #[derive(Clone, Copy)]
    struct Comp {
        id: u8,
        h: usize,
        v: usize,
        tq: usize,
        td: usize,
        ta: usize,
    }
    let mut quant: [Option<[u16; 64]>; 4] = [None; 4];
    let mut dc_huff: [Option<JpegHuffDec>; 4] = [None, None, None, None];
    let mut ac_huff: [Option<JpegHuffDec>; 4] = [None, None, None, None];
    let mut width = 0u32;
    let mut height = 0u32;
    let mut comps: Vec<Comp> = Vec::new();
    let mut restart_interval = 0u16;
    let mut pos = 2usize;
    let mut scan_start = None;

    while pos < bytes.len() {
        while pos < bytes.len() && bytes[pos] != 0xFF {
            pos += 1;
        }
        while pos < bytes.len() && bytes[pos] == 0xFF {
            pos += 1;
        }
        if pos >= bytes.len() {
            return Err(ImageRedactionError::DecodeFailed("jpeg_marker_eof"));
        }
        let marker = bytes[pos];
        pos += 1;
        if marker == 0xD9 {
            return Err(ImageRedactionError::DecodeFailed("jpeg_eoi_before_sos"));
        }
        if marker == 0x01 || (0xD0..=0xD8).contains(&marker) {
            continue;
        }
        if pos + 2 > bytes.len() {
            return Err(ImageRedactionError::DecodeFailed("jpeg_seg_len_eof"));
        }
        let seg_len = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]) as usize;
        if seg_len < 2 || pos + seg_len > bytes.len() {
            return Err(ImageRedactionError::DecodeFailed("jpeg_seg_len_bad"));
        }
        let seg = &bytes[pos + 2..pos + seg_len];
        pos += seg_len;

        match marker {
            0xDB => {
                let mut i = 0;
                while i < seg.len() {
                    let info = seg[i];
                    i += 1;
                    let pq = info >> 4;
                    let tq = (info & 0x0F) as usize;
                    if tq >= 4 || pq > 1 {
                        return Err(ImageRedactionError::DecodeFailed("jpeg_bad_dqt"));
                    }
                    let mut tbl = [0u16; 64];
                    if pq == 0 {
                        if i + 64 > seg.len() {
                            return Err(ImageRedactionError::DecodeFailed("jpeg_dqt_eof"));
                        }
                        for k in 0..64 {
                            tbl[JPEG_ZIGZAG[k]] = u16::from(seg[i + k]);
                        }
                        i += 64;
                    } else {
                        if i + 128 > seg.len() {
                            return Err(ImageRedactionError::DecodeFailed("jpeg_dqt_eof"));
                        }
                        for k in 0..64 {
                            tbl[JPEG_ZIGZAG[k]] =
                                u16::from_be_bytes([seg[i + 2 * k], seg[i + 2 * k + 1]]);
                        }
                        i += 128;
                    }
                    quant[tq] = Some(tbl);
                }
            }
            0xC0 | 0xC1 => {
                if seg.len() < 6 {
                    return Err(ImageRedactionError::DecodeFailed("jpeg_bad_sof"));
                }
                let precision = seg[0];
                if precision != 8 {
                    return Err(ImageRedactionError::DecodeFailed("jpeg_precision"));
                }
                height = u32::from(u16::from_be_bytes([seg[1], seg[2]]));
                width = u32::from(u16::from_be_bytes([seg[3], seg[4]]));
                validate_decoded_dims(width, height, None)?;
                let nf = usize::from(seg[5]);
                if (nf != 1 && nf != 3) || seg.len() != 6 + nf * 3 {
                    return Err(ImageRedactionError::DecodeFailed("jpeg_components"));
                }
                comps.clear();
                for c in 0..nf {
                    let id = seg[6 + c * 3];
                    let hv = seg[6 + c * 3 + 1];
                    let h = usize::from(hv >> 4);
                    let v = usize::from(hv & 0x0F);
                    let tq = usize::from(seg[6 + c * 3 + 2]);
                    if !(1..=4).contains(&h) || !(1..=4).contains(&v) || tq >= 4 {
                        return Err(ImageRedactionError::DecodeFailed("jpeg_sampling"));
                    }
                    comps.push(Comp {
                        id,
                        h,
                        v,
                        tq,
                        td: 0,
                        ta: 0,
                    });
                }
            }
            0xC2 | 0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => {
                return Err(ImageRedactionError::DecodeFailed("jpeg_unsupported_mode"));
            }
            0xC4 => {
                let mut i = 0;
                while i < seg.len() {
                    if i + 17 > seg.len() {
                        return Err(ImageRedactionError::DecodeFailed("jpeg_dht_eof"));
                    }
                    let info = seg[i];
                    let tc = info >> 4;
                    let th = usize::from(info & 0x0F);
                    if tc > 1 || th >= 4 {
                        return Err(ImageRedactionError::DecodeFailed("jpeg_bad_dht"));
                    }
                    let mut counts = [0u16; 17];
                    let mut total = 0usize;
                    for bits in 1..=16 {
                        counts[bits] = u16::from(seg[i + bits]);
                        total += counts[bits] as usize;
                    }
                    i += 17;
                    if i + total > seg.len() {
                        return Err(ImageRedactionError::DecodeFailed("jpeg_dht_syms_eof"));
                    }
                    let table = JpegHuffDec {
                        counts,
                        symbols: seg[i..i + total].to_vec(),
                    };
                    i += total;
                    if tc == 0 {
                        dc_huff[th] = Some(table);
                    } else {
                        ac_huff[th] = Some(table);
                    }
                }
            }
            0xDD => {
                if seg.len() != 2 {
                    return Err(ImageRedactionError::DecodeFailed("jpeg_bad_dri"));
                }
                restart_interval = u16::from_be_bytes([seg[0], seg[1]]);
            }
            0xDA => {
                if comps.is_empty() || seg.is_empty() {
                    return Err(ImageRedactionError::DecodeFailed("jpeg_bad_sos"));
                }
                let ns = usize::from(seg[0]);
                if ns != comps.len() || seg.len() != 1 + ns * 2 + 3 {
                    return Err(ImageRedactionError::DecodeFailed("jpeg_sos_components"));
                }
                for s in 0..ns {
                    let cid = seg[1 + s * 2];
                    let td_ta = seg[1 + s * 2 + 1];
                    let td = usize::from(td_ta >> 4);
                    let ta = usize::from(td_ta & 0x0F);
                    if td >= 4 || ta >= 4 {
                        return Err(ImageRedactionError::DecodeFailed("jpeg_sos_tables"));
                    }
                    let comp = comps
                        .iter_mut()
                        .find(|c| c.id == cid)
                        .ok_or(ImageRedactionError::DecodeFailed("jpeg_sos_cid"))?;
                    comp.td = td;
                    comp.ta = ta;
                }
                if seg[1 + ns * 2] != 0 || seg[1 + ns * 2 + 1] != 63 || seg[1 + ns * 2 + 2] != 0 {
                    return Err(ImageRedactionError::DecodeFailed("jpeg_non_baseline_scan"));
                }
                scan_start = Some(pos);
                break;
            }
            _ => {}
        }
    }

    let Some(scan_pos) = scan_start else {
        return Err(ImageRedactionError::DecodeFailed("jpeg_missing_sos"));
    };
    let max_h = comps.iter().map(|c| c.h).max().unwrap_or(1);
    let max_v = comps.iter().map(|c| c.v).max().unwrap_or(1);
    let mcu_w = max_h * 8;
    let mcu_h = max_v * 8;
    let mcus_x = (width as usize).div_ceil(mcu_w);
    let mcus_y = (height as usize).div_ceil(mcu_h);

    let mut reader = JpegBitReader::new(bytes, scan_pos);
    let mut dc_pred = vec![0i32; comps.len()];
    let mut rgb = vec![0u8; (width as usize) * (height as usize) * 3];
    let mut mcu_count = 0usize;
    let total_mcus = mcus_x * mcus_y;

    for my in 0..mcus_y {
        for mx in 0..mcus_x {
            let mut comp_planes: Vec<Vec<u8>> = Vec::with_capacity(comps.len());
            for (ci, comp) in comps.iter().enumerate() {
                let q = quant[comp.tq]
                    .as_ref()
                    .ok_or(ImageRedactionError::DecodeFailed("jpeg_missing_dqt"))?;
                let dc_t = dc_huff[comp.td]
                    .as_ref()
                    .ok_or(ImageRedactionError::DecodeFailed("jpeg_missing_dc_huff"))?;
                let ac_t = ac_huff[comp.ta]
                    .as_ref()
                    .ok_or(ImageRedactionError::DecodeFailed("jpeg_missing_ac_huff"))?;
                let cw = comp.h * 8;
                let ch = comp.v * 8;
                let mut plane = vec![0u8; cw * ch];
                for by in 0..comp.v {
                    for bx in 0..comp.h {
                        let mut coeffs = [0i32; 64];
                        let s = dc_t.decode(&mut reader)?;
                        if s > 11 {
                            return Err(ImageRedactionError::DecodeFailed("jpeg_dc_cat"));
                        }
                        let diff = jpeg_extend(reader.read_bits(s)?, s);
                        dc_pred[ci] = dc_pred[ci]
                            .checked_add(diff)
                            .ok_or(ImageRedactionError::DecodeFailed("jpeg_dc_overflow"))?;
                        coeffs[0] = dc_pred[ci]
                            .checked_mul(i32::from(q[0]))
                            .ok_or(ImageRedactionError::DecodeFailed("jpeg_dc_overflow"))?;
                        let mut k = 1usize;
                        while k < 64 {
                            let rs = ac_t.decode(&mut reader)?;
                            if rs == 0x00 {
                                break;
                            }
                            if rs == 0xF0 {
                                if k + 16 > 64 {
                                    return Err(ImageRedactionError::DecodeFailed("jpeg_zrl_oob"));
                                }
                                k += 16;
                                continue;
                            }
                            let run = usize::from(rs >> 4);
                            let size = rs & 0x0F;
                            if size > 10 {
                                return Err(ImageRedactionError::DecodeFailed("jpeg_ac_cat"));
                            }
                            k += run;
                            if k >= 64 {
                                return Err(ImageRedactionError::DecodeFailed("jpeg_ac_oob"));
                            }
                            let val = jpeg_extend(reader.read_bits(size)?, size);
                            let nat = JPEG_ZIGZAG[k];
                            coeffs[nat] = val
                                .checked_mul(i32::from(q[nat]))
                                .ok_or(ImageRedactionError::DecodeFailed("jpeg_ac_overflow"))?;
                            k += 1;
                        }
                        let pixels = idct_8x8(&coeffs);
                        for py in 0..8 {
                            let dst_y = by * 8 + py;
                            let dst_row = dst_y * cw + bx * 8;
                            plane[dst_row..dst_row + 8]
                                .copy_from_slice(&pixels[py * 8..(py + 1) * 8]);
                        }
                    }
                }
                comp_planes.push(plane);
            }
            for py in 0..mcu_h {
                let y = my * mcu_h + py;
                if y >= height as usize {
                    break;
                }
                for px in 0..mcu_w {
                    let x = mx * mcu_w + px;
                    if x >= width as usize {
                        break;
                    }
                    let sample = |ci: usize| -> f64 {
                        let c = &comps[ci];
                        let sx = (px * c.h) / max_h;
                        let sy = (py * c.v) / max_v;
                        f64::from(comp_planes[ci][sy * (c.h * 8) + sx])
                    };
                    let idx = (y * (width as usize) + x) * 3;
                    if comps.len() == 1 {
                        let g = sample(0).round().clamp(0.0, 255.0) as u8;
                        rgb[idx] = g;
                        rgb[idx + 1] = g;
                        rgb[idx + 2] = g;
                    } else {
                        let yv = sample(0);
                        let cb = sample(1) - 128.0;
                        let cr = sample(2) - 128.0;
                        rgb[idx] = (yv + 1.402 * cr).round().clamp(0.0, 255.0) as u8;
                        rgb[idx + 1] = (yv - 0.344_136 * cb - 0.714_136 * cr)
                            .round()
                            .clamp(0.0, 255.0) as u8;
                        rgb[idx + 2] = (yv + 1.772 * cb).round().clamp(0.0, 255.0) as u8;
                    }
                }
            }
            mcu_count += 1;
            if restart_interval > 0
                && mcu_count < total_mcus
                && mcu_count.is_multiple_of(usize::from(restart_interval))
            {
                reader.consume_restart_marker()?;
                dc_pred.fill(0);
            }
        }
    }
    Ok((width, height, rgb))
}
