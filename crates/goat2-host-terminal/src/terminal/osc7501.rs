//! OSC 7501 Program State Protocol streaming parser, sanitizer, and bounded LRU store (`Part 8-3 §4.1`).
//!
//! Supports key=value frames (`]7501;state=...`, `]7501;clear`, `]7501;?`, fields split by `;` or `:`, see [kv]) and structured JSON payloads (`]7501;{...}`), as well as host-boundary ingestion of
//! `herdr-core` `status` events. Enforces strict anti-DoS caps, discards C0/DEL/C1 control chars,
//! strips Unicode Bidi chars, expires previous state on `OSC 133;A`, and yields to explicit active
//! native agent self-reported status.

use std::collections::{HashMap, VecDeque};

use serde::Deserialize;
use serde_json::Value;

mod kv;

pub const OSC_MAX_RAW_BYTES: usize = 4096;
pub const OSC_MAX_MESSAGE_BYTES: usize = 2048;
pub const OSC_MAX_TITLE_BYTES: usize = 192;
pub const OSC_MAX_ID_BYTES: usize = 128;
pub const OSC_MAX_JSON_DEPTH: usize = 8;
pub const OSC_MAX_LRU_RECORDS: usize = 256;
/// Maximum keyed child records retained alongside the pinned root slot so total records never exceed 256.
const MAX_CHILD_RECORDS: usize = OSC_MAX_LRU_RECORDS - 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProgramStateKind {
    Idle,
    Working,
    Done,
    Blocked,
    Error,
    Clear,
}

