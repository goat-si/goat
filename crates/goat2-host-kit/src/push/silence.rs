//! Silent reply markers, triage decision parsing, and stream-hold helper for scheduled/bot runs.
//!
//! Whole-reply grammar:
//! - `is_silent_reply(text)` matches ONLY raw trimmed whole replies:
//!   - exact (ASCII case-insensitive): `nothing_to_do`, `[NOTHING_TO_DO]`, `NO_REPORT`, `NO_REPLY`
//!   - prefix `[SILENT]` followed by EOF or whitespace (marker plus optional reason is silent)
//!   - an exact marker alone on the first line, followed only by a leaked turn echo
//!     ([starts_with_turn_echo]): the model kept writing the next prompt after its marker
//!   - markers quoted inside code blocks or embedded in ordinary prose are never matched.
//! - `is_no_reply_placeholder(text)` (bot replies) is wider: a marker or placeholder phrase may be
//!   wrapped in backticks, a code fence, quotes, emphasis or closing punctuation, and a marker line
//!   followed by a leaked turn echo is silent as a whole.
//! - `strip_leaked_turn_echo(text)` cuts a leaked turn echo (a role line such as `user` followed
//!   by a prompt-template tag such as `<USER_REQUEST>`, or such a tag opening a line) off the
//!   end of a real answer.
//! - `parse_triage_decision(text)` (for `ImportantUpdates` policy) detects standalone
//!   `<decision>NOTIFY</decision>` or `<decision>DONT_NOTIFY</decision>` outside fenced/inline
//!   code blocks, only when it is the entire reply or a standalone final non-empty line.

const SILENT_PREFIX: &str = "[SILENT]";
const EXACT_SILENT_MARKERS: [&str; 4] =
    ["nothing_to_do", "[NOTHING_TO_DO]", "NO_REPORT", "NO_REPLY"];
/// Upper bound on bytes held while checking whether a streamed reply starts with a silent marker.
pub const STREAM_HOLD_MAX_BYTES: usize = 32;
/// Upper bound on UTF-8 bytes held while an incomplete prefix could still become a bot no-reply
/// placeholder (`NO_REPLY`, `No response.`, `(응답 없음)`, etc.). Complete placeholders (including
/// `[SILENT] <reason>`) remain held past this limit.
pub const BOT_NO_REPLY_HOLD_MAX_BYTES: usize = 64;

/// Parsed explicit triage decision for `ImportantUpdates` runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TriageDecision {
    Notify,
    DontNotify,
}

/// Whether `text` is a silent marker reply (whole-reply match on trimmed raw text).
pub fn is_silent_reply(text: &str) -> bool {
    if is_silent_marker_text(text) {
        return true;
    }
    // An exact marker line, then the next prompt the model echoed: nothing of it is a reply.
    first_line_and_rest(text)
        .is_some_and(|(first, rest)| is_silent_marker_text(first) && starts_with_turn_echo(rest))
}

