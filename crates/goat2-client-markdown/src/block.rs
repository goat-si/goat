//! Block structure: the CommonMark line algorithm (commonmark.js `incorporateLine`), resumable between
//! lines. Each complete line is fed exactly once; a top-level block that is closed after a complete line
//! can never change again (reference definitions are not resolved, so no later line reaches back).
//!
//! Containers deeper than [MAX_NESTING] stop opening: their markers read as text.

use crate::html::HtmlBlock;
use crate::model::Alignment;
use crate::table::{delimiter_row, split_row};

mod dialect;
pub(crate) use dialect::Dialect;

/// Deepest container nesting (block quotes and list items) that still opens new containers.
pub const MAX_NESTING: usize = 32;
const CODE_INDENT: usize = 4;
const BACKTICK: u8 = b'\x60';
pub(crate) const ROOT: usize = 0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Document,
    BlockQuote,
    List,
    Item,
    Paragraph,
    Heading,
    CodeBlock,
    Table,
    ThematicBreak,
    /// Never in [Dialect::Feed].
    HtmlBlock,
    /// Only in [Dialect::Codex].
    ArtifactDirective,
    /// A footnote definition. Only in [Dialect::Gfm].
    Footnote,
}

/// A slice of one source line that belongs to a leaf, with virtual leading spaces from a split tab.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Seg {
    pub start: usize,
    pub end: usize,
    pub pad: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ListData {
    pub ordered: bool,
    /// Bullet character, or the ordered delimiter (`.` / `)`).
    pub marker: u8,
    pub start: u64,
    pub marker_offset: usize,
    pub padding: usize,
}

#[derive(Clone, Debug)]
pub(crate) struct RawNode {
    pub kind: Kind,
    pub parent: usize,
    pub children: Vec<usize>,
    pub open: bool,
    pub depth: usize,
    /// First byte of the block (its marker or first character).
    pub start: usize,
    pub start_line: usize,
    /// Last line with content of this block.
    pub end_line: usize,
    /// End byte of the last content (trailing whitespace excluded).
    pub end: usize,
    pub lines: Vec<Seg>,
    pub list: Option<ListData>,
    pub tight: bool,
    pub level: u8,
    pub setext: bool,
    pub fenced: bool,
    pub fence_char: u8,
    pub fence_len: usize,
    pub fence_offset: usize,
    pub fence_closed: bool,
    pub info: Option<Seg>,
    pub delimiter: Option<Seg>,
    pub aligns: Vec<Alignment>,
    pub html: Option<HtmlBlock>,
}

impl RawNode {
    fn new(kind: Kind, parent: usize, depth: usize, start: usize, line: usize, end: usize) -> Self {
        Self {
            kind,
            parent,
            children: Vec::new(),
            open: true,
            depth,
            start,
            start_line: line,
            end_line: line,
            end: end.max(start),
            lines: Vec::new(),
            list: None,
            tight: true,
            level: 0,
            setext: false,
            fenced: false,
            fence_char: 0,
            fence_len: 0,
            fence_offset: 0,
            fence_closed: false,
            info: None,
            delimiter: None,
            aligns: Vec::new(),
            html: None,
        }
    }

    fn placeholder() -> Self {
        Self::new(Kind::Document, usize::MAX, 0, 0, 0, 0)
    }
}

fn accepts_lines(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::Paragraph | Kind::CodeBlock | Kind::Table | Kind::HtmlBlock
    )
}

fn can_contain(parent: Kind, child: Kind) -> bool {
    match parent {
        Kind::Document | Kind::BlockQuote | Kind::Item | Kind::Footnote => child != Kind::Item,
        Kind::List => child == Kind::Item,
        _ => false,
    }
}

fn is_space_or_tab(b: Option<u8>) -> bool {
    matches!(b, Some(b' ' | b'\t'))
}

/// Length of `line` without trailing spaces and tabs.
pub(crate) fn trimmed_len(line: &[u8]) -> usize {
    line.iter()
        .rposition(|b| !matches!(b, b' ' | b'\t'))
        .map_or(0, |i| i + 1)
}

