//! CJK-aware tokenization for bot-notes search: script runs for Hangul, kana, ideographs and words.

use unicode_normalization::UnicodeNormalization;
use goat2_memory::search::strip_hangul_suffix;
use unicode_general_category::GeneralCategory as Gc;
use unicode_general_category::get_general_category;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScriptRun {
    Word,
    Hangul,
    CjkIdeograph,
    Hiragana,
    Katakana,
}

#[inline]
fn is_hangul_syllable(c: char) -> bool {
    (0xAC00..=0xD7A3).contains(&(c as u32))
}

#[inline]
fn is_cjk_ideograph(c: char) -> bool {
    let cp = c as u32;
    (0x4E00..=0x9FFF).contains(&cp)
        || (0x3400..=0x4DBF).contains(&cp)
        || (0xF900..=0xFAFF).contains(&cp)
}

#[inline]
fn is_hiragana(c: char) -> bool {
    (0x3040..=0x309F).contains(&(c as u32))
}

#[inline]
fn is_katakana(c: char) -> bool {
    let cp = c as u32;
    (0x30A0..=0x30FF).contains(&cp) || (0x31F0..=0x31FF).contains(&cp)
}

#[inline]
fn is_word_char(c: char) -> bool {
    c == '_'
        || c.is_ascii_alphanumeric()
        || matches!(
            get_general_category(c),
            Gc::UppercaseLetter
                | Gc::LowercaseLetter
                | Gc::TitlecaseLetter
                | Gc::ModifierLetter
                | Gc::OtherLetter
                | Gc::DecimalNumber
                | Gc::LetterNumber
                | Gc::OtherNumber
        )
}

fn classify_char(c: char) -> Option<ScriptRun> {
    if is_hangul_syllable(c) {
        Some(ScriptRun::Hangul)
    } else if is_cjk_ideograph(c) {
        Some(ScriptRun::CjkIdeograph)
    } else if is_hiragana(c) {
        Some(ScriptRun::Hiragana)
    } else if is_katakana(c) {
        Some(ScriptRun::Katakana)
    } else if is_word_char(c) {
        Some(ScriptRun::Word)
    } else {
        None
    }
}

pub(super) fn normalize_lower(text: &str) -> String {
    text.nfkc()
        .collect::<String>()
        .to_lowercase()
        .nfc()
        .collect()
}

fn flush_script_run(kind: ScriptRun, buf: &str, out: &mut Vec<String>) {
    if buf.is_empty() {
        return;
    }
    match kind {
        ScriptRun::Word => {
            out.push(buf.to_owned());
        }
        ScriptRun::Hangul => {
            let stemmed = strip_hangul_suffix(buf);
            out.push(stemmed.clone());
            if buf != stemmed {
                out.push(buf.to_owned());
            }
            let chars: Vec<char> = stemmed.chars().collect();
            if chars.len() >= 2 {
                for pair in chars.windows(2) {
                    let bigram: String = pair.iter().collect();
                    if bigram != stemmed && bigram != buf {
                        out.push(bigram);
                    }
                }
            }
        }
        ScriptRun::CjkIdeograph | ScriptRun::Hiragana | ScriptRun::Katakana => {
            let chars: Vec<char> = buf.chars().collect();
            if chars.len() == 1 {
                out.push(buf.to_owned());
            } else {
                for pair in chars.windows(2) {
                    out.push(pair.iter().collect());
                }
            }
        }
    }
}

/// Tokenizes text with Unicode NFKC/NFC normalization, lowercasing, Latin/alphanumeric word
/// splitting, Korean Hangul particle/honorific stripping + compound bigrams, and CJK/Hiragana/
/// Katakana contiguous character bigrams (with unigrams for 1-character runs).
pub fn tokenize_cjk_aware(text: &str) -> Vec<String> {
    let normalized = normalize_lower(text);
    let mut out = Vec::new();
    let mut current_kind: Option<ScriptRun> = None;
    let mut buf = String::new();

    for ch in normalized.chars() {
        match classify_char(ch) {
            Some(kind) => {
                if current_kind == Some(kind) {
                    buf.push(ch);
                } else {
                    if let Some(prev) = current_kind {
                        flush_script_run(prev, &buf, &mut out);
                        buf.clear();
                    }
                    current_kind = Some(kind);
                    buf.push(ch);
                }
            }
            None => {
                if let Some(prev) = current_kind.take() {
                    flush_script_run(prev, &buf, &mut out);
                    buf.clear();
                }
            }
        }
    }

    if let Some(prev) = current_kind {
        flush_script_run(prev, &buf, &mut out);
    }

    out
}
