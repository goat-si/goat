//! Conversions from `goat2-client-markdown` core records into flat UniFFI records, applying
//! the strict security gate and source-aware O(N) LaTeX math range extraction.

use goat2_client_markdown::{
    Alignment, Block, BlockNode, BlockedReason, Frontmatter, GithubAlertKind, InlineRun, Link,
    LinkKind, LinkTarget, MathRange, NodeKind, ParseStats, RichBlock, RichBlockNode, RichDocument,
    RichInlineRun, RichInlineText, RichNodeKind, RichParseOptions, RichRunKind, RichTableCell,
    RichText, RunKind, Span, TableCell, TaskCheckbox,
};

use super::math::extract_math_ranges;
use super::security::{classify_image_source_strict, classify_link_strict};
use super::types::{
    FfiMarkdownAlignment, FfiMarkdownBlock, FfiMarkdownBlockNode, FfiMarkdownBlockedReason,
    FfiMarkdownFrontmatter, FfiMarkdownGithubAlertKind, FfiMarkdownInlineRun, FfiMarkdownLink,
    FfiMarkdownLinkKind, FfiMarkdownLinkTarget, FfiMarkdownNodeKind, FfiMarkdownParseStats,
    FfiMarkdownRichText, FfiMarkdownRunKind, FfiMarkdownSpan, FfiMarkdownTableCell,
    FfiMarkdownTableRow, FfiMarkdownTaskCheckbox, FfiRichMarkdownBlock, FfiRichMarkdownBlockNode,
    FfiRichMarkdownDocument, FfiRichMarkdownInlineRun, FfiRichMarkdownMathRange,
    FfiRichMarkdownNodeKind, FfiRichMarkdownOptions, FfiRichMarkdownRunKind,
    FfiRichMarkdownTableCell, FfiRichMarkdownTableRow, FfiRichMarkdownText,
};

impl From<Span> for FfiMarkdownSpan {
    fn from(span: Span) -> Self {
        Self {
            byte_start: span.byte_start,
            byte_end: span.byte_end,
            utf16_start: span.utf16_start,
            utf16_end: span.utf16_end,
        }
    }
}

impl From<BlockedReason> for FfiMarkdownBlockedReason {
    fn from(reason: BlockedReason) -> Self {
        match reason {
            BlockedReason::DangerousScheme => Self::DangerousScheme,
            BlockedReason::UnsupportedScheme => Self::UnsupportedScheme,
            BlockedReason::Empty => Self::Empty,
        }
    }
}

impl From<LinkTarget> for FfiMarkdownLinkTarget {
    fn from(target: LinkTarget) -> Self {
        match target {
            LinkTarget::Web { url } => Self::Web { url },
            LinkTarget::Email { address } => Self::Email { address },
            LinkTarget::Thread { thread_id } => Self::Thread { thread_id },
            LinkTarget::Citation { href } => Self::Citation { href },
            LinkTarget::Context { href } => Self::Context { href },
            LinkTarget::File {
                path,
                line,
                column,
                end_line,
                network,
            } => Self::File {
                path,
                line,
                column,
                end_line,
                network,
            },
            LinkTarget::Anchor { fragment } => Self::Anchor { fragment },
            LinkTarget::Relative { href } => Self::Relative { href },
            LinkTarget::Blocked { reason } => Self::Blocked {
                reason: reason.into(),
            },
        }
    }
}

impl From<Alignment> for FfiMarkdownAlignment {
    fn from(alignment: Alignment) -> Self {
        match alignment {
            Alignment::None => Self::None,
            Alignment::Left => Self::Left,
            Alignment::Center => Self::Center,
            Alignment::Right => Self::Right,
        }
    }
}

impl From<RunKind> for FfiMarkdownRunKind {
    fn from(kind: RunKind) -> Self {
        match kind {
            RunKind::Text => Self::Text,
            RunKind::Code => Self::Code,
            RunKind::SoftBreak => Self::SoftBreak,
            RunKind::HardBreak => Self::HardBreak,
            RunKind::Image => Self::Image,
        }
    }
}

impl From<LinkKind> for FfiMarkdownLinkKind {
    fn from(kind: LinkKind) -> Self {
        match kind {
            LinkKind::Inline => Self::Inline,
            LinkKind::Autolink => Self::Autolink,
            LinkKind::Image => Self::Image,
        }
    }
}

impl From<&InlineRun> for FfiMarkdownInlineRun {
    fn from(run: &InlineRun) -> Self {
        Self {
            kind: run.kind.into(),
            style: run.style,
            link_index: run.link,
            image_index: run.image,
            display: run.display.into(),
            source: run.source.into(),
        }
    }
}

impl From<&Link> for FfiMarkdownLink {
    fn from(link: &Link) -> Self {
        let strict_target = match link.kind {
            LinkKind::Image => classify_image_source_strict(&link.href),
            LinkKind::Inline | LinkKind::Autolink => classify_link_strict(&link.href),
        };
        Self {
            kind: link.kind.into(),
            href: link.href.clone(),
            title: link.title.clone(),
            target: strict_target.into(),
            display: link.display.into(),
            source: link.source.into(),
        }
    }
}

