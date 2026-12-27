//! Frame inspection, stream delta folding, and offscreen snapshot superseding for `batcher`.

use std::ops::Range;

use super::Queued;

#[derive(Debug)]
pub(super) struct Supersede {
    key: Box<str>,
    /// (generation, sequence) for kinds that carry one: an older update never replaces a newer one.
    order: Option<(u64, u64)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StreamKind {
    Text,
    Terminal,
}

/// Where the next append of a stream frame starts, read from one frame's top-level members.
#[derive(Debug)]
pub(super) struct StreamPart {
    kind: StreamKind,
    /// Every other member, key and raw value: two frames of one stream match here byte for byte.
    identity: String,
    /// text_append: the frame's offset. terminal_output: the cursor position.
    start: u64,
    /// text_append: offset plus the text's UTF-16 length. terminal_output: the cursor position.
    end: u64,
    epoch: u64,
    /// The raw string content (no quotes) of text or data.
    inner: Range<usize>,
    /// The raw cursor object of a terminal frame.
    cursor: Range<usize>,
    /// May join the frame before it. A replace append starts the stream again, and an ordinary
    /// append at offset 0 is checked by the reader against everything it holds, so neither joins.
    follows: bool,
    /// May take followers. An ordinary append at offset 0 may not: folded, a mismatching
    /// follower would replace the reader's stream instead of asking for a resync.
    pub(super) head: bool,
}

/// The last queued frame, while it can still take the continuation of its stream.
#[derive(Debug)]
pub(super) struct StreamTail {
    kind: StreamKind,
    identity: String,
    next: u64,
    epoch: u64,
    /// Byte index of the closing quote of the text or data value.
    close_quote: usize,
    cursor: Range<usize>,
}

impl StreamTail {
    pub(super) fn new(part: &StreamPart) -> Self {
        Self {
            kind: part.kind,
            identity: part.identity.clone(),
            next: part.end,
            epoch: part.epoch,
            close_quote: part.inner.end,
            cursor: part.cursor.clone(),
        }
    }

    pub(super) fn accepts(&self, part: &StreamPart) -> bool {
        part.follows
            && self.kind == part.kind
            && self.identity == part.identity
            && match self.kind {
                StreamKind::Text => part.start == self.next,
                StreamKind::Terminal => part.epoch == self.epoch && part.start >= self.next,
            }
    }

    /// Appends the follower's raw string content inside the queued frame's value. Raw JSON string
    /// bodies concatenate to the concatenation of their decoded texts, so the folded frame carries
    /// exactly the bytes of both. A terminal frame also takes the follower's cursor.
    pub(super) fn merge(&mut self, last: &mut String, follower: &str, part: &StreamPart) {
        let inner = &follower[part.inner.clone()];
        if self.kind == StreamKind::Terminal {
            let cursor = &follower[part.cursor.clone()];
            if self.cursor.start > self.close_quote {
                last.replace_range(self.cursor.clone(), cursor);
                self.cursor =
                    self.cursor.start + inner.len()..self.cursor.start + inner.len() + cursor.len();
                last.insert_str(self.close_quote, inner);
                self.close_quote += inner.len();
            } else {
                last.insert_str(self.close_quote, inner);
                let old = self.cursor.len();
                last.replace_range(self.cursor.clone(), cursor);
                self.cursor.end = self.cursor.start + cursor.len();
                // The data value lies after the cursor, so close_quote >= cursor.end >= old.
                self.close_quote = self.close_quote - old + cursor.len() + inner.len();
            }
        } else {
            last.insert_str(self.close_quote, inner);
            self.close_quote += inner.len();
        }
        self.next = part.end;
    }
}

/// What the queue needs from a frame, read once before the frame moves into it.
#[derive(Debug, Default)]
pub(super) struct FrameInfo {
    pub(super) thread: Option<Box<str>>,
    pub(super) supersede: Option<Supersede>,
    pub(super) stream: Option<StreamPart>,
    pub(super) fence: bool,
}

/// A validated JSON object: its top-level type tag and every top-level member as (key, raw value).
pub(super) struct FrameView<'a> {
    pub(super) kind: Option<&'a str>,
    members: Vec<(&'a str, &'a str)>,
}

impl<'a> FrameView<'a> {
    /// The member's raw value when the key appears exactly once.
    fn one(&self, key: &str) -> Option<&'a str> {
        let mut found = self.members.iter().filter(|(k, _)| *k == key);
        let (_, value) = found.next()?;
        found.next().is_none().then_some(*value)
    }

    fn has(&self, key: &str) -> bool {
        self.members.iter().any(|(k, _)| *k == key)
    }

    /// Every member except the skipped keys, in order, as one comparable string. Raw JSON never
    /// holds an unescaped NUL, so NUL separates the parts without ambiguity.
    fn identity(&self, skip: &[&str]) -> String {
        let mut out = String::new();
        for (key, value) in &self.members {
            if !skip.contains(key) {
                out.push_str(key);
                out.push('\0');
                out.push_str(value);
                out.push('\0');
            }
        }
        out
    }
}

