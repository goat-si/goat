// Parity-Pair: packages/goat2-client/src/shared/markdownFrontmatter.ts
//! Leading YAML frontmatter detection/masking and GFM task checkbox toggling.
//!
//! Matches `packages/goat2-client/src/shared/markdownFrontmatter.ts` and
//! `packages/shared/src/markdownTaskList.ts` (`setMarkdownTaskChecked`) in strictly O(N) time.

use crate::span::{Span, Utf16Index};

/// Parsed leading YAML frontmatter metadata.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frontmatter {
    /// Span of the frontmatter block in the original source (from byte 0 through the closing
    /// `---` / `...` delimiter line, excluding its trailing line break).
    pub span: Span,
    /// Raw YAML content between the opening `---` line and the closing `---` / `...` line.
    pub yaml: String,
}

#[derive(Clone, Copy, Debug)]
struct RawFrontmatter {
    yaml_start: usize,
    yaml_end: usize,
    /// End byte of the closing delimiter line (excluding its trailing `\r\n` / `\r` / `\n`).
    block_end: usize,
    /// Start byte of document body after the closing delimiter line's line break (or EOF).
    body_start: usize,
}

fn scan_line_end(bytes: &[u8], from: usize) -> (usize, usize) {
    let mut i = from;
    while i < bytes.len() && bytes[i] != b'\n' && bytes[i] != b'\r' {
        i += 1;
    }
    let next = if i >= bytes.len() {
        i
    } else if bytes[i] == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
        i + 2
    } else {
        i + 1
    };
    (i, next)
}

fn is_spaces_or_tabs(bytes: &[u8]) -> bool {
    bytes.iter().all(|&b| b == b' ' || b == b'\t')
}

fn locate_frontmatter(markdown: &str) -> Option<RawFrontmatter> {
    let bytes = markdown.as_bytes();
    let start = if markdown.starts_with('\u{FEFF}') {
        '\u{FEFF}'.len_utf8()
    } else {
        0
    };
    let rest = bytes.get(start..)?;
    if !rest.starts_with(b"---") {
        return None;
    }
    let (open_end, open_next) = scan_line_end(bytes, start);
    if open_next == open_end || !is_spaces_or_tabs(&bytes[start + 3..open_end]) {
        return None;
    }

    let mut line_start = open_next;
    let mut prev_line_end = open_next;
    while line_start <= bytes.len() {
        let (line_end, next_line) = scan_line_end(bytes, line_start);
        let line = &bytes[line_start..line_end];
        if (line.starts_with(b"---") || line.starts_with(b"...")) && is_spaces_or_tabs(&line[3..]) {
            let yaml_end = if line_start == open_next {
                open_next
            } else {
                prev_line_end
            };
            return Some(RawFrontmatter {
                yaml_start: open_next,
                yaml_end,
                block_end: line_end,
                body_start: next_line,
            });
        }
        if next_line == line_end {
            break;
        }
        prev_line_end = line_end;
        line_start = next_line;
    }
    None
}

/// Finds a leading YAML frontmatter block (`--- ... ---` or `--- ... ...`), returning the
/// [Frontmatter] metadata and the byte offset where the document body begins.
pub(crate) fn find_frontmatter_indexed(
    markdown: &str,
    utf16: &Utf16Index,
) -> Option<(Frontmatter, usize)> {
    let raw = locate_frontmatter(markdown)?;
    let yaml = markdown[raw.yaml_start..raw.yaml_end].to_string();
    let span = utf16.span(0, raw.block_end);
    Some((Frontmatter { span, yaml }, raw.body_start))
}

/// Finds a leading YAML frontmatter block (`--- ... ---` or `--- ... ...`) in `markdown`.
pub fn find_frontmatter(markdown: &str) -> Option<Frontmatter> {
    let raw = locate_frontmatter(markdown)?;
    let mut utf16 = Utf16Index::default();
    utf16.extend(&markdown[..raw.block_end]);
    Some(Frontmatter {
        span: utf16.span(0, raw.block_end),
        yaml: markdown[raw.yaml_start..raw.yaml_end].to_string(),
    })
}

