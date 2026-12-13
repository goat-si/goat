//! v1 thread-search matching rules, ported from GOAT v1 at `916b5ccc1b2`:
//! `packages/shared/src/paletteSearch.ts` (tokens, folding, word starts, the message matcher),
//! `apps/server/src/orchestration-v2/ThreadSearch.ts` (limits, short spellings, accent globs,
//! snippets) and `messageSearchIndex.ts` (what the index stores). Rows in docs/PROVENANCE.md.
//!
//! v1 counts offsets in UTF-16 units; here every offset is a `char` index, so the surrogate-pair
//! guards of `buildSearchSnippet` are not needed (a cut can never split a character).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use unicode_general_category::{GeneralCategory as Gc, get_general_category};
use unicode_normalization::UnicodeNormalization;

/// Snippet length (ThreadSearch.ts:102).
pub const SNIPPET_LENGTH: usize = 240;
/// Newest hits read per query (ThreadSearch.ts:105).
pub const MESSAGE_HIT_LIMIT: usize = 2000;
/// Newest index hits the filters may pass over (ThreadSearch.ts:108).
pub const MESSAGE_CANDIDATE_LIMIT: usize = 10_000;
/// v1 legacy message scan limit (ThreadSearch.ts:110); retained for API compatibility.
pub const MESSAGE_SCAN_LIMIT: i64 = 20_000;
/// Matching threads one machine considers per search (ThreadSearchMcpService.ts:34).
pub const MATCH_SCAN_LIMIT: usize = 1000;
/// Maximum byte length of a search query considered before normalization/tokenization.
/// Prevents pasted multi-kilobyte logs or adversarial payloads from causing unbounded
/// Unicode normalization, SQL parameter explosion, or read-mutex starvation.
pub const MAX_QUERY_BYTES: usize = 1024;
/// Maximum number of search tokens kept per query (both typed words and deduplicated terms).
pub const MAX_QUERY_TOKENS: usize = 32;
/// Result rows show one line, so the match must sit near the start (ThreadSearch.ts:187).
const SNIPPET_LEAD: usize = 24;
/// A two-letter Latin substring of a message is noise (paletteSearch.ts:463).
const MESSAGE_TOKEN_MIN_LENGTH: usize = 3;
/// A message token shorter than this must start a word (paletteSearch.ts:520).
const MESSAGE_WORD_START_LENGTH: usize = 4;
pub const MID_WORD: f64 = 0.3;
const MESSAGE_PREFIX: f64 = 0.8;
const MESSAGE_PHRASE_BONUS: f64 = 0.25;
const MESSAGE_NEAR_BONUS: f64 = 0.1;
const MESSAGE_NEAR_SPAN: usize = 60;

/// v1 `ATTACHMENT_ONLY_BOOTSTRAP_PROMPT` (composerContextReferences.ts:198): a placeholder, never
/// indexed.
pub const ATTACHMENT_ONLY_BOOTSTRAP_PROMPT: &str = "[User attached one or more files without additional text. Respond using the conversation context and the attached files.]";

fn category(c: char) -> Gc {
    get_general_category(c)
}

