//! Streaming-safe, code-aware filter for Aside / Anthropic inline XML citation tags
//! (`<citation ...>`, `<cite ...>`, `<antml:citation ...>`, `<antml:cite ...>`).
//!
//! - Unwraps `<citation ...>inner</citation>` -> `inner` and drops self-closing `<citation .../>`.
//! - When Aside emits safe `http(s)://` URL metadata for a referenced ID (e.g. in `toolResult` or
//!   message `citations` / `sources` / `results` metadata, or directly via `url=`/`href=`), wraps
//!   bounded single-line inner text as a safe Markdown link `[inner](url)` without breaking nested
//!   Markdown links or Korean particles.
//! - Preserves fenced code blocks (` ``` ` / `~~~`), inline code spans (`` `...` ``), backslash
//!   escapes (`\<...`), ordinary `<` comparisons / HTML / autolinks, and multibyte UTF-8 across
//!   arbitrary chunk splits.
//! - Flushes any unclosed or malformed tag buffer verbatim on `finish()` so zero text is ever lost.

use std::collections::HashMap;

use serde_json::Value;
use url::Url;

const CITATION_TAGS: [&str; 4] = ["citation", "cite", "antml:citation", "antml:cite"];
const MAX_TAG_BYTES: usize = 4096;
const MAX_RUN_HOLD: usize = 64;
const MAX_LINK_CAPTURE_BYTES: usize = 512;
const MAX_CATALOG_ENTRIES: usize = 256;
const MAX_JSON_DEPTH: usize = 8;
const MAX_URL_BYTES: usize = 2048;
const MAX_REF_ID_BYTES: usize = 128;
const MAX_EMBEDDED_JSON_BYTES: usize = 512 * 1024;

/// Per-turn catalog mapping citation reference IDs to validated `http(s)://` URLs.
#[derive(Debug, Default, Clone)]
pub(crate) struct CitationCatalog {
    urls: HashMap<String, String>,
}

impl CitationCatalog {
    /// Inspect a JSON payload (e.g. `toolResult` or `assistant` message) for safe ref-ID -> URL
    /// pairs, including JSON encoded inside `content[].text`.
    pub(crate) fn ingest_value(&mut self, value: &Value) {
        self.walk_value(value, 0);
    }

    /// Resolve the first matching ref ID in a comma/whitespace-separated `refs` list.
    pub(crate) fn resolve_refs(&self, refs: &str) -> Option<&str> {
        for raw_id in refs.split(|c: char| c == ',' || c.is_ascii_whitespace()) {
            let id = raw_id.trim();
            if id.is_empty() {
                continue;
            }
            if let Some(url) = self.urls.get(id) {
                return Some(url.as_str());
            }
        }
        None
    }

    fn insert(&mut self, id: &str, raw_url: &str) {
        if self.urls.len() >= MAX_CATALOG_ENTRIES {
            return;
        }
        let Some(clean_id) = sanitize_ref_id(id) else {
            return;
        };
        let Some(clean_url) = validate_http_url(raw_url) else {
            return;
        };
        self.urls.entry(clean_id.to_owned()).or_insert(clean_url);
    }