/// The resumable block parser: an arena holding the open top-level block, plus closed top-level blocks
/// until the caller renders them and calls [BlockParser::compact].
#[derive(Clone, Debug)]
pub(crate) struct BlockParser {
    dialect: Dialect,
    pub nodes: Vec<RawNode>,
    tip: usize,
    line_number: usize,
    // Per-line state (commonmark.js names).
    line_start: usize,
    offset: usize,
    column: usize,
    next_nonspace: usize,
    next_nonspace_column: usize,
    indent: usize,
    indented: bool,
    blank: bool,
    partially_consumed_tab: bool,
    all_closed: bool,
    last_matched: usize,
    oldtip: usize,
    partial: bool,
    skip_add: bool,
    /// Where the line's text starts inside its containers, before its own indentation.
    text_offset: usize,
    /// The line reached an open paragraph or indented code block (see [Self::parse_list_marker]).
    interrupts: bool,
    /// The line on which an indented code block last opened while closing other blocks.
    closing_code_line: usize,
}

impl Default for BlockParser {
    fn default() -> Self {
        Self::new()
    }
}

impl BlockParser {
    pub(crate) fn new() -> Self {
        Self::with_dialect(Dialect::Feed)
    }

    pub(crate) fn with_dialect(dialect: Dialect) -> Self {
        Self {
            dialect,
            nodes: vec![RawNode::placeholder()],
            tip: ROOT,
            line_number: 0,
            line_start: 0,
            offset: 0,
            column: 0,
            next_nonspace: 0,
            next_nonspace_column: 0,
            indent: 0,
            indented: false,
            blank: false,
            partially_consumed_tab: false,
            all_closed: true,
            last_matched: ROOT,
            oldtip: ROOT,
            partial: false,
            skip_add: false,
            text_offset: 0,
            interrupts: false,
            closing_code_line: 0,
        }
    }

    /// Feeds the line `src[start..end]` (no line ending). `partial`: the line has no line ending yet
    /// (only ever on a throwaway clone), so a fence closer it might still become is held back.
    pub(crate) fn feed(&mut self, src: &str, start: usize, end: usize, partial: bool) {
        let ln = &src.as_bytes()[start..end];
        self.partial = partial;
        self.incorporate(src, ln, start);
        // A heading or thematic break takes no further line: close it now.
        if matches!(
            self.nodes[self.tip].kind,
            Kind::Heading | Kind::ThematicBreak | Kind::ArtifactDirective
        ) {
            self.finalize(self.tip);
        }
    }

    /// Closes every open block (end of input, or a throwaway clone rendering the tail).
    pub(crate) fn finalize_all(&mut self) {
        while self.tip != ROOT {
            self.finalize(self.tip);
        }
    }

    /// Top-level blocks, in order.
    pub(crate) fn top(&self) -> &[usize] {
        &self.nodes[ROOT].children
    }

    /// Top-level blocks that are closed (every one but an open last one), in order.
    pub(crate) fn closed_top(&self) -> Vec<usize> {
        self.top()
            .iter()
            .copied()
            .filter(|&c| !self.nodes[c].open)
            .collect()
    }

    /// Drops closed top-level blocks (already rendered) and keeps only the open one's subtree.
    pub(crate) fn compact(&mut self) {
        if self.nodes[ROOT]
            .children
            .iter()
            .all(|&c| self.nodes[c].open)
        {
            return;
        }
        let open = self.nodes[ROOT]
            .children
            .iter()
            .copied()
            .find(|&c| self.nodes[c].open);
        let mut root = std::mem::replace(&mut self.nodes[ROOT], RawNode::placeholder());
        root.children.clear();
        let mut nodes = vec![root];
        let mut map = vec![usize::MAX; self.nodes.len()];
        map[ROOT] = ROOT;
        if let Some(open) = open {
            // Pre-order copy: every parent is copied before its children.
            let mut stack = vec![open];
            while let Some(old) = stack.pop() {
                let mut node = std::mem::replace(&mut self.nodes[old], RawNode::placeholder());
                map[old] = nodes.len();
                node.parent = map[node.parent];
                stack.extend(node.children.iter().rev().copied());
                nodes.push(node);
            }
            for node in nodes.iter_mut() {
                for child in node.children.iter_mut() {
                    *child = map[*child];
                }
            }
            nodes[ROOT].children.push(map[open]);
        }
        self.tip = if map[self.tip] == usize::MAX {
            ROOT
        } else {
            map[self.tip]
        };
        self.nodes = nodes;
    }

