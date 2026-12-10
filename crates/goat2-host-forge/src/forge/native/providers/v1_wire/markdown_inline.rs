//! The inline phase of `markdownTextLines`: the text remark's inline nodes carry. Text and code keep
//! their value, a break is a newline, raw HTML, images and footnote calls carry nothing, and every
//! other node (emphasis, strong, strikethrough, links) carries its children's text. Emphasis follows
//! CommonMark's delimiter algorithm, so only matched delimiters disappear.

use std::collections::HashSet;

/// The labels a document defines: link references and footnotes, normalized.
pub(super) struct Definitions {
    pub links: HashSet<String>,
    pub footnotes: HashSet<String>,
}

/// CommonMark label matching: trimmed, inner white space collapsed, case folded.
pub(super) fn normalize_label(label: &str) -> String {
    label
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

#[derive(Clone, Debug)]
enum Node {
    Text(String),
    Hidden,
    Delim {
        ch: char,
        count: usize,
        original: usize,
        can_open: bool,
        can_close: bool,
    },
    Open {
        image: bool,
        active: bool,
        source: usize,
    },
}

const ENTITIES: [(&str, &str); 64] = [
    ("amp", "&"),
    ("lt", "<"),
    ("gt", ">"),
    ("quot", "\""),
    ("apos", "'"),
    ("nbsp", "\u{a0}"),
    ("copy", "\u{a9}"),
    ("reg", "\u{ae}"),
    ("trade", "\u{2122}"),
    ("hellip", "\u{2026}"),
    ("mdash", "\u{2014}"),
    ("ndash", "\u{2013}"),
    ("lsquo", "\u{2018}"),
    ("rsquo", "\u{2019}"),
    ("ldquo", "\u{201c}"),
    ("rdquo", "\u{201d}"),
    ("laquo", "\u{ab}"),
    ("raquo", "\u{bb}"),
    ("times", "\u{d7}"),
    ("divide", "\u{f7}"),
    ("deg", "\u{b0}"),
    ("plusmn", "\u{b1}"),
    ("middot", "\u{b7}"),
    ("bull", "\u{2022}"),
    ("euro", "\u{20ac}"),
    ("pound", "\u{a3}"),
    ("yen", "\u{a5}"),
    ("cent", "\u{a2}"),
    ("sect", "\u{a7}"),
    ("para", "\u{b6}"),
    ("shy", "\u{ad}"),
    ("iexcl", "\u{a1}"),
    ("iquest", "\u{bf}"),
    ("frac12", "\u{bd}"),
    ("frac14", "\u{bc}"),
    ("frac34", "\u{be}"),
    ("sup1", "\u{b9}"),
    ("sup2", "\u{b2}"),
    ("sup3", "\u{b3}"),
    ("micro", "\u{b5}"),
    ("larr", "\u{2190}"),
    ("rarr", "\u{2192}"),
    ("uarr", "\u{2191}"),
    ("darr", "\u{2193}"),
    ("harr", "\u{2194}"),
    ("hearts", "\u{2665}"),
    ("check", "\u{2713}"),
    ("ensp", "\u{2002}"),
    ("emsp", "\u{2003}"),
    ("thinsp", "\u{2009}"),
    ("zwj", "\u{200d}"),
    ("zwnj", "\u{200c}"),
    ("lrm", "\u{200e}"),
    ("rlm", "\u{200f}"),
    ("prime", "\u{2032}"),
    ("Prime", "\u{2033}"),
    ("dagger", "\u{2020}"),
    ("Dagger", "\u{2021}"),
    ("permil", "\u{2030}"),
    ("infin", "\u{221e}"),
    ("ne", "\u{2260}"),
    ("le", "\u{2264}"),
    ("ge", "\u{2265}"),
    ("tab", "\t"),
];

/// micromark's numeric character reference rules: forbidden code points decode to U+FFFD.
fn numeric(code: u32) -> char {
    let forbidden = code < 9
        || code == 11
        || (code > 13 && code < 32)
        || (code > 126 && code < 160)
        || (code > 55_295 && code < 57_344)
        || (code > 64_975 && code < 65_008)
        || (code & 65_535) == 65_535
        || (code & 65_535) == 65_534
        || code > 1_114_111;
    if forbidden {
        '\u{fffd}'
    } else {
        char::from_u32(code).unwrap_or('\u{fffd}')
    }
}

/// A character reference at the start of `text` (which starts with `&`): its text and length.
fn entity(text: &str) -> Option<(String, usize)> {
    let end = text.find(';')?;
    let body = &text[1..end];
    if let Some(number) = body.strip_prefix('#') {
        let (digits, radix) = match number.strip_prefix(['x', 'X']) {
            Some(hex)
                if (1..=6).contains(&hex.len()) && hex.bytes().all(|b| b.is_ascii_hexdigit()) =>
            {
                (hex, 16)
            }
            Some(_) => return None,
            None if (1..=7).contains(&number.len())
                && number.bytes().all(|b| b.is_ascii_digit()) =>
            {
                (number, 10)
            }
            None => return None,
        };
        let code = u32::from_str_radix(digits, radix).ok()?;
        return Some((numeric(code).to_string(), end + 1));
    }
    ENTITIES
        .iter()
        .find(|(name, _)| *name == body)
        .map(|(_, value)| ((*value).to_owned(), end + 1))
}

fn is_punctuation(c: char) -> bool {
    c.is_ascii_punctuation()
        || (!c.is_alphanumeric() && !c.is_whitespace() && !c.is_control() && !c.is_ascii())
}

fn tag_name(text: &str) -> usize {
    let mut chars = text.char_indices();
    match chars.next() {
        Some((_, c)) if c.is_ascii_alphabetic() => {}
        _ => return 0,
    }
    text.find(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
        .unwrap_or(text.len())
}

/// The length of a raw HTML construct at the start of `text` (an open or closing tag, comment,
/// processing instruction, declaration or CDATA section).
pub(super) fn html_tag_length(text: &str) -> Option<usize> {
    if let Some(rest) = text.strip_prefix("<!--") {
        if rest.starts_with('>') {
            return Some(5);
        }
        if rest.starts_with("->") {
            return Some(6);
        }
        return rest.find("-->").map(|end| 4 + end + 3);
    }
    if let Some(rest) = text.strip_prefix("<?") {
        return rest.find("?>").map(|end| 2 + end + 2);
    }
    if let Some(rest) = text.strip_prefix("<![CDATA[") {
        return rest.find("]]>").map(|end| 9 + end + 3);
    }
    if let Some(rest) = text.strip_prefix("<!") {
        if rest.starts_with(|c: char| c.is_ascii_alphabetic()) {
            return rest.find('>').map(|end| 2 + end + 1);
        }
        return None;
    }
    if let Some(rest) = text.strip_prefix("</") {
        let name = tag_name(rest);
        if name == 0 {
            return None;
        }
        let after = &rest[name..];
        let spaces = after.len() - after.trim_start().len();
        return after[spaces..]
            .starts_with('>')
            .then_some(2 + name + spaces + 1);
    }
    let rest = text.strip_prefix('<')?;
    let name = tag_name(rest);
    if name == 0 {
        return None;
    }
    let mut at = 1 + name;
    loop {
        let after = &text[at..];
        let spaces = after.len() - after.trim_start().len();
        let rest = &after[spaces..];
        if rest.starts_with('>') {
            return Some(at + spaces + 1);
        }
        if rest.starts_with("/>") {
            return Some(at + spaces + 2);
        }
        if spaces == 0 {
            return None;
        }
        let attribute = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | ':' | '-')))
            .unwrap_or(rest.len());
        if attribute == 0
            || !rest.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_' || c == ':')
        {
            return None;
        }
        at += spaces + attribute;
        let after = &text[at..];
        let before_equals = after.len() - after.trim_start().len();
        if after[before_equals..].starts_with('=') {
            let value = &after[before_equals + 1..];
            let lead = value.len() - value.trim_start().len();
            let value = &value[lead..];
            let length = match value.chars().next() {
                Some(quote @ ('"' | '\'')) => value[1..].find(quote).map(|end| end + 2)?,
                Some(_) => value
                    .find(|c: char| {
                        c.is_whitespace() || matches!(c, '"' | '\'' | '=' | '<' | '>' | '`')
                    })
                    .unwrap_or(value.len()),
                None => return None,
            };
            if length == 0 {
                return None;
            }
            at += before_equals + 1 + lead + length;
        }
    }
}

