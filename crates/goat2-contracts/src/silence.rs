//! Canonical silent-reply and no-reply placeholder grammar shared between
//! `goat2-thread-store` (`fold::silence`) and `goat2-client-core`
//! (`mobile_ui_contracts::feed_rules`).
//!
//! Parity-Pair: `packages/goat2-client/src/botNotifyDedup.ts`

/// Upper bound on UTF-8 bytes held while an incomplete streaming prefix could still become a
/// bot no-reply placeholder (`NO_REPLY`, `No response.`, `(응답 없음)`, etc.). Complete
/// placeholders (including `[SILENT] <reason>`) remain held past this limit.
pub const BOT_NO_REPLY_HOLD_MAX_BYTES: usize = 64;

/// Heartbeat silence token matched case-insensitively on bot replies.
pub const HEARTBEAT: &str = "HEARTBEAT_OK";

/// Prefix for `[SILENT]` replies (optionally followed by whitespace and a reason).
pub const SILENT_PREFIX: &str = "[SILENT]";

/// Exact silent markers matched ASCII case-insensitively.
pub const EXACT_SILENT_MARKERS: [&str; 4] =
    ["nothing_to_do", "[NOTHING_TO_DO]", "NO_REPORT", "NO_REPLY"];

/// Whole replies a model writes when it means to say nothing at all, matched after wrapping in
/// [NO_REPLY_WRAPPING] is dropped, `_`/`-` read as spaces, case ignored.
pub const NO_REPLY_PHRASES: [&str; 8] = [
    "no response",
    "no reply",
    "no final message",
    "no further response",
    "no response needed",
    "no reply needed",
    "응답 없음",
    "답변 없음",
];

/// Characters that may wrap a placeholder phrase: brackets, emphasis, quotes and closing
/// punctuation (code is [unwrap_whole_code_marker]'s).
pub const NO_REPLY_WRAPPING: &[char] = &[
    '(', ')', '[', ']', '<', '>', '*', '_', '`', '~', '"', '\'', '.', '!', '…', '-', '—', '–', '。',
];

/// Quotes and emphasis that may wrap a silent marker (`"[SILENT]"`, `**NO_REPLY**`), and closing
/// punctuation after one (`NO_REPLY.`). Brackets stay (`[SILENT]` keeps its own).
pub const MARKER_QUOTES: &[char] = &['"', '\'', '*', '~', '_', '>', '`', '“', '”', '‘', '’'];

/// Closing punctuation allowed immediately after a silent marker (`NO_REPLY.`).
pub const MARKER_CLOSING: &[char] = &['.', '!', '。', '…'];

/// The longest text (in characters) [unquote_marker] looks at: a quoted marker is short.
pub const QUOTED_MARKER_MAX_CHARS: usize = 128;

/// Whether `part` is an ASCII case-insensitive prefix of `word`.
pub fn prefix_of(word: &str, part: &str) -> bool {
    word.len() >= part.len()
        && word
            .get(..part.len())
            .is_some_and(|w| w.eq_ignore_ascii_case(part))
}

/// Whole-reply match on trimmed raw text for silent markers without the leaked-echo rule.
pub fn is_silent_marker_text(text: &str) -> bool {
    let trimmed = text.trim();
    if EXACT_SILENT_MARKERS
        .iter()
        .any(|marker| trimmed.eq_ignore_ascii_case(marker))
    {
        return true;
    }
    trimmed
        .strip_prefix(SILENT_PREFIX)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
}

/// A silent marker alone, without a reason: what a quoted or punctuated marker must be
/// (`"[SILENT]"`, `NO_REPLY.`), so a list item `* [SILENT] Build failed.` stays an answer.
pub fn is_exact_silent_marker(text: &str) -> bool {
    text == SILENT_PREFIX
        || text.eq_ignore_ascii_case(HEARTBEAT)
        || EXACT_SILENT_MARKERS
            .iter()
            .any(|marker| text.eq_ignore_ascii_case(marker))
}