    fn incorporate(&mut self, src: &str, ln: &[u8], line_start: usize) {
        self.line_start = line_start;
        self.offset = 0;
        self.column = 0;
        self.blank = false;
        self.partially_consumed_tab = false;
        self.skip_add = false;
        self.line_number += 1;
        self.oldtip = self.tip;

        let mut container = ROOT;
        while let Some(&last) = self.nodes[container].children.last() {
            if !self.nodes[last].open {
                break;
            }
            container = last;
            self.find_next_nonspace(ln);
            match self.continue_block(ln, container) {
                0 => {}
                1 => {
                    container = self.nodes[container].parent;
                    break;
                }
                _ => return,
            }
        }
        self.all_closed = container == self.oldtip;
        self.last_matched = container;

        let kind = self.nodes[container].kind;
        self.interrupts = self.line_interrupts(container);
        let mut matched_leaf =
            !matches!(kind, Kind::Paragraph | Kind::Table) && accepts_lines(kind);
        self.text_offset = self.offset;
        while !matched_leaf {
            self.text_offset = self.offset;
            self.find_next_nonspace(ln);
            let c = ln.get(self.next_nonspace).copied();
            let maybe_special = matches!(
                c,
                Some(
                    b'#' | BACKTICK
                        | b'~'
                        | b'*'
                        | b'+'
                        | b'_'
                        | b'='
                        | b'>'
                        | b'-'
                        | b'|'
                        | b':'
                        | b'<'
                        | b'['
                        | b'0'..=b'9'
                )
            );
            if !self.indented && !maybe_special {
                self.advance_next_nonspace();
                break;
            }
            match self.try_starts(src, ln, container) {
                0 => {
                    self.advance_next_nonspace();
                    break;
                }
                1 => container = self.tip,
                _ => {
                    container = self.tip;
                    matched_leaf = true;
                }
            }
        }

        if !self.all_closed && !self.blank && self.nodes[self.tip].kind == Kind::Paragraph {
            // Lazy paragraph continuation.
            self.add_line(ln);
        } else {
            self.close_unmatched_blocks();
            let kind = self.nodes[container].kind;
            if accepts_lines(kind) {
                if !self.skip_add {
                    self.add_line(ln);
                }
                if self.nodes[container]
                    .html
                    .is_some_and(|html| html.ends_on(&ln[self.offset.min(ln.len())..]))
                {
                    self.finalize(container);
                }
            } else if self.offset < ln.len() && !self.blank {
                self.add_child(Kind::Paragraph, self.next_nonspace, ln);
                self.advance_next_nonspace();
                self.add_line(ln);
            }
        }
    }

    fn find_next_nonspace(&mut self, ln: &[u8]) {
        let mut i = self.offset;
        let mut cols = self.column;
        while let Some(&c) = ln.get(i) {
            match c {
                b' ' => {
                    i += 1;
                    cols += 1;
                }
                b'\t' => {
                    i += 1;
                    cols += 4 - (cols % 4);
                }
                _ => break,
            }
        }
        self.blank = i >= ln.len();
        self.next_nonspace = i;
        self.next_nonspace_column = cols;
        self.indent = cols - self.column;
        self.indented = self.indent >= CODE_INDENT;
    }

    fn advance_next_nonspace(&mut self) {
        self.offset = self.next_nonspace;
        self.column = self.next_nonspace_column;
        self.partially_consumed_tab = false;
    }

    fn advance_offset(&mut self, ln: &[u8], mut count: usize, columns: bool) {
        while count > 0 {
            let Some(&c) = ln.get(self.offset) else { break };
            if c == b'\t' {
                let to_tab = 4 - (self.column % 4);
                if columns {
                    self.partially_consumed_tab = to_tab > count;
                    let advance = to_tab.min(count);
                    self.column += advance;
                    if !self.partially_consumed_tab {
                        self.offset += 1;
                    }
                    count -= advance;
                } else {
                    self.partially_consumed_tab = false;
                    self.column += to_tab;
                    self.offset += 1;
                    count -= 1;
                }
            } else {
                self.partially_consumed_tab = false;
                self.offset += 1;
                self.column += 1;
                count -= 1;
            }
        }
    }

    fn line_end(&self, ln: &[u8]) -> usize {
        self.line_start + trimmed_len(ln)
    }

    /// Records that `node` (and so each ancestor) has content on the current line, ending at `end`.
    fn touch(&mut self, node: usize, end: usize) {
        let mut at = node;
        while at != ROOT && at != usize::MAX {
            let n = &mut self.nodes[at];
            n.end_line = self.line_number;
            n.end = n.end.max(end);
            at = n.parent;
        }
    }

