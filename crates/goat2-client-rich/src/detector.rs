//! Canonical linear-time (`O(n)`) rich-fence and block detector (`mermaid`, `chart-json`,
//! `live-html`, `genui`, `diff`, `math`, `html`, `svg`, and generic code fences).
//!
//! Replaces `FenceOpenerScan.swift`, `ThreadRichFenceRoute.swift`, `RichBlockDetector.swift`,
//! and Android `features/richcontent/` scanners.

use goat2_client_markdown::NodeKind;
use serde::{Deserialize, Serialize};

/// Maximum character length kept for a parsed fence `title=` attribute.
pub const MAX_FENCE_TITLE_CHARS: usize = 200;

/// Leading indentation policy for fence opener scanning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FenceIndent {
    ThreeSpaces,
    ThreeJsWhitespace,
}

/// Parsed fenced-code opener line.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FenceOpener {
    pub marker: char,
    pub length: usize,
    pub info: String,
}

impl FenceOpener {
    /// Returns `true` when this fence line closes an open fence of `(expected_marker, min_length)`.
    pub fn closes(&self, expected_marker: char, min_length: usize) -> bool {
        self.marker == expected_marker
            && self.length >= min_length
            && self.info.bytes().all(|b| b == b' ' || b == b'\t')
    }

    /// Backtick fences cannot contain backticks in their info string (CommonMark 4.5).
    pub fn has_invalid_backtick_info(&self) -> bool {
        self.marker == '`' && self.info.contains('`')
    }
}

/// Canonical rich block kind parsed from a fence language tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RichBlockKind {
    Mermaid,
    ChartJson,
    LiveHtml,
    GenUi,
    Diff,
    Math,
    Html,
    Svg,
    Code,
}

impl RichBlockKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mermaid => "mermaid",
            Self::ChartJson => "chart-json",
            Self::LiveHtml => "live-html",
            Self::GenUi => "genui",
            Self::Diff => "diff",
            Self::Math => "math",
            Self::Html => "html",
            Self::Svg => "svg",
            Self::Code => "code",
        }
    }

    pub fn is_rich_visual(self) -> bool {
        !matches!(self, Self::Code)
    }
}

/// Renderer route chosen for a fenced block in chat feeds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RichFenceRoute {
    Chart,
    LiveHtml,
    GenUi,
    Mermaid,
    Diff,
    Math,
    Code,
}

/// Display layout mode parsed from fence info metadata (`mode=wide` / `wide` vs `inline`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RichBlockDisplayMode {
    #[default]
    Inline,
    Wide,
}

/// Metadata parsed from a rich fence info line (e.g. `live-html mode=wide compact title="Plan"`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RichFenceMetadata {
    pub display_mode: RichBlockDisplayMode,
    pub compact: bool,
    pub title: Option<String>,
}

/// Detected rich block in document order.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectedRichBlock {
    pub id: String,
    pub kind: RichBlockKind,
    pub language_tag: String,
    pub meta: RichFenceMetadata,
    pub raw_content: String,
    pub is_closed: bool,
    pub start_line: usize,
    pub end_line: usize,
    pub source_byte_offset: usize,
}

/// Interleaved plain markdown and rich block segments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum RichDocumentSegment {
    Markdown { id: String, text: String },
    RichBlock(DetectedRichBlock),
}

/// ECMAScript WhiteSpace + LineTerminator set (matches JS `\s` and `String.prototype.trim`).
pub fn is_js_whitespace(ch: char) -> bool {
    matches!(
        ch as u32,
        0x09..=0x0D
            | 0x20
            | 0xA0
            | 0x1680
            | 0x2000..=0x200A
            | 0x2028
            | 0x2029
            | 0x202F
            | 0x205F
            | 0x3000
            | 0xFEFF
    )
}

/// Trims leading and trailing ECMAScript whitespace.
pub fn js_trim(input: &str) -> &str {
    input.trim_matches(is_js_whitespace)
}

