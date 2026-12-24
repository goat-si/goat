//! Claude's `★ Insight ───` blocks as block quotes.
//!
//! A port of `packages/shared/src/markdownAssistantInsights.ts` and of the labelled form the phone shows
//! (`apps/mobile/src/lib/markdownAssistantInsights.ts`). Blocks opened inside code, raw HTML, lists or quotes
//! stay as written, and a rule inside code does not close a block. A block that has not ended yet is quoted to
//! the end of the text, so a streaming message keeps its shape.

use crate::block::{Dialect, Kind};
use crate::inline::source::{inline_texts, parse_source, scan};
use crate::span::{Span, Utf16Index};
use std::borrow::Cow;

const LABEL: &str = "★ Insight";

/// One source line in the rewritten text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InsightLine {
    /// The line in the source, with its line ending.
    pub source: Span,
    /// The line in [AssistantInsights::markdown].
    pub rewritten: Span,
    /// Characters added in front of the line (`> `): 0 or 2.
    pub prefix: u32,
    /// The line opens a block: the quote that starts here is an insight.
    pub opens: bool,
}

/// A message whose insight blocks are block quotes, line for line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssistantInsights {
    /// Each opening line is `>` alone; the quote has no label of its own.
    pub markdown: String,
    pub lines: Vec<InsightLine>,
}

impl AssistantInsights {
    /// The source byte offset of a byte offset in [AssistantInsights::markdown], for task checkboxes and
    /// selections. An offset inside an added `> ` maps to the start of its line, and the end of a `>` that
    /// replaced an opening line to the end of that line's text.
    pub fn source_offset(&self, rewritten: u64) -> u64 {
        let after = self
            .lines
            .partition_point(|line| line.rewritten.byte_start <= rewritten);
        let Some(line) = after.checked_sub(1).and_then(|at| self.lines.get(at)) else {
            return rewritten;
        };
        let within = rewritten - line.rewritten.byte_start;
        let kept = line.rewritten.byte_len() == line.source.byte_len() + u64::from(line.prefix);
        if kept {
            let within = within.saturating_sub(line.prefix.into());
            (line.source.byte_start + within).min(line.source.byte_end)
        } else if within == 0 {
            line.source.byte_start
        } else {
            // Only the line ending is left of a marker line.
            line.source.byte_end - line.rewritten.byte_end.saturating_sub(rewritten)
        }
    }
}

/// The parts of a rule line: its indentation (at most three spaces) and whether a backtick wraps it.
/// `label`: the text before the rule.
fn rule_indent(line: &str, label: Option<&str>) -> Option<usize> {
    let text = line.trim_start_matches(' ');
    let indent = line.len() - text.len();
    if indent > 3 {
        return None;
    }
    let unticked = text.strip_prefix('`');
    let mut rest = unticked.unwrap_or(text);
    if let Some(label) = label {
        let after = rest.strip_prefix(label)?;
        rest = after.trim_start_matches([' ', '\t']);
        if rest.len() == after.len() {
            return None;
        }
    }
    let tail = rest.trim_start_matches('─');
    if rest.len() - tail.len() < 3 * '─'.len_utf8() {
        return None;
    }
    let tail = if unticked.is_some() {
        tail.strip_prefix('`')?
    } else {
        tail
    };
    tail.trim_matches([' ', '\t']).is_empty().then_some(indent)
}