/// [is_silent_reply] without the leaked-echo rule.
fn is_silent_marker_text(text: &str) -> bool {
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

/// The first non-empty line of `text` (trimmed) and everything after it, when a line break
/// follows that line.
fn first_line_and_rest(text: &str) -> Option<(&str, &str)> {
    let text = text.trim_start();
    let (first, rest) = text.split_once('\n')?;
    Some((first.trim(), rest))
}

/// The longest first unit (in UTF-16 units, as `@goat2/client` counts) a placeholder may be
/// before a leaked turn echo.
const FIRST_UNIT_MAX_UTF16: usize = 256;

/// The opening placeholder of a bot reply and everything after it: its first non-empty line, or a
/// whole fenced block that opens it (through its first closing fence line), when a line break
/// follows. None when that unit is longer than [FIRST_UNIT_MAX_UTF16] or nothing follows it.
/// Client twin: `@goat2/client` `firstUnitAndRest`.
fn first_unit_and_rest(text: &str) -> Option<(&str, &str)> {
    let body = text.trim_start();
    let head_end = body
        .char_indices()
        .scan(0usize, |units, (i, c)| {
            *units += c.len_utf16();
            Some((i + c.len_utf8(), *units))
        })
        .take_while(|(_, units)| *units <= FIRST_UNIT_MAX_UTF16 + 1)
        .last()
        .map_or(0, |(end, _)| end);
    let head = &body[..head_end];
    let unit_end = match fence_of(head) {
        Some((ch, open)) => {
            let mut pos = head.find('\n')? + 1;
            loop {
                let line_end = pos + head[pos..].find('\n')?;
                let line = head[pos..line_end].trim();
                let close = line.chars().take_while(|c| *c == ch).count();
                if close >= open && close == line.chars().count() {
                    break line_end;
                }
                pos = line_end + 1;
            }
        }
        None => head.find('\n')?,
    };
    if body[..unit_end].encode_utf16().count() > FIRST_UNIT_MAX_UTF16 {
        return None;
    }
    Some((body[..unit_end].trim(), &body[unit_end + 1..]))
}

/// Role lines a model writes when it goes on with the transcript after its own turn (Gemini-style
/// `user` / `model`, chat-style `assistant` / `system`), alone on a line, an optional colon after.
const TURN_ECHO_ROLES: [&str; 6] = ["user", "assistant", "system", "model", "human", "developer"];

/// Tags provider prompt templates wrap a turn in (Antigravity's `<USER_REQUEST>` and
/// `<ADDITIONAL_METADATA>`, and the common harness tags of other agents), matched case-insensitive.
const TURN_ECHO_TAGS: [&str; 12] = [
    "user_request",
    "additional_metadata",
    "user_query",
    "user_input",
    "user_message",
    "user_instructions",
    "system-reminder",
    "system_reminder",
    "environment_context",
    "remote_reports",
    "conversation_summary",
    "user_prompt",
];

/// The opening of a system message GOAT wakes a bot with (`[GOAT watchdog: ...]`,
/// `[GOAT work queue]`, `[GOAT runtime note: ...]`).
const GOAT_WAKE_PREFIX: &str = "[GOAT ";

fn is_turn_echo_role_line(line: &str) -> bool {
    let line = line.trim();
    let line = line.strip_suffix(':').unwrap_or(line).trim_end();
    TURN_ECHO_ROLES
        .iter()
        .any(|role| line.eq_ignore_ascii_case(role))
}

/// Whether `line` opens (or closes) one of [TURN_ECHO_TAGS]: `<USER_REQUEST>`, `</USER_REQUEST>`,
/// `<user_query id="1">`.
fn is_turn_echo_tag_line(line: &str) -> bool {
    let Some(rest) = line.trim_start().strip_prefix('<') else {
        return false;
    };
    let rest = rest.strip_prefix('/').unwrap_or(rest);
    let end = rest
        .find(|c: char| c == '>' || c.is_whitespace())
        .unwrap_or(rest.len());
    if end == rest.len() {
        return false;
    }
    let name = &rest[..end];
    TURN_ECHO_TAGS
        .iter()
        .any(|tag| name.eq_ignore_ascii_case(tag))
}

fn is_goat_wake_line(line: &str) -> bool {
    line.trim_start().starts_with(GOAT_WAKE_PREFIX)
}

/// How far what follows a no-reply marker line is a leaked turn echo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TurnEcho {
    No,
    /// Nothing decides it yet: blank lines, a role line alone, or a line that may still become a
    /// template tag or a GOAT wake.
    Possible,
    Confirmed,
}

fn prefix_of(word: &str, part: &str) -> bool {
    word.len() >= part.len()
        && word
            .get(..part.len())
            .is_some_and(|w| w.eq_ignore_ascii_case(part))
}

/// Whether an unfinished line may still become a template tag or a GOAT wake line, or (unless a
/// role line came already) a role line.
fn may_start_echo_line(partial: &str, after_role: bool) -> bool {
    if partial.len() > BOT_NO_REPLY_HOLD_MAX_BYTES {
        return false;
    }
    let p = partial.trim();
    if p.is_empty() {
        return true;
    }
    let role = p.strip_suffix(':').unwrap_or(p).trim_end();
    (!after_role && TURN_ECHO_ROLES.iter().any(|r| prefix_of(r, role)))
        || p.strip_prefix('<').is_some_and(|rest| {
            let name = rest.strip_prefix('/').unwrap_or(rest);
            TURN_ECHO_TAGS.iter().any(|t| prefix_of(t, name))
        })
        || GOAT_WAKE_PREFIX.starts_with(p)
}

/// Classifies `rest`, what follows a no-reply marker line: a leaked turn echo is a template tag
/// or a GOAT wake opening its first non-empty line, or a role line whose next non-empty line is
/// one. A role line alone is not enough (`No response.\nUser:\nPlease retry` is an answer).
fn classify_turn_echo(rest: &str) -> TurnEcho {
    let mut after_role = false;
    for raw in rest.split_inclusive('\n') {
        let complete = raw.ends_with('\n');
        let line = raw.trim();
        if line.is_empty() {
            if complete {
                continue;
            }
            return TurnEcho::Possible;
        }
        if is_turn_echo_tag_line(line) || is_goat_wake_line(line) {
            return TurnEcho::Confirmed;
        }
        if !complete {
            return if may_start_echo_line(raw, after_role) {
                TurnEcho::Possible
            } else {
                TurnEcho::No
            };
        }
        if !after_role && is_turn_echo_role_line(line) {
            after_role = true;
            continue;
        }
        return TurnEcho::No;
    }
    TurnEcho::Possible
}