/// Strips CommonMark blockquote prefixes (`>` with up to 3 leading spaces) one level at a time.
pub fn strip_blockquote_prefix(line: &str) -> (usize, &str) {
    let mut rest = line;
    let mut depth = 0usize;
    loop {
        let mut spaces = 0usize;
        let bytes = rest.as_bytes();
        while spaces < 3 && spaces < bytes.len() && bytes[spaces] == b' ' {
            spaces += 1;
        }
        let candidate = &rest[spaces..];
        let Some(after_gt) = candidate.strip_prefix('>') else {
            return (depth, if depth == 0 { line } else { rest });
        };
        depth += 1;
        rest = after_gt
            .strip_prefix(' ')
            .or_else(|| after_gt.strip_prefix('\t'))
            .unwrap_or(after_gt);
    }
}

/// Linear-time scalar scanner for fenced code openers (port of `FenceOpenerScan.swift`).
pub fn parse_fence_opener(line: &str, indent: FenceIndent, forbidden: &str) -> Option<FenceOpener> {
    let mut chars = line.char_indices().peekable();
    let mut leading = 0usize;
    while let Some(&(_, ch)) = chars.peek() {
        let allowed = match indent {
            FenceIndent::ThreeSpaces => ch == ' ' && leading < 3,
            FenceIndent::ThreeJsWhitespace => leading < 3 && is_js_whitespace(ch),
        };
        if !allowed {
            break;
        }
        leading += 1;
        chars.next();
    }

    let &(_, marker) = chars.peek()?;
    if marker != '`' && marker != '~' {
        return None;
    }

    let mut length = 0usize;
    let mut info_start = line.len();
    while let Some(&(idx, ch)) = chars.peek() {
        if ch == marker {
            length += 1;
            chars.next();
            info_start = idx + ch.len_utf8();
        } else {
            info_start = idx;
            break;
        }
    }
    if length < 3 {
        return None;
    }

    let info = &line[info_start..];
    if !forbidden.is_empty() && info.chars().any(|c| forbidden.contains(c)) {
        return None;
    }

    Some(FenceOpener {
        marker,
        length,
        info: info.to_owned(),
    })
}

/// Extracts the first whitespace-delimited language word from a fence info string.
pub fn fence_language(info: Option<&str>) -> Option<String> {
    let raw = info?;
    let trimmed = js_trim(raw);
    let first = trimmed.split(is_js_whitespace).next()?;
    if first.is_empty() {
        None
    } else {
        Some(first.to_owned())
    }
}

/// Classifies a normalized fence language tag into its canonical [`RichBlockKind`].
pub fn classify_fence_language(raw_language: &str) -> RichBlockKind {
    let normalized: String = js_trim(raw_language)
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c == '_' { '-' } else { c })
        .collect();
    match normalized.as_str() {
        "chart-json" | "chartjson" | "chart" => RichBlockKind::ChartJson,
        "live-html" | "livehtml" => RichBlockKind::LiveHtml,
        "genui" | "interactive-card" => RichBlockKind::GenUi,
        "mermaid" => RichBlockKind::Mermaid,
        "diff" | "patch" => RichBlockKind::Diff,
        "math" | "latex" | "tex" => RichBlockKind::Math,
        "html" | "html-render" => RichBlockKind::Html,
        "svg" => RichBlockKind::Svg,
        _ => RichBlockKind::Code,
    }
}

/// Chooses the chat feed renderer route for a fenced block (matching `ThreadRichFenceRoute.swift`
/// and Android `RichFenceBlock.kt`).
pub fn route_rich_fence(
    info: Option<&str>,
    is_closed: bool,
    math_enabled: bool,
    genui_budgeted: bool,
) -> RichFenceRoute {
    let Some(lang) = fence_language(info) else {
        return RichFenceRoute::Code;
    };
    match classify_fence_language(&lang) {
        RichBlockKind::ChartJson => RichFenceRoute::Chart,
        RichBlockKind::LiveHtml => RichFenceRoute::LiveHtml,
        RichBlockKind::GenUi => {
            if genui_budgeted {
                RichFenceRoute::GenUi
            } else {
                RichFenceRoute::Code
            }
        }
        RichBlockKind::Mermaid => {
            if is_closed {
                RichFenceRoute::Mermaid
            } else {
                RichFenceRoute::Code
            }
        }
        RichBlockKind::Diff => RichFenceRoute::Diff,
        RichBlockKind::Math => {
            if is_closed && math_enabled {
                RichFenceRoute::Math
            } else {
                RichFenceRoute::Code
            }
        }
        RichBlockKind::Html | RichBlockKind::Svg | RichBlockKind::Code => RichFenceRoute::Code,
    }
}

