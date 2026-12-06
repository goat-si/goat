//! Minimal ITU-T T.81 baseline JFIF 4:4:4 YCbCr JPEG encoder for cross-OS live preview frames.

use std::f32::consts::PI;

use super::png_to_jpeg::RgbImage;

const ZIGZAG: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20,
    13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59,
    52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

const STD_LUMA_QUANT: [u8; 64] = [
    16, 11, 10, 16, 24, 40, 51, 61, 12, 12, 14, 19, 26, 58, 60, 55, 14, 13, 16, 24, 40, 57, 69, 56,
    14, 17, 22, 29, 51, 87, 80, 62, 18, 22, 37, 56, 68, 109, 103, 77, 24, 35, 55, 64, 81, 104, 113,
    92, 49, 64, 78, 87, 103, 121, 120, 101, 72, 92, 95, 98, 112, 100, 103, 99,
];

const STD_CHROMA_QUANT: [u8; 64] = [
    17, 18, 24, 47, 99, 99, 99, 99, 18, 21, 26, 66, 99, 99, 99, 99, 24, 26, 56, 99, 99, 99, 99, 99,
    47, 66, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
    99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
];

const DC_LUMA_BITS: [u8; 16] = [0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0];
const DC_LUMA_VALS: [u8; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
const DC_CHROMA_BITS: [u8; 16] = [0, 3, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0];
const DC_CHROMA_VALS: [u8; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];

const AC_LUMA_BITS: [u8; 16] = [0, 2, 1, 3, 3, 2, 4, 3, 5, 5, 4, 4, 0, 0, 1, 125];
const AC_LUMA_VALS: [u8; 162] = [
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

const AC_CHROMA_BITS: [u8; 16] = [0, 2, 1, 2, 4, 4, 3, 4, 7, 5, 4, 4, 0, 1, 2, 119];
const AC_CHROMA_VALS: [u8; 162] = [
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

fn build_huffman_lut(bits: &[u8; 16], vals: &[u8]) -> [(u16, u8); 256] {
    let mut lut = [(0u16, 0u8); 256];
    let mut code = 0u16;
    let mut k = 0usize;
    for (i, &count) in bits.iter().enumerate() {
        let bit_len = (i + 1) as u8;
        for _ in 0..count {
            lut[usize::from(vals[k])] = (code, bit_len);
            code += 1;
            k += 1;
        }
        code <<= 1;
    }
    lut
}

fn scale_quant_table(base: &[u8; 64], quality: u8) -> [u8; 64] {
    let q = u32::from(quality.clamp(1, 95));
    let scale = if q < 50 { 5000 / q } else { 200 - 2 * q };
    let mut out = [0u8; 64];
    for (i, &v) in base.iter().enumerate() {
        let scaled = (u32::from(v) * scale + 50) / 100;
        out[i] = scaled.clamp(1, 255) as u8;
    }
    out
}

struct JpegBitWriter {
    out: Vec<u8>,
    bit_buf: u32,
    bit_count: u8,
}

impl JpegBitWriter {
    fn new(cap: usize) -> Self {
        Self {
            out: Vec::with_capacity(cap),
            bit_buf: 0,
            bit_count: 0,
        }
    }

    fn write_bits(&mut self, bits: u16, count: u8) {
        self.bit_buf = (self.bit_buf << count) | (u32::from(bits) & ((1u32 << count) - 1));
        self.bit_count += count;
        while self.bit_count >= 8 {
            self.bit_count -= 8;
            let byte = ((self.bit_buf >> self.bit_count) & 0xFF) as u8;
            self.out.push(byte);
            if byte == 0xFF {
                self.out.push(0x00);
            }
        }
    }

    fn flush_padding(&mut self) {
        if self.bit_count > 0 {
            let pad = 8 - self.bit_count;
            self.write_bits((1u16 << pad) - 1, pad);
        }
    }
}

fn dct_cos_table() -> [[f32; 8]; 8] {
    let mut t = [[0.0f32; 8]; 8];
    for (u, row) in t.iter_mut().enumerate() {
        let alpha = if u == 0 {
            1.0 / 8.0f32.sqrt()
        } else {
            (2.0 / 8.0f32).sqrt()
        };
        for (x, cell) in row.iter_mut().enumerate() {
            *cell = alpha * (((2 * x + 1) as f32) * (u as f32) * PI / 16.0).cos();
        }
    }
    t
}

fn fdct_quantize_zigzag(block: &[f32; 64], cos: &[[f32; 8]; 8], quant_zz: &[u8; 64]) -> [i16; 64] {
    let mut tmp = [0.0f32; 64];
    for r in 0..8 {
        let row = r * 8;
        for u in 0..8 {
            let mut sum = 0.0f32;
            for x in 0..8 {
                sum += block[row + x] * cos[u][x];
            }
            tmp[row + u] = sum;
        }
    }
    let mut dct = [0.0f32; 64];
    for v in 0..8 {
        for u in 0..8 {
            let mut sum = 0.0f32;
            for y in 0..8 {
                sum += tmp[y * 8 + u] * cos[v][y];
            }
            dct[v * 8 + u] = sum;
        }
    }
    let mut out = [0i16; 64];
    for i in 0..64 {
        let q = f32::from(quant_zz[i]);
        out[i] = (dct[ZIGZAG[i]] / q).round() as i16;
    }
    out
}

fn bit_category(v: i16) -> (u8, u16) {
    if v == 0 {
        return (0, 0);
    }
    let abs = v.unsigned_abs();
    let cat = (16 - abs.leading_zeros()) as u8;
    let bits = if v > 0 {
        abs
    } else {
        ((1u16 << cat) - 1) - abs
    };
    (cat, bits)
}

fn encode_block(
    bw: &mut JpegBitWriter,
    coeffs: &[i16; 64],
    prev_dc: &mut i16,
    dc_lut: &[(u16, u8); 256],
    ac_lut: &[(u16, u8); 256],
) {
    let diff = (coeffs[0] - *prev_dc).clamp(-2047, 2047);
    *prev_dc = coeffs[0];
    let (dc_cat, dc_bits) = bit_category(diff);
    let (hcode, hlen) = dc_lut[usize::from(dc_cat)];
    bw.write_bits(hcode, hlen);
    if dc_cat > 0 {
        bw.write_bits(dc_bits, dc_cat);
    }

    let mut zero_run = 0u8;
    for &raw_ac in &coeffs[1..] {
        let ac = raw_ac.clamp(-1023, 1023);
        if ac == 0 {
            zero_run += 1;
            continue;
        }
        while zero_run >= 16 {
            let (zcode, zlen) = ac_lut[0xF0];
            bw.write_bits(zcode, zlen);
            zero_run -= 16;
        }
        let (cat, bits) = bit_category(ac);
        let sym = (zero_run << 4) | cat;
        let (hcode, hlen) = ac_lut[usize::from(sym)];
        bw.write_bits(hcode, hlen);
        bw.write_bits(bits, cat);
        zero_run = 0;
    }
    if zero_run > 0 {
        let (eob_code, eob_len) = ac_lut[0x00];
        bw.write_bits(eob_code, eob_len);
    }
}

fn write_dqt(out: &mut Vec<u8>, id: u8, table_zz: &[u8; 64]) {
    out.extend_from_slice(&[0xFF, 0xDB, 0x00, 67, id]);
    out.extend_from_slice(table_zz);
}

fn write_dht(out: &mut Vec<u8>, class_and_id: u8, bits: &[u8; 16], vals: &[u8]) {
    let len = (2 + 1 + 16 + vals.len()) as u16;
    out.extend_from_slice(&[0xFF, 0xC4]);
    out.extend_from_slice(&len.to_be_bytes());
    out.push(class_and_id);
    out.extend_from_slice(bits);
    out.extend_from_slice(vals);
}

/// Encodes an RGB8 image into a standard baseline JFIF JPEG (`4:4:4` YCbCr).
pub(crate) fn encode_baseline_jpeg(img: &RgbImage, quality: u8) -> Vec<u8> {
    let luma_q_nat = scale_quant_table(&STD_LUMA_QUANT, quality);
    let chroma_q_nat = scale_quant_table(&STD_CHROMA_QUANT, quality);
    let mut luma_q_zz = [0u8; 64];
    let mut chroma_q_zz = [0u8; 64];
    for i in 0..64 {
        luma_q_zz[i] = luma_q_nat[ZIGZAG[i]];
        chroma_q_zz[i] = chroma_q_nat[ZIGZAG[i]];
    }

    let dc_luma = build_huffman_lut(&DC_LUMA_BITS, &DC_LUMA_VALS);
    let dc_chroma = build_huffman_lut(&DC_CHROMA_BITS, &DC_CHROMA_VALS);
    let ac_luma = build_huffman_lut(&AC_LUMA_BITS, &AC_LUMA_VALS);
    let ac_chroma = build_huffman_lut(&AC_CHROMA_BITS, &AC_CHROMA_VALS);
    let cos = dct_cos_table();

    let mut bw = JpegBitWriter::new((img.width as usize * img.height as usize / 2).max(1024));
    bw.out.extend_from_slice(&[
        0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F', 0x00, 0x01, 0x01, 0x00, 0x00,
        0x01, 0x00, 0x01, 0x00, 0x00,
    ]);
    write_dqt(&mut bw.out, 0, &luma_q_zz);
    write_dqt(&mut bw.out, 1, &chroma_q_zz);

    let w16 = (img.width as u16).to_be_bytes();
    let h16 = (img.height as u16).to_be_bytes();
    bw.out.extend_from_slice(&[
        0xFF, 0xC0, 0x00, 17, 8, h16[0], h16[1], w16[0], w16[1], 3, 1, 0x11, 0, 2, 0x11, 1, 3,
        0x11, 1,
    ]);

    write_dht(&mut bw.out, 0x00, &DC_LUMA_BITS, &DC_LUMA_VALS);
    write_dht(&mut bw.out, 0x10, &AC_LUMA_BITS, &AC_LUMA_VALS);
    write_dht(&mut bw.out, 0x01, &DC_CHROMA_BITS, &DC_CHROMA_VALS);
    write_dht(&mut bw.out, 0x11, &AC_CHROMA_BITS, &AC_CHROMA_VALS);

    bw.out.extend_from_slice(&[
        0xFF, 0xDA, 0x00, 12, 3, 1, 0x00, 2, 0x11, 3, 0x11, 0x00, 0x3F, 0x00,
    ]);

    let mut prev_y = 0i16;
    let mut prev_cb = 0i16;
    let mut prev_cr = 0i16;
    let w = img.width as usize;
    let h = img.height as usize;

    for by in (0..h).step_by(8) {
        for bx in (0..w).step_by(8) {
            let mut yb = [0.0f32; 64];
            let mut cbb = [0.0f32; 64];
            let mut crb = [0.0f32; 64];
            for dy in 0..8 {
                let sy = (by + dy).min(h - 1);
                let row = sy * w * 3;
                for dx in 0..8 {
                    let sx = (bx + dx).min(w - 1);
                    let off = row + sx * 3;
                    let r = f32::from(img.pixels[off]);
                    let g = f32::from(img.pixels[off + 1]);
                    let b = f32::from(img.pixels[off + 2]);
                    let i = dy * 8 + dx;
                    yb[i] = 0.299 * r + 0.587 * g + 0.114 * b - 128.0;
                    cbb[i] = -0.168736 * r - 0.331264 * g + 0.5 * b;
                    crb[i] = 0.5 * r - 0.418688 * g - 0.081312 * b;
                }
            }
            let yq = fdct_quantize_zigzag(&yb, &cos, &luma_q_zz);
            let cbq = fdct_quantize_zigzag(&cbb, &cos, &chroma_q_zz);
            let crq = fdct_quantize_zigzag(&crb, &cos, &chroma_q_zz);
            encode_block(&mut bw, &yq, &mut prev_y, &dc_luma, &ac_luma);
            encode_block(&mut bw, &cbq, &mut prev_cb, &dc_chroma, &ac_chroma);
            encode_block(&mut bw, &crq, &mut prev_cr, &dc_chroma, &ac_chroma);
        }
    }

    bw.flush_padding();
    bw.out.extend_from_slice(&[0xFF, 0xD9]);
    bw.out
}
