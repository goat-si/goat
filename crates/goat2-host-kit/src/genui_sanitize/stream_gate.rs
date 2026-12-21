//! Stateful, O(n), memory-bounded streaming gate for fenced `genui` / `interactive-card` blocks
//! and raw HTML `<code class="language-genui|language-interactive-card">` tags.

use goat2_contracts::{ContentStreamKind, MAX_GENUI_CARD_BYTES};

use super::fence_parse::{
    ClosingFenceTracker, OpenerKind, blocked_fence_block, classify_opener_line,
    classify_oversized_opener_prefix, could_be_fence_opener_prefix, count_prefix_container_meta,
    html_code_tag_targets_genui, is_top_level_closing_fence, repeat_fence,
    strip_container_continuation, strip_single_trailing_eol,
};
use super::{BLOCKED_GENUI_NOTICE_PREFIX, parse_and_validate_genui_card, should_gate_stream_kind};

/// Maximum buffered opener/candidate line bytes before fail-closed classification/rejection.
const MAX_LINE_BUFFER_BYTES: usize = MAX_GENUI_CARD_BYTES;

/// Maximum buffered raw HTML `<code ...>` opening tag bytes before fail-closed neutralization.
const MAX_HTML_TAG_BYTES: usize = 4_096;

/// Stateful, $O(n)$, memory-bounded streaming gate for fenced `genui` / `interactive-card` blocks
/// and raw HTML `<code class="language-genui|language-interactive-card">` elements.
///
/// Normal prose streams immediately with zero line-buffering latency. Potential GenUI fenced
/// blocks are held until their closing fence (or EOF) and validated via
/// [parse_and_validate_genui_card]: valid top-level blocks pass unchanged; invalid, oversized,
/// obfuscated, container-prefixed, or raw-HTML blocks are neutralized fail-closed before emission.
///
/// Deliberately has NO `OuterFence` bypass state so HTML blocks (`<!--`, `<div>`), math blocks
/// (`$$`), bare CR (`\r`), or oversized closing lines can never desync validation.
#[derive(Debug, Clone)]
pub struct GenUiStreamGate {
    state: GateState,
    at_line_start: bool,
    pending_cr: bool,
    line_buf: String,
    mid_line_skip: bool,
    oversized_container_seen: bool,
    oversized_bq_depth: usize,
    oversized_min_indent: usize,
    html_tag: HtmlCodeFilter,
}

#[derive(Debug, Clone)]
enum GateState {
    Normal,
    BufferingTopLevelGenUi {
        marker: u8,
        fence_len: usize,
        opener_with_eol: String,
        body: String,
    },
    DrainingTopLevelRejected {
        marker: u8,
        fence_len: usize,
        reason: &'static str,
        extending_opener_run: bool,
        closing: ClosingFenceTracker,
    },
    DrainingContainerGenUi {
        marker: u8,
        fence_len: usize,
        bq_depth: usize,
        min_indent: usize,
        body_prefix: String,
    },
}

/// Streaming O(1)/bounded filter for raw HTML `<code class="language-genui|language-interactive-card">`.
#[derive(Debug, Clone, Default)]
enum HtmlCodeFilter {
    #[default]
    Idle,
    /// Matched a prefix of `<code` + tag-name terminator (up to 6 bytes).
    Prefix(String),
    /// Buffering `<code ...>` opening tag up to `>` (bounded at [MAX_HTML_TAG_BYTES]).
    OpenTag { buf: String, quote: Option<u8> },
    /// Oversized `<code ...` opening tag already neutralized; skipping to `>`.
    SkipOversizedTag { quote: Option<u8> },
    /// Draining raw body inside a neutralized `<code class="language-genui|interactive-card">...</code>`.
    DrainBody { close_buf: String },
}

impl HtmlCodeFilter {
    fn is_active(&self) -> bool {
        !matches!(self, Self::Idle)
    }

    fn is_draining(&self) -> bool {
        matches!(self, Self::SkipOversizedTag { .. } | Self::DrainBody { .. })
    }