/// An autolink at the start of `text`: its visible text and length.
fn autolink(text: &str) -> Option<(String, usize)> {
    let end = text.find('>')?;
    let inner = &text[1..end];
    if inner.is_empty() || inner.contains(|c: char| c.is_whitespace() || c == '<' || c.is_control())
    {
        return None;
    }
    let scheme_end = inner.find(':');
    let uri = scheme_end.is_some_and(|colon| {
        let scheme = &inner[..colon];
        (2..=32).contains(&scheme.len())
            && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
    });
    let email = !uri
        && inner.split_once('@').is_some_and(|(local, domain)| {
            !local.is_empty()
                && local
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || ".!#$%&'*+/=?^_`{|}~-".contains(c))
                && !domain.is_empty()
                && domain.split('.').all(|label| {
                    !label.is_empty()
                        && label.len() <= 63
                        && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
                })
        });
    (uri || email).then(|| (inner.to_owned(), end + 1))
}

/// An inline link's `(destination "title")` at the start of `text`: its length.
fn inline_destination(text: &str) -> Option<usize> {
    let mut at = 1;
    let skip = |text: &str, at: usize| at + (text[at..].len() - text[at..].trim_start().len());
    at = skip(text, at);
    if text[at..].starts_with('<') {
        let end = text[at + 1..].find(|c: char| c == '>' || c == '\n' || c == '<')?;
        if !text[at + 1 + end..].starts_with('>') {
            return None;
        }
        at += end + 2;
    } else {
        let mut depth = 0usize;
        let start = at;
        let mut chars = text[at..].char_indices().peekable();
        while let Some((offset, c)) = chars.next() {
            match c {
                '\\' => {
                    chars.next();
                }
                '(' => depth += 1,
                ')' if depth == 0 => {
                    at = start + offset;
                    break;
                }
                ')' => depth -= 1,
                c if c.is_whitespace() || c.is_control() => {
                    at = start + offset;
                    break;
                }
                _ => {}
            }
            at = start + offset + c.len_utf8();
        }
    }
    let before_title = at;
    at = skip(text, at);
    if at > before_title {
        if let Some(quote) = text[at..]
            .chars()
            .next()
            .filter(|c| matches!(c, '"' | '\'' | '('))
        {
            let close = if quote == '(' { ')' } else { quote };
            let end = text[at + 1..].find(close)?;
            at = skip(text, at + 1 + end + 1);
        }
    }
    text[at..].starts_with(')').then_some(at + 1)
}