/// The inside of one pair of inline backticks (`` `NO_REPLY` ``) or of one fenced code block that
/// is the whole text (its first closing fence ends the text); `trimmed` itself otherwise.
/// Client twin: `@goat2/client` `unwrapWholeCodeMarker`.
pub fn unwrap_whole_code_marker(trimmed: &str) -> &str {
    if trimmed.len() >= 6 && (trimmed.starts_with("```") || trimmed.starts_with("~~~")) {
        let Some(&ch) = trimmed.as_bytes().first() else {
            return trimmed;
        };
        let open = trimmed.bytes().take_while(|c| *c == ch).count();
        let Some(nl) = trimmed
            .get(open..)
            .and_then(|s| s.find('\n'))
            .map(|i| i + open)
        else {
            return trimmed;
        };
        let info = trimmed.get(open..nl).unwrap_or("").trim();
        if !info.is_empty() && info.contains(|c: char| c.is_whitespace() || c == '`') {
            return trimmed;
        }
        let mut pos = nl + 1;
        while pos < trimmed.len() {
            let line_end = trimmed
                .get(pos..)
                .and_then(|s| s.find('\n'))
                .map_or(trimmed.len(), |i| i + pos);
            let line = trimmed.get(pos..line_end).unwrap_or("").trim();
            let close = line.bytes().take_while(|c| *c == ch).count();
            if close >= open && close == line.len() {
                let trailing = trimmed.get(line_end + 1..).unwrap_or("").trim();
                if !trailing.is_empty() {
                    return trimmed;
                }
                return trimmed.get(nl + 1..pos).unwrap_or("").trim();
            }
            pos = line_end + 1;
        }
        return trimmed;
    }
    if trimmed.len() >= 2
        && trimmed.starts_with('`')
        && trimmed.ends_with('`')
        && !trimmed.starts_with("``")
    {
        let inner = trimmed.get(1..trimmed.len() - 1).unwrap_or("");
        if !inner.contains(['`', '\n']) {
            return inner.trim();
        }
    }
    trimmed
}

/// `text` without quotes or emphasis around it and closing punctuation after it (short texts only).
pub fn unquote_marker(text: &str) -> &str {
    if text.chars().nth(QUOTED_MARKER_MAX_CHARS).is_some() {
        return text;
    }
    let quoted = |c: char| c.is_whitespace() || MARKER_QUOTES.contains(&c);
    text.trim_matches(quoted)
        .trim_end_matches(|c: char| c.is_whitespace() || MARKER_CLOSING.contains(&c))
        .trim_matches(quoted)
}

/// Normalizes a candidate no-reply phrase body by turning `_`/`-` into spaces, lowercasing,
/// and collapsing whitespace.
pub fn normalize_no_reply_core(text: &str) -> String {
    text.replace(['_', '-'], " ")
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whether `text` is a whole silent/no-reply placeholder without the leaked-echo rule.
pub fn is_whole_placeholder(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return false;
    }
    let inner = unwrap_whole_code_marker(trimmed);
    if inner.is_empty() {
        return false;
    }
    if is_silent_marker_text(inner) {
        return true;
    }
    let unquoted = unquote_marker(inner);
    if unquoted.len() != inner.len() && is_exact_silent_marker(unquoted) {
        return true;
    }
    let bare = inner.trim_matches(|c: char| c.is_whitespace() || NO_REPLY_WRAPPING.contains(&c));
    // Markdown can be nested under a list or parentheses. Keep plain "(NO_REPORT)" literal.
    bare.eq_ignore_ascii_case(HEARTBEAT)
        || (inner.contains(['`', '~', '*']) && is_exact_silent_marker(bare))
        || NO_REPLY_PHRASES.contains(&normalize_no_reply_core(bare).as_str())
}

/// Whether a prefix could still become a valid silent reply once more characters arrive.
pub fn could_be_silent_prefix(buf: &str) -> bool {
    let trimmed = buf.trim_start();
    if trimmed.is_empty() {
        return true;
    }
    if trimmed.len() <= SILENT_PREFIX.len() {
        if SILENT_PREFIX
            .get(..trimmed.len())
            .is_some_and(|prefix| trimmed == prefix)
        {
            return true;
        }
    } else if trimmed
        .strip_prefix(SILENT_PREFIX)
        .is_some_and(|rest| rest.starts_with(char::is_whitespace))
    {
        return true;
    }
    EXACT_SILENT_MARKERS.iter().any(|marker| {
        if trimmed.len() <= marker.len() {
            marker
                .get(..trimmed.len())
                .is_some_and(|prefix| trimmed.eq_ignore_ascii_case(prefix))
        } else {
            trimmed.trim_end().eq_ignore_ascii_case(marker)
        }
    })
}

fn is_no_reply_non_sep_wrapping(c: char) -> bool {
    NO_REPLY_WRAPPING.contains(&c) && c != '_' && c != '-'
}

