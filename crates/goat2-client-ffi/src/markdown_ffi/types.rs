//! Flat UniFFI records, enums, and errors for `markdown_ffi`.
//!
//! Every record is flat, owned, and fixed-width (no recursive enums), ready for Swift 6,
//! Kotlin/JNA, and WASM consumers. Conversions live in `convert.rs`.

/// Bold (`**a**`, `__a__`).
pub const FFI_STYLE_STRONG: u8 = goat2_client_markdown::STYLE_STRONG;
/// Italic (`*a*`, `_a_`).
pub const FFI_STYLE_EMPHASIS: u8 = goat2_client_markdown::STYLE_EMPHASIS;
/// Strikethrough (`~~a~~`).
pub const FFI_STYLE_STRIKETHROUGH: u8 = goat2_client_markdown::STYLE_STRIKETHROUGH;
/// Inline code (`` `a` ``).
pub const FFI_STYLE_CODE: u8 = goat2_client_markdown::STYLE_CODE;

/// Maximum Markdown source size accepted per session or one-shot parse (4 MiB).
pub const MAX_MARKDOWN_DOCUMENT_BYTES: u64 = 4 * 1024 * 1024;

/// Errors returned across the Markdown FFI boundary. Never panics.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiMarkdownError {
    /// Caller supplied a stale or out-of-order `base` revision to `append_delta` or `finish`.
    #[error("markdown revision mismatch: expected {expected}, got {got}")]
    RevisionMismatch { expected: u64, got: u64 },
    /// Revision counter reached `u64::MAX`.
    #[error("markdown revision counter overflowed")]
    RevisionOverflow,
    /// Input exceeded the configured maximum document byte cap.
    #[error("markdown input of {bytes} bytes exceeds limit of {max}")]
    InputTooLarge { bytes: u64, max: u64 },
    /// Invalid configuration parameter (e.g., `max_bytes == 0` or above hard limit).
    #[error("invalid markdown configuration: {reason}")]
    InvalidConfig { reason: String },
    /// Internal lock poisoned by a prior panic; rebuild the session and reset from full text.
    #[error("markdown session lock poisoned; rebuild and reset")]
    Poisoned,
    /// Unexpected panic caught at the FFI boundary.
    #[error("internal markdown error")]
    Internal,
}

/// Half-open UTF-8 byte and UTF-16 code-unit range (`NSRange` / Android `Spannable`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, uniffi::Record)]
pub struct FfiMarkdownSpan {
    pub byte_start: u64,
    pub byte_end: u64,
    pub utf16_start: u64,
    pub utf16_end: u64,
}

/// Why a link or image source was blocked by the strict security gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum FfiMarkdownBlockedReason {
    /// `javascript:`, `vbscript:`, `data:`, `file:`, or control-character obfuscation.
    DangerousScheme,
    /// Any other disallowed or unsupported scheme (or non-web target for an image source).
    UnsupportedScheme,
    /// Empty after trimming whitespace.
    Empty,
}