pub(crate) fn convert_rich_text(rich: &RichText, source: Option<&str>) -> FfiMarkdownRichText {
    FfiMarkdownRichText {
        text: rich.text.clone(),
        runs: rich.runs.iter().map(FfiMarkdownInlineRun::from).collect(),
        links: rich.links.iter().map(FfiMarkdownLink::from).collect(),
        math_ranges: extract_math_ranges(rich, source),
    }
}

fn convert_table_cell(cell: &TableCell, source: Option<&str>) -> FfiMarkdownTableCell {
    FfiMarkdownTableCell {
        span: cell.span.into(),
        text: convert_rich_text(&cell.text, source),
    }
}

fn convert_node_kind(kind: &NodeKind, source: Option<&str>) -> FfiMarkdownNodeKind {
    match kind {
        NodeKind::Paragraph { text } => FfiMarkdownNodeKind::Paragraph {
            text: convert_rich_text(text, source),
        },
        NodeKind::Heading {
            level,
            setext,
            text,
        } => FfiMarkdownNodeKind::Heading {
            level: *level,
            setext: *setext,
            text: convert_rich_text(text, source),
        },
        NodeKind::CodeBlock {
            fenced,
            fence_closed,
            info,
            language,
            code,
        } => FfiMarkdownNodeKind::CodeBlock {
            fenced: *fenced,
            fence_closed: *fence_closed,
            info: info.clone(),
            language: language.clone(),
            code: code.clone(),
        },
        NodeKind::BlockQuote => FfiMarkdownNodeKind::BlockQuote,
        NodeKind::List {
            ordered,
            start,
            tight,
            marker,
        } => FfiMarkdownNodeKind::ListBlock {
            ordered: *ordered,
            start: *start,
            tight: *tight,
            marker: marker.clone(),
        },
        NodeKind::ListItem { task } => FfiMarkdownNodeKind::ListItem { task: *task },
        NodeKind::Table {
            alignments,
            header,
            rows,
        } => FfiMarkdownNodeKind::Table {
            alignments: alignments.iter().copied().map(Into::into).collect(),
            header: header
                .iter()
                .map(|c| convert_table_cell(c, source))
                .collect(),
            rows: rows
                .iter()
                .map(|row| FfiMarkdownTableRow {
                    cells: row.iter().map(|c| convert_table_cell(c, source)).collect(),
                })
                .collect(),
        },
        NodeKind::ThematicBreak => FfiMarkdownNodeKind::ThematicBreak,
    }
}

fn convert_block_node(node: &BlockNode, source: Option<&str>) -> FfiMarkdownBlockNode {
    FfiMarkdownBlockNode {
        parent: node.parent,
        depth: node.depth,
        span: node.span.into(),
        kind: convert_node_kind(&node.kind, source),
    }
}

pub(crate) fn convert_block(block: &Block, source: Option<&str>) -> FfiMarkdownBlock {
    FfiMarkdownBlock {
        id: block.id,
        rev: block.rev,
        closed: block.closed,
        span: block.span.into(),
        nodes: block
            .nodes
            .iter()
            .map(|n| convert_block_node(n, source))
            .collect(),
    }
}

impl From<ParseStats> for FfiMarkdownParseStats {
    fn from(stats: ParseStats) -> Self {
        Self {
            bytes_fed: stats.bytes_fed,
            lines_fed: stats.lines_fed,
            closed_renders: stats.closed_renders,
            tail_renders: stats.tail_renders,
            tail_bytes: stats.tail_bytes,
            resets: stats.resets,
        }
    }
}

impl From<FfiRichMarkdownOptions> for RichParseOptions {
    fn from(opts: FfiRichMarkdownOptions) -> Self {
        Self {
            mask_frontmatter: opts.mask_frontmatter,
            enable_details: opts.enable_details,
            enable_math: opts.enable_math,
            enable_github_alerts: opts.enable_github_alerts,
        }
    }
}

impl From<GithubAlertKind> for FfiMarkdownGithubAlertKind {
    fn from(kind: GithubAlertKind) -> Self {
        match kind {
            GithubAlertKind::Note => Self::Note,
            GithubAlertKind::Tip => Self::Tip,
            GithubAlertKind::Important => Self::Important,
            GithubAlertKind::Warning => Self::Warning,
            GithubAlertKind::Caution => Self::Caution,
        }
    }
}

impl From<TaskCheckbox> for FfiMarkdownTaskCheckbox {
    fn from(task: TaskCheckbox) -> Self {
        Self {
            checked: task.checked,
            marker_span: task.marker_span.into(),
        }
    }
}

impl From<&Frontmatter> for FfiMarkdownFrontmatter {
    fn from(fm: &Frontmatter) -> Self {
        Self {
            span: fm.span.into(),
            yaml: fm.yaml.clone(),
        }
    }
}

