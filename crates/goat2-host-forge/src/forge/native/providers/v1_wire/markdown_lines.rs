//! `markdownTextLines` (`apps/forge-helper/src/markdown-text-lines.ts`, remark-parse + remark-gfm): the prose
//! lines a reader sees in GitHub-flavored Markdown, from paragraphs and headings at any depth of block
//! quotes, lists and footnote definitions. Code, raw HTML, tables and Markdown syntax are left out, so
//! a line can be tested for what it starts with (the description HOLD of `pr.merge_hold`).
//!
//! The CommonMark block phase runs here (classifiers in `markdown_syntax.rs`); `markdown_inline.rs`
//! turns each paragraph or heading into the text remark's inline nodes carry. A corpus of the helper's
//! own answers (`tests/fixtures/forge-contract/v1-wire/markdown-lines.json`) checks both. Named character
//! references are limited to a common subset (an unknown name stays literal text).

use std::collections::HashSet;

use super::frames::js_trim;
use super::markdown_inline::{Definitions, inline_text, normalize_label};
use super::markdown_syntax::{
    HtmlEnd, Kind, atx_heading, definition, delimiter_cells, fence_close, fence_open,
    footnote_start, header_cells, html_ends, html_start, indentation, is_blank, list_marker,
    setext_level, strip_columns, thematic_break,
};

struct Block {
    kind: Kind,
    open: bool,
    lines: Vec<String>,
    children: Vec<usize>,
}

struct Parser {
    blocks: Vec<Block>,
    definitions: HashSet<String>,
    footnotes: HashSet<String>,
}

fn is_container(kind: &Kind) -> bool {
    matches!(
        kind,
        Kind::Document | Kind::Quote | Kind::Item { .. } | Kind::Footnote
    )
}

/// A `>` continuation: the text after the marker and one optional space.
fn quote_rest(text: &str) -> Option<String> {
    let (indent, start) = indentation(text);
    if indent > 3 || !text[start..].starts_with('>') {
        return None;
    }
    let after = &text[start + 1..];
    Some(if after.starts_with(' ') {
        after[1..].to_owned()
    } else if after.starts_with('\t') {
        strip_columns(after, 1)
    } else {
        after.to_owned()
    })
}

impl Parser {
    fn new() -> Self {
        let document = Block {
            kind: Kind::Document,
            open: true,
            lines: Vec::new(),
            children: Vec::new(),
        };
        Self {
            blocks: vec![document],
            definitions: HashSet::new(),
            footnotes: HashSet::new(),
        }
    }

    fn open_path(&self) -> Vec<usize> {
        let mut path = vec![0];
        let mut current = 0;
        while let Some(&last) = self.blocks[current].children.last() {
            if !self.blocks[last].open {
                break;
            }
            path.push(last);
            current = last;
        }
        path
    }

    fn add(&mut self, parent: usize, kind: Kind) -> usize {
        // A new block ends the open leaf before it (a paragraph also gives up its definitions).
        if let Some(leaf) = self.open_leaf(parent) {
            self.close(leaf);
        }
        self.blocks.push(Block {
            kind,
            open: true,
            lines: Vec::new(),
            children: Vec::new(),
        });
        let id = self.blocks.len() - 1;
        self.blocks[parent].children.push(id);
        id
    }

    /// Close `id` and every open block under it.
    fn close(&mut self, id: usize) {
        if !self.blocks[id].open {
            return;
        }
        if let Some(&last) = self.blocks[id].children.last() {
            self.close(last);
        }
        self.blocks[id].open = false;
        if self.blocks[id].kind == Kind::Paragraph {
            self.take_definitions(id);
        }
    }

    /// Link reference definitions at a paragraph's start leave it (they render nothing).
    fn take_definitions(&mut self, id: usize) {
        while let Some(first) = self.blocks[id].lines.first() {
            let Some(label) = definition(first) else {
                break;
            };
            self.definitions.insert(label);
            self.blocks[id].lines.remove(0);
        }
    }

    /// Close the first container past the matched ones (a leaf of a matched container stays open).
    fn close_after(&mut self, path: &[usize], keep: usize) {
        if let Some(&first_unmatched) = path.get(keep + 1) {
            if is_container(&self.blocks[first_unmatched].kind) {
                self.close(first_unmatched);
            }
        }
    }

