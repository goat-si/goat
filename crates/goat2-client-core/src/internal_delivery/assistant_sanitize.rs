//! Assistant protocol-tag sanitizer and `NO_REPLY` / `[SILENT]` suppression helpers.
//!
//! 1:1 pure-Rust port of `apps/mobile/src/lib/mobileInternalTurnNotice.ts`
//! (`noReplyFencedBlockLength`, `sanitizeMobileAssistantText`,
//! `isSuppressedMobileAssistantMessage`) without backtracking regexes.

use super::assistant_reply::without_directives;
use super::turn_echo::{may_become_goat_wake, no_reply_echo_answer_start, starts_with_goat_wake};
use crate::mobile_ui_contracts::{could_be_no_reply_suppressed_prefix, is_no_reply_suppressed};

const PLAINTEXT_FENCE_INFOS: [&str; 6] = ["text", "txt", "plain", "plaintext", "markdown", "md"];

const STREAMING_INTERNAL_TAIL_PREFIXES: [&str; 16] = [
    "user",
    "assistant",
    "model",
    "system",
    "<user_request>",
    "</user_request>",
    "<additional_metadata>",
    "</additional_metadata>",
    "<remote_reports>",
    "</remote_reports>",
    "[goat watchdog:",
    "[goat work ledger:",
    "[goat work queue]",
    "[goat runtime note:",
    "[goat: the agent in goat thread",
    "[goat: this message came through goat's tools",
];

fn is_no_reply_before_char(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            '`' | '"'
                | '\''
                | '('
                | ')'
                | '*'
                | '['
                | ']'
                | '<'
                | '>'
                | '_'
                | '.'
                | '-'
                | '—'
                | '–'
        )
}

fn is_no_reply_after_char(c: char) -> bool {
    is_no_reply_before_char(c) || matches!(c, '!' | '…' | '。')
}

fn is_standalone_role_header(line: &str) -> bool {
    matches!(
        line.trim().to_ascii_lowercase().as_str(),
        "user" | "assistant" | "model" | "system"
    )
}

fn is_no_reply_first_line(line: &str) -> bool {
    let rest = line.trim_start_matches(is_no_reply_before_char);
    let Some(after) = rest.strip_prefix("NO_REPLY") else {
        return false;
    };
    after.chars().all(is_no_reply_after_char)
}

fn is_silent_first_line(line: &str) -> bool {
    let rest = line.trim_start_matches(|c: char| {
        c.is_whitespace() || matches!(c, '`' | '"' | '\'' | '(' | ')' | '*')
    });
    let Some(after) = rest.strip_prefix("[SILENT]") else {
        return false;
    };
    after.is_empty() || after.starts_with(char::is_whitespace)
}

fn has_complete_backtick_wrapping(first_line: &str) -> bool {
    if !first_line.starts_with('`') {
        return true;
    }
    first_line[1..].contains('`')
}

fn scan_fence_opener(line: &str) -> Option<(char, usize, &str)> {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() && i < 3 && matches!(bytes[i], b' ' | b'\t') {
        i += 1;
    }
    let ch = *bytes.get(i)?;
    if ch != b'`' && ch != b'~' {
        return None;
    }
    let start = i;
    while i < bytes.len() && bytes[i] == ch {
        i += 1;
    }
    let len = i - start;
    if len < 3 {
        return None;
    }
    Some((ch as char, len, &line[i..]))
}

fn is_closing_fence(line: &str, expected_char: char, min_len: usize) -> bool {
    let Some((ch, len, tail)) = scan_fence_opener(line) else {
        return false;
    };
    ch == expected_char && len >= min_len && tail.trim().is_empty()
}

fn line_break_len_at(bytes: &[u8], i: usize) -> usize {
    match bytes.get(i) {
        Some(b'\n') => 1,
        Some(b'\r') if bytes.get(i + 1) == Some(&b'\n') => 2,
        _ => 0,
    }
}

