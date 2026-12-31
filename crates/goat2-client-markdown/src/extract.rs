//! Parts of a Markdown text that native callers need without a whole document.

use crate::details::{DetailSegment, split_details};
use crate::inline::{Content, parse_inline};
use crate::math::{rich_text_without_math, split_inline_math};
use crate::model::{LinkKind, RichText};
use crate::rich::RichInlineText;
use crate::span::{Span, Utf16Index};

/// An image as written, with its place in the text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageMatch {
    /// The destination after escapes and entities are decoded. Not checked for safety.
    pub source: String,
    pub alt: String,
    pub title: Option<String>,
    pub span: Span,
}

/// A stretch of text, or one top-level fold when [DetailsPart::fold] is set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DetailsPart {
    pub span: Span,
    pub fold: Option<DetailsFold>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DetailsFold {
    pub summary: Option<String>,
    pub open: bool,
    /// False while the closing tag has not arrived.
    pub closed: bool,
    pub body: Span,
}

fn indexed(text: &str) -> Utf16Index {
    let mut utf16 = Utf16Index::default();
    utf16.extend(text);
    utf16
}

fn inline_of(text: &str, utf16: &Utf16Index) -> RichText {
    let mut content = Content::default();
    let mut start = 0;
    for line in text.split_inclusive('\n') {
        let end = start + line.len();
        if let Some(body) = line.strip_suffix("\r\n") {
            content.push_src(text, start, start + body.len());
            content.push_src(text, end - 1, end);
        } else {
            content.push_src(text, start, end);
        }
        start = end;
    }
    parse_inline(&content, utf16)
}

/// Reads all of text as inline Markdown, so a line such as "1. a" or "# a" stays as written.
pub fn parse_inline_text(text: &str, enable_math: bool) -> RichInlineText {
    let utf16 = indexed(text);
    let rich = inline_of(text, &utf16);
    if enable_math {
        split_inline_math(rich, text, &utf16)
    } else {
        rich_text_without_math(rich)
    }
}

/// Every image outside code, in order. An image in the alt text of another belongs to that one.
pub fn find_images(text: &str) -> Vec<ImageMatch> {
    if !text.contains("![") {
        return Vec::new();
    }
    let rich = inline_of(text, &indexed(text));
    let mut images: Vec<ImageMatch> = rich
        .links
        .iter()
        .filter(|link| link.kind == LinkKind::Image)
        .map(|link| ImageMatch {
            source: link.href.clone(),
            alt: rich.text[link.display.byte_start as usize..link.display.byte_end as usize]
                .to_string(),
            title: link.title.clone(),
            span: link.source,
        })
        .collect();
    images.sort_by_key(|image| image.span.byte_start);
    images
}

/// Splits the top-level folds out of text. The parts cover text without gaps.
pub fn split_details_parts(text: &str) -> Vec<DetailsPart> {
    let utf16 = indexed(text);
    let bom = if text.starts_with('\u{FEFF}') { 3 } else { 0 };
    let mut parts: Vec<DetailsPart> = split_details(text, bom..text.len())
        .into_iter()
        .map(|segment| match segment {
            DetailSegment::Markdown { start, end } => DetailsPart {
                span: utf16.span(start, end),
                fold: None,
            },
            DetailSegment::Details {
                full_start,
                full_end,
                open,
                closed,
                summary,
                body_start,
                body_end,
                ..
            } => DetailsPart {
                span: utf16.span(full_start, full_end),
                fold: Some(DetailsFold {
                    summary,
                    open,
                    closed,
                    body: utf16.span(body_start, body_end),
                }),
            },
        })
        .collect();
    if bom > 0 {
        match parts.first_mut() {
            Some(first) if first.fold.is_none() => {
                first.span = utf16.span(0, first.span.byte_end as usize);
            }
            _ => parts.insert(
                0,
                DetailsPart {
                    span: utf16.span(0, bom),
                    fold: None,
                },
            ),
        }
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utf16_slice(text: &str, span: Span) -> String {
        let units: Vec<u16> = text.encode_utf16().collect();
        String::from_utf16(&units[span.utf16_start as usize..span.utf16_end as usize]).unwrap()
    }

    #[test]
    fn inline_text_keeps_block_markers_as_written() {
        for text in ["1. foo", "- x", "# a", "> q", "---", "    code"] {
            assert_eq!(parse_inline_text(text, true).text, text);
        }
        let rich = parse_inline_text("1. **굵게** [a](https://a.b)\r\n$x^2$", true);
        assert_eq!(rich.text, "1. 굵게 a\n$x^2$");
        assert_eq!(rich.links.len(), 1);
        assert_eq!(rich.math_ranges.len(), 1);
        assert!(parse_inline_text("$x^2$", false).math_ranges.is_empty());
        let artifact = "goat-artifact://v1/art_0123456789abcdef0123456789abcdef";
        for label in ["", " "] {
            let rich = parse_inline_text(&format!("See [{label}]({artifact})."), false);
            assert_eq!(rich.text, format!("See {artifact}."));
            assert_eq!(rich.links.len(), 1);
        }
        assert_eq!(parse_inline_text("[](https://a.b) x", false).text, " x");
    }

    #[test]
    fn images_carry_their_source_and_exact_range() {
        let text = concat!(
            "😀 ![a \\] b](one\\(1\\).png \"T\") \x60![no](code.png)\x60 ",
            "[![in](two.png)](https://a.b) ![](<charts/Q1 report (final).png> \"Quarterly\") \\![no](x.png) ![p](a(b).png)",
        );
        let found = find_images(text);
        let read: Vec<_> = found
            .iter()
            .map(|i| (i.alt.as_str(), i.source.as_str(), i.title.as_deref()))
            .collect();
        assert_eq!(
            read,
            [
                ("a ] b", "one(1).png", Some("T")),
                ("in", "two.png", None),
                ("", "charts/Q1 report (final).png", Some("Quarterly")),
                ("p", "a(b).png", None),
            ]
        );
        assert_eq!(
            utf16_slice(text, found[0].span),
            "![a \\] b](one\\(1\\).png \"T\")"
        );
        assert_eq!(utf16_slice(text, found[1].span), "![in](two.png)");
    }

    #[test]
    fn details_parts_cover_the_text_without_gaps() {
        for text in [
            "가 앞\r\n\r\n<details open><summary>A &amp; <b>B</b></summary>\r\n몸\r\n</details>\r\n뒤",
            "\u{FEFF}<details>\nx\n</details>",
            "\u{FEFF}plain",
            "<details>\n<summary>s</summary>\nstill open",
        ] {
            let parts = split_details_parts(text);
            let joined: String = parts.iter().map(|p| utf16_slice(text, p.span)).collect();
            assert_eq!(joined, text);
        }
        let text = "가 앞\n\n<details open><summary>A &amp; <b>B</b></summary>\n몸\n</details>\n";
        let fold = split_details_parts(text)[1].fold.clone().unwrap();
        assert_eq!(fold.summary.as_deref(), Some("A & B"));
        assert!(fold.open && fold.closed);
        assert_eq!(utf16_slice(text, fold.body), "\n몸\n");
        assert!(split_details_parts("").is_empty());
    }
}