/// Whether `rest` (what follows a no-reply marker line) is a leaked turn echo
/// ([classify_turn_echo]): after a marker that says "no reply", none of it is an answer.
pub fn starts_with_turn_echo(rest: &str) -> bool {
    classify_turn_echo(rest) == TurnEcho::Confirmed
}

/// A code fence line: its character and how many open it (three or more backticks or tildes).
fn fence_of(line: &str) -> Option<(char, usize)> {
    let c = line.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let n = line.chars().take_while(|x| *x == c).count();
    (n >= 3).then_some((c, n))
}

/// Follows code fences line by line (CommonMark: a fence closes with the same character, at
/// least as many of it, and nothing after). Returns whether `line` (trimmed) is fence or code.
fn fenced(fence: &mut Option<(char, usize)>, line: &str) -> bool {
    match (*fence, fence_of(line)) {
        (Some((c, n)), Some((lc, ln)))
            if lc == c && ln >= n && line[ln * c.len_utf8()..].trim().is_empty() =>
        {
            *fence = None;
            true
        }
        (Some(_), _) => true,
        (None, Some(open)) => {
            *fence = Some(open);
            true
        }
        (None, None) => false,
    }
}

/// Antigravity's own turn envelope opening a line: cut even without a role line before it.
fn is_envelope_open_line(line: &str) -> bool {
    line.starts_with("<USER_REQUEST>") || line.starts_with("<ADDITIONAL_METADATA>")
}

/// Byte offset of the line where a leaked turn echo starts in `text`, outside fenced code: a role
/// line ([TURN_ECHO_ROLES]) whose next non-empty line is a prompt-template tag or a GOAT system
/// wake, or Antigravity's `<USER_REQUEST>` / `<ADDITIONAL_METADATA>` opening a line. Strict, so a
/// real answer that only mentions a role or a tag keeps every word.
pub fn leaked_turn_echo_start(text: &str) -> Option<usize> {
    let mut fence: Option<(char, usize)> = None;
    let mut offset = 0;
    let mut role_line_at: Option<usize> = None;
    for line in text.split_inclusive('\n') {
        let at = offset;
        offset += line.len();
        let trimmed = line.trim();
        if fenced(&mut fence, trimmed) {
            role_line_at = None;
            continue;
        }
        if trimmed.is_empty() {
            continue;
        }
        if let Some(role_at) = role_line_at
            && (is_turn_echo_tag_line(trimmed) || is_goat_wake_line(trimmed))
        {
            return Some(role_at);
        }
        if is_envelope_open_line(trimmed) {
            return Some(at);
        }
        role_line_at = is_turn_echo_role_line(trimmed).then_some(at);
    }
    None
}

/// `text` without a leaked turn echo ([leaked_turn_echo_start]) and the blank space before it.
/// An answer the model wrote before the echo is kept whole; text with no echo is unchanged.
pub fn strip_leaked_turn_echo(text: &str) -> &str {
    match leaked_turn_echo_start(text) {
        Some(at) => text[..at].trim_end(),
        None => text,
    }
}