fn push_text(nodes: &mut Vec<Node>, text: &str) {
    if let Some(Node::Text(last)) = nodes.last_mut() {
        last.push_str(text);
    } else {
        nodes.push(Node::Text(text.to_owned()));
    }
}

/// A soft or hard line break: trailing spaces before it go, and either way remark's text has a newline.
fn line_break(nodes: &mut Vec<Node>) {
    if let Some(Node::Text(last)) = nodes.last_mut() {
        let kept = last.trim_end_matches([' ', '\t']).len();
        last.truncate(kept);
    }
    push_text(nodes, "\n");
}

/// A code span at the start of `text`: its content and length.
fn code_span(text: &str) -> Option<(String, usize)> {
    let run = text.chars().take_while(|c| *c == '`').count();
    let mut at = run;
    while at < text.len() {
        let found = text[at..].find('`')? + at;
        let length = text[found..].chars().take_while(|c| *c == '`').count();
        if length == run {
            let mut content = text[run..found].replace('\n', " ");
            if content.len() >= 2
                && content.starts_with(' ')
                && content.ends_with(' ')
                && !content.chars().all(|c| c == ' ')
            {
                content = content[1..content.len() - 1].to_owned();
            }
            return Some((content, found + length));
        }
        at = found + length;
    }
    None
}

