//! Canonical composition (NFC) for note paths.
//!
//! The Notes contract addresses a file by its NFC path (`packages/contracts/src/notes.ts`), so the outbox must see
//! "e" + U+0301 and "é" as one name. This crate depends on no Unicode crate, so the canonical data is in
//! `nfc_data.txt` and Hangul is computed as in the Unicode Standard, section 3.12.

use std::collections::BTreeMap;
use std::sync::LazyLock;

const DATA: &str = include_str!("nfc_data.txt");

const S_BASE: u32 = 0xAC00;
const L_BASE: u32 = 0x1100;
const V_BASE: u32 = 0x1161;
const T_BASE: u32 = 0x11A7;
const L_COUNT: u32 = 19;
const V_COUNT: u32 = 21;
const T_COUNT: u32 = 28;
const N_COUNT: u32 = V_COUNT * T_COUNT;
const S_COUNT: u32 = L_COUNT * N_COUNT;

#[derive(Default)]
struct Tables {
    decompose: BTreeMap<char, (char, Option<char>)>,
    compose: BTreeMap<(char, char), char>,
    /// `start -> (end, class)`
    classes: BTreeMap<char, (char, u8)>,
}

static TABLES: LazyLock<Tables> = LazyLock::new(|| parse_tables(DATA));

fn hex(raw: &str) -> Option<char> {
    u32::from_str_radix(raw, 16).ok().and_then(char::from_u32)
}

fn parse_decomposition(item: &str, tables: &mut Tables) -> Option<()> {
    let (code, value) = item.split_once('=')?;
    let code = hex(code)?;
    let (value, recomposes) = match value.strip_suffix('!') {
        Some(rest) => (rest, false),
        None => (value, true),
    };
    match value.split_once('+') {
        Some((first, second)) => {
            let (first, second) = (hex(first)?, hex(second)?);
            tables.decompose.insert(code, (first, Some(second)));
            if recomposes {
                tables.compose.insert((first, second), code);
            }
        }
        None => {
            tables.decompose.insert(code, (hex(value)?, None));
        }
    }
    Some(())
}

fn parse_class(item: &str, tables: &mut Tables) -> Option<()> {
    let (range, class) = item.split_once('=')?;
    let (start, end) = range.split_once('-').unwrap_or((range, range));
    tables
        .classes
        .insert(hex(start)?, (hex(end)?, class.parse().ok()?));
    Some(())
}

fn parse_tables(data: &str) -> Tables {
    let mut tables = Tables::default();
    for line in data.lines() {
        let mut items = line.split(' ');
        let parse: fn(&str, &mut Tables) -> Option<()> = match items.next() {
            Some("D") => parse_decomposition,
            Some("C") => parse_class,
            _ => continue,
        };
        for item in items {
            // The file ships with the crate; the tests check that every entry parses.
            let _ = parse(item, &mut tables);
        }
    }
    tables
}

fn combining_class(c: char) -> u8 {
    TABLES
        .classes
        .range(..=c)
        .next_back()
        .filter(|(_, (end, _))| c <= *end)
        .map_or(0, |(_, (_, class))| *class)
}

fn push_decomposed(c: char, out: &mut Vec<char>) {
    let code = c as u32;
    if (S_BASE..S_BASE + S_COUNT).contains(&code) {
        let index = code - S_BASE;
        let tail = index % T_COUNT;
        out.extend(char::from_u32(L_BASE + index / N_COUNT));
        out.extend(char::from_u32(V_BASE + (index % N_COUNT) / T_COUNT));
        if tail != 0 {
            out.extend(char::from_u32(T_BASE + tail));
        }
        return;
    }
    match TABLES.decompose.get(&c) {
        Some((first, second)) => {
            push_decomposed(*first, out);
            out.extend(second);
        }
        None => out.push(c),
    }
}