    fn add_line(&mut self, ln: &[u8]) {
        let mut pad = 0u8;
        if self.partially_consumed_tab {
            self.offset += 1;
            pad = (4 - (self.column % 4)) as u8;
        }
        let tip = self.tip;
        let continues_paragraph =
            self.nodes[tip].kind == Kind::Paragraph && !self.nodes[tip].lines.is_empty();
        let from = if self.dialect != Dialect::Feed && continues_paragraph {
            // An attribute value may span lines and keeps their indentation.
            self.text_offset
        } else {
            self.offset
        };
        let from = from.min(ln.len());
        let seg = Seg {
            start: self.line_start + from,
            end: self.line_start + ln.len(),
            pad,
        };
        self.nodes[tip].lines.push(seg);
        let has_content = trimmed_len(ln) > from;
        if has_content || (self.nodes[tip].kind == Kind::CodeBlock && self.nodes[tip].fenced) {
            let end = self.line_end(ln).max(seg.start);
            self.touch(tip, end);
        }
    }

    fn add_child(&mut self, kind: Kind, at: usize, ln: &[u8]) -> usize {
        while !can_contain(self.nodes[self.tip].kind, kind) {
            self.finalize(self.tip);
        }
        let parent = self.tip;
        let start = self.line_start + at.min(ln.len());
        let end = self.line_end(ln).max(start);
        let node = RawNode::new(
            kind,
            parent,
            self.nodes[parent].depth + 1,
            start,
            self.line_number,
            end,
        );
        let id = self.nodes.len();
        self.nodes.push(node);
        self.nodes[parent].children.push(id);
        self.touch(parent, end);
        self.tip = id;
        id
    }

    fn close_unmatched_blocks(&mut self) {
        if !self.all_closed {
            while self.oldtip != self.last_matched {
                let parent = self.nodes[self.oldtip].parent;
                self.finalize(self.oldtip);
                self.oldtip = parent;
            }
            self.all_closed = true;
        }
    }

