//! UTF-16 offsets against a naive model: every lookup, tail cut and append decision of the UTF-8
//! buffer must equal a literal transliteration of threadSync.ts run on `Vec<u16>` (JavaScript's
//! string model), for Hangul (precomposed and conjoining jamo), combining marks, emoji surrogate
//! pairs, ZWJ sequences and flags, at every offset including the middle of a pair.

use goat2_client_core::cursor::{Located, byte_at_unit};
use goat2_client_core::{AppendDecision, Utf16Text, decide_append, utf16_len};

const PIECES: [&str; 12] = [
    "a",
    "Z",
    "가",
    "한글",
    "\u{1100}\u{1161}",
    "e\u{0301}",
    "😀",
    "🙂",
    "👩\u{200d}👧",
    "🇰🇷",
    "\n",
    "ß",
];

/// Deterministic generator (64-bit LCG), so failures reproduce.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }
    fn below(&mut self, n: u64) -> u64 {
        if n == 0 { 0 } else { self.next() % n }
    }
    fn text(&mut self, max_pieces: u64) -> String {
        (0..self.below(max_pieces + 1))
            .map(|_| PIECES[self.below(PIECES.len() as u64) as usize])
            .collect()
    }
}

fn units(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn is_low(unit: u16) -> bool {
    (0xdc00..=0xdfff).contains(&unit)
}

/// `appendStream` on UTF-16 arrays, line for line.
#[derive(Debug, PartialEq)]
enum Naive {
    Same,
    Resync,
    Next(u64, Vec<u16>),
}

fn naive_append(held: Option<(u64, &[u16])>, offset: u64, text: &[u16], replace: bool) -> Naive {
    let len = text.len() as u64;
    if replace {
        return Naive::Next(offset, text.to_vec());
    }
    if offset == 0 {
        if let Some((base, held)) = held {
            if base == 0 {
                if text.len() <= held.len() && held.starts_with(text) {
                    return Naive::Same;
                }
            } else {
                if len <= base {
                    return Naive::Same;
                }
                if len <= base + held.len() as u64 && held.starts_with(&text[base as usize..]) {
                    return Naive::Same;
                }
            }
        }
        return Naive::Next(0, text.to_vec());
    }
    let (base, held) = held.unwrap_or((0, &[]));
    let end = base + held.len() as u64;
    if offset > end {
        return Naive::Resync;
    }
    if offset + len <= base {
        return Naive::Same;
    }
    let from = offset.max(base);
    let shared = end.min(offset + len);
    if text[(from - offset) as usize..(shared - offset) as usize]
        != held[(from - base) as usize..(shared - base) as usize]
    {
        return Naive::Resync;
    }
    if offset + len <= end {
        return Naive::Same;
    }
    let mut next = held.to_vec();
    next.extend_from_slice(&text[(end - offset) as usize..]);
    Naive::Next(base, next)
}

/// `keepTail` on UTF-16 arrays.
fn naive_keep_tail(base: u64, text: &[u16], max: u64) -> (u64, Vec<u16>) {
    if text.len() as u64 <= max {
        return (base, text.to_vec());
    }
    let mut cut = text.len() - max as usize;
    if is_low(text[cut]) {
        cut += 1;
    }
    (base + cut as u64, text[cut..].to_vec())
}

fn check_locate(held: &Utf16Text) {
    let model = units(held.as_str());
    let base = held.base();
    for unit in base.saturating_sub(2)..=held.end() + 2 {
        let got = held.locate(unit);
        if unit < base || unit > held.end() {
            assert_eq!(got, None, "unit {unit} outside {base}..={}", held.end());
            continue;
        }
        let rel = (unit - base) as usize;
        let mid_pair = rel < model.len() && is_low(model[rel]);
        let char_start = if mid_pair { rel - 1 } else { rel };
        let byte = String::from_utf16(&model[..char_start]).unwrap().len();
        assert_eq!(
            got,
            Some(Located { byte, mid_pair }),
            "unit {unit} of {:?} (base {base})",
            held.as_str()
        );
    }
}

#[test]
fn utf16_len_and_byte_at_unit_match_javascript_indexing() {
    let s = "한글e\u{0301}😀👩\u{200d}👧🇰🇷\u{1100}\u{1161}";
    let model = units(s);
    assert_eq!(utf16_len(s), model.len() as u64);
    for unit in 0..=model.len() as u64 + 1 {
        let expected = if unit as usize > model.len()
            || (unit as usize) < model.len() && is_low(model[unit as usize])
        {
            None
        } else {
            Some(String::from_utf16(&model[..unit as usize]).unwrap().len())
        };
        assert_eq!(byte_at_unit(s, unit), expected, "unit {unit}");
    }
}

#[test]
fn marks_locate_every_offset_through_appends_trims_and_compaction() {
    let mut rng = Rng(0x5eed_0001);
    let mut held = Utf16Text::new(0, "");
    let (mut base, mut model) = (0u64, Vec::<u16>::new());
    for round in 0..400 {
        let piece = rng.text(if round % 7 == 0 { 900 } else { 40 });
        held.push_str(&piece);
        model.extend(units(&piece));
        let max = 600 + rng.below(3000);
        let trimmed = held.keep_tail(max);
        let (next_base, next_model) = naive_keep_tail(base, &model, max);
        assert_eq!(trimmed, next_base != base, "round {round}");
        base = next_base;
        model = next_model;
        assert_eq!(
            (held.base(), units(held.as_str())),
            (base, model.clone()),
            "round {round}"
        );
        if round % 25 == 0 {
            check_locate(&held);
        }
    }
    check_locate(&held);
    // Compaction starts once 16 KiB of dropped bytes pile up; this run drops far more than that.
    assert!(
        base > 40_000,
        "the buffer was trimmed and compacted many times (base {base})"
    );
}

#[test]
fn append_decisions_match_the_javascript_algorithm_at_every_offset() {
    let mut rng = Rng(0x5eed_0002);
    let mut decisions = [0usize; 4];
    for case in 0..4000 {
        let truth = rng.text(30);
        let truth_units = units(&truth);
        // A held slice of the truth: a prefix, cut to a tail at a character boundary, or an empty
        // replace with a base (the host's empty-tail send).
        let held_text = Utf16Text::new(0, &truth);
        let mut held = held_text.clone();
        held.keep_tail(rng.below(truth_units.len() as u64 + 2));
        if case % 13 == 0 {
            held = Utf16Text::new(rng.below(6), "");
        }
        let held_model = units(held.as_str());
        let have = (case % 17 != 0).then_some(&held);
        // A frame: a slice of the truth at its offset, a mutated slice, or random text anywhere.
        let (offset, text) = match rng.below(3) {
            0 | 1 => {
                let chars: Vec<char> = truth.chars().collect();
                let a = rng.below(chars.len() as u64 + 1) as usize;
                let b = a + rng.below((chars.len() - a) as u64 + 1) as usize;
                let mut text: String = chars[a..b].iter().collect();
                let offset = utf16_len(&chars[..a].iter().collect::<String>());
                if rng.below(4) == 0 {
                    text.push_str(PIECES[rng.below(PIECES.len() as u64) as usize]);
                }
                (offset, text)
            }
            _ => (rng.below(truth_units.len() as u64 + 3), rng.text(4)),
        };
        let replace = rng.below(10) == 0;
        let decision = decide_append(have, offset, &text, replace);
        let naive = naive_append(
            have.map(|h| (h.base(), held_model.as_slice())),
            offset,
            &units(&text),
            replace,
        );
        let got = match decision {
            AppendDecision::Same => Naive::Same,
            AppendDecision::Resync => Naive::Resync,
            AppendDecision::Replace { base } => Naive::Next(base, units(&text)),
            AppendDecision::Append { from_unit } => match byte_at_unit(&text, from_unit) {
                Some(at) => {
                    let mut next = held.clone();
                    next.push_str(&text[at..]);
                    Naive::Next(next.base(), units(next.as_str()))
                }
                None => {
                    // The one shape Rust refuses: JavaScript would store a lone low surrogate.
                    let Naive::Next(_, ref next) = naive else {
                        panic!("case {case}: {naive:?}")
                    };
                    let start = held_model.len();
                    assert!(
                        is_low(next[start]),
                        "case {case}: only a lone surrogate suffix is refused"
                    );
                    decisions[3] += 1;
                    continue;
                }
            },
        };
        assert_eq!(
            got,
            naive,
            "case {case}: held {:?}@{} frame {text:?}@{offset} replace {replace}",
            held.as_str(),
            held.base()
        );
        decisions[match got {
            Naive::Same => 0,
            Naive::Resync => 1,
            Naive::Next(..) => 2,
        }] += 1;
    }
    assert!(
        decisions[..3].iter().all(|n| *n > 200),
        "every decision is exercised: {decisions:?}"
    );
}

#[test]
fn an_offset_inside_a_pair_compares_code_units_like_javascript() {
    let held = Utf16Text::new(0, "a😀b");
    // Unit 2 is the pair's low half; a frame starting there cannot match valid text.
    assert_eq!(
        decide_append(Some(&held), 2, "b", false),
        AppendDecision::Resync
    );
    // A frame that starts before the pair and covers it whole matches.
    assert_eq!(
        decide_append(Some(&held), 1, "😀bc", false),
        AppendDecision::Append { from_unit: 3 }
    );
    // Conjoining jamo count one unit each; a precomposed syllable is a different unit.
    let jamo = Utf16Text::new(0, "\u{1100}\u{1161}");
    assert_eq!(
        decide_append(Some(&jamo), 1, "\u{1161}!", false),
        AppendDecision::Append { from_unit: 1 }
    );
    assert_eq!(
        decide_append(Some(&jamo), 0, "가", false),
        AppendDecision::Replace { base: 0 }
    );
}
