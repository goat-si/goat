use std::sync::LazyLock;

use chrono::NaiveDate;
use regex::Regex;
use unicode_normalization::UnicodeNormalization;

pub(super) fn nfc_lower(s: &str) -> String {
    s.nfc().collect::<String>().to_lowercase()
}

pub(super) fn has_left_boundary(text: &str, byte_start: usize) -> bool {
    text[..byte_start]
        .chars()
        .next_back()
        .is_none_or(|c| !c.is_alphanumeric())
}

/// Lower-cased text with its whole-word form for ASCII term matching.
pub(super) struct Normalized {
    pub(super) lower: String,
    padded_words: String,
}

impl Normalized {
    pub(super) fn new(text: &str) -> Self {
        let lower = nfc_lower(text);
        let words: Vec<&str> = lower
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .collect();
        Self {
            padded_words: format!(" {} ", words.join(" ")),
            lower,
        }
    }

    /// ASCII terms match whole words (or a phrase of whole words); non-ASCII terms require a left
    /// token boundary so Korean particles can still attach on the right (`김민수님`, `박민준에게`)
    /// without matching mid-word substrings (`브라우저는` matching `저는`, `안내` matching `내`).
    pub(super) fn contains_term(&self, term: &str) -> bool {
        if term.is_empty() {
            return false;
        }
        if term.is_ascii() {
            let words: Vec<&str> = term
                .split(|c: char| !c.is_alphanumeric())
                .filter(|w| !w.is_empty())
                .collect();
            !words.is_empty()
                && self
                    .padded_words
                    .contains(&format!(" {} ", words.join(" ")))
        } else {
            let mut from = 0;
            while let Some(rel) = self.lower[from..].find(term) {
                let start = from + rel;
                if has_left_boundary(&self.lower, start) {
                    return true;
                }
                let step = self.lower[start..].chars().next().map_or(1, char::len_utf8);
                from = start + step;
            }
            false
        }
    }

    pub(super) fn contains_any(&self, terms: &[&str]) -> bool {
        terms.iter().any(|t| self.contains_term(t))
    }
}

/// Whether `term` occurs in `text` by the classifier's matching rule (ASCII whole words, other
/// scripts as substrings).
pub fn text_mentions(text: &str, term: &str) -> bool {
    Normalized::new(text).contains_term(&nfc_lower(term))
}

// discipline-allow: suppression-reason literal pattern; the taxonomy tests force it to compile
#[allow(
    clippy::expect_used,
    reason = "literal pattern; the taxonomy tests force it to compile"
)]
pub(super) static ISO_DATE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(\d{4}-\d{2}-\d{2})").expect("valid date regex"));

/// First valid `YYYY-MM-DD` date in the text.
pub fn first_iso_date(text: &str) -> Option<String> {
    ISO_DATE
        .captures_iter(text)
        .filter_map(|c| c.get(1))
        .map(|m| m.as_str())
        .find(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").is_ok())
        .map(str::to_owned)
}

/// Strips inline backtick code spans, URLs, and Unix/tilde file paths before matching an
/// existing entity page name so passing CLI/code/path references never hijack an unrelated note.
pub(super) fn scrub_incidental_code_and_paths(raw: &str) -> String {
    let mut no_code = String::with_capacity(raw.len());
    let mut in_tick = false;
    for ch in raw.chars() {
        if ch == '`' {
            in_tick = !in_tick;
            no_code.push(' ');
            continue;
        }
        if !in_tick {
            no_code.push(ch);
        }
    }
    no_code
        .split_whitespace()
        .filter(|tok| {
            let t = tok.trim_matches(|c: char| {
                matches!(
                    c,
                    '(' | ')' | '[' | ']' | '<' | '>' | ',' | '.' | ';' | ':' | '"' | '\''
                )
            });
            let lower = t.to_ascii_lowercase();
            !(lower.starts_with("http://")
                || lower.starts_with("https://")
                || t.starts_with('/')
                || t.starts_with("~/")
                || t.starts_with("./"))
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Returns `true` when `name` is a real subject mention of an existing entity rather than a passing
/// CLI invocation (e.g. `aside exec`) or a lone incidental mention late in a long unrelated note.
pub(super) fn entity_mention_is_primary(lower: &str, name: &str, is_long_note: bool) -> bool {
    if name.is_empty() {
        return false;
    }
    const CLI_SUBCOMMANDS: &[&str] = &[
        " exec", " run", " cli", " guide", " --", " -", "/", ".md", ".json", ".rs", ".ts",
    ];
    const TOPIC_FOLLOWERS: &[&str] = &[
        " is ",
        " was ",
        " has ",
        " uses ",
        " runs ",
        " handles ",
        "은 ",
        "는 ",
        "이 ",
        "가 ",
        "의 ",
        "에서 ",
        "에게 ",
        "님",
        "교수",
        "대표",
        "팀장",
    ];
    let single_short_token = !name.contains(' ') && name.chars().count() <= 8;
    let total_chars = lower.chars().count().max(1);

    let mut valid_positions: Vec<usize> = Vec::new();
    let mut has_topic_follower = false;
    let mut from = 0usize;
    while let Some(rel) = lower[from..].find(name) {
        let start = from + rel;
        let end = start + name.len();
        let left_ok = has_left_boundary(lower, start);
        let right_ok = if name.is_ascii() {
            lower[end..]
                .chars()
                .next()
                .is_none_or(|c| !c.is_ascii_alphanumeric())
        } else {
            true
        };
        if left_ok && right_ok {
            let tail = &lower[end..];
            let is_cli = single_short_token
                && name.is_ascii()
                && CLI_SUBCOMMANDS.iter().any(|sub| tail.starts_with(sub));
            if !is_cli {
                let char_pos = lower[..start].chars().count();
                valid_positions.push(char_pos);
                if TOPIC_FOLLOWERS.iter().any(|f| tail.starts_with(f)) {
                    has_topic_follower = true;
                }
            }
        }
        let step = lower[start..].chars().next().map_or(1, char::len_utf8);
        from = start + step;
    }

    if valid_positions.is_empty() {
        return false;
    }
    if !is_long_note || !single_short_token {
        return true;
    }
    // For a long note mentioning a short single-word entity, require either subject position
    // (within the first 40% of the note), repetition (>= 2 mentions), or explicit topic syntax.
    valid_positions.len() >= 2
        || has_topic_follower
        || valid_positions[0].saturating_mul(100) <= total_chars.saturating_mul(40)
}