/// `[\p{L}\p{N}]`
pub fn is_alnum(c: char) -> bool {
    matches!(
        category(c),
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

fn is_lower(c: char) -> bool {
    category(c) == Gc::LowercaseLetter
}

fn is_upper(c: char) -> bool {
    category(c) == Gc::UppercaseLetter
}

fn is_digit(c: char) -> bool {
    matches!(
        category(c),
        Gc::DecimalNumber | Gc::LetterNumber | Gc::OtherNumber
    )
}

/// `\p{So}`: emoji and other symbols start words too.
fn is_symbol(c: char) -> bool {
    category(c) == Gc::OtherSymbol
}

fn is_mark(c: char) -> bool {
    matches!(
        category(c),
        Gc::NonspacingMark | Gc::SpacingMark | Gc::EnclosingMark
    )
}

fn is_apostrophe(c: char) -> bool {
    c == '\'' || c == '\u{2019}'
}

fn is_curly_apostrophe(c: char) -> bool {
    c == '\u{2018}' || c == '\u{2019}'
}

/// Chinese and Japanese text has no spaces, so each ideograph or kana starts a word.
fn is_cjk(c: char) -> bool {
    let code = c as u32;
    (0x3040..=0x30ff).contains(&code)
        || (0x3400..=0x4dbf).contains(&code)
        || (0x4e00..=0x9fff).contains(&code)
        || (0xf900..=0xfaff).contains(&code)
}

/// A precomposed Hangul syllable.
fn is_hangul_syllable(c: char) -> bool {
    (0xac00..=0xd7af).contains(&(c as u32))
}

/// Two Chinese, Japanese, or Korean characters already make a common word.
pub(super) fn has_cjk_word(token: &str) -> bool {
    token.chars().any(|c| is_cjk(c) || is_hangul_syllable(c))
}

fn is_non_ascii(c: char) -> bool {
    (0x80..=0xffff).contains(&(c as u32))
}

/// paletteSearch.ts:88 `isWordStart`.
fn is_word_start(
    before_previous: Option<char>,
    previous: Option<char>,
    c: char,
    next: Option<char>,
) -> bool {
    // "Julius’s": a possessive or contraction does not start a word.
    let after_apostrophe =
        previous.is_some_and(is_apostrophe) && before_previous.is_some_and(is_alnum);
    let Some(previous) = previous else {
        return is_alnum(c) || is_symbol(c);
    };
    (is_alnum(c) || is_symbol(c))
        && !after_apostrophe
        && (!is_alnum(previous)
            || (is_lower(previous) && is_upper(c))
            // The last capital of an acronym starts the next word: "JSONSchema".
            || (is_upper(previous) && is_upper(c) && next.is_some_and(is_lower))
            || is_digit(previous) != is_digit(c)
            || is_cjk(c))
}

/// paletteSearch.ts:40 `foldCharacter`, kept only when it folds to one character.
fn fold_character(c: char) -> char {
    let folded: String = c.nfkd().filter(|&m| !is_mark(m)).collect();
    let folded = folded.to_lowercase();
    let mut chars = folded.chars();
    match (chars.next(), chars.next()) {
        (Some('ς'), None) => 'σ',
        (Some(f), None) if is_curly_apostrophe(f) => '\'',
        (Some(f), None) if (f as u32) <= 0xffff => f,
        _ => c,
    }
}

fn lower_one(c: char) -> char {
    let mut lower = c.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(l), None) => l,
        _ => c,
    }
}

/// paletteSearch.ts:55 `foldInPlace`: case and accents folded one character at a time, so
/// offsets still read from the source.
pub fn fold_in_place(text: &[char]) -> Vec<char> {
    text.iter()
        .map(|&c| {
            let c = if is_non_ascii(c) {
                fold_character(c)
            } else {
                c
            };
            lower_one(c)
        })
        .collect()
}

fn is_wrapping_quote(c: char) -> bool {
    matches!(c, '"' | '\'' | '`' | '“' | '”' | '‘' | '’')
}

/// paletteSearch.ts:138 `WRAPPING_QUOTES`: quotes around a pasted query.
fn strip_wrapping_quotes(query: &str) -> &str {
    let mut out = query;
    let lead = out.trim_start();
    if lead.starts_with(is_wrapping_quote) {
        out = lead.trim_start_matches(is_wrapping_quote);
    }
    let trail = out.trim_end();
    if trail.ends_with(is_wrapping_quote) {
        out = trail.trim_end_matches(is_wrapping_quote);
    }
    out
}

/// Truncates `query` to at most [`MAX_QUERY_BYTES`] bytes on a UTF-8 character boundary.
pub fn bound_query(query: &str) -> &str {
    if query.len() <= MAX_QUERY_BYTES {
        return query;
    }
    let mut end = MAX_QUERY_BYTES;
    while end > 0 && !query.is_char_boundary(end) {
        end -= 1;
    }
    &query[..end]
}

/// paletteSearch.ts:141 `foldSearchQuery`.
pub fn fold_search_query(query: &str) -> String {
    let nfc: Vec<char> = strip_wrapping_quotes(bound_query(query)).nfc().collect();
    let folded: String = fold_in_place(&nfc).into_iter().collect();
    folded.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// paletteSearch.ts:470 `messageSearchTokens`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tokens {
    /// Every one must match. None means no search.
    pub long: Vec<String>,
    /// Only narrow hits.
    pub short: Vec<String>,
    /// Every token, in the order typed.
    pub words: Vec<String>,
}