    fn push_str(&mut self, text: &str, out: &mut String) {
        let bytes = text.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() {
            match self {
                Self::Idle => {
                    if let Some(rel) = bytes[i..].iter().position(|&b| b == b'<') {
                        out.push_str(&text[i..i + rel]);
                        i += rel + 1;
                        *self = Self::Prefix("<".to_owned());
                    } else {
                        out.push_str(&text[i..]);
                        break;
                    }
                }
                Self::Prefix(buf) => {
                    let b = bytes[i];
                    let expected = b"<code";
                    let pos = buf.len();
                    if pos < expected.len() {
                        if b.to_ascii_lowercase() == expected[pos] {
                            buf.push(b as char);
                            i += 1;
                        } else {
                            out.push_str(buf);
                            *self = Self::Idle;
                        }
                    } else if matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0c | b'/') {
                        let mut tag = std::mem::take(buf);
                        tag.push(b as char);
                        i += 1;
                        *self = Self::OpenTag {
                            buf: tag,
                            quote: None,
                        };
                    } else {
                        out.push_str(buf);
                        *self = Self::Idle;
                    }
                }
                Self::OpenTag { buf, quote } => {
                    let b = bytes[i];
                    if let Some(q) = *quote {
                        if b == q {
                            *quote = None;
                        }
                    } else if b == b'"' || b == b'\'' {
                        *quote = Some(b);
                    } else if b == b'>' {
                        i += 1;
                        let mut tag = std::mem::take(buf);
                        tag.push('>');
                        if html_code_tag_targets_genui(&tag) {
                            out.push_str("<code class=\"language-text\">");
                            out.push_str(BLOCKED_GENUI_NOTICE_PREFIX);
                            out.push_str("raw_html_disallowed]");
                            *self = Self::DrainBody {
                                close_buf: String::new(),
                            };
                        } else {
                            out.push_str(&tag);
                            *self = Self::Idle;
                        }
                        continue;
                    }
                    let ch_len = utf8_char_len_from_first(b);
                    let end = (i + ch_len).min(bytes.len());
                    if buf.len() >= MAX_HTML_TAG_BYTES {
                        let q = *quote;
                        i = end;
                        out.push_str("<code class=\"language-text\">");
                        out.push_str(BLOCKED_GENUI_NOTICE_PREFIX);
                        out.push_str("raw_html_disallowed]");
                        *self = Self::SkipOversizedTag { quote: q };
                    } else {
                        if let Ok(s) = std::str::from_utf8(&bytes[i..end]) {
                            buf.push_str(s);
                        } else {
                            buf.push('\u{FFFD}');
                        }
                        i = end;
                    }
                }
                Self::SkipOversizedTag { quote } => {
                    let b = bytes[i];
                    i += 1;
                    if let Some(q) = *quote {
                        if b == q {
                            *quote = None;
                        }
                    } else if b == b'"' || b == b'\'' {
                        *quote = Some(b);
                    } else if b == b'>' {
                        *self = Self::DrainBody {
                            close_buf: String::new(),
                        };
                    }
                }
                Self::DrainBody { close_buf } => {
                    let b = bytes[i];
                    i += 1;
                    if close_buf.is_empty() {
                        if b == b'<' {
                            close_buf.push('<');
                        }
                        continue;
                    }
                    let expected = b"</code";
                    let pos = close_buf.len();
                    if pos < expected.len() {
                        if b.to_ascii_lowercase() == expected[pos] {
                            close_buf.push(b as char);
                        } else {
                            close_buf.clear();
                            if b == b'<' {
                                close_buf.push('<');
                            }
                        }
                    } else if b == b'>' {
                        out.push_str("</code>");
                        *self = Self::Idle;
                    } else if matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0c) {
                        // Allow HTML5 whitespace before `>` in `</code >`.
                    } else {
                        close_buf.clear();
                        if b == b'<' {
                            close_buf.push('<');
                        }
                    }
                }
            }
        }
    }

    fn finish(&mut self, out: &mut String) {
        match std::mem::take(self) {
            Self::Idle => {}
            Self::Prefix(buf) => out.push_str(&buf),
            Self::OpenTag { buf, .. } => {
                if html_code_tag_targets_genui(&buf) {
                    out.push_str("<code class=\"language-text\">");
                    out.push_str(BLOCKED_GENUI_NOTICE_PREFIX);
                    out.push_str("raw_html_disallowed]</code>");
                } else {
                    out.push_str(&buf);
                }
            }
            Self::SkipOversizedTag { .. } | Self::DrainBody { .. } => {
                out.push_str("</code>");
            }
        }
    }
}