    fn walk_value(&mut self, value: &Value, depth: usize) {
        if depth > MAX_JSON_DEPTH || self.urls.len() >= MAX_CATALOG_ENTRIES {
            return;
        }
        match value {
            Value::Array(items) => {
                for item in items {
                    self.walk_value(item, depth + 1);
                }
            }
            Value::Object(map) => {
                let id = ["id", "ref", "refId", "citationId", "sourceId", "key"]
                    .iter()
                    .find_map(|k| map.get(*k).and_then(Value::as_str));
                let url = ["url", "href", "uri", "link", "sourceUrl"]
                    .iter()
                    .find_map(|k| map.get(*k).and_then(Value::as_str));
                if let (Some(id), Some(url)) = (id, url) {
                    self.insert(id, url);
                }

                // Map-shaped citation dictionaries: `{ "citations": { "<id>": "https://..." | { "url": "..." } } }`.
                for container_key in ["citations", "sources", "references", "refs"] {
                    if let Some(Value::Object(entries)) = map.get(container_key) {
                        for (entry_key, entry_val) in entries {
                            if let Some(raw_url) = entry_val.as_str() {
                                self.insert(entry_key, raw_url);
                            } else if let Some(raw_url) = entry_val.as_object().and_then(|o| {
                                ["url", "href", "uri", "link", "sourceUrl"]
                                    .iter()
                                    .find_map(|k| o.get(*k).and_then(Value::as_str))
                            }) {
                                self.insert(entry_key, raw_url);
                            }
                        }
                    }
                }

                // Search/browse tool results often serialize JSON into `content[].text`.
                if let Some(text) = map.get("text").and_then(Value::as_str) {
                    let trimmed = text.trim();
                    if trimmed.len() <= MAX_EMBEDDED_JSON_BYTES
                        && (trimmed.starts_with('{') || trimmed.starts_with('['))
                        && let Ok(parsed) = serde_json::from_str::<Value>(trimmed)
                    {
                        self.walk_value(&parsed, depth + 1);
                    }
                }

                for child in map.values() {
                    if child.is_object() || child.is_array() {
                        self.walk_value(child, depth + 1);
                    }
                }
            }
            _ => {}
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FenceCloseState {
    Indent(usize),
    Run(usize),
    TrailingSpace,
    NotClosing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CodeState {
    Normal,
    /// Saw `len >= 3` backticks at line start: either a fenced code block (if `\n` arrives with
    /// no backtick in the info string) or a `len`-backtick inline code span on the same line.
    PendingBacktickFenceOrInline {
        len: usize,
        info_has_backtick: bool,
    },
    /// Saw `len >= 3` tildes at line start; waiting for `\n` to enter fenced body.
    FencedTildeOpenInfo {
        len: usize,
    },
    /// Inside a fenced code block (` ``` ` or `~~~`).
    Fenced {
        ch: char,
        len: usize,
        close: FenceCloseState,
    },
    /// Inside an inline code span opened by `ticks` backticks.
    InlineCode {
        ticks: usize,
        saw_newline: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TagPhase {
    AfterLt { escaped: bool },
    OpeningName,
    Attrs { quote: Option<char> },
    SelfClosingSlash,
    ClosingName,
    ClosingWs,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ActiveCitation {
    None,
    /// Inner text of a citation whose `refs` resolved to a verified `http(s)://` URL.
    LinkCapture {
        tag_name: &'static str,
        url: String,
        inner: String,
    },
}

/// Stateful streaming filter for Aside assistant text.
#[derive(Debug)]
pub(crate) struct CitationStreamFilter {
    catalog: CitationCatalog,
    code_state: CodeState,
    at_line_start: bool,
    line_indent: usize,
    trailing_backslashes: usize,
    /// Contiguous backtick or line-start tilde run held briefly to get its exact length across chunks.
    pending_run: Option<(char, usize)>,
    /// Candidate `<citation...` or `</citation...` buffer.
    tag_buf: String,
    tag_phase: Option<TagPhase>,
    active_citation: ActiveCitation,
}

impl Default for CitationStreamFilter {
    fn default() -> Self {
        Self {
            catalog: CitationCatalog::default(),
            code_state: CodeState::Normal,
            at_line_start: true,
            line_indent: 0,
            trailing_backslashes: 0,
            pending_run: None,
            tag_buf: String::new(),
            tag_phase: None,
            active_citation: ActiveCitation::None,
        }
    }
}

impl CitationStreamFilter {
    /// Register any ref-ID -> URL metadata from an Aside `toolResult`, `assistant` message, or
    /// `draft` frame into this turn's citation catalog.
    pub(crate) fn ingest_value(&mut self, value: &Value) {
        self.catalog.ingest_value(value);
    }

    /// Feed the next UTF-8 text chunk and return all text ready to emit immediately.
    pub(crate) fn push(&mut self, chunk: &str) -> String {
        let mut out = String::with_capacity(chunk.len());
        for ch in chunk.chars() {
            self.feed_char(ch, &mut out);
        }
        out
    }

    /// Flush all pending buffers at end-of-message / end-of-turn / cancel / disconnect without
    /// losing a single character, while keeping the turn's URL catalog intact for later messages.
    pub(crate) fn finish(&mut self) -> String {
        let mut out = String::new();
        self.flush_pending_run(&mut out);
        if self.tag_phase.is_some() {
            let pending = std::mem::take(&mut self.tag_buf);
            self.tag_phase = None;
            self.emit_prose_str(&pending, &mut out);
        }
        self.abort_link_capture(&mut out);
        self.code_state = CodeState::Normal;
        self.at_line_start = true;
        self.line_indent = 0;
        self.trailing_backslashes = 0;
        out
    }

    fn feed_char(&mut self, ch: char, out: &mut String) {
        // Inside an active tag candidate, characters belong to the tag parser (not Markdown code).
        if self.tag_phase.is_some() {
            self.feed_tag_char(ch, out);
            return;
        }

        // Continue or flush any pending contiguous backtick/tilde run.
        if let Some((run_ch, count)) = self.pending_run {
            if ch == run_ch && count < MAX_RUN_HOLD {
                self.pending_run = Some((run_ch, count + 1));
                return;
            }
            self.flush_pending_run(out);
        }

        match self.code_state {
            CodeState::Normal => self.feed_normal_char(ch, out),
            CodeState::PendingBacktickFenceOrInline {
                len,
                info_has_backtick,
            } => {
                if ch == '`' {
                    self.pending_run = Some(('`', 1));
                    return;
                }
                self.emit_code_char(ch, out);
                if ch == '\n' {
                    self.code_state = if info_has_backtick {
                        CodeState::InlineCode {
                            ticks: len,
                            saw_newline: true,
                        }
                    } else {
                        CodeState::Fenced {
                            ch: '`',
                            len,
                            close: FenceCloseState::Indent(0),
                        }
                    };
                    self.at_line_start = true;
                    self.line_indent = 0;
                }
            }
            CodeState::FencedTildeOpenInfo { len } => {
                self.emit_code_char(ch, out);
                if ch == '\n' {
                    self.code_state = CodeState::Fenced {
                        ch: '~',
                        len,
                        close: FenceCloseState::Indent(0),
                    };
                    self.at_line_start = true;
                    self.line_indent = 0;
                }
            }
            CodeState::Fenced {
                ch: fence_ch,
                len,
                mut close,
            } => {
                self.emit_code_char(ch, out);
                if ch == '\n' {
                    let closes = match close {
                        FenceCloseState::Run(n) => n >= len,
                        FenceCloseState::TrailingSpace => true,
                        FenceCloseState::Indent(_) | FenceCloseState::NotClosing => false,
                    };
                    if closes {
                        self.code_state = CodeState::Normal;
                        self.at_line_start = true;
                        self.line_indent = 0;
                        self.trailing_backslashes = 0;
                    } else {
                        self.code_state = CodeState::Fenced {
                            ch: fence_ch,
                            len,
                            close: FenceCloseState::Indent(0),
                        };
                    }
                    return;
                }
                close = match close {
                    FenceCloseState::Indent(n) if ch == ' ' && n < 3 => {
                        FenceCloseState::Indent(n + 1)
                    }
                    FenceCloseState::Indent(_) if ch == fence_ch => FenceCloseState::Run(1),
                    FenceCloseState::Run(n) if ch == fence_ch => FenceCloseState::Run(n + 1),
                    FenceCloseState::Run(n) if n >= len && matches!(ch, ' ' | '\t' | '\r') => {
                        FenceCloseState::TrailingSpace
                    }
                    FenceCloseState::TrailingSpace if matches!(ch, ' ' | '\t' | '\r') => {
                        FenceCloseState::TrailingSpace
                    }
                    _ => FenceCloseState::NotClosing,
                };
                self.code_state = CodeState::Fenced {
                    ch: fence_ch,
                    len,
                    close,
                };
            }
            CodeState::InlineCode {
                ticks,
                mut saw_newline,
            } => {
                if ch == '`' {
                    self.pending_run = Some(('`', 1));
                    return;
                }
                self.emit_code_char(ch, out);
                if ch == '\n' {
                    if saw_newline {
                        // CommonMark: inline code spans never cross a blank line.
                        self.code_state = CodeState::Normal;
                        self.at_line_start = true;
                        self.line_indent = 0;
                        self.trailing_backslashes = 0;
                        return;
                    }
                    saw_newline = true;
                } else if !matches!(ch, '\r' | ' ' | '\t') {
                    saw_newline = false;
                }
                self.code_state = CodeState::InlineCode { ticks, saw_newline };
            }
        }
    }

    fn feed_normal_char(&mut self, ch: char, out: &mut String) {
        if ch == '`' {
            if !self.trailing_backslashes.is_multiple_of(2) {
                self.trailing_backslashes = 0;
                self.at_line_start = false;
                self.emit_prose_char('`', out);
                return;
            }
            self.trailing_backslashes = 0;
            self.pending_run = Some(('`', 1));
            return;
        }
        if ch == '~' && self.at_line_start && self.line_indent <= 3 {
            self.trailing_backslashes = 0;
            self.pending_run = Some(('~', 1));
            return;
        }
        if ch == '<' {
            let escaped = !self.trailing_backslashes.is_multiple_of(2);
            self.trailing_backslashes = 0;
            self.at_line_start = false;
            self.tag_buf.clear();
            self.tag_buf.push('<');
            self.tag_phase = Some(TagPhase::AfterLt { escaped });
            return;
        }

        if ch == '\\' {
            self.trailing_backslashes += 1;
            self.at_line_start = false;
            self.emit_prose_char('\\', out);
            return;
        }

        self.trailing_backslashes = 0;
        if ch == '\n' {
            self.at_line_start = true;
            self.line_indent = 0;
        } else if self.at_line_start && ch == ' ' && self.line_indent < 3 {
            self.line_indent += 1;
        } else {
            self.at_line_start = false;
        }
        self.emit_prose_char(ch, out);
    }

    fn flush_pending_run(&mut self, out: &mut String) {
        let Some((run_ch, count)) = self.pending_run.take() else {
            return;
        };
        let run: String = std::iter::repeat_n(run_ch, count).collect();
        match self.code_state {
            CodeState::Normal => {
                if run_ch == '`' {
                    if self.at_line_start && self.line_indent <= 3 && count >= 3 {
                        self.at_line_start = false;
                        self.emit_code_str(&run, out);
                        self.code_state = CodeState::PendingBacktickFenceOrInline {
                            len: count,
                            info_has_backtick: false,
                        };
                    } else {
                        self.at_line_start = false;
                        self.emit_code_str(&run, out);
                        self.code_state = CodeState::InlineCode {
                            ticks: count,
                            saw_newline: false,
                        };
                    }
                } else {
                    // Tildes buffered only at line start with indent <= 3.
                    self.at_line_start = false;
                    if count >= 3 {
                        self.emit_code_str(&run, out);
                        self.code_state = CodeState::FencedTildeOpenInfo { len: count };
                    } else {
                        self.emit_prose_str(&run, out);
                    }
                }
            }
            CodeState::PendingBacktickFenceOrInline { len, .. } => {
                self.emit_code_str(&run, out);
                if count == len {
                    self.code_state = CodeState::Normal;
                    self.at_line_start = false;
                    self.trailing_backslashes = 0;
                } else {
                    self.code_state = CodeState::PendingBacktickFenceOrInline {
                        len,
                        info_has_backtick: true,
                    };
                }
            }
            CodeState::InlineCode { ticks, .. } => {
                self.emit_code_str(&run, out);
                if count == ticks {
                    self.code_state = CodeState::Normal;
                    self.at_line_start = false;
                    self.trailing_backslashes = 0;
                } else {
                    self.code_state = CodeState::InlineCode {
                        ticks,
                        saw_newline: false,
                    };
                }
            }
            CodeState::FencedTildeOpenInfo { .. } | CodeState::Fenced { .. } => {
                self.emit_code_str(&run, out);
            }
        }
    }

    fn feed_tag_char(&mut self, ch: char, out: &mut String) {
        let Some(phase) = self.tag_phase else {
            return;
        };
        match phase {
            TagPhase::AfterLt { escaped } => {
                if ch == '/' {
                    self.tag_buf.push('/');
                    self.tag_phase = Some(TagPhase::ClosingName);
                } else if !escaped && is_tag_name_char(ch) && is_citation_prefix(&ch.to_string()) {
                    self.tag_buf.push(ch);
                    self.tag_phase = Some(TagPhase::OpeningName);
                } else {
                    self.abort_tag_and_replay(ch, out);
                }
            }
            TagPhase::OpeningName => {
                if is_tag_name_char(ch) {
                    self.tag_buf.push(ch);
                    let name = &self.tag_buf[1..];
                    if !is_citation_prefix(name) {
                        self.abort_tag(out);
                    }
                } else if matched_citation_name(&self.tag_buf[1..]).is_some() {
                    if ch == '>' {
                        self.complete_opening_tag(out);
                    } else if ch == '/' {
                        self.tag_buf.push('/');
                        self.tag_phase = Some(TagPhase::SelfClosingSlash);
                    } else if is_inline_ws(ch) {
                        self.tag_buf.push(ch);
                        self.tag_phase = Some(TagPhase::Attrs { quote: None });
                    } else {
                        self.abort_tag_and_replay(ch, out);
                    }
                } else {
                    self.abort_tag_and_replay(ch, out);
                }
            }
            TagPhase::SelfClosingSlash => {
                if ch == '>' {
                    // Self-closing citation tag `<citation .../>`: drop cleanly.
                    self.tag_buf.clear();
                    self.tag_phase = None;
                } else {
                    self.abort_tag_and_replay(ch, out);
                }
            }
            TagPhase::Attrs { quote } => {
                if ch == '\n' || ch == '\r' || self.tag_buf.len() + ch.len_utf8() > MAX_TAG_BYTES {
                    self.abort_tag_and_replay(ch, out);
                    return;
                }
                if let Some(q) = quote {
                    self.tag_buf.push(ch);
                    if ch == q {
                        self.tag_phase = Some(TagPhase::Attrs { quote: None });
                    }
                } else if ch == '"' || ch == '\'' {
                    self.tag_buf.push(ch);
                    self.tag_phase = Some(TagPhase::Attrs { quote: Some(ch) });
                } else if ch == '>' {
                    self.complete_opening_tag(out);
                } else if ch == '/' {
                    self.tag_buf.push('/');
                    self.tag_phase = Some(TagPhase::SelfClosingSlash);
                } else if ch == '<' {
                    self.abort_tag_and_replay(ch, out);
                } else {
                    self.tag_buf.push(ch);
                }
            }
            TagPhase::ClosingName => {
                if is_tag_name_char(ch) {
                    self.tag_buf.push(ch);
                    let name = &self.tag_buf[2..];
                    if !is_citation_prefix(name) {
                        self.abort_tag(out);
                    }
                } else if let Some(tag_name) = matched_citation_name(&self.tag_buf[2..]) {
                    if ch == '>' {
                        self.complete_closing_tag(tag_name, out);
                    } else if is_inline_ws(ch) {
                        self.tag_buf.push(ch);
                        self.tag_phase = Some(TagPhase::ClosingWs);
                    } else {
                        self.abort_tag_and_replay(ch, out);
                    }
                } else {
                    self.abort_tag_and_replay(ch, out);
                }
            }
            TagPhase::ClosingWs => {
                if ch == '>' {
                    let trimmed = self.tag_buf[2..].trim_end();
                    let tag_name = matched_citation_name(trimmed).unwrap_or("citation");
                    self.complete_closing_tag(tag_name, out);
                } else if is_inline_ws(ch) && self.tag_buf.len() < MAX_TAG_BYTES {
                    self.tag_buf.push(ch);
                } else {
                    self.abort_tag_and_replay(ch, out);
                }
            }
        }
    }

    fn complete_opening_tag(&mut self, out: &mut String) {
        let raw = std::mem::take(&mut self.tag_buf);
        self.tag_phase = None;

        // Parse tag name and optional URL/refs from `<name ...` (without trailing `>`).
        let after_lt = &raw[1..];
        let name_end = after_lt
            .find(|c: char| !is_tag_name_char(c))
            .unwrap_or(after_lt.len());
        let Some(tag_name) = matched_citation_name(&after_lt[..name_end]) else {
            return;
        };
        let attrs = &after_lt[name_end..];
        let resolved_url = self.resolve_tag_url(attrs);

        // Nested opening citation tag cancels any active link capture cleanly.
        if !matches!(self.active_citation, ActiveCitation::None) {
            self.abort_link_capture(out);
            return;
        }
        if let Some(url) = resolved_url {
            self.active_citation = ActiveCitation::LinkCapture {
                tag_name,
                url,
                inner: String::new(),
            };
        }
    }

    fn complete_closing_tag(&mut self, closing_name: &'static str, out: &mut String) {
        self.tag_buf.clear();
        self.tag_phase = None;
        let current = std::mem::replace(&mut self.active_citation, ActiveCitation::None);
        if let ActiveCitation::LinkCapture {
            tag_name,
            url,
            inner,
        } = current
        {
            if tag_name == closing_name {
                out.push_str(&format_citation_link(&inner, &url));
            } else {
                out.push_str(&inner);
            }
        }
    }

    fn resolve_tag_url(&self, attrs: &str) -> Option<String> {
        let mut direct_url: Option<String> = None;
        let mut ref_url: Option<String> = None;
        for (key, value) in parse_tag_attributes(attrs) {
            if direct_url.is_none()
                && (key.eq_ignore_ascii_case("url") || key.eq_ignore_ascii_case("href"))
            {
                direct_url = validate_http_url(&value);
            } else if ref_url.is_none()
                && (key.eq_ignore_ascii_case("refs")
                    || key.eq_ignore_ascii_case("ref")
                    || key.eq_ignore_ascii_case("id")
                    || key.eq_ignore_ascii_case("source"))
            {
                ref_url = self.catalog.resolve_refs(&value).map(str::to_owned);
            }
        }
        direct_url.or(ref_url)
    }

    fn abort_tag(&mut self, out: &mut String) {
        let pending = std::mem::take(&mut self.tag_buf);
        self.tag_phase = None;
        self.update_line_start_from_str(&pending);
        self.emit_prose_str(&pending, out);
    }

    fn abort_tag_and_replay(&mut self, ch: char, out: &mut String) {
        self.abort_tag(out);
        self.feed_char(ch, out);
    }

    fn update_line_start_from_str(&mut self, text: &str) {
        for c in text.chars() {
            if c == '\n' {
                self.at_line_start = true;
                self.line_indent = 0;
            } else if self.at_line_start && c == ' ' && self.line_indent < 3 {
                self.line_indent += 1;
            } else {
                self.at_line_start = false;
            }
        }
    }

    fn abort_link_capture(&mut self, out: &mut String) {
        if let ActiveCitation::LinkCapture { inner, .. } =
            std::mem::replace(&mut self.active_citation, ActiveCitation::None)
        {
            out.push_str(&inner);
        }
    }

    fn emit_prose_char(&mut self, ch: char, out: &mut String) {
        if let ActiveCitation::LinkCapture { inner, .. } = &mut self.active_citation {
            if ch == '\n' || ch == '\r' || inner.len() + ch.len_utf8() > MAX_LINK_CAPTURE_BYTES {
                self.abort_link_capture(out);
                out.push(ch);
                return;
            }
            inner.push(ch);
            if inner_has_nested_link(inner) {
                self.abort_link_capture(out);
            }
            return;
        }
        out.push(ch);
    }

    fn emit_prose_str(&mut self, s: &str, out: &mut String) {
        if matches!(self.active_citation, ActiveCitation::None) {
            out.push_str(s);
            return;
        }
        for ch in s.chars() {
            self.emit_prose_char(ch, out);
        }
    }

    fn emit_code_char(&mut self, ch: char, out: &mut String) {
        if let ActiveCitation::LinkCapture { inner, .. } = &mut self.active_citation {
            if ch == '\n'
                || ch == '\r'
                || inner.len() + ch.len_utf8() > MAX_LINK_CAPTURE_BYTES
                || matches!(
                    self.code_state,
                    CodeState::Fenced { .. } | CodeState::FencedTildeOpenInfo { .. }
                )
            {
                self.abort_link_capture(out);
                out.push(ch);
                return;
            }
            inner.push(ch);
            return;
        }
        out.push(ch);
    }

    fn emit_code_str(&mut self, s: &str, out: &mut String) {
        if matches!(self.active_citation, ActiveCitation::None) {
            out.push_str(s);
            return;
        }
        for ch in s.chars() {
            self.emit_code_char(ch, out);
        }
    }
}

fn is_inline_ws(ch: char) -> bool {
    matches!(ch, ' ' | '\t')
}

fn is_tag_name_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, ':' | '-' | '_')
}

fn is_citation_prefix(candidate: &str) -> bool {
    !candidate.is_empty()
        && CITATION_TAGS.iter().any(|tag| {
            tag.len() >= candidate.len() && tag[..candidate.len()].eq_ignore_ascii_case(candidate)
        })
}

fn matched_citation_name(candidate: &str) -> Option<&'static str> {
    CITATION_TAGS
        .iter()
        .copied()
        .find(|tag| tag.eq_ignore_ascii_case(candidate))
}

fn sanitize_ref_id(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_REF_ID_BYTES
        || trimmed
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == ',')
    {
        return None;
    }
    Some(trimmed)
}

fn validate_http_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_URL_BYTES || trimmed.chars().any(char::is_control)
    {
        return None;
    }
    let parsed = Url::parse(trimmed).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") || !parsed.has_host() {
        return None;
    }
    Some(parsed.as_str().to_owned())
}

/// Parse simple `key="value"`, `key='value'`, or `key=value` XML attributes.
fn parse_tag_attributes(attrs: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let bytes = attrs.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let key_start = i;
        while i < bytes.len()
            && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'_' | b'-' | b':'))
        {
            i += 1;
        }
        if i == key_start {
            i += 1;
            continue;
        }
        let key = attrs[key_start..i].to_owned();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if bytes.get(i) != Some(&b'=') {
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let val = if matches!(bytes[i], b'"' | b'\'') {
            let q = bytes[i];
            i += 1;
            let val_start = i;
            while i < bytes.len() && bytes[i] != q {
                i += 1;
            }
            let v = attrs[val_start..i].to_owned();
            if i < bytes.len() {
                i += 1;
            }
            v
        } else {
            let val_start = i;
            while i < bytes.len()
                && !bytes[i].is_ascii_whitespace()
                && !matches!(bytes[i], b'>' | b'/')
            {
                i += 1;
            }
            attrs[val_start..i].to_owned()
        };
        out.push((key, val));
    }
    out
}