/// Accents kept (the index folds Latin accents); two CJK characters count as long.
/// Query byte length is capped at [`MAX_QUERY_BYTES`] and deduplicated terms / typed words
/// are each capped at [`MAX_QUERY_TOKENS`] so adversarial queries cannot explode SQLite
/// expression depth or parameter counts.
pub fn message_search_tokens(query: &str) -> Tokens {
    let straight: String = strip_wrapping_quotes(bound_query(query))
        .chars()
        .map(|c| if is_curly_apostrophe(c) { '\'' } else { c })
        .collect();
    let normalized: String = straight.nfc().collect::<String>().to_lowercase();
    let single_cjk = normalized.trim().chars().count() == 1
        && normalized
            .trim()
            .chars()
            .all(|c| is_hangul_syllable(c) || is_cjk(c));
    let searchable = |token: &str| {
        let length = token.chars().count();
        length >= MESSAGE_TOKEN_MIN_LENGTH || (length == 2 && has_cjk_word(token)) || single_cjk
    };
    let mut words = Vec::new();
    let mut long = Vec::new();
    let mut short = Vec::new();
    let mut seen = BTreeSet::new();
    for raw in normalized.split_whitespace() {
        if words.len() < MAX_QUERY_TOKENS {
            words.push(raw.to_owned());
        }
        if seen.len() < MAX_QUERY_TOKENS && seen.insert(raw) {
            if searchable(raw) {
                long.push(raw.to_owned());
            } else {
                short.push(raw.to_owned());
            }
        }
        if words.len() >= MAX_QUERY_TOKENS && seen.len() >= MAX_QUERY_TOKENS {
            break;
        }
    }
    Tokens { long, short, words }
}

/// A substring every hit must contain (ThreadSearch.ts:74): as typed, or by its GLOB folding case
/// and Latin accents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Substring {
    pub token: String,
    pub accent_insensitive: String,
}

/// The SQL inputs for a message search (ThreadSearch.ts:163 `buildMessageSearch`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageSearch {
    /// The FTS5 trigram query, when all searchable words have at least three characters.
    pub fts_match: Option<String>,
    pub(super) pair_match: Option<(String, Option<String>)>,
    pub substrings: Vec<Substring>,
    /// For each short word outside ASCII, the spellings a hit must contain one of.
    pub short_spellings: Vec<Vec<String>>,
}

/// None when the query has no token long enough to search. Tokens of three or more characters go to
/// the trigram index as quoted phrases. Two-character CJK words use the pair index;
/// SQL substring checks and the matcher verify its candidates.
pub fn build_message_search(query: &str, has_index: bool) -> Option<MessageSearch> {
    let Tokens { long, short, .. } = message_search_tokens(query);
    if long.is_empty() {
        return None;
    }
    // Two-character CJK words are too short for trigrams.
    let indexed = has_index && long.iter().all(|t| t.chars().count() >= 3);
    let narrowing: Vec<&String> = short
        .iter()
        .filter(|t| !t.chars().any(is_non_ascii))
        .collect();
    let substrings: Vec<&String> = if indexed {
        narrowing
    } else {
        long.iter().chain(narrowing).collect()
    };
    Some(MessageSearch {
        pair_match: has_index.then(|| pair_query(query)).flatten(),
        fts_match: indexed.then(|| {
            long.iter()
                .map(|t| format!("\"{}\"", t.replace('"', "\"\"")))
                .collect::<Vec<_>>()
                .join(" ")
        }),
        substrings: substrings
            .into_iter()
            .map(|token| Substring {
                token: token.clone(),
                accent_insensitive: accent_insensitive_glob(token),
            })
            .collect(),
        short_spellings: short
            .iter()
            .filter(|t| t.chars().any(is_non_ascii))
            .map(|t| short_token_spellings(t))
            .collect(),
    })
}

/// SQLite's lower() folds ASCII only, so a short word is checked as each spelling it can match
/// (ThreadSearch.ts:114).
fn short_token_spellings(token: &str) -> Vec<String> {
    let forms = |c: char| -> Vec<String> {
        let plain: String = c.to_string().nfd().filter(|&m| !is_mark(m)).collect();
        vec![
            c.to_string(),
            c.to_uppercase().collect(),
            plain.clone(),
            plain.to_uppercase(),
        ]
    };
    let mut prefixes = vec![String::new()];
    for c in token.chars() {
        prefixes = prefixes
            .iter()
            .flat_map(|prefix| forms(c).into_iter().map(move |f| format!("{prefix}{f}")))
            .collect();
    }
    let mut seen = BTreeSet::new();
    prefixes.retain(|s| seen.insert(s.clone()));
    prefixes
}

