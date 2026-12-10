use super::jpeg_decode::{JPEG_ZIGZAG, fdct_8x8};
use super::{ImageRedactionError, validate_decoded_dims};

const STD_LUM_QUANT_BASE: [u16; 64] = [
    16, 11, 10, 16, 24, 40, 51, 61, 12, 12, 14, 19, 26, 58, 60, 55, 14, 13, 16, 24, 40, 57, 69, 56,
    14, 17, 22, 29, 51, 87, 80, 62, 18, 22, 37, 56, 68, 109, 103, 77, 24, 35, 55, 64, 81, 104, 113,
    92, 49, 64, 78, 87, 103, 121, 120, 101, 72, 92, 95, 98, 112, 100, 103, 99,
];
const STD_CHR_QUANT_BASE: [u16; 64] = [
    17, 18, 24, 47, 99, 99, 99, 99, 18, 21, 26, 66, 99, 99, 99, 99, 24, 26, 56, 99, 99, 99, 99, 99,
    47, 66, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
    99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
];
const STD_DC_LUM_BITS: [u8; 16] = [0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0];
const STD_DC_LUM_VALS: [u8; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
const STD_DC_CHR_BITS: [u8; 16] = [0, 3, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0];
const STD_DC_CHR_VALS: [u8; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
const STD_AC_LUM_BITS: [u8; 16] = [0, 2, 1, 3, 3, 2, 4, 3, 5, 5, 4, 4, 0, 0, 1, 0x7D];
const STD_AC_LUM_VALS: [u8; 162] = [
    0x01, 0x02, 0x03, 0x00, 0x04, 0x11, 0x05, 0x12, 0x21, 0x31, 0x41, 0x06, 0x13, 0x51, 0x61, 0x07,
    0x22, 0x71, 0x14, 0x32, 0x81, 0x91, 0xA1, 0x08, 0x23, 0x42, 0xB1, 0xC1, 0x15, 0x52, 0xD1, 0xF0,
    0x24, 0x33, 0x62, 0x72, 0x82, 0x09, 0x0A, 0x16, 0x17, 0x18, 0x19, 0x1A, 0x25, 0x26, 0x27, 0x28,
    0x29, 0x2A, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3A, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49,
    0x4A, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5A, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69,
    0x6A, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7A, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89,
    0x8A, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9A, 0xA2, 0xA3, 0xA4, 0xA5, 0xA6, 0xA7,
    0xA8, 0xA9, 0xAA, 0xB2, 0xB3, 0xB4, 0xB5, 0xB6, 0xB7, 0xB8, 0xB9, 0xBA, 0xC2, 0xC3, 0xC4, 0xC5,
    0xC6, 0xC7, 0xC8, 0xC9, 0xCA, 0xD2, 0xD3, 0xD4, 0xD5, 0xD6, 0xD7, 0xD8, 0xD9, 0xDA, 0xE1, 0xE2,
    0xE3, 0xE4, 0xE5, 0xE6, 0xE7, 0xE8, 0xE9, 0xEA, 0xF1, 0xF2, 0xF3, 0xF4, 0xF5, 0xF6, 0xF7, 0xF8,
    0xF9, 0xFA,
];
const STD_AC_CHR_BITS: [u8; 16] = [0, 2, 1, 2, 4, 4, 3, 4, 7, 5, 4, 4, 0, 1, 2, 0x77];
const STD_AC_CHR_VALS: [u8; 162] = [
    0x00, 0x01, 0x02, 0x03, 0x11, 0x04, 0x05, 0x21, 0x31, 0x06, 0x12, 0x41, 0x51, 0x07, 0x61, 0x71,
    0x13, 0x22, 0x32, 0x81, 0x08, 0x14, 0x42, 0x91, 0xA1, 0xB1, 0xC1, 0x09, 0x23, 0x33, 0x52, 0xF0,
    0x15, 0x62, 0x72, 0xD1, 0x0A, 0x16, 0x24, 0x34, 0xE1, 0x25, 0xF1, 0x17, 0x18, 0x19, 0x1A, 0x26,
    0x27, 0x28, 0x29, 0x2A, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3A, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48,
    0x49, 0x4A, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5A, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68,
    0x69, 0x6A, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7A, 0x82, 0x83, 0x84, 0x85, 0x86, 0x87,
    0x88, 0x89, 0x8A, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9A, 0xA2, 0xA3, 0xA4, 0xA5,
    0xA6, 0xA7, 0xA8, 0xA9, 0xAA, 0xB2, 0xB3, 0xB4, 0xB5, 0xB6, 0xB7, 0xB8, 0xB9, 0xBA, 0xC2, 0xC3,
    0xC4, 0xC5, 0xC6, 0xC7, 0xC8, 0xC9, 0xCA, 0xD2, 0xD3, 0xD4, 0xD5, 0xD6, 0xD7, 0xD8, 0xD9, 0xDA,
    0xE2, 0xE3, 0xE4, 0xE5, 0xE6, 0xE7, 0xE8, 0xE9, 0xEA, 0xF2, 0xF3, 0xF4, 0xF5, 0xF6, 0xF7, 0xF8,
    0xF9, 0xFA,
];

fn build_jpeg_huff_enc(bits: &[u8; 16], vals: &[u8]) -> [(u16, u8); 256] {
    let mut table = [(0u16, 0u8); 256];
    let mut code = 0u16;
    let mut idx = 0usize;
    for (len_idx, &count) in bits.iter().enumerate() {
        let len = (len_idx + 1) as u8;
        for _ in 0..count {
            let sym = vals[idx] as usize;
            table[sym] = (code, len);
            code += 1;
            idx += 1;
        }
        code <<= 1;
    }
    table
}

pub(super) struct JpegBitWriter {
    out: Vec<u8>,
    buf: u32,
    bits: u8,
}

impl JpegBitWriter {
    pub(super) fn new(out: Vec<u8>) -> Self {
        Self {
            out,
            buf: 0,
            bits: 0,
        }
    }
    pub(super) fn write_bits(&mut self, value: u32, n: u8) {
        if n == 0 {
            return;
        }
        let mask = (1u32 << n) - 1;
        self.buf = (self.buf << n) | (value & mask);
        self.bits += n;
        while self.bits >= 8 {
            self.bits -= 8;
            let byte = ((self.buf >> self.bits) & 0xFF) as u8;
            self.out.push(byte);
            if byte == 0xFF {
                self.out.push(0x00);
            }
        }
    }
    pub(super) fn finish(mut self) -> Vec<u8> {
        if self.bits > 0 {
            let pad = 8 - self.bits;
            self.write_bits((1u32 << pad) - 1, pad);
        }
        self.out
    }
}

fn jpeg_category_and_bits(v: i32) -> (u8, u32) {
    if v == 0 {
        return (0, 0);
    }
    let abs = v.unsigned_abs();
    let cat = (32 - abs.leading_zeros()) as u8;
    let bits = if v > 0 {
        abs
    } else {
        ((1u32 << cat) - 1) - abs
    };
    (cat, bits)
}

fn scale_quant_table(base: &[u16; 64], quality: u16) -> [u8; 64] {
    let scale = if quality < 50 {
        5000 / quality
    } else {
        200 - quality * 2
    };
    let mut out = [0u8; 64];
    for i in 0..64 {
        let q = (u32::from(base[i]) * u32::from(scale) + 50) / 100;
        out[i] = q.clamp(1, 255) as u8;
    }
    out
}

pub(crate) fn encode_jpeg_rgb(
    width: u32,
    height: u32,
    rgb: &[u8],
) -> Result<Vec<u8>, ImageRedactionError> {
    validate_decoded_dims(width, height, None)?;
    if width > u32::from(u16::MAX) || height > u32::from(u16::MAX) {
        return Err(ImageRedactionError::InvalidImageDimensions);
    }
    if rgb.len() != (width as usize) * (height as usize) * 3 {
        return Err(ImageRedactionError::EncodeFailed("jpeg_buffer_len"));
    }
    let q_lum = scale_quant_table(&STD_LUM_QUANT_BASE, 85);
    let q_chr = scale_quant_table(&STD_CHR_QUANT_BASE, 85);
    let dc_lum = build_jpeg_huff_enc(&STD_DC_LUM_BITS, &STD_DC_LUM_VALS);
    let ac_lum = build_jpeg_huff_enc(&STD_AC_LUM_BITS, &STD_AC_LUM_VALS);
    let dc_chr = build_jpeg_huff_enc(&STD_DC_CHR_BITS, &STD_DC_CHR_VALS);
    let ac_chr = build_jpeg_huff_enc(&STD_AC_CHR_BITS, &STD_AC_CHR_VALS);

    let mut out = Vec::with_capacity((width as usize * height as usize) / 2 + 1024);
    // SOI
    out.extend_from_slice(&[0xFF, 0xD8]);
    // APP0 (JFIF 1.01)
    out.extend_from_slice(&[
        0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F', 0x00, 0x01, 0x01, 0x00, 0x00, 0x01, 0x00,
        0x01, 0x00, 0x00,
    ]);
    // DQT (0 = lum, 1 = chr)
    for (id, tbl) in [(0u8, &q_lum), (1u8, &q_chr)] {
        out.extend_from_slice(&[0xFF, 0xDB, 0x00, 67, id]);
        for &nat in &JPEG_ZIGZAG {
            out.push(tbl[nat]);
        }
    }
    // SOF0 (8-bit, 3 components, 4:4:4 sampling 1x1)
    out.extend_from_slice(&[0xFF, 0xC0, 0x00, 17, 8]);
    out.extend_from_slice(&(height as u16).to_be_bytes());
    out.extend_from_slice(&(width as u16).to_be_bytes());
    out.extend_from_slice(&[3, 1, 0x11, 0, 2, 0x11, 1, 3, 0x11, 1]);
    // DHT
    for (info, bits, vals) in [
        (0x00u8, &STD_DC_LUM_BITS, STD_DC_LUM_VALS.as_slice()),
        (0x10u8, &STD_AC_LUM_BITS, STD_AC_LUM_VALS.as_slice()),
        (0x01u8, &STD_DC_CHR_BITS, STD_DC_CHR_VALS.as_slice()),
        (0x11u8, &STD_AC_CHR_BITS, STD_AC_CHR_VALS.as_slice()),
    ] {
        let len = (2 + 1 + 16 + vals.len()) as u16;
        out.extend_from_slice(&[0xFF, 0xC4]);
        out.extend_from_slice(&len.to_be_bytes());
        out.push(info);
        out.extend_from_slice(bits);
        out.extend_from_slice(vals);
    }
    // SOS
    out.extend_from_slice(&[0xFF, 0xDA, 0x00, 12, 3, 1, 0x00, 2, 0x11, 3, 0x11, 0, 63, 0]);

    let mut bw = JpegBitWriter::new(out);
    let mut prev_dc = [0i32; 3];
    let blocks_x = (width as usize).div_ceil(8);
    let blocks_y = (height as usize).div_ceil(8);
    let w_usize = width as usize;
    let h_usize = height as usize;

    let encode_block = |bw: &mut JpegBitWriter,
                        block: &[f64; 64],
                        q: &[u8; 64],
                        dc_tbl: &[(u16, u8); 256],
                        ac_tbl: &[(u16, u8); 256],
                        prev: &mut i32| {
        let dct = fdct_8x8(block);
        let mut zz = [0i32; 64];
        for (k, &nat) in JPEG_ZIGZAG.iter().enumerate() {
            zz[k] = (dct[nat] / f64::from(q[nat])).round() as i32;
        }
        let diff = zz[0] - *prev;
        *prev = zz[0];
        let (dc_cat, dc_bits) = jpeg_category_and_bits(diff);
        let (dc_code, dc_len) = dc_tbl[dc_cat as usize];
        bw.write_bits(u32::from(dc_code), dc_len);
        bw.write_bits(dc_bits, dc_cat);

        let mut last_nz = 63usize;
        while last_nz > 0 && zz[last_nz] == 0 {
            last_nz -= 1;
        }
        if last_nz == 0 {
            let (eob_code, eob_len) = ac_tbl[0x00];
            bw.write_bits(u32::from(eob_code), eob_len);
            return;
        }
        let mut run = 0u8;
        for &val in &zz[1..=last_nz] {
            if val == 0 {
                run += 1;
                if run == 16 {
                    let (zrl_code, zrl_len) = ac_tbl[0xF0];
                    bw.write_bits(u32::from(zrl_code), zrl_len);
                    run = 0;
                }
            } else {
                let (cat, bits) = jpeg_category_and_bits(val);
                let sym = ((run << 4) | cat) as usize;
                let (ac_code, ac_len) = ac_tbl[sym];
                bw.write_bits(u32::from(ac_code), ac_len);
                bw.write_bits(bits, cat);
                run = 0;
            }
        }
        if last_nz < 63 {
            let (eob_code, eob_len) = ac_tbl[0x00];
            bw.write_bits(u32::from(eob_code), eob_len);
        }
    };

    for by in 0..blocks_y {
        for bx in 0..blocks_x {
            let mut y_blk = [0.0f64; 64];
            let mut cb_blk = [0.0f64; 64];
            let mut cr_blk = [0.0f64; 64];
            for py in 0..8 {
                let sy = (by * 8 + py).min(h_usize - 1);
                for px in 0..8 {
                    let sx = (bx * 8 + px).min(w_usize - 1);
                    let idx = (sy * w_usize + sx) * 3;
                    let r = f64::from(rgb[idx]);
                    let g = f64::from(rgb[idx + 1]);
                    let b = f64::from(rgb[idx + 2]);
                    let bi = py * 8 + px;
                    y_blk[bi] = 0.299 * r + 0.587 * g + 0.114 * b - 128.0;
                    cb_blk[bi] = -0.168_736 * r - 0.331_264 * g + 0.5 * b;
                    cr_blk[bi] = 0.5 * r - 0.418_688 * g - 0.081_312 * b;
                }
            }
            encode_block(&mut bw, &y_blk, &q_lum, &dc_lum, &ac_lum, &mut prev_dc[0]);
            encode_block(&mut bw, &cb_blk, &q_chr, &dc_chr, &ac_chr, &mut prev_dc[1]);
            encode_block(&mut bw, &cr_blk, &q_chr, &dc_chr, &ac_chr, &mut prev_dc[2]);
        }
    }
    let mut out = bw.finish();
    out.extend_from_slice(&[0xFF, 0xD9]);
    Ok(out)
}