/// Byte length of a fenced `NO_REPLY` block at the start of `text`, else `None`.
///
/// Linear-time port of `noReplyFencedBlockLength` in `mobileInternalTurnNotice.ts`.
pub fn no_reply_fenced_block_len(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let marker = *bytes.first()?;
    if marker != b'`' && marker != b'~' {
        return None;
    }
    let mut open_len = 0usize;
    while open_len < bytes.len() && bytes[open_len] == marker {
        open_len += 1;
    }
    if open_len < 3 {
        return None;
    }
    let mut i = open_len;
    while i < bytes.len() && bytes[i] != b'\r' && bytes[i] != b'\n' {
        if marker == b'`' && bytes[i] == b'`' {
            return None;
        }
        i += 1;
    }
    let first_break = line_break_len_at(bytes, i);
    if first_break == 0 {
        return None;
    }
    i += first_break;

    let before_tail = &text[i..];
    let skipped_before = before_tail.len()
        - before_tail
            .trim_start_matches(is_no_reply_before_char)
            .len();
    i += skipped_before;
    if !text[i..].starts_with("NO_REPLY") {
        return None;
    }
    let after_start = i + "NO_REPLY".len();
    let after_tail = &text[after_start..];
    let after_len = after_tail.len() - after_tail.trim_start_matches(is_no_reply_after_char).len();
    let after_end = after_start + after_len;

    let mut best: Option<(usize, usize)> = None;
    let mut k = after_end;
    while k > after_start {
        k -= 1;
        let lb = line_break_len_at(bytes, k);
        if lb == 0 {
            continue;
        }
        let close = k + lb;
        let mut close_len = 0usize;
        while close + close_len < bytes.len() && bytes[close + close_len] == marker {
            close_len += 1;
        }
        if close_len < 3
            || close_len > open_len
            || best.is_some_and(|(best_run, _)| close_len <= best_run)
        {
            continue;
        }
        let mut t = close + close_len;
        while t < bytes.len() && matches!(bytes[t], b' ' | b'\t') {
            t += 1;
        }
        let tail_break = line_break_len_at(bytes, t);
        if tail_break == 0 && t != bytes.len() {
            continue;
        }
        best = Some((close_len, t + tail_break));
    }
    best.map(|(_, end)| end)
}

fn is_streaming_non_plaintext_code_fence(text: &str) -> bool {
    let trimmed = text.trim_start();
    let Some((_, _, rest)) = scan_fence_opener(trimmed) else {
        return false;
    };
    let line_end = rest.find(['\r', '\n']).unwrap_or(rest.len());
    let info = rest[..line_end].trim().to_ascii_lowercase();
    if info.is_empty() {
        return false;
    }
    !PLAINTEXT_FENCE_INFOS
        .iter()
        .any(|allowed| allowed.starts_with(info.as_str()))
}

/// How [strip_protocol_blocks] treats a text.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct BlockRules {
    /// The text follows a silent marker, so its first tag needs no other proof.
    pub(super) assume_protocol_context: bool,
    /// Reply rules: also `<remote_reports>`, closing tags at the end of a line, stray closing lines and half
    /// tags after a block. A tag followed by a space and words is prose, unless its block closes or it
    /// comes right after a role line or a stripped block.
    pub(super) reply: bool,
    /// The text follows a leaked echo that was cut off, as if a block had just been stripped.
    pub(super) after_echo: bool,
    /// The text may still grow (reply rules only).
    pub(super) streaming: bool,
}

pub(super) struct StrippedBlocks {
    pub(super) text: String,
    pub(super) changed: bool,
}

const PROTOCOL_TAGS: [(&str, &str); 3] = [
    ("USER_REQUEST", "<user_request>"),
    ("ADDITIONAL_METADATA", "<additional_metadata>"),
    ("REMOTE_REPORTS", "<remote_reports>"),
];