    fn finalize(&mut self, b: usize) {
        self.tip = self.nodes[b].parent;
        if !self.nodes[b].open {
            return;
        }
        self.nodes[b].open = false;
        match self.nodes[b].kind {
            Kind::List => {
                let gap = |nodes: &[RawNode], a: usize, next: usize| {
                    nodes[next].start_line > nodes[a].end_line + 1
                };
                let items = &self.nodes[b].children;
                let mut tight = true;
                'items: for (i, &item) in items.iter().enumerate() {
                    if let Some(&next) = items.get(i + 1)
                        && gap(&self.nodes, item, next)
                    {
                        tight = false;
                        break;
                    }
                    let subs = &self.nodes[item].children;
                    for (j, &sub) in subs.iter().enumerate() {
                        if let Some(&next) = subs.get(j + 1)
                            && gap(&self.nodes, sub, next)
                        {
                            tight = false;
                            break 'items;
                        }
                    }
                }
                self.nodes[b].tight = tight;
            }
            Kind::CodeBlock if !self.nodes[b].fenced => {
                // Trailing blank lines are not part of an indented code block.
                let node = &mut self.nodes[b];
                let keep = node.end_line + 1 - node.start_line;
                node.lines.truncate(keep);
            }
            _ => {}
        }
    }

    /// 0: matched, keep going; 1: not matched; 2: the line is used up.
    fn continue_block(&mut self, ln: &[u8], c: usize) -> u8 {
        let node = &self.nodes[c];
        match node.kind {
            Kind::Document | Kind::List => 0,
            Kind::BlockQuote => {
                if !self.indented && ln.get(self.next_nonspace) == Some(&b'>') {
                    self.advance_next_nonspace();
                    self.advance_offset(ln, 1, false);
                    if is_space_or_tab(ln.get(self.offset).copied()) {
                        self.advance_offset(ln, 1, true);
                    }
                    0
                } else {
                    1
                }
            }
            Kind::Item => {
                let Some(data) = node.list else {
                    return 1;
                };
                if self.blank {
                    if node.children.is_empty() {
                        1
                    } else {
                        self.advance_next_nonspace();
                        0
                    }
                } else if self.indent >= data.marker_offset + data.padding {
                    self.advance_offset(ln, data.marker_offset + data.padding, true);
                    0
                } else {
                    1
                }
            }
            Kind::Heading | Kind::ThematicBreak | Kind::ArtifactDirective => 1,
            Kind::Footnote => self.continue_footnote(ln),
            Kind::HtmlBlock => u8::from(self.blank && node.html == Some(HtmlBlock::BlankLine)),
            Kind::Paragraph | Kind::Table => u8::from(self.blank),
            Kind::CodeBlock if node.fenced => {
                let (fence_char, fence_len, fence_offset) =
                    (node.fence_char, node.fence_len, node.fence_offset);
                if self.indent <= 3 && ln.get(self.next_nonspace) == Some(&fence_char) {
                    let rest = &ln[self.next_nonspace..];
                    let run = rest.iter().take_while(|&&b| b == fence_char).count();
                    let spaces_only = rest[run..].iter().all(|&b| b == b' ' || b == b'\t');
                    if spaces_only && self.partial {
                        // Could still become the closing fence: show nothing of it yet.
                        return 2;
                    }
                    if spaces_only && run >= fence_len {
                        self.nodes[c].fence_closed = true;
                        let end = self.line_end(ln);
                        self.touch(c, end);
                        self.finalize(c);
                        return 2;
                    }
                } else if self.partial && self.indent <= 3 && self.blank {
                    // Spaces that may still be a closing fence's indent.
                    return 2;
                }
                let mut i = fence_offset;
                while i > 0 && is_space_or_tab(ln.get(self.offset).copied()) {
                    self.advance_offset(ln, 1, true);
                    i -= 1;
                }
                0
            }
            Kind::CodeBlock => {
                if self.indent >= CODE_INDENT {
                    self.advance_offset(ln, CODE_INDENT, true);
                    0
                } else if self.blank {
                    self.advance_next_nonspace();
                    0
                } else {
                    1
                }
            }
        }
    }

    /// Block starts, in commonmark.js order, then the GFM table (cmark-gfm tries extensions last).
    /// 0: none, 1: a container opened, 2: a leaf opened (the line is used up or belongs to it).
    fn try_starts(&mut self, src: &str, ln: &[u8], container: usize) -> u8 {
        let nns = self.next_nonspace.min(ln.len());
        let rest = &ln[nns..];
        let first = rest.first().copied();
        let depth = self.nodes[container].depth;
        let container_kind = self.nodes[container].kind;

        // Block quote.
        if !self.indented && first == Some(b'>') && depth < MAX_NESTING {
            self.advance_next_nonspace();
            self.advance_offset(ln, 1, false);
            if is_space_or_tab(ln.get(self.offset).copied()) {
                self.advance_offset(ln, 1, true);
            }
            self.close_unmatched_blocks();
            self.add_child(Kind::BlockQuote, nns, ln);
            return 1;
        }

        // ATX heading.
        if !self.indented && first == Some(b'#') {
            let hashes = rest.iter().take_while(|&&b| b == b'#').count();
            if hashes <= 6 && (rest.len() == hashes || matches!(rest[hashes], b' ' | b'\t')) {
                self.close_unmatched_blocks();
                let h = self.add_child(Kind::Heading, nns, ln);
                self.nodes[h].level = hashes as u8;
                let (from, to) = atx_content(&rest[hashes..]);
                let base = self.line_start + nns + hashes;
                self.nodes[h].lines.push(Seg {
                    start: base + from,
                    end: base + to,
                    pad: 0,
                });
                self.offset = ln.len();
                return 2;
            }
        }

        // Fenced code.
        if !self.indented && matches!(first, Some(BACKTICK | b'~')) {
            let fc = first.unwrap_or(BACKTICK);
            let run = rest.iter().take_while(|&&b| b == fc).count();
            if run >= 3 && !(fc == BACKTICK && rest[run..].contains(&BACKTICK)) {
                self.close_unmatched_blocks();
                let indent = self.indent;
                let c = self.add_child(Kind::CodeBlock, nns, ln);
                let info_start = nns + run;
                let info = &ln[info_start..];
                let tl = trimmed_len(info);
                let lead = info
                    .iter()
                    .take_while(|&&b| b == b' ' || b == b'\t')
                    .count()
                    .min(tl);
                let line_start = self.line_start;
                let node = &mut self.nodes[c];
                node.fenced = true;
                node.fence_char = fc;
                node.fence_len = run;
                node.fence_offset = indent;
                node.info = Some(Seg {
                    start: line_start + info_start + lead,
                    end: line_start + info_start + tl,
                    pad: 0,
                });
                self.offset = ln.len();
                self.skip_add = true;
                return 2;
            }
        }

        if self.dialect != Dialect::Feed && !self.indented {
            let started = self.start_source_block(src, ln, container);
            if started != 0 {
                return started;
            }
        }

        // Setext heading underline (only under a matched, non-lazy paragraph).
        if !self.indented && container_kind == Kind::Paragraph && matches!(first, Some(b'=' | b'-'))
        {
            let ch = first.unwrap_or(b'=');
            let run = rest.iter().take_while(|&&b| b == ch).count();
            if rest[run..].iter().all(|&b| b == b' ' || b == b'\t')
                && self.can_be_heading(src, container)
            {
                self.close_unmatched_blocks();
                let node = &mut self.nodes[container];
                node.kind = Kind::Heading;
                node.setext = true;
                node.level = if ch == b'=' { 1 } else { 2 };
                let end = self.line_end(ln);
                self.touch(container, end);
                self.tip = container;
                self.offset = ln.len();
                return 2;
            }
        }

        // Thematic break.
        if !self.indented && matches!(first, Some(b'*' | b'_' | b'-')) && is_thematic_break(rest) {
            self.close_unmatched_blocks();
            self.add_child(Kind::ThematicBreak, nns, ln);
            self.offset = ln.len();
            return 2;
        }

        // List item.
        if (!self.indented || container_kind == Kind::List)
            && depth + 2 <= MAX_NESTING
            && let Some(data) = self.parse_list_marker(ln, container)
        {
            self.close_unmatched_blocks();
            let tip = &self.nodes[self.tip];
            let same_list = tip.kind == Kind::List
                && tip
                    .list
                    .is_some_and(|l| l.ordered == data.ordered && l.marker == data.marker);
            if !same_list {
                let l = self.add_child(Kind::List, nns, ln);
                self.nodes[l].list = Some(data);
            }
            let item = self.add_child(Kind::Item, nns, ln);
            self.nodes[item].list = Some(data);
            return 1;
        }

        // Indented code (never interrupts a paragraph or table).
        let tip_kind = self.nodes[self.tip].kind;
        if self.indented && tip_kind != Kind::Paragraph && tip_kind != Kind::Table && !self.blank {
            self.advance_offset(ln, CODE_INDENT, true);
            if !self.all_closed || tip_kind == Kind::List {
                self.closing_code_line = self.line_number;
            }
            self.close_unmatched_blocks();
            let at = self.offset;
            self.add_child(Kind::CodeBlock, at, ln);
            return 2;
        }

        // GFM table: the paragraph's last line is the header, this line the delimiter row.
        if !self.indented
            && self.dialect != Dialect::Codex
            && container_kind == Kind::Paragraph
            && container == self.tip
            && let Some(aligns) = delimiter_row(rest, self.dialect == Dialect::Gfm)
            && let Some(&header) = self.nodes[container].lines.last()
        {
            let header_text = &src.as_bytes()[header.start..header.end];
            if split_row(header_text).len() == aligns.len() && self.can_be_header(header_text) {
                self.start_table(src, ln, container, header, aligns);
                return 2;
            }
        }
        0
    }

    fn start_table(
        &mut self,
        src: &str,
        ln: &[u8],
        para: usize,
        header: Seg,
        aligns: Vec<Alignment>,
    ) {
        self.close_unmatched_blocks();
        let header_bytes = &src.as_bytes()[header.start..header.end];
        let lead = header_bytes
            .iter()
            .take_while(|&&b| b == b' ' || b == b'\t')
            .count();
        let header_start = header.start + lead;
        let header_end = header.start + trimmed_len(header_bytes);
        let table = if self.nodes[para].lines.len() == 1 {
            self.nodes[para].kind = Kind::Table;
            para
        } else {
            // Earlier lines stay a paragraph, which ends on the line before the header.
            let node = &mut self.nodes[para];
            node.lines.pop();
            // The paragraph had at least two lines, so one is left.
            if let Some(&last) = node.lines.last() {
                node.end = last.start + trimmed_len(&src.as_bytes()[last.start..last.end]);
            }
            node.end_line = self.line_number - 2;
            self.finalize(para);
            let parent = self.tip;
            let mut node = RawNode::new(
                Kind::Table,
                parent,
                self.nodes[parent].depth + 1,
                header_start,
                self.line_number - 1,
                header_end,
            );
            node.lines.push(header);
            let id = self.nodes.len();
            self.nodes.push(node);
            self.nodes[parent].children.push(id);
            id
        };
        let delim_start = self.line_start + self.next_nonspace.min(ln.len());
        let delim_end = self.line_start + ln.len();
        self.nodes[table].delimiter = Some(Seg {
            start: delim_start,
            end: delim_end,
            pad: 0,
        });
        self.nodes[table].aligns = aligns;
        let end = self.line_end(ln);
        self.touch(table, end);
        self.tip = table;
        self.offset = ln.len();
        self.skip_add = true;
    }

    fn parse_list_marker(&mut self, ln: &[u8], container: usize) -> Option<ListData> {
        if self.indent >= 4 {
            return None;
        }
        let nns = self.next_nonspace.min(ln.len());
        let rest = &ln[nns..];
        // An empty item, or a number other than 1, starts no list where the line would continue a paragraph.
        // micromark keeps to that for every marker on such a line, and after indented code.
        let is_paragraph = self.nodes[container].kind == Kind::Paragraph
            || (self.dialect != Dialect::Feed && self.interrupts);
        let (ordered, marker, start, len) = match rest.first() {
            Some(&b @ (b'*' | b'+' | b'-')) => (false, b, 1u64, 1usize),
            Some(b'0'..=b'9') => {
                let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
                let delim = rest.get(digits).copied();
                if digits > 9 || !matches!(delim, Some(b'.' | b')')) {
                    return None;
                }
                let n: u64 = std::str::from_utf8(&rest[..digits]).ok()?.parse().ok()?;
                if is_paragraph && (n != 1 || (self.dialect != Dialect::Feed && digits > 1)) {
                    return None;
                }
                (true, delim.unwrap_or(b'.'), n, digits + 1)
            }
            _ => return None,
        };
        if !matches!(ln.get(nns + len), None | Some(b' ' | b'\t')) {
            return None;
        }
        if is_paragraph && ln[nns + len..].iter().all(|&b| b == b' ' || b == b'\t') {
            return None;
        }
        let marker_offset = self.indent;
        self.advance_next_nonspace();
        self.advance_offset(ln, len, true);
        let spaces_start_col = self.column;
        let spaces_start_offset = self.offset;
        loop {
            self.advance_offset(ln, 1, true);
            let c = ln.get(self.offset).copied();
            if !(self.column - spaces_start_col < 5 && is_space_or_tab(c)) {
                break;
            }
        }
        let blank_item = self.offset >= ln.len();
        let spaces_after = self.column - spaces_start_col;
        let padding = if !(1..5).contains(&spaces_after) || blank_item {
            self.column = spaces_start_col;
            self.offset = spaces_start_offset;
            self.partially_consumed_tab = false;
            if is_space_or_tab(ln.get(self.offset).copied()) {
                self.advance_offset(ln, 1, true);
            }
            len + 1
        } else {
            len + spaces_after
        };
        Some(ListData {
            ordered,
            marker,
            start,
            marker_offset,
            padding,
        })
    }
}

