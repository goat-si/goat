// Parity-Pair: packages/goat2-client/src/shared/searchRanking.ts
//! Composer search scoring: Unicode folding, Hangul choseong, exact, prefix, boundary, acronym and fuzzy matches over a
//! primary text, its aliases and any number of weighted fields, plus the ranking on top of it.
//!
//! The numbers are those of `scoreMobileCandidateText` (`composerTriggerParity.ts`, `searchRanking.ts`), which
//! `ComposerTriggerRanking.swift` and `ComposerTriggerScoring.kt` port.

use serde::{Deserialize, Serialize};

const HANGUL_CHOSEONG: [char; 19] = [
    'ㄱ', 'ㄲ', 'ㄴ', 'ㄷ', 'ㄸ', 'ㄹ', 'ㅁ', 'ㅂ', 'ㅃ', 'ㅅ', 'ㅆ', 'ㅇ', 'ㅈ', 'ㅉ', 'ㅊ', 'ㅋ',
    'ㅌ', 'ㅍ', 'ㅎ',
];
const HANGUL_SYLLABLE_BASE: u32 = 0xAC00;
const ALIAS_WEIGHT: f64 = 0.96;

/// One extra field a candidate is searched by, such as a description or a project name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WeightedSearchField {
    pub text: String,
    /// Multiplies the field's match quality. A field without a positive, finite weight is not searched.
    pub weight: f64,
}

/// One row to rank for a composer trigger.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComposerRankCandidate {
    pub id: String,
    pub primary: String,
    pub aliases: Vec<String>,
    pub secondary: Vec<WeightedSearchField>,
    /// Points added to `100 * match`: the kind's prior plus any recency or use bonus.
    pub prior: f64,
    /// Orders equal scores. `None` orders them by `primary`.
    pub sort_key: Option<String>,
}

/// A candidate that matched, with its place in the input.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComposerRankedCandidate {
    pub id: String,
    pub index: u32,
    pub score: f64,
}

fn is_hangul_choseong_query(token: &str) -> bool {
    let mut letters = token.chars().filter(|c| !c.is_whitespace()).peekable();
    letters.peek().is_some() && letters.all(|c| HANGUL_CHOSEONG.contains(&c))
}

/// Composes decomposed Hangul, the part of Unicode NFC that file names from macOS need.
pub(super) fn compose_hangul(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        let code = ch as u32;
        let last = out.chars().next_back().map_or(0, |c| c as u32);
        let composed = match code {
            0x1161..=0x1175 if (0x1100..=0x1112).contains(&last) => {
                Some(HANGUL_SYLLABLE_BASE + ((last - 0x1100) * 21 + (code - 0x1161)) * 28)
            }
            0x11A8..=0x11C2
                if (HANGUL_SYLLABLE_BASE..=0xD7A3).contains(&last)
                    && (last - HANGUL_SYLLABLE_BASE).is_multiple_of(28) =>
            {
                Some(last + (code - 0x11A7))
            }
            _ => None,
        };
        match composed.and_then(char::from_u32) {
            Some(syllable) => {
                out.pop();
                out.push(syllable);
            }
            None => out.push(ch),
        }
    }
    out
}

fn extract_hangul_choseong(text: &str) -> String {
    text.chars()
        .map(|ch| {
            let code = ch as u32;
            if (HANGUL_SYLLABLE_BASE..=0xD7A3).contains(&code) {
                HANGUL_CHOSEONG[((code - HANGUL_SYLLABLE_BASE) / 588) as usize]
            } else {
                ch
            }
        })
        .collect()
}

/// The base letter of a Latin-1 or Latin Extended-A letter with a mark.
fn fold_latin_mark(ch: char) -> Option<char> {
    Some(match ch {
        'À'..='Å' | 'à'..='å' | 'Ā'..='ą' => 'a',
        'Ç' | 'ç' | 'Ć'..='č' => 'c',
        'Ď' | 'ď' => 'd',
        'È'..='Ë' | 'è'..='ë' | 'Ē'..='ě' => 'e',
        'Ĝ'..='ģ' => 'g',
        'Ĥ' | 'ĥ' => 'h',
        'Ì'..='Ï' | 'ì'..='ï' | 'Ĩ'..='İ' => 'i',
        'Ĵ' | 'ĵ' => 'j',
        'Ķ' | 'ķ' => 'k',
        'Ĺ'..='ľ' => 'l',
        'Ñ' | 'ñ' | 'Ń'..='ň' => 'n',
        'Ò'..='Ö' | 'Ø' | 'ò'..='ö' | 'ø' | 'Ō'..='ő' => 'o',
        'Ŕ'..='ř' => 'r',
        'Ś'..='š' => 's',
        'Ţ'..='ť' => 't',
        'Ù'..='Ü' | 'ù'..='ü' | 'Ũ'..='ų' => 'u',
        'Ŵ' | 'ŵ' => 'w',
        'Ý' | 'ý' | 'ÿ' | 'Ŷ'..='Ÿ' => 'y',
        'Ź'..='ž' => 'z',
        _ => return None,
    })
}

