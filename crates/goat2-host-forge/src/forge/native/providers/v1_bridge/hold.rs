//! `pr.merge_hold`: `pullRequestHoldReason` (`apps/forge-helper/src/pr-writes.ts:14-20`) and the
//! prose lines it reads (`markdown-text-lines.ts`).
//!
//! The helper parses the description with remark + remark-gfm and keeps the text of paragraphs and
//! headings at any depth of blockquotes and lists. No Markdown parser is in the workspace and this
//! lane adds no dependency, so [markdown_text_lines] is a hand-written CommonMark/GFM subset. Its
//! tests are cases whose expected lines come from running the helper's `markdownTextLines`.
//! Known gaps against remark: footnote definitions are read as plain paragraphs, nested emphasis
//! with unequal delimiter runs is unwrapped as whole runs, list items interrupting a paragraph and
//! HTML block kinds 2-5 (processing instructions, declarations, CDATA) are not recognized, and a
//! table ends only at a blank line.

use serde_json::Value;

/// `pullRequestHoldReason`: `draft`, a hold label, or a description line starting `HOLD`.
pub(crate) fn hold_reason(detail: &Value) -> Option<&'static str> {
    if detail.get("isDraft") == Some(&Value::Bool(true)) {
        return Some("draft");
    }
    let held = |name: &str| {
        let lower: String = name
            .trim()
            .to_lowercase()
            .chars()
            .filter(|c| *c != '\'' && *c != '\u{2019}')
            .collect();
        let mut slug = String::new();
        for c in lower.chars() {
            if c.is_ascii_lowercase() || c.is_ascii_digit() {
                slug.push(c);
            } else if !slug.ends_with('-') {
                slug.push('-');
            }
        }
        let slug = slug.trim_matches('-');
        matches!(slug, "hold" | "on-hold" | "do-not-merge" | "dont-merge")
    };
    if detail
        .get("labels")
        .and_then(Value::as_array)
        .is_some_and(|labels| {
            labels
                .iter()
                .filter_map(|label| label.get("name").and_then(Value::as_str))
                .any(held)
        })
    {
        return Some("label");
    }
    let body = detail
        .get("body")
        .and_then(Value::as_str)
        .unwrap_or_default();
    markdown_text_lines(body)
        .iter()
        .any(|line| {
            line.strip_prefix("HOLD").is_some_and(|rest| {
                rest.chars()
                    .next()
                    .is_none_or(|c| !(c.is_ascii_alphanumeric() || c == '_'))
            })
        })
        .then_some("description")
}

fn indent(line: &str) -> usize {
    let mut width = 0;
    for c in line.chars() {
        match c {
            ' ' => width += 1,
            '\t' => width += 4 - width % 4,
            _ => break,
        }
    }
    width
}

/// Drop up to `width` columns of leading whitespace.
fn dedent(line: &str, width: usize) -> &str {
    let mut used = 0;
    for (at, c) in line.char_indices() {
        if used >= width {
            return &line[at..];
        }
        match c {
            ' ' => used += 1,
            '\t' => used += 4 - used % 4,
            _ => return &line[at..],
        }
    }
    ""
}

fn thematic(line: &str) -> bool {
    let compact: String = line.chars().filter(|c| !c.is_whitespace()).collect();
    compact.len() >= 3
        && indent(line) < 4
        && ['-', '*', '_']
            .iter()
            .any(|m| compact.chars().all(|c| c == *m))
}

/// A list marker at the start of `line` (after up to 3 spaces): the content's column, and the
/// item's first line with the marker and its padding removed.
fn list_marker(line: &str) -> Option<(usize, &str)> {
    let lead = indent(line);
    if lead > 3 {
        return None;
    }
    let rest = line.trim_start();
    let marker = if rest.starts_with(['-', '*', '+']) {
        1
    } else {
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if !(1..=9).contains(&digits) || !rest[digits..].starts_with(['.', ')']) {
            return None;
        }
        digits + 1
    };
    let after = &rest[marker..];
    if !(after.is_empty() || after.starts_with([' ', '\t'])) {
        return None;
    }
    if after.trim().is_empty() {
        return Some((lead + marker + 1, ""));
    }
    let pad = indent(after);
    // Five or more spaces after the marker start indented code inside the item: keep four.
    let (pad, content) = if pad > 4 {
        (1, dedent(after, 1))
    } else {
        (pad, after.trim_start())
    };
    Some((lead + marker + pad, content))
}

