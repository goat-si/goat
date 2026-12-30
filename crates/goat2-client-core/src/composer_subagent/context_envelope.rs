//! Closed-fence/inline-code scanner and `<goat_context version="1">` capability envelope
//! expander, display extractor, draft collapser, and preview stripper.

use std::collections::HashSet;

use super::context_links::{ComposerLinkTarget, parse_context_link};
use super::context_serializer::{
    CONTEXT_ENVELOPE_CLOSE, CONTEXT_ENVELOPE_OPEN, ComposerCapabilityKind, ExtractedGoatContext,
};

/// Longest link label, in UTF-16 units as the web and phones count it (`composerContextReferences.ts`).
const MAX_LINK_LABEL_UTF16: usize = 512;

#[derive(Debug, Clone, Copy)]
pub(super) struct ByteRange {
    pub(super) start: usize,
    pub(super) end: usize,
}

struct LineSpan<'a> {
    pub(super) start: usize,
    pub(super) end: usize,
    content: &'a str,
}

fn split_line_spans(text: &str) -> Vec<LineSpan<'_>> {
    let mut spans = Vec::new();
    let mut start = 0usize;
    let bytes = text.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'\n' {
            let content_end = if i > start && bytes[i - 1] == b'\r' {
                i - 1
            } else {
                i
            };
            spans.push(LineSpan {
                start,
                end: i + 1,
                content: &text[start..content_end],
            });
            start = i + 1;
        }
    }
    if start <= text.len() {
        let content_end = if text.len() > start && bytes[text.len() - 1] == b'\r' {
            text.len() - 1
        } else {
            text.len()
        };
        spans.push(LineSpan {
            start,
            end: text.len(),
            content: &text[start..content_end],
        });
    }
    spans
}

fn parse_fence_opener(line: &str) -> Option<(u8, usize, &str)> {
    let bytes = line.as_bytes();
    let mut p = 0usize;
    while p < bytes.len() && matches!(bytes[p], b' ' | b'\t' | b'>') {
        p += 1;
    }
    let &marker @ (b'`' | b'~') = bytes.get(p)? else {
        return None;
    };
    let mut run = 0usize;
    while p + run < bytes.len() && bytes[p + run] == marker {
        run += 1;
    }
    if run < 3 {
        return None;
    }
    let info = &line[p + run..];
    if marker == b'`' && info.contains('`') {
        return None;
    }
    Some((marker, run, info))
}

fn is_fence_closer(line: &str, marker: u8, min_len: usize) -> bool {
    let bytes = line.as_bytes();
    let mut p = 0usize;
    while p < bytes.len() && matches!(bytes[p], b' ' | b'\t' | b'>') {
        p += 1;
    }
    let mut run = 0usize;
    while p + run < bytes.len() && bytes[p + run] == marker {
        run += 1;
    }
    run >= min_len && bytes[p + run..].iter().all(|b| matches!(b, b' ' | b'\t'))
}

fn find_closed_fenced_code_ranges(text: &str) -> Vec<ByteRange> {
    if !text.contains("```") && !text.contains("~~~") {
        return Vec::new();
    }
    let lines = split_line_spans(text);
    let mut ranges = Vec::new();
    let mut i = 0usize;
    while i < lines.len() {
        if let Some((marker, run, _)) = parse_fence_opener(lines[i].content) {
            let mut close_idx = None;
            for (j, close_line) in lines.iter().enumerate().skip(i + 1) {
                if is_fence_closer(close_line.content, marker, run) {
                    close_idx = Some(j);
                    break;
                }
            }
            if let Some(ci) = close_idx {
                ranges.push(ByteRange {
                    start: lines[i].start,
                    end: lines[ci].end,
                });
                i = ci + 1;
                continue;
            }
        }
        i += 1;
    }
    ranges
}

fn tick_run_end(bytes: &[u8], start: usize) -> usize {
    let run = bytes[start..].iter().take_while(|b| **b == b'`').count();
    start + run
}