fn match_line_start_open_protocol_tag(line: &str, reply: bool) -> Option<(&'static str, usize)> {
    let trimmed_start = line.trim_start_matches([' ', '\t']);
    let lead = line.len() - trimmed_start.len();
    let known = if reply { 3 } else { 2 };
    for (tag, literal) in PROTOCOL_TAGS.into_iter().take(known) {
        if trimmed_start.len() >= literal.len()
            && trimmed_start.is_char_boundary(literal.len())
            && trimmed_start[..literal.len()].eq_ignore_ascii_case(literal)
        {
            return Some((tag, lead + literal.len()));
        }
    }
    None
}

fn match_line_start_close_protocol_tag<'a>(line: &'a str, tag: &str) -> Option<&'a str> {
    let trimmed_start = line.trim_start_matches([' ', '\t']);
    let close_lit = format!("</{tag}>");
    if trimmed_start.len() >= close_lit.len()
        && trimmed_start.is_char_boundary(close_lit.len())
        && trimmed_start[..close_lit.len()].eq_ignore_ascii_case(&close_lit)
    {
        return Some(trimmed_start[close_lit.len()..].trim_start_matches([' ', '\t']));
    }
    None
}

/// Whether a line holds nothing but protocol blocks, the last of which may still be open. A sentence about two tags has words after them.
fn is_only_blocks(mut line: &str, reply: bool) -> bool {
    while let Some((tag, after_open)) = match_line_start_open_protocol_tag(line, reply) {
        let body = &line[after_open..];
        let close = format!("</{tag}>");
        let Some(at) = find_ascii_ci(body, &close) else {
            return body.trim().is_empty();
        };
        line = &body[at + close.len()..];
        if line.trim().is_empty() {
            return true;
        }
    }
    false
}

fn find_ascii_ci(haystack: &str, needle: &str) -> Option<usize> {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() || n.len() > h.len() {
        return None;
    }
    for i in 0..=(h.len() - n.len()) {
        if h[i..i + n.len()].eq_ignore_ascii_case(n) {
            return Some(i);
        }
    }
    None
}

fn ends_with_close_tag(line: &str, tag: &str) -> bool {
    let line = line.trim_end().as_bytes();
    let close = format!("</{tag}>");
    line.len() >= close.len()
        && line[line.len() - close.len()..].eq_ignore_ascii_case(close.as_bytes())
}

/// What earlier look-aheads of [CodeLookahead::quotes_closing_tag] learned, so that many fences stay linear.
struct CodeLookahead {
    /// Shortest backtick and tilde fences known never to close again.
    never_closes: [usize; 2],
    /// The first protocol tag line after the last fence looked at; every line before it has none.
    next_tag_line: usize,
}

impl CodeLookahead {
    /// Whether a closing `tag` line inside the fence opened before `start` is quoted code: the fence closes,
    /// and the block's own closing line still follows it. Otherwise the fence was cut off and the first
    /// closing line ends the block.
    fn quotes_closing_tag(
        &mut self,
        lines: &[&str],
        start: usize,
        fence: (char, usize),
        tag: &str,
    ) -> bool {
        let (ch, len) = fence;
        let never = &mut self.never_closes[usize::from(ch == '~')];
        if len >= *never {
            return false;
        }
        let Some(end) = (start..lines.len()).find(|&i| is_closing_fence(lines[i], ch, len)) else {
            *never = len;
            return false;
        };
        if self.next_tag_line <= end {
            self.next_tag_line = (end + 1..lines.len())
                .find(|&i| is_protocol_tag_line(lines[i]))
                .unwrap_or(lines.len());
        }
        lines
            .get(self.next_tag_line)
            .is_some_and(|line| closes_block(line, tag))
    }
}

/// Whether `line` ends a `tag` block: the closing tag starts or ends it.
fn closes_block(line: &str, tag: &str) -> bool {
    match_line_start_close_protocol_tag(line, tag).is_some() || ends_with_close_tag(line, tag)
}

