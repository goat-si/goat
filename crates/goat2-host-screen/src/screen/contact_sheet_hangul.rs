//! Hangul for the labels of a contact sheet, drawn from strokes: the sheet has no font, and the machine may have none
//! with Korean in it. A syllable is put together from its letters the way a type designer lays them out.

/// Side of a syllable, and how far the next character starts after it.
pub(super) const SIZE: u32 = 16;
pub(super) const ADVANCE: u32 = 18;

/// Half the width of a stroke.
const HALF_STROKE: f32 = 0.7;

type Point = (f32, f32);
type Stroke = (Point, Point);
/// Left, top, right and bottom, where the strokes at the edges run.
type Area = (f32, f32, f32, f32);

const INITIALS: [&str; 19] = [
    "ㄱ", "ㄱㄱ", "ㄴ", "ㄷ", "ㄷㄷ", "ㄹ", "ㅁ", "ㅂ", "ㅂㅂ", "ㅅ", "ㅅㅅ", "ㅇ", "ㅈ", "ㅈㅈ",
    "ㅊ", "ㅋ", "ㅌ", "ㅍ", "ㅎ",
];
const FINALS: [&str; 28] = [
    "", "ㄱ", "ㄱㄱ", "ㄱㅅ", "ㄴ", "ㄴㅈ", "ㄴㅎ", "ㄷ", "ㄹ", "ㄹㄱ", "ㄹㅁ", "ㄹㅂ", "ㄹㅅ",
    "ㄹㅌ", "ㄹㅍ", "ㄹㅎ", "ㅁ", "ㅂ", "ㅂㅅ", "ㅅ", "ㅅㅅ", "ㅇ", "ㅈ", "ㅊ", "ㅋ", "ㅌ", "ㅍ",
    "ㅎ",
];
/// The letters U+3131 to U+314E, for a label such as "ㅋㅋ".
const LETTERS: [&str; 30] = [
    "ㄱ", "ㄱㄱ", "ㄱㅅ", "ㄴ", "ㄴㅈ", "ㄴㅎ", "ㄷ", "ㄷㄷ", "ㄹ", "ㄹㄱ", "ㄹㅁ", "ㄹㅂ", "ㄹㅅ",
    "ㄹㅌ", "ㄹㅍ", "ㄹㅎ", "ㅁ", "ㅂ", "ㅂㅂ", "ㅂㅅ", "ㅅ", "ㅅㅅ", "ㅇ", "ㅈ", "ㅈㅈ", "ㅊ",
    "ㅋ", "ㅌ", "ㅍ", "ㅎ",
];

/// The part of a vowel under its consonant: a bar with ticks above (up) or below it.
#[derive(Clone, Copy)]
struct Bar {
    ticks: u8,
    up: bool,
}

/// The part of a vowel right of its consonant: one or two stems with ticks to the left or right of the first.
#[derive(Clone, Copy)]
struct Stem {
    ticks: u8,
    left: bool,
    double: bool,
}

/// The two parts of each vowel, in the order of Unicode: ㅏㅐㅑㅒㅓㅔㅕㅖㅗㅘㅙㅚㅛㅜㅝㅞㅟㅠㅡㅢㅣ.
fn vowel(index: u32) -> (Option<Bar>, Option<Stem>) {
    let bar = |ticks, up| Some(Bar { ticks, up });
    let stem = |ticks, left, double| {
        Some(Stem {
            ticks,
            left,
            double,
        })
    };
    let below = match index {
        8..=11 => bar(1, true),
        12 => bar(2, true),
        13..=16 => bar(1, false),
        17 => bar(2, false),
        18 | 19 => bar(0, false),
        _ => None,
    };
    let beside = match index {
        0 | 9 => stem(1, false, false),
        1 | 10 => stem(1, false, true),
        2 => stem(2, false, false),
        3 => stem(2, false, true),
        4 | 14 => stem(1, true, false),
        5 | 15 => stem(1, true, true),
        6 => stem(2, true, false),
        7 => stem(2, true, true),
        11 | 16 | 19 | 20 => stem(0, false, false),
        _ => None,
    };
    (below, beside)
}

