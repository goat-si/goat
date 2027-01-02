//! Streaming-safe, code-aware filter for Aside inline citation/quote markers:
//! - XML citation tags (`<citation ...>`, `<cite ...>`, `<antml:citation ...>`, `<antml:cite ...>`)
//! - `<quote>` / `<antml:quote>` wrappers
//! - Private-use-area citation markers (`\u{E200}cite\u{E202}...\u{E201}`)
//! - Zero-width characters (`\u{200B}`-`\u{200D}`, `\u{2060}`, `\u{FEFF}`) injected inside
//!   citation/quote tag delimiters outside Markdown code blocks.
//!
//! - Unwraps `<citation ...>inner</citation>` -> `inner`, unwraps `<quote>inner</quote>` -> `inner`,
//!   and drops self-closing citation/quote tags and PUA citation markers cleanly.
//! - When Aside emits safe `http(s)://` URL metadata for a referenced ID (e.g. in `toolResult` or
//!   message `citations` / `sources` / `results` metadata, or directly via `url=`/`href=`), wraps
//!   bounded single-line inner text as a safe Markdown link `[inner](url)` without breaking nested
//!   Markdown links or Korean particles.
//! - Preserves fenced code blocks (` ``` ` / `~~~`), inline code spans (`` `...` ``), backslash
//!   escapes (`\<...`), ordinary `<` comparisons / HTML / autolinks, prose ZWJ emojis, and
//!   multibyte UTF-8 across arbitrary chunk splits.
//! - Flushes any unclosed or malformed tag/PUA buffer verbatim on `finish()` so zero text is lost.

use serde_json::Value;

#[path = "citations_format.rs"]
mod format;
use format::{
    CitationCatalog, format_citation_link, inner_has_nested_link, parse_tag_attributes,
    validate_http_url,
};

