//! GOAT 2 incremental Markdown parser for native chat feeds (PRD Part 12, P12-14).
//!
//! A streamed assistant message becomes a list of top-level [Block]s, one feed cell each, with stable
//! ids. [MarkdownStream::push] parses each complete line exactly once; [MarkdownStream::drain] renders
//! only the open tail and returns revisioned [BlockPatch]es (`InsertBlock`, `UpdateTailBlock`,
//! `CloseBlock`, `RemoveTailBlock`, `ResetBlocks`). A closed block never changes and is never named by a
//! later patch.
//!
//! Every span carries UTF-8 bytes and UTF-16 code units ([Span]); leaf text is a flat [RichText] (display
//! string + contiguous styled runs + link table), ready for `NSAttributedString` and
//! `SpannableStringBuilder`. Links carry a [LinkTarget]: web, email, GOAT thread / citation / context,
//! local file with line range, or blocked (`javascript:`, `data:`, `vbscript:`, unknown schemes).
//!
//! Supported: paragraphs, ATX and setext headings, fenced code (info, language, unclosed fences),
//! indented code, block quotes, bullet and ordered lists (nested, tight/loose, GFM task items), GFM
//! tables, thematic breaks; inline code, emphasis, strong, `~~strike~~`, links, images, autolinks, GFM
//! extended autolinks, hard and soft breaks, escapes and entities.
//!
//! Deliberately not supported, so that no later line can change a settled block: link reference
//! definitions and footnotes (`[a][b]` stays text) and HTML blocks / inline HTML (shown as text).
//!
//! No I/O, clocks, threads or dependencies; plain owned data with fixed-width integers, ready for a
//! UniFFI wrapper (P12-8).

#![forbid(unsafe_code)]

mod block;
mod codex_directives;
mod details;
mod entities;
mod frontmatter;
mod html;
mod inline;
mod insights;
pub mod links;
mod math;
mod model;
mod render;
mod rich;
mod span;
mod stream;
mod table;

pub use block::MAX_NESTING;
pub use codex_directives::{
    CodexArtifactTemplate, CodexArtifactTemplateGalleryKind, CodexArtifactTemplateKind,
    CodexDirective, CodexDirectiveKind, CodexFileCitation, CodexMarkdownSegment,
    find_codex_directives, render_codex_directives_for_copy,
    render_codex_inline_directives_as_markdown, split_codex_artifact_template_markdown,
};
pub use details::MAX_DETAILS_NESTING;
pub use entities::decode_html_entity;
pub use frontmatter::{Frontmatter, find_frontmatter, mask_frontmatter, toggle_task_checkbox};
pub use insights::{
    AssistantInsights, InsightLine, markdown_with_assistant_insights, rewrite_assistant_insights,
};
pub use links::{BlockedReason, LinkTarget, classify_link};
pub use math::MathRange;
pub use model::{
    Alignment, Block, BlockNode, InlineRun, Link, LinkKind, NodeKind, RichText, RunKind,
    STYLE_CODE, STYLE_EMPHASIS, STYLE_STRIKETHROUGH, STYLE_STRONG, TableCell,
};
pub use rich::{
    GithubAlertKind, RichBlock, RichBlockNode, RichDocument, RichInlineRun, RichInlineText,
    RichNodeKind, RichParseOptions, RichRunKind, RichTableCell, TaskCheckbox, parse_rich,
    parse_rich_with_options,
};
pub use span::Span;
pub use stream::{BlockPatch, MarkdownStream, ParseStats, PatchBatch, apply_patches, parse};
pub use table::{MAX_TABLE_CELLS, MAX_TABLE_COLUMNS, MAX_TABLE_ROWS};