/// A single consonant, in a square from (0, 0) to (1, 1).
fn consonant(letter: char) -> Vec<Stroke> {
    let ring = |left: f32, top: f32, right: f32, bottom: f32| {
        let at = move |step: u8| {
            let turn = f32::from(step) * std::f32::consts::TAU / 12.0;
            (
                (left + right + (right - left) * turn.cos()) / 2.0,
                (top + bottom + (bottom - top) * turn.sin()) / 2.0,
            )
        };
        (0..12).map(move |step| (at(step), at(step + 1)))
    };
    let (top, left) = (((0.0, 0.0), (1.0, 0.0)), ((0.0, 0.0), (0.0, 1.0)));
    let (bottom, right) = (((0.0, 1.0), (1.0, 1.0)), ((1.0, 0.0), (1.0, 1.0)));
    let middle = ((0.0, 0.5), (1.0, 0.5));
    let legs = |top: f32| [((0.5, top), (0.0, 1.0)), ((0.5, top + 0.2), (1.0, 1.0))];
    match letter {
        'ㄱ' => vec![top, right],
        'ㄴ' => vec![left, bottom],
        'ㄷ' => vec![top, left, bottom],
        'ㄹ' => vec![
            top,
            ((1.0, 0.0), (1.0, 0.5)),
            middle,
            ((0.0, 0.5), (0.0, 1.0)),
            bottom,
        ],
        'ㅁ' => vec![top, left, bottom, right],
        'ㅂ' => vec![left, middle, bottom, right],
        'ㅅ' => legs(0.0).to_vec(),
        'ㅇ' => ring(0.0, 0.0, 1.0, 1.0).collect(),
        'ㅈ' => [vec![top], legs(0.0).to_vec()].concat(),
        'ㅊ' => [
            vec![((0.3, 0.0), (0.7, 0.0)), ((0.0, 0.32), (1.0, 0.32))],
            legs(0.32).to_vec(),
        ]
        .concat(),
        'ㅋ' => vec![top, middle, right],
        'ㅌ' => vec![top, middle, left, bottom],
        'ㅍ' => vec![
            top,
            bottom,
            ((0.3, 0.0), (0.3, 1.0)),
            ((0.7, 0.0), (0.7, 1.0)),
        ],
        'ㅎ' => [((0.3, 0.0), (0.7, 0.0)), ((0.0, 0.3), (1.0, 0.3))]
            .into_iter()
            .chain(ring(0.12, 0.52, 0.88, 1.0))
            .collect(),
        _ => Vec::new(),
    }
}

/// One consonant, or two side by side, in an area.
fn put(letters: &str, area: Area, out: &mut Vec<Stroke>) {
    let count = letters.chars().count().max(1) as f32;
    let gap = 2.2;
    let width = (area.2 - area.0 - gap * (count - 1.0)) / count;
    for (at, letter) in letters.chars().enumerate() {
        let left = area.0 + at as f32 * (width + gap);
        let place = |(x, y): Point| (left + x * width, area.1 + y * (area.3 - area.1));
        out.extend(
            consonant(letter)
                .into_iter()
                .map(|(a, b)| (place(a), place(b))),
        );
    }
}

fn put_bar(bar: Bar, y: f32, tick: f32, (from, to): (f32, f32), out: &mut Vec<Stroke>) {
    out.push(((from, y), (to, y)));
    let middle = f32::midpoint(from, to);
    let ticks: &[f32] = match bar.ticks {
        0 => &[],
        1 => &[0.0],
        _ => &[-2.0, 2.0],
    };
    let end = if bar.up { y - tick } else { y + tick };
    out.extend(ticks.iter().map(|x| ((middle + x, y), (middle + x, end))));
}

fn put_stem(stem: Stem, bottom: f32, out: &mut Vec<Stroke>) {
    let x = match (stem.double, stem.left) {
        (true, true) => 12.0,
        (true, false) => 11.2,
        (false, true) => 13.6,
        (false, false) => 12.0,
    };
    out.push(((x, 0.8), (x, bottom)));
    if stem.double {
        out.push(((14.6, 0.8), (14.6, bottom)));
    }
    let end = match (stem.left, stem.double) {
        (true, _) => x - 2.6,
        (false, true) => 14.6,
        (false, false) => 14.9,
    };
    let middle = bottom * 0.5;
    let ticks: &[f32] = match stem.ticks {
        0 => &[],
        1 => &[0.0],
        _ => &[-1.4, 1.4],
    };
    out.extend(ticks.iter().map(|y| ((x, middle + y), (end, middle + y))));
}

