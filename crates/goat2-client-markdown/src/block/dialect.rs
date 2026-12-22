//! The block starts that only the source-rewriting passes know, and micromark's rules around them.

use super::{BlockParser, CODE_INDENT, Kind, MAX_NESTING, Seg};
use crate::codex_directives::is_artifact_directive_line;
use crate::html::HtmlBlock;
use crate::inline::source::is_only_definitions;

/// Which block starts a parser knows. The feed shows raw HTML as text and does not resolve link reference
/// definitions; the source-rewriting passes must see the blocks their TypeScript originals see.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Dialect {
    /// The feed: GFM tables, no HTML blocks.
    Feed,
    /// remark-parse with remark-gfm: GFM tables, HTML blocks and footnote definitions.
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
        self.dialect == Dialect::Feed
            || !is_only_definitions(&self.nodes[container], src, self.dialect)
    }

    /// False for a table header indented like code, which micromark leaves in the paragraph.
    pub(super) fn can_be_header(&self, line: &[u8]) -> bool {
        let indent = line.iter().take_while(|&&b| b == b' ').count();
        self.dialect == Dialect::Feed || (indent < CODE_INDENT && line.get(indent) != Some(&b'\t'))
    }

    /// A footnote goes on through blank lines and lines indented by four columns.
    pub(super) fn continue_footnote(&mut self, ln: &[u8]) -> u8 {
        if self.blank {
            self.advance_next_nonspace();
        } else if self.indented {
            self.advance_offset(ln, CODE_INDENT, true);
        } else {
            return 1;
        }
        0
    }

    /// Opens the HTML block, artifact directive or footnote at the line's first non-blank character. The result
    /// is that of [Self::try_starts].
    pub(super) fn start_source_block(&mut self, src: &str, ln: &[u8], container: usize) -> u8 {
        let nns = self.next_nonspace.min(ln.len());
        let rest = &ln[nns..];
        match rest.first() {
            Some(b'<') => {
                let lazy =
                    !self.all_closed && !self.blank && self.nodes[self.tip].kind == Kind::Paragraph;
                let interrupts = lazy || self.nodes[container].kind == Kind::Paragraph;
                let mut html = HtmlBlock::start(rest, interrupts);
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
                    return 0;
                }
                let block = self.add_child(Kind::HtmlBlock, nns, ln);
                self.nodes[block].html = html;
                2
            }
            Some(b':') if self.dialect == Dialect::Codex => {
                let line = Seg {
                    start: self.line_start + nns,
                    end: self.line_start + ln.len(),
                    pad: 0,
                };
                if !is_artifact_directive_line(&src[line.start..line.end]) {
                    return 0;
                }
                self.close_unmatched_blocks();
                let block = self.add_child(Kind::ArtifactDirective, nns, ln);
                self.nodes[block].lines.push(line);
                self.offset = ln.len();
                2
            }
            Some(b'[')
                if self.dialect == Dialect::Gfm && self.nodes[container].depth < MAX_NESTING =>
            {
                let Some(marker) = footnote_marker(rest) else {
                    return 0;
                };
                self.close_unmatched_blocks();
                self.add_child(Kind::Footnote, nns, ln);
                self.advance_next_nonspace();
                self.advance_offset(ln, marker, false);
                // Blanks after the marker make no indented code.
                self.find_next_nonspace(ln);
                self.advance_next_nonspace();
                1
            }
            _ => 0,
        }
    }
}

/// Length of the `[^label]:` that starts `rest`. The label holds no blank and no unescaped bracket.
fn footnote_marker(rest: &[u8]) -> Option<usize> {
    if !rest.starts_with(b"[^") {
        return None;
    }
    let mut i = 2;
    let mut size = 0;
    loop {
        // UTF-16 code units, as micromark counts.
        let byte = *rest.get(i)?;
        size += usize::from(byte & 0xC0 != 0x80) + usize::from(byte >= 0xF0);
        match rest[i] {
            b' ' | b'\t' | b'[' => return None,
            _ if size > 1000 => return None,
            b']' => break,
            b'\\' if matches!(rest.get(i + 1), Some(b'[' | b'\\' | b']')) => {
                size += 1;
                i += 1;
            }
            _ => {}
        }
        i += 1;
    }
    (i > 2 && rest.get(i + 1) == Some(&b':')).then_some(i + 2)
}