fn delimiter(text: &str, at: usize, ch: char, count: usize) -> Node {
    let before = text[..at].chars().next_back().unwrap_or(' ');
    let after = text[at + count * ch.len_utf8()..]
        .chars()
        .next()
        .unwrap_or(' ');
    let left = !after.is_whitespace()
        && (!is_punctuation(after) || before.is_whitespace() || is_punctuation(before));
    let right = !before.is_whitespace()
        && (!is_punctuation(before) || after.is_whitespace() || is_punctuation(after));
    let (can_open, can_close) = if ch == '_' {
        (
            left && (!right || is_punctuation(before)),
            right && (!left || is_punctuation(after)),
        )
    } else {
        (left, right)
    };
    Node::Delim {
        ch,
        count,
        original: count,
        can_open,
        can_close,
    }
}

/// CommonMark "process emphasis" from `bottom`: matched delimiters are spent, the rest stay text.
fn process_emphasis(nodes: &mut [Node], bottom: usize) {
    let mut closer = bottom;
    while closer < nodes.len() {
        let Node::Delim {
            ch,
            count,
            original,
            can_open: closer_opens,
            can_close: true,
        } = nodes[closer]
        else {
            closer += 1;
            continue;
        };
        if count == 0 {
            closer += 1;
            continue;
        }
        let mut found = None;
        for opener in (bottom..closer).rev() {
            if let Node::Delim {
                ch: other,
                count: open_count,
                original: open_original,
                can_open: true,
                can_close: opener_closes,
            } = nodes[opener]
            {
                if other != ch || open_count == 0 {
                    continue;
                }
                let fits = if ch == '~' {
                    open_count == count && count <= 2
                } else {
                    !((opener_closes || closer_opens)
                        && (open_original + original) % 3 == 0
                        && !(open_original % 3 == 0 && original % 3 == 0))
                };
                if fits {
                    found = Some(opener);
                    break;
                }
            }
        }
        let Some(opener) = found else {
            closer += 1;
            continue;
        };
        let used = if ch == '~' {
            count
        } else if count >= 2
            && matches!(nodes[opener], Node::Delim { count: open_count, .. } if open_count >= 2)
        {
            2
        } else {
            1
        };
        if let Node::Delim {
            count: open_count, ..
        } = &mut nodes[opener]
        {
            *open_count -= used;
        }
        if let Node::Delim {
            count: close_count, ..
        } = &mut nodes[closer]
        {
            *close_count -= used;
        }
        // Delimiters between the pair can no longer match anything.
        for node in &mut nodes[opener + 1..closer] {
            if let Node::Delim {
                can_open,
                can_close,
                ..
            } = node
            {
                *can_open = false;
                *can_close = false;
            }
        }
    }
}

fn literal(node: &Node) -> String {
    match node {
        Node::Text(text) => text.clone(),
        Node::Hidden => String::new(),
        Node::Delim { ch, count, .. } => ch.to_string().repeat(*count),
        Node::Open { image, .. } => if *image { "![" } else { "[" }.to_owned(),
    }
}