/// Latin-1 Supplement and Extended-A/B/Additional letters that fold to ASCII (ThreadSearch.ts:128).
fn accented_forms() -> &'static BTreeMap<char, String> {
    static FORMS: OnceLock<BTreeMap<char, String>> = OnceLock::new();
    FORMS.get_or_init(|| {
        let mut forms: BTreeMap<char, String> = BTreeMap::new();
        for code in (0xc0..0x250).chain(0x1e00..0x1f00) {
            let Some(c) = char::from_u32(code) else {
                continue;
            };
            let folded = fold_search_query(&c.to_string());
            let mut chars = folded.chars();
            if let (Some(letter), None) = (chars.next(), chars.next())
                && letter.is_ascii_lowercase()
            {
                forms.entry(letter).or_default().push(c);
            }
        }
        forms
    })
}

/// SQL that is true when `column` may hold one of those letters, by UTF-8 lead byte
/// (ThreadSearch.ts:137): only such text needs the GLOB, lower() already folds ASCII case.
pub fn holds_accented_latin(column: &str) -> String {
    let leads: BTreeSet<u8> = accented_forms()
        .values()
        .flat_map(|s| s.chars())
        .map(|c| c.to_string().as_bytes()[0])
        .collect();
    leads
        .into_iter()
        .map(|lead| format!("instr(CAST({column} AS BLOB), x'{lead:02x}') > 0"))
        .collect::<Vec<_>>()
        .join(" OR ")
}

/// A GLOB pattern for `token` anywhere, in any case and with or without Latin accents
/// (ThreadSearch.ts:146).
pub fn accent_insensitive_glob(token: &str) -> String {
    let mut pattern = String::from("*");
    for c in token.chars() {
        let folded = fold_search_query(&c.to_string());
        let mut chars = folded.chars();
        match (chars.next(), chars.next()) {
            (Some(letter), None) if letter.is_ascii_lowercase() => {
                pattern.push('[');
                pattern.push(letter);
                pattern.push(letter.to_ascii_uppercase());
                if let Some(accented) = accented_forms().get(&letter) {
                    pattern.push_str(accented);
                }
                pattern.push(']');
            }
            _ if matches!(c, '*' | '?' | '[') => {
                pattern.push('[');
                pattern.push(c);
                pattern.push(']');
            }
            _ => pattern.push(c),
        }
    }
    pattern.push('*');
    pattern
}

/// What the index stores for a message (messageSearchIndex.ts:46,60): curly apostrophes straight,
/// and a link whose label holds markdown escapes (`[\_\_init\_\_.py](...)`) replaced by the label
/// as it reads. v1 also turns assistant citations into plain text; GOAT 2 stores no citation markup.
pub fn indexed_text(text: &str) -> String {
    let readable = replace_links(text, |link, label| {
        let decoded = decode_label(label);
        if decoded == label {
            link.to_owned()
        } else {
            decoded
        }
    });
    readable
        .chars()
        .map(|c| if is_curly_apostrophe(c) { '\'' } else { c })
        .nfc()
        .collect()
}