/// Masks a leading YAML frontmatter block with ASCII spaces while preserving line breaks and exact
/// UTF-8 byte offsets for the rest of the document (so task checkbox byte offsets stay valid).
pub fn mask_frontmatter(markdown: &str) -> String {
    let Some(raw) = locate_frontmatter(markdown) else {
        return markdown.to_string();
    };
    let bytes = markdown.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    for &b in &bytes[..raw.block_end] {
        if b == b'\r' || b == b'\n' {
            out.push(b);
        } else {
            out.push(b' ');
        }
    }
    out.extend_from_slice(&bytes[raw.block_end..]);
    // Prefix consists exclusively of ASCII 0x20/0x0D/0x0A, and `raw.block_end` is a UTF-8 char
    // boundary, so `out` is always valid UTF-8.
    String::from_utf8(out).unwrap_or_else(|_| markdown.to_string())
}

/// Toggles a GFM task checkbox marker (`[ ]` / `[x]` / `[X]`) at `marker_byte_offset` in
/// `markdown`. Returns `markdown` unchanged if `marker_byte_offset` does not point at a valid
/// 3-byte task marker.
pub fn toggle_task_checkbox(markdown: &str, marker_byte_offset: usize, checked: bool) -> String {
    let bytes = markdown.as_bytes();
    let Some(end) = marker_byte_offset.checked_add(3) else {
        return markdown.to_string();
    };
    if end > bytes.len()
        || !markdown.is_char_boundary(marker_byte_offset)
        || !markdown.is_char_boundary(end)
    {
        return markdown.to_string();
    }
    if bytes[marker_byte_offset] != b'['
        || !matches!(bytes[marker_byte_offset + 1], b' ' | b'x' | b'X')
        || bytes[marker_byte_offset + 2] != b']'
    {
        return markdown.to_string();
    }
    let mut out = String::with_capacity(markdown.len());
    out.push_str(&markdown[..marker_byte_offset + 1]);
    out.push(if checked { 'x' } else { ' ' });
    out.push_str(&markdown[marker_byte_offset + 2..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_leading_frontmatter_preserving_byte_offsets() {
        let doc = "---\ntitle: 한글 문서\ntags: [a, b]\n---\n- [ ] task\n";
        let masked = mask_frontmatter(doc);
        assert_eq!(masked.len(), doc.len());
        let task_idx = doc.find("[ ]").unwrap();
        assert_eq!(&masked[task_idx..task_idx + 3], "[ ]");
        assert!(masked[..task_idx].trim().eq("-"));
        let fm = find_frontmatter(doc).expect("frontmatter");
        assert_eq!(fm.yaml, "title: 한글 문서\ntags: [a, b]");
        assert_eq!(
            &doc[fm.span.byte_start as usize..fm.span.byte_end as usize],
            "---\ntitle: 한글 문서\ntags: [a, b]\n---"
        );
    }

    #[test]
    fn handles_bom_dots_empty_and_unclosed_frontmatter() {
        let bom_doc = "\u{FEFF}---\na: 1\n...\nBody";
        let fm = find_frontmatter(bom_doc).expect("bom frontmatter");
        assert_eq!(fm.yaml, "a: 1");
        let masked = mask_frontmatter(bom_doc);
        assert_eq!(masked.len(), bom_doc.len());
        assert!(masked.ends_with("\nBody"));

        let empty = "---\n---\nBody";
        let fm = find_frontmatter(empty).expect("empty frontmatter");
        assert_eq!(fm.yaml, "");

        let unclosed = "---\ntitle: nope\nBody";
        assert!(find_frontmatter(unclosed).is_none());
        assert_eq!(mask_frontmatter(unclosed), unclosed);

        let not_leading = "Intro\n---\na: 1\n---\n";
        assert!(find_frontmatter(not_leading).is_none());
    }

    #[test]
    fn toggles_task_checkbox_safely() {
        let doc = "---\ntitle: plan\n---\n- [ ] first\n- [x] second\n";
        let off1 = doc.find("[ ]").unwrap();
        let off2 = doc.find("[x]").unwrap();
        assert_eq!(
            toggle_task_checkbox(doc, off1, true),
            "---\ntitle: plan\n---\n- [x] first\n- [x] second\n"
        );
        assert_eq!(
            toggle_task_checkbox(doc, off2, false),
            "---\ntitle: plan\n---\n- [ ] first\n- [ ] second\n"
        );
        // Invalid offset returns input unchanged.
        assert_eq!(toggle_task_checkbox(doc, 0, true), doc);
        assert_eq!(toggle_task_checkbox(doc, usize::MAX, true), doc);
    }
}