fn utf8_char_len_from_first(first: u8) -> usize {
    if first < 0x80 {
        1
    } else if first & 0xE0 == 0xC0 {
        2
    } else if first & 0xF0 == 0xE0 {
        3
    } else {
        4
    }
}

/// If `line` is pure container/whitespace prefix plus at most 1–2 trailing fence marker bytes
/// (`\`` or `~`), returns the split offset before any trailing marker bytes so those 1–2 bytes
/// stay in `line_buf` across the 64 KiB flush boundary.
fn pure_container_prefix_split(line: &str) -> Option<usize> {
    let bytes = line.as_bytes();
    let trimmed_end = bytes
        .iter()
        .rposition(|&b| b != b'`' && b != b'~')
        .map_or(0, |idx| idx + 1);
    let tail_len = bytes.len() - trimmed_end;
    if tail_len > 2 {
        return None;
    }
    if bytes[..trimmed_end].contains(&b'`') || bytes[..trimmed_end].contains(&b'~') {
        return None;
    }
    Some(trimmed_end)
}

impl Default for GenUiStreamGate {
    fn default() -> Self {
        Self::new()
    }
}

impl GenUiStreamGate {
    pub fn new() -> Self {
        Self {
            state: GateState::Normal,
            at_line_start: true,
            pending_cr: false,
            line_buf: String::new(),
            mid_line_skip: false,
            oversized_container_seen: false,
            oversized_bq_depth: 0,
            oversized_min_indent: 0,
            html_tag: HtmlCodeFilter::Idle,
        }
    }

    /// Creates a gate only for stream kinds that may carry Markdown GenUI fences.
    pub fn for_kind(kind: ContentStreamKind) -> Option<Self> {
        should_gate_stream_kind(kind).then(Self::new)
    }

    /// Pushes `text` through an optional gate, returning `None` while the gate is holding.
    pub fn push_opt(gate: &mut Option<Self>, text: &str) -> Option<String> {
        match gate.as_mut() {
            Some(g) => {
                let out = g.push(text);
                (!out.is_empty()).then_some(out)
            }
            None => Some(text.to_owned()),
        }
    }

    /// Pushes `Some(text)` or finalizes on `None`, returning any text ready to emit.
    pub fn step_opt(gate: &mut Option<Self>, text: Option<&str>) -> Option<String> {
        match text {
            Some(chunk) => Self::push_opt(gate, chunk),
            None => Self::finish_opt(gate),
        }
    }

    /// Finalizes an optional gate, returning any remaining validated/sanitized text.
    pub fn finish_opt(gate: &mut Option<Self>) -> Option<String> {
        let out = gate.as_mut()?.finish();
        (!out.is_empty()).then_some(out)
    }

    /// Returns `true` while the gate is holding a candidate or open GenUI block.
    pub fn is_holding(&self) -> bool {
        !self.line_buf.is_empty()
            || self.html_tag.is_active()
            || !matches!(self.state, GateState::Normal)
    }

    /// Feeds the next streaming chunk and returns the validated/sanitized text safe to emit now.
    pub fn push(&mut self, chunk: &str) -> String {
        let mut out = String::new();
        if chunk.is_empty() {
            return out;
        }
        let bytes = chunk.as_bytes();
        let mut i = 0usize;

        if self.pending_cr {
            self.pending_cr = false;
            if bytes[0] == b'\n' {
                i = 1;
                self.handle_eol("\r\n", &mut out);
            } else {
                self.handle_eol("\r", &mut out);
            }
        }

        while i < bytes.len() {
            if let Some(rel) = bytes[i..].iter().position(|&b| b == b'\n' || b == b'\r') {
                let seg = &chunk[i..i + rel];
                self.feed_segment(seg, &mut out);
                i += rel;
                if bytes[i] == b'\r' {
                    if i + 1 < bytes.len() {
                        if bytes[i + 1] == b'\n' {
                            i += 2;
                            self.handle_eol("\r\n", &mut out);
                        } else {
                            i += 1;
                            self.handle_eol("\r", &mut out);
                        }
                    } else {
                        i += 1;
                        self.pending_cr = true;
                    }
                } else {
                    i += 1;
                    self.handle_eol("\n", &mut out);
                }
            } else {
                let seg = &chunk[i..];
                self.feed_segment(seg, &mut out);
                break;
            }
        }
        out
    }

