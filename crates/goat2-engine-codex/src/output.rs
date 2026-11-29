//! Live command output (Codex item/commandExecution/outputDelta) on its way to the host.
//!
//! GOAT's own secrets never reach the stream, also when Codex splits them across chunks: the
//! session's GOAT MCP bearer token (v1 apps/server/src/mcp/goatCredentialRedaction.ts redacts the
//! thread's MCP credential from command output, chunk-aware, @916b5ccc1b2) and the instance's
//! private home paths (never shown, owner decision). Each command keeps back only the tail of its
//! output that could still become one of those strings, and never cuts inside one.
//!
//! The live stream is also bounded per command: the host keeps a streaming item's text until the
//! item completes, so a verbose command could otherwise grow it without limit. After
//! [LIVE_OUTPUT_LIMIT] bytes the stream says so once and stops; the command goes on and its
//! completed item comes as usual. (v1 bounds this in its CommandOutputHub with a tail; a host-side
//! tail is the host's to add.)

/// Most bytes of one command's output streamed live.
pub const LIVE_OUTPUT_LIMIT: usize = 1024 * 1024;
/// What replaces the GOAT MCP credential.
pub const REDACTED_CREDENTIAL: &str = "[redacted]";
/// The line that ends a stream at [LIVE_OUTPUT_LIMIT].
pub const LIMIT_NOTICE: &str = "\n[GOAT shows the first 1 MiB of this command's output live]\n";
/// A held-back tail at least this long is hidden when the command completes (it may be most of
/// a secret); a shorter one ("/", "/Us") is shown.
const HIDE_TAIL_FROM: usize = 8;

/// The strings a session's command output must not show.
#[derive(Debug, Clone, Default)]
pub struct OutputRedaction {
    /// (secret, replacement), longest first.
    needles: Vec<(String, &'static str)>,
}

impl OutputRedaction {
    /// `bearer_token`: the session's GOAT MCP token; `home_paths`: the instance's private home
    /// as given and canonical (crate::home_layout::Redactor).
    pub fn new(bearer_token: &str, home_paths: &[String]) -> Self {
        let mut needles: Vec<(String, &'static str)> = Vec::new();
        if !bearer_token.is_empty() {
            needles.push((bearer_token.to_string(), REDACTED_CREDENTIAL));
        }
        for path in home_paths.iter().filter(|p| !p.is_empty()) {
            needles.push((path.clone(), crate::home_layout::REDACTED));
        }
        needles.sort_by_key(|(n, _)| std::cmp::Reverse(n.len()));
        needles.dedup_by(|a, b| a.0 == b.0);
        Self { needles }
    }

    fn replace_all(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        'scan: while !rest.is_empty() {
            for (needle, replacement) in &self.needles {
                if rest.starts_with(needle.as_str()) {
                    out.push_str(replacement);
                    rest = &rest[needle.len()..];
                    continue 'scan;
                }
            }
            let c = rest.chars().next().expect("non-empty");
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
        out
    }

    /// Every string (and object key) of a whole value with the secrets replaced: a tool output
    /// re-read in full (item.readOutput, the host's get_turn_item) obeys the live stream's rule.
    pub fn value_in_place(&self, value: &mut serde_json::Value) {
        if self.needles.is_empty() {
            return;
        }
        match value {
            serde_json::Value::String(s)
                if self.needles.iter().any(|(n, _)| s.contains(n.as_str())) =>
            {
                *s = self.replace_all(s);
            }
            serde_json::Value::Array(items) => {
                items.iter_mut().for_each(|v| self.value_in_place(v))
            }
            serde_json::Value::Object(map) => {
                let entries = std::mem::take(map);
                for (key, mut v) in entries {
                    self.value_in_place(&mut v);
                    map.insert(self.replace_all(&key), v);
                }
            }
            _ => {}
        }
    }

    /// Byte index where the text that may still become a secret starts: past every complete
    /// occurrence, the earliest suffix that is a proper prefix of a secret (len when none).
    fn held_from(&self, text: &str) -> usize {
        let longest = self.needles.first().map_or(0, |(n, _)| n.len());
        if longest == 0 {
            return text.len();
        }
        // Complete occurrences, scanned as replace_all does; nothing is held inside one.
        let mut after_match = 0;
        let mut i = 0;
        while i < text.len() {
            if let Some((n, _)) = self
                .needles
                .iter()
                .find(|(n, _)| text[i..].starts_with(n.as_str()))
            {
                // A complete secret that the rest of the text could still extend into a longer
                // one ("abc" of "abcdef" at the end): held whole, so the longer one is replaced
                // whole however the chunks fall.
                let rest = &text[i..];
                if self
                    .needles
                    .iter()
                    .any(|(m, _)| m.len() > rest.len() && m.starts_with(rest))
                {
                    return i;
                }
                i += n.len();
                after_match = i;
            } else {
                i += text[i..].chars().next().map_or(1, char::len_utf8);
            }
        }
        let from = after_match.max(text.len().saturating_sub(longest - 1));
        (from..text.len())
            .filter(|&at| text.is_char_boundary(at))
            .find(|&at| {
                let tail = &text[at..];
                self.needles
                    .iter()
                    .any(|(n, _)| n.len() > tail.len() && n.starts_with(tail))
            })
            .unwrap_or(text.len())
    }

    fn replacement_for_tail(&self, tail: &str) -> &'static str {
        self.needles
            .iter()
            .find(|(n, _)| n.starts_with(tail))
            .map_or(REDACTED_CREDENTIAL, |(_, r)| r)
    }
}

/// One command's live output.
#[derive(Debug, Default)]
pub struct CommandOutput {
    held: String,
    sent: usize,
    stopped: bool,
}

impl CommandOutput {
    /// A chunk from Codex; the text to stream now, if any.
    pub fn push(&mut self, redaction: &OutputRedaction, chunk: &str) -> Option<String> {
        if self.stopped {
            return None;
        }
        self.held.push_str(chunk);
        let at = redaction.held_from(&self.held);
        let ready = redaction.replace_all(&self.held[..at]);
        self.held.replace_range(..at, "");
        self.send(ready)
    }

    /// The command completed: what is still held, shown when too short to be a secret.
    pub fn finish(&mut self, redaction: &OutputRedaction) -> Option<String> {
        if self.stopped || self.held.is_empty() {
            return None;
        }
        let tail = std::mem::take(&mut self.held);
        let shown = if tail.chars().count() >= HIDE_TAIL_FROM {
            redaction.replacement_for_tail(&tail).to_string()
        } else {
            // Short, but it may hold a complete short secret.
            redaction.replace_all(&tail)
        };
        self.send(shown)
    }

    fn send(&mut self, mut text: String) -> Option<String> {
        if text.is_empty() {
            return None;
        }
        let room = LIVE_OUTPUT_LIMIT - self.sent;
        if text.len() > room {
            let mut cut = room;
            while !text.is_char_boundary(cut) {
                cut -= 1;
            }
            text.truncate(cut);
            text.push_str(LIMIT_NOTICE);
            self.stopped = true;
            self.held.clear();
        }
        self.sent += text.len();
        Some(text)
    }
}