fn syllable(index: u32) -> Vec<Stroke> {
    let (initial, vowel_index, last) = (index / 588, index % 588 / 28, index % 28);
    let mut out = Vec::new();
    let initial = INITIALS[initial as usize];
    let last = FINALS[last as usize];
    let closed = !last.is_empty();
    // A syllable that ends in a consonant has it under everything else.
    let floor = if closed { 9.0 } else { 15.2 };
    match vowel(vowel_index) {
        (None, Some(stem)) => {
            // A tick to the left reaches into the consonant's half.
            let right = if stem.left { 8.2 } else { 9.0 };
            let area = if closed {
                (1.2, 1.4, right, 8.0)
            } else {
                (1.2, 3.0, right, 11.5)
            };
            put(initial, area, &mut out);
            put_stem(stem, floor, &mut out);
        }
        (Some(bar), None) => {
            let (area, y, tick) = match (closed, bar.up || bar.ticks == 0) {
                (false, true) => ((3.2, 1.2, 12.8, 8.0), 13.2, 3.2),
                (false, false) => ((3.2, 1.2, 12.8, 7.6), 10.6, 4.4),
                (true, true) => ((3.2, 0.8, 12.8, 4.8), 8.6, 2.0),
                (true, false) => ((3.2, 0.8, 12.8, 4.6), 6.8, 2.2),
            };
            put(initial, area, &mut out);
            put_bar(bar, y, tick, (0.8, 15.2), &mut out);
        }
        (Some(bar), Some(stem)) => {
            let (area, y, tick) = match (closed, bar.up || bar.ticks == 0) {
                (false, true) => ((1.4, 1.6, 7.8, 7.4), 12.4, 3.0),
                (false, false) => ((1.4, 1.6, 7.8, 7.0), 10.2, 4.0),
                (true, true) => ((1.4, 0.8, 7.8, 4.4), 8.2, 1.9),
                (true, false) => ((1.4, 0.8, 7.8, 4.2), 6.4, 2.2),
            };
            put(initial, area, &mut out);
            put_bar(bar, y, tick, (0.8, 9.2), &mut out);
            put_stem(stem, floor, &mut out);
        }
        (None, None) => {}
    }
    if closed {
        put(last, (3.0, 11.0, 13.4, 15.2), &mut out);
    }
    out
}

fn strokes(ch: char) -> Option<Vec<Stroke>> {
    let code = u32::from(ch);
    let mut out = Vec::new();
    match code {
        0xAC00..=0xD7A3 => return Some(syllable(code - 0xAC00)),
        0x3131..=0x314E => {
            put(
                LETTERS[(code - 0x3131) as usize],
                (2.5, 2.5, 13.5, 13.5),
                &mut out,
            );
        }
        0x314F..=0x3163 => {
            let (bar, stem) = vowel(code - 0x314F);
            if let Some(bar) = bar {
                let right = if stem.is_some() { 9.2 } else { 15.2 };
                put_bar(bar, 9.0, 4.0, (0.8, right), &mut out);
            }
            if let Some(stem) = stem {
                put_stem(stem, 15.2, &mut out);
            }
        }
        _ => return None,
    }
    Some(out)
}

/// How far a pixel's middle is from a stroke.
fn distance((x, y): Point, ((ax, ay), (bx, by)): Stroke) -> f32 {
    let (dx, dy) = (bx - ax, by - ay);
    let length = dx * dx + dy * dy;
    let along = if length > 0.0 {
        (((x - ax) * dx + (y - ay) * dy) / length).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (x - ax - along * dx).hypot(y - ay - along * dy)
}

/// How much of each pixel of a syllable or a single letter is ink, from 0 to 1, row by row. None for anything else.
pub(super) fn coverage(ch: char) -> Option<Vec<f32>> {
    let strokes = strokes(ch)?;
    let pixel = |at: u32| {
        let middle = ((at % SIZE) as f32 + 0.5, (at / SIZE) as f32 + 0.5);
        let nearest = strokes
            .iter()
            .map(|stroke| distance(middle, *stroke))
            .fold(f32::INFINITY, f32::min);
        (HALF_STROKE + 0.5 - nearest).clamp(0.0, 1.0)
    };
    Some((0..SIZE * SIZE).map(pixel).collect())
}

/// The label with its syllables in one character each. A file name on macOS spells them out in letters.
pub(super) fn composed(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        let code = u32::from(ch);
        let joined =
            out.chars()
                .next_back()
                .map(u32::from)
                .and_then(|before| match (before, code) {
                    (0x1100..=0x1112, 0x1161..=0x1175) => {
                        Some(0xAC00 + ((before - 0x1100) * 21 + code - 0x1161) * 28)
                    }
                    (0xAC00..=0xD7A3, 0x11A8..=0x11C2) if (before - 0xAC00).is_multiple_of(28) => {
                        Some(before + code - 0x11A7)
                    }
                    _ => None,
                });
        if let Some(joined) = joined.and_then(char::from_u32) {
            out.pop();
            out.push(joined);
        } else {
            out.push(ch);
        }
    }
    out
}