    fn line(&mut self, raw: &str) {
        let path = self.open_path();
        let mut text = raw.to_owned();
        let mut matched = 0;
        for (index, &id) in path.iter().enumerate().skip(1) {
            let next = match self.blocks[id].kind {
                Kind::Quote => quote_rest(&text),
                Kind::Item { indent } if is_blank(&text) => {
                    // An item that began with a blank line ends at a second one.
                    let empty = self.blocks[id].children.is_empty();
                    if empty
                        && self.blocks[id]
                            .lines
                            .first()
                            .is_some_and(|marker| marker == "blank")
                    {
                        None
                    } else {
                        let _ = indent;
                        Some(String::new())
                    }
                }
                Kind::Item { indent } => {
                    (indentation(&text).0 >= indent).then(|| strip_columns(&text, indent))
                }
                Kind::Footnote if is_blank(&text) => Some(String::new()),
                Kind::Footnote => (indentation(&text).0 >= 4).then(|| strip_columns(&text, 4)),
                _ => break,
            };
            match next {
                Some(rest) => {
                    text = rest;
                    matched = index;
                }
                None => break,
            }
        }
        let tip = *path.last().unwrap_or(&0);
        let last_container = path
            .iter()
            .rposition(|id| is_container(&self.blocks[*id].kind))
            .unwrap_or(0);
        let all_matched = matched == last_container;
        if all_matched && self.continue_leaf(tip, &text) {
            return;
        }
        // New containers.
        let mut container = path[matched];
        let mut opened = false;
        loop {
            let (indent, _) = indentation(&text);
            if indent >= 4 {
                break;
            }
            let paragraph_here = !opened && all_matched && self.blocks[tip].kind == Kind::Paragraph;
            if let Some(rest) = quote_rest(&text) {
                if !opened {
                    self.close_after(&path, matched);
                }
                container = self.add(container, Kind::Quote);
                text = rest;
                opened = true;
                continue;
            }
            if let Some(prefix) = footnote_start(&text) {
                if !paragraph_here {
                    if !opened {
                        self.close_after(&path, matched);
                    }
                    let (_, start) = indentation(&text);
                    let label = &text[start + 2..prefix - 2];
                    self.footnotes.insert(normalize_label(label));
                    container = self.add(container, Kind::Footnote);
                    text = text[prefix..].trim_start_matches([' ', '\t']).to_owned();
                    opened = true;
                    continue;
                }
            }
            if !thematic_break(&text) {
                if let Some(content) = list_marker(&text, paragraph_here) {
                    if !opened {
                        self.close_after(&path, matched);
                    }
                    let blank_start = is_blank(&strip_columns(&text, content.min(text.len())));
                    container = self.add(container, Kind::Item { indent: content });
                    if blank_start {
                        self.blocks[container].lines.push("blank".to_owned());
                    }
                    text = strip_columns(&text, content);
                    opened = true;
                    continue;
                }
            }
            break;
        }
        if !opened
            && !all_matched
            && self.blocks[tip].kind == Kind::Paragraph
            && !is_blank(&text)
            && !interrupts(&text)
        {
            // A lazy continuation line.
            let line = text.trim_start_matches([' ', '\t']).to_owned();
            self.blocks[tip].lines.push(line);
            return;
        }
        if !opened {
            self.close_after(&path, matched);
        }
        self.leaf(container, &text);
    }

    /// Continue an open fenced, HTML or indented code block; false when the line ends it otherwise.
    fn continue_leaf(&mut self, tip: usize, text: &str) -> bool {
        match self.blocks[tip].kind.clone() {
            Kind::Fenced {
                marker,
                length,
                indent,
            } => {
                if fence_close(text, marker, length) {
                    self.close(tip);
                } else {
                    let stripped = strip_columns(text, indent.min(indentation(text).0));
                    self.blocks[tip].lines.push(stripped);
                }
                true
            }
            Kind::Html(end) => {
                if end == HtmlEnd::Blank && is_blank(text) {
                    self.close(tip);
                } else {
                    self.blocks[tip].lines.push(text.to_owned());
                    if html_ends(end, text) {
                        self.close(tip);
                    }
                }
                true
            }
            Kind::Indented => {
                if is_blank(text) || indentation(text).0 >= 4 {
                    self.blocks[tip].lines.push(strip_columns(text, 4));
                    true
                } else {
                    self.close(tip);
                    false
                }
            }
            _ => false,
        }
    }

    /// The tip of `container` when it is an open leaf.
    fn open_leaf(&self, container: usize) -> Option<usize> {
        let &last = self.blocks[container].children.last()?;
        (self.blocks[last].open && !is_container(&self.blocks[last].kind)).then_some(last)
    }