/// Linear-time (`O(n)`) metadata parser for rich fence info lines (zero backtracking).
pub fn parse_fence_metadata(raw_meta: &str) -> RichFenceMetadata {
    let trimmed = js_trim(raw_meta);
    if trimmed.is_empty() {
        return RichFenceMetadata::default();
    }

    let mut display_mode = RichBlockDisplayMode::Inline;
    let mut compact = false;
    let mut title: Option<String> = None;

    let bytes = trimmed.as_bytes();
    let mut pos = 0usize;
    while pos < trimmed.len() {
        // Skip JS whitespace.
        while pos < trimmed.len() {
            let ch = trimmed[pos..].chars().next().unwrap_or(' ');
            if is_js_whitespace(ch) {
                pos += ch.len_utf8();
            } else {
                break;
            }
        }
        if pos >= trimmed.len() {
            break;
        }

        // Read key or bare token until whitespace or `=`.
        let tok_start = pos;
        while pos < trimmed.len() {
            let ch = trimmed[pos..].chars().next().unwrap_or(' ');
            if is_js_whitespace(ch) || ch == '=' {
                break;
            }
            pos += ch.len_utf8();
        }
        let key = &trimmed[tok_start..pos];

        if pos < bytes.len() && bytes[pos] == b'=' {
            pos += 1; // consume '='
            let value = if pos < bytes.len() && (bytes[pos] == b'"' || bytes[pos] == b'\'') {
                let quote = bytes[pos];
                pos += 1;
                let val_start = pos;
                let mut closed = false;
                while pos < bytes.len() {
                    if bytes[pos] == quote {
                        closed = true;
                        break;
                    }
                    pos += 1;
                }
                let slice = &trimmed[val_start..pos];
                if closed {
                    pos += 1;
                }
                slice
            } else {
                let val_start = pos;
                while pos < trimmed.len() {
                    let ch = trimmed[pos..].chars().next().unwrap_or(' ');
                    if is_js_whitespace(ch) {
                        break;
                    }
                    pos += ch.len_utf8();
                }
                &trimmed[val_start..pos]
            };

            if key.eq_ignore_ascii_case("mode") && value.eq_ignore_ascii_case("wide") {
                display_mode = RichBlockDisplayMode::Wide;
            } else if key.eq_ignore_ascii_case("compact")
                && (value.eq_ignore_ascii_case("true") || value == "1")
            {
                compact = true;
            } else if key.eq_ignore_ascii_case("title") && title.is_none() {
                let cleaned = js_trim(value);
                if !cleaned.is_empty() {
                    let capped: String = cleaned.chars().take(MAX_FENCE_TITLE_CHARS).collect();
                    title = Some(capped);
                }
            }
        } else if key.eq_ignore_ascii_case("wide") {
            display_mode = RichBlockDisplayMode::Wide;
        } else if key.eq_ignore_ascii_case("compact") {
            compact = true;
        }
    }

    RichFenceMetadata {
        display_mode,
        compact,
        title,
    }
}

/// Returns `true` when `markdown` ends inside a fenced block that has not closed yet.
pub fn ends_inside_open_fence(markdown: &str) -> bool {
    let mut open: Option<(char, usize)> = None;
    for raw_line in markdown.split('\n') {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let Some(fence) =
            parse_fence_opener(line, FenceIndent::ThreeSpaces, "\n\r\u{2028}\u{2029}")
        else {
            continue;
        };
        if let Some((marker, min_len)) = open {
            if fence.marker == marker
                && fence.length >= min_len
                && fence.info.chars().all(is_js_whitespace)
            {
                open = None;
            }
        } else {
            open = Some((fence.marker, fence.length));
        }
    }
    open.is_some()
}

