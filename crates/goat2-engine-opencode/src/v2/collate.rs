//! A stand-in for JavaScript `String.prototype.localeCompare` (ICU root collation), which the
//! helper used to sort model names (opencode2/probe.ts:210), skills (opencode/catalog.ts:56) and
//! usage windows (opencode2/usageLimits.ts:145).
//!
//! Same rule as `crates/goat2-host-mesh/src/vcs_refs.rs` `locale_compare` without Unicode
//! decomposition (this crate has no Unicode tables): first by characters compared case-blind, with
//! whitespace and punctuation before digits before letters; then lower case before upper case;
//! then code points. Accented letters therefore sort by code point after unaccented ones, where
//! ICU would sort them with their base letter.

use std::cmp::Ordering;

fn class(ch: char) -> u8 {
    if ch.is_alphabetic() {
        2
    } else if ch.is_numeric() {
        1
    } else {
        0
    }
}

fn primary(text: &str) -> impl Iterator<Item = (u8, char)> + '_ {
    text.chars()
        .flat_map(char::to_lowercase)
        .map(|ch| (class(ch), ch))
}

/// Order two strings as `a.localeCompare(b)` would for ASCII-dominated text.
pub(super) fn locale_compare(a: &str, b: &str) -> Ordering {
    primary(a)
        .cmp(primary(b))
        .then_with(|| {
            // Tertiary: at the first case difference, lower case sorts first.
            a.chars()
                .zip(b.chars())
                .find(|(x, y)| x != y)
                .map_or(Ordering::Equal, |(x, y)| {
                    x.is_uppercase().cmp(&y.is_uppercase())
                })
        })
        .then_with(|| a.cmp(b))
}