/// Classified destination of a Markdown link or image source after passing the security gate.
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum FfiMarkdownLinkTarget {
    Web {
        url: String,
    },
    Email {
        address: String,
    },
    Thread {
        thread_id: String,
    },
    Citation {
        href: String,
    },
    Context {
        href: String,
    },
    File {
        path: String,
        line: Option<u32>,
        column: Option<u32>,
        end_line: Option<u32>,
        network: bool,
    },
    Anchor {
        fragment: String,
    },
    Relative {
        href: String,
    },
    Blocked {
        reason: FfiMarkdownBlockedReason,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum FfiMarkdownAlignment {
    None,
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum FfiMarkdownRunKind {
    Text,
    Code,
    SoftBreak,
    HardBreak,
    Image,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum FfiMarkdownLinkKind {
    Inline,
    Autolink,
    Image,
}

/// One contiguous styled span in [`FfiMarkdownRichText::text`].
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiMarkdownInlineRun {
    pub kind: FfiMarkdownRunKind,
    /// Bitmask of `FFI_STYLE_*` flags.
    pub style: u8,
    pub link_index: Option<u32>,
    pub image_index: Option<u32>,
    pub display: FfiMarkdownSpan,
    pub source: FfiMarkdownSpan,
}

/// One link or image entry referenced by [`FfiMarkdownInlineRun`].
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiMarkdownLink {
    pub kind: FfiMarkdownLinkKind,
    pub href: String,
    pub title: Option<String>,
    pub target: FfiMarkdownLinkTarget,
    pub display: FfiMarkdownSpan,
    pub source: FfiMarkdownSpan,
}

/// A LaTeX math range located inside [`FfiMarkdownRichText::text`].
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiMarkdownMathRange {
    /// `true` for `$$...$$` or `\[...\]`, `false` for inline `$...$` or `\(...\)`.
    pub display_mode: bool,
    /// Inner LaTeX source with outer delimiters stripped.
    pub tex: String,
    /// Range of the full delimited expression in [`FfiMarkdownRichText::text`].
    pub display: FfiMarkdownSpan,
}

/// Flattened display text with styled runs, strictly classified links/images, and LaTeX math ranges.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct FfiMarkdownRichText {
    pub text: String,
    pub runs: Vec<FfiMarkdownInlineRun>,
    pub links: Vec<FfiMarkdownLink>,
    pub math_ranges: Vec<FfiMarkdownMathRange>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiMarkdownTableCell {
    pub span: FfiMarkdownSpan,
    pub text: FfiMarkdownRichText,
}

/// Flat row wrapper so UniFFI never nests `Vec<Vec<...>>` ambiguously across languages.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiMarkdownTableRow {
    pub cells: Vec<FfiMarkdownTableCell>,
}

/// Kind of a flattened AST node inside a top-level [`FfiMarkdownBlock`].
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiMarkdownNodeKind {
    Paragraph {
        text: FfiMarkdownRichText,
    },
    Heading {
        level: u8,
        setext: bool,
        text: FfiMarkdownRichText,
    },
    CodeBlock {
        fenced: bool,
        fence_closed: bool,
        info: String,
        language: Option<String>,
        code: String,
    },
    BlockQuote,
    /// Named `ListBlock` (rather than `List`) so UniFFI Kotlin generation never shadows
    /// `kotlin.collections.List<T>` inside sibling variants such as `Table`.
    ListBlock {
        ordered: bool,
        start: u64,
        tight: bool,
        marker: String,
    },
    ListItem {
        task: Option<bool>,
    },
    Table {
        alignments: Vec<FfiMarkdownAlignment>,
        header: Vec<FfiMarkdownTableCell>,
        rows: Vec<FfiMarkdownTableRow>,
    },
    ThematicBreak,
}

/// One node in a top-level block's flat pre-order tree.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiMarkdownBlockNode {
    pub parent: Option<u32>,
    pub depth: u32,
    pub span: FfiMarkdownSpan,
    pub kind: FfiMarkdownNodeKind,
}

/// One top-level Markdown block (one native feed cell) with stable `id` and monotonic `rev`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiMarkdownBlock {
    pub id: u64,
    pub rev: u64,
    /// `true` once committed/settled: never mutated or re-rendered by later deltas.
    pub closed: bool,
    pub span: FfiMarkdownSpan,
    pub nodes: Vec<FfiMarkdownBlockNode>,
}

/// One incremental patch emitted by `StreamingMarkdownSession`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiMarkdownBlockPatch {
    InsertBlock { index: u32, block: FfiMarkdownBlock },
    UpdateTailBlock { index: u32, block: FfiMarkdownBlock },
    CloseBlock { index: u32, block: FfiMarkdownBlock },
    RemoveTailBlock { index: u32, id: u64 },
    ResetBlocks { blocks: Vec<FfiMarkdownBlock> },
}

/// Work counters proving committed blocks are rendered once and never reparsed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Record)]
pub struct FfiMarkdownParseStats {
    pub bytes_fed: u64,
    pub lines_fed: u64,
    pub closed_renders: u64,
    pub tail_renders: u64,
    pub tail_bytes: u64,
    pub resets: u64,
}

/// Result of one-shot `parse_markdown`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiMarkdownDocument {
    pub blocks: Vec<FfiMarkdownBlock>,
}

/// Full snapshot returned by `StreamingMarkdownSession::snapshot` and `reset`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiMarkdownSnapshot {
    pub revision: u64,
    pub finished: bool,
    /// Immutable settled blocks.
    pub committed_blocks: Vec<FfiMarkdownBlock>,
    /// Active open tail block(s) still receiving streamed tokens (empty when `finished`).
    pub tail_blocks: Vec<FfiMarkdownBlock>,
    pub stats: FfiMarkdownParseStats,
}

/// Incremental delta result returned by `StreamingMarkdownSession::append_delta` and `finish`.
///
/// Only newly committed blocks and the active tail cross the FFI boundary, so 120Hz native feeds
/// never re-serialize or re-render already committed prefix blocks.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiMarkdownDeltaResult {
    pub revision: u64,
    pub finished: bool,
    pub did_reset: bool,
    /// Total count of committed immutable blocks after applying this delta.
    pub committed_count: u64,
    /// Blocks that transitioned to committed in this delta (or all committed blocks on reset).
    pub newly_committed: Vec<FfiMarkdownBlock>,
    /// Active open tail block(s) after this delta.
    pub tail_blocks: Vec<FfiMarkdownBlock>,
    /// Ordered patches to apply directly to a native feed's block array.
    pub patches: Vec<FfiMarkdownBlockPatch>,
    pub stats: FfiMarkdownParseStats,
}

/// GitHub Alert callout kind (`> [!NOTE]`, `> [!TIP]`, `> [!IMPORTANT]`, `> [!WARNING]`, `> [!CAUTION]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum FfiMarkdownGithubAlertKind {
    Note,
    Tip,
    Important,
    Warning,
    Caution,
}