fn is_protocol_tag_line(line: &str) -> bool {
    match_line_start_open_protocol_tag(line, true).is_some()
        || PROTOCOL_TAGS.iter().any(|(tag, _)| closes_block(line, tag))
}

fn is_stray_closing_line(line: &str) -> bool {
    PROTOCOL_TAGS.iter().any(|(tag, _)| {
        match_line_start_close_protocol_tag(line, tag).is_some_and(|rest| rest.trim().is_empty())
    })
}

/// A tag that has only started to stream (`<USER_RE`); a whole tag is not partial.
fn is_partial_open_tag(line: &str) -> bool {
    let line = line.trim().to_ascii_lowercase();
    !line.is_empty()
        && PROTOCOL_TAGS
            .iter()
            .any(|(_, open)| open.len() > line.len() && open.starts_with(line.as_str()))
}

/// Cuts what is left of a next envelope after the last stripped block (`<ADDIT`, `us`, `user` then
/// `<USER_RE`), and for a streaming reply a first envelope that has only started.
fn cut_partial_tail(out: &mut Vec<String>, after_block: Option<usize>, streaming: bool) -> bool {
    let filled: Vec<usize> = (0..out.len())
        .rev()
        .filter(|&i| !out[i].trim().is_empty())
        .take(3)
        .collect();
    let Some(&last) = filled.first() else {
        return false;
    };
    let line = out[last].trim();
    let partial_tag = is_partial_open_tag(line);
    let before = filled.get(1).copied();
    let role_before = before.filter(|&i| out[i].trim() == "user");
    let cut = match after_block {
        Some(at) if last >= at && before.is_none_or(|i| i < at) => {
            let partial_role = line == "user" || (streaming && "user".starts_with(line));
            (partial_tag || partial_role).then_some(last)
        }
        Some(at) if partial_tag && filled.get(2).is_none_or(|&i| i < at) => role_before,
        _ => None,
    }
    .or_else(|| (streaming && partial_tag && line.len() > 1).then(|| role_before.unwrap_or(last)));
    let Some(cut) = cut else {
        return false;
    };
    out.truncate(cut);
    true
}

fn has_line_start_closing_tag_ahead(lines: &[&str], start_index: usize, tag: &str) -> bool {
    let mut inner_fence: Option<(char, usize)> = None;
    for &line in &lines[start_index..] {
        if let Some((fc, fl)) = inner_fence {
            if is_closing_fence(line, fc, fl) {
                inner_fence = None;
            }
            continue;
        }
        if let Some((fc, fl, _)) = scan_fence_opener(line) {
            inner_fence = Some((fc, fl));
            continue;
        }
        if match_line_start_close_protocol_tag(line, tag).is_some() {
            return true;
        }
    }
    false
}

fn is_host_envelope_inline(line: &str, after_open_idx: usize, rules: BlockRules) -> bool {
    let after = &line[after_open_idx..];
    if rules.reply {
        let wake = after.trim();
        if starts_with_goat_wake(wake) || (rules.streaming && may_become_goat_wake(wake)) {
            return true;
        }
    }
    let lower = after.to_ascii_lowercase();
    lower.starts_with("[goat ")
        || lower.starts_with("<remote_reports>")
        || lower.starts_with("<remote_reports ")
}

fn collapse_triple_newlines(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut newline_run = 0usize;
    for ch in input.chars() {
        if ch == '\n' {
            newline_run += 1;
            if newline_run <= 2 {
                out.push('\n');
            }
        } else {
            newline_run = 0;
            out.push(ch);
        }
    }
    out
}

