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

const HEARTBEAT: &str = "HEARTBEAT_OK";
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

fn is_goat_wake_line(line: &str) -> bool {
    line.trim_start().starts_with(GOAT_WAKE_PREFIX)
}

/// How far what follows a no-reply marker line is a leaked turn echo ([classify_turn_echo]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TurnEcho {
    /// An answer: text that is not internal.
    No,
    /// Nothing internal yet and nothing that decides it: blank lines, role lines, or an unfinished
    /// line that may still become internal (streaming only).
    Pending,
    /// Everything is internal, with at least one envelope or GOAT wake.
    Internal,
}

/// What a line of a leaked turn echo is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Envelope<'a> {
    /// A template tag alone on its line (`<USER_REQUEST>`, attributes allowed): its block follows.
    Open(&'a str),
    /// A template tag with its text right after it (`<USER_REQUEST>[GOAT watchdog: ...]`) and no
    /// closing tag on the line: a block only when its closing tag follows.
    OpenWithText(&'a str),
    /// A whole block on one line (`<USER_REQUEST>hi</USER_REQUEST>`) and nothing after it.
    Whole(&'a str),
    /// A closing tag alone (`</USER_REQUEST>`).
    Close,
}

/// The template tag name at the start of `rest` (after `<` or `</`), delimited by `>` or a space.
fn template_tag_name(rest: &str) -> Option<&str> {
    let end = rest.find(|c: char| c == '>' || c.is_whitespace())?;
    let name = &rest[..end];
    TURN_ECHO_TAGS
        .iter()
        .any(|tag| name.eq_ignore_ascii_case(tag))
        .then_some(name)
}

/// The byte offset just past the first closing tag `</name>` (ASCII case ignored) in `text`.
fn find_close_tag(text: &str, name: &str) -> Option<usize> {
    let mut from = 0;
    while let Some(i) = text[from..].find("</") {
        let start = from + i + 2;
        if text
            .get(start..start + name.len())
            .is_some_and(|n| n.eq_ignore_ascii_case(name))
        {
            let after = text[start + name.len()..].trim_start();
            if after.starts_with('>') {
                return Some(text.len() - after.len() + 1);
            }
        }
        from = start;
    }
    None
}

/// The envelope shape of `line`, or None for any other line. A tag followed by a space and words
/// (`<USER_REQUEST> is the tag used for input.`) is prose, as is a whole tag with text after it.
fn envelope_line(line: &str) -> Option<Envelope<'_>> {
    let line = line.trim();
    if let Some(rest) = line.strip_prefix("</") {
        let name = template_tag_name(rest)?;
        let after = rest[name.len()..].trim_start().strip_prefix('>')?;
        return after.trim().is_empty().then_some(Envelope::Close);
    }
    let rest = line.strip_prefix('<')?;
    let name = template_tag_name(rest)?;
    let after = &rest[rest.find('>')? + 1..];
    if after.trim().is_empty() {
        return Some(Envelope::Open(name));
    }
    match find_close_tag(after, name) {
        Some(end) => after[end..]
            .trim()
            .is_empty()
            .then_some(Envelope::Whole(name)),
        // A space after the tag is prose, unless a GOAT wake follows it (`<USER_REQUEST> [GOAT ...`).
        None if after.starts_with(char::is_whitespace)
            && !after.trim_start().starts_with(GOAT_WAKE_PREFIX) =>
        {
            None
        }
        None => Some(Envelope::OpenWithText(name)),
    }
}

/// A whole envelope with text after it on its line (`<remote_reports>x</remote_reports> answer`):
/// where that text starts in `raw`, past its spaces. None for any other line. Only after a
/// no-reply marker ([classify_turn_echo]) is such a line an envelope; elsewhere it is prose.
fn whole_envelope_tail(raw: &str) -> Option<usize> {
    let lead = raw.len() - raw.trim_start().len();
    let rest = raw[lead..].strip_prefix('<')?;
    let name = template_tag_name(rest)?;
    let after_at = lead + 1 + rest.find('>')? + 1;
    let tail_at = after_at + find_close_tag(&raw[after_at..], name)?;
    let tail = &raw[tail_at..];
    (!tail.trim().is_empty()).then(|| tail_at + tail.len() - tail.trim_start().len())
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
        || p.strip_prefix('<').is_some_and(|rest| {
            // A tag whose GOAT wake is still arriving (`<USER_REQUEST> [GO`).
            template_tag_name(rest).is_some_and(|name| {
                rest[name.len()..]
                    .strip_prefix('>')
                    .is_some_and(|after| GOAT_WAKE_PREFIX.starts_with(after.trim_start()))
            })
        })
}

/// Classifies `rest`, what follows a no-reply marker line. It is a leaked turn echo when all of
/// it is internal: template envelopes (a tag alone on its line through its closing tag, or a whole
/// tag on one line), GOAT wakes and role lines, with at least one envelope or wake. Any other text
/// is an answer, also after a closed envelope (`NO_REPLY\n<USER_REQUEST>hi</USER_REQUEST>\nreal
/// answer` is an answer). `streaming`: `rest` may still grow, so an unfinished line that may still
/// become internal, and a tag with text whose closing tag has not come yet, are internal for now;
/// on a final text the latter is prose unless its closing tag follows.
fn classify_turn_echo(rest: &str, streaming: bool) -> TurnEcho {
    classify_turn_echo_at(rest, streaming).0
}

/// [classify_turn_echo], with where the answer starts in `rest` when it is one after internal
/// text (the byte offset of its first line, for [stream_visible_start]).
fn classify_turn_echo_at(rest: &str, streaming: bool) -> (TurnEcho, Option<usize>) {
    // Where `raw` (a part of `rest`) starts in it, once internal text came before it.
    let answer_at = |raw: &str, internal: bool| {
        internal.then(|| raw.as_ptr() as usize - rest.as_ptr() as usize)
    };
    let mut open_block: Option<&str> = None;
    let mut after_role = false;
    let mut internal = false;
    let mut offset = 0;
    let mut carried: Option<&str> = None;
    loop {
        let raw = match carried.take() {
            Some(tail) => tail,
            None => {
                let Some(line) = rest[offset..].split_inclusive('\n').next() else {
                    break;
                };
                offset += line.len();
                line
            }
        };
        if let Some(name) = open_block {
            if let Some(end) = find_close_tag(raw, name) {
                open_block = None;
                // The answer on the closing tag's line starts past its spaces.
                let tail = raw[end..].trim_start();
                if !tail.is_empty() {
                    carried = Some(tail);
                }
            }
            continue;
        }
        let complete = raw.ends_with('\n');
        let line = raw.trim();
        if line.is_empty() {
            if complete {
                continue;
            }
            break;
        }
        // After a marker, a whole envelope with the answer after it on its line
        // (`<remote_reports>x</remote_reports> answer`) is internal up to the answer.
        if let Some(at) = whole_envelope_tail(raw) {
            carried = Some(&raw[at..]);
            internal = true;
            after_role = false;
            continue;
        }
        let envelope = envelope_line(line);
        if let Some(Envelope::OpenWithText(name)) = envelope
            && !streaming
            && find_close_tag(&rest[offset..], name).is_none()
        {
            return (TurnEcho::No, answer_at(raw, internal));
        }
        match envelope {
            Some(Envelope::Open(name) | Envelope::OpenWithText(name)) => open_block = Some(name),
            Some(Envelope::Whole(_) | Envelope::Close) => {}
            None if is_goat_wake_line(line) => {}
            None if !complete => {
                if streaming && may_start_echo_line(raw, after_role) {
                    break;
                }
                return (TurnEcho::No, answer_at(raw, internal));
            }
            None if is_turn_echo_role_line(line) => {
                after_role = true;
                continue;
            }
            None => return (TurnEcho::No, answer_at(raw, internal)),
        }
        internal = true;
        after_role = false;
    }
    if internal {
        (TurnEcho::Internal, None)
    } else {
        (TurnEcho::Pending, None)
    }
}

/// Where the answer starts in a streamed bot reply that opens with a placeholder line and a
/// leaked turn echo before its answer (`NO_REPLY\n<USER_REQUEST>...</USER_REQUEST>\nThe result
/// is ready.`): the byte offset of the answer's first line, so a live stream (Slack) shows only
/// the answer. 0 for any other reply: one without an echo keeps every byte (verifier finding on
/// #6384).
pub fn stream_visible_start(text: &str) -> usize {
    let Some((first, rest)) = first_unit_and_rest(text) else {
        return 0;
    };
    if !is_whole_placeholder(&goat2_contracts::inline_marks::strip_inline_marks(first)) {
        return 0;
    }
    match classify_turn_echo_at(rest, true) {
        (TurnEcho::No, Some(at)) => rest.as_ptr() as usize - text.as_ptr() as usize + at,
        _ => 0,
    }
}

/// Whether `rest` (what follows a no-reply marker line, a final text) is a leaked turn echo
/// ([classify_turn_echo]): after a marker that says "no reply", none of it is an answer.
pub fn starts_with_turn_echo(rest: &str) -> bool {
    classify_turn_echo(rest, false) == TurnEcho::Internal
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

/// Antigravity's own envelope tags: an envelope of these is an echo even without a role line.
fn is_antigravity_envelope(name: &str) -> bool {
    name.eq_ignore_ascii_case("user_request") || name.eq_ignore_ascii_case("additional_metadata")
}

/// `text` without the turn echoes the agent leaked into it, outside fenced code. An echo starts at
/// a role line ([TURN_ECHO_ROLES]) whose next non-empty line is a template envelope
/// ([envelope_line]) or a GOAT wake, or at Antigravity's own `<USER_REQUEST>` /
/// `<ADDITIONAL_METADATA>` envelope; it runs through the envelope's closing tag and the blank
/// lines, role lines, GOAT wakes and envelopes right after it. Text before and after an echo is
/// kept (a tag in prose, `<USER_REQUEST> is the tag used for input.`, is not an envelope); text
/// with no echo comes back as it is.
pub fn strip_leaked_turn_echo(text: &str) -> std::borrow::Cow<'_, str> {
    #[derive(Clone, Copy, PartialEq)]
    enum Mode<'a> {
        Normal,
        Block(&'a str),
        After,
    }
    /// The mode an envelope line starts (None: a closing tag alone starts nothing).
    fn opens(e: Envelope<'_>) -> Option<Mode<'_>> {
        match e {
            Envelope::Open(name) | Envelope::OpenWithText(name) => Some(Mode::Block(name)),
            Envelope::Whole(_) => Some(Mode::After),
            Envelope::Close => None,
        }
    }
    let mut out = String::with_capacity(text.len());
    let mut removed = false;
    let mut fence: Option<(char, usize)> = None;
    let mut mode = Mode::Normal;
    // Where the pending role line starts in `out` (it and the blank lines after it are the
    // echo's when an envelope or a wake comes next).
    let mut role_at: Option<usize> = None;
    let mut offset = 0;
    let mut carried: Option<&str> = None;
    loop {
        let raw = match carried.take() {
            Some(tail) => tail,
            None => {
                let Some(line) = text[offset..].split_inclusive('\n').next() else {
                    break;
                };
                offset += line.len();
                line
            }
        };
        let trimmed = raw.trim();
        if let Mode::Block(name) = mode {
            if let Some(end) = find_close_tag(raw, name) {
                mode = Mode::After;
                let tail = &raw[end..];
                if !tail.trim().is_empty() {
                    carried = Some(tail);
                }
            }
            continue;
        }
        if mode == Mode::Normal && fenced(&mut fence, trimmed) {
            role_at = None;
            out.push_str(raw);
            continue;
        }
        let envelope = envelope_line(trimmed).filter(|e| match e {
            Envelope::OpenWithText(name) => find_close_tag(&text[offset..], name).is_some(),
            _ => true,
        });
        if mode == Mode::After {
            if trimmed.is_empty() || is_turn_echo_role_line(trimmed) || is_goat_wake_line(trimmed) {
                continue;
            }
            match envelope {
                Some(Envelope::Close) => continue,
                Some(e) => {
                    mode = opens(e).unwrap_or(Mode::After);
                    continue;
                }
                None => mode = Mode::Normal,
            }
        }
        if trimmed.is_empty() {
            out.push_str(raw);
            continue;
        }
        let antigravity = matches!(
            envelope,
            Some(Envelope::Open(n) | Envelope::OpenWithText(n) | Envelope::Whole(n)) if is_antigravity_envelope(n)
        );
        let after_role =
            role_at.is_some() && (envelope.and_then(opens).is_some() || is_goat_wake_line(trimmed));
        if after_role || antigravity {
            if let Some(at) = role_at.take().filter(|_| after_role) {
                out.truncate(at);
            }
            removed = true;
            mode = envelope.and_then(opens).unwrap_or(Mode::After);
            continue;
        }
        role_at = is_turn_echo_role_line(trimmed).then_some(out.len());
        out.push_str(raw);
    }
    if !removed {
        return std::borrow::Cow::Borrowed(text);
    }
    std::borrow::Cow::Owned(out.trim_end().to_owned())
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
    '(', ')', '[', ']', '<', '>', '*', '_', '`', '~', '"', '\'', '.', '!', '…', '-', '—', '–', '。',
];

/// Quotes and emphasis that may wrap a silent marker (`"[SILENT]"`, `**NO_REPLY**`), and closing
/// punctuation after one (`NO_REPLY.`). Brackets stay (`[SILENT]` keeps its own).
const MARKER_QUOTES: &[char] = &['"', '\'', '*', '~', '_', '>', '`', '“', '”', '‘', '’'];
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
    let cleaned = goat2_contracts::leaf_directives::strip_leaf_directives(text, false);
    // A separate, directive-only item cannot stand in for the preceding answer.
    if cleaned.trim().is_empty() && !text.trim().is_empty() {
        return true;
    }
    let displayed = goat2_contracts::inline_marks::strip_inline_marks(&cleaned);
    let text = displayed.as_ref();
    is_whole_placeholder(text)
        || first_unit_and_rest(text)
            .is_some_and(|(first, rest)| is_whole_placeholder(first) && starts_with_turn_echo(rest))
}

/// The visible portion of a bot answer, before truncation or delivery. A control can be
/// followed by an echoed prompt and then a genuine answer.
pub fn visible_bot_reply(text: &str) -> Option<std::borrow::Cow<'_, str>> {
    if text.trim().is_empty() || is_no_reply_placeholder(text) {
        return None;
    }
    if !text.contains(['<', '\n']) {
        return Some(std::borrow::Cow::Borrowed(text));
    }
    let shown = strip_leaked_turn_echo(&text[stream_visible_start(text)..]);
    (!shown.trim().is_empty() && !is_no_reply_placeholder(&shown)).then_some(shown)
}

