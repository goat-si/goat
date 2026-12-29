//! Code-aware, linear-time stripper for internal Aside / Anthropic inline XML citation tags
//! (`<citation ...>`, `<cite ...>`, `<antml:citation ...>`, `<antml:cite ...>`) in persisted
//! assistant messages and `latestAnswerExcerpt` previews.
//!
//! Matches `packages/goat2-client/src/shared/citationTags.ts`: preserves fenced code blocks
//! (` ``` ` / `~~~`), inline code spans (`` `...` ``), backslash-escaped `\<...`, ordinary `<`
//! comparisons / HTML / autolinks, and unclosed/malformed tags.

use std::borrow::Cow;
use std::collections::HashMap;

const CITATION_TAGS: [&str; 4] = ["citation", "cite", "antml:citation", "antml:cite"];
const MAX_TAG_BYTES: usize = 4096;

fn is_inline_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t')
}

fn is_tag_name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b':' | b'-' | b'_')
}

fn is_citation_tag_name(bytes: &[u8]) -> bool {
    CITATION_TAGS
        .iter()
        .any(|tag| tag.as_bytes().eq_ignore_ascii_case(bytes))
}

fn match_citation_tag_end(bytes: &[u8], at: usize) -> Option<usize> {
    if bytes.get(at) != Some(&b'<') {
        return None;
    }
    let limit = bytes.len().min(at.saturating_add(MAX_TAG_BYTES));
    let mut i = at + 1;
    if i >= limit {
        return None;
    }

    let closing = bytes[i] == b'/';
    if closing {
        i += 1;
    }

    let name_start = i;
    while i < limit && is_tag_name_byte(bytes[i]) {
        i += 1;
    }
    if i == name_start || !is_citation_tag_name(&bytes[name_start..i]) {
        return None;
    }

    if closing {
        while i < limit && is_inline_space(bytes[i]) {
            i += 1;
        }
        return (i < limit && bytes[i] == b'>').then_some(i + 1);
    }

    if i >= limit {
        return None;
    }
    match bytes[i] {
        b'>' => return Some(i + 1),
        b'/' => return (i + 1 < limit && bytes[i + 1] == b'>').then_some(i + 2),
        b if is_inline_space(b) => {}
        _ => return None,
    }

    let mut quote: Option<u8> = None;
    while i < limit {
        let b = bytes[i];
        if matches!(b, b'\n' | b'\r') {
            return None;
        }
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        match b {
            b'"' | b'\'' => {
                quote = Some(b);
                i += 1;
            }
            b'<' => return None,
            b'>' => return Some(i + 1),
            b'/' => {
                return (i + 1 < limit && bytes[i + 1] == b'>').then_some(i + 2);
            }
            _ => i += 1,
        }
    }
    None
}

fn run_len(bytes: &[u8], from: usize, ch: u8) -> usize {
    let mut i = from;
    while i < bytes.len() && bytes[i] == ch {
        i += 1;
    }
    i - from
}

/// Finds the exclusive end of the current paragraph (next blank line or EOF) and maps each
/// backtick run length to the last index where that run occurs in the paragraph, so unmatched
/// backtick runs skip in O(1) instead of rescanning.
fn index_paragraph_backticks(bytes: &[u8], from: usize) -> (usize, HashMap<usize, usize>) {
    let mut last_runs = HashMap::new();
    let mut i = from;
    let mut saw_newline = false;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'`' {
            let run = run_len(bytes, i, b'`');
            last_runs.insert(run, i);
            i += run;
            saw_newline = false;
            continue;
        }
        if b == b'\n' {
            if saw_newline {
                return (i, last_runs);
            }
            saw_newline = true;
            i += 1;
            continue;
        }
        if !matches!(b, b'\r' | b' ' | b'\t') {
            saw_newline = false;
        }
        i += 1;
    }
    (bytes.len(), last_runs)
}

fn find_backtick_close(bytes: &[u8], from: usize, end: usize, ticks: usize) -> Option<usize> {
    let mut i = from;
    while i < end {
        if bytes[i] == b'`' {
            let run = run_len(bytes, i, b'`');
            if run == ticks {
                return Some(i + run);
            }
            i += run;
        } else {
            i += 1;
        }
    }
    None
}

fn has_backslash_escape_before(bytes: &[u8], at: usize) -> bool {
    let mut slashes = 0usize;
    let mut i = at;
    while i > 0 && bytes[i - 1] == b'\\' {
        slashes += 1;
        i -= 1;
    }
    !slashes.is_multiple_of(2)
}

