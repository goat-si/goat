//! Assistant protocol-tag sanitizer and `NO_REPLY` / `[SILENT]` suppression helpers.
//!
//! 1:1 pure-Rust port of `apps/mobile/src/lib/mobileInternalTurnNotice.ts`
//! (`noReplyFencedBlockLength`, `sanitizeMobileAssistantText`,
//! `isSuppressedMobileAssistantMessage`) without backtracking regexes.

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

fn match_line_start_open_protocol_tag(line: &str) -> Option<(&'static str, usize)> {
    let trimmed_start = line.trim_start_matches([' ', '\t']);
    let lead = line.len() - trimmed_start.len();
    for (tag, literal) in [
        ("USER_REQUEST", "<user_request>"),
        ("ADDITIONAL_METADATA", "<additional_metadata>"),
    ] {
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
        if let Some(rest) = match_line_start_close_protocol_tag(line, tag)
            && rest.trim().is_empty()
        {
            return true;
        }
    }
    false
}

fn is_host_envelope_inline(line: &str, after_open_idx: usize) -> bool {
    let after = &line[after_open_idx..];
    let lower = after.to_ascii_lowercase();
    lower.starts_with("[goat ")
        || lower.starts_with("<remote_reports>")
        || lower.starts_with("<remote_reports ")
}

fn is_stray_remote_reports_line(line: &str) -> bool {
    let t = line.trim().to_ascii_lowercase();
    t == "<remote_reports>" || t == "</remote_reports>"
}

