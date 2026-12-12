//! QR Code symbols for the terminal: byte mode, versions 1-40, the mask of lowest penalty.
//!
//! A port of Project Nayuki's QR Code generator library, the library the web vendors in
//! `packages/shared/src/qrCode.ts`, so both draw the same symbol for the same text and error
//! correction level (byte mode only: the approval URIs always contain lowercase letters).
//!
//! Copyright (c) Project Nayuki. (MIT License)
//! https://www.nayuki.io/page/qr-code-generator-library
//!
//! Permission is hereby granted, free of charge, to any person obtaining a copy of
//! this software and associated documentation files (the "Software"), to deal in
//! the Software without restriction, including without limitation the rights to
//! use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of
//! the Software, and to permit persons to whom the Software is furnished to do so,
//! subject to the following conditions:
//! - The above copyright notice and this permission notice shall be included in
//!   all copies or substantial portions of the Software.
//! - The Software is provided "as is", without warranty of any kind, express or
//!   implied, including but not limited to the warranties of merchantability,
//!   fitness for a particular purpose and noninfringement. In no event shall the
//!   authors or copyright holders be liable for any claim, damages or other
//!   liability, whether in an action of contract, tort or otherwise, arising from,
//!   out of or in connection with the Software or the use or other dealings in the
//!   Software.

/// Error correction level. A symbol is boosted to the highest level that fits its version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    not(test),
    allow(
        dead_code,
        reason = "the terminal draws at M; L stays for parity with the web encoder and its golden test"
    )
)]
pub enum Ecc {
    Low,
    Medium,
    Quartile,
    High,
}

impl Ecc {
    fn ordinal(self) -> usize {
        match self {
            Self::Low => 0,
            Self::Medium => 1,
            Self::Quartile => 2,
            Self::High => 3,
        }
    }

    fn format_bits(self) -> u32 {
        match self {
            Self::Low => 1,
            Self::Medium => 0,
            Self::Quartile => 3,
            Self::High => 2,
        }
    }
}

/// The data does not fit a version 40 symbol at the asked level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DataTooLong;

/// A finished symbol: `size` x `size` modules, dark or light.
pub struct QrCode {
    version: u8,
    size: usize,
    ecc: Ecc,
    mask: u8,
    modules: Vec<bool>,
    is_function: Vec<bool>,
}

const PENALTY_N1: u32 = 3;
const PENALTY_N2: u32 = 3;
const PENALTY_N3: u32 = 40;
const PENALTY_N4: u32 = 10;

impl QrCode {
    /// The smallest symbol that holds `data` in byte mode at `ecl` (boosted when the version has room).
    pub fn encode_bytes(data: &[u8], mut ecl: Ecc) -> Result<Self, DataTooLong> {
        let mut version = 1u8;
        let used_bits = loop {
            let count_bits = char_count_bits(version);
            let capacity = num_data_codewords(version, ecl) * 8;
            let used = (data.len() < 1 << count_bits).then(|| 4 + count_bits + data.len() * 8);
            if let Some(used) = used
                && used <= capacity
            {
                break used;
            }
            if version >= 40 {
                return Err(DataTooLong);
            }
            version += 1;
        };
        for boosted in [Ecc::Medium, Ecc::Quartile, Ecc::High] {
            if used_bits <= num_data_codewords(version, boosted) * 8 {
                ecl = boosted;
            }
        }
        let mut bits = Bits::default();
        bits.append(0x4, 4);
        bits.append(data.len() as u32, char_count_bits(version));
        for &byte in data {
            bits.append(u32::from(byte), 8);
        }
        let capacity = num_data_codewords(version, ecl) * 8;
        bits.append(0, (capacity - bits.len()).min(4));
        bits.append(0, (8 - bits.len() % 8) % 8);
        let mut pad = 0xEC;
        while bits.len() < capacity {
            bits.append(pad, 8);
            pad ^= 0xEC ^ 0x11;
        }
        Ok(Self::with_codewords(version, ecl, &bits.into_bytes()))
    }

