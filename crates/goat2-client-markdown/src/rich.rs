//! Rich Markdown structured AST: YAML frontmatter masking, `<details><summary>` folds,
//! currency-safe display & inline LaTeX math, GFM task checkboxes with source byte offsets,
//! GitHub Alerts (`> [!NOTE|TIP|IMPORTANT|WARNING|CAUTION]`), backtick-safe bounded GFM tables,
//! Hangul-stopping bare URLs, and CJK-flanking emphasis — built directly on the single core
//! CommonMark + GFM parser in this crate.

use crate::block::{BlockParser, Kind, ListData, RawNode, Seg, trimmed_len};
use crate::details::{DetailSegment, MAX_DETAILS_NESTING, split_details};
use crate::frontmatter::{Frontmatter, find_frontmatter_indexed};
use crate::inline::{Content, decode_text, parse_inline};
use crate::math::{
    MathRange, MathSegment, rich_text_without_math, split_display_math, split_inline_math,
};
use crate::model::{Alignment, Link};
use crate::span::{Span, Utf16Index};
use crate::table::{split_row, table_within_caps};
use std::ops::Range;

/// GitHub Alert callout kind (`> [!NOTE]`, `> [!TIP]`, `> [!IMPORTANT]`, `> [!WARNING]`, `> [!CAUTION]`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GithubAlertKind {
    Note,
    Tip,
    Important,
    Warning,
    Caution,
}

/// A GFM task list checkbox with its exact source span (`[ ]` / `[x]` / `[X]`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TaskCheckbox {
    pub checked: bool,
    /// Exact source span of the 3-byte `[ ]` / `[x]` / `[X]` marker in the original Markdown.
    pub marker_span: Span,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RichRunKind {
    Text,
    Code,
    SoftBreak,
    HardBreak,
    Image,
    InlineMath,
    DisplayMath,
}

/// One contiguous inline run inside [RichInlineText].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RichInlineRun {
    pub kind: RichRunKind,
    /// Bitmask of `STYLE_*` flags.
    pub style: u8,
    pub link: Option<u32>,
    pub image: Option<u32>,
    /// Index into `RichInlineText::math_ranges` for `InlineMath` / `DisplayMath` runs.
    pub math: Option<u32>,
    pub display: Span,
    pub source: Span,
}