/// Strips raw `<USER_REQUEST>...</USER_REQUEST>` and `<ADDITIONAL_METADATA>...</ADDITIONAL_METADATA>`
/// protocol blocks leaked at line start outside fenced code blocks (matching
/// `sanitizeMobileAssistantText` in `mobileInternalTurnNotice.ts`).
///
/// External fenced code examples and inline prose mentions stay intact; fenced code blocks *inside*
/// an open protocol block are consumed until the real line-start closing tag.
pub fn sanitize_assistant_text(text: &str, assume_protocol_context: bool) -> String {
    let lower_check = text.to_ascii_lowercase();
    if !lower_check.contains("<user_request>") && !lower_check.contains("<additional_metadata>") {
        return text.to_owned();
    }
    strip_protocol_blocks(
        text,
        BlockRules {
            assume_protocol_context,
            ..BlockRules::default()
        },
    )
    .text
}

/// The line scanner behind [sanitize_assistant_text] and the reply sanitizer.
pub(super) fn strip_protocol_blocks(text: &str, rules: BlockRules) -> StrippedBlocks {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = normalized.split('\n').collect();
    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    let mut fence: Option<(char, usize)> = None;
    let mut active_protocol_tag: Option<&'static str> = None;
    let mut inner_fence: Option<(char, usize)> = None;
    let mut stripped_any_protocol = rules.assume_protocol_context;
    let mut changed = false;
    // Lines of `out` kept when the last block was stripped.
    let mut after_block: Option<usize> = rules.after_echo.then_some(0);
    let mut lookahead = CodeLookahead {
        never_closes: [usize::MAX; 2],
        next_tag_line: 0,
    };
    let mut code_quotes_tag = false;
    // A scan that found no closing line also answers for every later line, so many unclosed tags stay linear.
    let mut never_closes: Vec<&'static str> = Vec::new();

    for (line_index, &raw_line) in lines.iter().enumerate() {
        let mut line = raw_line;

        if let Some(active_tag) = active_protocol_tag {
            let closes_here = rules.reply && !code_quotes_tag && closes_block(line, active_tag);
            if let Some((fc, fl)) = inner_fence
                && !closes_here
            {
                if is_closing_fence(line, fc, fl) {
                    inner_fence = None;
                }
                continue;
            }
            if let Some((fc, fl, _)) = scan_fence_opener(line)
                && !closes_here
            {
                inner_fence = Some((fc, fl));
                code_quotes_tag = rules.reply
                    && lookahead.quotes_closing_tag(&lines, line_index + 1, (fc, fl), active_tag);
                continue;
            }
            let after_close = match_line_start_close_protocol_tag(line, active_tag)
                .or_else(|| (rules.reply && ends_with_close_tag(line, active_tag)).then_some(""));
            if let Some(after_close) = after_close {
                line = after_close;
                active_protocol_tag = None;
                if line.trim().is_empty() {
                    continue;
                }
            } else {
                continue;
            }
        }

        if let Some((fc, fl)) = fence {
            out.push(line.to_owned());
            if is_closing_fence(line, fc, fl) {
                fence = None;
            }
            continue;
        }

        if let Some((fc, fl, _)) = scan_fence_opener(line) {
            fence = Some((fc, fl));
            out.push(line.to_owned());
            continue;
        }

        if rules.reply && is_stray_closing_line(line) {
            changed = true;
            continue;
        }

        if let Some((opened_tag, after_open_idx)) =
            match_line_start_open_protocol_tag(line, rules.reply)
        {
            let last_filled = out.iter().rposition(|s| !s.trim().is_empty());
            let prev_non_empty = last_filled.map(|i| out[i].trim());
            let right_after_leak = prev_non_empty.is_some_and(is_standalone_role_header)
                || after_block.is_some_and(|at| last_filled.is_none_or(|i| i < at));
            let preceded_by_header = prev_non_empty.is_some_and(|prev| {
                is_standalone_role_header(prev)
                    || is_no_reply_first_line(prev)
                    || is_silent_first_line(prev)
            });
            let strong_context =
                stripped_any_protocol || preceded_by_header || (rules.reply && right_after_leak);
            let trimmed_line = line.trim();
            let upper_trimmed = trimmed_line.to_ascii_uppercase();
            let open_literal = format!("<{opened_tag}>");
            let close_literal = format!("</{opened_tag}>");
            let is_whole_line_block =
                upper_trimmed.starts_with(&open_literal) && upper_trimmed.ends_with(&close_literal);
            let proven = is_only_blocks(line, rules.reply)
                || is_whole_line_block
                || is_host_envelope_inline(line, after_open_idx, rules);
            let after_open = &line[after_open_idx..];
            let reads_as_prose = rules.reply
                && !right_after_leak
                && after_open.starts_with(char::is_whitespace)
                && find_ascii_ci(after_open, &close_literal).is_none();
            let is_structural_open = proven || (strong_context && !reads_as_prose) || {
                let known = never_closes.contains(&opened_tag);
                let closes =
                    !known && has_line_start_closing_tag_ahead(&lines, line_index + 1, opened_tag);
                if !closes && !known {
                    never_closes.push(opened_tag);
                }
                closes
            };

            if !is_structural_open {
                out.push(line.to_owned());
                continue;
            }

            stripped_any_protocol = true;
            changed = true;
            while out.last().is_some_and(|s| s.trim().is_empty()) {
                out.pop();
            }
            if out.last().is_some_and(|s| is_standalone_role_header(s)) {
                out.pop();
            }
            after_block = Some(out.len());

            let mut cursor = line;
            loop {
                let Some((tag, after_idx)) =
                    match_line_start_open_protocol_tag(cursor, rules.reply)
                else {
                    if !cursor.trim().is_empty() {
                        out.push(cursor.to_owned());
                    }
                    break;
                };
                let after_open = &cursor[after_idx..];
                let close_lit = format!("</{tag}>");
                if let Some(close_idx) = find_ascii_ci(after_open, &close_lit) {
                    cursor = &after_open[close_idx + close_lit.len()..];
                } else {
                    active_protocol_tag = Some(tag);
                    inner_fence = None;
                    break;
                }
            }
            continue;
        }

        out.push(line.to_owned());
    }

    if rules.reply && fence.is_none() {
        changed |= cut_partial_tail(&mut out, after_block, rules.streaming);
    }
    let joined = out.join("\n");
    StrippedBlocks {
        text: collapse_triple_newlines(&joined).trim().to_owned(),
        changed,
    }
}