fn compose_pair(first: char, second: char) -> Option<char> {
    let (a, b) = (first as u32, second as u32);
    if (L_BASE..L_BASE + L_COUNT).contains(&a) && (V_BASE..V_BASE + V_COUNT).contains(&b) {
        return char::from_u32(S_BASE + ((a - L_BASE) * V_COUNT + (b - V_BASE)) * T_COUNT);
    }
    if (S_BASE..S_BASE + S_COUNT).contains(&a)
        && (a - S_BASE).is_multiple_of(T_COUNT)
        && (T_BASE + 1..T_BASE + T_COUNT).contains(&b)
    {
        return char::from_u32(a + (b - T_BASE));
    }
    TABLES.compose.get(&(first, second)).copied()
}

/// Returns `text` in Unicode Normalization Form C.
pub fn to_nfc(text: &str) -> String {
    // Nothing below U+0300 decomposes into, or combines with, anything else on its own.
    if text.chars().all(|c| (c as u32) < 0x300) {
        return text.to_owned();
    }
    let mut chars = Vec::with_capacity(text.len());
    for c in text.chars() {
        push_decomposed(c, &mut chars);
    }
    // Canonical ordering: a stable sort by class inside each run of combining marks.
    let mut start = 0;
    while start < chars.len() {
        if combining_class(chars[start]) == 0 {
            start += 1;
            continue;
        }
        let len = chars[start..]
            .iter()
            .take_while(|c| combining_class(**c) != 0)
            .count();
        chars[start..start + len].sort_by_key(|c| combining_class(*c));
        start += len;
    }

    let mut out: Vec<char> = Vec::with_capacity(chars.len());
    let mut starter: Option<usize> = None;
    let mut last_class = 0u8;
    for c in chars {
        let class = combining_class(c);
        if let Some(at) = starter {
            let adjacent = at + 1 == out.len();
            let blocked = !adjacent && (last_class == 0 || last_class >= class);
            if !blocked && let Some(composed) = compose_pair(out[at], c) {
                out[at] = composed;
                continue;
            }
        }
        if class == 0 {
            starter = Some(out.len());
        }
        last_class = class;
        out.push(c);
    }
    out.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_data_entry_parses() {
        let entries = |tag: &str| {
            DATA.lines()
                .filter_map(|line| line.strip_prefix(tag))
                .flat_map(str::split_whitespace)
                .count()
        };
        assert_eq!(TABLES.decompose.len(), entries("D "));
        assert_eq!(TABLES.classes.len(), entries("C "));
        assert_eq!((entries("D "), entries("C ")), (2_061, 388));
    }

    #[test]
    fn composes_marks_hangul_kana_and_singletons() {
        for (raw, want) in [
            ("plain.md", "plain.md"),
            ("cafe\u{301}.md", "caf\u{e9}.md"),
            (
                "\u{1112}\u{1161}\u{11ab}\u{1100}\u{1173}\u{11af}",
                "\u{d55c}\u{ae00}",
            ),
            ("\u{ac00}\u{11a8}", "\u{ac01}"),
            ("\u{304b}\u{3099}", "\u{304c}"),
            // Marks are ordered by class before composing.
            ("q\u{307}\u{323}", "q\u{323}\u{307}"),
            ("a\u{302}\u{301}", "\u{1ea5}"),
            // A second mark of the same class is blocked by the first.
            ("a\u{327}\u{301}\u{301}", "\u{e1}\u{327}\u{301}"),
            // Singletons map to their target, and excluded pairs stay apart.
            ("\u{212b}", "\u{c5}"),
            ("\u{f900}", "\u{8c48}"),
            ("\u{958}", "\u{915}\u{93c}"),
            // Bengali vowel signs compose without being marks of a class.
            ("\u{9c7}\u{9be}", "\u{9cb}"),
        ] {
            assert_eq!(to_nfc(raw), want, "{raw:?}");
            assert_eq!(to_nfc(want), want, "stable {want:?}");
        }
    }
}