/// A silent marker alone, without a reason: what a quoted or punctuated marker must be
/// (`"[SILENT]"`, `NO_REPLY.`), so a list item `* [SILENT] Build failed.` stays an answer.
fn is_exact_silent_marker(text: &str) -> bool {
    text == SILENT_PREFIX
        || text.eq_ignore_ascii_case(HEARTBEAT)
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
    let bare = inner.trim_matches(|c: char| c.is_whitespace() || NO_REPLY_WRAPPING.contains(&c));
    // Markdown can be nested under a list or parentheses. Keep plain "(NO_REPORT)" literal.
    bare.eq_ignore_ascii_case(HEARTBEAT)
        || (inner.contains(['`', '~', '*']) && is_exact_silent_marker(bare))
        || NO_REPLY_PHRASES.contains(&normalize_no_reply_core(bare).as_str())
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

/// Whether a streaming bot reply prefix could still become a whole-reply no-reply placeholder
/// ([is_no_reply_placeholder]). Complete placeholders remain held regardless of length; strict
/// incomplete prefixes are bounded by [BOT_NO_REPLY_HOLD_MAX_BYTES].
/// Client twin: `@goat2/client` `couldBeBotNoReplyPlaceholderPrefix`.
pub fn could_be_no_reply_placeholder_prefix(buf: &str) -> bool {
    let cleaned = goat2_contracts::leaf_directives::strip_leaf_directives(buf, true);
    let displayed = goat2_contracts::inline_marks::strip_inline_marks_streaming(&cleaned);
    let buf = displayed.as_ref();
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
            return is_whole_placeholder(&rest[..close]);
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
    // Inside code a directive is text a person asked to see.
    if !is_whole_placeholder(&body[..inner_nl]) {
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
        || ((could_be_silent_prefix(inner) || prefix_of(HEARTBEAT, inner))
            && inner.strip_prefix(SILENT_PREFIX).is_none_or(str::is_empty))
}

/// What follows a complete marker line at the start of a streamed reply ([classify_turn_echo]);
/// None when the reply does not start with one.
fn marker_then_echo(buf: &str) -> Option<TurnEcho> {
    let (first, rest) = first_unit_and_rest(buf)?;
    is_whole_placeholder(first).then(|| classify_turn_echo(rest, true))
}

/// Whether a streamed reply that starts with a complete marker line may still be a leaked turn
/// echo as a whole (`NO_REPLY\nus`, `NO_REPLY\nuser\n<USER_RE`, a block still open): held until
/// text that is not internal comes (then all of it goes out) or the reply ends. Never decided
/// early: an answer may follow a closed envelope.
fn could_be_marker_then_echo_prefix(buf: &str) -> bool {
    matches!(
        marker_then_echo(buf),
        Some(TurnEcho::Pending | TurnEcho::Internal)
    )
}

#[path = "silence_stream.rs"]
mod stream;
pub use stream::{BotNoReplyStreamHold, SilenceMarkerStreamHold, StreamHoldAction};

#[cfg(test)]
#[path = "silence_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "silence_echo_tests.rs"]
mod echo_tests;

#[cfg(test)]
#[path = "silence_strip_tests.rs"]
mod strip_tests;
