//! Token extraction for dedup, conflicts and grounding, and character classes.

use super::*;

pub(super) fn normalize_for_dedup(text: &str) -> String {
    let lower: String = text.nfc().collect::<String>().to_lowercase();
    let mut out = String::with_capacity(lower.len());
    let mut prev_space = true;
    for c in lower.chars() {
        if is_word_char(c) || matches!(c, '/' | '.' | '-' | '_') {
            out.push(c);
            prev_space = false;
        } else if !prev_space {
            out.push(' ');
            prev_space = true;
        }
    }
    out.trim().trim_end_matches('.').trim().to_owned()
}

/// Extracts comparison, assignment, and logical operator runs in order (preserving `!=` vs `=`,
/// `<` vs `>=`, `&&` vs `||`, prefix `!flag`, while ignoring ordinary trailing exclamation marks).
pub(super) fn extract_operator_tokens(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut ops = Vec::new();
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i];
        if matches!(
            c,
            '=' | '!' | '<' | '>' | '&' | '|' | '+' | '*' | '%' | '^' | '~'
        ) {
            let start = i;
            i += 1;
            while i < chars.len()
                && matches!(
                    chars[i],
                    '=' | '!' | '<' | '>' | '&' | '|' | '+' | '*' | '%' | '^' | '~'
                )
            {
                i += 1;
            }
            let run: String = chars[start..i].iter().collect();
            if run == "!" {
                let followed_by_ident = chars
                    .get(i)
                    .is_some_and(|n| n.is_ascii_alphanumeric() || matches!(n, '_' | '(' | '['));
                if !followed_by_ident {
                    continue;
                }
            }
            ops.push(run);
        } else {
            i += 1;
        }
    }
    ops
}

/// Extracts exact-case inline code spans wrapped in single backticks (`` `...` ``) in order.
pub(super) fn extract_backtick_spans(text: &str) -> Vec<String> {
    let mut spans = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find('`') {
        let after = &rest[open + 1..];
        let Some(close) = after.find('`') else {
            break;
        };
        let span = after[..close].trim();
        if !span.is_empty() {
            spans.push(span.to_owned());
        }
        rest = &after[close + 1..];
    }
    spans
}

/// Extracts URL tokens preserving exact case of paths, queries, and fragments.
pub(super) fn extract_exact_case_urls(nfc_text: &str) -> BTreeSet<String> {
    const SCHEMES: [&str; 5] = ["http://", "https://", "ws://", "wss://", "ftp://"];
    let mut urls = BTreeSet::new();
    for (start, _) in nfc_text.char_indices() {
        let slice = &nfc_text[start..];
        let has_scheme = SCHEMES.iter().any(|scheme| {
            slice.len() >= scheme.len()
                && slice.is_char_boundary(scheme.len())
                && slice[..scheme.len()].eq_ignore_ascii_case(scheme)
        });
        if has_scheme {
            let token = slice.split_whitespace().next().unwrap_or("");
            let token = token.trim_end_matches(|c: char| {
                matches!(
                    c,
                    ',' | '.' | ';' | ':' | '!' | '?' | ')' | ']' | '}' | '"' | '\'' | '>' | '`'
                )
            });
            urls.insert(token.to_owned());
        }
    }
    urls
}

/// Extracts path and filename tokens preserving exact case (important on case-sensitive filesystems).
pub(super) fn extract_exact_case_paths(nfc_text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for raw in nfc_text.split_whitespace() {
        let tok = raw.trim_end_matches('.').trim_matches(|c: char| {
            matches!(
                c,
                '"' | '\'' | '`' | '(' | ')' | '[' | ']' | '{' | '}' | ',' | ';' | ':' | '!' | '?'
            )
        });
        let tok = tok.trim_end_matches('.');
        if tok.len() < 3 {
            continue;
        }
        let lower_tok = tok.to_ascii_lowercase();
        let is_url = ["http://", "https://", "ws://", "wss://", "ftp://"]
            .iter()
            .any(|s| lower_tok.starts_with(s));
        if is_url {
            continue;
        }
        let has_slash_path = (tok.contains('/') || tok.contains('\\'))
            && tok.chars().any(|c| c.is_ascii_alphanumeric());
        let has_file_ext = if let Some((stem, ext)) = tok.rsplit_once('.') {
            let ext_lower = ext.to_ascii_lowercase();
            !stem.is_empty()
                && ((2..=6).contains(&ext.len())
                    || matches!(ext_lower.as_str(), "c" | "h" | "r" | "m"))
                && ext.chars().all(|c| c.is_ascii_alphabetic())
                && stem
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '/' | '\\' | '.'))
        } else {
            false
        };
        if has_slash_path || has_file_ext {
            out.push(tok.to_owned());
        }
    }
    out
}