/// Rewrites every insight block as a block quote. None when there is none.
pub fn rewrite_assistant_insights(markdown: &str) -> Option<AssistantInsights> {
    if !markdown.contains(LABEL) {
        return None;
    }
    let mut starts = Vec::new();
    let mut at = 0;
    for line in markdown.split_inclusive(['\n', '\r']) {
        // The line feed of a CRLF belongs to the line before it.
        if !(line == "\n" && markdown[..at].ends_with('\r')) {
            starts.push(at);
        }
        at += line.len();
    }
    let protected = Protected::new(markdown, &starts);

    let mut utf16 = Utf16Index::default();
    utf16.extend(markdown);
    let mut lines = Vec::with_capacity(starts.len());
    let mut out = String::with_capacity(markdown.len() + starts.len());
    let mut out_utf16 = 0;
    let mut open = None;
    let mut any = false;
    for (index, &start) in starts.iter().enumerate() {
        let end = starts.get(index + 1).copied().unwrap_or(markdown.len());
        let line = &markdown[start..end];
        let text = line.trim_end_matches(['\n', '\r']);
        let from = out.len();
        let mut prefix = 0;
        let mut opens = false;
        match open {
            None => {
                let opening = if protected.block[index] {
                    None
                } else {
                    rule_indent(text, Some(LABEL))
                };
                if opening.is_some() {
                    open = opening;
                    opens = true;
                    any = true;
                    out.push('>');
                    out.push_str(&line[text.len()..]);
                } else {
                    out.push_str(line);
                }
            }
            Some(indent) if !protected.code[index] && rule_indent(text, None) == Some(indent) => {
                open = None;
                out.push_str(&line[text.len()..]);
            }
            Some(_) => {
                prefix = 2;
                out.push_str("> ");
                out.push_str(line);
            }
        }
        let units = out[from..].encode_utf16().count() as u64;
        lines.push(InsightLine {
            source: utf16.span(start, end),
            rewritten: Span {
                byte_start: from as u64,
                byte_end: out.len() as u64,
                utf16_start: out_utf16,
                utf16_end: out_utf16 + units,
            },
            prefix,
            opens,
        });
        out_utf16 += units;
    }
    any.then_some(AssistantInsights {
        markdown: out,
        lines,
    })
}

/// Insight blocks as block quotes headed by **★ Insight**, for renderers that have no insight callout.
pub fn markdown_with_assistant_insights(markdown: &str) -> Cow<'_, str> {
    let Some(insights) = rewrite_assistant_insights(markdown) else {
        return Cow::Borrowed(markdown);
    };
    let mut out = String::with_capacity(insights.markdown.len() + 32);
    for line in &insights.lines {
        let text = &insights.markdown
            [line.rewritten.byte_start as usize..line.rewritten.byte_end as usize];
        if line.opens {
            out.push_str("> **★ Insight**");
            out.push_str(&text[1..]);
        } else {
            out.push_str(text);
        }
    }
    Cow::Owned(out)
}

/// Which lines start inside a construct that keeps insight markers as text.
struct Protected {
    /// Code, raw HTML, lists and quotes: no block opens there.
    block: Vec<bool>,
    /// Code and raw HTML: no block closes there.
    code: Vec<bool>,
}

impl Protected {
    fn new(markdown: &str, starts: &[usize]) -> Self {
        let parser = parse_source(markdown, Dialect::Gfm);
        // Per line, how many ranges start minus how many end there.
        let mut code = vec![0i64; starts.len() + 1];
        let mut other = vec![0i64; starts.len() + 1];
        let first_line = |byte: usize| starts.partition_point(|&start| start < byte);
        let cover = |ranges: &mut Vec<i64>, from: usize, to: usize| {
            let (from, to) = (first_line(from), first_line(to));
            if from < to {
                ranges[from] += 1;
                ranges[to] -= 1;
            }
        };
        for node in &parser.nodes {
            match node.kind {
                Kind::CodeBlock | Kind::HtmlBlock => cover(&mut code, node.start, node.end),
                Kind::List | Kind::BlockQuote => cover(&mut other, node.start, node.end),
                _ => {}
            }
        }
        let (texts, definitions) = inline_texts(&parser.nodes, markdown, Dialect::Gfm);
        for text in &texts {
            for (from, to) in scan(&text.content.text, text.start, &definitions, &[]).literal {
                let (from, to) = (text.content.map_start(from), text.content.map_end(to));
                cover(&mut code, from, to);
            }
        }
        let covered = |ranges: Vec<i64>| {
            ranges
                .into_iter()
                .scan(0, |depth, change| {
                    *depth += change;
                    Some(*depth > 0)
                })
                .collect::<Vec<_>>()
        };
        let code = covered(code);
        let block = covered(other)
            .into_iter()
            .zip(&code)
            .map(|(other, &code)| other || code)
            .collect();
        Self { block, code }
    }
}
