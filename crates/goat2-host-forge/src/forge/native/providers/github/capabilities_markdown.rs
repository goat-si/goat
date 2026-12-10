//! Extract visible prose for merge holds (the helper uses remark-parse and remark-gfm).

/// The subset of GFM block and inline syntax relevant to visible paragraph and heading text.
pub(crate) fn markdown_text_lines(markdown: &str) -> Vec<String> {
    let mut definitions = std::collections::HashSet::new();
    let mut definition_fence: Option<(char, usize)> = None;
    let mut definition_comment = false;
    for line in markdown.lines() {
        let trimmed = line.trim_start();
        if definition_comment {
            if trimmed.contains("-->") {
                definition_comment = false;
            }
            continue;
        }
        if let Some((ch, count)) = definition_fence {
            if trimmed.chars().take_while(|c| *c == ch).count() >= count {
                definition_fence = None;
            }
            continue;
        }
        if trimmed.starts_with("<!--") {
            definition_comment = !trimmed.contains("-->");
            continue;
        }
        if let Some(ch @ ('`' | '~')) = trimmed.chars().next() {
            let count = trimmed.chars().take_while(|c| *c == ch).count();
            if count >= 3 {
                definition_fence = Some((ch, count));
                continue;
            }
        }
        if line.len() - trimmed.len() >= 4 {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix('[')
            && let Some(end) = rest.find("]:")
            && !rest[end + 2..].trim().is_empty()
        {
            definitions.insert(rest[..end].to_lowercase());
        }
    }
    let mut out = Vec::new();
    let mut fence: Option<(char, usize)> = None;
    let mut html: Option<&str> = None;
    let mut paragraph = false;
    let mut in_list = false;
    let lines: Vec<&str> = markdown.lines().collect();
    let mut in_table = false;
    for (index, raw) in lines.iter().enumerate() {
        let separator = |line: &str| {
            let line = line.trim().trim_matches('|');
            line.contains('-')
                && line
                    .chars()
                    .all(|c| matches!(c, '-' | ':' | '|' | ' ' | '\t'))
        };
        if in_table {
            if raw.trim().is_empty() || !raw.contains('|') {
                in_table = false;
            } else {
                continue;
            }
        }
        if raw.contains('|') && lines.get(index + 1).is_some_and(|line| separator(line)) {
            in_table = true;
            continue;
        }
        let mut line = *raw;
        if !paragraph
            && !raw.starts_with(' ')
            && !raw.starts_with('\t')
            && !raw.starts_with("- ")
            && !raw.starts_with("+ ")
            && !raw.starts_with("* ")
            && !raw.trim().is_empty()
        {
            in_list = false;
        }
        // Peel containers in nesting order. Indentation within list items is handled below.
        loop {
            let trimmed = line.trim_start_matches(' ');
            let spaces = line.len() - trimmed.len();
            if spaces > 3 && !in_list {
                break;
            }
            if let Some(rest) = trimmed.strip_prefix('>') {
                line = rest.strip_prefix(' ').unwrap_or(rest);
                continue;
            }
            let bytes = trimmed.as_bytes();
            let marker =
                if bytes.len() >= 2 && b"-*+".contains(&bytes[0]) && bytes[1].is_ascii_whitespace()
                {
                    Some(2)
                } else {
                    let digits = bytes.iter().take_while(|b| b.is_ascii_digit()).count();
                    (digits > 0
                        && digits <= 9
                        && bytes.get(digits).is_some_and(|b| *b == b'.' || *b == b')')
                        && bytes.get(digits + 1).is_some_and(u8::is_ascii_whitespace))
                    .then_some(digits + 2)
                };
            if let Some(n) = marker {
                in_list = true;
                line = &trimmed[n..];
                continue;
            }
            break;
        }
        let trimmed = line.trim_start();
        if let Some(end) = html {
            if (end.is_empty() && trimmed.is_empty()) || (!end.is_empty() && trimmed.contains(end))
            {
                html = None;
            }
            continue;
        }
        if let Some((ch, count)) = fence {
            let n = trimmed.chars().take_while(|c| *c == ch).count();
            if n >= count && trimmed[n..].trim().is_empty() {
                fence = None;
            }
            continue;
        }
        let indent = line.len() - line.trim_start_matches(' ').len();
        let indent = if in_list {
            indent.saturating_sub(2)
        } else {
            indent
        };
        if (indent >= 4 || line.starts_with('\t')) && !paragraph {
            continue;
        }
        let n = trimmed
            .chars()
            .take_while(|c| *c == '`' || *c == '~')
            .count();
        if n >= 3 && trimmed.chars().take(n).all(|c| trimmed.starts_with(c)) {
            if let Some(ch) = trimmed.chars().next() {
                fence = Some((ch, n));
            }
            continue;
        }
        if trimmed.starts_with("<!--") {
            if !trimmed.contains("-->") {
                html = Some("-->");
            }
            continue;
        }
        if trimmed.starts_with("<script")
            || trimmed.starts_with("<style")
            || trimmed.starts_with("<pre")
        {
            let end = if trimmed.starts_with("<script") {
                "</script>"
            } else if trimmed.starts_with("<style") {
                "</style>"
            } else {
                "</pre>"
            };
            if !trimmed.contains(end) {
                html = Some(end);
            }
            continue;
        }
        // CommonMark type-6 HTML blocks end at a blank line, even after a closing tag.
        let html_name = trimmed
            .strip_prefix('<')
            .and_then(|s| s.strip_prefix('/').or(Some(s)))
            .unwrap_or("");
        let tag = html_name
            .split(|c: char| !c.is_ascii_alphanumeric())
            .next()
            .unwrap_or("");
        if [
            "address",
            "article",
            "aside",
            "base",
            "blockquote",
            "body",
            "div",
            "dl",
            "fieldset",
            "footer",
            "form",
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
            "li",
            "main",
            "nav",
            "ol",
            "p",
            "pre",
            "section",
            "table",
            "ul",
        ]
        .iter()
        .any(|t| tag.eq_ignore_ascii_case(t))
        {
            html = Some("");
            continue;
        }
        if trimmed.is_empty() {
            paragraph = false;
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix('[')
            && let Some(end) = rest.find("]:")
            && definitions.contains(&rest[..end].to_lowercase())
        {
            continue;
        }
        let hashes = trimmed.bytes().take_while(|b| *b == b'#').count();
        let text = if (1..=6).contains(&hashes)
            && trimmed
                .as_bytes()
                .get(hashes)
                .is_some_and(u8::is_ascii_whitespace)
        {
            trimmed[hashes..].trim()
        } else {
            trimmed
        };
        let text = text
            .strip_prefix("[ ] ")
            .or_else(|| text.strip_prefix("[x] "))
            .or_else(|| text.strip_prefix("[X] "))
            .unwrap_or(text);
        let text = inline(text, &definitions);
        out.extend(text.split('\n').map(|line| line.trim().to_owned()));
        paragraph = true;
    }
    out
}

fn inline(mut text: &str, definitions: &std::collections::HashSet<String>) -> String {
    let mut out = String::new();
    while !text.is_empty() {
        let Some(ch) = text.chars().next() else {
            break;
        };
        let rest = &text[ch.len_utf8()..];
        if ch == '\\'
            && let Some(next) = rest.chars().next()
            && next.is_ascii_punctuation()
        {
            out.push(next);
            text = &rest[next.len_utf8()..];
            continue;
        }
        if ch == '&'
            && let Some(end) = rest.find(';')
        {
            let entity = &rest[..end];
            let number = entity
                .strip_prefix("#x")
                .and_then(|n| u32::from_str_radix(n, 16).ok())
                .or_else(|| entity.strip_prefix('#').and_then(|n| n.parse().ok()));
            let decoded = number.and_then(char::from_u32).or(match entity {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "NewLine" => Some('\n'),
                "Tab" => Some('\t'),
                "nbsp" | "NonBreakingSpace" => Some('\u{00a0}'),
                "ensp" => Some('\u{2002}'),
                "emsp" => Some('\u{2003}'),
                "thinsp" | "ThinSpace" => Some('\u{2009}'),
                "hairsp" | "VeryThinSpace" => Some('\u{200a}'),
                "MediumSpace" | "ThickSpace" => Some('\u{205f}'),
                _ => None,
            });
            if let Some(decoded) = decoded {
                out.push(decoded);
                text = &rest[end + 1..];
                continue;
            }
        }
        if ch == '<'
            && let Some(end) = rest.find('>')
        {
            let inside = &rest[..end];
            if inside.starts_with("http://") || inside.starts_with("https://") {
                out.push_str(inside);
            }
            text = &rest[end + 1..];
            continue;
        }
        if ch == '!'
            && rest.starts_with('[')
            && let Some(end) = rest.find("](")
            && let Some(close) = rest[end + 2..].find(')')
        {
            text = &rest[end + 3 + close..];
            continue;
        }
        if ch == '['
            && let Some(end) = rest.find("](")
            && let Some(close) = rest[end + 2..].find(')')
        {
            out.push_str(&inline(&rest[..end], definitions));
            text = &rest[end + 3 + close..];
            continue;
        }
        if ch == '!'
            && let Some(after) = rest.strip_prefix('[')
            && let Some(end) = after.find(']')
        {
            let label = &after[..end];
            let suffix = &after[end + 1..];
            let (reference, used) = if let Some(after) = suffix.strip_prefix('[') {
                if let Some(close) = after.find(']') {
                    (if close == 0 { label } else { &after[..close] }, close + 2)
                } else {
                    (label, 0)
                }
            } else {
                (label, 0)
            };
            if definitions.contains(&reference.to_lowercase()) {
                text = &suffix[used..];
                continue;
            }
        }
        if ch == '['
            && let Some(end) = rest.find(']')
        {
            let label = &rest[..end];
            let suffix = &rest[end + 1..];
            let (reference, used) = if let Some(after) = suffix.strip_prefix('[') {
                if let Some(close) = after.find(']') {
                    (if close == 0 { label } else { &after[..close] }, close + 2)
                } else {
                    (label, 0)
                }
            } else {
                (label, 0)
            };
            if definitions.contains(&reference.to_lowercase()) {
                out.push_str(&inline(label, definitions));
                text = &suffix[used..];
                continue;
            }
        }
        if matches!(ch, '*' | '_' | '~' | '`') {
            let count = text.chars().take_while(|c| *c == ch).count();
            let marker = &text[..count];
            let after = &text[count..];
            if let Some(end) = after.find(marker) {
                if ch == '`' {
                    out.push_str(&after[..end]);
                } else {
                    out.push_str(&inline(&after[..end], definitions));
                }
                text = &after[end + count..];
                continue;
            }
        }
        out.push(ch);
        text = rest;
    }
    out
}