fn is_internal_tail_line(line: &str) -> bool {
    if is_standalone_role_header(line) {
        return true;
    }
    // Whole open tags are gone by now unless they are prose, which is an answer.
    let lower = line.to_ascii_lowercase();
    lower.starts_with("<user_request ")
        || lower.starts_with("</user_request>")
        || lower.starts_with("<additional_metadata ")
        || lower.starts_with("</additional_metadata>")
        || lower.starts_with("<remote_reports ")
        || lower.starts_with("</remote_reports>")
        || lower.starts_with("[goat watchdog:")
        || lower.starts_with("[goat work ledger:")
        || lower.starts_with("[goat work queue]")
        || lower.starts_with("[goat runtime note:")
        || lower.starts_with("[goat: the agent in goat thread")
        || lower.starts_with("[goat: this message came through goat's tools")
}

fn is_internal_tail_after_no_reply(raw_tail: &str, streaming: bool) -> bool {
    let stripped = strip_protocol_blocks(
        raw_tail,
        BlockRules {
            assume_protocol_context: true,
            reply: true,
            streaming,
            // Until the reply ends, a tag right after the marker may still be a leak.
            after_echo: streaming,
        },
    );
    let stripped_trim = stripped.text.trim();
    if stripped_trim.is_empty() {
        return true;
    }
    let tail_lines: Vec<&str> = stripped_trim
        .split('\n')
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    if tail_lines.is_empty() {
        return true;
    }
    if tail_lines
        .iter()
        .all(|line| is_standalone_role_header(line))
    {
        return true;
    }

    let first = tail_lines[0];
    if is_internal_tail_line(first) {
        if tail_lines.len() == 1 || !is_standalone_role_header(first) {
            return true;
        }
        let second = tail_lines[1];
        if is_internal_tail_line(second) {
            return true;
        }
        if streaming && tail_lines.len() == 2 {
            let lower_second = second.to_ascii_lowercase();
            if STREAMING_INTERNAL_TAIL_PREFIXES
                .iter()
                .any(|prefix| prefix.starts_with(lower_second.as_str()))
            {
                return true;
            }
        }
        return false;
    }

    if streaming && tail_lines.len() == 1 {
        let lower_first = first.to_ascii_lowercase();
        if STREAMING_INTERNAL_TAIL_PREFIXES
            .iter()
            .any(|prefix| prefix.starts_with(lower_first.as_str()))
        {
            return true;
        }
    }
    false
}