fn fold_composed(composed: &str) -> String {
    let mut out = String::with_capacity(composed.len());
    for ch in composed.chars() {
        if ('\u{0300}'..='\u{036F}').contains(&ch) {
            continue;
        }
        match fold_latin_mark(ch) {
            Some(base) => out.push(base),
            None => out.extend(ch.to_lowercase()),
        }
    }
    out
}

pub(super) fn normalize_query(raw: &str, strip_leading_slashes: bool) -> String {
    let mut s = raw.trim();
    if strip_leading_slashes {
        s = s.trim_start_matches('/');
    }
    let folded = fold_composed(&compose_hangul(s));
    folded.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn extract_acronym(composed: &str) -> String {
    let is_separator = |c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '-' | '_' | '.' | '/' | '\\' | ':' | '(' | ')' | '[' | ']'
            )
    };
    let mut out = String::new();
    let mut prev: Option<char> = None;
    for ch in composed.chars() {
        let starts_word = prev
            .is_none_or(|p| is_separator(p) || (ch.is_ascii_uppercase() && p.is_ascii_lowercase()));
        if starts_word && !is_separator(ch) {
            out.extend(fold_composed(&ch.to_string()).chars().next());
        }
        prev = Some(ch);
    }
    out
}

fn find_units(value: &[u16], query: &[u16]) -> Option<usize> {
    value.windows(query.len()).position(|w| w == query)
}

/// `scoreSubsequenceMatch`: lower is better.
fn subsequence_penalty(value: &[u16], query: &[u16]) -> Option<usize> {
    let mut wanted = query.iter();
    let mut next = wanted.next()?;
    let mut first = None;
    let mut previous = 0usize;
    let mut gap = 0usize;
    for (at, unit) in value.iter().enumerate() {
        if unit != next {
            continue;
        }
        let start = *first.get_or_insert(at);
        if at != start {
            gap += at - previous - 1;
        }
        previous = at;
        match wanted.next() {
            Some(unit) => next = unit,
            None => {
                let span = at - start + 1 - query.len();
                return Some(start * 2 + gap * 3 + span + (value.len() - query.len()).min(64));
            }
        }
    }
    None
}

/// Match quality of folded text that neither equals the token nor starts with it: `scoreQueryMatch` with the composer's
/// bases (boundary 4, contains 10, fuzzy 40) in UTF-16 units, read as a quality.
fn inner_match_quality(folded: &str, token: &str) -> Option<f64> {
    let value: Vec<u16> = folded.encode_utf16().collect();
    let query: Vec<u16> = token.encode_utf16().collect();
    if query.is_empty() || value.len() < query.len() {
        return None;
    }
    let length_penalty = (value.len() - query.len()).min(64);
    let is_marker = |unit: u16| {
        char::from_u32(u32::from(unit))
            .is_some_and(|c| matches!(c, ' ' | '-' | '_' | '/' | '.' | ':' | '\\'))
    };
    let boundary = value
        .windows(query.len() + 1)
        .position(|w| is_marker(w[0]) && w[1..] == query[..])
        .map(|marker| marker + 1);
    let base = if let Some(at) = boundary {
        4 + at * 2 + length_penalty
    } else if let Some(at) = find_units(&value, &query) {
        10 + at * 2 + length_penalty
    } else {
        40 + subsequence_penalty(&value, &query)?
    };
    Some(match base {
        0..4 => 0.9,
        4..10 => 0.82,
        10..40 => 0.62,
        _ => (0.5 - (base - 40) as f64 * 0.005).max(0.25),
    })
}

