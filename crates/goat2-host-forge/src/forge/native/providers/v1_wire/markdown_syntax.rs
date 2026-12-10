//! CommonMark and GFM block syntax for `markdown_lines.rs`: line classifiers, each a port of the
//! matching micromark construct.

use super::frames::js_trim;
use super::markdown_inline::{html_tag_length, normalize_label};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HtmlEnd {
    Tag(&'static str),
    Marker(&'static str),
    Blank,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Document,
    Quote,
    Item {
        indent: usize,
    },
    Footnote,
    Paragraph,
    Heading,
    Fenced {
        marker: char,
        length: usize,
        indent: usize,
    },
    Indented,
    Html(HtmlEnd),
    Table,
    Break,
}

const BLOCK_TAGS: [&str; 62] = [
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

/// Leading spaces of `text` (a tab advances to the next multiple of four) and the byte index after them.
pub(super) fn indentation(text: &str) -> (usize, usize) {
    let mut columns = 0;
    for (index, c) in text.char_indices() {
        match c {
            ' ' => columns += 1,
            '\t' => columns += 4 - columns % 4,
            _ => return (columns, index),
        }
    }
    (columns, text.len())
}

/// Remove the first `columns` columns of `text` (a tab advances to the next multiple of four and is
/// split into spaces when it straddles the cut).
pub(super) fn strip_columns(text: &str, columns: usize) -> String {
    let mut used = 0;
    for (index, c) in text.char_indices() {
        if used >= columns {
            return text[index..].to_owned();
        }
        if c == '\t' {
            let width = 4 - used % 4;
            if used + width > columns {
                return format!(
                    "{}{}",
                    " ".repeat(used + width - columns),
                    &text[index + 1..]
                );
            }
            used += width;
        } else {
            used += 1;
        }
    }
    String::new()
}

pub(super) fn is_blank(text: &str) -> bool {
    text.chars().all(|c| c == ' ' || c == '\t')
}

pub(super) fn thematic_break(text: &str) -> bool {
    let (indent, start) = indentation(text);
    if indent > 3 {
        return false;
    }
    let rest: Vec<char> = text[start..]
        .chars()
        .filter(|c| *c != ' ' && *c != '\t')
        .collect();
    rest.len() >= 3 && matches!(rest[0], '*' | '-' | '_') && rest.iter().all(|c| *c == rest[0])
}

pub(super) fn setext_level(text: &str) -> Option<usize> {
    let (indent, start) = indentation(text);
    let rest = text[start..].trim_end_matches([' ', '\t']);
    if indent > 3 || rest.is_empty() {
        return None;
    }
    if rest.chars().all(|c| c == '=') {
        Some(1)
    } else if rest.chars().all(|c| c == '-') {
        Some(2)
    } else {
        None
    }
}

pub(super) fn atx_heading(text: &str) -> Option<String> {
    let (indent, start) = indentation(text);
    if indent > 3 {
        return None;
    }
    let rest = &text[start..];
    let hashes = rest.chars().take_while(|c| *c == '#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let after = &rest[hashes..];
    if !(after.is_empty() || after.starts_with(' ') || after.starts_with('\t')) {
        return None;
    }
    let mut content = after.trim_matches([' ', '\t']).to_owned();
    // A closing run of #s after a space (or the whole content) is dropped.
    let trimmed = content.trim_end_matches('#');
    if trimmed.is_empty() || trimmed.ends_with([' ', '\t']) {
        content = trimmed.trim_end_matches([' ', '\t']).to_owned();
    }
    Some(content)
}

pub(super) fn fence_open(text: &str) -> Option<(char, usize, usize)> {
    let (indent, start) = indentation(text);
    if indent > 3 {
        return None;
    }
    let rest = &text[start..];
    let marker = rest.chars().next().filter(|c| *c == '`' || *c == '~')?;
    let length = rest.chars().take_while(|c| *c == marker).count();
    if length < 3 || (marker == '`' && rest[length..].contains('`')) {
        return None;
    }
    Some((marker, length, indent))
}

pub(super) fn fence_close(text: &str, marker: char, length: usize) -> bool {
    let (indent, start) = indentation(text);
    let rest = text[start..].trim_end_matches([' ', '\t']);
    indent <= 3 && rest.chars().count() >= length && rest.chars().all(|c| c == marker)
}

/// The HTML block a line starts, and whether that kind may interrupt a paragraph.
pub(super) fn html_start(text: &str) -> Option<(HtmlEnd, bool)> {
    let (indent, start) = indentation(text);
    if indent > 3 {
        return None;
    }
    let rest = &text[start..];
    let lower = rest.to_ascii_lowercase();
    for tag in ["script", "pre", "style", "textarea"] {
        if let Some(after) = lower.strip_prefix(&format!("<{tag}")) {
            if after.is_empty() || after.starts_with([' ', '\t', '>']) {
                return Some((HtmlEnd::Tag(tag), true));
            }
        }
    }
    if rest.starts_with("<!--") {
        return Some((HtmlEnd::Marker("-->"), true));
    }
    if rest.starts_with("<?") {
        return Some((HtmlEnd::Marker("?>"), true));
    }
    if rest.starts_with("<![CDATA[") {
        return Some((HtmlEnd::Marker("]]>"), true));
    }
    if rest.starts_with("<!") && rest[2..].starts_with(|c: char| c.is_ascii_alphabetic()) {
        return Some((HtmlEnd::Marker(">"), true));
    }
    let closing = rest.starts_with("</");
    let body = if closing {
        &rest[2..]
    } else {
        rest.strip_prefix('<')?
    };
    let name: String = body
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect();
    let after = &body[name.len()..];
    let name = name.to_ascii_lowercase();
    if name.is_empty() || !name.starts_with(|c: char| c.is_ascii_alphabetic()) {
        return None;
    }
    if BLOCK_TAGS.contains(&name.as_str())
        && (after.is_empty() || after.starts_with([' ', '\t', '>']) || after.starts_with("/>"))
    {
        return Some((HtmlEnd::Blank, true));
    }
    if ["script", "style", "pre", "textarea"].contains(&name.as_str()) {
        return None;
    }
    let complete = html_tag_length(rest).is_some_and(|length| is_blank(&rest[length..]));
    complete.then_some((HtmlEnd::Blank, false))
}

pub(super) fn html_ends(end: HtmlEnd, text: &str) -> bool {
    match end {
        HtmlEnd::Tag(tag) => text.to_ascii_lowercase().contains(&format!("</{tag}>")),
        HtmlEnd::Marker(marker) => text.contains(marker),
        HtmlEnd::Blank => false,
    }
}

/// A list item marker: the content indent of the item it opens.
pub(super) fn list_marker(text: &str, interrupts_paragraph: bool) -> Option<usize> {
    let (indent, start) = indentation(text);
    if indent > 3 {
        return None;
    }
    let rest = &text[start..];
    let marker_len = if rest.starts_with(['-', '+', '*']) {
        1
    } else {
        let digits = rest.chars().take_while(char::is_ascii_digit).count();
        if !(1..=9).contains(&digits) || !rest[digits..].starts_with(['.', ')']) {
            return None;
        }
        if interrupts_paragraph && &rest[..digits] != "1" {
            return None;
        }
        digits + 1
    };
    let after = &rest[marker_len..];
    if !(after.is_empty() || after.starts_with([' ', '\t'])) {
        return None;
    }
    if interrupts_paragraph && is_blank(after) {
        return None;
    }
    let (spaces, _) = indentation(after);
    let width = indent + marker_len;
    Some(if is_blank(after) || spaces >= 5 {
        width + 1
    } else {
        width + spaces
    })
}

/// A GFM table delimiter row's cell count.
pub(super) fn delimiter_cells(text: &str) -> Option<usize> {
    let row = js_trim(text);
    let row = row.strip_prefix('|').unwrap_or(row);
    let row = row.strip_suffix('|').unwrap_or(row);
    let cells: Vec<&str> = row.split('|').map(str::trim).collect();
    let valid = cells.iter().all(|cell| {
        let inner = cell.strip_prefix(':').unwrap_or(cell);
        let inner = inner.strip_suffix(':').unwrap_or(inner);
        !inner.is_empty() && inner.chars().all(|c| c == '-')
    });
    valid.then_some(cells.len())
}

pub(super) fn header_cells(text: &str) -> usize {
    let row = js_trim(text);
    let row = row.strip_prefix('|').unwrap_or(row);
    let row = row.strip_suffix('|').unwrap_or(row);
    let mut cells = 1;
    let mut escaped = false;
    for c in row.chars() {
        match c {
            '\\' if !escaped => escaped = true,
            '|' if !escaped => cells += 1,
            _ => escaped = false,
        }
    }
    cells
}

/// `[^label]:` opening a footnote definition: the byte length of that prefix.
pub(super) fn footnote_start(text: &str) -> Option<usize> {
    let (indent, start) = indentation(text);
    if indent > 3 || !text[start..].starts_with("[^") {
        return None;
    }
    let close = text[start..].find("]:")?;
    let label = &text[start + 2..start + close];
    (!label.is_empty() && !label.contains([' ', '\t', '[', ']'])).then_some(start + close + 2)
}

/// One `[label]: destination "title"` line: the normalized label.
pub(super) fn definition(text: &str) -> Option<String> {
    let (indent, start) = indentation(text);
    let rest = &text[start..];
    if indent > 3 || !rest.starts_with('[') || rest.starts_with("[^") {
        return None;
    }
    let close = rest.find("]:")?;
    let label = &rest[1..close];
    if js_trim(label).is_empty() || label.contains(['[', ']']) {
        return None;
    }
    let after = rest[close + 2..].trim_start_matches([' ', '\t']);
    let (destination, tail) = if let Some(inner) = after.strip_prefix('<') {
        let end = inner.find('>')?;
        (&inner[..end], &inner[end + 1..])
    } else {
        let end = after.find([' ', '\t']).unwrap_or(after.len());
        (&after[..end], &after[end..])
    };
    if destination.is_empty() && !after.starts_with('<') {
        return None;
    }
    let tail = tail.trim_matches([' ', '\t']);
    let title_ok = tail.is_empty()
        || (tail.len() >= 2
            && ((tail.starts_with('"') && tail.ends_with('"'))
                || (tail.starts_with('\'') && tail.ends_with('\''))
                || (tail.starts_with('(') && tail.ends_with(')'))));
    title_ok.then(|| normalize_label(label))
}