/// v1 label decoding (messageSearchIndex.ts:64): `\\([\\*_~&])|&#9(1|3);`.
fn decode_label(label: &str) -> String {
    let mut out = String::with_capacity(label.len());
    let mut rest = label;
    while let Some(c) = rest.chars().next() {
        if c == '\\'
            && let Some(next) = rest[1..].chars().next()
            && matches!(next, '\\' | '*' | '_' | '~' | '&')
        {
            out.push(next);
            rest = &rest[1 + next.len_utf8()..];
            continue;
        }
        if let Some(after) = rest.strip_prefix("&#91;") {
            out.push('[');
            rest = after;
            continue;
        }
        if let Some(after) = rest.strip_prefix("&#93;") {
            out.push(']');
            rest = after;
            continue;
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// Every markdown link `!?\[([^\]\n]*)\]\([^)\s]*\)` replaced by `replace(link, label)`.
fn replace_links(text: &str, mut replace: impl FnMut(&str, &str) -> String) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'[' {
            i += 1;
            continue;
        }
        let open = if i > copied && bytes[i - 1] == b'!' {
            i - 1
        } else {
            i
        };
        let label_start = i + 1;
        let Some(label_len) = text[label_start..].find([']', '\n']) else {
            break;
        };
        let close = label_start + label_len;
        if bytes[close] != b']' || bytes.get(close + 1) != Some(&b'(') {
            i = label_start;
            continue;
        }
        let url_start = close + 2;
        let url_end = text[url_start..]
            .find(|c: char| c == ')' || c.is_whitespace())
            .map(|n| url_start + n);
        match url_end {
            Some(end) if bytes[end] == b')' => {
                out.push_str(&text[copied..open]);
                out.push_str(&replace(&text[open..=end], &text[label_start..close]));
                copied = end + 1;
                i = end + 1;
            }
            _ => i = label_start,
        }
    }
    out.push_str(&text[copied..]);
    out
}

/// A thread shows a link as its text, so messages are matched as they read (ThreadSearch.ts:184).
pub fn links_as_text(text: &str) -> String {
    replace_links(text, |_, label| label.to_owned())
}

/// v1 placeholders that are not messages (messageSearchIndex.ts:10): the attachment-only prompt,
/// also after Claude's `Ultrathink:` prefix.
pub fn is_placeholder(text: &str) -> bool {
    let body = match text.get(..11) {
        Some(prefix) if prefix.eq_ignore_ascii_case("Ultrathink:") => text[11..].trim_start(),
        _ => text,
    };
    body == ATTACHMENT_ONLY_BOOTSTRAP_PROMPT
}

/// Up to 240 characters starting a few words before the match at `match_start` (a char index),
/// whitespace collapsed, with ellipses where the text was cut (ThreadSearch.ts:196).
pub fn build_search_snippet(text: &[char], match_start: usize) -> String {
    let match_start = match_start.min(text.len());
    let mut start = match_start.saturating_sub(SNIPPET_LEAD);
    if start > 0
        && let Some(space) = text[start..match_start]
            .iter()
            .position(|c| c.is_whitespace())
    {
        start += space + 1;
    }
    // Collapsing whitespace shortens the text, so read more of it.
    let raw_end = text.len().min(start + SNIPPET_LENGTH * 2);
    let raw = &text[start..raw_end];
    // Emphasis and code marks do not show in a thread either.
    let mut shown: Vec<char> = Vec::with_capacity(raw.len());
    let mut in_space = false;
    let mut i = 0;
    while i < raw.len() {
        let c = raw[i];
        if c == '*' && raw.get(i + 1) == Some(&'*') {
            i += 2;
            continue;
        }
        i += 1;
        if c == '`' {
            continue;
        }
        if c.is_whitespace() {
            if !in_space {
                shown.push(' ');
            }
            in_space = true;
        } else {
            shown.push(c);
            in_space = false;
        }
    }
    let lead = shown.iter().take_while(|c| **c == ' ').count();
    let trail = shown[lead..]
        .iter()
        .rev()
        .take_while(|c| **c == ' ')
        .count();
    let shown = &shown[lead..shown.len() - trail];
    let end = shown.len().min(SNIPPET_LENGTH - 2);
    let cut = end < shown.len() || raw_end < text.len();
    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    out.extend(&shown[..end]);
    if cut {
        out.push('…');
    }
    out
}

/// Default context window before a match start in UTF-8 scalar values (PRD Part 3 §2.2).
pub const CONTEXT_SNIPPET_BEFORE_CHARS: usize = 48;
/// Default context window after a match start in UTF-8 scalar values (PRD Part 3 §2.2).
pub const CONTEXT_SNIPPET_AFTER_CHARS: usize = 128;

/// Smartcase: case-sensitive iff `pattern` contains any Unicode uppercase character.
#[must_use]
pub fn is_smartcase_sensitive(pattern: &str) -> bool {
    pattern.chars().any(char::is_uppercase)
}

/// Extracts a UTF-8 char-boundary-safe context snippet around `match_byte_start` with at most
/// `before_chars` scalar values before and `after_chars` scalar values after `match_byte_start`.
#[must_use]
pub fn build_context_snippet(
    text: &str,
    match_byte_start: usize,
    before_chars: usize,
    after_chars: usize,
) -> String {
    if text.is_empty() {
        return String::new();
    }
    let mut pivot = match_byte_start.min(text.len());
    while pivot > 0 && !text.is_char_boundary(pivot) {
        pivot -= 1;
    }
    let start_byte = text[..pivot]
        .char_indices()
        .rev()
        .nth(before_chars.saturating_sub(1))
        .map_or(0, |(idx, _)| if before_chars == 0 { pivot } else { idx });
    let end_byte = if after_chars == 0 {
        pivot
    } else {
        text[pivot..]
            .char_indices()
            .nth(after_chars)
            .map_or(text.len(), |(off, _)| pivot + off)
    };
    text[start_byte..end_byte].to_owned()
}

/// How a message matched (paletteSearch.ts:582 `MessageMatch`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MessageMatch {
    /// 1 whole words, 0.8 a word start, 0.3 inside words, plus 0.25 written together as typed or
    /// 0.1 near each other.
    pub quality: f64,
    /// Where a snippet starts to show the match (a char index).
    pub offset: usize,
}