/// GFM task list checkbox with its exact source byte and UTF-16 span (`[ ]` / `[x]` / `[X]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Record)]
pub struct FfiMarkdownTaskCheckbox {
    pub checked: bool,
    pub marker_span: FfiMarkdownSpan,
}

/// Leading YAML frontmatter metadata (`--- ... ---` / `--- ... ...`) masked from body blocks.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiMarkdownFrontmatter {
    pub span: FfiMarkdownSpan,
    pub yaml: String,
}

/// Inline run kind for the unified rich Markdown AST (includes dedicated inline & display math runs).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum FfiRichMarkdownRunKind {
    Text,
    Code,
    SoftBreak,
    HardBreak,
    Image,
    InlineMath,
    DisplayMath,
}

/// One contiguous inline run inside [`FfiRichMarkdownText`].
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiRichMarkdownInlineRun {
    pub kind: FfiRichMarkdownRunKind,
    /// Bitmask of `FFI_STYLE_*` flags.
    pub style: u8,
    pub link_index: Option<u32>,
    pub image_index: Option<u32>,
    pub math_index: Option<u32>,
    pub display: FfiMarkdownSpan,
    pub source: FfiMarkdownSpan,
}

/// Inline or display LaTeX math range with exact display and source spans.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiRichMarkdownMathRange {
    pub display_mode: bool,
    pub tex: String,
    pub display: FfiMarkdownSpan,
    pub source: FfiMarkdownSpan,
}

/// Flattened display text with styled runs, strictly classified links, and currency-safe math ranges.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct FfiRichMarkdownText {
    pub text: String,
    pub runs: Vec<FfiRichMarkdownInlineRun>,
    pub links: Vec<FfiMarkdownLink>,
    pub math_ranges: Vec<FfiRichMarkdownMathRange>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiRichMarkdownTableCell {
    pub span: FfiMarkdownSpan,
    pub text: FfiRichMarkdownText,
}

/// Flat row wrapper so UniFFI never nests `Vec<Vec<...>>` ambiguously across Swift and Kotlin.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiRichMarkdownTableRow {
    pub cells: Vec<FfiRichMarkdownTableCell>,
}

/// Rich Markdown block/container AST node kind shared by Swift and Kotlin renderers.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiRichMarkdownNodeKind {
    Paragraph {
        text: FfiRichMarkdownText,
    },
    Heading {
        level: u8,
        setext: bool,
        text: FfiRichMarkdownText,
    },
    CodeBlock {
        fenced: bool,
        fence_closed: bool,
        info: String,
        language: Option<String>,
        code: String,
    },
    BlockQuote {
        alert: Option<FfiMarkdownGithubAlertKind>,
    },
    /// Named `ListBlock` (rather than `List`) so UniFFI Kotlin generation never shadows
    /// `kotlin.collections.List<T>` inside sibling variants such as `Table`.
    ListBlock {
        ordered: bool,
        start: u64,
        tight: bool,
        marker: String,
    },
    ListItem {
        task: Option<FfiMarkdownTaskCheckbox>,
    },
    Table {
        alignments: Vec<FfiMarkdownAlignment>,
        header: Vec<FfiRichMarkdownTableCell>,
        rows: Vec<FfiRichMarkdownTableRow>,
    },
    ThematicBreak,
    MathBlock {
        tex: String,
        raw: String,
        closed: bool,
    },
    Details {
        summary: Option<String>,
        summary_text: Option<FfiRichMarkdownText>,
        open: bool,
        closed: bool,
    },
}

/// One node in a rich block's flat pre-order tree.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiRichMarkdownBlockNode {
    pub parent: Option<u32>,
    pub depth: u32,
    pub span: FfiMarkdownSpan,
    pub kind: FfiRichMarkdownNodeKind,
}

/// One top-level rich Markdown block with stable `id` and flat pre-order `nodes`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiRichMarkdownBlock {
    pub id: u64,
    pub span: FfiMarkdownSpan,
    pub nodes: Vec<FfiRichMarkdownBlockNode>,
}

/// Feature toggles for [`super::session::parse_rich_markdown_with_options`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiRichMarkdownOptions {
    pub mask_frontmatter: bool,
    pub enable_details: bool,
    pub enable_math: bool,
    pub enable_github_alerts: bool,
}

impl Default for FfiRichMarkdownOptions {
    fn default() -> Self {
        Self {
            mask_frontmatter: true,
            enable_details: true,
            enable_math: true,
            enable_github_alerts: true,
        }
    }
}

/// Unified rich Markdown document returned across UniFFI to both Swift and Kotlin.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct FfiRichMarkdownDocument {
    pub frontmatter: Option<FfiMarkdownFrontmatter>,
    pub blocks: Vec<FfiRichMarkdownBlock>,
}