    /// Whether the module at column `x`, row `y` is dark; false outside the symbol.
    pub fn module(&self, x: usize, y: usize) -> bool {
        x < self.size && y < self.size && self.modules[y * self.size + x]
    }

    /// The symbol for a terminal: two module rows per line with half blocks, dark modules black on a white background
    /// through 256-color escapes (the same on dark and light terminal themes), `quiet` light modules all around.
    pub fn to_terminal(&self, quiet: usize) -> String {
        let span = self.size + 2 * quiet;
        let dark =
            |x: usize, y: usize| x >= quiet && y >= quiet && self.module(x - quiet, y - quiet);
        let mut out = String::new();
        for y in (0..span).step_by(2) {
            out.push_str("\x1b[38;5;16;48;5;231m");
            for x in 0..span {
                out.push(match (dark(x, y), y + 1 < span && dark(x, y + 1)) {
                    (true, true) => '\u{2588}',
                    (true, false) => '\u{2580}',
                    (false, true) => '\u{2584}',
                    (false, false) => ' ',
                });
            }
            out.push_str("\x1b[0m\n");
        }
        out
    }

    fn with_codewords(version: u8, ecc: Ecc, data: &[u8]) -> Self {
        let size = usize::from(version) * 4 + 17;
        let mut qr = Self {
            version,
            size,
            ecc,
            mask: 0,
            modules: vec![false; size * size],
            is_function: vec![false; size * size],
        };
        qr.draw_function_patterns();
        let all = qr.add_ecc_and_interleave(data);
        qr.draw_codewords(&all);
        let mut best: Option<(u32, u8)> = None;
        for mask in 0..8 {
            qr.apply_mask(mask);
            qr.draw_format_bits(mask);
            let penalty = qr.penalty_score();
            if best.is_none_or(|(least, _)| penalty < least) {
                best = Some((penalty, mask));
            }
            qr.apply_mask(mask);
        }
        let mask = best.map_or(0, |(_, mask)| mask);
        qr.mask = mask;
        qr.apply_mask(mask);
        qr.draw_format_bits(mask);
        qr.is_function = Vec::new();
        qr
    }

    fn set_function(&mut self, x: usize, y: usize, dark: bool) {
        self.modules[y * self.size + x] = dark;
        self.is_function[y * self.size + x] = true;
    }

    fn draw_function_patterns(&mut self) {
        for i in 0..self.size {
            self.set_function(6, i, i % 2 == 0);
            self.set_function(i, 6, i % 2 == 0);
        }
        let far = self.size as i32 - 4;
        self.draw_finder(3, 3);
        self.draw_finder(far, 3);
        self.draw_finder(3, far);
        let positions = alignment_positions(self.version);
        let n = positions.len();
        for i in 0..n {
            for j in 0..n {
                let corner = (i == 0 && (j == 0 || j == n - 1)) || (i == n - 1 && j == 0);
                if !corner {
                    self.draw_alignment(positions[i], positions[j]);
                }
            }
        }
        self.draw_format_bits(0);
        self.draw_version();
    }

    fn draw_format_bits(&mut self, mask: u8) {
        let data = (self.ecc.format_bits() << 3) | u32::from(mask);
        let mut rem = data;
        for _ in 0..10 {
            rem = (rem << 1) ^ ((rem >> 9) * 0x537);
        }
        let bits = ((data << 10) | rem) ^ 0x5412;
        let size = self.size;
        for i in 0..=5 {
            self.set_function(8, i, bit(bits, i));
        }
        self.set_function(8, 7, bit(bits, 6));
        self.set_function(8, 8, bit(bits, 7));
        self.set_function(7, 8, bit(bits, 8));
        for i in 9..15 {
            self.set_function(14 - i, 8, bit(bits, i));
        }
        for i in 0..8 {
            self.set_function(size - 1 - i, 8, bit(bits, i));
        }
        for i in 8..15 {
            self.set_function(8, size - 15 + i, bit(bits, i));
        }
        self.set_function(8, size - 8, true);
    }