    fn leaf(&mut self, container: usize, text: &str) {
        let tip = self.open_leaf(container);
        let paragraph = tip.filter(|id| self.blocks[*id].kind == Kind::Paragraph);
        let table = tip.filter(|id| self.blocks[*id].kind == Kind::Table);
        if is_blank(text) {
            if let Some(id) = paragraph.or(table) {
                self.close(id);
            }
            return;
        }
        let (indent, start) = indentation(text);
        if indent >= 4 {
            match paragraph {
                Some(id) => self.blocks[id].lines.push(text[start..].to_owned()),
                None => {
                    let code = self.add(container, Kind::Indented);
                    self.blocks[code].lines.push(strip_columns(text, 4));
                }
            }
            return;
        }
        if let Some(level) = setext_level(text) {
            if let Some(id) = paragraph {
                self.take_definitions(id);
                if !self.blocks[id].lines.is_empty() {
                    self.blocks[id].kind = Kind::Heading;
                    self.blocks[id].open = false;
                    let _ = level;
                    return;
                }
            }
        }
        if let Some(content) = atx_heading(text) {
            self.close_tip(tip);
            let heading = self.add(container, Kind::Heading);
            self.blocks[heading].lines.push(content);
            self.blocks[heading].open = false;
            return;
        }
        if let Some((marker, length, fence_indent)) = fence_open(text) {
            self.close_tip(tip);
            self.add(
                container,
                Kind::Fenced {
                    marker,
                    length,
                    indent: fence_indent,
                },
            );
            return;
        }
        if let Some((end, can_interrupt)) = html_start(text) {
            if paragraph.is_none() || can_interrupt {
                self.close_tip(tip);
                let html = self.add(container, Kind::Html(end));
                self.blocks[html].lines.push(text.to_owned());
                if html_ends(end, text) {
                    self.close(html);
                }
                return;
            }
        }
        if thematic_break(text) {
            self.close_tip(tip);
            let rule = self.add(container, Kind::Break);
            self.blocks[rule].open = false;
            return;
        }
        if let (Some(id), Some(cells)) = (paragraph, delimiter_cells(text)) {
            self.take_definitions(id);
            let lines = &self.blocks[id].lines;
            if lines.len() == 1 && header_cells(&lines[0]) == cells {
                self.blocks[id].kind = Kind::Table;
                return;
            }
        }
        if table.is_some() {
            return;
        }
        let line = text[start..].to_owned();
        match paragraph {
            Some(id) => self.blocks[id].lines.push(line),
            None => {
                self.close_tip(tip);
                let id = self.add(container, Kind::Paragraph);
                self.blocks[id].lines.push(line);
            }
        }
    }

    fn close_tip(&mut self, tip: Option<usize>) {
        if let Some(id) = tip {
            self.close(id);
        }
    }

    fn collect(&self, id: usize, definitions: &Definitions, lines: &mut Vec<String>) {
        let block = &self.blocks[id];
        match block.kind {
            Kind::Paragraph | Kind::Heading if !block.lines.is_empty() => {
                let text = block.lines.join("\n");
                let text = text.trim_end_matches([' ', '\t']);
                for line in inline_text(text, definitions).split('\n') {
                    lines.push(js_trim(line).to_owned());
                }
            }
            _ => {
                for &child in &block.children {
                    self.collect(child, definitions, lines);
                }
            }
        }
    }
}

/// A line that ends a paragraph instead of continuing it lazily.
fn interrupts(text: &str) -> bool {
    atx_heading(text).is_some()
        || fence_open(text).is_some()
        || html_start(text).is_some_and(|(_, can_interrupt)| can_interrupt)
        || thematic_break(text)
        || quote_rest(text).is_some()
        || list_marker(text, true).is_some()
}

/// The prose lines of `markdown`, each trimmed.
pub(super) fn markdown_text_lines(markdown: &str) -> Vec<String> {
    let normalized = markdown
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\0', "\u{fffd}");
    let mut parser = Parser::new();
    for line in normalized.split('\n') {
        parser.line(line);
    }
    parser.close(0);
    let definitions = Definitions {
        links: parser.definitions.clone(),
        footnotes: parser.footnotes.clone(),
    };
    let mut lines = Vec::new();
    parser.collect(0, &definitions, &mut lines);
    lines
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;

    use super::markdown_text_lines;

    #[derive(Deserialize)]
    struct Case {
        input: String,
        expected: Vec<String>,
    }

    #[test]
    fn definitions_leave_a_paragraph_that_a_container_ends() {
        assert_eq!(
            markdown_text_lines(
                "[r]: https://x
> [HOLD][r] now"
            ),
            vec!["HOLD now".to_owned()]
        );
        assert_eq!(
            markdown_text_lines(
                "text
- item"
            ),
            vec!["text".to_owned(), "item".to_owned()]
        );
    }

    #[test]
    fn helper_corpus() {
        let cases: Vec<Case> = serde_json::from_str(include_str!(
            "../../../../../tests/fixtures/forge-contract/v1-wire/markdown-lines.json"
        ))
        .unwrap();
        let mut failures = Vec::new();
        for case in &cases {
            let actual = markdown_text_lines(&case.input);
            if actual != case.expected {
                failures.push(format!(
                    "input: {:?}\nexpected: {:?}\nactual: {:?}",
                    case.input, case.expected, actual
                ));
            }
        }
        assert!(
            failures.is_empty(),
            "{} of {} cases differ:\n{}",
            failures.len(),
            cases.len(),
            failures.join("\n")
        );
    }
}