/// Canonical deduplication key that strips any leading `[YYYY-MM-DD]` observation date tag
/// before normalizing punctuation, Unicode NFC form, case, and whitespace, while preserving
/// exact case-sensitive paths, URLs, comparison/logical operators, and inline code spans so
/// distinct technical claims never collide.
pub(super) fn canonical_dedup_key(text: &str) -> String {
    let stripped = strip_leading_date_tag(text.trim());
    let base = normalize_for_dedup(stripped);
    if base.is_empty() {
        return base;
    }
    let nfc: String = stripped.nfc().collect();
    let ops = extract_operator_tokens(&nfc);
    let paths = extract_exact_case_paths(&nfc);
    let urls = extract_exact_case_urls(&nfc);
    let spans = extract_backtick_spans(&nfc);
    if ops.is_empty() && paths.is_empty() && urls.is_empty() && spans.is_empty() {
        return base;
    }
    let mut key = base;
    if !ops.is_empty() {
        key.push_str("\x1fop:");
        key.push_str(&ops.join(","));
    }
    if !paths.is_empty() {
        key.push_str("\x1fpath:");
        key.push_str(&paths.join(","));
    }
    if !urls.is_empty() {
        key.push_str("\x1furl:");
        key.push_str(&urls.into_iter().collect::<Vec<_>>().join(","));
    }
    if !spans.is_empty() {
        key.push_str("\x1fcode:");
        key.push_str(&spans.join(","));
    }
    key
}

/// Ordered, multiplicity-preserving sequence of normalized word tokens (with Hangul grammatical
/// particles stripped in-place). Preserves exact token order and repeated words so swapped roles
/// (`A depends on B` vs `B depends on A`) or repeated tokens never collide.
pub(super) fn ordered_stemmed_tokens(text: &str) -> Vec<String> {
    let stripped = strip_leading_date_tag(text.trim());
    let lower: String = stripped.nfc().collect::<String>().to_lowercase();
    let mut tokens = Vec::new();
    let mut cur = String::new();
    for c in lower.chars() {
        if is_word_char(c) {
            cur.push(c);
        } else if !cur.is_empty() {
            let tok = std::mem::take(&mut cur);
            let stemmed = strip_hangul_suffix(&tok);
            if !stemmed.is_empty() {
                tokens.push(stemmed);
            }
        }
    }
    if !cur.is_empty() {
        let stemmed = strip_hangul_suffix(&cur);
        if !stemmed.is_empty() {
            tokens.push(stemmed);
        }
    }
    tokens
}