struct MatcherToken {
    token: Vec<char>,
    folded: Vec<char>,
    non_ascii: bool,
    must_start_word: bool,
    grades: bool,
}

/// Grades texts against a query (paletteSearch.ts:600 `messageMatcher`): None when a token is
/// missing or a short one never starts a word ("fts" in "drafts"). Case and accents are ignored.
/// The query is prepared once, since a search grades thousands of hits for it.
///
/// GOAT 2 departs from v1 for Korean: a searched token (two or three characters) holding a
/// Hangul syllable may sit inside a word, since Korean writes compounds and particles without
/// spaces ("스레드" in "하위스레드", "비티" in "안티그래비티"). A standalone syllable
/// also matches inside a word. Chinese and
/// Japanese need no exception (each ideograph or kana starts a word), and a whole-word hit
/// still grades above a mid-word one.
pub struct MessageMatcher {
    tokens: Vec<MatcherToken>,
    long_count: usize,
    phrase: Option<Vec<Vec<char>>>,
    folded_phrase: Option<Vec<Vec<char>>>,
    query_non_ascii: bool,
}

fn strip_marks(chars: Vec<char>) -> Vec<char> {
    chars.into_iter().filter(|&c| !is_mark(c)).collect()
}

fn straight(v: &[char]) -> Vec<char> {
    v.iter()
        .map(|&c| if is_curly_apostrophe(c) { '\'' } else { c })
        .collect()
}

impl MessageMatcher {
    pub fn new(query: &str) -> Self {
        let bounded = bound_query(query);
        let Tokens { long, short, words } = message_search_tokens(bounded);
        let tokens = long
            .iter()
            .map(|t| (t, true))
            .chain(short.iter().map(|t| (t, false)))
            .map(|(token, grades)| {
                let chars: Vec<char> = token.chars().collect();
                MatcherToken {
                    // Marks go from the folded token: lowercasing "İ" adds one.
                    folded: strip_marks(fold_in_place(&chars)),
                    non_ascii: chars.iter().copied().any(is_non_ascii),
                    // Too short to search, so it only narrows (grading by it would reorder
                    // results on each keystroke while the next word is typed).
                    must_start_word: chars.len() < MESSAGE_WORD_START_LENGTH
                        && !(grades && chars.iter().copied().any(is_hangul_syllable)),
                    token: chars,
                    grades,
                }
            })
            .collect();
        let phrase = (words.len() > 1).then(|| words.iter().map(|w| w.chars().collect()).collect());
        let folded_words: Vec<Vec<char>> = words
            .iter()
            .map(|w| strip_marks(fold_in_place(&w.chars().collect::<Vec<_>>())))
            .filter(|w| !w.is_empty())
            .collect();
        let folded_phrase = (folded_words.len() > 1).then_some(folded_words);
        Self {
            tokens,
            long_count: long.len(),
            phrase,
            folded_phrase,
            query_non_ascii: bounded.chars().any(is_non_ascii),
        }
    }

    pub fn matches(&self, text: &[char]) -> Option<MessageMatch> {
        // Nearly all stored text is already NFC (the index normalizes it); skip the copy then.
        if unicode_normalization::is_nfc_quick(text.iter().copied())
            == unicode_normalization::IsNormalized::Yes
        {
            return self.matches_normalized(text);
        }
        let normalized: Vec<char> = text.iter().copied().nfc().collect();
        let mut result = self.matches_normalized(&normalized)?;
        // Match offsets refer to the caller's original characters, even when NFC composes
        // several of them. Compare canonical decomposition lengths to map the boundary back.
        let target = normalized[..result.offset].iter().copied().nfd().count();
        let mut length = 0;
        result.offset = text
            .iter()
            .position(|&c| {
                if length >= target {
                    true
                } else {
                    length += std::iter::once(c).nfd().count();
                    false
                }
            })
            .unwrap_or(text.len());
        Some(result)
    }