/// Whole replies a model writes when it means to say nothing at all (Codex models told to "end
/// your turn silently with NO final message" write one instead of nothing), matched after the
/// wrapping in [NO_REPLY_WRAPPING] is dropped, `_`/`-` read as spaces, case ignored.
const NO_REPLY_PHRASES: [&str; 8] = [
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
const NO_REPLY_WRAPPING: &[char] = &[
    '(', ')', '[', ']', '<', '>', '*', '_', '"', '\'', '.', '!', '…', '-', '—', '–', '。',
];

/// Quotes and emphasis that may wrap a silent marker (`"[SILENT]"`, `**NO_REPLY**`), and closing
/// punctuation after one (`NO_REPLY.`). Brackets stay (`[SILENT]` keeps its own).
const MARKER_QUOTES: &[char] = &['"', '\'', '*', '“', '”', '‘', '’'];
const MARKER_CLOSING: &[char] = &['.', '!', '。', '…'];
/// The longest text (in characters) [unquote_marker] looks at: a quoted marker is short.
const QUOTED_MARKER_MAX_CHARS: usize = 128;

/// The inside of one pair of inline backticks (`` `NO_REPLY` ``) or of one fenced code block that
/// is the whole text (its first closing fence ends the text); `trimmed` itself otherwise.
/// Client twin: `@goat2/client` `unwrapWholeCodeMarker`.
fn unwrap_whole_code_marker(trimmed: &str) -> &str {
    if trimmed.len() >= 6 && (trimmed.starts_with("```") || trimmed.starts_with("~~~")) {
        let ch = trimmed.as_bytes()[0];
        let open = trimmed.bytes().take_while(|c| *c == ch).count();
        let Some(nl) = trimmed[open..].find('\n').map(|i| i + open) else {
            return trimmed;
        };
        let info = trimmed[open..nl].trim();
        if !info.is_empty() && info.contains(|c: char| c.is_whitespace() || c == '`') {
            return trimmed;
        }
        let mut pos = nl + 1;
        while pos < trimmed.len() {
            let line_end = trimmed[pos..].find('\n').map_or(trimmed.len(), |i| i + pos);
            let line = trimmed[pos..line_end].trim();
            let close = line.bytes().take_while(|c| *c == ch).count();
            if close >= open && close == line.len() {
                let trailing = trimmed.get(line_end + 1..).unwrap_or("").trim();
                if !trailing.is_empty() {
                    return trimmed;
                }
                return trimmed[nl + 1..pos].trim();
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
        let inner = &trimmed[1..trimmed.len() - 1];
        if !inner.contains(['`', '\n']) {
            return inner.trim();
        }
    }
    trimmed
}

/// `text` without quotes or emphasis around it and closing punctuation after it (short texts only).
fn unquote_marker(text: &str) -> &str {
    if text.chars().nth(QUOTED_MARKER_MAX_CHARS).is_some() {
        return text;
    }
    let quoted = |c: char| c.is_whitespace() || MARKER_QUOTES.contains(&c);
    text.trim_matches(quoted)
        .trim_end_matches(|c: char| c.is_whitespace() || MARKER_CLOSING.contains(&c))
        .trim_matches(quoted)
}

/// Whether a bot's whole final message says nothing for the person: a silent marker
/// ([is_silent_reply]'s markers) or a placeholder such as "No response." or "(no reply)". Such a
/// message is never sent as the bot's reply. Only the whole reply matches: "No response from the
/// server yet." is an answer.
///
/// A marker may be wrapped (`` `NO_REPLY` ``, a whole fenced block, `"[SILENT]"`, `NO_REPLY.`), and
/// a message whose first line is a placeholder followed by a leaked turn echo
/// ([starts_with_turn_echo]: `user` then `<USER_REQUEST>...`, or a `[GOAT watchdog: ...]` wake) is
/// silent as a whole: the model ended its turn and then wrote out the next prompt.
/// Client twin: `@goat2/client` `isBotNoReplyPlaceholder`; both run the shared vectors in
/// `packages/goat2-client/src/botNotifyDedup.parity.json`.
pub fn is_no_reply_placeholder(text: &str) -> bool {
    is_whole_placeholder(text)
        || first_unit_and_rest(text)
            .is_some_and(|(first, rest)| is_whole_placeholder(first) && starts_with_turn_echo(rest))
}

/// A silent marker alone, without a reason: what a quoted or punctuated marker must be
/// (`"[SILENT]"`, `NO_REPLY.`), so a list item `* [SILENT] Build failed.` stays an answer.
fn is_exact_silent_marker(text: &str) -> bool {
    text == SILENT_PREFIX
        || EXACT_SILENT_MARKERS
            .iter()
            .any(|marker| text.eq_ignore_ascii_case(marker))
}

/// [is_no_reply_placeholder] without the leaked-echo rule.
fn is_whole_placeholder(text: &str) -> bool {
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
    let core = normalize_no_reply_core(
        inner.trim_matches(|c: char| c.is_whitespace() || NO_REPLY_WRAPPING.contains(&c)),
    );
    NO_REPLY_PHRASES.contains(&core.as_str())
}

/// Parses a standalone `<decision>NOTIFY</decision>` or `<decision>DONT_NOTIFY</decision>` element
/// outside fenced markdown code blocks (` ``` ` / `~~~`) and inline backticks, matching only when
/// it is the final non-empty line outside code blocks.
pub fn parse_triage_decision(text: &str) -> Option<TriageDecision> {
    let mut in_fence: Option<char> = None;
    let mut last_non_empty: Option<&str> = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(fence) = in_fence {
            if trimmed.starts_with(if fence == '`' { "```" } else { "~~~" }) {
                in_fence = None;
            }
            continue;
        }
        if trimmed.starts_with("```") {
            in_fence = Some('`');
            continue;
        }
        if trimmed.starts_with("~~~") {
            in_fence = Some('~');
            continue;
        }
        if !trimmed.is_empty() {
            last_non_empty = Some(trimmed);
        }
    }
    let last = last_non_empty?;
    if last.eq_ignore_ascii_case("<decision>DONT_NOTIFY</decision>") {
        Some(TriageDecision::DontNotify)
    } else if last.eq_ignore_ascii_case("<decision>NOTIFY</decision>") {
        Some(TriageDecision::Notify)
    } else {
        None
    }
}

/// Whether a prefix could still become a valid silent reply once more characters arrive.
fn could_be_silent_prefix(buf: &str) -> bool {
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
            let trimmed_all = trimmed.trim_end();
            trimmed_all.eq_ignore_ascii_case(marker)
        }
    })
}