fn strip_trailing_remote_reports_close(line: &str) -> Option<&str> {
    let trimmed_end = line.trim_end_matches([' ', '\t']);
    let suffix = "</remote_reports>";
    if trimmed_end.len() >= suffix.len()
        && trimmed_end.is_char_boundary(trimmed_end.len() - suffix.len())
        && trimmed_end[trimmed_end.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
    {
        return Some(trimmed_end[..trimmed_end.len() - suffix.len()].trim_end_matches([' ', '\t']));
    }
    None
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

/// Strips raw `<USER_REQUEST>...</USER_REQUEST>`, `<ADDITIONAL_METADATA>...</ADDITIONAL_METADATA>`,
/// and stray `</remote_reports>` protocol blocks leaked at line start outside fenced code blocks.
///
/// External fenced code examples and inline prose mentions stay intact; fenced code blocks *inside*
/// an open protocol block are consumed until the real line-start closing tag.
pub fn sanitize_assistant_text(text: &str, assume_protocol_context: bool) -> String {
    let lower_check = text.to_ascii_lowercase();
    if !lower_check.contains("<user_request>")
        && !lower_check.contains("<additional_metadata>")
        && !lower_check.contains("</user_request>")
        && !lower_check.contains("</additional_metadata>")
        && !lower_check.contains("</remote_reports>")
        && !lower_check.contains("<remote_reports>")
    {
        return text.to_owned();
    }

    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = normalized.split('\n').collect();
    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    let mut fence: Option<(char, usize)> = None;
    let mut active_protocol_tag: Option<&'static str> = None;
    let mut inner_fence: Option<(char, usize)> = None;
    let mut stripped_any_protocol = assume_protocol_context;

    for (line_index, &raw_line) in lines.iter().enumerate() {
        let mut line = raw_line;

        if let Some(active_tag) = active_protocol_tag {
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
            if let Some(after_close) = match_line_start_close_protocol_tag(line, active_tag) {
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

        if is_stray_remote_reports_line(line) {
            continue;
        }
        if let Some(without_close) = strip_trailing_remote_reports_close(line) {
            line = without_close;
            if line.trim().is_empty() {
                continue;
            }
        }

        if let Some((opened_tag, after_open_idx)) = match_line_start_open_protocol_tag(line) {
            let prev_non_empty = out.iter().rev().map(|s| s.trim()).find(|s| !s.is_empty());
            let preceded_by_header = prev_non_empty.is_some_and(|prev| {
                is_standalone_role_header(prev)
                    || is_no_reply_first_line(prev)
                    || is_silent_first_line(prev)
            });
            let strong_context = stripped_any_protocol || preceded_by_header;
            let trimmed_line = line.trim();
            let upper_trimmed = trimmed_line.to_ascii_uppercase();
            let open_literal = format!("<{opened_tag}>");
            let close_literal = format!("</{opened_tag}>");
            let is_standalone_open = upper_trimmed == open_literal;
            let is_whole_line_block =
                upper_trimmed.starts_with(&open_literal) && upper_trimmed.ends_with(&close_literal);
            let is_structural_open = is_standalone_open
                || is_whole_line_block
                || strong_context
                || is_host_envelope_inline(line, after_open_idx)
                || has_line_start_closing_tag_ahead(&lines, line_index + 1, opened_tag);

            if !is_structural_open {
                out.push(line.to_owned());
                continue;
            }

            stripped_any_protocol = true;
            while out.last().is_some_and(|s| s.trim().is_empty()) {
                out.pop();
            }
            if out.last().is_some_and(|s| is_standalone_role_header(s)) {
                out.pop();
            }

            let mut cursor = line;
            loop {
                let Some((tag, after_idx)) = match_line_start_open_protocol_tag(cursor) else {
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

        let upper_trimmed = line.trim().to_ascii_uppercase();
        if upper_trimmed == "</USER_REQUEST>" || upper_trimmed == "</ADDITIONAL_METADATA>" {
            continue;
        }

        out.push(line.to_owned());
    }

    let joined = out.join("\n");
    collapse_triple_newlines(&joined).trim().to_owned()
}

fn strip_leaked_remote_reports_blocks(input: &str) -> String {
    let normalized = input.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = String::with_capacity(normalized.len());
    let mut in_block = false;
    for line in normalized.split('\n') {
        let trimmed = line.trim_start_matches([' ', '\t']);
        let lower = trimmed.to_ascii_lowercase();
        if !in_block {
            if lower.starts_with("<remote_reports>") {
                if find_ascii_ci(&trimmed["<remote_reports>".len()..], "</remote_reports>")
                    .is_none()
                {
                    in_block = true;
                }
                continue;
            }
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(line);
        } else if find_ascii_ci(line, "</remote_reports>").is_some() {
            in_block = false;
        }
    }
    out
}

fn is_internal_tail_line(line: &str) -> bool {
    if is_standalone_role_header(line) {
        return true;
    }
    let lower = line.to_ascii_lowercase();
    lower.starts_with("<user_request>")
        || lower.starts_with("<user_request ")
        || lower.starts_with("</user_request>")
        || lower.starts_with("<additional_metadata>")
        || lower.starts_with("<additional_metadata ")
        || lower.starts_with("</additional_metadata>")
        || lower.starts_with("<remote_reports>")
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
    let sanitized = sanitize_assistant_text(raw_tail, true);
    let stripped = strip_leaked_remote_reports_blocks(&sanitized);
    let stripped_trim = stripped.trim();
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
/// - Raw leaked `<USER_REQUEST>` / `<ADDITIONAL_METADATA>` with no remaining user-facing prose.
pub fn is_suppressed_assistant_message(text: &str, streaming: bool) -> bool {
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

    let sanitized = sanitize_assistant_text(text, false);
    if sanitized.is_empty() {
        return true;
    }
    if if streaming {
        could_be_no_reply_suppressed_prefix(&sanitized)
    } else {
        is_no_reply_suppressed(&sanitized)
    } {
        return true;
    }

    let first_line = text
        .split('\n')
        .map(|l| l.trim_end_matches('\r').trim())
        .find(|l| !l.is_empty())
        .unwrap_or("");
    if is_silent_first_line(first_line) {
        return true;
    }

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
