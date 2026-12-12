//! Shared test helpers: a compact, readable outline of parsed blocks.

#![allow(dead_code)]

use goat2_client_markdown::{
    Block, BlockNode, NodeKind, RichText, RunKind, STYLE_CODE, STYLE_EMPHASIS, STYLE_STRIKETHROUGH,
    STYLE_STRONG,
};

/// One line per node: indentation by depth, kind, and its text with style marks
/// (`**strong**`, `*em*`, `~~strike~~`, `{code}`, `[text](href)`, `![alt](src)`, `/` soft and `//` hard breaks).
pub fn outline(blocks: &[Block]) -> String {
    let mut out = String::new();
    for block in blocks {
        for node in &block.nodes {
            out.push_str(&"  ".repeat(node.depth as usize));
            out.push_str(&node_line(node));
            out.push('\n');
        }
    }
    out
}

pub fn node_line(node: &BlockNode) -> String {
    match &node.kind {
        NodeKind::Paragraph { text } => format!("p {}", rich(text)),
        NodeKind::Heading { level, text, .. } => format!("h{level} {}", rich(text)),
        NodeKind::CodeBlock {
            fenced,
            fence_closed,
            info,
            code,
            ..
        } => format!(
            "code{}{} [{info}] {code:?}",
            if *fenced { "" } else { "(indented)" },
            if *fenced && !*fence_closed {
                "(open)"
            } else {
                ""
            }
        ),
        NodeKind::BlockQuote => "quote".into(),
        NodeKind::List {
            ordered,
            start,
            tight,
            marker,
        } => format!(
            "{} {}{}",
            if *ordered {
                format!("ol{start}")
            } else {
                "ul".into()
            },
            marker,
            if *tight { "" } else { " loose" }
        ),
        NodeKind::ListItem { task } => match task {
            Some(true) => "li [x]".into(),
            Some(false) => "li [ ]".into(),
            None => "li".into(),
        },
        NodeKind::Table {
            alignments,
            header,
            rows,
        } => {
            let row = |cells: &Vec<goat2_client_markdown::TableCell>| {
                cells
                    .iter()
                    .map(|c| rich(&c.text))
                    .collect::<Vec<_>>()
                    .join(" | ")
            };
            let mut s = format!("table {alignments:?} [{}]", row(header));
            for r in rows {
                s.push_str(&format!(" [{}]", row(r)));
            }
            s
        }
        NodeKind::ThematicBreak => "hr".into(),
    }
}

/// Display text with style marks, checking that runs tile the text exactly.
pub fn rich(text: &RichText) -> String {
    let mut out = String::new();
    let mut at = 0u64;
    let mut at16 = 0u64;
    let mut open_link: Option<u32> = None;
    for run in &text.runs {
        assert_eq!(
            run.display.byte_start, at,
            "runs must tile the text: {text:?}"
        );
        assert_eq!(
            run.display.utf16_start, at16,
            "runs must tile the text (utf16): {text:?}"
        );
        at = run.display.byte_end;
        at16 = run.display.utf16_end;
        let s = &text.text[run.display.byte_start as usize..run.display.byte_end as usize];
        assert_eq!(s.encode_utf16().count() as u64, run.display.utf16_len());
        if open_link != run.link {
            if let Some(l) = open_link {
                out.push_str(&format!("]({})", text.links[l as usize].href));
            }
            if run.link.is_some() {
                out.push('[');
            }
            open_link = run.link;
        }
        let mut piece = match run.kind {
            RunKind::SoftBreak => "/".to_string(),
            RunKind::HardBreak => "//".to_string(),
            RunKind::Image => {
                let l = &text.links[run.image.expect("image index") as usize];
                format!("![{s}]({})", l.href)
            }
            _ => s.to_string(),
        };
        if run.style & STYLE_CODE != 0 {
            piece = format!("{{{piece}}}");
        }
        if run.style & STYLE_STRIKETHROUGH != 0 {
            piece = format!("~~{piece}~~");
        }
        if run.style & STYLE_EMPHASIS != 0 {
            piece = format!("*{piece}*");
        }
        if run.style & STYLE_STRONG != 0 {
            piece = format!("**{piece}**");
        }
        out.push_str(&piece);
    }
    if let Some(l) = open_link {
        out.push_str(&format!("]({})", text.links[l as usize].href));
    }
    assert_eq!(
        at as usize,
        text.text.len(),
        "runs must cover the text: {text:?}"
    );
    out
}

/// Deterministic generator (64-bit LCG), so failures reproduce.
pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }

    pub fn below(&mut self, n: u64) -> u64 {
        if n == 0 { 0 } else { self.next() % n }
    }
}

/// Blocks without identity, for comparing incremental and one-shot results.
pub fn contents(blocks: &[Block]) -> Vec<(goat2_client_markdown::Span, Vec<BlockNode>)> {
    blocks.iter().map(|b| (b.span, b.nodes.clone())).collect()
}

/// Splits `text` into chunks of 1..=max bytes at character boundaries.
pub fn chunks(text: &str, rng: &mut Rng, max: u64) -> Vec<String> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < text.len() {
        let mut end = (at + 1 + rng.below(max) as usize).min(text.len());
        while !text.is_char_boundary(end) {
            end += 1;
        }
        out.push(text[at..end].to_string());
        at = end;
    }
    out
}