    /// Finalizes the stream on completion/EOF, validating or neutralizing any held unclosed block.
    pub fn finish(&mut self) -> String {
        let mut out = String::new();
        if self.pending_cr {
            self.pending_cr = false;
            self.handle_eol("\r", &mut out);
        }
        if !self.line_buf.is_empty() || self.mid_line_skip {
            let line = std::mem::take(&mut self.line_buf);
            let skipped = std::mem::replace(&mut self.mid_line_skip, false);
            if !skipped {
                self.process_complete_line(&line, "", &mut out);
            }
        }
        match std::mem::replace(&mut self.state, GateState::Normal) {
            GateState::Normal => {
                self.html_tag.finish(&mut out);
            }
            GateState::BufferingTopLevelGenUi {
                marker,
                fence_len,
                opener_with_eol,
                body,
            } => {
                let trimmed_body = strip_single_trailing_eol(&body);
                match parse_and_validate_genui_card(trimmed_body) {
                    Ok(()) => {
                        out.push_str(&opener_with_eol);
                        out.push_str(&body);
                    }
                    Err(code) => {
                        out.push_str(&blocked_fence_block(marker, fence_len, code, ""));
                    }
                }
            }
            GateState::DrainingTopLevelRejected {
                marker,
                fence_len,
                reason,
                ..
            } => {
                out.push_str(&blocked_fence_block(marker, fence_len, reason, ""));
            }
            GateState::DrainingContainerGenUi {
                marker,
                fence_len,
                body_prefix,
                ..
            } => {
                let fence = repeat_fence(marker, fence_len);
                out.push_str(&body_prefix);
                out.push_str(&fence);
            }
        }
        self.reset_line_start_flags();
        out
    }

    fn reset_line_start_flags(&mut self) {
        self.at_line_start = true;
        self.oversized_container_seen = false;
        self.oversized_bq_depth = 0;
        self.oversized_min_indent = 0;
    }

    fn emit_normal(&mut self, text: &str, out: &mut String) {
        self.html_tag.push_str(text, out);
    }