fn task_marker(text: &str) -> &str {
    for marker in ["[ ] ", "[x] ", "[X] "] {
        if let Some(rest) = text.strip_prefix(marker) {
            return rest;
        }
    }
    text
}

const BLOCK_TAGS: &[&str] = &[
    "address",
    "article",
    "aside",
    "base",
    "basefont",
    "blockquote",
    "body",
    "caption",
    "center",
    "col",
    "colgroup",
    "dd",
    "details",
    "dialog",
    "dir",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "frame",
    "frameset",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "head",
    "header",
    "hr",
    "html",
    "iframe",
    "legend",
    "li",
    "link",
    "main",
    "menu",
    "menuitem",
    "nav",
    "noframes",
    "ol",
    "optgroup",
    "option",
    "p",
    "param",
    "search",
    "section",
    "summary",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "title",
    "tr",
    "track",
    "ul",
];

enum HtmlEnd {
    Comment,
    Raw(&'static str),
    Blank,
}

fn html_closes(end: &HtmlEnd, line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    match end {
        HtmlEnd::Comment => lower.contains("-->"),
        HtmlEnd::Raw(tag) => lower.contains(tag),
        HtmlEnd::Blank => line.trim().is_empty(),
    }
}

fn html_start(line: &str, paragraph: bool) -> Option<HtmlEnd> {
    if indent(line) > 3 {
        return None;
    }
    let text = line.trim_start();
    let lower = text.to_ascii_lowercase();
    if lower.starts_with("<!--") {
        return Some(HtmlEnd::Comment);
    }
    for (tag, end) in [
        ("<script", "</script>"),
        ("<pre", "</pre>"),
        ("<style", "</style>"),
        ("<textarea", "</textarea>"),
    ] {
        if lower.starts_with(tag)
            && lower[tag.len()..]
                .chars()
                .next()
                .is_none_or(|c| c == '>' || c.is_whitespace())
        {
            return Some(HtmlEnd::Raw(end));
        }
    }
    let name_start = lower
        .strip_prefix("</")
        .or_else(|| lower.strip_prefix('<'))?;
    let name: String = name_start
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect();
    let after = &name_start[name.len()..];
    if BLOCK_TAGS.contains(&name.as_str())
        && (after.is_empty() || after.starts_with([' ', '\t', '>']) || after.starts_with("/>"))
    {
        return Some(HtmlEnd::Blank);
    }
    // Kind 7: one complete tag alone on its line; it cannot interrupt a paragraph.
    let alone = name.starts_with(|c: char| c.is_ascii_alphabetic())
        && (after.starts_with([' ', '\t', '>']) || after.starts_with("/>"))
        && text.trim_end().ends_with('>')
        && text.matches('<').count() == 1;
    (alone && !paragraph).then_some(HtmlEnd::Blank)
}

fn delimiter_row(line: &str) -> bool {
    let row = line.trim().trim_matches('|');
    !row.is_empty()
        && row.split('|').all(|cell| {
            let cell = cell.trim().trim_start_matches(':').trim_end_matches(':');
            !cell.is_empty() && cell.chars().all(|c| c == '-')
        })
}

fn flush(paragraph: &mut Vec<String>, out: &mut Vec<String>) {
    if !paragraph.is_empty() {
        out.extend(inline_lines(&paragraph.join("\n")));
        paragraph.clear();
    }
}

/// The prose lines of GitHub-flavored Markdown (see the module notes for the subset).
pub(crate) fn markdown_text_lines(markdown: &str) -> Vec<String> {
    let lines: Vec<&str> = markdown
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect();
    let mut out = Vec::new();
    let mut paragraph: Vec<String> = Vec::new();
    let mut fence: Option<(char, usize)> = None;
    let mut html: Option<HtmlEnd> = None;
    let mut table = false;
    let mut list_indent: Option<usize> = None;
    for (index, raw) in lines.iter().enumerate() {
        let mut line: &str = raw;
        if let Some(width) = list_indent
            && !line.trim().is_empty()
            && indent(line) >= width
        {
            line = dedent(line, width);
        } else if !line.trim().is_empty() && list_marker(line).is_none() && paragraph.is_empty() {
            list_indent = None;
        }
        // Containers: blockquote markers and list items, nested in any order.
        loop {
            let trimmed = line.trim_start();
            if indent(line) < 4 && trimmed.starts_with('>') {
                let rest = &trimmed[1..];
                line = rest.strip_prefix(' ').unwrap_or(rest);
                continue;
            }
            if fence.is_none()
                && html.is_none()
                && !thematic(line)
                && let Some((width, content)) = list_marker(line)
            {
                flush(&mut paragraph, &mut out);
                list_indent = Some(width);
                line = task_marker(content);
                continue;
            }
            break;
        }
        if let Some((mark, length)) = fence {
            let close = line.trim_start();
            if indent(line) < 4
                && close.chars().take_while(|c| *c == mark).count() >= length
                && close.trim_start_matches(mark).trim().is_empty()
            {
                fence = None;
            }
            continue;
        }
        if let Some(end) = &html {
            if html_closes(end, line) {
                html = None;
            }
            continue;
        }
        if line.trim().is_empty() {
            flush(&mut paragraph, &mut out);
            table = false;
            continue;
        }
        if table {
            continue;
        }
        let text = line.trim_start();
        if indent(line) >= 4 {
            // Indented code, unless it continues an open paragraph.
            if !paragraph.is_empty() {
                paragraph.push(text.to_owned());
            }
            continue;
        }
        for mark in ['\x60', '~'] {
            let run = text.chars().take_while(|c| *c == mark).count();
            if run >= 3 && !(mark == '\x60' && text[run..].contains('\x60')) {
                fence = Some((mark, run));
            }
        }
        if fence.is_some() {
            flush(&mut paragraph, &mut out);
            continue;
        }
        if let Some(end) = html_start(line, !paragraph.is_empty()) {
            flush(&mut paragraph, &mut out);
            let closed = !matches!(end, HtmlEnd::Blank) && html_closes(&end, line);
            if !closed {
                html = Some(end);
            }
            continue;
        }
        let bare = text.trim_end();
        let setext = !paragraph.is_empty()
            && (bare.chars().all(|c| c == '=') || bare.chars().all(|c| c == '-'));
        if setext || thematic(line) {
            flush(&mut paragraph, &mut out);
            continue;
        }
        let hashes = text.chars().take_while(|c| *c == '#').count();
        if (1..=6).contains(&hashes)
            && text[hashes..]
                .chars()
                .next()
                .is_none_or(|c| c == ' ' || c == '\t')
        {
            flush(&mut paragraph, &mut out);
            let mut heading = text[hashes..].trim();
            let closing = heading.trim_end_matches('#');
            if closing.is_empty() || closing.ends_with([' ', '\t']) {
                heading = closing.trim_end();
            }
            out.extend(inline_lines(heading));
            continue;
        }
        if paragraph.is_empty() {
            let reference = text.starts_with('[')
                && !text.starts_with("[^")
                && text
                    .find("]:")
                    .is_some_and(|at| at > 1 && !text[1..at].contains(']'));
            if reference {
                continue;
            }
            if text.contains('|') && lines.get(index + 1).is_some_and(|next| delimiter_row(next)) {
                table = true;
                continue;
            }
        }
        paragraph.push(text.to_owned());
    }
    flush(&mut paragraph, &mut out);
    out
}

enum Token {
    Text(String),
    Delim {
        mark: char,
        run: usize,
        open: bool,
        close: bool,
    },
}

/// The rendered text of one paragraph or heading, split into trimmed lines.
fn inline_lines(text: &str) -> Vec<String> {
    let mut joined = String::new();
    for (index, line) in text.split('\n').enumerate() {
        if index > 0 {
            joined.push('\n');
        }
        let line = line.trim_end();
        joined.push_str(line.strip_suffix('\\').unwrap_or(line));
    }
    render(&joined)
        .split('\n')
        .map(|line| line.trim().to_owned())
        .collect()
}

const TICK: char = '\x60';

fn render(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut tokens: Vec<Token> = Vec::new();
    let mut plain = String::new();
    let mut at = 0;
    while at < chars.len() {
        let c = chars[at];
        if c == '\\' && chars.get(at + 1).is_some_and(char::is_ascii_punctuation) {
            plain.push(chars[at + 1]);
            at += 2;
            continue;
        }
        if c == TICK {
            let run = chars[at..].iter().take_while(|x| **x == TICK).count();
            if let Some(end) = closing_run(&chars, at + run, run) {
                let code: String = chars[at + run..end]
                    .iter()
                    .map(|c| if *c == '\n' { ' ' } else { *c })
                    .collect();
                let strip =
                    code.chars().count() > 2 && code.starts_with(' ') && code.ends_with(' ');
                plain.push_str(if strip {
                    &code[1..code.len() - 1]
                } else {
                    &code
                });
                at = end + run;
            } else {
                plain.extend(&chars[at..at + run]);
                at += run;
            }
            continue;
        }
        let image = c == '!' && chars.get(at + 1) == Some(&'[');
        if c == '[' || image {
            let open = at + usize::from(image);
            if chars.get(open + 1) != Some(&'^')
                && let Some((label_end, end)) = link_end(&chars, open)
            {
                if !image {
                    let label: String = chars[open + 1..label_end].iter().collect();
                    plain.push_str(&render(&label));
                }
                at = end;
                continue;
            }
        }
        if c == '<'
            && let Some(end) = chars[at..].iter().position(|x| *x == '>').map(|p| at + p)
        {
            let inner: String = chars[at + 1..end].iter().collect();
            if inner.contains(':')
                && !inner.contains(char::is_whitespace)
                && !inner.starts_with('/')
            {
                plain.push_str(&inner);
                at = end + 1;
                continue;
            }
            if inner.starts_with("!--")
                || inner
                    .trim_start_matches('/')
                    .starts_with(|c: char| c.is_ascii_alphabetic())
            {
                at = end + 1;
                continue;
            }
        }
        if matches!(c, '*' | '_' | '~') {
            let run = chars[at..].iter().take_while(|x| **x == c).count();
            let before = at.checked_sub(1).map(|i| chars[i]);
            let after = chars.get(at + run).copied();
            let mut open = after.is_some_and(|x| !x.is_whitespace());
            let mut close = before.is_some_and(|x| !x.is_whitespace());
            if c == '_' {
                open &= before.is_none_or(|x| !x.is_alphanumeric());
                close &= after.is_none_or(|x| !x.is_alphanumeric());
            }
            if !plain.is_empty() {
                tokens.push(Token::Text(std::mem::take(&mut plain)));
            }
            tokens.push(Token::Delim {
                mark: c,
                run,
                open,
                close,
            });
            at += run;
            continue;
        }
        plain.push(c);
        at += 1;
    }
    if !plain.is_empty() {
        tokens.push(Token::Text(plain));
    }
    unwrap_emphasis(&tokens)
}

/// Pair each closing run with the nearest earlier opening run of the same mark; paired runs are
/// emphasis or strikethrough and disappear, unpaired ones stay as text.
fn unwrap_emphasis(tokens: &[Token]) -> String {
    let mut used = vec![false; tokens.len()];
    for index in 0..tokens.len() {
        let Token::Delim {
            mark,
            run,
            close: true,
            ..
        } = tokens[index]
        else {
            continue;
        };
        if used[index] {
            continue;
        }
        let opener = (0..index).rev().find(|&j| {
            !used[j]
                && matches!(tokens[j], Token::Delim { mark: m, run: r, open: true, .. }
                    if m == mark && (mark != '~' || r == run))
        });
        if let Some(j) = opener {
            used[j] = true;
            used[index] = true;
        }
    }
    let mut out = String::new();
    for (index, token) in tokens.iter().enumerate() {
        match token {
            Token::Text(text) => out.push_str(text),
            Token::Delim { mark, run, .. } if !used[index] => {
                out.extend(std::iter::repeat_n(*mark, *run));
            }
            Token::Delim { .. } => {}
        }
    }
    out
}

fn closing_run(chars: &[char], from: usize, run: usize) -> Option<usize> {
    let mut at = from;
    while at < chars.len() {
        if chars[at] == TICK {
            let length = chars[at..].iter().take_while(|x| **x == TICK).count();
            if length == run {
                return Some(at);
            }
            at += length;
        } else {
            at += 1;
        }
    }
    None
}

/// A link or image starting at `open` (`[label](destination)` or `[label][ref]`):
/// the label's closing bracket and the index after the whole construct.
fn link_end(chars: &[char], open: usize) -> Option<(usize, usize)> {
    let mut depth = 0usize;
    let mut at = open;
    let label_end = loop {
        match chars.get(at)? {
            '\\' => at += 1,
            '[' => depth += 1,
            ']' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    break at;
                }
            }
            _ => {}
        }
        at += 1;
    };
    let close = match chars.get(label_end + 1) {
        Some('(') => ')',
        Some('[') => ']',
        _ => return None,
    };
    let length = chars
        .get(label_end + 2..)?
        .iter()
        .position(|c| *c == close)?;
    Some((label_end, label_end + 2 + length + 1))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{hold_reason, markdown_text_lines};

    /// Inputs and the lines the helper's `markdownTextLines` (remark + remark-gfm) returned for
    /// them, recorded by running `apps/forge-helper/src/markdown-text-lines.ts`.
    const RECORDED: &[(&str, &[&str])] = &[
        ("HOLD", &["HOLD"]),
        ("HOLDING", &["HOLDING"]),
        ("**HOLD** please", &["HOLD please"]),
        ("> HOLD", &["HOLD"]),
        ("- HOLD", &["HOLD"]),
        ("1. HOLD", &["HOLD"]),
        ("* [ ] HOLD", &["HOLD"]),
        ("<!-- HOLD -->", &[]),
        ("    HOLD", &[]),
        ("```\nHOLD\n```", &[]),
        ("~~~~\nHOLD\n~~~\nstill\n~~~~\nafter", &["after"]),
        ("# HOLD #", &["HOLD"]),
        ("Intro\nHOLD later", &["Intro", "HOLD later"]),
        ("a  \nHOLD", &["a", "HOLD"]),
        ("[HOLD](http://x)", &["HOLD"]),
        ("![HOLD](http://x)", &[""]),
        ("`HOLD`", &["HOLD"]),
        ("| a | b |\n| - | - |\n| HOLD | x |", &[]),
        ("<div>\nHOLD\n</div>", &[]),
        ("_HOLD_ now", &["HOLD now"]),
        ("\\HOLD", &["\\HOLD"]),
        ("Title\n=====\nHOLD", &["Title", "HOLD"]),
        ("<b>HOLD</b>", &["HOLD"]),
        ("HOLD: wait", &["HOLD: wait"]),
        ("- a\n\n    HOLD", &["a", "HOLD"]),
        ("Para\n    HOLD", &["Para", "HOLD"]),
        ("[x]: http://y\nHOLD", &["HOLD"]),
        ("~~HOLD~~", &["HOLD"]),
        ("H\\\nHOLD", &["H", "HOLD"]),
        ("[^1] HOLD", &["[^1] HOLD"]),
        ("Text<br>HOLD", &["TextHOLD"]),
        ("> - > HOLD", &["HOLD"]),
        ("    \n\tHOLD", &[]),
        ("<details>\n<summary>HOLD</summary>\n</details>", &[]),
        ("***\nHOLD", &["HOLD"]),
        ("HOLD\n---", &["HOLD"]),
        (
            "Do not merge\n\nHOLD until #12 lands",
            &["Do not merge", "HOLD until #12 lands"],
        ),
        ("*HOLD*", &["HOLD"]),
        ("HOLD_X", &["HOLD_X"]),
        ("<https://x.y/HOLD>", &["https://x.y/HOLD"]),
        ("  HOLD", &["HOLD"]),
    ];

    #[test]
    fn prose_lines_match_the_helper_recording() {
        let mismatches: Vec<String> = RECORDED
            .iter()
            .filter_map(|(input, expected)| {
                let actual = markdown_text_lines(input);
                (actual != *expected).then(|| format!("{input:?}: {actual:?} != {expected:?}"))
            })
            .collect();
        assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
    }

    /// Degenerate and truncated constructs end, never panic, and never loop.
    #[test]
    fn degenerate_markdown_terminates() {
        let pieces = [
            "-", "*", "+", "1.", "1)", ">", "- -", ">-", "- [ ]", "```", "~~~", "<", "<!--", "[",
            "![", "](", "**", "__", "~~", "\\", "#", "|", "\t", "    ", "é", "<div", "[^1]:",
        ];
        for a in pieces {
            for b in pieces {
                for joiner in ["", " ", "\n", "\n\n"] {
                    let _ = markdown_text_lines(&format!("{a}{joiner}{b}"));
                }
            }
        }
    }

    #[test]
    fn hold_reasons_follow_the_helper_order() {
        let detail = |labels: serde_json::Value, body: &str| json!({"isDraft": false, "labels": labels, "body": body});
        assert_eq!(
            hold_reason(&json!({"isDraft": true, "labels": [{"name": "hold"}], "body": "HOLD"})),
            Some("draft")
        );
        for name in [
            "Hold",
            " On Hold ",
            "do-not-merge",
            "Don\u{2019}t merge",
            "DONT_MERGE",
        ] {
            assert_eq!(
                hold_reason(&detail(json!([{"name": name}]), "")),
                Some("label"),
                "{name}"
            );
        }
        assert_eq!(
            hold_reason(&detail(json!([{"name": "holding"}]), "> **HOLD** for #4")),
            Some("description")
        );
        assert_eq!(
            hold_reason(&detail(json!([]), "```\nHOLD\n```\nHOLDING")),
            None
        );
    }
}