    fn matches_normalized(&self, text: &[char]) -> Option<MessageMatch> {
        if self.tokens.is_empty() {
            return None;
        }
        let plain: Vec<char> = text.iter().map(|&c| lower_one(c)).collect();
        let text_non_ascii = text.iter().copied().any(is_non_ascii);
        let mut folded: Option<Vec<char>> = None;
        let mut quality = 1.0_f64;
        let mut positions: Vec<Vec<usize>> = Vec::with_capacity(self.tokens.len());
        let first_only = self.tokens.len() == 1;
        for t in &self.tokens {
            let mut found = find_message_token(text, &plain, &t.token, first_only);
            // Accents typed or left out: "cafe" finds "Café", also after "cafeteria".
            if found.as_ref().map(|f| f.1) != Some(1.0)
                && !t.folded.is_empty()
                && (t.non_ascii || text_non_ascii)
            {
                let folded = folded.get_or_insert_with(|| fold_in_place(text));
                found = find_message_token(text, folded, &t.folded, first_only);
            }
            let (at, found_quality) = found?;
            if found_quality == MID_WORD && t.must_start_word {
                return None;
            }
            if t.grades {
                quality = quality.min(found_quality);
            }
            positions.push(at);
        }
        // Written together as typed: the snippet starts there.
        let mut together = self
            .phrase
            .as_ref()
            .and_then(|words| find_phrase(&straight(&plain), words));
        if together.is_none() && (self.query_non_ascii || text_non_ascii) {
            let folded = folded.get_or_insert_with(|| fold_in_place(text));
            together = self
                .folded_phrase
                .as_ref()
                .and_then(|words| find_phrase(&straight(folded), words));
        }
        if let Some(offset) = together {
            return Some(MessageMatch {
                quality: quality + MESSAGE_PHRASE_BONUS,
                offset,
            });
        }
        // Else the shortest stretch that holds every word.
        let (start, length) = shortest_span(&positions);
        Some(MessageMatch {
            quality: if self.long_count > 1 && length <= MESSAGE_NEAR_SPAN {
                quality + MESSAGE_NEAR_BONUS
            } else {
                quality
            },
            offset: start,
        })
    }
}

fn starts_word_at(text: &[char], index: usize) -> bool {
    let c = text[index];
    // A token that opens with punctuation (such as ".ts") brings its own boundary.
    if !is_alnum(c) && !is_symbol(c) {
        return true;
    }
    is_word_start(
        index.checked_sub(2).map(|i| text[i]),
        index.checked_sub(1).map(|i| text[i]),
        c,
        text.get(index + 1).copied(),
    )
}

fn ends_word_at(text: &[char], end: usize) -> bool {
    end >= text.len() || !is_alnum(text[end]) || starts_word_at(text, end)
}

/// A commit SHA or UUID part: seven or more hex characters with a digit (paletteSearch.ts:541).
fn is_hex_id(run: &[char]) -> bool {
    run.len() >= 7
        && run.iter().all(|c| c.is_ascii_hexdigit())
        && run.iter().any(|c| c.is_ascii_digit())
}

fn index_of(hay: &[char], needle: &[char], from: usize) -> Option<usize> {
    if needle.is_empty() || needle.len() > hay.len() {
        return None;
    }
    (from..=hay.len() - needle.len())
        .find(|&i| hay[i] == needle[0] && hay[i..i + needle.len()] == *needle)
}

/// Where `token` best sits in `folded`, a fold of `text` (paletteSearch.ts:547): every place
/// it is a whole word, else a word start, else inside a word. Hits past the start of a hex ID do
/// not count ("cafe" in "7cafe52bb8"), though a pasted SHA prefix does.
fn find_message_token(
    text: &[char],
    folded: &[char],
    token: &[char],
    first_only: bool,
) -> Option<(Vec<usize>, f64)> {
    let mut quality = 0.0;
    let mut at: Vec<usize> = Vec::new();
    // The enclosing run, cached to avoid quadratic rescans of long hex dumps.
    let mut run: Option<(usize, usize, bool)> = None;
    let mut next = index_of(folded, token, 0);
    while let Some(index) = next {
        next = index_of(folded, token, index + 1);
        if run.is_none_or(|(_, end, _)| index + token.len() > end) {
            let mut start = index;
            while start > 0 && is_alnum(text[start - 1]) {
                start -= 1;
            }
            let mut end = index + token.len();
            while end < text.len() && is_alnum(text[end]) {
                end += 1;
            }
            run = Some((start, end, is_hex_id(&text[start..end])));
        }
        if let Some((start, _, true)) = run
            && start < index
        {
            continue;
        }
        let found = if !starts_word_at(text, index) {
            MID_WORD
        } else if ends_word_at(text, index + token.len()) {
            1.0
        } else {
            MESSAGE_PREFIX
        };
        if found > quality {
            quality = found;
            at = vec![index];
            if first_only && quality == 1.0 {
                return Some((at, quality));
            }
        } else if !first_only && found == quality {
            at.push(index);
        }
    }
    (!at.is_empty()).then_some((at, quality))
}