fn push_inline_code_ranges(text: &str, start: usize, end: usize, out: &mut Vec<ByteRange>) {
    let bytes = &text.as_bytes()[..end];
    let mut pos = start;
    while pos < end {
        if bytes[pos] != b'`' {
            pos += 1;
            continue;
        }
        let tick_end = tick_run_end(bytes, pos);
        let mut search = tick_end;
        let mut close_end = None;
        while search < end {
            if bytes[search..].starts_with(b"\n\n") || bytes[search..].starts_with(b"\n\r\n") {
                break;
            }
            if bytes[search] != b'`' {
                search += 1;
                continue;
            }
            let run_end = tick_run_end(bytes, search);
            if run_end - search == tick_end - pos {
                close_end = Some(run_end);
                break;
            }
            search = run_end;
        }
        if let Some(end) = close_end {
            out.push(ByteRange { start: pos, end });
        }
        pos = close_end.unwrap_or(tick_end);
    }
}

/// The closed fences and code spans of a text, in order.
pub(super) fn closed_code_ranges(text: &str) -> Vec<ByteRange> {
    let mut ranges = Vec::new();
    let mut cursor = 0usize;
    for fence in find_closed_fenced_code_ranges(text) {
        push_inline_code_ranges(text, cursor, fence.start, &mut ranges);
        cursor = fence.end;
        ranges.push(fence);
    }
    push_inline_code_ranges(text, cursor, text.len(), &mut ranges);
    ranges
}

fn replace_outside_code(text: &str, mut replace_segment: impl FnMut(&str) -> String) -> String {
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    for code in closed_code_ranges(text) {
        if code.start > cursor {
            out.push_str(&replace_segment(&text[cursor..code.start]));
        }
        out.push_str(&text[code.start..code.end]);
        cursor = code.end;
    }
    if cursor < text.len() {
        out.push_str(&replace_segment(&text[cursor..]));
    }
    out
}

pub(super) struct ContextLink {
    pub(super) range: ByteRange,
    /// The name the link shows, without its escapes and the words its form adds.
    pub(super) label: String,
    pub(super) target: ComposerLinkTarget,
    pub(super) is_image: bool,
}

impl ContextLink {
    /// The turn capability this chip asks for.
    pub(super) fn capability(&self) -> Option<ComposerCapabilityKind> {
        match &self.target {
            ComposerLinkTarget::Context { kind, context_id }
                if !self.is_image && (kind == "capability" || kind == "phone-capability") =>
            {
                ComposerCapabilityKind::from_context_id(context_id)
            }
            _ => None,
        }
    }
}

struct MarkdownLink<'a> {
    range: ByteRange,
    label: &'a str,
    href: &'a str,
    is_image: bool,
}

/// The inline links of a text. A link is code when code covers its opening bracket or its destination. A title may hold
/// a code span.
fn scan_markdown_links(text: &str) -> Vec<MarkdownLink<'_>> {
    let mut links = Vec::new();
    if !text.contains("](") {
        return links;
    }
    let code = closed_code_ranges(text);
    let in_code = |start: usize, end: usize| {
        let next = code.partition_point(|range| range.end <= start);
        code.get(next).is_some_and(|range| range.start < end)
    };
    let mut pos = 0usize;
    while let Some(open) = text[pos..].find('[').map(|at| pos + at) {
        pos = open + 1;
        let Some(close) = text[pos..].find(['[', ']', '\n']).map(|at| pos + at) else {
            break;
        };
        let label = &text[pos..close];
        pos = close;
        // `[Title](<goat-thread://v1/id>)` wraps an id that holds parentheses.
        let (href_start, closer) = if text[close..].starts_with("](<") {
            (close + 3, ">)")
        } else if text[close..].starts_with("](") {
            (close + 2, ")")
        } else {
            continue;
        };
        let Some(href_end) = text[href_start..].find(closer).map(|at| href_start + at) else {
            continue;
        };
        let href = &text[href_start..href_end];
        let end = href_end + closer.len();
        if href.contains(['[', '\n']) || in_code(open, open + 1) || in_code(close, end) {
            continue;
        }
        let is_image = text[..open].ends_with('!');
        let start = open - usize::from(is_image);
        links.push(MarkdownLink {
            range: ByteRange { start, end },
            label,
            href,
            is_image,
        });
        pos = end;
    }
    links
}

