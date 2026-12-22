//! Closed-fence/inline-code scanner and `<goat_context version="1">` capability envelope
//! expander, display extractor, draft collapser, and preview stripper.

use std::collections::HashSet;

use goat2_contracts::context::MAX_CONTEXT_ID_CHARS;

use super::context_links::{ComposerLinkTarget, parse_direct_link};
use super::context_serializer::{
    CONTEXT_ENVELOPE_CLOSE, CONTEXT_ENVELOPE_OPEN, ComposerCapabilityKind, ExtractedGoatContext,
};

/// Longest link label, in UTF-16 units as the web and phones count it (`composerContextReferences.ts`).
const MAX_LINK_LABEL_UTF16: usize = 512;

// ============================================================================
// Closed Fenced Code & Inline Code Scanner (matches composerCapabilityContext.ts)
// ============================================================================

#[derive(Debug, Clone, Copy)]
struct ByteRange {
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

fn replace_outside_inline_code<F>(chunk: &str, replace_segment: &mut F) -> String
where
    F: FnMut(&str) -> String,
{
    if !chunk.contains('`') {
        return replace_segment(chunk);
    }
    let bytes = chunk.as_bytes();
    let mut out = String::with_capacity(chunk.len());
    let mut seg_start = 0usize;
    let mut pos = 0usize;
    while pos < bytes.len() {
        if bytes[pos] != b'`' {
            pos += 1;
            continue;
        }
        let mut tick_end = pos + 1;
        while tick_end < bytes.len() && bytes[tick_end] == b'`' {
            tick_end += 1;
        }
        let tick_len = tick_end - pos;
        let mut search = tick_end;
        let mut close_start = None;
        while search < bytes.len() {
            if bytes[search] == b'\n'
                && (bytes.get(search + 1) == Some(&b'\n')
                    || (bytes.get(search + 1) == Some(&b'\r')
                        && bytes.get(search + 2) == Some(&b'\n')))
            {
                break;
            }
            if bytes[search] == b'`' {
                let mut run_end = search + 1;
                while run_end < bytes.len() && bytes[run_end] == b'`' {
                    run_end += 1;
                }
                if run_end - search == tick_len {
                    close_start = Some(search);
                    break;
                }
                search = run_end;
                continue;
            }
            search += 1;
        }
        if let Some(cs) = close_start {
            if pos > seg_start {
                out.push_str(&replace_segment(&chunk[seg_start..pos]));
            }
            out.push_str(&chunk[pos..cs + tick_len]);
            pos = cs + tick_len;
            seg_start = pos;
        } else {
            pos = tick_end;
        }
    }
    if seg_start < chunk.len() {
        out.push_str(&replace_segment(&chunk[seg_start..]));
    }
    out
}

pub(super) fn replace_outside_code<F>(text: &str, mut replace_segment: F) -> String
where
    F: FnMut(&str) -> String,
{
    let fences = find_closed_fenced_code_ranges(text);
    if fences.is_empty() {
        return replace_outside_inline_code(text, &mut replace_segment);
    }
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    for fence in fences {
        if fence.start > cursor {
            out.push_str(&replace_outside_inline_code(
                &text[cursor..fence.start],
                &mut replace_segment,
            ));
        }
        out.push_str(&text[fence.start..fence.end]);
        cursor = fence.end;
    }
    if cursor < text.len() {
        out.push_str(&replace_outside_inline_code(
            &text[cursor..],
            &mut replace_segment,
        ));
    }
    out
}

pub(super) struct InlineContextRef<'a> {
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) label: &'a str,
    pub(super) target: ComposerLinkTarget,
    pub(super) is_image: bool,
}

impl InlineContextRef<'_> {
    /// The turn capability this chip asks for.
    fn capability(&self) -> Option<ComposerCapabilityKind> {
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

fn parse_context_href(href: &str) -> Option<ComposerLinkTarget> {
    let rest = href
        .strip_prefix("goat-context://v1/")
        .or_else(|| href.strip_prefix("t3-context://v1/"))?;
    let (kind, context_id) = rest.split_once('/')?;
    if kind.is_empty()
        || kind.len() > 40
        || context_id.is_empty()
        || context_id.len() > MAX_CONTEXT_ID_CHARS
        || context_id.contains('/')
    {
        return None;
    }
    let valid_kind = kind.as_bytes()[0].is_ascii_lowercase()
        && kind
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    let valid_id = context_id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    (valid_kind && valid_id).then(|| ComposerLinkTarget::Context {
        kind: kind.to_owned(),
        context_id: context_id.to_owned(),
    })
}

pub(super) fn scan_inline_context_refs_in_segment(segment: &str) -> Vec<InlineContextRef<'_>> {
    let mut refs = Vec::new();
    let bytes = segment.as_bytes();
    let mut pos = 0usize;
    while pos < bytes.len() {
        let Some(rel_open) = segment[pos..].find('[') else {
            break;
        };
        let open = pos + rel_open;
        let is_image = open > 0 && bytes[open - 1] == b'!';
        let link_start = if is_image { open - 1 } else { open };
        let Some(rel_close) = segment[open + 1..].find(']') else {
            break;
        };
        let close = open + 1 + rel_close;
        let label = &segment[open + 1..close];
        if label.contains('[')
            || label.contains('\n')
            || label.encode_utf16().count() > MAX_LINK_LABEL_UTF16
        {
            pos = open + 1;
            continue;
        }
        if bytes.get(close + 1) != Some(&b'(') {
            pos = close + 1;
            continue;
        }
        let mut href_start = close + 2;
        // `[Title](<goat-thread://v1/id>)` wraps an id that holds parentheses.
        let closer = if bytes.get(href_start) == Some(&b'<') {
            href_start += 1;
            ">)"
        } else {
            ")"
        };
        let Some(rel_paren) = segment[href_start..].find(closer) else {
            pos = close + 1;
            continue;
        };
        let href_end = href_start + rel_paren;
        let href = &segment[href_start..href_end];
        if let Some(target) = parse_context_href(href).or_else(|| parse_direct_link(href)) {
            let end = href_end + closer.len();
            refs.push(InlineContextRef {
                start: link_start,
                end,
                label,
                target,
                is_image,
            });
            pos = end;
        } else {
            pos = open + 1;
        }
    }
    refs
}

