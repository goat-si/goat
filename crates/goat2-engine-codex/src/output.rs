//! Redact the session MCP token and private home paths across command output chunks. Hold back just
//! the suffix that could complete a match (goatCredentialRedaction.ts). Stop streaming once at
//! [LIVE_OUTPUT_LIMIT] bytes to bound host memory. The command continues and still reports
//! completion.

/// Most bytes of one command's output streamed live.
pub const LIVE_OUTPUT_LIMIT: usize = 1024 * 1024;
pub use goat2_engine_api::REDACTED_CREDENTIAL;
/// The line that ends a stream at [LIVE_OUTPUT_LIMIT].
pub const LIMIT_NOTICE: &str = "\n[GOAT shows the first 1 MiB of this command's output live]\n";
/// A held-back tail at least this long is hidden when the command completes (it may be most of
/// a secret); a shorter one ("/", "/Us") is shown.
const HIDE_TAIL_FROM: usize = 8;

/// The strings a session's command output must not show.
#[derive(Debug, Clone, Default)]
pub struct OutputRedaction {
    inner: goat2_engine_api::ToolRedaction,
}

impl OutputRedaction {
    /// `bearer_token`: the session's GOAT MCP token; `home_paths`: the instance's private home
    /// as given and canonical (crate::home_layout::Redactor).
    pub fn new(bearer_token: &str, home_paths: &[String]) -> Self {
        Self {
            inner: goat2_engine_api::ToolRedaction::from_paths(bearer_token, home_paths),
        }
    }

    /// Adds additional exact-match secret needles (for example redactable external MCP server
    /// secrets), preserving longest-first order and deduplication.
    pub fn with_extra_secrets<'a>(mut self, secrets: impl IntoIterator<Item = &'a str>) -> Self {
        self.inner = self.inner.with_extra_secrets(secrets);
        self
    }

    fn replace_all(&self, text: &str) -> String {
        self.inner.replace_all(text)
    }

    /// Scrubs text through session needles (bearer token, private home, external MCP secrets) and
    /// the shared credential ruleset.
    pub fn scrub_output_text(&self, text: &str) -> String {
        self.inner.scrub_output_text(text)
    }

    /// Every string (and object key) of a whole value with the secrets replaced: a tool output
    /// re-read in full (item.readOutput, the host's get_turn_item) obeys the live stream's rule.
    pub fn value_in_place(&self, value: &mut serde_json::Value) {
        self.inner.value_in_place(value);
    }

    /// Byte index where the text that may still become a secret starts: past every complete
    /// occurrence, the earliest suffix that is a proper prefix of a secret (len when none).
    fn held_from(&self, text: &str) -> usize {
        let needles = self.inner.needles();
        let longest = needles.first().map_or(0, |(n, _)| n.len());
        if longest == 0 {
            return text.len();
        }
        // Complete occurrences, scanned as replace_all does; nothing is held inside one.
        let mut after_match = 0;
        let mut i = 0;
        while i < text.len() {
            if let Some((n, _)) = needles
                .iter()
                .find(|(n, _)| text[i..].starts_with(n.as_str()))
            {
                // A complete secret that the rest of the text could still extend into a longer
                // one ("abc" of "abcdef" at the end): held whole, so the longer one is replaced
                // whole however the chunks fall.
                let rest = &text[i..];
                if needles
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
                needles
                    .iter()
                    .any(|(n, _)| n.len() > tail.len() && n.starts_with(tail))
            })
            .unwrap_or(text.len())
    }

    fn replacement_for_tail(&self, tail: &str) -> &'static str {
        self.inner
            .needles()
            .iter()
            .find(|(n, _)| n.starts_with(tail))
            .map_or(REDACTED_CREDENTIAL, |(_, r)| r)
    }
}

/// Scrub every string and replace entire values under credential keys, including nested objects and
/// lists.
pub fn redact_credentials(value: &mut serde_json::Value) {
    goat2_secret_redaction::redact_json_credentials(value);
}

/// Apply live and credential redaction to logged targets and metadata. Drop changed targets and keep
/// redacted metadata only if it still decodes. For blobs, apply live redaction here and credential
/// redaction in the host so expanded output matches the stream.
pub fn scrub_tool_call(item: &mut goat2_contracts::TurnItem, redaction: &OutputRedaction) {
    match &mut item.body {
        goat2_contracts::TurnItemBody::DynamicTool {
            input,
            output,
            output_omitted,
            output_meta,
            ..
        } => {
            redaction.inner.scrub_target(input);
            if let Some(mut value) = output.take() {
                redaction.value_in_place(&mut value);
                // A replacement can be longer than what it replaced: the bound holds after it.
                *output = crate::items::kept_json(Some(value));
                if output.is_none() {
                    *output_omitted = Some(true);
                }
            }
            scrub_output_meta(output_meta, redaction);
        }
        goat2_contracts::TurnItemBody::CommandExecution {
            output,
            output_omitted,
            ..
        } => {
            // Redacted whole, then kept whole or omitted (crate::items::kept_text), never cut.
            if let Some(text) = output.take() {
                let mut value = serde_json::Value::String(text);
                redaction.value_in_place(&mut value);
                if let serde_json::Value::String(text) = value {
                    *output = crate::items::kept_text(&text);
                }
                if output.is_none() {
                    *output_omitted = Some(true);
                }
            }
        }
        goat2_contracts::TurnItemBody::FileChange {
            patch,
            patch_omitted,
            ..
        } => {
            if let Some(text) = patch.take() {
                let scrubbed = crate::items::scrub_unified_patch_with(&text, |s| {
                    redaction.scrub_output_text(s)
                });
                if scrubbed.len() <= crate::items::FILE_CHANGE_PATCH_MAX_BYTES {
                    *patch = Some(scrubbed);
                    *patch_omitted = None;
                } else {
                    *patch_omitted = Some(true);
                }
            }
        }
        _ => {}
    }
}

/// The compact output metadata through the same rules, on every path an item leaves the driver
/// (events and the expanded view's read_item). Kept only while it still reads as the contract's
/// type within its bound: a replacement marker can be longer than a short secret it replaced.
pub fn scrub_output_meta(
    output_meta: &mut Option<Box<goat2_contracts::CompactToolOutput>>,
    redaction: &OutputRedaction,
) {
    redaction.inner.scrub_output_meta(output_meta);
}

#[derive(Debug, Default)]
pub struct CommandOutput {
    held: String,
    sent: usize,
    stopped: bool,
}

impl CommandOutput {
    /// Whether this command has produced any live output chunks.
    pub fn has_sent(&self) -> bool {
        self.sent > 0 || self.stopped || !self.held.is_empty()
    }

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
