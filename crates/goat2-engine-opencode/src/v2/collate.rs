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

#[cfg(test)]
mod tests {
    use super::locale_compare;

    fn sorted(mut items: Vec<&str>) -> Vec<&str> {
        items.sort_by(|a, b| locale_compare(a, b));
        items
    }

    #[test]
    fn letters_are_case_blind_and_follow_digits_and_punctuation() {
        assert_eq!(
            sorted(vec!["gpt-5", "Claude", "alpha", "4o", "_x", "Beta"]),
            ["_x", "4o", "alpha", "Beta", "Claude", "gpt-5"]
        );
    }

    #[test]
    fn lower_case_sorts_before_upper_case_when_otherwise_equal() {
        assert_eq!(sorted(vec!["Model", "model"]), ["model", "Model"]);
        assert_eq!(sorted(vec!["a_b", "a1", "ab"]), ["a_b", "a1", "ab"]);
    }
}
