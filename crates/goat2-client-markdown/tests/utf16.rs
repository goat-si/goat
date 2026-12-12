//! UTF-16 offsets against a naive model: every span's UTF-16 fields equal `encode_utf16` counts of
//! the text before it, on Hangul, CJK, combining marks, emoji, ZWJ sequences, flags and CRLF.

mod support;

use goat2_client_markdown::{Block, NodeKind, RichText, RunKind, Span, parse};
use support::Rng;

const PIECES: [&str; 24] = [
    "가",
    "한글",
    "\u{1100}\u{1161}",
    "e\u{0301}",
    "😀",
    "👩\u{200d}👧",
    "🇰🇷",
    "日本",
    "a",
    "Z ",
    " ",
    "\n",
    "\r\n",
    "**",
    "*",
    "_",
    "~~",
    "BT",
    "[",
    "](https://x.y/😀)",
    "> ",
    "- ",
    "| ",
    "&amp;",
];

fn u16_at(text: &str, byte: u64) -> u64 {
    assert!(
        text.is_char_boundary(byte as usize),
        "byte {byte} splits a character"
    );
    text[..byte as usize].encode_utf16().count() as u64
}

fn check_span(text: &str, span: &Span, what: &str) {
    assert!(span.byte_start <= span.byte_end, "{what}: {span:?}");
    assert_eq!(
        span.utf16_start,
        u16_at(text, span.byte_start),
        "{what}: {span:?}"
    );
    assert_eq!(
        span.utf16_end,
        u16_at(text, span.byte_end),
        "{what}: {span:?}"
    );
}

fn check_rich(doc: &str, rich: &RichText) {
    for run in &rich.runs {
        check_span(&rich.text, &run.display, "run display");
        check_span(doc, &run.source, "run source");
        let shown = &rich.text[run.display.byte_start as usize..run.display.byte_end as usize];
        let source = &doc[run.source.byte_start as usize..run.source.byte_end as usize];
        let markup = ['\\', '&', '\n', '\r', '*', '_', '~', '[', ']', '<', '\x60'];
        if run.kind == RunKind::Text && run.link.is_none() && !source.contains(markup) {
            assert_eq!(shown, source, "a plain run shows its source: {doc:?}");
        }
    }
    for link in &rich.links {
        check_span(&rich.text, &link.display, "link display");
        check_span(doc, &link.source, "link source");
    }
}

fn check_blocks(doc: &str, blocks: &[Block]) {
    for block in blocks {
        check_span(doc, &block.span, "block");
        for node in &block.nodes {
            check_span(doc, &node.span, "node");
            match &node.kind {
                NodeKind::Paragraph { text } | NodeKind::Heading { text, .. } => {
                    check_rich(doc, text)
                }
                NodeKind::Table { header, rows, .. } => {
                    for cell in header.iter().chain(rows.iter().flatten()) {
                        check_span(doc, &cell.span, "cell");
                        check_rich(doc, &cell.text);
                    }
                }
                _ => {}
            }
        }
    }
}

#[test]
fn spans_match_naive_utf16_counts() {
    let mut rng = Rng(7);
    for _ in 0..400 {
        let doc: String = (0..rng.below(60))
            .map(|_| PIECES[rng.below(PIECES.len() as u64) as usize].replace("BT", "\x60"))
            .collect();
        check_blocks(&doc, &parse(&doc));
    }
}

#[test]
fn nsrange_of_a_korean_emoji_run() {
    let doc = "가 **😀 굵게** 나";
    let blocks = parse(doc);
    let NodeKind::Paragraph { text } = &blocks[0].nodes[0].kind else {
        panic!()
    };
    assert_eq!(text.text, "가 😀 굵게 나");
    let bold = text.runs.iter().find(|r| r.style != 0).expect("bold run");
    // NSRange(location: 2, length: 5): "😀" is two UTF-16 units.
    assert_eq!((bold.display.utf16_start, bold.display.utf16_len()), (2, 5));
    assert_eq!((bold.display.byte_start, bold.display.byte_len()), (4, 11));
    assert_eq!((bold.source.utf16_start, bold.source.utf16_end), (4, 9));
    check_blocks(doc, &blocks);
}