/// Whether a prefix could still become a wrapped no-reply phrase or silent marker.
pub fn could_be_no_reply_phrase_prefix(buf: &str) -> bool {
    let rest =
        buf.trim_start_matches(|c: char| c.is_whitespace() || NO_REPLY_WRAPPING.contains(&c));
    if rest.is_empty() {
        return true;
    }
    if let Some(split_idx) = rest.find(is_no_reply_non_sep_wrapping) {
        let (body, tail) = rest.split_at(split_idx);
        if !tail
            .chars()
            .all(|c| c.is_whitespace() || NO_REPLY_WRAPPING.contains(&c))
        {
            return false;
        }
        let core = normalize_no_reply_core(body);
        return NO_REPLY_PHRASES.contains(&core.as_str());
    }
    if prefix_of(HEARTBEAT, rest) || could_be_silent_prefix(rest) {
        return true;
    }
    let core_trimmed = normalize_no_reply_core(rest);
    if NO_REPLY_PHRASES.contains(&core_trimmed.as_str()) {
        return true;
    }
    let trailing_sep = rest
        .chars()
        .next_back()
        .is_some_and(|c| c.is_whitespace() || c == '_' || c == '-');
    let normalized = if trailing_sep {
        format!("{core_trimmed} ")
    } else {
        core_trimmed
    };
    NO_REPLY_PHRASES
        .iter()
        .any(|phrase| phrase.starts_with(&normalized))
}

/// Whether a streamed reply that opens with backticks or a code fence may still become a whole
/// wrapped placeholder (`` `NO ``, `````text\nNO_REP``, `````\nNO_REPLY\n````).
/// Client twin: `@goat2/client` `couldBeCodeWrappedNoReplyPrefix`.
pub fn could_be_code_wrapped_prefix(text: &str) -> bool {
    let trimmed = text.trim_start();
    if !trimmed.starts_with('`') && !trimmed.starts_with('~') {
        return false;
    }
    if trimmed.starts_with('`') && !trimmed.starts_with("``") {
        let rest = trimmed.get(1..).unwrap_or("");
        if let Some(close) = rest.find('`') {
            if !rest.get(close + 1..).unwrap_or("").trim().is_empty() {
                return false;
            }
            return is_whole_placeholder(rest.get(..close).unwrap_or(""));
        }
        if rest.contains('\n') {
            return false;
        }
        return could_be_silent_prefix(rest) || could_be_no_reply_phrase_prefix(rest);
    }
    let Some(&ch) = trimmed.as_bytes().first() else {
        return false;
    };
    let open = trimmed.bytes().take_while(|c| *c == ch).count();
    if open < 3 {
        return open == trimmed.len();
    }
    let odd_info = |info: &str| info.contains(|c: char| c.is_whitespace() || c == '`');
    let Some(nl) = trimmed
        .get(open..)
        .and_then(|s| s.find('\n'))
        .map(|i| i + open)
    else {
        let info = trimmed.get(open..).unwrap_or("").trim();
        return info.is_empty() || (!odd_info(info) && info.len() <= 16);
    };
    let info = trimmed.get(open..nl).unwrap_or("").trim();
    if !info.is_empty() && odd_info(info) {
        return false;
    }
    let body = trimmed.get(nl + 1..).unwrap_or("").trim_start();
    if body.is_empty() {
        return true;
    }
    let Some(inner_nl) = body.find('\n') else {
        return could_be_silent_prefix(body) || could_be_no_reply_phrase_prefix(body);
    };
    // Inside code a directive is text a person asked to see.
    if !is_whole_placeholder(body.get(..inner_nl).unwrap_or("")) {
        return false;
    }
    let after = body.get(inner_nl + 1..).unwrap_or("").trim();
    after.is_empty() || after.bytes().all(|c| c == ch)
}

/// Whether a streamed reply that opens with quotes or emphasis may still become a quoted silent
/// marker (`"[SIL`, `**NO_REP`). Client twin: `@goat2/client` `couldBeQuotedMarkerPrefix`.
pub fn could_be_quoted_marker_prefix(text: &str) -> bool {
    let trimmed = text.trim_start();
    if !trimmed.starts_with(MARKER_QUOTES) {
        return false;
    }
    let inner = trimmed
        .trim_start_matches(|c: char| c.is_whitespace() || MARKER_QUOTES.contains(&c))
        .trim_end_matches(|c: char| {
            c.is_whitespace() || MARKER_QUOTES.contains(&c) || MARKER_CLOSING.contains(&c)
        });
    // Only an exact marker may be quoted: `[SILENT]` with a reason after it is not held.
    inner.is_empty()
        || ((could_be_silent_prefix(inner) || prefix_of(HEARTBEAT, inner))
            && inner.strip_prefix(SILENT_PREFIX).is_none_or(str::is_empty))
}

/// Checks whether a short incomplete streaming prefix (<= [BOT_NO_REPLY_HOLD_MAX_BYTES] UTF-8 bytes)
/// could still complete as a silent marker, no-reply phrase, code-wrapped marker, or quoted marker.
pub fn could_be_placeholder_short_prefix(text: &str) -> bool {
    if text.len() > BOT_NO_REPLY_HOLD_MAX_BYTES {
        return false;
    }
    could_be_silent_prefix(text)
        || could_be_no_reply_phrase_prefix(text)
        || could_be_code_wrapped_prefix(text)
        || could_be_quoted_marker_prefix(text)
}