    fn feed_segment(&mut self, seg: &str, out: &mut String) {
        if seg.is_empty() {
            return;
        }
        if self.mid_line_skip {
            if let GateState::DrainingTopLevelRejected {
                marker,
                fence_len,
                extending_opener_run,
                ..
            } = &mut self.state
                && *extending_opener_run
            {
                let mut extra = 0usize;
                for &b in seg.as_bytes() {
                    if b == *marker {
                        extra += 1;
                    } else {
                        *extending_opener_run = false;
                        break;
                    }
                }
                *fence_len = fence_len.saturating_add(extra);
            }
            return;
        }
        match &mut self.state {
            GateState::Normal => {
                if !self.at_line_start || self.html_tag.is_draining() {
                    self.emit_normal(seg, out);
                    return;
                }
                self.line_buf.push_str(seg);
                if !could_be_fence_opener_prefix(&self.line_buf) {
                    let flushed = std::mem::take(&mut self.line_buf);
                    self.emit_normal(&flushed, out);
                    self.at_line_start = false;
                } else if self.line_buf.len() > MAX_LINE_BUFFER_BYTES {
                    let line = std::mem::take(&mut self.line_buf);
                    if let Some((kind, still_in_marker_run)) = classify_oversized_opener_prefix(
                        &line,
                        self.oversized_container_seen,
                        self.oversized_bq_depth,
                        self.oversized_min_indent,
                    ) {
                        match kind {
                            OpenerKind::TopLevelGenUi {
                                marker, fence_len, ..
                            } => {
                                self.html_tag.finish(out);
                                self.mid_line_skip = true;
                                self.state = GateState::DrainingTopLevelRejected {
                                    marker,
                                    fence_len,
                                    reason: "payload_too_large",
                                    extending_opener_run: still_in_marker_run,
                                    closing: ClosingFenceTracker::new(),
                                };
                            }
                            OpenerKind::ContainerGenUi {
                                prefix,
                                marker,
                                fence_len,
                                bq_depth,
                                min_indent,
                                body_prefix,
                            } => {
                                self.html_tag.finish(out);
                                let fence = repeat_fence(marker, fence_len);
                                out.push_str(&prefix);
                                out.push_str(&fence);
                                out.push_str("text\n");
                                out.push_str(&body_prefix);
                                out.push_str(BLOCKED_GENUI_NOTICE_PREFIX);
                                out.push_str("container_disallowed]\n");
                                self.mid_line_skip = true;
                                self.state = GateState::DrainingContainerGenUi {
                                    marker,
                                    fence_len,
                                    bq_depth,
                                    min_indent,
                                    body_prefix,
                                };
                            }
                            OpenerKind::None => {
                                self.emit_normal(&line, out);
                                self.at_line_start = false;
                            }
                        }
                    } else if let Some(prefix_end) = pure_container_prefix_split(&line) {
                        let (prefix_part, tail_markers) = line.split_at(prefix_end);
                        let (bq, ind) = count_prefix_container_meta(prefix_part);
                        self.oversized_container_seen = true;
                        self.oversized_bq_depth = self.oversized_bq_depth.saturating_add(bq);
                        if self.oversized_bq_depth == 0 {
                            self.oversized_min_indent =
                                self.oversized_min_indent.saturating_add(ind);
                        } else {
                            self.oversized_min_indent = 0;
                        }
                        self.emit_normal(prefix_part, out);
                        self.line_buf.push_str(tail_markers);
                    } else {
                        self.emit_normal(&line, out);
                        self.at_line_start = false;
                    }
                }
            }
            GateState::BufferingTopLevelGenUi {
                marker,
                fence_len,
                body,
                ..
            } => {
                if body
                    .len()
                    .saturating_add(self.line_buf.len())
                    .saturating_add(seg.len())
                    > MAX_GENUI_CARD_BYTES + 2
                {
                    let marker = *marker;
                    let fence_len = *fence_len;
                    let mut closing = ClosingFenceTracker::new();
                    closing.feed(&self.line_buf, marker);
                    closing.feed(seg, marker);
                    self.line_buf.clear();
                    self.state = GateState::DrainingTopLevelRejected {
                        marker,
                        fence_len,
                        reason: "payload_too_large",
                        extending_opener_run: false,
                        closing,
                    };
                } else {
                    self.line_buf.push_str(seg);
                }
            }
            GateState::DrainingTopLevelRejected {
                marker, closing, ..
            } => {
                closing.feed(seg, *marker);
            }
            GateState::DrainingContainerGenUi { .. } => {
                if self.line_buf.len().saturating_add(seg.len()) > MAX_LINE_BUFFER_BYTES {
                    self.line_buf.clear();
                    self.mid_line_skip = true;
                } else {
                    self.line_buf.push_str(seg);
                }
            }
        }
    }

    fn handle_eol(&mut self, eol: &str, out: &mut String) {
        if self.mid_line_skip {
            self.mid_line_skip = false;
            self.line_buf.clear();
            if let GateState::DrainingTopLevelRejected {
                extending_opener_run,
                closing,
                ..
            } = &mut self.state
            {
                *extending_opener_run = false;
                closing.reset();
            }
            self.reset_line_start_flags();
            return;
        }
        if let GateState::DrainingTopLevelRejected {
            marker,
            fence_len,
            reason,
            closing,
            ..
        } = &mut self.state
        {
            let matched = closing.matches(*fence_len);
            let marker = *marker;
            let fence_len = *fence_len;
            let reason = *reason;
            closing.reset();
            if matched {
                out.push_str(&blocked_fence_block(marker, fence_len, reason, eol));
                self.state = GateState::Normal;
            }
            self.reset_line_start_flags();
            return;
        }
        if matches!(self.state, GateState::Normal)
            && (!self.at_line_start || self.html_tag.is_draining())
        {
            self.emit_normal(eol, out);
            self.reset_line_start_flags();
            return;
        }
        let line = std::mem::take(&mut self.line_buf);
        self.process_complete_line(&line, eol, out);
        self.reset_line_start_flags();
    }

