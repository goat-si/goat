//! The order of names in the web sidebar, `String.localeCompare` in English: letters and signs first, then accents, then
//! case. Letters outside Latin follow in the order of Unicode. A browser set to another language can order those
//! differently, such as Korean before Latin.

use icu_normalizer::DecomposingNormalizerBorrowed;

/// The signs of ASCII in their order. Digits and letters follow.
const SIGNS: &str = "\t\n\u{b}\u{c}\r _-,;:!?.'\"()[]{}@*/\\&#%`^+<=>|~$";

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct NameKey {
    letters: Vec<u32>,
    accents: Vec<u32>,
    is_upper: Vec<bool>,
}

impl NameKey {
    pub(super) fn new(name: &str) -> Self {
        let mut key = Self {
            letters: Vec::with_capacity(name.len()),
            accents: Vec::new(),
            is_upper: Vec::with_capacity(name.len()),
        };
        if name.is_ascii() {
            key.extend(name.chars());
        } else {
            key.extend(
                DecomposingNormalizerBorrowed::new_nfd()
                    .normalize(name)
                    .chars(),
            );
        }
        key
    }

    fn extend(&mut self, name: impl Iterator<Item = char>) {
        for letter in name {
            if let Some(accent) = accent_of(letter) {
                // One place per letter, so an accent on an earlier letter counts first.
                self.accents.resize(self.letters.len(), 0);
                if let Some(last) = self.accents.last_mut() {
                    // Four accents always fit. More can reach the largest number and then count as the same.
                    *last = last.saturating_mul(0x80).saturating_add(accent);
                }
                continue;
            }
            let Some(weight) = weight_of(letter) else {
                continue;
            };
            self.letters.push(weight);
            self.is_upper.push(letter.is_uppercase());
        }
        // No accents and none after the last accent are the same.
        while self.accents.last() == Some(&0) {
            self.accents.pop();
        }
    }
}

fn accent_of(letter: char) -> Option<u32> {
    let code = u32::from(letter);
    (0x300..0x370).contains(&code).then(|| code - 0x300 + 1)
}

fn weight_of(letter: char) -> Option<u32> {
    if letter.is_ascii() {
        let base = u32::try_from(SIGNS.len()).unwrap_or(u32::MAX);
        return match letter {
            '0'..='9' => Some(base + u32::from(letter)),
            'a'..='z' | 'A'..='Z' => Some(base + u32::from(letter.to_ascii_lowercase())),
            _ => SIGNS.find(letter).and_then(|at| u32::try_from(at).ok()),
        };
    }
    let lower = letter.to_lowercase().next().unwrap_or(letter);
    Some(0x1000 + u32::from(lower))
}
