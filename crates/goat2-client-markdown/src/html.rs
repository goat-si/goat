//! Raw HTML as CommonMark reads it: the seven kinds of HTML blocks and inline tags, comments, instructions,
//! declarations and CDATA. Only the source-rewriting passes ([crate::codex_directives], [crate::insights])
//! read it; the feed parser shows raw HTML as text.

const RAW_NAMES: [&str; 4] = ["pre", "script", "style", "textarea"];

const BLOCK_NAMES: [&str; 62] = [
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

/// How an open HTML block ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HtmlBlock {
    /// `<pre>`, `<script>`, `<style>`, `<textarea>`: on the line with a closing tag of any of them.
    Raw,
    /// On the line that contains this text.
    Until(&'static str),
    /// `<![CDATA[`: on a line with `]]>`.
    CData,
    /// Before the next blank line.
    BlankLine,
}

impl HtmlBlock {
    /// The block a line starts (`line` begins at its first non-blank byte). `interrupts`: the line would
    /// otherwise continue a paragraph, which a lone unknown tag cannot end.
    pub(crate) fn start(line: &[u8], interrupts: bool) -> Option<Self> {
        if line.first() != Some(&b'<') {
            return None;
        }
        match line.get(1)? {
            b'?' => return Some(Self::Until("?>")),
            b'!' => {
                return if line[2..].starts_with(b"--") {
                    Some(Self::Until("-->"))
                } else if line[2..].starts_with(b"[CDATA[") {
                    Some(Self::CData)
                } else if line.get(2).is_some_and(u8::is_ascii_alphabetic) {
                    Some(Self::Until(">"))
                } else {
                    None
                };
            }
            _ => {}
        }
        let closing = line[1] == b'/';
        let from = 1 + usize::from(closing);
        let to = name_end(line, from)?;
        let name = std::str::from_utf8(&line[from..to])
            .ok()?
            .to_ascii_lowercase();
        let rest = &line[to..];
        let ends = matches!(rest.first(), None | Some(b' ' | b'\t' | b'>'));
        if !closing && ends && RAW_NAMES.contains(&name.as_str()) {
            return Some(Self::Raw);
        }
        if (ends || rest.starts_with(b"/>")) && BLOCK_NAMES.contains(&name.as_str()) {
            return Some(Self::BlankLine);
        }
        if interrupts {
            return None;
        }
        let end = tag_end(line, 0)?;
        line[end..]
            .iter()
            .all(|b| matches!(b, b' ' | b'\t'))
            .then_some(Self::BlankLine)
    }

    /// True when the block ends with `line`.
    pub(crate) fn ends_on(self, line: &[u8]) -> bool {
        match self {
            Self::Raw => line.iter().enumerate().any(|(at, &b)| {
                b == b'<'
                    && line.get(at + 1) == Some(&b'/')
                    && RAW_NAMES.iter().any(|name| {
                        let rest = &line[at + 2..];
                        rest.len() > name.len()
                            && rest[..name.len()].eq_ignore_ascii_case(name.as_bytes())
                            && rest[name.len()] == b'>'
                    })
            }),
            Self::Until(text) => find(line, 0, text).is_some(),
            // micromark reads the brackets in pairs, so it does not see the end in `]]]>`.
            Self::CData => line.iter().enumerate().any(|(at, &b)| {
                // Counted only before a `>`, so each bracket is read once.
                b == b'>' && {
                    let brackets = line[..at].iter().rev().take_while(|&&c| c == b']').count();
                    brackets >= 2 && brackets.is_multiple_of(2)
                }
            }),
            Self::BlankLine => false,
        }
    }
}

pub(crate) fn find(b: &[u8], from: usize, needle: &str) -> Option<usize> {
    b.get(from..)?
        .windows(needle.len())
        .position(|w| w == needle.as_bytes())
        .map(|at| from + at)
}

pub(crate) fn is_space(b: Option<&u8>) -> bool {
    matches!(b, Some(b' ' | b'\t' | b'\n' | b'\r'))
}

fn skip_spaces(b: &[u8], mut i: usize) -> usize {
    while is_space(b.get(i)) {
        i += 1;
    }
    i
}

/// End of the tag name at `from`.
fn name_end(b: &[u8], from: usize) -> Option<usize> {
    if !b.get(from)?.is_ascii_alphabetic() {
        return None;
    }
    let mut i = from;
    while b
        .get(i)
        .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'-')
    {
        i += 1;
    }
    Some(i)
}