pub(super) fn parse_frame(text: &str) -> Option<FrameView<'_>> {
    let mut json = Json(text);
    json.space();
    if !json.eat("{") {
        return None;
    }
    let mut kind = None;
    let mut members = Vec::with_capacity(8);
    json.members(0, true, &mut kind, Some(&mut members))?;
    json.space();
    json.0.is_empty().then_some(FrameView { kind, members })
}

fn span(text: &str, part: &str) -> Range<usize> {
    let start = part.as_ptr() as usize - text.as_ptr() as usize;
    start..start + part.len()
}

/// The body of a validated raw JSON string.
fn string_body(raw: &str) -> Option<&str> {
    raw.strip_prefix('"')?.strip_suffix('"')
}

fn plain_string(raw: &str) -> Option<&str> {
    string_body(raw).filter(|s| !s.contains('\\'))
}

fn plain_u64(raw: &str) -> Option<u64> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    raw.parse().ok()
}

/// UTF-16 length of the decoded text of a validated raw JSON string body: each escape is one code
/// unit (a surrogate pair is two \u escapes).
fn escaped_utf16_len(body: &str) -> u64 {
    let mut units = 0u64;
    let mut chars = body.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if chars.next() == Some('u') {
                chars.nth(3);
            }
            units += 1;
        } else {
            units += c.len_utf16() as u64;
        }
    }
    units
}

/// The queued snapshot the new one replaces: the newest with the same key, searched back only to
/// the last fence, and only when the new one is not older.
pub(super) fn superseded(frames: &[Queued], new: &Supersede) -> Option<usize> {
    for (at, frame) in frames.iter().enumerate().rev() {
        if let Some(old) = &frame.supersede
            && old.key == new.key
        {
            return match (old.order, new.order) {
                (Some(old), Some(new)) if new < old => None,
                _ => Some(at),
            };
        }
        if frame.fence {
            return None;
        }
    }
    None
}

fn fence(kind: &str) -> bool {
    matches!(
        kind,
        "thread_reset"
            | "thread_caught_up"
            | "cards_reset"
            | "cards_caught_up"
            | "cards_changed"
            | "card_removed"
            | "card_page"
            | "page"
    )
}

pub(super) fn frame_info(text: &str, view: &FrameView<'_>) -> FrameInfo {
    FrameInfo {
        thread: view.one("threadId").and_then(plain_string).map(Box::from),
        supersede: supersede_key(view),
        stream: stream_part(text, view),
        fence: view.kind.is_some_and(fence),
    }
}

fn stream_part(text: &str, view: &FrameView<'_>) -> Option<StreamPart> {
    match view.kind? {
        "text_append" => {
            let offset = plain_u64(view.one("offset")?)?;
            let body = string_body(view.one("text")?)?;
            let replace = match view.members.iter().filter(|(k, _)| *k == "replace").count() {
                0 => false,
                1 if view.one("replace") == Some("true") => true,
                _ => return None,
            };
            Some(StreamPart {
                kind: StreamKind::Text,
                identity: view.identity(&["offset", "text", "replace"]),
                start: offset,
                end: offset.checked_add(escaped_utf16_len(body))?,
                epoch: 0,
                inner: span(text, body),
                cursor: 0..0,
                follows: !replace && offset > 0,
                head: replace || offset > 0,
            })
        }
        "terminal_output" => {
            // A gap or a reset makes the reader start over: such a frame neither joins nor takes followers.
            if view.has("gap") || view.has("reset") {
                return None;
            }
            let cursor = view.one("cursor")?;
            let fields = parse_frame(cursor)?;
            if fields.kind.is_some() || fields.members.len() != 2 {
                return None;
            }
            let epoch = plain_u64(fields.one("epoch")?)?;
            let position = plain_u64(fields.one("position")?)?;
            let body = string_body(view.one("data")?)?;
            Some(StreamPart {
                kind: StreamKind::Terminal,
                identity: view.identity(&["cursor", "data"]),
                start: position,
                end: position,
                epoch,
                inner: span(text, body),
                cursor: span(text, cursor),
                follows: true,
                head: true,
            })
        }
        _ => None,
    }
}

/// The subject of a status snapshot whose newest copy replaces older ones: the kind and every
/// member except the payload, plus the snapshot owner for an agent cursor. None for everything
/// else, a preview event that is not a picture, and a frame without its payload.
fn supersede_key(view: &FrameView<'_>) -> Option<Supersede> {
    let kind = view.kind?;
    let payload: &[&str] = match kind {
        "usage" | "agent_cursor" => &["snapshot"],
        "thread_usage" => &["usage", "updatedAt"],
        "thread_live_work" => &["work"],
        "vcs_status_changed" => &["revision", "status"],
        "preview_frame" => &["event"],
        _ => return None,
    };
    let mut key = view.identity(payload);
    for member in payload {
        view.one(member)?;
    }
    let mut order = None;
    match kind {
        "preview_frame" => {
            (parse_frame(view.one("event")?)?.kind == Some("frame")).then_some(())?;
        }
        "agent_cursor" => {
            // One cursor per owner and target; generation and sequence order its updates.
            let snapshot = parse_frame(view.one("snapshot")?)?;
            let owner = parse_frame(snapshot.one("identity")?)?;
            key.push_str("identity\0");
            key.push_str(&owner.identity(&["generation", "sequence"]));
            order = Some((
                plain_u64(owner.one("generation")?)?,
                plain_u64(owner.one("sequence")?)?,
            ));
        }
        _ => {}
    }
    Some(Supersede {
        key: key.into_boxed_str(),
        order,
    })
}