/// Content range of an ATX heading after its `#` run: trimmed, closing `#` sequence removed.
fn atx_content(rest: &[u8]) -> (usize, usize) {
    let lead = rest
        .iter()
        .take_while(|&&b| b == b' ' || b == b'\t')
        .count();
    let mut end = trimmed_len(rest);
    if end <= lead {
        return (end, end);
    }
    let hashes = rest[..end].iter().rev().take_while(|&&b| b == b'#').count();
    if hashes > 0 {
        let before = end - hashes;
        if before == lead {
            return (lead, lead);
        }
        if matches!(rest[before - 1], b' ' | b'\t') {
            end = trimmed_len(&rest[..before]);
        }
    }
    (lead, end.max(lead))
}

fn is_thematic_break(rest: &[u8]) -> bool {
    let Some(&ch) = rest.first() else {
        return false;
    };
    let mut count = 0;
    for &b in rest {
        if b == ch {
            count += 1;
        } else if b != b' ' && b != b'\t' {
            return false;
        }
    }
    count >= 3
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atx_closing_sequence() {
        let check = |s: &str, want: &str| {
            let (a, b) = atx_content(s.as_bytes());
            assert_eq!(&s[a..b], want, "{s:?}");
        };
        check(" foo ##", "foo");
        check(" foo#", "foo#");
        check(" ###", "");
        check("", "");
        check(" foo \\#", "foo \\#");
    }
}