pub(super) fn replace_draft_and_context_capabilities(
    segment: &str,
    caps_out: &mut Vec<ComposerCapabilityKind>,
    seen_caps: &mut HashSet<ComposerCapabilityKind>,
) -> String {
    let mut record_cap = |cap: ComposerCapabilityKind| -> &'static str {
        if seen_caps.insert(cap) {
            caps_out.push(cap);
        }
        cap.provider_marker()
    };

    // Pass 1: expand `[@Browser](capability:browser)` / `[@Computer](capability:computer-use)` / `[@Phone](capability:phone)`
    let mut after_draft = String::with_capacity(segment.len());
    let mut i = 0usize;
    while i < segment.len() {
        let rest = &segment[i..];
        let preceded_by_bang = i > 0 && segment.as_bytes()[i - 1] == b'!';
        if !preceded_by_bang {
            if let Some(after) = rest.strip_prefix("[@Browser](capability:browser)") {
                after_draft.push_str(record_cap(ComposerCapabilityKind::Browser));
                i = segment.len() - after.len();
                continue;
            }
            if let Some(after) = rest.strip_prefix("[@Computer](capability:computer-use)") {
                after_draft.push_str(record_cap(ComposerCapabilityKind::ComputerUse));
                i = segment.len() - after.len();
                continue;
            }
            if let Some(after) = rest.strip_prefix("[@Phone](capability:phone)") {
                after_draft.push_str(record_cap(ComposerCapabilityKind::Phone));
                i = segment.len() - after.len();
                continue;
            }
        }
        let ch = rest.chars().next().unwrap_or(' ');
        after_draft.push(ch);
        i += ch.len_utf8();
    }

    // Pass 2: expand inline `[Label](goat-context://v1/(capability|phone-capability)/capability_...)`
    let refs = scan_inline_context_refs_in_segment(&after_draft);
    if refs.is_empty() {
        return after_draft;
    }
    let mut out = String::with_capacity(after_draft.len());
    let mut cursor = 0usize;
    for r in refs {
        if let Some(cap) = r.capability() {
            out.push_str(&after_draft[cursor..r.start]);
            out.push_str(record_cap(cap));
            cursor = r.end;
        }
    }
    out.push_str(&after_draft[cursor..]);
    out
}

/// Expands capability chips (`[@Browser](capability:browser)`, `[@Computer](capability:computer-use)`,
/// `[@Phone](capability:phone)`, and `goat-context://v1/(capability|phone-capability)/...`) outside
/// fenced and inline code into canonical provider markers + trailing `<goat_context version="1">`.
pub fn expand_capability_chips_for_send(text: &str) -> String {
    if !text.contains("](capability:")
        && !text.contains("](goat-context://v1/")
        && !text.contains("](t3-context://v1/")
    {
        return text.to_owned();
    }
    let mut caps = Vec::new();
    let mut seen = HashSet::new();
    let replaced = replace_outside_code(text, |segment| {
        replace_draft_and_context_capabilities(segment, &mut caps, &mut seen)
    });
    if caps.is_empty() {
        return text.to_owned();
    }
    let entries: Vec<&'static str> = caps.iter().map(|c| c.xml_entry()).collect();
    format!(
        "{replaced}\n\n{CONTEXT_ENVELOPE_OPEN}\n{}\n{CONTEXT_ENVELOPE_CLOSE}",
        entries.join("\n")
    )
}

// ============================================================================
// `<goat_context version="1">` Display Extractor, Draft Collapser & Stripper
// ============================================================================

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
    replace_outside_code(&base, |segment| {
        let refs = scan_inline_context_refs_in_segment(segment);
        if refs.is_empty() {
            return segment.to_owned();
        }
        let mut out = String::with_capacity(segment.len());
        let mut cursor = 0usize;
        for r in refs {
            if let Some(cap) = r.capability() {
                out.push_str(&segment[cursor..r.start]);
                out.push_str(cap.draft_markdown());
                cursor = r.end;
            }
        }
        out.push_str(&segment[cursor..]);
        out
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