/// Flattened display text with styled runs, links, and inline LaTeX math ranges.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RichInlineText {
    pub text: String,
    pub runs: Vec<RichInlineRun>,
    pub links: Vec<Link>,
    pub math_ranges: Vec<MathRange>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RichTableCell {
    pub span: Span,
    pub text: RichInlineText,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RichNodeKind {
    Paragraph {
        text: RichInlineText,
    },
    Heading {
        level: u8,
        setext: bool,
        text: RichInlineText,
    },
    CodeBlock {
        fenced: bool,
        fence_closed: bool,
        info: String,
        language: Option<String>,
        code: String,
    },
    BlockQuote {
        alert: Option<GithubAlertKind>,
    },
    List {
        ordered: bool,
        start: u64,
        tight: bool,
        marker: String,
    },
    ListItem {
        task: Option<TaskCheckbox>,
    },
    Table {
        alignments: Vec<Alignment>,
        header: Vec<RichTableCell>,
        rows: Vec<Vec<RichTableCell>>,
    },
    ThematicBreak,
    MathBlock {
        tex: String,
        raw: String,
        closed: bool,
    },
    Details {
        summary: Option<String>,
        summary_text: Option<RichInlineText>,
        open: bool,
        closed: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RichBlockNode {
    pub parent: Option<u32>,
    pub depth: u32,
    pub span: Span,
    pub kind: RichNodeKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RichBlock {
    pub id: u64,
    pub span: Span,
    pub nodes: Vec<RichBlockNode>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RichDocument {
    pub frontmatter: Option<Frontmatter>,
    pub blocks: Vec<RichBlock>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RichParseOptions {
    pub mask_frontmatter: bool,
    pub enable_details: bool,
    pub enable_math: bool,
    pub enable_github_alerts: bool,
}

impl Default for RichParseOptions {
    fn default() -> Self {
        Self {
            mask_frontmatter: true,
            enable_details: true,
            enable_math: true,
            enable_github_alerts: true,
        }
    }
}

/// Parses `markdown` into a full [RichDocument] with all rich block extensions enabled.
pub fn parse_rich(markdown: &str) -> RichDocument {
    parse_rich_with_options(markdown, RichParseOptions::default())
}

/// Parses `markdown` into a [RichDocument] with explicit feature toggles.
pub fn parse_rich_with_options(markdown: &str, options: RichParseOptions) -> RichDocument {
    let mut utf16 = Utf16Index::default();
    utf16.extend(markdown);

    let (frontmatter, body_start) = if options.mask_frontmatter {
        match find_frontmatter_indexed(markdown, &utf16) {
            Some((fm, start)) => (Some(fm), start),
            None => (None, 0),
        }
    } else {
        (None, 0)
    };

    let mut next_id = 1u64;
    let mut blocks = Vec::new();
    if body_start < markdown.len() {
        parse_top_level_range(
            markdown,
            body_start..markdown.len(),
            &utf16,
            options,
            &mut next_id,
            &mut blocks,
        );
    }

    RichDocument {
        frontmatter,
        blocks,
    }
}

fn parse_top_level_range(
    src: &str,
    range: Range<usize>,
    utf16: &Utf16Index,
    options: RichParseOptions,
    next_id: &mut u64,
    out_blocks: &mut Vec<RichBlock>,
) {
    let detail_segments = if options.enable_details {
        split_details(src, range)
    } else if range.is_empty() {
        Vec::new()
    } else {
        vec![DetailSegment::Markdown {
            start: range.start,
            end: range.end,
        }]
    };

    for seg in detail_segments {
        match seg {
            DetailSegment::Details {
                full_start,
                full_end,
                open,
                closed,
                summary,
                summary_inner_range,
                body_start,
                body_end,
            } => {
                let span = utf16.span(full_start, full_end);
                let summary_text = summary_inner_range.and_then(|(s, e)| {
                    render_summary_rich_text(src, s, e, utf16, options.enable_math)
                });
                let mut nodes = vec![RichBlockNode {
                    parent: None,
                    depth: 0,
                    span,
                    kind: RichNodeKind::Details {
                        summary,
                        summary_text,
                        open,
                        closed,
                    },
                }];
                if body_start < body_end {
                    parse_nested_range(
                        src,
                        body_start..body_end,
                        utf16,
                        options,
                        0,
                        1,
                        1,
                        &mut nodes,
                    );
                }
                let id = *next_id;
                *next_id += 1;
                out_blocks.push(RichBlock { id, span, nodes });
            }
            DetailSegment::Markdown { start, end } => {
                parse_math_and_markdown_top(src, start..end, utf16, options, next_id, out_blocks);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)] // -- recursive arena builder threads parent/depth/details_depth without allocations
fn parse_nested_range(
    src: &str,
    range: Range<usize>,
    utf16: &Utf16Index,
    options: RichParseOptions,
    parent_idx: u32,
    details_depth: usize,
    node_depth: u32,
    out_nodes: &mut Vec<RichBlockNode>,
) {
    let detail_segments = if options.enable_details && details_depth < MAX_DETAILS_NESTING {
        split_details(src, range)
    } else if range.is_empty() {
        Vec::new()
    } else {
        vec![DetailSegment::Markdown {
            start: range.start,
            end: range.end,
        }]
    };

    for seg in detail_segments {
        match seg {
            DetailSegment::Details {
                full_start,
                full_end,
                open,
                closed,
                summary,
                summary_inner_range,
                body_start,
                body_end,
            } => {
                let me = out_nodes.len() as u32;
                let span = utf16.span(full_start, full_end);
                let summary_text = summary_inner_range.and_then(|(s, e)| {
                    render_summary_rich_text(src, s, e, utf16, options.enable_math)
                });
                out_nodes.push(RichBlockNode {
                    parent: Some(parent_idx),
                    depth: node_depth,
                    span,
                    kind: RichNodeKind::Details {
                        summary,
                        summary_text,
                        open,
                        closed,
                    },
                });
                if body_start < body_end {
                    parse_nested_range(
                        src,
                        body_start..body_end,
                        utf16,
                        options,
                        me,
                        details_depth + 1,
                        node_depth + 1,
                        out_nodes,
                    );
                }
            }
            DetailSegment::Markdown { start, end } => {
                let math_segs = if options.enable_math {
                    split_display_math(src, start..end)
                } else if start < end {
                    vec![MathSegment::Markdown { start, end }]
                } else {
                    Vec::new()
                };
                for mseg in math_segs {
                    match mseg {
                        MathSegment::MathBlock {
                            full_start,
                            full_end,
                            tex,
                            raw,
                            closed,
                        } => {
                            out_nodes.push(RichBlockNode {
                                parent: Some(parent_idx),
                                depth: node_depth,
                                span: utf16.span(full_start, full_end),
                                kind: RichNodeKind::MathBlock { tex, raw, closed },
                            });
                        }
                        MathSegment::Markdown { start: ms, end: me } => {
                            let parser = parse_blocks_range(src, ms..me);
                            for &top in parser.top() {
                                render_rich_subtree(
                                    &parser.nodes,
                                    top,
                                    Some(parent_idx),
                                    node_depth,
                                    src,
                                    utf16,
                                    options,
                                    out_nodes,
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}

fn parse_math_and_markdown_top(
    src: &str,
    range: Range<usize>,
    utf16: &Utf16Index,
    options: RichParseOptions,
    next_id: &mut u64,
    out_blocks: &mut Vec<RichBlock>,
) {
    let math_segs = if options.enable_math {
        split_display_math(src, range)
    } else if range.is_empty() {
        Vec::new()
    } else {
        vec![MathSegment::Markdown {
            start: range.start,
            end: range.end,
        }]
    };

    for mseg in math_segs {
        match mseg {
            MathSegment::MathBlock {
                full_start,
                full_end,
                tex,
                raw,
                closed,
            } => {
                let span = utf16.span(full_start, full_end);
                let id = *next_id;
                *next_id += 1;
                out_blocks.push(RichBlock {
                    id,
                    span,
                    nodes: vec![RichBlockNode {
                        parent: None,
                        depth: 0,
                        span,
                        kind: RichNodeKind::MathBlock { tex, raw, closed },
                    }],
                });
            }
            MathSegment::Markdown { start, end } => {
                let parser = parse_blocks_range(src, start..end);
                for &top in parser.top() {
                    let mut nodes = Vec::new();
                    render_rich_subtree(
                        &parser.nodes,
                        top,
                        None,
                        0,
                        src,
                        utf16,
                        options,
                        &mut nodes,
                    );
                    let span = nodes.first().map(|n| n.span).unwrap_or_default();
                    let id = *next_id;
                    *next_id += 1;
                    out_blocks.push(RichBlock { id, span, nodes });
                }
            }
        }
    }
}

fn parse_blocks_range(src: &str, range: Range<usize>) -> BlockParser {
    let mut parser = BlockParser::new();
    let bytes = src.as_bytes();
    let mut pos = range.start;
    while pos < range.end {
        let start = pos;
        let mut end = pos;
        while end < range.end && bytes[end] != b'\n' && bytes[end] != b'\r' {
            end += 1;
        }
        let next = if end >= range.end {
            range.end
        } else if bytes[end] == b'\r' && end + 1 < range.end && bytes[end + 1] == b'\n' {
            end + 2
        } else {
            end + 1
        };
        parser.feed(src, start, end, false);
        pos = next;
    }
    parser.finalize_all();
    parser
}

fn render_summary_rich_text(
    src: &str,
    start: usize,
    end: usize,
    utf16: &Utf16Index,
    enable_math: bool,
) -> Option<RichInlineText> {
    let slice = &src[start..end];
    let trimmed = slice.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lead = slice.len() - slice.trim_start().len();
    let s = start + lead;
    let e = s + trimmed.len();
    let mut content = Content::default();
    content.push_src(src, s, e);
    let rich = parse_inline(&content, utf16);
    Some(if enable_math {
        split_inline_math(rich, src, utf16)
    } else {
        rich_text_without_math(rich)
    })
}

/// Checks if a paragraph's first line is a GitHub Alert marker (`[!NOTE]`, `[!TIP]`,
/// `[!IMPORTANT]`, `[!WARNING]`, `[!CAUTION]`) ending its line (or EOF).
fn detect_github_alert(lines: &[Seg], src: &str) -> Option<GithubAlertKind> {
    let first = lines.first()?;
    let line = &src[first.start..first.end];
    let trimmed = line.trim();
    let rest = trimmed.strip_prefix("[!")?;
    let kind_str = rest.strip_suffix(']')?;
    if kind_str.eq_ignore_ascii_case("NOTE") {
        Some(GithubAlertKind::Note)
    } else if kind_str.eq_ignore_ascii_case("TIP") {
        Some(GithubAlertKind::Tip)
    } else if kind_str.eq_ignore_ascii_case("IMPORTANT") {
        Some(GithubAlertKind::Important)
    } else if kind_str.eq_ignore_ascii_case("WARNING") {
        Some(GithubAlertKind::Warning)
    } else if kind_str.eq_ignore_ascii_case("CAUTION") {
        Some(GithubAlertKind::Caution)
    } else {
        None
    }
}

#[allow(clippy::too_many_arguments)] // -- mirrors render_block iterative pre-order walk with rich options
fn render_rich_subtree(
    nodes: &[RawNode],
    top: usize,
    root_parent: Option<u32>,
    root_depth: u32,
    src: &str,
    utf16: &Utf16Index,
    options: RichParseOptions,
    out: &mut Vec<RichBlockNode>,
) {
    let mut stack: Vec<(usize, Option<u32>, u32, bool)> =
        vec![(top, root_parent, root_depth, false)];
    while let Some((idx, parent, depth, strip_alert_first_line)) = stack.pop() {
        let n = &nodes[idx];
        let span = utf16.span(n.start, n.end.max(n.start));
        let me = out.len() as u32;

        let inline_from = |content: &Content| {
            let parsed = parse_inline(content, utf16);
            if options.enable_math {
                split_inline_math(parsed, src, utf16)
            } else {
                rich_text_without_math(parsed)
            }
        };

        let mut alert_on_first_para = false;
        let kind = match n.kind {
            Kind::Paragraph => {
                let slice_lines = if strip_alert_first_line {
                    if n.lines.len() <= 1 {
                        continue;
                    }
                    &n.lines[1..]
                } else {
                    &n.lines[..]
                };
                let in_item = !strip_alert_first_line
                    && parent.is_some()
                    && nodes
                        .get(n.parent)
                        .is_some_and(|p| p.kind == Kind::Item && p.children.first() == Some(&idx));
                let (content, task) = lines_content_with_task(slice_lines, src, utf16, in_item);
                if let (Some(task), Some(p)) = (task, parent) {
                    out[p as usize].kind = RichNodeKind::ListItem { task: Some(task) };
                }
                let para_span = if strip_alert_first_line {
                    let s = slice_lines.first().map_or(n.start, |l| l.start);
                    let e = slice_lines.last().map_or(n.end, |l| {
                        l.start + trimmed_len(&src.as_bytes()[l.start..l.end])
                    });
                    utf16.span(s, e.max(s))
                } else {
                    span
                };
                out.push(RichBlockNode {
                    parent,
                    depth,
                    span: para_span,
                    kind: RichNodeKind::Paragraph {
                        text: inline_from(&content),
                    },
                });
                continue;
            }
            Kind::Heading => {
                let content = if n.setext {
                    lines_content_with_task(&n.lines, src, utf16, false).0
                } else {
                    let mut c = Content::default();
                    if let Some(seg) = n.lines.first() {
                        c.push_src(src, seg.start, seg.end);
                    }
                    c
                };
                RichNodeKind::Heading {
                    level: n.level,
                    setext: n.setext,
                    text: inline_from(&content),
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
                RichNodeKind::CodeBlock {
                    fenced: n.fenced,
                    fence_closed: n.fence_closed,
                    info,
                    language,
                    code,
                }
            }
            Kind::BlockQuote => {
                let alert = if options.enable_github_alerts {
                    n.children.first().and_then(|&first_child| {
                        let child = &nodes[first_child];
                        if child.kind == Kind::Paragraph {
                            detect_github_alert(&child.lines, src)
                        } else {
                            None
                        }
                    })
                } else {
                    None
                };
                alert_on_first_para = alert.is_some();
                RichNodeKind::BlockQuote { alert }
            }
            Kind::List => {
                let data = n.list.unwrap_or(ListData {
                    ordered: false,
                    marker: b'-',
                    start: 1,
                    marker_offset: 0,
                    padding: 0,
                });
                RichNodeKind::List {
                    ordered: data.ordered,
                    start: data.start,
                    tight: n.tight,
                    marker: (data.marker as char).to_string(),
                }
            }
            Kind::Item => RichNodeKind::ListItem { task: None },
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
                    let (content, _) = lines_content_with_task(&all_lines, src, utf16, false);
                    RichNodeKind::Paragraph {
                        text: inline_from(&content),
                    }
                } else {
                    let mut rows = n
                        .lines
                        .iter()
                        .map(|seg| rich_table_row(*seg, src, utf16, options.enable_math));
                    let header = rows.next().unwrap_or_default();
                    let width = header.len();
                    let rows = rows
                        .map(|mut row| {
                            row.truncate(width);
                            row
                        })
                        .collect();
                    RichNodeKind::Table {
                        alignments: n.aligns.clone(),
                        header,
                        rows,
                    }
                }
            }
            Kind::ThematicBreak => RichNodeKind::ThematicBreak,
            Kind::Document | Kind::HtmlBlock | Kind::ArtifactDirective | Kind::Footnote => {
                unreachable!("not a block of the feed dialect")
            }
        };

        out.push(RichBlockNode {
            parent,
            depth,
            span,
            kind,
        });
        for (i, &child) in n.children.iter().enumerate().rev() {
            let strip = alert_on_first_para && i == 0;
            stack.push((child, Some(me), depth + 1, strip));
        }
    }
}

fn lines_content_with_task(
    lines: &[Seg],
    src: &str,
    utf16: &Utf16Index,
    task: bool,
) -> (Content, Option<TaskCheckbox>) {
    let mut content = Content::default();
    let mut checkbox = None;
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
            if rest.len() >= 3
                && rest[0] == b'['
                && rest[2] == b']'
                && rest.get(3).is_none_or(|&b| b == b' ' || b == b'\t')
            {
                let mark = match rest[1] {
                    b' ' => Some(false),
                    b'x' | b'X' => Some(true),
                    _ => None,
                };
                if let Some(checked) = mark {
                    checkbox = Some(TaskCheckbox {
                        checked,
                        marker_span: utf16.span(start, start + 3),
                    });
                    let skip = if rest.len() > 3 {
                        3 + rest[3..]
                            .iter()
                            .take_while(|&&b| b == b' ' || b == b'\t')
                            .count()
                    } else {
                        3
                    };
                    start += skip;
                }
            }
        }
        if i > 0 {
            content.push_str("\n");
        }
        content.push_src(src, start, end.max(start));
    }
    (content, checkbox)
}

fn rich_table_row(
    seg: Seg,
    src: &str,
    utf16: &Utf16Index,
    enable_math: bool,
) -> Vec<RichTableCell> {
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
            let text = if content.text.is_empty() {
                RichInlineText::default()
            } else {
                let parsed = parse_inline(&content, utf16);
                if enable_math {
                    split_inline_math(parsed, src, utf16)
                } else {
                    rich_text_without_math(parsed)
                }
            };
            RichTableCell {
                span: utf16.span(abs_s, abs_e),
                text,
            }
        })
        .collect()
}