    fn draw_version(&mut self) {
        if self.version < 7 {
            return;
        }
        let mut rem = u32::from(self.version);
        for _ in 0..12 {
            rem = (rem << 1) ^ ((rem >> 11) * 0x1F25);
        }
        let bits = (u32::from(self.version) << 12) | rem;
        for i in 0..18 {
            let dark = bit(bits, i);
            let a = self.size - 11 + i % 3;
            let b = i / 3;
            self.set_function(a, b, dark);
            self.set_function(b, a, dark);
        }
    }

    fn draw_finder(&mut self, x: i32, y: i32) {
        for dy in -4i32..=4 {
            for dx in -4i32..=4 {
                let dist = dx.abs().max(dy.abs());
                let (xx, yy) = (x + dx, y + dy);
                if (0..self.size as i32).contains(&xx) && (0..self.size as i32).contains(&yy) {
                    self.set_function(xx as usize, yy as usize, dist != 2 && dist != 4);
                }
            }
        }
    }

    fn draw_alignment(&mut self, x: usize, y: usize) {
        for dy in -2i32..=2 {
            for dx in -2i32..=2 {
                let xx = (x as i32 + dx) as usize;
                let yy = (y as i32 + dy) as usize;
                self.set_function(xx, yy, dx.abs().max(dy.abs()) != 1);
            }
        }
    }

    fn add_ecc_and_interleave(&self, data: &[u8]) -> Vec<u8> {
        let (ver, ord) = (usize::from(self.version), self.ecc.ordinal());
        let num_blocks = usize::from(NUM_ERROR_CORRECTION_BLOCKS[ord][ver]);
        let block_ecc_len = usize::from(ECC_CODEWORDS_PER_BLOCK[ord][ver]);
        let raw_codewords = num_raw_data_modules(self.version) / 8;
        let num_short_blocks = num_blocks - raw_codewords % num_blocks;
        let short_block_len = raw_codewords / num_blocks;
        let divisor = reed_solomon_divisor(block_ecc_len);
        let mut blocks: Vec<Vec<u8>> = Vec::with_capacity(num_blocks);
        let mut k = 0;
        for i in 0..num_blocks {
            let len = short_block_len - block_ecc_len + usize::from(i >= num_short_blocks);
            let mut block = data[k..k + len].to_vec();
            k += len;
            let ecc = reed_solomon_remainder(&block, &divisor);
            if i < num_short_blocks {
                block.push(0);
            }
            block.extend_from_slice(&ecc);
            blocks.push(block);
        }
        let mut result = Vec::with_capacity(raw_codewords);
        for i in 0..blocks[0].len() {
            for (j, block) in blocks.iter().enumerate() {
                if i != short_block_len - block_ecc_len || j >= num_short_blocks {
                    result.push(block[i]);
                }
            }
        }
        result
    }

    fn draw_codewords(&mut self, data: &[u8]) {
        let size = self.size;
        let mut i = 0usize;
        let mut right = size as i32 - 1;
        while right >= 1 {
            if right == 6 {
                right = 5;
            }
            for vert in 0..size {
                for j in 0..2 {
                    let x = right as usize - j;
                    let upward = (right + 1) & 2 == 0;
                    let y = if upward { size - 1 - vert } else { vert };
                    if !self.is_function[y * size + x] && i < data.len() * 8 {
                        self.modules[y * size + x] = bit(u32::from(data[i >> 3]), 7 - (i & 7));
                        i += 1;
                    }
                }
            }
            right -= 2;
        }
    }

    fn apply_mask(&mut self, mask: u8) {
        let size = self.size;
        for y in 0..size {
            for x in 0..size {
                let invert = match mask {
                    0 => (x + y) % 2 == 0,
                    1 => y % 2 == 0,
                    2 => x % 3 == 0,
                    3 => (x + y) % 3 == 0,
                    4 => (x / 3 + y / 2) % 2 == 0,
                    5 => x * y % 2 + x * y % 3 == 0,
                    6 => (x * y % 2 + x * y % 3) % 2 == 0,
                    _ => ((x + y) % 2 + x * y % 3) % 2 == 0,
                };
                let at = y * size + x;
                if invert && !self.is_function[at] {
                    self.modules[at] = !self.modules[at];
                }
            }
        }
    }