/// The code and the links of a text, where a typed `@name` is no mention.
pub(super) fn quoted_ranges(text: &str) -> Vec<ByteRange> {
    let mut ranges = closed_code_ranges(text);
    ranges.extend(scan_markdown_links(text).iter().map(|link| link.range));
    ranges
}

pub(super) fn scan_context_links(text: &str) -> Vec<ContextLink> {
    scan_markdown_links(text)
        .into_iter()
        .filter(|link| link.label.encode_utf16().count() <= MAX_LINK_LABEL_UTF16)
        .filter_map(|link| {
            let (target, label) = parse_context_link(link.label, link.href)?;
            Some(ContextLink {
                range: link.range,
                label,
                target,
                is_image: link.is_image,
            })
        })
        .collect()
}

/// Rewrites context links outside code. A link stays as written where `replace` gives nothing.
pub(super) fn rewrite_context_links(
    text: &str,
    mut replace: impl FnMut(&ContextLink) -> Option<String>,
) -> String {
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    for link in scan_context_links(text) {
        if let Some(replacement) = replace(&link) {
            out.push_str(&text[cursor..link.range.start]);
            out.push_str(&replacement);
            cursor = link.range.end;
        }
    }
    out.push_str(&text[cursor..]);
    out
}

/// Adds the trailing `<goat_context version="1">` block. Entries join a block the text already ends with, since readers only
/// look at the last one.
pub(super) fn with_context_envelope(mut body: String, mut entries: Vec<String>) -> String {
    let block = body
        .strip_suffix(CONTEXT_ENVELOPE_CLOSE)
        .and_then(|rest| rest.rfind(CONTEXT_ENVELOPE_OPEN))
        .filter(|at| *at == 0 || body[..*at].ends_with('\n'));
    if let Some(block) = block {
        entries.retain(|entry| !body[block..].contains(entry.as_str()));
    }
    if entries.is_empty() {
        return body;
    }
    let entries = entries.join("\n");
    if block.is_some() {
        body.truncate(body.len() - CONTEXT_ENVELOPE_CLOSE.len());
        return format!("{body}{entries}\n{CONTEXT_ENVELOPE_CLOSE}");
    }
    let gap = if body.is_empty() { "" } else { "\n\n" };
    format!("{body}{gap}{CONTEXT_ENVELOPE_OPEN}\n{entries}\n{CONTEXT_ENVELOPE_CLOSE}")
}

/// Expands capability chips (`[@Browser](capability:browser)`, `[@Computer](capability:computer-use)`,
/// `[@Phone](capability:phone)`, and `goat-context://v1/(capability|phone-capability)/...`) outside
/// fenced and inline code into canonical provider markers + trailing `<goat_context version="1">`.
pub fn expand_capability_chips_for_send(text: &str) -> String {
    let mut caps: Vec<ComposerCapabilityKind> = Vec::new();
    let body = rewrite_context_links(text, |link| {
        let cap = link.capability()?;
        if !caps.contains(&cap) {
            caps.push(cap);
        }
        Some(cap.provider_marker().to_owned())
    });
    let entries = caps.iter().map(|c| c.xml_entry().to_owned()).collect();
    with_context_envelope(body, entries)
}

struct ParsedEnvelopeEntry<'a> {
    raw: &'a str,
    capability: Option<ComposerCapabilityKind>,
}

fn extract_attr<'a>(header: &'a str, attr: &str) -> Option<&'a str> {
    let needle = format!("{attr}=\"");
    let mut offset = 0usize;
    while let Some(rel) = header[offset..].find(&needle) {
        let match_pos = offset + rel;
        let boundary_ok = match_pos == 0
            || header.as_bytes()[match_pos - 1].is_ascii_whitespace()
            || header.as_bytes()[match_pos - 1] == b'<';
        if boundary_ok {
            let start = match_pos + needle.len();
            let end = header[start..].find('"')? + start;
            return Some(&header[start..end]);
        }
        offset = match_pos + 1;
    }
    None
}

