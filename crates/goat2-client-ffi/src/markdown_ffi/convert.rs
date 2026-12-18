//! Conversions from `goat2-client-markdown` core records into flat UniFFI records, applying
//! the strict security gate and LaTeX math range extraction.

use goat2_client_markdown::{
    Alignment, Block, BlockNode, BlockPatch, BlockedReason, InlineRun, Link, LinkKind, LinkTarget,
    NodeKind, ParseStats, RichText, RunKind, Span, TableCell,
};

use super::math::extract_math_ranges;
use super::security::{classify_image_source_strict, classify_link_strict};
use super::types::{
    FfiMarkdownAlignment, FfiMarkdownBlock, FfiMarkdownBlockNode, FfiMarkdownBlockPatch,
    FfiMarkdownBlockedReason, FfiMarkdownInlineRun, FfiMarkdownLink, FfiMarkdownLinkKind,
    FfiMarkdownLinkTarget, FfiMarkdownNodeKind, FfiMarkdownParseStats, FfiMarkdownRichText,
    FfiMarkdownRunKind, FfiMarkdownSpan, FfiMarkdownTableCell, FfiMarkdownTableRow,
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

impl From<&RichText> for FfiMarkdownRichText {
    fn from(rich: &RichText) -> Self {
        Self {
            text: rich.text.clone(),
            runs: rich.runs.iter().map(FfiMarkdownInlineRun::from).collect(),
            links: rich.links.iter().map(FfiMarkdownLink::from).collect(),
            math_ranges: extract_math_ranges(rich),
        }
    }
}

impl From<&TableCell> for FfiMarkdownTableCell {
    fn from(cell: &TableCell) -> Self {
        Self {
            span: cell.span.into(),
            text: FfiMarkdownRichText::from(&cell.text),
        }
    }
}

impl From<&NodeKind> for FfiMarkdownNodeKind {
    fn from(kind: &NodeKind) -> Self {
        match kind {
            NodeKind::Paragraph { text } => Self::Paragraph {
                text: FfiMarkdownRichText::from(text),
            },
            NodeKind::Heading {
                level,
                setext,
                text,
            } => Self::Heading {
                level: *level,
                setext: *setext,
                text: FfiMarkdownRichText::from(text),
            },
            NodeKind::CodeBlock {
                fenced,
                fence_closed,
                info,
                language,
                code,
            } => Self::CodeBlock {
                fenced: *fenced,
                fence_closed: *fence_closed,
                info: info.clone(),
                language: language.clone(),
                code: code.clone(),
            },
            NodeKind::BlockQuote => Self::BlockQuote,
            NodeKind::List {
                ordered,
                start,
                tight,
                marker,
            } => Self::List {
                ordered: *ordered,
                start: *start,
                tight: *tight,
                marker: marker.clone(),
            },
            NodeKind::ListItem { task } => Self::ListItem { task: *task },
            NodeKind::Table {
                alignments,
                header,
                rows,
            } => Self::Table {
                alignments: alignments.iter().copied().map(Into::into).collect(),
                header: header.iter().map(FfiMarkdownTableCell::from).collect(),
                rows: rows
                    .iter()
                    .map(|row| FfiMarkdownTableRow {
                        cells: row.iter().map(FfiMarkdownTableCell::from).collect(),
                    })
                    .collect(),
            },
            NodeKind::ThematicBreak => Self::ThematicBreak,
        }
    }
}

impl From<&BlockNode> for FfiMarkdownBlockNode {
    fn from(node: &BlockNode) -> Self {
        Self {
            parent: node.parent,
            depth: node.depth,
            span: node.span.into(),
            kind: FfiMarkdownNodeKind::from(&node.kind),
        }
    }
}

impl From<&Block> for FfiMarkdownBlock {
    fn from(block: &Block) -> Self {
        Self {
            id: block.id,
            rev: block.rev,
            closed: block.closed,
            span: block.span.into(),
            nodes: block.nodes.iter().map(FfiMarkdownBlockNode::from).collect(),
        }
    }
}

impl From<&BlockPatch> for FfiMarkdownBlockPatch {
    fn from(patch: &BlockPatch) -> Self {
        match patch {
            BlockPatch::InsertBlock { index, block } => Self::InsertBlock {
                index: *index,
                block: FfiMarkdownBlock::from(block),
            },
            BlockPatch::UpdateTailBlock { index, block } => Self::UpdateTailBlock {
                index: *index,
                block: FfiMarkdownBlock::from(block),
            },
            BlockPatch::CloseBlock { index, block } => Self::CloseBlock {
                index: *index,
                block: FfiMarkdownBlock::from(block),
            },
            BlockPatch::RemoveTailBlock { index, id } => Self::RemoveTailBlock {
                index: *index,
                id: *id,
            },
            BlockPatch::ResetBlocks { blocks } => Self::ResetBlocks {
                blocks: blocks.iter().map(FfiMarkdownBlock::from).collect(),
            },
        }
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