    fn penalty_score(&self) -> u32 {
        let size = self.size;
        let mut result = 0u32;
        for line in 0..2 {
            for a in 0..size {
                let mut run_dark = false;
                let mut run = 0usize;
                let mut history = [0usize; 7];
                for b in 0..size {
                    let dark = if line == 0 {
                        self.module(b, a)
                    } else {
                        self.module(a, b)
                    };
                    if dark == run_dark {
                        run += 1;
                        if run == 5 {
                            result += PENALTY_N1;
                        } else if run > 5 {
                            result += 1;
                        }
                    } else {
                        self.add_history(run, &mut history);
                        if !run_dark {
                            result += self.count_patterns(&history) * PENALTY_N3;
                        }
                        run_dark = dark;
                        run = 1;
                    }
                }
                result += self.terminate_and_count(run_dark, run, &mut history) * PENALTY_N3;
            }
        }
        for y in 0..size - 1 {
            for x in 0..size - 1 {
                let dark = self.module(x, y);
                if dark == self.module(x + 1, y)
                    && dark == self.module(x, y + 1)
                    && dark == self.module(x + 1, y + 1)
                {
                    result += PENALTY_N2;
                }
            }
        }
        let dark = self.modules.iter().filter(|&&d| d).count() as i64;
        let total = (size * size) as i64;
        let k = ((dark * 20 - total * 10).abs() + total - 1) / total - 1;
        result + k as u32 * PENALTY_N4
    }

    fn add_history(&self, mut run: usize, history: &mut [usize; 7]) {
        if history[0] == 0 {
            run += self.size;
        }
        history.copy_within(0..6, 1);
        history[0] = run;
    }

    fn count_patterns(&self, history: &[usize; 7]) -> u32 {
        let n = history[1];
        let core =
            n > 0 && history[2] == n && history[3] == n * 3 && history[4] == n && history[5] == n;
        u32::from(core && history[0] >= n * 4 && history[6] >= n)
            + u32::from(core && history[6] >= n * 4 && history[0] >= n)
    }

    fn terminate_and_count(&self, run_dark: bool, mut run: usize, history: &mut [usize; 7]) -> u32 {
        if run_dark {
            self.add_history(run, history);
            run = 0;
        }
        run += self.size;
        self.add_history(run, history);
        self.count_patterns(history)
    }
}

#[derive(Default)]
struct Bits(Vec<bool>);

impl Bits {
    fn append(&mut self, value: u32, len: usize) {
        for i in (0..len).rev() {
            self.0.push((value >> i) & 1 != 0);
        }
    }

    fn len(&self) -> usize {
        self.0.len()
    }

    fn into_bytes(self) -> Vec<u8> {
        let mut bytes = vec![0u8; self.0.len().div_ceil(8)];
        for (i, &b) in self.0.iter().enumerate() {
            bytes[i >> 3] |= u8::from(b) << (7 - (i & 7));
        }
        bytes
    }
}

fn bit(value: u32, i: usize) -> bool {
    (value >> i) & 1 != 0
}

fn char_count_bits(version: u8) -> usize {
    if version < 10 { 8 } else { 16 }
}

fn alignment_positions(version: u8) -> Vec<usize> {
    if version == 1 {
        return Vec::new();
    }
    let version = usize::from(version);
    let count = version / 7 + 2;
    let step = if version == 32 {
        26
    } else {
        (version * 4 + 4).div_ceil(count * 2 - 2) * 2
    };
    let mut result = vec![6];
    let mut pos = version * 4 + 17 - 7;
    while result.len() < count {
        result.insert(1, pos);
        pos -= step;
    }
    result
}

fn num_raw_data_modules(version: u8) -> usize {
    let ver = usize::from(version);
    let mut result = (16 * ver + 128) * ver + 64;
    if ver >= 2 {
        let count = ver / 7 + 2;
        result -= (25 * count - 10) * count - 55;
        if ver >= 7 {
            result -= 36;
        }
    }
    result
}