impl From<RichRunKind> for FfiRichMarkdownRunKind {
    fn from(kind: RichRunKind) -> Self {
        match kind {
            RichRunKind::Text => Self::Text,
            RichRunKind::Code => Self::Code,
            RichRunKind::SoftBreak => Self::SoftBreak,
            RichRunKind::HardBreak => Self::HardBreak,
            RichRunKind::Image => Self::Image,
            RichRunKind::InlineMath => Self::InlineMath,
            RichRunKind::DisplayMath => Self::DisplayMath,
        }
    }
}

impl From<&RichInlineRun> for FfiRichMarkdownInlineRun {
    fn from(run: &RichInlineRun) -> Self {
        Self {
            kind: run.kind.into(),
            style: run.style,
            link_index: run.link,
            image_index: run.image,
            math_index: run.math,
            display: run.display.into(),
            source: run.source.into(),
        }
    }
}

impl From<&MathRange> for FfiRichMarkdownMathRange {
    fn from(m: &MathRange) -> Self {
        Self {
            display_mode: m.display_mode,
            tex: m.tex.clone(),
            display: m.display.into(),
            source: m.source.into(),
        }
    }
}

pub(crate) fn convert_rich_inline_text(rich: &RichInlineText) -> FfiRichMarkdownText {
    FfiRichMarkdownText {
        text: rich.text.clone(),
        runs: rich
            .runs
            .iter()
            .map(FfiRichMarkdownInlineRun::from)
            .collect(),
        links: rich.links.iter().map(FfiMarkdownLink::from).collect(),
        math_ranges: rich
            .math_ranges
            .iter()
            .map(FfiRichMarkdownMathRange::from)
            .collect(),
    }
}

fn convert_rich_table_cell(cell: &RichTableCell) -> FfiRichMarkdownTableCell {
    FfiRichMarkdownTableCell {
        span: cell.span.into(),
        text: convert_rich_inline_text(&cell.text),
    }
}

fn convert_rich_node_kind(kind: &RichNodeKind) -> FfiRichMarkdownNodeKind {
    match kind {
        RichNodeKind::Paragraph { text } => FfiRichMarkdownNodeKind::Paragraph {
            text: convert_rich_inline_text(text),
        },
        RichNodeKind::Heading {
            level,
            setext,
            text,
        } => FfiRichMarkdownNodeKind::Heading {
            level: *level,
            setext: *setext,
            text: convert_rich_inline_text(text),
        },
        RichNodeKind::CodeBlock {
            fenced,
            fence_closed,
            info,
            language,
            code,
        } => FfiRichMarkdownNodeKind::CodeBlock {
            fenced: *fenced,
            fence_closed: *fence_closed,
            info: info.clone(),
            language: language.clone(),
            code: code.clone(),
        },
        RichNodeKind::BlockQuote { alert } => FfiRichMarkdownNodeKind::BlockQuote {
            alert: alert.map(Into::into),
        },
        RichNodeKind::List {
            ordered,
            start,
            tight,
            marker,
        } => FfiRichMarkdownNodeKind::ListBlock {
            ordered: *ordered,
            start: *start,
            tight: *tight,
            marker: marker.clone(),
        },
        RichNodeKind::ListItem { task } => FfiRichMarkdownNodeKind::ListItem {
            task: task.map(Into::into),
        },
        RichNodeKind::Table {
            alignments,
            header,
            rows,
        } => FfiRichMarkdownNodeKind::Table {
            alignments: alignments.iter().copied().map(Into::into).collect(),
            header: header.iter().map(convert_rich_table_cell).collect(),
            rows: rows
                .iter()
                .map(|row| FfiRichMarkdownTableRow {
                    cells: row.iter().map(convert_rich_table_cell).collect(),
                })
                .collect(),
        },
        RichNodeKind::ThematicBreak => FfiRichMarkdownNodeKind::ThematicBreak,
        RichNodeKind::MathBlock { tex, raw, closed } => FfiRichMarkdownNodeKind::MathBlock {
            tex: tex.clone(),
            raw: raw.clone(),
            closed: *closed,
        },
        RichNodeKind::Details {
            summary,
            summary_text,
            open,
            closed,
        } => FfiRichMarkdownNodeKind::Details {
            summary: summary.clone(),
            summary_text: summary_text.as_ref().map(convert_rich_inline_text),
            open: *open,
            closed: *closed,
        },
    }
}

fn convert_rich_block_node(node: &RichBlockNode) -> FfiRichMarkdownBlockNode {
    FfiRichMarkdownBlockNode {
        parent: node.parent,
        depth: node.depth,
        span: node.span.into(),
        kind: convert_rich_node_kind(&node.kind),
    }
}

fn convert_rich_block(block: &RichBlock) -> FfiRichMarkdownBlock {
    FfiRichMarkdownBlock {
        id: block.id,
        span: block.span.into(),
        nodes: block.nodes.iter().map(convert_rich_block_node).collect(),
    }
}

pub(crate) fn convert_rich_document(doc: &RichDocument) -> FfiRichMarkdownDocument {
    FfiRichMarkdownDocument {
        frontmatter: doc.frontmatter.as_ref().map(FfiMarkdownFrontmatter::from),
        blocks: doc.blocks.iter().map(convert_rich_block).collect(),
    }
}