/// Whether `buf` starts with `[SILENT]` followed by whitespace (confirmed silent for any suffix).
fn starts_with_confirmed_silent(buf: &str) -> bool {
    buf.trim_start()
        .strip_prefix(SILENT_PREFIX)
        .is_some_and(|rest| rest.starts_with(char::is_whitespace))
}

fn is_no_reply_non_sep_wrapping(c: char) -> bool {
    NO_REPLY_WRAPPING.contains(&c) && c != '_' && c != '-'
}

fn normalize_no_reply_core(text: &str) -> String {
    text.replace(['_', '-'], " ")
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn could_be_no_reply_phrase_prefix(buf: &str) -> bool {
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

/// Whether a streaming bot reply prefix could still become a whole-reply no-reply placeholder
/// ([is_no_reply_placeholder]). Complete placeholders remain held regardless of length; strict
/// incomplete prefixes are bounded by [BOT_NO_REPLY_HOLD_MAX_BYTES].
/// Client twin: `@goat2/client` `couldBeBotNoReplyPlaceholderPrefix`.
pub fn could_be_no_reply_placeholder_prefix(buf: &str) -> bool {
    if is_no_reply_placeholder(buf) || could_be_marker_then_echo_prefix(buf) {
        return true;
    }
    if buf.len() > BOT_NO_REPLY_HOLD_MAX_BYTES {
        return false;
    }
    could_be_silent_prefix(buf)
        || could_be_no_reply_phrase_prefix(buf)
        || could_be_code_wrapped_prefix(buf)
        || could_be_quoted_marker_prefix(buf)
}

/// Whether a streamed reply that opens with backticks or a code fence may still become a whole
/// wrapped placeholder (`` `NO ``, `````text\nNO_REP``, `````\nNO_REPLY\n````).
/// Client twin: `@goat2/client` `couldBeCodeWrappedNoReplyPrefix`.
fn could_be_code_wrapped_prefix(text: &str) -> bool {
    let trimmed = text.trim_start();
    if !trimmed.starts_with('`') && !trimmed.starts_with('~') {
        return false;
    }
    if trimmed.starts_with('`') && !trimmed.starts_with("``") {
        let rest = &trimmed[1..];
        if let Some(close) = rest.find('`') {
            if !rest[close + 1..].trim().is_empty() {
                return false;
            }
            return is_no_reply_placeholder(&rest[..close]);
        }
        if rest.contains('\n') {
            return false;
        }
        return could_be_silent_prefix(rest) || could_be_no_reply_phrase_prefix(rest);
    }
    let ch = trimmed.as_bytes()[0];
    let open = trimmed.bytes().take_while(|c| *c == ch).count();
    if open < 3 {
        return open == trimmed.len();
    }
    let odd_info = |info: &str| info.contains(|c: char| c.is_whitespace() || c == '`');
    let Some(nl) = trimmed[open..].find('\n').map(|i| i + open) else {
        let info = trimmed[open..].trim();
        return info.is_empty() || (!odd_info(info) && info.len() <= 16);
    };
    let info = trimmed[open..nl].trim();
    if !info.is_empty() && odd_info(info) {
        return false;
    }
    let body = trimmed[nl + 1..].trim_start();
    if body.is_empty() {
        return true;
    }
    let Some(inner_nl) = body.find('\n') else {
        return could_be_silent_prefix(body) || could_be_no_reply_phrase_prefix(body);
    };
    if !is_no_reply_placeholder(&body[..inner_nl]) {
        return false;
    }
    let after = body[inner_nl + 1..].trim();
    after.is_empty() || after.bytes().all(|c| c == ch)
}

/// Whether a streamed reply that opens with quotes or emphasis may still become a quoted silent
/// marker (`"[SIL`, `**NO_REP`). Client twin: `@goat2/client` `couldBeQuotedMarkerPrefix`.
fn could_be_quoted_marker_prefix(text: &str) -> bool {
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
        || (could_be_silent_prefix(inner)
            && !inner
                .strip_prefix(SILENT_PREFIX)
                .is_some_and(|rest| !rest.is_empty()))
}

/// What follows a complete marker line at the start of a streamed reply ([classify_turn_echo]);
/// None when the reply does not start with one.
fn marker_then_echo(buf: &str) -> Option<TurnEcho> {
    let (first, rest) = first_unit_and_rest(buf)?;
    is_whole_placeholder(first).then(|| classify_turn_echo(rest))
}

/// Whether a streamed reply is a marker line followed by a leaked turn echo that is already sure:
/// all the rest of such a reply is held and dropped.
fn is_confirmed_marker_then_echo(buf: &str) -> bool {
    marker_then_echo(buf) == Some(TurnEcho::Confirmed)
}

/// Whether a streamed reply that starts with a complete marker line may still turn into a leaked
/// turn echo once more text arrives (`NO_REPLY\nus`, `NO_REPLY\nuser\n<USER_RE`, `NO_REPLY\n[GO`).
/// What is held after the marker is bounded by twice [BOT_NO_REPLY_HOLD_MAX_BYTES].
fn could_be_marker_then_echo_prefix(buf: &str) -> bool {
    match marker_then_echo(buf) {
        Some(TurnEcho::Confirmed) => true,
        Some(TurnEcho::Possible) => first_unit_and_rest(buf)
            .is_some_and(|(_, rest)| rest.len() <= 2 * BOT_NO_REPLY_HOLD_MAX_BYTES),
        _ => false,
    }
}

/// Holds the opening prefix of a streamed bot reply while it still matches any no-reply
/// placeholder prefix ([could_be_no_reply_placeholder_prefix]), releasing immediately on
/// divergence with zero data loss and suppressing confirmed placeholders on completion.
#[derive(Debug, Default)]
pub struct BotNoReplyStreamHold {
    buffer: String,
    passed_through: bool,
    confirmed_silent: bool,
}

impl BotNoReplyStreamHold {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_holding(&self) -> bool {
        !self.passed_through
    }

    pub fn push(&mut self, chunk: &str) -> StreamHoldAction {
        if self.passed_through {
            return StreamHoldAction::Emit(chunk.to_owned());
        }
        if self.confirmed_silent {
            return StreamHoldAction::Holding;
        }
        self.buffer.push_str(chunk);
        if starts_with_confirmed_silent(&self.buffer) || is_confirmed_marker_then_echo(&self.buffer)
        {
            self.confirmed_silent = true;
            self.buffer.clear();
            return StreamHoldAction::Holding;
        }
        if could_be_no_reply_placeholder_prefix(&self.buffer) {
            return StreamHoldAction::Holding;
        }
        self.passed_through = true;
        StreamHoldAction::Emit(std::mem::take(&mut self.buffer))
    }

    /// Finalizes the stream: returns `None` when the complete reply is a no-reply placeholder
    /// (suppressed), `Some("")` when already passed through, or `Some(remaining)` when a genuine
    /// short reply (e.g. `"No"`) must still be flushed.
    pub fn finish(mut self) -> Option<String> {
        if self.confirmed_silent {
            return None;
        }
        if self.passed_through {
            return Some(String::new());
        }
        if is_no_reply_placeholder(&self.buffer) {
            None
        } else {
            Some(std::mem::take(&mut self.buffer))
        }
    }
}

/// State of a [`SilenceMarkerStreamHold`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamHoldAction {
    /// Still holding buffered prefix; do not emit to chat yet.
    Holding,
    /// Prefix diverged from every silent marker; emit the buffered + new text immediately.
    Emit(String),
}

/// Holds the opening prefix of a streamed scheduled-run reply while it still matches a silent
/// marker, releasing immediately on any non-matching character and deciding on completion.
#[derive(Debug, Default)]
pub struct SilenceMarkerStreamHold {
    buffer: String,
    passed_through: bool,
}

impl SilenceMarkerStreamHold {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, chunk: &str) -> StreamHoldAction {
        if self.passed_through {
            return StreamHoldAction::Emit(chunk.to_owned());
        }
        self.buffer.push_str(chunk);
        if could_be_silent_prefix(&self.buffer)
            && (self.buffer.len() <= STREAM_HOLD_MAX_BYTES
                || self.buffer.trim_start().starts_with(SILENT_PREFIX))
        {
            return StreamHoldAction::Holding;
        }
        self.passed_through = true;
        StreamHoldAction::Emit(std::mem::take(&mut self.buffer))
    }

    /// Finalizes the stream: returns `None` when the complete reply is silent (suppressed),
    /// or `Some(remaining)` when buffered text must still be emitted.
    pub fn finish(mut self) -> Option<String> {
        if self.passed_through {
            return Some(String::new());
        }
        if is_silent_reply(&self.buffer) {
            None
        } else {
            Some(std::mem::take(&mut self.buffer))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silent_reply_matches_exact_markers_and_silent_prefix_only() {
        assert!(is_silent_reply("[SILENT]"));
        assert!(is_silent_reply("  [SILENT] no changes today  "));
        assert!(is_silent_reply("[SILENT]\nno changes"));
        assert!(is_silent_reply("nothing_to_do"));
        assert!(is_silent_reply("[NOTHING_TO_DO]"));
        assert!(is_silent_reply("NO_REPORT"));
        assert!(is_silent_reply("no_reply"));

        // Prose and code blocks quoting markers are NEVER suppressed.
        assert!(!is_silent_reply("```\nNO_REPLY\n```"));
        assert!(!is_silent_reply("`NO_REPORT`"));
        assert!(!is_silent_reply(
            "I checked and will not send NO_REPLY here."
        ));
        assert!(!is_silent_reply("Status: [SILENT]"));
        assert!(!is_silent_reply("[SILENT]ly done"));
    }

    #[test]
    fn triage_decision_ignores_code_blocks_and_matches_standalone_final_line() {
        assert_eq!(
            parse_triage_decision("<decision>DONT_NOTIFY</decision>"),
            Some(TriageDecision::DontNotify)
        );
        assert_eq!(
            parse_triage_decision("Summary line.\n<decision>NOTIFY</decision>\n"),
            Some(TriageDecision::Notify)
        );
        assert_eq!(
            parse_triage_decision("```xml\n<decision>DONT_NOTIFY</decision>\n```"),
            None
        );
        assert_eq!(
            parse_triage_decision("Mentioned `<decision>DONT_NOTIFY</decision>` in prose"),
            None
        );
    }

    #[test]
    fn stream_hold_suppresses_complete_silent_and_releases_on_divergence() {
        let mut hold = SilenceMarkerStreamHold::new();
        assert_eq!(hold.push("NO_"), StreamHoldAction::Holding);
        assert_eq!(hold.push("REPLY"), StreamHoldAction::Holding);
        assert_eq!(hold.finish(), None);

        let mut prose = SilenceMarkerStreamHold::new();
        assert_eq!(prose.push("NO_"), StreamHoldAction::Holding);
        assert_eq!(
            prose.push("actually real reply"),
            StreamHoldAction::Emit("NO_actually real reply".into())
        );
        assert_eq!(prose.push("!"), StreamHoldAction::Emit("!".into()));
        assert_eq!(prose.finish(), Some(String::new()));
    }

    #[test]
    fn no_reply_placeholders_match_whole_replies_only() {
        for placeholder in [
            "NO_REPLY",
            "No response.",
            "(no response)",
            "*No reply.*",
            "[no_response]",
            "No final message.",
            "  no-reply  ",
            "[SILENT]",
            "nothing_to_do",
            "(응답 없음)",
            // A marker alone in backticks or a code fence is no answer either (bug report
            // 2026-12-18: wrapped markers reached the bot chat).
            "```\nNO_REPLY\n```",
            "`NO_REPLY`",
        ] {
            assert!(is_no_reply_placeholder(placeholder), "{placeholder:?}");
        }
        for answer in [
            "",
            "No response from the staging server yet.",
            "No.",
            "None.",
            "I sent no reply because the thread was closed.",
            "```\nNO_REPLY\nand more\n```",
        ] {
            assert!(!is_no_reply_placeholder(answer), "{answer:?}");
        }
    }

    #[test]
    fn bot_no_reply_prefix_matches_shared_rust_ts_parity_vectors() {
        let long_silent = format!("[SILENT] {}", "x".repeat(120));
        let utf8_63 = format!("{}응", " ".repeat(60));
        let utf8_66 = format!("{}응", " ".repeat(63));
        let spaces_64 = " ".repeat(BOT_NO_REPLY_HOLD_MAX_BYTES);
        let spaces_65 = " ".repeat(BOT_NO_REPLY_HOLD_MAX_BYTES + 1);
        let cases: [(&str, bool); 66] = [
            ("", true),
            (" ", true),
            ("\n  \t", true),
            ("N", true),
            ("NO", true),
            ("NO_", true),
            ("NO_REP", true),
            ("NO_REPLY", true),
            ("  \nNO_REPLY  ", true),
            ("no_reply", true),
            ("no-reply", true),
            ("**NO_REPLY**", true),
            ("(NO_REPLY)", true),
            ("NO_REPLY.", true),
            ("No", true),
            ("No ", true),
            ("No_", true),
            ("No-", true),
            ("No response", true),
            ("No response.", true),
            ("(no response)", true),
            ("[no_response]", true),
            ("*No reply.*", true),
            ("No final message.", true),
            ("no further response", true),
            ("no reply needed", true),
            ("no response needed", true),
            ("No reply  ", true),
            ("응", true),
            ("응답", true),
            ("응답 ", true),
            ("(응답 없음)", true),
            ("답변 없음.", true),
            ("[", true),
            ("[SIL", true),
            ("[SILENT]", true),
            ("[SILENT] no changes today", true),
            (long_silent.as_str(), true),
            ("nothing_to", true),
            ("nothing_to_do", true),
            ("[NOTHING_TO_DO]", true),
            ("NO_REPORT", true),
            ("(", true),
            ("**", true),
            (utf8_63.as_str(), true),
            (utf8_66.as_str(), false),
            (spaces_64.as_str(), true),
            (spaces_65.as_str(), false),
            ("No.", false),
            ("No!", false),
            ("No. ", false),
            ("Noted", false),
            ("Now", false),
            ("NO_PROBLEM", false),
            ("NO_REPLY: actually here is the answer", false),
            ("NO_REPLY actually", false),
            ("No response. More", false),
            ("No response from the staging server yet.", false),
            // Wrapped markers are whole placeholders since 2026-12-18 (bot-host-noreply-harden).
            ("```\nNO_REPLY\n```", true),
            ("`NO_REPLY`", true),
            ("Status: [SILENT]", false),
            ("[SILENT]ly done", false),
            ("[silent]", false),
            ("(NO_REPORT)", false),
            ("응답이 왔어요", false),
            ("답변 드릴게요", false),
        ];
        for (input, expected) in cases {
            assert_eq!(
                could_be_no_reply_placeholder_prefix(input),
                expected,
                "parity mismatch for {input:?}"
            );
        }
    }

    #[test]
    fn bot_no_reply_stream_hold_handles_chunks_divergence_short_replies_and_long_silent() {
        let mut hold = BotNoReplyStreamHold::new();
        assert_eq!(hold.push("  \nNO"), StreamHoldAction::Holding);
        assert_eq!(hold.push("_REP"), StreamHoldAction::Holding);
        assert_eq!(hold.push("LY  "), StreamHoldAction::Holding);
        assert!(hold.is_holding());
        assert_eq!(hold.finish(), None);

        let mut diverged = BotNoReplyStreamHold::new();
        assert_eq!(diverged.push("NO_REPLY"), StreamHoldAction::Holding);
        assert_eq!(
            diverged.push(": actually"),
            StreamHoldAction::Emit("NO_REPLY: actually".into())
        );
        assert!(!diverged.is_holding());
        assert_eq!(diverged.push("!"), StreamHoldAction::Emit("!".into()));
        assert_eq!(diverged.finish(), Some(String::new()));

        let mut short_real = BotNoReplyStreamHold::new();
        assert_eq!(short_real.push("No"), StreamHoldAction::Holding);
        assert_eq!(short_real.finish(), Some("No".into()));

        let mut long_silent = BotNoReplyStreamHold::new();
        assert_eq!(long_silent.push("[SIL"), StreamHoldAction::Holding);
        assert_eq!(long_silent.push("ENT] "), StreamHoldAction::Holding);
        assert!(long_silent.confirmed_silent);
        assert!(long_silent.buffer.is_empty());
        assert_eq!(
            long_silent.push(&"reason ".repeat(100)),
            StreamHoldAction::Holding
        );
        assert!(long_silent.buffer.is_empty());
        assert_eq!(long_silent.finish(), None);
    }
}

#[cfg(test)]
#[path = "silence_echo_tests.rs"]
mod echo_tests;

#[cfg(test)]
#[path = "silence_strip_tests.rs"]
mod strip_tests;