fn num_data_codewords(version: u8, ecl: Ecc) -> usize {
    let (ver, ord) = (usize::from(version), ecl.ordinal());
    num_raw_data_modules(version) / 8
        - usize::from(ECC_CODEWORDS_PER_BLOCK[ord][ver])
            * usize::from(NUM_ERROR_CORRECTION_BLOCKS[ord][ver])
}

fn reed_solomon_divisor(degree: usize) -> Vec<u8> {
    let mut result = vec![0u8; degree];
    result[degree - 1] = 1;
    let mut root = 1u8;
    for _ in 0..degree {
        for j in 0..degree {
            result[j] = reed_solomon_multiply(result[j], root);
            if j + 1 < degree {
                result[j] ^= result[j + 1];
            }
        }
        root = reed_solomon_multiply(root, 0x02);
    }
    result
}

fn reed_solomon_remainder(data: &[u8], divisor: &[u8]) -> Vec<u8> {
    let mut result = vec![0u8; divisor.len()];
    for &b in data {
        let factor = b ^ result.remove(0);
        result.push(0);
        for (r, &coef) in result.iter_mut().zip(divisor) {
            *r ^= reed_solomon_multiply(coef, factor);
        }
    }
    result
}

fn reed_solomon_multiply(x: u8, y: u8) -> u8 {
    let mut z = 0u32;
    for i in (0..8).rev() {
        z = (z << 1) ^ ((z >> 7) * 0x11D);
        z ^= u32::from((y >> i) & 1) * u32::from(x);
    }
    z as u8
}

// Index 0 is unused (versions start at 1).
const ECC_CODEWORDS_PER_BLOCK: [[u8; 41]; 4] = [
    [
        0, 7, 10, 15, 20, 26, 18, 20, 24, 30, 18, 20, 24, 26, 30, 22, 24, 28, 30, 28, 28, 28, 28,
        30, 30, 26, 28, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30,
    ],
    [
        0, 10, 16, 26, 18, 24, 16, 18, 22, 22, 26, 30, 22, 22, 24, 24, 28, 28, 26, 26, 26, 26, 28,
        28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28,
    ],
    [
        0, 13, 22, 18, 26, 18, 24, 18, 22, 20, 24, 28, 26, 24, 20, 30, 24, 28, 28, 26, 30, 28, 30,
        30, 30, 30, 28, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30,
    ],
    [
        0, 17, 28, 22, 16, 22, 28, 26, 26, 24, 28, 24, 28, 22, 24, 24, 30, 28, 28, 26, 28, 30, 24,
        30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30,
    ],
];

const NUM_ERROR_CORRECTION_BLOCKS: [[u8; 41]; 4] = [
    [
        0, 1, 1, 1, 1, 1, 2, 2, 2, 2, 4, 4, 4, 4, 4, 6, 6, 6, 6, 7, 8, 8, 9, 9, 10, 12, 12, 12, 13,
        14, 15, 16, 17, 18, 19, 19, 20, 21, 22, 24, 25,
    ],
    [
        0, 1, 1, 1, 2, 2, 4, 4, 4, 5, 5, 5, 8, 9, 9, 10, 10, 11, 13, 14, 16, 17, 17, 18, 20, 21,
        23, 25, 26, 28, 29, 31, 33, 35, 37, 38, 40, 43, 45, 47, 49,
    ],
    [
        0, 1, 1, 2, 2, 4, 4, 6, 6, 8, 8, 8, 10, 12, 16, 12, 17, 16, 18, 21, 20, 23, 23, 25, 27, 29,
        34, 34, 35, 38, 40, 43, 45, 48, 51, 53, 56, 59, 62, 65, 68,
    ],
    [
        0, 1, 1, 2, 4, 4, 4, 5, 6, 8, 8, 11, 11, 16, 16, 18, 16, 19, 21, 25, 25, 25, 34, 30, 32,
        35, 37, 40, 42, 45, 48, 51, 54, 57, 60, 63, 66, 70, 74, 77, 81,
    ],
];