fn inner_has_nested_link(inner: &str) -> bool {
    let lower = inner.to_ascii_lowercase();
    lower.contains("](")
        || lower.contains("http://")
        || lower.contains("https://")
        || lower.contains("<a ")
        || lower.contains("<a\t")
}

/// Format `inner` as a safe Markdown link `[inner](url)` when possible, falling back to plain
/// `inner` if wrapping could break Markdown syntax or create a nested link.
fn format_citation_link(inner: &str, url: &str) -> String {
    let trimmed = inner.trim();
    if trimmed.is_empty()
        || trimmed.contains(['\n', '\r'])
        || inner_has_nested_link(trimmed)
        || !has_balanced_inline_backticks(trimmed)
    {
        return inner.to_owned();
    }
    let Some(start) = inner.find(trimmed) else {
        return inner.to_owned();
    };
    let end = start + trimmed.len();
    let leading = &inner[..start];
    let trailing = &inner[end..];

    let escaped_label = escape_markdown_link_label(trimmed);
    let escaped_url = escape_markdown_link_url(url);
    format!("{leading}[{escaped_label}]({escaped_url}){trailing}")
}

fn has_balanced_inline_backticks(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut i = 0;
    let mut open_ticks: Option<usize> = None;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let start = i;
            while i < bytes.len() && bytes[i] == b'`' {
                i += 1;
            }
            let run = i - start;
            match open_ticks {
                None => open_ticks = Some(run),
                Some(n) if n == run => open_ticks = None,
                Some(_) => {}
            }
        } else {
            i += 1;
        }
    }
    open_ticks.is_none()
}

