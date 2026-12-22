//! Raw block tree to the flat, owned [Block] nodes (iterative pre-order, no recursion).

use crate::block::{Kind, ListData, RawNode, Seg, trimmed_len};
use crate::inline::{Content, decode_text, parse_inline};
use crate::model::{BlockNode, NodeKind, RichText, TableCell};
use crate::span::{Span, Utf16Index};
use crate::table::{split_row, table_within_caps};

/// The span and nodes of top-level block `top`.
pub(crate) fn render_block(
    nodes: &[RawNode],
    top: usize,
    src: &str,
    utf16: &Utf16Index,
) -> (Span, Vec<BlockNode>) {
    let mut out: Vec<BlockNode> = Vec::new();
    let mut stack: Vec<(usize, Option<u32>, u32)> = vec![(top, None, 0)];
    while let Some((idx, parent, depth)) = stack.pop() {
        let n = &nodes[idx];
        let span = utf16.span(n.start, n.end.max(n.start));
        let me = out.len() as u32;
        let kind = match n.kind {
            Kind::Paragraph => {
                let in_item = parent.is_some()
                    && nodes
                        .get(n.parent)
                        .is_some_and(|p| p.kind == Kind::Item && p.children.first() == Some(&idx));
                let (content, task) = lines_content(&n.lines, src, in_item);
                if let (Some(task), Some(p)) = (task, parent) {
                    out[p as usize].kind = NodeKind::ListItem { task: Some(task) };
                }
                NodeKind::Paragraph {
                    text: parse_inline(&content, utf16),
                }
            }
            Kind::Heading => {
                let content = if n.setext {
                    lines_content(&n.lines, src, false).0
                } else {
                    let mut c = Content::default();
                    if let Some(seg) = n.lines.first() {
                        c.push_src(src, seg.start, seg.end);
                    }
                    c
                };
                NodeKind::Heading {
                    level: n.level,
                    setext: n.setext,
                    text: parse_inline(&content, utf16),
                }
            }
            Kind::CodeBlock => {
                let info = n
                    .info
                    .map(|s| decode_text(&src[s.start..s.end]))
                    .unwrap_or_default();
                let language = info.split_whitespace().next().map(str::to_string);
                let mut code = String::new();
                for (i, seg) in n.lines.iter().enumerate() {
                    if i > 0 {
                        code.push('\n');
                    }
                    code.extend(std::iter::repeat_n(' ', seg.pad as usize));
                    code.push_str(&src[seg.start..seg.end]);
                }
                if code.contains('\0') {
                    code = code.replace('\0', "\u{FFFD}");
                }
                NodeKind::CodeBlock {
                    fenced: n.fenced,
                    fence_closed: n.fence_closed,
                    info,
                    language,
                    code,
                }
            }
            Kind::BlockQuote => NodeKind::BlockQuote,
            Kind::List => {
                // Every list node is created with its list data.
                let data = n.list.unwrap_or(ListData {
                    ordered: false,
                    marker: b'-',
                    start: 1,
                    marker_offset: 0,
                    padding: 0,
                });
                NodeKind::List {
                    ordered: data.ordered,
                    start: data.start,
                    tight: n.tight,
                    marker: (data.marker as char).to_string(),
                }
            }
            Kind::Item => NodeKind::ListItem { task: None },
            Kind::Table => {
                let body_rows = n.lines.len().saturating_sub(1);
                if !table_within_caps(n.aligns.len(), body_rows) {
                    let mut all_lines = Vec::with_capacity(n.lines.len() + 1);
                    if let Some(&first) = n.lines.first() {
                        all_lines.push(first);
                    }
                    if let Some(delim) = n.delimiter {
                        all_lines.push(delim);
                    }
                    if n.lines.len() > 1 {
                        all_lines.extend_from_slice(&n.lines[1..]);
                    }
                    let (content, _) = lines_content(&all_lines, src, false);
                    NodeKind::Paragraph {
                        text: parse_inline(&content, utf16),
                    }
                } else {
                    let mut rows = n.lines.iter().map(|seg| table_row(*seg, src, utf16));
                    let header = rows.next().unwrap_or_default();
                    let width = header.len();
                    let rows = rows
                        .map(|mut row| {
                            row.truncate(width);
                            row
                        })
                        .collect();
                    NodeKind::Table {
                        alignments: n.aligns.clone(),
                        header,
                        rows,
                    }
                }
            }
            Kind::ThematicBreak => NodeKind::ThematicBreak,
            Kind::Document | Kind::HtmlBlock | Kind::ArtifactDirective | Kind::Footnote => {
                unreachable!("not a block of the feed dialect")
            }
        };
        out.push(BlockNode {
            parent,
            depth,
            span,
            kind,
        });
        for &child in n.children.iter().rev() {
            stack.push((child, Some(me), depth + 1));
        }
    }
    let span = out.first().map(|n| n.span).unwrap_or_default();
    (span, out)
}

/// Paragraph or setext lines joined with `\n`: leading whitespace of every line and trailing whitespace
/// of the last removed. With `task`, a leading `[ ]` / `[x]` is taken off and reported.
fn lines_content(lines: &[Seg], src: &str, task: bool) -> (Content, Option<bool>) {
    let mut content = Content::default();
    let mut checked = None;
    let last = lines.len().saturating_sub(1);
    for (i, seg) in lines.iter().enumerate() {
        let line = &src.as_bytes()[seg.start..seg.end];
        let lead = line
            .iter()
            .take_while(|&&b| b == b' ' || b == b'\t')
            .count();
        let mut start = seg.start + lead;
        let end = if i == last {
            seg.start + trimmed_len(line)
        } else {
            seg.end
        };
        if i == 0 && task {
            let rest = &src.as_bytes()[start..end.max(start)];
            if rest.len() >= 4
                && rest[0] == b'['
                && rest[2] == b']'
                && matches!(rest[3], b' ' | b'\t')
            {
                let mark = match rest[1] {
                    b' ' => Some(false),
                    b'x' | b'X' => Some(true),
                    _ => None,
                };
                if let Some(mark) = mark {
                    checked = Some(mark);
                    start += 3 + rest[3..]
                        .iter()
                        .take_while(|&&b| b == b' ' || b == b'\t')
                        .count();
                }
            }
        }
        if i > 0 {
            content.push_str("\n");
        }
        content.push_src(src, start, end.max(start));
    }
    (content, checked)
}

/// Cells of one table row; `\|` becomes a literal pipe before inline parsing.
fn table_row(seg: Seg, src: &str, utf16: &Utf16Index) -> Vec<TableCell> {
    let row = &src.as_bytes()[seg.start..seg.end];
    split_row(row)
        .into_iter()
        .map(|(s, e)| {
            let (abs_s, abs_e) = (seg.start + s, seg.start + e);
            let mut content = Content::default();
            let mut piece = abs_s;
            let mut i = abs_s;
            while i < abs_e {
                if i + 1 < abs_e && src.as_bytes()[i] == b'\\' && src.as_bytes()[i + 1] == b'|' {
                    content.push_src(src, piece, i);
                    piece = i + 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            content.push_src(src, piece, abs_e);
            TableCell {
                span: utf16.span(abs_s, abs_e),
                text: if content.text.is_empty() {
                    RichText::default()
                } else {
                    parse_inline(&content, utf16)
                },
            }
        })
        .collect()
}
