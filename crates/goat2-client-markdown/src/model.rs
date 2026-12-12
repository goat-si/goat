//! The parsed document: flat, owned records with fixed-width integers (UniFFI-ready, no recursion).

use crate::links::LinkTarget;
use crate::span::Span;

/// Bold (`**a**`, `__a__`).
pub const STYLE_STRONG: u8 = 1;
/// Italic (`*a*`, `_a_`).
pub const STYLE_EMPHASIS: u8 = 2;
/// Strikethrough (`~a~`, `~~a~~`).
pub const STYLE_STRIKETHROUGH: u8 = 4;
/// Inline code (`` `a` ``).
pub const STYLE_CODE: u8 = 8;

/// A top-level block: one feed cell. `id` is stable for the block's life; `rev` bumps on every patch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    pub id: u64,
    pub rev: u64,
    /// Settled: no later text can change it, and no later patch names it.
    pub closed: bool,
    /// Source span, from the block's first marker to the end of its last content line.
    pub span: Span,
    /// The block and everything nested in it, in pre-order; `nodes[0]` is the block itself.
    pub nodes: Vec<BlockNode>,
}

impl Block {
    /// The content of the block, ignoring identity (`id`, `rev`) and settledness.
    pub fn same_content(&self, other: &Block) -> bool {
        self.span == other.span && self.nodes == other.nodes
    }
}

/// One node of a block's tree, flattened in pre-order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockNode {
    /// Index of the parent in `Block::nodes`; `None` for the top-level node.
    pub parent: Option<u32>,
    /// 0 for the top-level node.
    pub depth: u32,
    pub span: Span,
    pub kind: NodeKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NodeKind {
    Paragraph {
        text: RichText,
    },
    Heading {
        /// 1..=6.
        level: u8,
        /// Underlined (`===` / `---`) rather than `#`-prefixed.
        setext: bool,
        text: RichText,
    },
    CodeBlock {
        fenced: bool,
        /// False while a fence is still streaming, or when the text ended inside it.
        fence_closed: bool,
        /// The whole info string after the opening fence.
        info: String,
        /// The first word of `info`.
        language: Option<String>,
        /// The code, lines joined with `\n`, without a final line break.
        code: String,
    },
    BlockQuote,
    List {
        ordered: bool,
        /// The first number of an ordered list (1 for bullet lists).
        start: u64,
        /// Tight lists render items without paragraph spacing.
        tight: bool,
        /// `-`, `*` or `+` for bullet lists; `.` or `)` for ordered lists.
        marker: String,
    },
    ListItem {
        /// GFM task item: `Some(checked)` for `[ ]` / `[x]`.
        task: Option<bool>,
    },
    Table {
        alignments: Vec<Alignment>,
        header: Vec<TableCell>,
        /// At most `header.len()` cells per row; a shorter row's missing cells are empty (not padded,
        /// so a wide header over many short rows costs no memory).
        rows: Vec<Vec<TableCell>>,
    },
    ThematicBreak,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Alignment {
    None,
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableCell {
    pub span: Span,
    pub text: RichText,
}

/// Display text with contiguous styled runs, ready for `NSAttributedString` / `SpannableStringBuilder`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RichText {
    /// What to show: Markdown syntax removed, escapes and entities decoded, soft and hard breaks as `\n`.
    pub text: String,
    /// Cover `text` from start to end without gaps, in order.
    pub runs: Vec<InlineRun>,
    pub links: Vec<Link>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlineRun {
    pub kind: RunKind,
    /// `STYLE_*` bits.
    pub style: u8,
    /// Index into `RichText::links` of the link the run belongs to.
    pub link: Option<u32>,
    /// Index into `RichText::links` of the image (`RunKind::Image` runs).
    pub image: Option<u32>,
    /// Range in `RichText::text`.
    pub display: Span,
    /// Range in the Markdown source.
    pub source: Span,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RunKind {
    Text,
    Code,
    /// A line break inside a paragraph (shown as `\n`, like web's remark-breaks).
    SoftBreak,
    /// Two trailing spaces or a trailing backslash (shown as `\n`).
    HardBreak,
    /// An image; the run's text is its alt text.
    Image,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub kind: LinkKind,
    /// The destination after escapes and entities are decoded (`http://` added to `www.` autolinks).
    pub href: String,
    pub title: Option<String>,
    /// What the link opens, or why it must not open.
    pub target: LinkTarget,
    /// Range of the link text in `RichText::text`.
    pub display: Span,
    /// Range of the whole link syntax in the Markdown source.
    pub source: Span,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LinkKind {
    /// `[text](href)`.
    Inline,
    /// `<https://a.b>`, `https://a.b`, `www.a.b`, `goat-thread://v1/<id>`.
    Autolink,
    /// `![alt](src)`.
    Image,
}