/// Borrow the unescaped top-level tag. Validate the entire frame so even a
/// truncated payload after a valid tag takes the immediate delivery path.
pub fn extract_frame_type(text: &str) -> &str {
    let mut json = Json(text);
    json.space();
    if !json.eat("{") {
        return "";
    }
    let mut kind = None;
    if json.members(0, true, &mut kind, None).is_none() {
        return "";
    }
    json.space();
    if json.0.is_empty() {
        kind.unwrap_or_default()
    } else {
        ""
    }
}

// The core has no runtime JSON dependency. Keep only a borrowed suffix and
// bound nesting so inspecting untrusted input never needs a heap stack.
struct Json<'a>(&'a str);

impl<'a> Json<'a> {
    fn space(&mut self) {
        self.0 = self.0.trim_start_matches([' ', '\t', '\r', '\n']);
    }

    fn eat(&mut self, token: &str) -> bool {
        if let Some(rest) = self.0.strip_prefix(token) {
            self.0 = rest;
            true
        } else {
            false
        }
    }

    /// At depth 0, top collects every member as (key, raw value).
    fn members(
        &mut self,
        depth: u8,
        object: bool,
        kind: &mut Option<&'a str>,
        mut top: Option<&mut Vec<(&'a str, &'a str)>>,
    ) -> Option<()> {
        let end = if object { "}" } else { "]" };
        self.space();
        if self.eat(end) {
            return Some(());
        }
        loop {
            self.space();
            let mut key = None;
            let tag = if object {
                let name = self.string(depth == 0)?;
                self.space();
                self.eat(":").then_some(())?;
                self.space();
                key = Some(name);
                depth == 0 && name == "type"
            } else {
                false
            };
            let value = self.0;
            if tag {
                if kind.is_some() {
                    return None;
                }
                *kind = Some(self.string(true)?);
            } else if self.eat("{") {
                (depth < 64).then_some(())?;
                self.members(depth + 1, true, kind, None)?;
            } else if self.eat("[") {
                (depth < 64).then_some(())?;
                self.members(depth + 1, false, kind, None)?;
            } else if self.0.starts_with('"') {
                self.string(false)?;
            } else if !(self.eat("true") || self.eat("false") || self.eat("null")) {
                self.number()?;
            }
            if let (Some(top), Some(key)) = (top.as_deref_mut(), key) {
                top.push((key, &value[..value.len() - self.0.len()]));
            }
            self.space();
            if self.eat(end) {
                return Some(());
            }
            self.eat(",").then_some(())?;
        }
    }

    fn string(&mut self, plain: bool) -> Option<&'a str> {
        self.eat("\"").then_some(())?;
        let start = self.0;
        loop {
            let n = self
                .0
                .bytes()
                .position(|b| matches!(b, b'"' | b'\\' | 0..=31))?;
            self.0 = &self.0[n..];
            if self.eat("\"") {
                return Some(&start[..start.len() - self.0.len() - 1]);
            }
            if plain || !self.eat("\\") {
                return None;
            }
            if self.eat("u") {
                match self.hex()? {
                    0xd800..=0xdbff => {
                        self.eat("\\u").then_some(())?;
                        (0xdc00..=0xdfff).contains(&self.hex()?).then_some(())?;
                    }
                    0xdc00..=0xdfff => return None,
                    _ => {}
                }
            } else {
                self.0 = self
                    .0
                    .strip_prefix(['"', '\\', '/', 'b', 'f', 'n', 'r', 't'])?;
            }
        }
    }

    fn hex(&mut self) -> Option<u16> {
        let digits = self.0.get(..4)?;
        if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        self.0 = &self.0[4..];
        u16::from_str_radix(digits, 16).ok()
    }

    fn digits(&mut self) -> Option<()> {
        let len = self.0.len();
        self.0 = self.0.trim_start_matches(|c: char| c.is_ascii_digit());
        (len != self.0.len()).then_some(())
    }

    fn number(&mut self) -> Option<()> {
        self.eat("-");
        if !self.eat("0") {
            self.digits()?;
        }
        if self.eat(".") {
            self.digits()?;
        }
        if self.eat("e") || self.eat("E") {
            if !self.eat("-") {
                self.eat("+");
            }
            self.digits()?;
        }
        Some(())
    }
}
