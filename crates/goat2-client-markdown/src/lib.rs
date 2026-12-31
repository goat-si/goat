//! Incremental Markdown for native chat feeds. [MarkdownStream] emits patches for the open tail.
//! Closed blocks keep their IDs and contents. Reference links and footnotes stay literal
//! because a later definition could change an earlier block. Raw HTML also renders as text.
//! Each [Span] tracks UTF-8 byte offsets and UTF-16 code units.

#![forbid(unsafe_code)]

mod block;
mod codex_directives;
mod details;
mod entities;
mod extract;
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
pub use extract::{
    DetailsFold, DetailsPart, ImageMatch, find_images, parse_inline_text, split_details_parts,
};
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