/// Splits `markdown` into interleaved plain markdown and detected rich blocks in document order.
pub fn extract_rich_segments(markdown: &str) -> Vec<RichDocumentSegment> {
    if markdown.is_empty() {
        return Vec::new();
    }

    let mut lines: Vec<(&str, usize)> = Vec::new();
    let mut offset = 0usize;
    for part in markdown.split('\n') {
        let clean = part.strip_suffix('\r').unwrap_or(part);
        lines.push((clean, offset));
        offset += part.len() + 1;
    }

    let mut segments: Vec<RichDocumentSegment> = Vec::new();
    let mut md_buf: Vec<&str> = Vec::new();
    let mut segment_counter = 0usize;

    let flush_markdown =
        |buf: &mut Vec<&str>, segs: &mut Vec<RichDocumentSegment>, counter: &mut usize| {
            if buf.is_empty() {
                return;
            }
            let text = buf.join("\n");
            buf.clear();
            if !js_trim(&text).is_empty() {
                segs.push(RichDocumentSegment::Markdown {
                    id: format!("md-{}", *counter),
                    text,
                });
                *counter += 1;
            }
        };

    let mut idx = 0usize;
    while idx < lines.len() {
        let (line, line_offset) = lines[idx];
        if let Some(opener) = parse_fence_opener(line, FenceIndent::ThreeSpaces, "\r\n")
            && !opener.has_invalid_backtick_info()
        {
            let info_trimmed = js_trim(&opener.info);
            let (lang, meta_str) = split_lang_and_meta(info_trimmed);
            let kind = classify_fence_language(lang);

            if kind.is_rich_visual() {
                flush_markdown(&mut md_buf, &mut segments, &mut segment_counter);
                let start_line = idx;
                let mut content_lines: Vec<&str> = Vec::new();
                let mut is_closed = false;
                idx += 1;
                while idx < lines.len() {
                    let candidate = lines[idx].0;
                    if is_closing_fence(candidate, opener.marker, opener.length) {
                        is_closed = true;
                        break;
                    }
                    content_lines.push(candidate);
                    idx += 1;
                }
                let end_line = if is_closed {
                    idx
                } else {
                    lines.len().saturating_sub(1).max(start_line)
                };
                segments.push(RichDocumentSegment::RichBlock(DetectedRichBlock {
                    id: format!("rich-{segment_counter}-{}", kind.as_str()),
                    kind,
                    language_tag: lang.to_owned(),
                    meta: parse_fence_metadata(meta_str),
                    raw_content: content_lines.join("\n"),
                    is_closed,
                    start_line,
                    end_line,
                    source_byte_offset: line_offset,
                }));
                segment_counter += 1;
                if is_closed {
                    idx += 1;
                }
                continue;
            } else {
                // Non-rich code fence: consume whole fence verbatim into markdown buffer so nested
                // triple backticks inside code examples are never mistaken for rich blocks.
                md_buf.push(line);
                idx += 1;
                while idx < lines.len() {
                    let inner = lines[idx].0;
                    md_buf.push(inner);
                    if is_closing_fence(inner, opener.marker, opener.length) {
                        idx += 1;
                        break;
                    }
                    idx += 1;
                }
                continue;
            }
        }

        md_buf.push(line);
        idx += 1;
    }

    flush_markdown(&mut md_buf, &mut segments, &mut segment_counter);
    segments
}

/// Returns all detected rich visual blocks in document order.
pub fn detect_rich_blocks(markdown: &str) -> Vec<DetectedRichBlock> {
    extract_rich_segments(markdown)
        .into_iter()
        .filter_map(|seg| match seg {
            RichDocumentSegment::RichBlock(block) => Some(block),
            RichDocumentSegment::Markdown { .. } => None,
        })
        .collect()
}

/// Classifies all fenced code blocks produced by `goat2_client_markdown::parse`.
pub fn detect_rich_kinds_from_markdown_blocks(markdown: &str) -> Vec<(RichBlockKind, bool)> {
    let blocks = goat2_client_markdown::parse(markdown);
    let mut out = Vec::new();
    for block in blocks {
        for node in block.nodes {
            if let NodeKind::CodeBlock {
                fenced: true,
                fence_closed,
                language,
                ..
            } = node.kind
            {
                let kind = classify_fence_language(language.as_deref().unwrap_or(""));
                out.push((kind, fence_closed));
            }
        }
    }
    out
}