/// Conservative, strictly ordered claim equivalence check used for automatic deduplication and
/// claim-gate duplicate-collapse verification.
///
/// Two claims are equivalent ONLY when:
/// 1. Polarity matches (`detect_negative_polarity` agrees — never merges positive with negated).
/// 2. All numeric literals match identically (never merges differing ports, versions, or counts).
/// 3. All comparison/assignment/logical operators (`=`, `!=`, `<`, `>=`, etc.) match identically.
/// 4. All path/file, URL, and backticked inline-code tokens match with exact case preserved.
/// 5. Either their date-stripped canonical strings match exactly, OR their ordered Hangul-stemmed
///    token sequences match element-for-element in exact order and length (with `>= 3` tokens).
pub(super) fn are_ordered_equivalent_claims(a: &str, b: &str) -> bool {
    let a_clean = strip_leading_date_tag(a.trim());
    let b_clean = strip_leading_date_tag(b.trim());
    let key_a = normalize_for_dedup(a_clean);
    let key_b = normalize_for_dedup(b_clean);
    if key_a.is_empty() || key_b.is_empty() {
        return false;
    }
    if detect_negative_polarity(a_clean) != detect_negative_polarity(b_clean) {
        return false;
    }
    let a_nfc: String = a_clean.nfc().collect();
    let b_nfc: String = b_clean.nfc().collect();
    let a_lower = a_nfc.to_lowercase();
    let b_lower = b_nfc.to_lowercase();
    if extract_numeric_literals(&a_lower) != extract_numeric_literals(&b_lower) {
        return false;
    }
    if extract_operator_tokens(&a_nfc) != extract_operator_tokens(&b_nfc) {
        return false;
    }
    if extract_exact_case_paths(&a_nfc) != extract_exact_case_paths(&b_nfc) {
        return false;
    }
    if extract_exact_case_urls(&a_nfc) != extract_exact_case_urls(&b_nfc) {
        return false;
    }
    if extract_backtick_spans(&a_nfc) != extract_backtick_spans(&b_nfc) {
        return false;
    }
    if key_a == key_b {
        return true;
    }
    let toks_a = ordered_stemmed_tokens(a_clean);
    let toks_b = ordered_stemmed_tokens(b_clean);
    toks_a.len() >= 3 && toks_a == toks_b
}

pub(super) fn contains_ascii_word(haystack_lower: &str, word: &str) -> bool {
    let mut start = 0usize;
    while let Some(pos) = haystack_lower[start..].find(word) {
        let abs = start + pos;
        let end = abs + word.len();
        let before_ok = abs == 0
            || !haystack_lower[..abs]
                .chars()
                .last()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        let after_ok = end == haystack_lower.len()
            || !haystack_lower[end..]
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        if before_ok && after_ok {
            return true;
        }
        start = abs + 1;
    }
    false
}

pub(super) fn extract_numeric_literals(lower: &str) -> BTreeSet<String> {
    let chars: Vec<char> = lower.chars().collect();
    let mut nums = BTreeSet::new();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i].is_ascii_digit() {
            let start = i;
            i += 1;
            while i < chars.len() {
                if chars[i].is_ascii_digit()
                    || (matches!(chars[i], '.' | '-' | ':')
                        && i + 1 < chars.len()
                        && chars[i + 1].is_ascii_digit())
                {
                    i += 1;
                } else {
                    break;
                }
            }
            let lit: String = chars[start..i].iter().collect();
            nums.insert(lit);
        } else {
            i += 1;
        }
    }
    nums
}

pub(super) fn extract_url_tokens(lower: &str) -> BTreeSet<String> {
    const SCHEMES: [&str; 5] = ["http://", "https://", "ws://", "wss://", "ftp://"];
    let mut urls = BTreeSet::new();
    for (start, _) in lower.char_indices() {
        if SCHEMES
            .iter()
            .any(|scheme| lower[start..].starts_with(scheme))
        {
            let token = lower[start..].split_whitespace().next().unwrap_or("");
            let token = token.trim_end_matches(|c: char| {
                matches!(
                    c,
                    ',' | '.' | ';' | ':' | '!' | '?' | ')' | ']' | '}' | '"' | '\'' | '>' | '`'
                )
            });
            urls.insert(token.to_owned());
        }
    }
    urls
}

pub(super) fn extract_path_or_file_tokens(lower: &str) -> Vec<String> {
    let mut out = Vec::new();
    for raw in lower.split_whitespace() {
        let tok = raw.trim_end_matches('.').trim_matches(|c: char| {
            matches!(
                c,
                '"' | '\'' | '`' | '(' | ')' | '[' | ']' | '{' | '}' | ',' | ';' | ':' | '!' | '?'
            )
        });
        let tok = tok.trim_end_matches('.');
        if tok.len() < 3 {
            continue;
        }
        let has_slash_path = tok.contains('/')
            && !tok.starts_with("http://")
            && !tok.starts_with("https://")
            && tok.chars().any(|c| c.is_ascii_alphanumeric());
        let has_file_ext = if let Some((stem, ext)) = tok.rsplit_once('.') {
            !stem.is_empty()
                && ((2..=6).contains(&ext.len()) || matches!(ext, "c" | "h" | "r" | "m"))
                && ext.chars().all(|c| c.is_ascii_alphabetic())
                && stem
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '/' | '.'))
        } else {
            false
        };
        if has_slash_path || has_file_ext {
            out.push(tok.to_owned());
        }
    }
    out
}