/// Escape `[` and `]` in a Markdown link label outside inline code spans.
fn escape_markdown_link_label(label: &str) -> String {
    let mut out = String::with_capacity(label.len() + 4);
    let mut chars = label.chars().peekable();
    let mut open_ticks: Option<usize> = None;
    let mut trailing_slashes = 0usize;

    while let Some(ch) = chars.next() {
        if ch == '`' {
            let mut run = 1;
            while chars.peek() == Some(&'`') {
                chars.next();
                run += 1;
            }
            for _ in 0..run {
                out.push('`');
            }
            match open_ticks {
                None => open_ticks = Some(run),
                Some(n) if n == run => open_ticks = None,
                Some(_) => {}
            }
            trailing_slashes = 0;
            continue;
        }
        if open_ticks.is_some() {
            out.push(ch);
            continue;
        }
        if matches!(ch, '[' | ']') && trailing_slashes.is_multiple_of(2) {
            out.push('\\');
        }
        out.push(ch);
        if ch == '\\' {
            trailing_slashes += 1;
        } else {
            trailing_slashes = 0;
        }
    }
    if open_ticks.is_none() && !trailing_slashes.is_multiple_of(2) {
        out.push('\\');
    }
    out
}

/// Percent-encode Markdown link destination delimiters so `(` / `)` / `<` / `>` / `\` / spaces
/// cannot break `[label](url)`.
fn escape_markdown_link_url(url: &str) -> String {
    let mut out = String::with_capacity(url.len());
    for ch in url.chars() {
        match ch {
            '(' => out.push_str("%28"),
            ')' => out.push_str("%29"),
            '<' => out.push_str("%3C"),
            '>' => out.push_str("%3E"),
            '\\' => out.push_str("%5C"),
            ' ' => out.push_str("%20"),
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
#[path = "citations_tests.rs"]
mod tests;