/// End of the complete opening or closing tag at `at` (a `<`).
pub(crate) fn tag_end(b: &[u8], at: usize) -> Option<usize> {
    if b.get(at + 1) == Some(&b'/') {
        let i = skip_spaces(b, name_end(b, at + 2)?);
        return (b.get(i) == Some(&b'>')).then_some(i + 1);
    }
    let mut i = name_end(b, at + 1)?;
    loop {
        let next = skip_spaces(b, i);
        match b.get(next)? {
            b'>' => return Some(next + 1),
            b'/' => return (b.get(next + 1) == Some(&b'>')).then_some(next + 2),
            c if next > i && (c.is_ascii_alphabetic() || matches!(c, b'_' | b':')) => {}
            _ => return None,
        }
        i = next + 1;
        while b
            .get(i)
            .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b':' | b'.' | b'-'))
        {
            i += 1;
        }
        let equals = skip_spaces(b, i);
        if b.get(equals) != Some(&b'=') {
            continue;
        }
        i = skip_spaces(b, equals + 1);
        match *b.get(i)? {
            quote @ (b'"' | b'\'') => {
                i += 1 + b[i + 1..].iter().position(|&c| c == quote)? + 1;
            }
            b'<' | b'>' | b'=' | b'`' => return None,
            _ => {
                while !is_space(b.get(i)) && b.get(i) != Some(&b'>') {
                    if matches!(b.get(i)?, b'"' | b'\'' | b'<' | b'=' | b'`') {
                        return None;
                    }
                    i += 1;
                }
            }
        }
    }
}

/// Finds the end of inline HTML. An unterminated comment, instruction, declaration or CDATA section is
/// searched for once per text, so a run of openers stays linear.
#[derive(Debug, Default)]
pub(crate) struct InlineHtml {
    missing: [bool; 4],
}

impl InlineHtml {
    /// End of the HTML that starts at `at` (a `<`).
    pub(crate) fn end(&mut self, b: &[u8], at: usize) -> Option<usize> {
        let rest = &b[at..];
        let (kind, from, close) = if rest.starts_with(b"<!--") {
            (0, at + 2, "-->")
        } else if rest.starts_with(b"<?") {
            (1, at + 2, "?>")
        } else if rest.starts_with(b"<![CDATA[") {
            (2, at + 9, "]]>")
        } else if rest.starts_with(b"<!") {
            if !rest.get(2)?.is_ascii_alphabetic() {
                return None;
            }
            (3, at + 2, ">")
        } else {
            return tag_end(b, at);
        };
        if self.missing[kind] {
            return None;
        }
        let end = find(b, from, close).map(|found| found + close.len());
        self.missing[kind] = end.is_none();
        end
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_end_at_their_bracket() {
        for (html, len) in [
            ("<a>", Some(3)),
            ("<a-b />x", Some(7)),
            ("<a href='>' b=c d>x", Some(18)),
            ("<a\nb = \"c\"\n>", Some(12)),
            ("</a >", Some(5)),
            ("</a b>", None),
            ("<a b='c'd>", None),
            ("<a b=>", None),
            ("<1>", None),
            ("<a", None),
            ("<a /b>", None),
        ] {
            assert_eq!(tag_end(html.as_bytes(), 0), len, "{html:?}");
        }
    }

    #[test]
    fn block_kinds() {
        let start = |line: &str| HtmlBlock::start(line.as_bytes(), false);
        assert_eq!(start("<PRE>"), Some(HtmlBlock::Raw));
        assert_eq!(start("<div class='x'"), Some(HtmlBlock::BlankLine));
        assert_eq!(start("</div/>"), Some(HtmlBlock::BlankLine));
        assert_eq!(start("<x-y>  "), Some(HtmlBlock::BlankLine));
        assert_eq!(start("<x-y> text"), None);
        assert_eq!(start("<!-- a"), Some(HtmlBlock::Until("-->")));
        assert_eq!(HtmlBlock::start(b"<x-y>", true), None);
        assert_eq!(HtmlBlock::start(b"<div>", true), Some(HtmlBlock::BlankLine));
        assert!(HtmlBlock::Raw.ends_on(b"x</Style> y"));
        assert!(!HtmlBlock::Raw.ends_on(b"x</styles>"));
    }
}