/// Unwraps `<citation ...>inner</citation>` (plus `<cite>`, `<antml:cite>`, `<antml:citation>`)
/// to `inner` and removes self-closing variants outside Markdown fenced and inline code.
///
/// Borrows `text` without allocation when no citation tags are present.
pub fn strip_citation_tags(text: &str) -> Cow<'_, str> {
    if !text.contains('<') {
        return Cow::Borrowed(text);
    }

    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut out: Option<String> = None;
    let mut copied = 0usize;
    let mut i = 0usize;
    let mut at_line_start = true;
    let mut line_indent = 0usize;
    let mut fence_char: u8 = 0;
    let mut fence_len = 0usize;
    let mut para_cache: Option<(usize, HashMap<usize, usize>)> = None;

    while i < len {
        let b = bytes[i];

        if fence_char != 0 {
            if at_line_start {
                if b == b' ' && line_indent < 3 {
                    line_indent += 1;
                    i += 1;
                    continue;
                }
                if b == fence_char {
                    let run = run_len(bytes, i, fence_char);
                    if run >= fence_len {
                        let mut tail = i + run;
                        while tail < len && matches!(bytes[tail], b' ' | b'\t') {
                            tail += 1;
                        }
                        if tail == len || matches!(bytes[tail], b'\n' | b'\r') {
                            fence_char = 0;
                            fence_len = 0;
                            i = tail;
                            if i < len && bytes[i] == b'\r' {
                                i += 1;
                            }
                            if i < len && bytes[i] == b'\n' {
                                i += 1;
                            }
                            at_line_start = true;
                            line_indent = 0;
                            para_cache = None;
                            continue;
                        }
                    }
                }
            }
            if let Some(rel_nl) = bytes[i..].iter().position(|&c| c == b'\n') {
                i += rel_nl + 1;
                at_line_start = true;
                line_indent = 0;
                continue;
            }
            break;
        }

        if at_line_start {
            if b == b' ' && line_indent < 3 {
                line_indent += 1;
                i += 1;
                continue;
            }
            if b == b'`' || b == b'~' {
                let run = run_len(bytes, i, b);
                if run >= 3 {
                    let nl = bytes[i + run..]
                        .iter()
                        .position(|&c| c == b'\n')
                        .map(|rel| i + run + rel);
                    let info_end = nl.unwrap_or(len);
                    let info_has_backtick = b == b'`' && bytes[i + run..info_end].contains(&b'`');
                    if !info_has_backtick {
                        fence_char = b;
                        fence_len = run;
                        para_cache = None;
                        match nl {
                            Some(pos) => {
                                i = pos + 1;
                                at_line_start = true;
                                line_indent = 0;
                                continue;
                            }
                            None => break,
                        }
                    }
                }
            }
            at_line_start = false;
        }

        if b == b'\n' {
            at_line_start = true;
            line_indent = 0;
            i += 1;
            continue;
        }

        if b == b'`' {
            if has_backslash_escape_before(bytes, i) {
                i += 1;
                continue;
            }
            let run = run_len(bytes, i, b'`');
            let (para_end, last_runs) = match para_cache {
                Some((end, ref map)) if i < end => (end, map),
                _ => {
                    para_cache = Some(index_paragraph_backticks(bytes, i));
                    let (end, ref map) = *para_cache.as_ref().expect("just set");
                    (end, map)
                }
            };
            if last_runs.get(&run).is_some_and(|&last| last > i)
                && let Some(close) = find_backtick_close(bytes, i + run, para_end, run)
            {
                i = close;
                continue;
            }
            i += run;
            continue;
        }

        if b == b'<'
            && (bytes.get(i + 1) == Some(&b'/') || !has_backslash_escape_before(bytes, i))
            && let Some(tag_end) = match_citation_tag_end(bytes, i)
        {
            let buf = out.get_or_insert_with(|| String::with_capacity(len));
            buf.push_str(&text[copied..i]);
            copied = tag_end;
            i = tag_end;
            continue;
        }

        i += 1;
    }

    match out {
        None => Cow::Borrowed(text),
        Some(mut buf) => {
            buf.push_str(&text[copied..]);
            Cow::Owned(buf)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unwraps_korean_repros_and_borrows_clean_text() {
        let plain = "plain text with <div>ok</div> and x < 5";
        assert!(matches!(strip_citation_tags(plain), Cow::Borrowed(_)));

        let ex1 = "이름은 카본인데 <citation refs=\"VKVvM9weAuqsagapmm6N9\">소재는 아라미드이고, AR 필름 2장이 같이 들어 있어</citation>.";
        assert_eq!(
            strip_citation_tags(ex1),
            "이름은 카본인데 소재는 아라미드이고, AR 필름 2장이 같이 들어 있어."
        );

        let ex2 = "필름 가운데에 선이 보여도 바로 떼지 마. <citation refs=\"z59M_JCArcmBhJuGgJBsV\">시간이 지나면 보통 옅어진다</citation>고 삼성이 안내하고 있어.";
        assert_eq!(
            strip_citation_tags(ex2),
            "필름 가운데에 선이 보여도 바로 떼지 마. 시간이 지나면 보통 옅어진다고 삼성이 안내하고 있어."
        );
    }

    #[test]
    fn preserves_code_blocks_inline_code_and_unclosed_tags() {
        let input = "```xml\n<citation refs=\"a\">keep</citation>\n```\ninline `<cite index=\"1\">k</cite>` <antml:cite index=\"2\">unwrap</antml:cite> <citation refs=\"x\"/> tail <citation refs=\"open";
        assert_eq!(
            strip_citation_tags(input),
            "```xml\n<citation refs=\"a\">keep</citation>\n```\ninline `<cite index=\"1\">k</cite>` unwrap  tail <citation refs=\"open"
        );
    }

    #[test]
    fn cgate_regressions_unclosed_newline_and_escaped_backticks() {
        let blockquote = "The stream truncated at <citation refs=\"abc\"\n> This is a blockquote on the next line";
        assert_eq!(strip_citation_tags(blockquote), blockquote);

        let prose = "Malformed <citation refs=\"unclosed\nValue is 15\" and x > 5.";
        assert_eq!(strip_citation_tags(prose), prose);

        let escaped = "Use \\` to quote: <citation refs=\"a\">hello</citation> and \\` again.";
        assert_eq!(
            strip_citation_tags(escaped),
            "Use \\` to quote: hello and \\` again."
        );
    }
}