/// True when an assistant message should be completely suppressed:
/// - Standard `NO_REPLY` / `[SILENT]` placeholder (or streaming prefix, without stalling
///   non-plaintext code/live-visual fence starts like ```` ```ts ```` or ```` ```live-html ````),
/// - First non-empty line is `NO_REPLY` (plain, inline backticks, or fenced) or `[SILENT]` and
///   the rest is empty or consists only of leaked internal protocol tails,
/// - Raw leaked `<USER_REQUEST>` / `<ADDITIONAL_METADATA>` / `<remote_reports>` with no remaining
///   user-facing prose,
/// - Nothing but an engine's own directive lines (`::browser-complete{...}`).
///
/// A silent marker and a leaked echo before a real answer never hide it: the answer alone is judged.
pub fn is_suppressed_assistant_message(text: &str, streaming: bool) -> bool {
    let shown = without_directives(text, streaming);
    if shown.is_empty() && !text.trim().is_empty() {
        return true;
    }
    let text = &*shown;
    // This entry point also serves ordinary coding threads. Only a bot consumes heartbeats and nested control markup.
    if !streaming && crate::mobile_ui_contracts::is_bot_only_control(text) {
        return false;
    }
    let start = no_reply_echo_answer_start(text);
    let answer = text.get(start..).unwrap_or(text);
    is_suppressed_reply_body(answer, streaming, start > 0)
}

fn is_suppressed_reply_body(text: &str, streaming: bool, after_echo: bool) -> bool {
    if streaming && is_streaming_non_plaintext_code_fence(text) {
        return false;
    }
    if if streaming {
        could_be_no_reply_suppressed_prefix(text)
    } else {
        is_no_reply_suppressed(text)
    } {
        return true;
    }

    let trimmed = text.trim();
    if trimmed.is_empty() {
        return false;
    }

    if let Some(fenced_len) = no_reply_fenced_block_len(trimmed) {
        let raw_tail = &trimmed[fenced_len..];
        if raw_tail.trim().is_empty() || is_internal_tail_after_no_reply(raw_tail, streaming) {
            return true;
        }
    }

    let sanitized = strip_protocol_blocks(
        text,
        BlockRules {
            reply: true,
            after_echo,
            streaming,
            ..BlockRules::default()
        },
    )
    .text;
    if sanitized.is_empty() {
        return true;
    }
    // An unchanged body was already checked with its original indentation. Trimming
    // four spaces from a code example would turn it into a real engine directive.
    if sanitized != trimmed
        && if streaming {
            could_be_no_reply_suppressed_prefix(&sanitized)
        } else {
            is_no_reply_suppressed(&sanitized)
        }
    {
        return true;
    }

    let first_line = text
        .split('\n')
        .map(|l| l.trim_end_matches('\r').trim())
        .find(|l| !l.is_empty())
        .unwrap_or("");
    if has_complete_backtick_wrapping(first_line) && is_no_reply_first_line(first_line) {
        let Some(first_nl) = trimmed.find('\n') else {
            return true;
        };
        let raw_tail = &trimmed[first_nl + 1..];
        if is_internal_tail_after_no_reply(raw_tail, streaming) {
            return true;
        }
    }

    false
}
