//! The block starts that only the source-rewriting passes know, and micromark's rules around them.

use super::{BlockParser, Kind, Seg};
use crate::codex_directives::is_artifact_directive_line;
use crate::html::HtmlBlock;
use crate::inline::source::is_only_definitions;

/// Which block starts a parser knows. The feed shows raw HTML as text and does not resolve link reference
/// definitions; the source-rewriting passes must see the blocks their TypeScript originals see.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Dialect {
    /// The feed: GFM tables, no HTML blocks.
    Feed,
    /// remark-parse with remark-gfm: GFM tables and HTML blocks.
    Gfm,
    /// remark-parse with remarkCodexDirectives: HTML blocks and `::artifact-template` lines, no tables.
    Codex,
}

impl BlockParser {
    /// Whether the line continues a paragraph or an indented code block unless something starts on it.
    /// `container`: the last block the line matched.
    pub(super) fn line_interrupts(&self, container: usize) -> bool {
        let tip = &self.nodes[self.tip];
        // In micromark, code that closed another container on its only line does not count.
        let closed_another =
            tip.start_line == self.closing_code_line && tip.end_line == tip.start_line;
        self.nodes[container].kind == Kind::Paragraph
            || (tip.kind == Kind::CodeBlock
                && !tip.fenced
                && tip.parent == container
                && !closed_another)
    }

    /// False when the open paragraph `container` has no text for an underline to make a heading of.
    pub(super) fn can_be_heading(&self, src: &str, container: usize) -> bool {
        self.dialect == Dialect::Feed || !is_only_definitions(&self.nodes[container], src)
    }

    /// Opens the HTML block or artifact directive at the line's first non-blank character. False: neither.
    pub(super) fn start_source_block(
        &mut self,
        src: &str,
        ln: &[u8],
        container_kind: Kind,
    ) -> bool {
        let nns = self.next_nonspace.min(ln.len());
        let rest = &ln[nns..];
        match rest.first() {
            Some(b'<') => {
                let lazy =
                    !self.all_closed && !self.blank && self.nodes[self.tip].kind == Kind::Paragraph;
                let mut html = HtmlBlock::start(rest, lazy || container_kind == Kind::Paragraph);
                if html.is_some() {
                    self.close_unmatched_blocks();
                } else if lazy {
                    // Like micromark (and unlike CommonMark), a lone tag on a lazy line ends the paragraph
                    // but stays inside its containers.
                    html = HtmlBlock::start(rest, false);
                    if html.is_some() {
                        self.finalize(self.tip);
                        self.all_closed = true;
                    }
                }
                if html.is_none() {
                    return false;
                }
                let block = self.add_child(Kind::HtmlBlock, nns, ln);
                self.nodes[block].html = html;
                true
            }
            Some(b':') if self.dialect == Dialect::Codex => {
                let line = Seg {
                    start: self.line_start + nns,
                    end: self.line_start + ln.len(),
                    pad: 0,
                };
                if !is_artifact_directive_line(&src[line.start..line.end]) {
                    return false;
                }
                self.close_unmatched_blocks();
                let block = self.add_child(Kind::ArtifactDirective, nns, ln);
                self.nodes[block].lines.push(line);
                self.offset = ln.len();
                true
            }
            _ => false,
        }
    }
}