pub(super) fn extract_substantive_tokens(text: &str) -> Vec<String> {
    let lower: String = text.nfc().collect::<String>().to_lowercase();
    let mut raw_tokens = Vec::new();
    let mut cur = String::new();
    for c in lower.chars() {
        if is_word_char(c) {
            cur.push(c);
        } else if !cur.is_empty() {
            raw_tokens.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        raw_tokens.push(cur);
    }

    let mut out = Vec::new();
    for tok in raw_tokens {
        if is_english_stopword(&tok) {
            continue;
        }
        let stemmed = strip_hangul_suffix(&tok);
        if !stemmed.is_empty() && !is_english_stopword(&stemmed) {
            out.push(stemmed);
        }
    }
    out
}

pub(super) fn extract_conflict_tokens(text: &str) -> Vec<String> {
    const DIRECTIVE_AND_POLARITY: &[&str] = &[
        "always",
        "never",
        "prefer",
        "prefers",
        "preferred",
        "remember",
        "avoid",
        "must",
        "should",
        "not",
        "don",
        "dont",
        "do",
        "does",
        "did",
        "use",
        "uses",
        "using",
        "decided",
        "decision",
        "correction",
        "actually",
        "update",
        "instead",
        "switched",
        "migrated",
        "strictly",
        "forbid",
        "forbidden",
        "prohibit",
        "prohibited",
        "pinned",
        "rule",
        "constraint",
        "항상",
        "절대",
        "선호",
        "기억",
        "금지",
        "반드시",
        "정정",
        "수정",
        "대신",
        "사용한다",
        "사용",
        "하지",
        "않는다",
        "常に",
        "禁止",
        "必ず",
        "訂正",
        "总是",
        "不要",
        "必须",
        "纠正",
        "更正",
    ];
    extract_substantive_tokens(text)
        .into_iter()
        .filter(|t| !DIRECTIVE_AND_POLARITY.contains(&t.as_str()))
        .collect()
}

pub(super) fn extract_grounding_units(lower: &str) -> Vec<String> {
    let tokens = extract_substantive_tokens(lower);
    let mut units = Vec::new();
    for tok in tokens {
        // Split mixed ASCII/Han/Kana tokens so non-space CJK clauses are checked at bigram granularity.
        let mut ascii_run = String::new();
        let mut hangul_run = String::new();
        let mut ideograph_run: Vec<char> = Vec::new();

        let flush_ideographs = |run: &mut Vec<char>, dst: &mut Vec<String>| {
            if run.len() == 1 {
                dst.push(run[0].to_string());
            } else if run.len() >= 2 {
                for w in run.windows(2) {
                    dst.push(w.iter().collect());
                }
            }
            run.clear();
        };

        for ch in tok.chars() {
            if ch.is_ascii_alphanumeric() || ch == '_' {
                if !hangul_run.is_empty() {
                    units.push(strip_hangul_suffix(&std::mem::take(&mut hangul_run)));
                }
                flush_ideographs(&mut ideograph_run, &mut units);
                ascii_run.push(ch);
            } else if is_hangul_syllable(ch) {
                if !ascii_run.is_empty() {
                    let s = std::mem::take(&mut ascii_run);
                    if !is_english_stopword(&s) {
                        units.push(s);
                    }
                }
                flush_ideographs(&mut ideograph_run, &mut units);
                hangul_run.push(ch);
            } else if is_han_or_kana(ch) {
                if !ascii_run.is_empty() {
                    let s = std::mem::take(&mut ascii_run);
                    if !is_english_stopword(&s) {
                        units.push(s);
                    }
                }
                if !hangul_run.is_empty() {
                    units.push(strip_hangul_suffix(&std::mem::take(&mut hangul_run)));
                }
                ideograph_run.push(ch);
            } else {
                if !ascii_run.is_empty() {
                    let s = std::mem::take(&mut ascii_run);
                    if !is_english_stopword(&s) {
                        units.push(s);
                    }
                }
                if !hangul_run.is_empty() {
                    units.push(strip_hangul_suffix(&std::mem::take(&mut hangul_run)));
                }
                flush_ideographs(&mut ideograph_run, &mut units);
                units.push(ch.to_string());
            }
        }
        if !ascii_run.is_empty() && !is_english_stopword(&ascii_run) {
            units.push(ascii_run);
        }
        if !hangul_run.is_empty() {
            units.push(strip_hangul_suffix(&hangul_run));
        }
        flush_ideographs(&mut ideograph_run, &mut units);
    }
    units
}

pub(super) fn find_best_matching_sentence<'a>(
    source_text: &'a str,
    cand_units: &[String],
) -> &'a str {
    // Match against raw slices of `source_text` via line/sentence boundaries.
    let mut best_slice = source_text;
    let mut best_score = 0usize;

    for line in source_text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        // Split line on sentence punctuation to isolate individual statements.
        let mut start = 0usize;
        let bytes = trimmed.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() {
            // `i` is always a char boundary below `bytes.len()`, so this never ends the loop early.
            let Some(ch) = trimmed[i..].chars().next() else {
                break;
            };
            let next_i = i + ch.len_utf8();
            let boundary = matches!(ch, '。' | '！' | '？' | '!' | '?' | ';')
                || (ch == '.'
                    && (next_i == bytes.len()
                        || trimmed[next_i..]
                            .chars()
                            .next()
                            .is_some_and(char::is_whitespace)));
            if boundary {
                let seg = trimmed[start..next_i].trim();
                let score = sentence_overlap_score(seg, cand_units);
                if score > best_score {
                    best_score = score;
                    best_slice = seg;
                }
                start = next_i;
            }
            i = next_i;
        }
        if start < bytes.len() {
            let seg = trimmed[start..].trim();
            let score = sentence_overlap_score(seg, cand_units);
            if score > best_score {
                best_score = score;
                best_slice = seg;
            }
        }
    }
    best_slice
}