impl ProgramStateKind {
    fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "idle" => Some(Self::Idle),
            "working" => Some(Self::Working),
            "done" => Some(Self::Done),
            "blocked" => Some(Self::Blocked),
            "error" => Some(Self::Error),
            "clear" => Some(Self::Clear),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockedKind {
    Permission,
    Question,
    Auth,
}

impl BlockedKind {
    fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "permission" => Some(Self::Permission),
            "question" => Some(Self::Question),
            "auth" => Some(Self::Auth),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProgramStateSource {
    Osc7501,
    NativeAgent,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgramStateRecord {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub state: ProgramStateKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_kind: Option<BlockedKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
    #[serde(default)]
    pub title_truncated: bool,
    #[serde(default)]
    pub message_truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeAgentStatus {
    pub state: ProgramStateKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_kind: Option<BlockedKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EffectiveProgramState {
    pub source: ProgramStateSource,
    pub state: ProgramStateKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_kind: Option<BlockedKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
    #[serde(default)]
    pub title_truncated: bool,
    #[serde(default)]
    pub message_truncated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OscParseRejectReason {
    RawSequenceTooLong,
    NestingDepthExceeded,
    InvalidUtf8,
    InvalidSyntax,
    InvalidState,
    InvalidBlockedKind,
    InvalidProgress,
    InvalidId,
    InvalidRevision,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Osc7501Event {
    Update(ProgramStateRecord),
    PromptMarker133A,
    CapabilityQuery,
    /// OSC 7577 ([ResumeReport]).
    Resume(ResumeReport),
    Rejected(OscParseRejectReason),
}

/// A program told the terminal how to start it again, or took that back (OSC 7577). The command stays in the output:
/// only herdr-core can check the report's signature, and only it starts the program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResumeReport {
    pub pid: u32,
    pub announced: bool,
}

/// "pid=..:time=..:argv=..[:cwd=..]:mac=.." or with "clear=1" in place of argv. The signature is last.
fn parse_resume(payload: &[u8]) -> Option<ResumeReport> {
    let (body, mac) = std::str::from_utf8(payload).ok()?.rsplit_once(":mac=")?;
    let signed = mac.len() == 64 && mac.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    let field = |name: &str| {
        body.split(':')
            .find_map(|field| field.strip_prefix(name)?.strip_prefix('='))
    };
    field("time")?.parse::<u64>().ok()?;
    let pid = field("pid")?.parse().ok()?;
    let announced = match (field("argv"), field("clear")) {
        (Some(argv), None) if !argv.is_empty() => true,
        (None, Some("1")) => false,
        _ => return None,
    };
    signed.then_some(ResumeReport { pid, announced })
}

fn is_bidi_char(c: char) -> bool {
    matches!(
        c,
        '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

fn is_disallowed_control(c: char) -> bool {
    c <= '\u{001F}' || c == '\u{007F}' || ('\u{0080}'..='\u{009F}').contains(&c)
}

/// Discards C0/DEL/C1 control characters and strips Unicode Bidi characters, then truncates to
/// `max_bytes` on a UTF-8 character boundary.
pub fn sanitize_and_truncate(raw: &str, max_bytes: usize) -> (String, bool) {
    let mut out = String::with_capacity(raw.len().min(max_bytes));
    let mut truncated = false;
    for c in raw.chars() {
        if is_disallowed_control(c) || is_bidi_char(c) {
            continue;
        }
        let len = c.len_utf8();
        if out.len().saturating_add(len) > max_bytes {
            truncated = true;
            break;
        }
        out.push(c);
    }
    (out, truncated)
}

/// Strict ID validation: never truncates or strips IDs (preventing key collisions).
pub fn validate_record_id(raw: &str) -> Result<String, OscParseRejectReason> {
    if raw.is_empty() || raw.len() > OSC_MAX_ID_BYTES {
        return Err(OscParseRejectReason::InvalidId);
    }
    if !raw
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'/' | b'-'))
    {
        return Err(OscParseRejectReason::InvalidId);
    }
    Ok(raw.to_owned())
}

/// Non-recursive O(N) JSON nesting depth check executed before `serde_json` deserialization.
pub fn check_json_nesting_depth(bytes: &[u8], max_depth: usize) -> bool {
    let mut in_string = false;
    let mut escaped = false;
    let mut depth = 0usize;
    for &b in bytes {
        if in_string {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
            continue;
        }
        match b {
            b'"' => in_string = true,
            b'{' | b'[' => {
                depth = depth.saturating_add(1);
                if depth > max_depth {
                    return false;
                }
            }
            b'}' | b']' => {
                depth = depth.saturating_sub(1);
            }
            _ => {}
        }
    }
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OscMode {
    Detecting,
    Osc7501,
    Osc7577,
    Osc133,
    Overflow7501,
    IgnoreOther,
}

#[derive(Debug)]
enum ParserState {
    Ground {
        utf8_remaining: u8,
    },
    Escape,
    Osc {
        raw_len: usize,
        mode: OscMode,
        buf: Vec<u8>,
        esc_pending: bool,
    },
}

/// Streaming byte parser for `OSC 7501` program-state notifications, `OSC 7577` resume reports and `OSC 133;A`
/// prompt markers.
#[derive(Debug)]
pub struct Osc7501Parser {
    state: ParserState,
}

impl Default for Osc7501Parser {
    fn default() -> Self {
        Self::new()
    }
}

impl Osc7501Parser {
    pub fn new() -> Self {
        Self {
            state: ParserState::Ground { utf8_remaining: 0 },
        }
    }

    pub fn reset(&mut self) {
        self.state = ParserState::Ground { utf8_remaining: 0 };
    }

    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Osc7501Event> {
        let mut out = Vec::new();
        for &b in bytes {
            self.step(b, &mut out);
        }
        out
    }

    fn step(&mut self, byte: u8, out: &mut Vec<Osc7501Event>) {
        match &mut self.state {
            ParserState::Ground { utf8_remaining } => {
                if *utf8_remaining > 0 {
                    if (byte & 0xC0) == 0x80 {
                        *utf8_remaining -= 1;
                        return;
                    }
                    *utf8_remaining = 0;
                }
                match byte {
                    0x1b => {
                        self.state = ParserState::Escape;
                    }
                    0x9d => {
                        self.state = ParserState::Osc {
                            raw_len: 1,
                            mode: OscMode::Detecting,
                            buf: Vec::new(),
                            esc_pending: false,
                        };
                    }
                    0xC2..=0xDF => *utf8_remaining = 1,
                    0xE0..=0xEF => *utf8_remaining = 2,
                    0xF0..=0xF4 => *utf8_remaining = 3,
                    _ => {}
                }
            }
            ParserState::Escape => match byte {
                0x5d => {
                    self.state = ParserState::Osc {
                        raw_len: 2,
                        mode: OscMode::Detecting,
                        buf: Vec::new(),
                        esc_pending: false,
                    };
                }
                0x1b => {}
                _ => {
                    self.state = ParserState::Ground { utf8_remaining: 0 };
                }
            },
            ParserState::Osc {
                raw_len,
                mode,
                buf,
                esc_pending,
            } => {
                if *esc_pending {
                    if byte == 0x5c {
                        *raw_len = raw_len.saturating_add(1);
                        let exceeded = *raw_len > OSC_MAX_RAW_BYTES;
                        let finished_mode = *mode;
                        let data = std::mem::take(buf);
                        self.state = ParserState::Ground { utf8_remaining: 0 };
                        finish_osc(finished_mode, exceeded, &data, out);
                        return;
                    }
                    if byte == 0x5d {
                        self.state = ParserState::Osc {
                            raw_len: 2,
                            mode: OscMode::Detecting,
                            buf: Vec::new(),
                            esc_pending: false,
                        };
                        return;
                    }
                    if byte == 0x1b {
                        self.state = ParserState::Escape;
                        return;
                    }
                    self.state = ParserState::Ground { utf8_remaining: 0 };
                    return;
                }

                match byte {
                    0x07 => {
                        *raw_len = raw_len.saturating_add(1);
                        let exceeded = *raw_len > OSC_MAX_RAW_BYTES;
                        let finished_mode = *mode;
                        let data = std::mem::take(buf);
                        self.state = ParserState::Ground { utf8_remaining: 0 };
                        finish_osc(finished_mode, exceeded, &data, out);
                    }
                    0x1b => {
                        *raw_len = raw_len.saturating_add(1);
                        *esc_pending = true;
                    }
                    0x18 | 0x1a => {
                        self.state = ParserState::Ground { utf8_remaining: 0 };
                    }
                    _ => {
                        *raw_len = raw_len.saturating_add(1);
                        if matches!(*mode, OscMode::IgnoreOther | OscMode::Overflow7501) {
                            return;
                        }
                        if *raw_len > OSC_MAX_RAW_BYTES {
                            let is_7501 = *mode == OscMode::Osc7501
                                || (*mode == OscMode::Detecting && looks_like_7501_prefix(buf));
                            buf.clear();
                            buf.shrink_to(0);
                            *mode = if is_7501 {
                                OscMode::Overflow7501
                            } else {
                                OscMode::IgnoreOther
                            };
                            return;
                        }
                        // Keep raw C0 bytes in the bounded buffer so `validate_record_id` rejects
                        // any C0 in `id` while `sanitize_and_truncate` discards C0 in `title`/`message`.
                        buf.push(byte);
                        if *mode == OscMode::Detecting {
                            if byte == b';' {
                                if buf.as_slice() == b"7501;" {
                                    *mode = OscMode::Osc7501;
                                    buf.clear();
                                } else if buf.as_slice() == b"7577;" {
                                    *mode = OscMode::Osc7577;
                                    buf.clear();
                                } else if buf.as_slice() == b"133;" {
                                    *mode = OscMode::Osc133;
                                    buf.clear();
                                } else {
                                    *mode = OscMode::IgnoreOther;
                                    buf.clear();
                                    buf.shrink_to(0);
                                }
                            } else if buf.len() > 4 || !looks_like_known_prefix(buf) {
                                *mode = OscMode::IgnoreOther;
                                buf.clear();
                                buf.shrink_to(0);
                            }
                        }
                    }
                }
            }
        }
    }
}

fn looks_like_7501_prefix(buf: &[u8]) -> bool {
    b"7501;".starts_with(buf)
}

fn looks_like_known_prefix(buf: &[u8]) -> bool {
    [&b"7501;"[..], b"7577;", b"133;"]
        .iter()
        .any(|known| known.starts_with(buf))
}

fn finish_osc(mode: OscMode, exceeded: bool, data: &[u8], out: &mut Vec<Osc7501Event>) {
    match mode {
        OscMode::Overflow7501 => {
            out.push(Osc7501Event::Rejected(
                OscParseRejectReason::RawSequenceTooLong,
            ));
        }
        OscMode::Osc7501 => {
            if exceeded {
                out.push(Osc7501Event::Rejected(
                    OscParseRejectReason::RawSequenceTooLong,
                ));
                return;
            }
            out.push(parse_7501_payload(data));
        }
        OscMode::Osc7577 => {
            if !exceeded && let Some(report) = parse_resume(data) {
                out.push(Osc7501Event::Resume(report));
            }
        }
        OscMode::Osc133 => {
            if !exceeded && is_prompt_marker_133a(data) {
                out.push(Osc7501Event::PromptMarker133A);
            }
        }
        OscMode::Detecting | OscMode::IgnoreOther => {}
    }
}

fn is_prompt_marker_133a(payload: &[u8]) -> bool {
    payload == b"A" || payload.starts_with(b"A;")
}

#[derive(Deserialize)]
struct RawJson7501 {
    state: String,
    #[serde(default, alias = "blockedKind", alias = "blocked_kind", alias = "kind")]
    blocked_kind: Option<String>,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default, alias = "msg")]
    message: Option<String>,
    #[serde(default)]
    progress: Option<u64>,
    #[serde(default, alias = "rev")]
    revision: Option<u64>,
}

fn parse_7501_payload(payload: &[u8]) -> Osc7501Event {
    let Ok(text) = std::str::from_utf8(payload) else {
        return Osc7501Event::Rejected(OscParseRejectReason::InvalidUtf8);
    };
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Osc7501Event::Rejected(OscParseRejectReason::InvalidSyntax);
    }
    if trimmed == "?" || trimmed.starts_with("?:") {
        return Osc7501Event::CapabilityQuery;
    }
    if trimmed.starts_with('{') {
        return parse_7501_json(trimmed.as_bytes());
    }
    kv::parse(trimmed)
}

fn parse_7501_json(bytes: &[u8]) -> Osc7501Event {
    if !check_json_nesting_depth(bytes, OSC_MAX_JSON_DEPTH) {
        return Osc7501Event::Rejected(OscParseRejectReason::NestingDepthExceeded);
    }
    let Ok(raw) = serde_json::from_slice::<RawJson7501>(bytes) else {
        return Osc7501Event::Rejected(OscParseRejectReason::InvalidSyntax);
    };
    build_record(
        &raw.state,
        raw.blocked_kind.as_deref(),
        raw.id.as_deref(),
        raw.title.as_deref(),
        raw.message.as_deref(),
        raw.progress,
        raw.revision,
    )
}

fn build_record(
    state_raw: &str,
    blocked_kind_raw: Option<&str>,
    id_raw: Option<&str>,
    title_raw: Option<&str>,
    message_raw: Option<&str>,
    progress_raw: Option<u64>,
    revision: Option<u64>,
) -> Osc7501Event {
    let Some(state) = ProgramStateKind::parse(state_raw) else {
        return Osc7501Event::Rejected(OscParseRejectReason::InvalidState);
    };
    let blocked_kind = match blocked_kind_raw {
        Some(raw) => match BlockedKind::parse(raw) {
            Some(kind) => Some(kind),
            None => return Osc7501Event::Rejected(OscParseRejectReason::InvalidBlockedKind),
        },
        None => None,
    };
    let blocked_kind = if state == ProgramStateKind::Blocked {
        blocked_kind
    } else {
        None
    };
    let id = match id_raw {
        Some(raw) => match validate_record_id(raw) {
            Ok(valid) => Some(valid),
            Err(reason) => return Osc7501Event::Rejected(reason),
        },
        None => None,
    };
    let progress = match progress_raw {
        Some(p) if p <= 100 => Some(p as u8),
        Some(_) => return Osc7501Event::Rejected(OscParseRejectReason::InvalidProgress),
        None => None,
    };
    let (title, title_truncated) = match title_raw {
        Some(raw) => {
            let (clean, trunc) = sanitize_and_truncate(raw, OSC_MAX_TITLE_BYTES);
            (Some(clean), trunc)
        }
        None => (None, false),
    };
    let (message, message_truncated) = match message_raw {
        Some(raw) => {
            let (clean, trunc) = sanitize_and_truncate(raw, OSC_MAX_MESSAGE_BYTES);
            (Some(clean), trunc)
        }
        None => (None, false),
    };

    Osc7501Event::Update(ProgramStateRecord {
        id,
        state,
        blocked_kind,
        title,
        message,
        progress,
        revision,
        title_truncated,
        message_truncated,
    })
}

#[derive(Debug, Default)]
struct RecordSlot {
    active: Option<ProgramStateRecord>,
    last_revision: Option<u64>,
}

impl RecordSlot {
    fn accepts_revision(&self, incoming: Option<u64>) -> bool {
        match (self.last_revision, incoming) {
            (Some(prev), Some(next)) => next > prev,
            (Some(_), None) => false,
            (None, _) => true,
        }
    }

    fn apply(&mut self, record: ProgramStateRecord) {
        if let Some(rev) = record.revision {
            self.last_revision = Some(rev);
        }
        if record.state == ProgramStateKind::Clear {
            self.active = None;
        } else {
            self.active = Some(record);
        }
    }

    fn expire(&mut self) {
        self.active = None;
    }
}

/// Bounded per-terminal program state store combining streaming `OSC 7501` updates, `OSC 133;A`
/// prompt expiration, `herdr-core` status events, and explicit native agent status precedence.
#[derive(Debug, Default)]
pub struct ProgramStateStore {
    parser: Osc7501Parser,
    /// Pinned root OSC 7501 slot (never evicted by child LRU churn).
    root: RecordSlot,
    /// Bounded keyed child record slots (`<= 255` so root + children <= 256).
    children: HashMap<String, RecordSlot>,
    child_lru: VecDeque<String>,
    native_agent: Option<NativeAgentStatus>,
    /// The last word on OSC 7577 in the output this host has followed. None before one.
    resume: Option<ResumeReport>,
}

impl ProgramStateStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds raw PTY output bytes into the streaming parser and updates the store.
    /// Returns `true` iff the effective program state changed (coalescing redundant updates).
    pub fn feed_bytes(&mut self, bytes: &[u8]) -> bool {
        let events = self.parser.feed(bytes);
        if events.is_empty() {
            return false;
        }
        let before = self.effective_status();
        for event in events {
            self.apply_event_inner(event);
        }
        before != self.effective_status()
    }

    pub fn apply_event(&mut self, event: Osc7501Event) -> bool {
        let before = self.effective_status();
        self.apply_event_inner(event);
        before != self.effective_status()
    }

    fn apply_event_inner(&mut self, event: Osc7501Event) {
        match event {
            Osc7501Event::Update(record) => match record.id.clone() {
                None => {
                    if self.root.accepts_revision(record.revision) {
                        self.root.apply(record);
                    }
                }
                Some(id) => {
                    if let Some(slot) = self.children.get_mut(&id) {
                        if slot.accepts_revision(record.revision) {
                            slot.apply(record);
                            self.touch_child(&id);
                        }
                    } else {
                        if self.children.len() >= MAX_CHILD_RECORDS
                            && let Some(oldest) = self.child_lru.pop_front()
                        {
                            self.children.remove(&oldest);
                        }
                        let mut slot = RecordSlot::default();
                        slot.apply(record);
                        self.children.insert(id.clone(), slot);
                        self.child_lru.push_back(id);
                    }
                }
            },
            Osc7501Event::PromptMarker133A => {
                // Expire active OSC 7501 records while keeping revision tombstones so delayed
                // stale packets cannot resurrect expired state.
                self.root.expire();
                for slot in self.children.values_mut() {
                    slot.expire();
                }
                // Back at the shell: the program is gone.
                if let Some(resume) = &mut self.resume {
                    resume.announced = false;
                }
            }
            Osc7501Event::Resume(report) => {
                // A program that ends late does not take back what the next one announced.
                let foreign = |last: ResumeReport| last.announced && last.pid != report.pid;
                if report.announced || !self.resume.is_some_and(foreign) {
                    self.resume = Some(report);
                }
            }
            Osc7501Event::CapabilityQuery | Osc7501Event::Rejected(_) => {}
        }
    }

    fn touch_child(&mut self, id: &str) {
        if let Some(pos) = self.child_lru.iter().position(|k| k == id) {
            self.child_lru.remove(pos);
        }
        self.child_lru.push_back(id.to_owned());
    }

    /// Ingests and sanitizes a `herdr-core` `status` event (`status` root + optional `records` map)
    /// through the same host-boundary caps, C0/Bidi sanitization, and native-agent precedence.
    pub fn apply_hc_status_event(&mut self, data: &Value) -> bool {
        let before = self.effective_status();
        if let Some(status_val) = data.get("status") {
            if status_val.is_null() {
                self.root.expire();
            } else if let Some(Osc7501Event::Update(record)) =
                parse_hc_status_object(None, status_val)
            {
                // herdr-core 0.1.22 status snapshots omit `revision`; enforce revision monotonicity
                // when present, otherwise accept the authoritative core snapshot.
                if record.revision.is_none() || self.root.accepts_revision(record.revision) {
                    self.root.apply(record);
                }
            }
        }
        if let Some(records) = data.get("records").and_then(Value::as_object) {
            for (key, val) in records.iter().take(OSC_MAX_LRU_RECORDS) {
                if let Some(Osc7501Event::Update(record)) =
                    parse_hc_status_object(Some(key.as_str()), val)
                    && let Some(id) = record.id.clone()
                {
                    if let Some(slot) = self.children.get_mut(&id) {
                        if record.revision.is_none() || slot.accepts_revision(record.revision) {
                            slot.apply(record);
                            self.touch_child(&id);
                        }
                    } else {
                        if self.children.len() >= MAX_CHILD_RECORDS
                            && let Some(oldest) = self.child_lru.pop_front()
                        {
                            self.children.remove(&oldest);
                        }
                        let mut slot = RecordSlot::default();
                        slot.apply(record);
                        self.children.insert(id.clone(), slot);
                        self.child_lru.push_back(id);
                    }
                }
            }
        }
        before != self.effective_status()
    }

    /// Sets or clears explicit native agent self-reported status. When active, OSC 7501 yields to
    /// this status until cleared (`None` or `ProgramStateKind::Clear`).
    pub fn set_native_agent_status(&mut self, status: Option<NativeAgentStatus>) -> bool {
        let before = self.effective_status();
        self.native_agent = status.and_then(|s| {
            if s.state == ProgramStateKind::Clear {
                return None;
            }
            let title = s
                .title
                .as_deref()
                .map(|t| sanitize_and_truncate(t, OSC_MAX_TITLE_BYTES).0);
            let message = s
                .message
                .as_deref()
                .map(|m| sanitize_and_truncate(m, OSC_MAX_MESSAGE_BYTES).0);
            let blocked_kind = if s.state == ProgramStateKind::Blocked {
                s.blocked_kind
            } else {
                None
            };
            Some(NativeAgentStatus {
                state: s.state,
                blocked_kind,
                title,
                message,
            })
        });
        before != self.effective_status()
    }

    /// Returns the effective program state: explicit active native agent status wins over OSC 7501.
    pub fn effective_status(&self) -> Option<EffectiveProgramState> {
        if let Some(native) = &self.native_agent {
            return Some(EffectiveProgramState {
                source: ProgramStateSource::NativeAgent,
                state: native.state,
                blocked_kind: native.blocked_kind,
                id: None,
                title: native.title.clone(),
                message: native.message.clone(),
                progress: None,
                revision: None,
                title_truncated: false,
                message_truncated: false,
            });
        }
        self.root.active.as_ref().map(|r| EffectiveProgramState {
            source: ProgramStateSource::Osc7501,
            state: r.state,
            blocked_kind: r.blocked_kind,
            id: r.id.clone(),
            title: r.title.clone(),
            message: r.message.clone(),
            progress: r.progress,
            revision: r.revision,
            title_truncated: r.title_truncated,
            message_truncated: r.message_truncated,
        })
    }

    pub fn osc_root_record(&self) -> Option<&ProgramStateRecord> {
        self.root.active.as_ref()
    }

    pub fn get_record(&self, id: &str) -> Option<&ProgramStateRecord> {
        self.children.get(id).and_then(|slot| slot.active.as_ref())
    }

    /// Total retained slots (pinned root slot when populated/tombstoned + child LRU slots), always `<= 256`.
    pub fn record_count(&self) -> usize {
        let root_count =
            usize::from(self.root.active.is_some() || self.root.last_revision.is_some());
        root_count + self.children.len()
    }

    pub fn reset_parser(&mut self) {
        self.parser.reset();
        // What was printed while nobody followed the output is not known.
        self.resume = None;
    }

    /// Whether a program here told the terminal how to start it again. None when this host has not seen a word on it.
    pub fn resume_announced(&self) -> Option<bool> {
        self.resume.map(|report| report.announced)
    }
}

fn parse_hc_status_object(id: Option<&str>, val: &Value) -> Option<Osc7501Event> {
    let obj = val.as_object()?;
    let state = obj.get("state").and_then(Value::as_str)?;
    let blocked_kind = obj
        .get("kind")
        .or_else(|| obj.get("blockedKind"))
        .or_else(|| obj.get("blocked_kind"))
        .and_then(Value::as_str);
    let title = obj.get("title").and_then(Value::as_str);
    let message = obj
        .get("msg")
        .or_else(|| obj.get("message"))
        .and_then(Value::as_str);
    let progress = obj.get("progress").and_then(Value::as_u64);
    let revision = obj
        .get("revision")
        .or_else(|| obj.get("rev"))
        .and_then(Value::as_u64);
    Some(build_record(
        state,
        blocked_kind,
        id,
        title,
        message,
        progress,
        revision,
    ))
}