fn parse_envelope_entries(inner: &str) -> Option<Vec<ParsedEnvelopeEntry<'_>>> {
    let mut entries = Vec::new();
    let bytes = inner.as_bytes();
    let mut pos = 0usize;
    while pos < bytes.len() {
        while pos < bytes.len() && matches!(bytes[pos], b'\n' | b'\r') {
            pos += 1;
        }
        if pos >= bytes.len() {
            break;
        }
        if !inner[pos..].starts_with("<context ") {
            return None;
        }
        let tag_end = inner[pos..].find('>')? + pos;
        let header = &inner[pos..=tag_end];
        let is_self_closing = header.ends_with("/>");
        let kind = extract_attr(header, "kind").unwrap_or("");
        let id = extract_attr(header, "id").unwrap_or("");

        let entry_end = if is_self_closing {
            tag_end + 1
        } else {
            let close_tag = "</context>";
            let close_idx = inner[tag_end + 1..].find(close_tag)? + tag_end + 1;
            close_idx + close_tag.len()
        };

        let capability = if !is_self_closing && kind == "capability" {
            ComposerCapabilityKind::from_context_id(id)
        } else {
            None
        };

        entries.push(ParsedEnvelopeEntry {
            raw: &inner[pos..entry_end],
            capability,
        });
        pos = entry_end;
    }
    (!entries.is_empty()).then_some(entries)
}

fn is_trailing_review_comments_only(after_close: &str) -> bool {
    let mut rest = after_close.trim();
    while !rest.is_empty() {
        if !rest.starts_with("<review_comment") {
            return false;
        }
        let Some(gt) = rest.find('>') else {
            return false;
        };
        let close = "</review_comment>";
        let Some(end_rel) = rest[gt + 1..].find(close) else {
            return false;
        };
        rest = rest[gt + 1 + end_rel + close.len()..].trim();
    }
    true
}

fn replace_provider_capability_markers(
    segment: &str,
    allowed: &HashSet<ComposerCapabilityKind>,
    matched: &mut HashSet<ComposerCapabilityKind>,
    order: &mut Vec<ComposerCapabilityKind>,
) -> String {
    let mut out = String::with_capacity(segment.len());
    let mut pos = 0usize;
    while pos < segment.len() {
        let Some(rel_start) = segment[pos..].find("[Capability: ") else {
            out.push_str(&segment[pos..]);
            break;
        };
        let start = pos + rel_start;
        out.push_str(&segment[pos..start]);
        let rest = &segment[start..];
        let Some(end_rel) = rest.find(']') else {
            out.push_str(rest);
            break;
        };
        let candidate = &rest[..=end_rel];
        // Desktop forbids nested `[` inside the capability label (`[^[\];\n]*`): if another `[`
        // appears before `]`, advance to it so leading prose isn't swallowed.
        if let Some(inner_open) = candidate[1..].find('[') {
            out.push_str(&candidate[..1 + inner_open]);
            pos = start + 1 + inner_open;
            continue;
        }
        if !candidate.contains('\n')
            && let Some(ref_idx) = candidate.find("; ref=")
        {
            let id = &candidate[ref_idx + "; ref=".len()..candidate.len() - 1];
            if let Some(cap) = ComposerCapabilityKind::from_context_id(id)
                && allowed.contains(&cap)
            {
                if matched.insert(cap) {
                    order.push(cap);
                }
                out.push_str(cap.display_markdown());
                pos = start + end_rel + 1;
                continue;
            }
        }
        out.push_str(candidate);
        pos = start + end_rel + 1;
    }
    out
}

