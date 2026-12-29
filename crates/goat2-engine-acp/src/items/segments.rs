use goat2_contracts::ItemId;
use serde_json::Value;

/// v1 `update.messageId` of a text chunk (adapter.ts:3966, :3979); empty counts as none
/// (v1 `messageId || null`, adapter.ts:1520). Full `agent_message` / `agent_thought` updates
/// keep appending to the open segment as before.
pub(super) fn chunk_message_id(update: &Value) -> Option<String> {
    match update.get("sessionUpdate").and_then(Value::as_str) {
        Some("agent_message_chunk" | "agent_thought_chunk") => update
            .get("messageId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .map(str::to_owned),
        _ => None,
    }
}

#[derive(Debug)]
pub(super) struct Segment {
    pub(super) item_id: ItemId,
    pub(super) text: String,
    pub(super) started_ms: i64,
    /// The agent's `messageId` (v1 `sourceMessageId`): a tool does not close a named segment.
    pub(super) message_id: Option<String>,
    /// Taken at the first visible text (v1 `resolveItemOrdinal` at the first emission,
    /// adapter.ts:1115-1122, :1304), so a segment that continues across a tool stays above it.
    pub(super) ordinal: Option<u32>,
    /// The markdown state at the end of [Self::text] (owner decision G19).
    pub(super) scan: MarkdownScan,
    /// Bytes appended since a tool found this segment (without a `messageId`) inside an
    /// unfinished markdown construct and kept it open; None while it is not held.
    pub(super) held: Option<usize>,
    /// True once a newly projected tool call occurred after this segment opened; consecutive
    /// `messageId` switches without intervening work coalesce into one continuous reply.
    pub(super) work_intervened: bool,
    /// An image was shown below this reply: text that comes now starts another one.
    pub(super) image_follows: bool,
    /// Cuts a prompt-template turn the agent echoed into its reply (assistant segments only).
    pub(super) echo: super::echo_guard::EchoGuard,
}

/// Most text a held segment takes after the tool that would have closed it (owner decision G19).
pub(super) const HOLD_MAX_BYTES: usize = 2048;

/// Owner decision G19, a deliberate step beyond v1: whether streamed markdown ends inside a
/// construct that a tool call must not cut. Conservative by design: an unclosed `[` or `](`
/// link, open inline code (a backtick run waiting for a run of the same length), an open code
/// fence (a line starting with three or more backticks), or a URL token (`scheme://` with no
/// whitespace after it). A blank line ends links and inline code, as markdown paragraphs do.
#[derive(Debug, Clone, Default)]
pub(super) struct MarkdownScan {
    in_fence: bool,
    /// Length of the backtick run that opened inline code.
    inline: Option<usize>,
    /// Backticks seen in a row, not yet resolved.
    run: usize,
    run_at_line_start: bool,
    brackets: usize,
    /// The last character closed a `[...]` (a `(` next opens a link destination).
    after_bracket: bool,
    /// Inside a link destination, with its nested parenthesis depth.
    dest: Option<usize>,
    url: bool,
    escaped: bool,
    /// Some(n) while the current line holds only n spaces.
    line_indent: Option<usize>,
    line_blank: bool,
    tail: [char; 3],
    /// The last character closed a construct.
    closed: bool,
    last_ws: bool,
}

impl MarkdownScan {
    pub(super) fn new() -> Self {
        Self {
            line_indent: Some(0),
            line_blank: true,
            ..Self::default()
        }
    }

    pub(super) fn feed(&mut self, text: &str) {
        for c in text.chars() {
            self.push(c);
        }
    }

    fn remember(&mut self, c: char) {
        self.tail = [self.tail[1], self.tail[2], c];
    }

    /// Resolve a pending backtick run; true when it closed a fence or inline code.
    fn resolve_run(&mut self) -> bool {
        let n = std::mem::take(&mut self.run);
        if n == 0 {
            return false;
        }
        if self.run_at_line_start && n >= 3 && self.inline.is_none() {
            self.in_fence = !self.in_fence;
            if self.in_fence {
                self.brackets = 0;
                self.dest = None;
                self.url = false;
            }
            return !self.in_fence;
        }
        if self.in_fence {
            return false;
        }
        match self.inline {
            Some(open) if open == n => {
                self.inline = None;
                true
            }
            Some(_) => false,
            None => {
                self.inline = Some(n);
                false
            }
        }
    }

    fn push(&mut self, c: char) {
        let in_code = self.in_fence || self.inline.is_some();
        // An escaped backtick outside code is literal.
        if c == '`' && (in_code || !self.escaped) {
            if self.run == 0 {
                self.run_at_line_start = self.line_indent.is_some_and(|n| n <= 3);
            }
            self.run += 1;
            self.line_indent = None;
            self.line_blank = false;
            self.closed = false;
            self.last_ws = false;
            self.after_bracket = false;
            self.remember(c);
            return;
        }
        self.resolve_run();
        self.closed = false;
        let ws = c.is_whitespace();
        self.last_ws = ws;
        if c == '\n' {
            if self.line_blank && !self.in_fence {
                self.brackets = 0;
                self.inline = None;
            }
            self.dest = None;
            self.url = false;
            self.escaped = false;
            self.after_bracket = false;
            self.line_indent = Some(0);
            self.line_blank = true;
            self.remember(c);
            return;
        }
        self.line_indent = match self.line_indent {
            Some(n) if c == ' ' => Some(n + 1),
            _ => None,
        };
        if !ws {
            self.line_blank = false;
        }
        let after_bracket = std::mem::take(&mut self.after_bracket);
        if self.in_fence || self.inline.is_some() {
            self.escaped = false;
        } else if std::mem::take(&mut self.escaped) {
            // An escaped character is literal.
        } else if c == '\\' {
            self.escaped = true;
        } else if ws {
            self.url = false;
        } else if let Some(depth) = self.dest {
            match c {
                '(' => self.dest = Some(depth + 1),
                ')' if depth == 0 => {
                    self.dest = None;
                    self.closed = true;
                }
                ')' => self.dest = Some(depth - 1),
                _ => {}
            }
        } else if !self.url {
            match c {
                '(' if after_bracket => self.dest = Some(0),
                '[' => self.brackets += 1,
                ']' if self.brackets > 0 => {
                    self.brackets -= 1;
                    self.after_bracket = true;
                }
                '/' if self.tail[1] == ':'
                    && self.tail[2] == '/'
                    && self.tail[0].is_ascii_alphanumeric() =>
                {
                    self.url = true;
                }
                _ => {}
            }
        }
        self.remember(c);
    }

    /// The state with a trailing backtick run resolved.
    pub(super) fn settled(&self) -> Self {
        let mut state = self.clone();
        if state.run > 0 {
            state.closed = state.resolve_run();
        }
        state
    }

    /// The text ends inside a link, inline code, a code fence or a URL token.
    pub(super) fn unfinished(&self) -> bool {
        let s = self.settled();
        s.in_fence || s.inline.is_some() || s.brackets > 0 || s.dest.is_some() || s.url
    }

    /// The text ends inside a code fence, where Markdown is shown as it is.
    pub(super) fn in_code_fence(&self) -> bool {
        self.settled().in_fence
    }

    /// The text ends at whitespace or at the character that closed a construct.
    pub(super) fn at_boundary(&self) -> bool {
        let s = self.settled();
        s.last_ws || s.closed
    }
}