#[cfg(test)]
mod tests {
    use super::{Ecc, QrCode};
    use serde_json::Value;

    /// Symbols the web's encoder (`packages/shared/src/qrCode.ts` `QrCode.encodeText`) drew for the same text and level:
    /// a mesh approval URI at M, Q and H, short text at L (stays L) and M (boosted to Q), and a 1 KiB text (version 27,
    /// many blocks).
    const GOLDEN: &str = include_str!("testdata/qr_golden.json");

    fn ecc(name: &str) -> Ecc {
        match name {
            "LOW" => Ecc::Low,
            "MEDIUM" => Ecc::Medium,
            "QUARTILE" => Ecc::Quartile,
            "HIGH" => Ecc::High,
            other => panic!("level {other}"),
        }
    }

    #[test]
    fn every_module_matches_the_web_encoder() {
        let golden: Value = serde_json::from_str(GOLDEN).unwrap();
        let cases = golden["cases"].as_array().unwrap();
        assert_eq!(cases.len(), 6);
        for case in cases {
            let name = case["name"].as_str().unwrap();
            let text = case["text"].as_str().unwrap();
            let qr =
                QrCode::encode_bytes(text.as_bytes(), ecc(case["ecc"].as_str().unwrap())).unwrap();
            assert_eq!(
                u64::from(qr.version),
                case["version"].as_u64().unwrap(),
                "{name}: version"
            );
            assert_eq!(
                u64::from(qr.mask),
                case["mask"].as_u64().unwrap(),
                "{name}: mask"
            );
            assert_eq!(
                qr.ecc,
                ecc(case["eccOut"].as_str().unwrap()),
                "{name}: level after boost"
            );
            let rows = case["rows"].as_array().unwrap();
            assert_eq!(qr.size, rows.len(), "{name}: size");
            for (y, row) in rows.iter().enumerate() {
                let drawn: String = (0..qr.size)
                    .map(|x| if qr.module(x, y) { '#' } else { '.' })
                    .collect();
                assert_eq!(drawn, row.as_str().unwrap(), "{name}: row {y}");
            }
        }
    }

    #[test]
    fn the_terminal_rendering_reads_back_as_the_same_modules() {
        let golden: Value = serde_json::from_str(GOLDEN).unwrap();
        let qr =
            QrCode::encode_bytes(golden["uri"].as_str().unwrap().as_bytes(), Ecc::Medium).unwrap();
        let quiet = 4;
        let text = qr.to_terminal(quiet);
        let span = qr.size + 2 * quiet;
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), span.div_ceil(2));
        for (row, line) in lines.iter().enumerate() {
            let body = line
                .strip_prefix("\x1b[38;5;16;48;5;231m")
                .and_then(|l| l.strip_suffix("\x1b[0m"))
                .expect("black on white, reset at the end of each line");
            let cells: Vec<char> = body.chars().collect();
            assert_eq!(cells.len(), span);
            for (x, cell) in cells.iter().enumerate() {
                let (top, bottom) = match cell {
                    '\u{2588}' => (true, true),
                    '\u{2580}' => (true, false),
                    '\u{2584}' => (false, true),
                    ' ' => (false, false),
                    other => panic!("unexpected cell {other:?}"),
                };
                let module = |y: usize| x >= quiet && y >= quiet && qr.module(x - quiet, y - quiet);
                assert_eq!(top, module(row * 2), "line {row} column {x} top");
                assert_eq!(
                    bottom,
                    row * 2 + 1 < span && module(row * 2 + 1),
                    "line {row} column {x} bottom"
                );
            }
        }
    }

    #[test]
    fn text_longer_than_version_40_holds_is_refused() {
        assert!(QrCode::encode_bytes(&[b'a'; 2953], Ecc::Low).is_ok());
        assert!(QrCode::encode_bytes(&[b'a'; 2954], Ecc::Low).is_err());
    }
}