/// Extracts recognized `<goat_context version="1">` capability entries and inline provider markers
/// into clean display text with canonical `goat-context://v1/...` links (including
/// `goat-context://v1/phone-capability/capability_phone`), preserving non-capability XML entries
/// and code blocks (`composerCapabilityContext.ts:327-416`).
pub fn extract_goat_context_for_display(text: &str) -> Option<ExtractedGoatContext> {
    let open_idx = text.rfind(CONTEXT_ENVELOPE_OPEN)?;
    if open_idx > 0 && text.as_bytes()[open_idx - 1] != b'\n' {
        return None;
    }
    let after_open = open_idx + CONTEXT_ENVELOPE_OPEN.len();
    let close_idx = text[after_open..].find(CONTEXT_ENVELOPE_CLOSE)? + after_open;
    let after_close = &text[close_idx + CONTEXT_ENVELOPE_CLOSE.len()..];
    if !is_trailing_review_comments_only(after_close) {
        return None;
    }

    let inner = &text[after_open..close_idx];
    if !(inner.starts_with('\n') || inner.starts_with("\r\n")) || !inner.ends_with('\n') {
        return None;
    }
    let entries = parse_envelope_entries(inner)?;
    let envelope_caps: HashSet<ComposerCapabilityKind> =
        entries.iter().filter_map(|e| e.capability).collect();
    if envelope_caps.is_empty() {
        return None;
    }

    let mut body_end = open_idx;
    if text[..body_end].ends_with("\r\n\r\n") {
        body_end -= 4;
    } else if text[..body_end].ends_with("\n\n") {
        body_end -= 2;
    } else if text[..body_end].ends_with('\n') {
        body_end -= 1;
    }
    let body = &text[..body_end];

    let mut matched = HashSet::new();
    let mut order = Vec::new();
    let replaced_body = replace_outside_code(body, |segment| {
        replace_provider_capability_markers(segment, &envelope_caps, &mut matched, &mut order)
    });
    if matched.is_empty() {
        return None;
    }

    let remaining: Vec<&str> = entries
        .iter()
        .filter(|e| e.capability.is_none_or(|c| !matched.contains(&c)))
        .map(|e| e.raw)
        .collect();

    let trailing = after_close.trim();
    let mut result = replaced_body;
    if !remaining.is_empty() {
        let rebuilt = format!(
            "{CONTEXT_ENVELOPE_OPEN}\n{}\n{CONTEXT_ENVELOPE_CLOSE}",
            remaining.join("\n")
        );
        result = if result.is_empty() {
            rebuilt
        } else {
            format!("{result}\n\n{rebuilt}")
        };
    }
    if !trailing.is_empty() {
        result = if result.is_empty() {
            trailing.to_owned()
        } else {
            format!("{result}\n\n{trailing}")
        };
    }

    Some(ExtractedGoatContext {
        text: result,
        capabilities: order,
    })
}

/// Collapses provider `<goat_context version="1">` text or display `goat-context://v1/...` links
/// back into editable composer draft markdown (`[@Browser](capability:browser)`,
/// `[@Computer](capability:computer-use)`, `[@Phone](capability:phone)`).
pub fn collapse_goat_context_for_draft(text: &str) -> String {
    let base = extract_goat_context_for_display(text).map_or_else(|| text.to_owned(), |e| e.text);
    if !base.contains("](goat-context://v1/") && !base.contains("](t3-context://v1/") {
        return base;
    }
    rewrite_context_links(&base, |link| {
        link.capability().map(|c| c.draft_markdown().to_owned())
    })
}

/// Strips trailing `<goat_context version="1">...</goat_context>` envelope for clean message
/// previews without mutating fenced code blocks.
pub fn strip_goat_context_envelope(text: &str) -> String {
    if let Some(extracted) = extract_goat_context_for_display(text) {
        return extracted.text;
    }
    let Some(open_idx) = text.rfind(CONTEXT_ENVELOPE_OPEN) else {
        return text.to_owned();
    };
    if open_idx > 0 && text.as_bytes()[open_idx - 1] != b'\n' {
        return text.to_owned();
    }
    let after_open = open_idx + CONTEXT_ENVELOPE_OPEN.len();
    let Some(close_rel) = text[after_open..].find(CONTEXT_ENVELOPE_CLOSE) else {
        return text.to_owned();
    };
    let close_idx = after_open + close_rel;
    let fences = find_closed_fenced_code_ranges(text);
    if fences
        .iter()
        .any(|f| open_idx >= f.start && open_idx < f.end)
    {
        return text.to_owned();
    }
    let after_close = text[close_idx + CONTEXT_ENVELOPE_CLOSE.len()..].trim();
    let body = text[..open_idx].trim_end_matches(['\r', '\n']);
    if after_close.is_empty() {
        body.to_owned()
    } else if body.is_empty() {
        after_close.to_owned()
    } else {
        format!("{body}\n\n{after_close}")
    }
}