pub(super) fn sentence_overlap_score(sentence: &str, cand_units: &[String]) -> usize {
    if sentence.is_empty() {
        return 0;
    }
    let lower: String = sentence.nfc().collect::<String>().to_lowercase();
    cand_units
        .iter()
        .filter(|u| lower.contains(u.as_str()))
        .count()
}

pub(super) fn is_english_stopword(tok: &str) -> bool {
    matches!(
        tok,
        "a" | "an"
            | "the"
            | "to"
            | "of"
            | "in"
            | "on"
            | "at"
            | "by"
            | "for"
            | "from"
            | "with"
            | "as"
            | "is"
            | "are"
            | "was"
            | "were"
            | "be"
            | "been"
            | "being"
            | "it"
            | "its"
            | "this"
            | "that"
            | "these"
            | "those"
            | "i"
            | "we"
            | "our"
            | "us"
            | "my"
            | "you"
            | "your"
            | "and"
            | "or"
            | "but"
            | "if"
            | "then"
            | "so"
            | "than"
            | "into"
            | "over"
            | "about"
            | "please"
    )
}

pub(super) fn is_word_char(c: char) -> bool {
    c == '_'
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

#[inline]
pub(super) fn is_hangul_syllable(c: char) -> bool {
    (0xAC00..=0xD7A3).contains(&(c as u32))
}

#[inline]
pub(super) fn is_han_or_kana(c: char) -> bool {
    let cp = c as u32;
    (0x3040..=0x30FF).contains(&cp)
        || (0x4E00..=0x9FFF).contains(&cp)
        || (0x3400..=0x4DBF).contains(&cp)
}

#[inline]
pub(super) fn is_cjk_char(c: char) -> bool {
    is_hangul_syllable(c) || is_han_or_kana(c)
}

pub(super) fn sanitize_comment_token(raw: &str) -> String {
    let mut out: String = raw
        .trim()
        .chars()
        .filter(|c| !c.is_control() && !c.is_whitespace() && !matches!(c, '<' | '>'))
        .collect();
    while out.contains("--") {
        out = out.replace("--", "-");
    }
    out
}
