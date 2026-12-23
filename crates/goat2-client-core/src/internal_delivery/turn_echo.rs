// Parity-Pair: packages/goat2-client/src/botNotifyDedup.ts
//! Leaked turn echoes after a silent marker (`NO_REPLY`, then `user`, `<USER_REQUEST>...`).
//!
//! Matches `packages/goat2-client/src/botNotifyDedup.ts` and `goat2-host-kit` `push::silence`; the
//! `answerAfterEcho` vectors in `botNotifyDedup.parity.json` cover both.

use crate::mobile_ui_contracts::{BOT_NO_REPLY_HOLD_MAX_BYTES, is_no_reply_suppressed};

const FIRST_UNIT_MAX_UTF16: usize = 256;
const TURN_ECHO_ROLES: [&str; 6] = ["user", "assistant", "system", "model", "human", "developer"];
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
/// Host wakes (`[GOAT watchdog: ...`) and sender notes (`[GOAT: this message ...`).
const GOAT_WAKE_PREFIXES: [&str; 2] = ["[GOAT ", "[GOAT:"];
/// The host's worker recap line after a wake.
const WORKER_RECAP_PREFIX: &str = "Silent worker recap (";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TurnEcho {
    No,
    Pending,
    Internal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Envelope<'a> {
    Open(&'a str),
    OpenWithText(&'a str),
    Whole(&'a str),
    Close,
}

fn fence_of(line: &str) -> Option<(char, usize)> {
    let c = line.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let n = line.chars().take_while(|x| *x == c).count();
    (n >= 3).then_some((c, n))
}

/// The opening placeholder candidate (first line, or a whole fenced block) and what follows it.
pub(crate) fn first_unit_and_rest(text: &str) -> Option<(&str, &str)> {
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
    let head = body.get(..head_end)?;
    let unit_end = match fence_of(head) {
        Some((ch, open)) => {
            let mut pos = head.find('\n')? + 1;
            loop {
                let tail = head.get(pos..)?;
                let line_end = pos + tail.find('\n')?;
                let line = head.get(pos..line_end)?.trim();
                let close = line.chars().take_while(|c| *c == ch).count();
                if close >= open && close == line.chars().count() {
                    break line_end;
                }
                pos = line_end + 1;
            }
        }
        None => head.find('\n')?,
    };
    let first = body.get(..unit_end)?;
    if first.encode_utf16().count() > FIRST_UNIT_MAX_UTF16 {
        return None;
    }
    Some((first.trim(), body.get(unit_end + 1..)?))
}

fn is_turn_echo_role_line(line: &str) -> bool {
    let line = line.trim();
    let line = line.strip_suffix(':').unwrap_or(line).trim_end();
    TURN_ECHO_ROLES
        .iter()
        .any(|role| line.eq_ignore_ascii_case(role))
}

pub(super) fn starts_with_goat_wake(text: &str) -> bool {
    GOAT_WAKE_PREFIXES.iter().any(|p| text.starts_with(p))
}

/// Whether a streamed `text` may still become a GOAT wake.
pub(super) fn may_become_goat_wake(text: &str) -> bool {
    GOAT_WAKE_PREFIXES.iter().any(|p| p.starts_with(text))
}

fn opens_unbounded_note(line: &str) -> bool {
    let line = line.trim_start();
    line.starts_with("[GOAT:") || line.starts_with(WORKER_RECAP_PREFIX)
}

fn is_goat_wake_line(line: &str) -> bool {
    let line = line.trim_start();
    starts_with_goat_wake(line)
}

fn template_tag_name(rest: &str) -> Option<&str> {
    let end = rest.find(|c: char| c == '>' || c.is_whitespace())?;
    let name = rest.get(..end)?;
    TURN_ECHO_TAGS
        .iter()
        .any(|tag| name.eq_ignore_ascii_case(tag))
        .then_some(name)
}

fn find_close_tag(text: &str, name: &str) -> Option<usize> {
    let mut from = 0;
    while let Some(i) = text.get(from..).and_then(|s| s.find("</")) {
        let start = from + i + 2;
        if text
            .get(start..start + name.len())
            .is_some_and(|n| n.eq_ignore_ascii_case(name))
        {
            let after = text.get(start + name.len()..)?.trim_start();
            if after.starts_with('>') {
                return Some(text.len() - after.len() + 1);
            }
        }
        from = start;
    }
    None
}

fn envelope_line(line: &str) -> Option<Envelope<'_>> {
    let line = line.trim();
    if let Some(rest) = line.strip_prefix("</") {
        let name = template_tag_name(rest)?;
        let after = rest.get(name.len()..)?.trim_start().strip_prefix('>')?;
        return after.trim().is_empty().then_some(Envelope::Close);
    }
    let rest = line.strip_prefix('<')?;
    let name = template_tag_name(rest)?;
    let gt = rest.find('>')?;
    let after = rest.get(gt + 1..)?;
    if after.trim().is_empty() {
        return Some(Envelope::Open(name));
    }
    match find_close_tag(after, name) {
        Some(end) => after
            .get(end..)?
            .trim()
            .is_empty()
            .then_some(Envelope::Whole(name)),
        None if after.starts_with(char::is_whitespace)
            && !starts_with_goat_wake(after.trim_start()) =>
        {
            None
        }
        None => Some(Envelope::OpenWithText(name)),
    }
}

fn whole_envelope_tail(raw: &str) -> Option<usize> {
    let lead = raw.len() - raw.trim_start().len();
    let rest = raw.get(lead..)?.strip_prefix('<')?;
    let name = template_tag_name(rest)?;
    let gt = rest.find('>')?;
    let after_at = lead + 1 + gt + 1;
    let tail_at = after_at + find_close_tag(raw.get(after_at..)?, name)?;
    let tail = raw.get(tail_at..)?;
    (!tail.trim().is_empty()).then(|| tail_at + tail.len() - tail.trim_start().len())
}

fn prefix_of(word: &str, part: &str) -> bool {
    word.len() >= part.len()
        && word
            .get(..part.len())
            .is_some_and(|w| w.eq_ignore_ascii_case(part))
}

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
        || may_become_goat_wake(p)
        || WORKER_RECAP_PREFIX.starts_with(p)
        || p.strip_prefix('<').is_some_and(|rest| {
            template_tag_name(rest).is_some_and(|name| {
                rest.get(name.len()..)
                    .and_then(|after| after.strip_prefix('>'))
                    .is_some_and(|after| may_become_goat_wake(after.trim_start()))
            })
        })
}

/// Classifies what follows a no-reply marker line; see [classify_turn_echo_at].
pub(crate) fn classify_turn_echo(rest: &str, streaming: bool) -> TurnEcho {
    classify_turn_echo_at(rest, streaming).0
}

/// Classifies `rest`, the text after a no-reply marker, and says where the answer starts in it (byte
/// offset) when one follows internal text. Port of `classifyTurnEchoAt` in
/// `packages/goat2-client/src/botNotifyDedup.ts`.
fn classify_turn_echo_at(rest: &str, streaming: bool) -> (TurnEcho, Option<usize>) {
    let mut open_block: Option<&str> = None;
    // Code fence inside the open block: there a closing tag ends the block only at the start or end of a
    // line, so one quoted in the code does not.
    let mut block_fence: Option<(char, usize)> = None;
    let mut after_role = false;
    let mut internal = false;
    let mut offset = 0;
    // A closing tag's tail on its line, and where it starts in `rest`.
    let mut carried: Option<usize> = None;
    let mut line_end = 0;
    loop {
        let raw_at = match carried.take() {
            Some(at) => at,
            None => {
                let Some(line) = rest
                    .get(offset..)
                    .and_then(|s| s.split_inclusive('\n').next())
                else {
                    break;
                };
                let at = offset;
                offset += line.len();
                line_end = offset;
                at
            }
        };
        let Some(raw) = rest.get(raw_at..line_end) else {
            break;
        };
        let answer = (TurnEcho::No, internal.then_some(raw_at));
        if let Some(name) = open_block {
            let fence = fence_of(raw.trim_start());
            let in_code = block_fence.is_some();
            match (block_fence, fence) {
                (None, Some(opened)) => block_fence = Some(opened),
                (Some((c, n)), Some((close, len))) if c == close && len >= n => block_fence = None,
                _ => {}
            }
            let close = find_close_tag(raw, name).filter(|&end| {
                !in_code
                    || raw.trim_start().starts_with("</")
                    || raw.get(end..).is_none_or(|tail| tail.trim().is_empty())
            });
            if let Some(end) = close {
                open_block = None;
                block_fence = None;
                let tail = raw.get(end..).unwrap_or("").trim_start();
                if !tail.is_empty() {
                    carried = Some(line_end - tail.len());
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
        if let Some(at) = whole_envelope_tail(raw) {
            carried = Some(raw_at + at);
            internal = true;
            after_role = false;
            continue;
        }
        let envelope = envelope_line(line);
        if let Some(Envelope::OpenWithText(name)) = envelope
            && !streaming
            && find_close_tag(rest.get(offset..).unwrap_or(""), name).is_none()
        {
            return answer;
        }
        match envelope {
            Some(Envelope::Open(name) | Envelope::OpenWithText(name)) => open_block = Some(name),
            Some(Envelope::Whole(_) | Envelope::Close) => {}
            // A sender note or a recap has a body of its own; without an envelope nothing marks its end.
            None if opens_unbounded_note(line) => return (TurnEcho::Internal, None),
            None if is_goat_wake_line(line) => {}
            None if !complete => {
                if streaming && may_start_echo_line(raw, after_role) {
                    break;
                }
                return answer;
            }
            None if is_turn_echo_role_line(line) => {
                after_role = true;
                continue;
            }
            None => return answer,
        }
        internal = true;
        after_role = false;
    }
    let kind = if internal {
        TurnEcho::Internal
    } else {
        TurnEcho::Pending
    };
    (kind, None)
}

/// Where the answer starts in a reply that opens with a silent marker and a leaked turn echo (byte
/// offset); 0 for every other reply. The reply may still be streaming. Port of
/// `botNoReplyEchoAnswerStart`; the host twin is `push::silence::stream_visible_start`.
pub fn no_reply_echo_answer_start(text: &str) -> usize {
    let Some((first, rest)) = first_unit_and_rest(text) else {
        return 0;
    };
    if !is_no_reply_suppressed(first) {
        return 0;
    }
    match classify_turn_echo_at(rest, true) {
        (TurnEcho::No, Some(at)) => text.len() - rest.len() + at,
        _ => 0,
    }
}

/// `text` from where its answer starts ([no_reply_echo_answer_start]); any other text is unchanged.
pub fn strip_leading_no_reply_echo(text: &str) -> &str {
    text.get(no_reply_echo_answer_start(text)..).unwrap_or(text)
}