fn score_field_token(raw_value: &str, token: &str) -> Option<f64> {
    if raw_value.is_empty() || token.is_empty() {
        return None;
    }
    let composed = compose_hangul(raw_value);
    if is_hangul_choseong_query(token) {
        let without_spaces = |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<String>();
        let query = without_spaces(token);
        let choseong = without_spaces(&extract_hangul_choseong(&composed));
        return if choseong == query {
            Some(0.92)
        } else if choseong.starts_with(&query) {
            Some(0.84)
        } else if choseong.contains(&query) {
            Some(0.72)
        } else {
            None
        };
    }
    let folded = fold_composed(&composed);
    if folded.is_empty() {
        return None;
    }
    if folded == token {
        return Some(1.0);
    }
    if folded.starts_with(token) {
        return Some(0.92);
    }
    let inner = inner_match_quality(&folded, token);
    let acronym = extract_acronym(&composed);
    if acronym.chars().count() >= 2 && acronym.starts_with(token) {
        return Some(inner.map_or(0.78, |quality| quality.max(0.78)));
    }
    inner
}

fn score_fields<'a>(
    raw_query: &str,
    primary: &str,
    aliases: &'a [String],
    secondary: impl Iterator<Item = (&'a str, f64)> + Clone,
) -> Option<f64> {
    let normalized = normalize_query(raw_query, false);
    if normalized.is_empty() {
        return Some(0.5);
    }
    let score_token = |token: &str| -> Option<f64> {
        let weighted = aliases
            .iter()
            .map(|alias| (alias.as_str(), ALIAS_WEIGHT))
            .chain(
                secondary
                    .clone()
                    .filter(|(_, weight)| weight.is_finite() && *weight > 0.0),
            )
            .filter_map(|(text, weight)| Some(score_field_token(text, token)? * weight));
        score_field_token(primary, token)
            .into_iter()
            .chain(weighted)
            .reduce(f64::max)
    };

    let tokens: Vec<&str> = normalized.split(' ').collect();
    if tokens.len() <= 1 {
        return score_token(&normalized);
    }
    let phrase = score_token(&normalized);
    let mut sum = 0.0;
    for token in &tokens {
        sum += score_token(token)?;
    }
    let average = sum / tokens.len() as f64 * 0.94;
    Some(phrase.map_or(average, |p| p.max(average)))
}

/// Scores a composer search query against primary text, optional aliases, and optional description
/// (returns `0.0..=1.0`, higher is better; `None` when unmatched).
pub fn score_composer_text(
    raw_query: &str,
    primary: &str,
    aliases: &[String],
    description: Option<&str>,
    description_weight: f64,
) -> Option<f64> {
    let secondary = description.map(|text| (text, description_weight));
    score_fields(raw_query, primary, aliases, secondary.into_iter())
}

/// Scores a query against primary text, aliases and any number of weighted fields. The best field counts for each word,
/// every word has to match somewhere, and an empty query scores 0.5.
pub fn score_composer_fields(
    raw_query: &str,
    primary: &str,
    aliases: &[String],
    secondary: &[WeightedSearchField],
) -> Option<f64> {
    let secondary = secondary.iter().map(|f| (f.text.as_str(), f.weight));
    score_fields(raw_query, primary, aliases, secondary)
}

/// Ranks the candidates that match, best first: `100 * match + prior`, then the sort key, then input order. Limits per kind
/// and section headers stay with the caller.
pub fn rank_composer_candidates(
    raw_query: &str,
    candidates: &[ComposerRankCandidate],
) -> Vec<ComposerRankedCandidate> {
    let mut ranked: Vec<(f64, &str, usize)> = candidates
        .iter()
        .enumerate()
        .filter_map(|(index, c)| {
            let quality = score_composer_fields(raw_query, &c.primary, &c.aliases, &c.secondary)?;
            let prior = if c.prior.is_finite() { c.prior } else { 0.0 };
            let sort_key = c.sort_key.as_deref().unwrap_or(&c.primary);
            Some((100.0 * quality + prior, sort_key, index))
        })
        .collect();
    ranked.sort_by(|a, b| {
        b.0.total_cmp(&a.0)
            .then_with(|| a.1.cmp(b.1))
            .then_with(|| a.2.cmp(&b.2))
    });
    ranked
        .into_iter()
        .map(|(score, _, index)| ComposerRankedCandidate {
            id: candidates[index].id.clone(),
            index: index as u32,
            score,
        })
        .collect()
}