fn split_lang_and_meta(info: &str) -> (&str, &str) {
    if let Some(ws_idx) = info.find(is_js_whitespace) {
        (&info[..ws_idx], js_trim(&info[ws_idx..]))
    } else {
        (info, "")
    }
}

fn is_closing_fence(line: &str, marker: char, min_length: usize) -> bool {
    parse_fence_opener(line, FenceIndent::ThreeSpaces, "\r\n")
        .is_some_and(|closer| closer.closes(marker, min_length))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_fence_openers_and_blockquote_prefixes_in_linear_time() {
        let opener = parse_fence_opener(
            "   ````live-html mode=wide title=\"Build Matrix\"",
            FenceIndent::ThreeSpaces,
            "\r\n",
        )
        .unwrap();
        assert_eq!(opener.marker, '`');
        assert_eq!(opener.length, 4);
        assert!(opener.info.starts_with("live-html"));
        assert!(!opener.has_invalid_backtick_info());

        // 4 spaces is indented code, not a fence opener.
        assert!(parse_fence_opener("    ```rust", FenceIndent::ThreeSpaces, "").is_none());

        let closer = parse_fence_opener("  ````   ", FenceIndent::ThreeSpaces, "").unwrap();
        assert!(closer.closes('`', 4));
        assert!(!closer.closes('`', 5));
        assert!(!closer.closes('~', 4));

        assert_eq!(strip_blockquote_prefix("> > ```mermaid"), (2, "```mermaid"));
    }

    #[test]
    fn routes_rich_fences_with_streaming_and_budget_gates() {
        assert_eq!(
            route_rich_fence(Some("chart-json"), false, true, true),
            RichFenceRoute::Chart
        );
        assert_eq!(
            route_rich_fence(Some("live-html title=\"Viz\""), false, true, true),
            RichFenceRoute::LiveHtml
        );
        assert_eq!(
            route_rich_fence(Some("mermaid"), false, true, true),
            RichFenceRoute::Code
        );
        assert_eq!(
            route_rich_fence(Some("mermaid"), true, true, true),
            RichFenceRoute::Mermaid
        );
        assert_eq!(
            route_rich_fence(Some("math"), false, true, true),
            RichFenceRoute::Code
        );
        assert_eq!(
            route_rich_fence(Some("math"), true, false, true),
            RichFenceRoute::Code
        );
        assert_eq!(
            route_rich_fence(Some("math"), true, true, true),
            RichFenceRoute::Math
        );
        assert_eq!(
            route_rich_fence(Some("genui"), true, true, true),
            RichFenceRoute::GenUi
        );
        assert_eq!(
            route_rich_fence(Some("interactive-card"), true, true, false),
            RichFenceRoute::Code
        );
        assert_eq!(
            route_rich_fence(Some("diff"), true, true, true),
            RichFenceRoute::Diff
        );
        assert_eq!(
            route_rich_fence(Some("html"), true, true, true),
            RichFenceRoute::Code
        );
    }

    #[test]
    fn extracts_interleaved_segments_and_metadata() {
        let md = "Intro prose.\n\n```live-html mode=wide compact title=\"Deploy Plan\"\n<div>ok</div>\n```\n\n```rust\nfn main() {}\n```\n\n```mermaid\ngraph TD; A-->B;\n";
        let segments = extract_rich_segments(md);
        assert_eq!(segments.len(), 4);
        assert!(ends_inside_open_fence(md));

        let blocks = detect_rich_blocks(md);
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].kind, RichBlockKind::LiveHtml);
        assert!(blocks[0].is_closed);
        assert_eq!(blocks[0].meta.display_mode, RichBlockDisplayMode::Wide);
        assert!(blocks[0].meta.compact);
        assert_eq!(blocks[0].meta.title.as_deref(), Some("Deploy Plan"));

        assert_eq!(blocks[1].kind, RichBlockKind::Mermaid);
        assert!(!blocks[1].is_closed);

        let from_md = detect_rich_kinds_from_markdown_blocks(md);
        assert_eq!(
            from_md,
            vec![
                (RichBlockKind::LiveHtml, true),
                (RichBlockKind::Code, true),
                (RichBlockKind::Mermaid, false),
            ]
        );
    }
}