/// paletteSearch.ts:499 `messagePhrase`: the words side by side as whole words, any whitespace
/// between them; the start of the first such place. `hay` and `words` are already lowercased.
fn find_phrase(hay: &[char], words: &[Vec<char>]) -> Option<usize> {
    let first = words.first()?;
    let mut from = 0;
    while let Some(start) = index_of(hay, first, from) {
        from = start + 1;
        if start > 0 && is_alnum(hay[start - 1]) {
            continue;
        }
        let mut pos = start + first.len();
        let mut ok = true;
        for word in &words[1..] {
            let spaces = hay[pos..].iter().take_while(|c| c.is_whitespace()).count();
            if spaces == 0 || hay.get(pos + spaces..pos + spaces + word.len()) != Some(&word[..]) {
                ok = false;
                break;
            }
            pos += spaces + word.len();
        }
        if ok && hay.get(pos).is_none_or(|&c| !is_alnum(c)) {
            return Some(start);
        }
    }
    None
}

/// The shortest stretch of text holding one place of each word (paletteSearch.ts:662), as
/// (start, length).
fn shortest_span(places: &[Vec<usize>]) -> (usize, usize) {
    let mut hits: Vec<(usize, usize)> = places
        .iter()
        .enumerate()
        .flat_map(|(word, at)| at.iter().map(move |&index| (index, word)))
        .collect();
    hits.sort_unstable();
    let mut counts = vec![0usize; places.len()];
    let mut covered = 0;
    let mut best = (hits.first().map_or(0, |h| h.0), usize::MAX);
    let mut left = 0;
    for &(index, word) in &hits {
        counts[word] += 1;
        if counts[word] == 1 {
            covered += 1;
        }
        while covered == places.len() {
            let (first_index, first_word) = hits[left];
            if index - first_index < best.1 {
                best = (first_index, index - first_index);
            }
            counts[first_word] -= 1;
            if counts[first_word] == 0 {
                covered -= 1;
            }
            left += 1;
        }
    }
    best
}

/// Encode adjacent characters as an FTS-safe ASCII term.
fn pair_term(a: char, b: char) -> String {
    format!("p{:06x}{:06x}", a as u32, b as u32)
}

pub(super) fn pair_terms(text: &str) -> String {
    let mut terms = BTreeSet::new();
    let mut previous = None;
    for current in text.chars() {
        if let Some(before) = previous {
            let is_cjk_pair = |c: char| is_cjk(c) || is_hangul_syllable(c);
            if is_cjk_pair(before) || is_cjk_pair(current) {
                let plain = [lower_one(before), lower_one(current)];
                let folded = fold_in_place(&[before, current]);
                terms.insert(pair_term(plain[0], plain[1]));
                terms.insert(pair_term(folded[0], folded[1]));
            }
        }
        previous = Some(current);
    }
    terms.into_iter().collect::<Vec<_>>().join(" ")
}

/// Two-character CJK tokens are ANDed; alternate case/fold spellings are ORed.
pub(super) fn pair_query(query: &str) -> Option<(String, Option<String>)> {
    let tokens = message_search_tokens(query);
    let mut pairs = Vec::new();
    let mut long = Vec::new();
    for token in tokens.long {
        let chars: Vec<char> = token.chars().collect();
        if chars.len() == 2 && has_cjk_word(&token) {
            let folded = fold_in_place(&chars);
            let a = pair_term(chars[0], chars[1]);
            let b = pair_term(folded[0], folded[1]);
            pairs.push(if a == b { a } else { format!("({a} OR {b})") });
        } else if chars.len() >= 3 {
            long.push(format!("\"{}\"", token.replace('"', "\"\"")));
        }
    }
    (!pairs.is_empty()).then(|| {
        (
            pairs.join(" AND "),
            (!long.is_empty()).then(|| long.join(" ")),
        )
    })
}
