//! Prose scanning for `markdown-text-lines.ts` / `pullRequestHoldReason`.
use regex::Regex;

fn re(pattern: &str) -> Option<Regex> {
    Regex::new(pattern).ok()
}

/// Extract prose lines from Markdown, omitting code blocks, HTML blocks and GFM tables.
fn lines(markdown: &str) -> Vec<String> {
    let mut output = Vec::new();
    let mut fence: Option<(char, usize)> = None;
    let mut html = false;
    let mut table = false;
    let mut paragraph = false;
    let raw: Vec<_> = markdown.lines().collect();
    let footnotes: Vec<String> = raw
        .iter()
        .filter_map(|line| {
            line.trim_start()
                .strip_prefix("[^")
                .and_then(|s| s.split_once("]: "))
                .map(|(id, _)| id.to_owned())
        })
        .collect();
    for (i, original) in raw.iter().enumerate() {
        let mut line = *original;
        // Indented code may not interrupt an existing paragraph.
        if line.starts_with("    ") && !paragraph {
            continue;
        }
        line = line.trim_start();
        loop {
            if let Some(rest) = line.strip_prefix('>') {
                let rest = rest.strip_prefix(' ').unwrap_or(rest);
                if rest.starts_with("    ") && !paragraph {
                    line = "";
                    break;
                }
                line = rest.trim_start();
                continue;
            }
            let list = re(r"^(?:[-+*]|[0-9]{1,9}[.)])[ \t]+(.*)$")
                .and_then(|r| r.captures(line))
                .and_then(|c| c.get(1))
                .map(|m| m.as_str());
            if let Some(rest) = list {
                line = rest;
                continue;
            }
            break;
        }
        if let Some((mark, len)) = fence {
            if line.chars().take_while(|c| *c == mark).count() >= len {
                fence = None;
            }
            continue;
        }
        if html {
            if line.is_empty() || line.contains("-->") || line.starts_with("</") {
                html = false;
            }
            continue;
        }
        if line.is_empty() {
            table = false;
            paragraph = false;
            continue;
        }
        let marks = line
            .chars()
            .next()
            .map(|c| (c, line.chars().take_while(|x| *x == c).count()));
        if let Some((mark @ ('`' | '~'), len)) = marks
            && len >= 3
        {
            fence = Some((mark, len));
            continue;
        }
        if line.starts_with("<!--") {
            html = !line.contains("-->");
            continue;
        }
        if [
            "<div", "<script", "<style", "<table", "<pre", "<section", "<details",
        ]
        .iter()
        .any(|p| line.to_ascii_lowercase().starts_with(p))
        {
            html = !line.contains("</");
            continue;
        }
        let separator = |s: &str| {
            let s = s.trim();
            !s.is_empty()
                && s.chars()
                    .all(|c| matches!(c, '-' | '=' | ' ' | '\t' | '|' | ':'))
                && s.contains('-')
        };
        if table {
            if line.contains('|') {
                continue;
            }
            table = false;
        }
        if line.contains('|')
            && raw
                .get(i + 1)
                .is_some_and(|next| separator(next) && next.contains('|'))
        {
            table = true;
            continue;
        }
        if separator(line)
            || line.chars().all(|c| c == '=' || c == ' ')
            || ["***", "___"].contains(&line)
        {
            continue;
        }
        if line.starts_with('[') && line.contains("]: ") && !line.starts_with("[^") {
            continue;
        }
        if line.starts_with("[^ ") {
            continue;
        }
        if line.starts_with("[^")
            && let Some((_, rest)) = line.split_once("]: ")
        {
            line = rest;
        }
        let hashes = line.chars().take_while(|c| *c == '#').count();
        if (1..=6).contains(&hashes)
            && line
                .as_bytes()
                .get(hashes)
                .is_none_or(u8::is_ascii_whitespace)
        {
            line = line[hashes..].trim_start();
            line = line.trim_end_matches('#').trim_end();
        }
        let mut rendered = line.to_owned();
        for id in &footnotes {
            rendered = rendered.replace(&format!("[^{id}]"), "");
        }
        output.push(inline(&rendered).trim().to_owned());
        paragraph = !(1..=6).contains(&hashes);
    }
    output
}

fn inline(input: &str) -> String {
    let mut s = input.to_owned();
    // Inline destinations can contain balanced parentheses; remove the whole image node.
    while let Some(start) = s.find("![") {
        let Some(close) = s[start + 2..].find("](").map(|n| start + 2 + n) else {
            break;
        };
        let mut depth = 1usize;
        let mut end = None;
        for (offset, ch) in s[close + 2..].char_indices() {
            if ch == '(' {
                depth += 1;
            } else if ch == ')' {
                depth -= 1;
                if depth == 0 {
                    end = Some(close + 2 + offset + 1);
                    break;
                }
            }
        }
        let Some(end) = end else {
            break;
        };
        s.replace_range(start..end, "");
    }
    // Images disappear; links expose their label; tags disappear while their children remain.
    for (pattern, replacement) in [
        (r"!\[[^\]]*\]\([^)]*\)", ""),
        (r"!\[[^\]]*\]\[[^\]]*\]", ""),
        (r"\[([^\]]+)\]\([^)]*\)", "$1"),
        (r"\[([^\]]+)\]\[[^\]]*\]", "$1"),
        (r"<((?:https?://|mailto:)[^>]+)>", "$1"),
        (r"<[^>]*>", ""),
        (r"`+([^`]+)`+", "$1"),
        (r"(\*\*|__|~~)([^*~_]+)(\*\*|__|~~)", "$2"),
        (r"(\*|_)([^*_]+)(\*|_)", "$2"),
    ] {
        if let Some(re) = re(pattern) {
            s = re.replace_all(&s, replacement).into_owned();
        }
    }
    if let Some(entity) = re(r"&#(?:x([0-9a-fA-F]+)|([0-9]+));") {
        s = entity
            .replace_all(&s, |caps: &regex::Captures<'_>| {
                let number = if let Some(hex) = caps.get(1) {
                    u32::from_str_radix(hex.as_str(), 16).ok()
                } else {
                    caps.get(2).and_then(|n| n.as_str().parse::<u32>().ok())
                };
                number
                    .and_then(char::from_u32)
                    .unwrap_or('\u{fffd}')
                    .to_string()
            })
            .into_owned();
    }
    s.replace("&nbsp;", "\u{a0}")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .trim_end_matches('\\')
        .to_owned()
}

pub(super) fn has_hold(markdown: &str) -> bool {
    lines(markdown).iter().any(|line| {
        line.strip_prefix("HOLD").is_some_and(|tail| {
            tail.chars()
                .next()
                .is_none_or(|c| !(c.is_ascii_alphanumeric() || c == '_'))
        })
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn matches_typescript_hold_decisions() {
        let rows: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../../tests/fixtures/forge-contract/gitlab/markdown/markdown-parity.json"
        ))
        .unwrap();
        for row in rows.as_array().unwrap() {
            let expected = row["lines"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(serde_json::Value::as_str)
                .any(|s| {
                    s.strip_prefix("HOLD").is_some_and(|tail| {
                        tail.chars()
                            .next()
                            .is_none_or(|c| !(c.is_ascii_alphanumeric() || c == '_'))
                    })
                });
            assert_eq!(
                super::has_hold(row["input"].as_str().unwrap()),
                expected,
                "{:?}",
                row["input"]
            );
        }
    }
}