    fn process_complete_line(&mut self, line: &str, eol: &str, out: &mut String) {
        loop {
            match &mut self.state {
                GateState::Normal => {
                    match classify_opener_line(
                        line,
                        self.oversized_container_seen,
                        self.oversized_bq_depth,
                        self.oversized_min_indent,
                    ) {
                        OpenerKind::None => {
                            self.emit_normal(line, out);
                            self.emit_normal(eol, out);
                        }
                        OpenerKind::TopLevelGenUi {
                            marker,
                            fence_len,
                            obfuscated: true,
                        } => {
                            self.html_tag.finish(out);
                            self.state = GateState::DrainingTopLevelRejected {
                                marker,
                                fence_len,
                                reason: "obfuscated_fence",
                                extending_opener_run: false,
                                closing: ClosingFenceTracker::new(),
                            };
                        }
                        OpenerKind::TopLevelGenUi {
                            marker,
                            fence_len,
                            obfuscated: false,
                        } => {
                            self.html_tag.finish(out);
                            let mut opener_with_eol = String::with_capacity(line.len() + eol.len());
                            opener_with_eol.push_str(line);
                            opener_with_eol.push_str(eol);
                            self.state = GateState::BufferingTopLevelGenUi {
                                marker,
                                fence_len,
                                opener_with_eol,
                                body: String::new(),
                            };
                        }
                        OpenerKind::ContainerGenUi {
                            prefix,
                            marker,
                            fence_len,
                            bq_depth,
                            min_indent,
                            body_prefix,
                        } => {
                            self.html_tag.finish(out);
                            let fence = repeat_fence(marker, fence_len);
                            let line_eol = if eol.is_empty() { "\n" } else { eol };
                            out.push_str(&prefix);
                            out.push_str(&fence);
                            out.push_str("text");
                            out.push_str(line_eol);
                            out.push_str(&body_prefix);
                            out.push_str(BLOCKED_GENUI_NOTICE_PREFIX);
                            out.push_str("container_disallowed]");
                            out.push_str(line_eol);
                            self.state = GateState::DrainingContainerGenUi {
                                marker,
                                fence_len,
                                bq_depth,
                                min_indent,
                                body_prefix,
                            };
                        }
                    }
                    return;
                }
                GateState::BufferingTopLevelGenUi {
                    marker,
                    fence_len,
                    opener_with_eol,
                    body,
                } => {
                    let marker = *marker;
                    let fence_len = *fence_len;
                    if is_top_level_closing_fence(line, marker, fence_len) {
                        let trimmed_body = strip_single_trailing_eol(body);
                        match parse_and_validate_genui_card(trimmed_body) {
                            Ok(()) => {
                                out.push_str(opener_with_eol);
                                out.push_str(body);
                                out.push_str(line);
                                out.push_str(eol);
                            }
                            Err(code) => {
                                out.push_str(&blocked_fence_block(marker, fence_len, code, eol));
                            }
                        }
                        self.state = GateState::Normal;
                        return;
                    }
                    if body
                        .len()
                        .saturating_add(line.len())
                        .saturating_add(eol.len())
                        > MAX_GENUI_CARD_BYTES + 2
                    {
                        self.state = GateState::DrainingTopLevelRejected {
                            marker,
                            fence_len,
                            reason: "payload_too_large",
                            extending_opener_run: false,
                            closing: ClosingFenceTracker::new(),
                        };
                    } else {
                        body.push_str(line);
                        body.push_str(eol);
                    }
                    return;
                }
                GateState::DrainingTopLevelRejected {
                    marker,
                    fence_len,
                    reason,
                    ..
                } => {
                    let marker = *marker;
                    let fence_len = *fence_len;
                    let reason = *reason;
                    if is_top_level_closing_fence(line, marker, fence_len) {
                        out.push_str(&blocked_fence_block(marker, fence_len, reason, eol));
                        self.state = GateState::Normal;
                    }
                    return;
                }
                GateState::DrainingContainerGenUi {
                    marker,
                    fence_len,
                    bq_depth,
                    min_indent,
                    body_prefix,
                } => {
                    let marker = *marker;
                    let fence_len = *fence_len;
                    let bq_depth = *bq_depth;
                    let min_indent = *min_indent;
                    if let Some(rest) = strip_container_continuation(line, bq_depth, min_indent) {
                        if is_top_level_closing_fence(rest, marker, fence_len) {
                            out.push_str(line);
                            out.push_str(eol);
                            self.state = GateState::Normal;
                        }
                        return;
                    }
                    let fence = repeat_fence(marker, fence_len);
                    out.push_str(body_prefix);
                    out.push_str(&fence);
                    out.push('\n');
                    self.state = GateState::Normal;
                    self.oversized_container_seen = false;
                    self.oversized_bq_depth = 0;
                    self.oversized_min_indent = 0;
                }
            }
        }
    }
}