const CITATION_TAGS: [&str; 4] = ["citation", "cite", "antml:citation", "antml:cite"];
const QUOTE_TAGS: [&str; 2] = ["quote", "antml:quote"];
const PUA_START: char = '\u{E200}';
const PUA_END: char = '\u{E201}';
const PUA_SEP: char = '\u{E202}';
const MAX_TAG_BYTES: usize = 4096;
const MAX_RUN_HOLD: usize = 64;
const MAX_LINK_CAPTURE_BYTES: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TagKind {
    Citation(&'static str),
    Quote,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PuaPhase {
    Family,
    Body,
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
    /// Raw candidate `<citation...` / `<quote...` / `</...` buffer for lossless abort/flush.
    tag_buf: String,
    /// Zero-width-stripped candidate tag name matching [CITATION_TAGS] or [QUOTE_TAGS].
    tag_name_clean: String,
    /// Byte offset inside `tag_buf` where opening tag attributes begin.
    tag_attrs_start: Option<usize>,
    tag_phase: Option<TagPhase>,
    /// Raw candidate `\u{E200}cite\u{E202}...\u{E201}` buffer for lossless abort/flush.
    pua_buf: String,
    /// Zero-width-stripped family token after `\u{E200}`.
    pua_family_clean: String,
    pua_phase: Option<PuaPhase>,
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
            tag_name_clean: String::new(),
            tag_attrs_start: None,
            tag_phase: None,
            pua_buf: String::new(),
            pua_family_clean: String::new(),
            pua_phase: None,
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
            self.reset_tag_state();
            self.emit_prose_str(&pending, &mut out);
        }
        if self.pua_phase.is_some() {
            let pending = std::mem::take(&mut self.pua_buf);
            self.reset_pua_state();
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
        if self.tag_phase.is_some() {
            self.feed_tag_char(ch, out);
            return;
        }
        if self.pua_phase.is_some() {
            self.feed_pua_char(ch, out);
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
            self.tag_name_clean.clear();
            self.tag_attrs_start = None;
            self.tag_phase = Some(TagPhase::AfterLt { escaped });
            return;
        }
        if ch == PUA_START {
            self.trailing_backslashes = 0;
            self.at_line_start = false;
            self.pua_buf.clear();
            self.pua_buf.push(PUA_START);
            self.pua_family_clean.clear();
            self.pua_phase = Some(PuaPhase::Family);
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

    fn feed_pua_char(&mut self, ch: char, out: &mut String) {
        let Some(phase) = self.pua_phase else {
            return;
        };
        if ch == '\n' || ch == '\r' || self.pua_buf.len() + ch.len_utf8() > MAX_TAG_BYTES {
            self.abort_pua_and_replay(ch, out);
            return;
        }
        match phase {
            PuaPhase::Family => {
                if is_zero_width(ch) {
                    self.pua_buf.push(ch);
                } else if ch == PUA_SEP {
                    if self.pua_family_clean.eq_ignore_ascii_case("cite") {
                        self.pua_buf.push(ch);
                        self.pua_phase = Some(PuaPhase::Body);
                    } else {
                        self.abort_pua_and_replay(ch, out);
                    }
                } else if ch == PUA_END {
                    if self.pua_family_clean.eq_ignore_ascii_case("cite") {
                        self.reset_pua_state();
                    } else {
                        self.abort_pua_and_replay(ch, out);
                    }
                } else if ch.is_ascii_alphabetic() {
                    self.pua_buf.push(ch);
                    self.pua_family_clean.push(ch);
                    if self.pua_family_clean.len() > 4
                        || !"cite"[..self.pua_family_clean.len()]
                            .eq_ignore_ascii_case(&self.pua_family_clean)
                    {
                        self.abort_pua(out);
                    }
                } else {
                    self.abort_pua_and_replay(ch, out);
                }
            }
            PuaPhase::Body => {
                if ch == PUA_END {
                    self.reset_pua_state();
                } else if is_pua_body_char(ch) {
                    self.pua_buf.push(ch);
                } else {
                    self.abort_pua_and_replay(ch, out);
                }
            }
        }
    }

    fn feed_tag_char(&mut self, ch: char, out: &mut String) {
        let Some(phase) = self.tag_phase else {
            return;
        };
        if !matches!(phase, TagPhase::Attrs { .. })
            && is_zero_width(ch)
            && self.tag_buf.len() + ch.len_utf8() <= MAX_TAG_BYTES
        {
            self.tag_buf.push(ch);
            return;
        }
        match phase {
            TagPhase::AfterLt { escaped } => {
                if ch == '/' && self.tag_buf.len() < MAX_TAG_BYTES {
                    self.tag_buf.push('/');
                    self.tag_phase = Some(TagPhase::ClosingName);
                } else if !escaped
                    && is_tag_name_char(ch)
                    && is_tag_prefix(&ch.to_string())
                    && self.tag_buf.len() + ch.len_utf8() <= MAX_TAG_BYTES
                {
                    self.tag_buf.push(ch);
                    self.tag_name_clean.push(ch);
                    self.tag_phase = Some(TagPhase::OpeningName);
                } else {
                    self.abort_tag_and_replay(ch, out);
                }
            }
            TagPhase::OpeningName => {
                if is_tag_name_char(ch) {
                    if self.tag_buf.len() + ch.len_utf8() > MAX_TAG_BYTES {
                        self.abort_tag_and_replay(ch, out);
                        return;
                    }
                    self.tag_buf.push(ch);
                    self.tag_name_clean.push(ch);
                    if !is_tag_prefix(&self.tag_name_clean) {
                        self.abort_tag(out);
                    }
                } else if matched_tag(&self.tag_name_clean).is_some() {
                    if ch == '>' {
                        self.complete_opening_tag(out);
                    } else if ch == '/' && self.tag_buf.len() < MAX_TAG_BYTES {
                        self.tag_buf.push('/');
                        self.tag_phase = Some(TagPhase::SelfClosingSlash);
                    } else if is_inline_ws(ch) && self.tag_buf.len() < MAX_TAG_BYTES {
                        self.tag_attrs_start = Some(self.tag_buf.len());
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
                    self.reset_tag_state();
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
                    if self.tag_buf.len() + ch.len_utf8() > MAX_TAG_BYTES {
                        self.abort_tag_and_replay(ch, out);
                        return;
                    }
                    self.tag_buf.push(ch);
                    self.tag_name_clean.push(ch);
                    if !is_tag_prefix(&self.tag_name_clean) {
                        self.abort_tag(out);
                    }
                } else if let Some(kind) = matched_tag(&self.tag_name_clean) {
                    if ch == '>' {
                        self.complete_closing_tag(kind, out);
                    } else if is_inline_ws(ch) && self.tag_buf.len() < MAX_TAG_BYTES {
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
                    if let Some(kind) = matched_tag(&self.tag_name_clean) {
                        self.complete_closing_tag(kind, out);
                    } else {
                        self.reset_tag_state();
                    }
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
        let clean_name = std::mem::take(&mut self.tag_name_clean);
        let attrs_start = self.tag_attrs_start.take();
        self.tag_phase = None;

        let Some(TagKind::Citation(tag_name)) = matched_tag(&clean_name) else {
            return;
        };
        let attrs = attrs_start
            .and_then(|start| raw.get(start..))
            .map(strip_zero_width)
            .unwrap_or_default();
        let resolved_url = self.resolve_tag_url(&attrs);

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

    fn complete_closing_tag(&mut self, kind: TagKind, out: &mut String) {
        self.reset_tag_state();
        let TagKind::Citation(closing_name) = kind else {
            return;
        };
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

    fn reset_tag_state(&mut self) {
        self.tag_buf.clear();
        self.tag_name_clean.clear();
        self.tag_attrs_start = None;
        self.tag_phase = None;
    }

    fn reset_pua_state(&mut self) {
        self.pua_buf.clear();
        self.pua_family_clean.clear();
        self.pua_phase = None;
    }

    fn abort_tag(&mut self, out: &mut String) {
        let pending = std::mem::take(&mut self.tag_buf);
        self.reset_tag_state();
        self.update_line_start_from_str(&pending);
        self.emit_prose_str(&pending, out);
    }

    fn abort_tag_and_replay(&mut self, ch: char, out: &mut String) {
        self.abort_tag(out);
        self.feed_char(ch, out);
    }

    fn abort_pua(&mut self, out: &mut String) {
        let pending = std::mem::take(&mut self.pua_buf);
        self.reset_pua_state();
        self.update_line_start_from_str(&pending);
        self.emit_prose_str(&pending, out);
    }

    fn abort_pua_and_replay(&mut self, ch: char, out: &mut String) {
        self.abort_pua(out);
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

fn is_zero_width(ch: char) -> bool {
    matches!(ch, '\u{200B}'..='\u{200D}' | '\u{2060}' | '\u{FEFF}')
}

fn is_pua_body_char(ch: char) -> bool {
    ch == PUA_SEP
        || is_zero_width(ch)
        || ch.is_ascii_alphanumeric()
        || matches!(ch, '_' | '-' | ':' | '.' | ',' | ' ' | '\t')
}

fn strip_zero_width(s: &str) -> String {
    s.chars().filter(|&ch| !is_zero_width(ch)).collect()
}

fn is_tag_prefix(candidate: &str) -> bool {
    !candidate.is_empty()
        && CITATION_TAGS.iter().chain(QUOTE_TAGS.iter()).any(|tag| {
            tag.len() >= candidate.len() && tag[..candidate.len()].eq_ignore_ascii_case(candidate)
        })
}

fn matched_tag(candidate: &str) -> Option<TagKind> {
    if let Some(tag) = CITATION_TAGS
        .iter()
        .copied()
        .find(|tag| tag.eq_ignore_ascii_case(candidate))
    {
        return Some(TagKind::Citation(tag));
    }
    if QUOTE_TAGS
        .iter()
        .any(|tag| tag.eq_ignore_ascii_case(candidate))
    {
        return Some(TagKind::Quote);
    }
    None
}

#[cfg(test)]
#[path = "citations_tests.rs"]
mod tests;