/// Resolve a `]` at byte `at`: a link or image, or literal text. Returns the bytes consumed.
fn close_bracket(text: &str, at: usize, nodes: &mut Vec<Node>, definitions: &Definitions) -> usize {
    let Some(opener) = nodes
        .iter()
        .rposition(|node| matches!(node, Node::Open { .. }))
    else {
        push_text(nodes, "]");
        return 1;
    };
    let Node::Open {
        image,
        active,
        source,
    } = nodes[opener]
    else {
        return 1;
    };
    if !active {
        nodes[opener] = Node::Text(literal(&nodes[opener]));
        push_text(nodes, "]");
        return 1;
    }
    let after = &text[at + 1..];
    let mut length = after
        .starts_with('(')
        .then(|| inline_destination(after))
        .flatten();
    if length.is_none() {
        let label_text = &text[source..at];
        if let Some(rest) = after.strip_prefix('[') {
            if let Some(end) = rest.find(']') {
                let label = &rest[..end];
                if label.is_empty() {
                    if definitions.links.contains(&normalize_label(label_text)) {
                        length = Some(2);
                    }
                } else if !label.contains('[')
                    && definitions.links.contains(&normalize_label(label))
                {
                    length = Some(end + 2);
                }
            } else if definitions.links.contains(&normalize_label(label_text)) {
                length = Some(0);
            }
        } else if definitions.links.contains(&normalize_label(label_text)) {
            length = Some(0);
        }
    }
    let Some(length) = length else {
        nodes[opener] = Node::Text(literal(&nodes[opener]));
        push_text(nodes, "]");
        return 1;
    };
    process_emphasis(nodes, opener + 1);
    if image {
        nodes.truncate(opener);
        nodes.push(Node::Hidden);
    } else {
        for node in &mut nodes[opener + 1..] {
            if matches!(node, Node::Delim { .. } | Node::Open { .. }) {
                *node = Node::Text(literal(node));
            }
        }
        nodes[opener] = Node::Hidden;
        for node in &mut nodes[..opener] {
            if let Node::Open {
                image: false,
                active,
                ..
            } = node
            {
                *active = false;
            }
        }
    }
    1 + length
}

/// The text a paragraph or heading's inline content carries.
pub(super) fn inline_text(text: &str, definitions: &Definitions) -> String {
    let mut nodes: Vec<Node> = Vec::new();
    let mut at = 0;
    while at < text.len() {
        let rest = &text[at..];
        let Some(c) = rest.chars().next() else { break };
        match c {
            '\\' => match rest[1..].chars().next() {
                Some('\n') => {
                    line_break(&mut nodes);
                    at += 2;
                }
                Some(next) if next.is_ascii_punctuation() => {
                    push_text(&mut nodes, &next.to_string());
                    at += 1 + next.len_utf8();
                }
                _ => {
                    push_text(&mut nodes, "\\");
                    at += 1;
                }
            },
            '`' => match code_span(rest) {
                Some((content, length)) => {
                    push_text(&mut nodes, &content);
                    at += length;
                }
                None => {
                    let run = rest.chars().take_while(|c| *c == '`').count();
                    push_text(&mut nodes, &rest[..run]);
                    at += run;
                }
            },
            '&' => match entity(rest) {
                Some((value, length)) => {
                    push_text(&mut nodes, &value);
                    at += length;
                }
                None => {
                    push_text(&mut nodes, "&");
                    at += 1;
                }
            },
            '<' => {
                if let Some((value, length)) = autolink(rest) {
                    push_text(&mut nodes, &value);
                    at += length;
                } else if let Some(length) = html_tag_length(rest) {
                    nodes.push(Node::Hidden);
                    at += length;
                } else {
                    push_text(&mut nodes, "<");
                    at += 1;
                }
            }
            '!' if rest.starts_with("![") => {
                nodes.push(Node::Open {
                    image: true,
                    active: true,
                    source: at + 2,
                });
                at += 2;
            }
            '[' => {
                let footnote = rest.strip_prefix("[^").and_then(|tail| {
                    let end = tail.find(']')?;
                    let label = &tail[..end];
                    (!label.is_empty()
                        && !label.contains(char::is_whitespace)
                        && definitions.footnotes.contains(&normalize_label(label)))
                    .then_some(end + 3)
                });
                if let Some(length) = footnote {
                    nodes.push(Node::Hidden);
                    at += length;
                } else {
                    nodes.push(Node::Open {
                        image: false,
                        active: true,
                        source: at + 1,
                    });
                    at += 1;
                }
            }
            ']' => at += close_bracket(text, at, &mut nodes, definitions),
            '*' | '_' | '~' => {
                let count = rest.chars().take_while(|other| *other == c).count();
                nodes.push(delimiter(text, at, c, count));
                at += count;
            }
            '\n' => {
                line_break(&mut nodes);
                at += 1;
            }
            _ => {
                push_text(&mut nodes, &c.to_string());
                at += c.len_utf8();
            }
        }
    }
    process_emphasis(&mut nodes, 0);
    nodes.iter().map(literal).collect()
}
