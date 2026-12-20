//! Bounded stdout/stderr line splitting, secret redaction, and failure summary helpers for [`super::Git`].

use super::super::redact::mask_unfinished;
use super::{LineSink, PARTIAL_LINE_CAP};

/// One output stream: the kept bytes (head for stdout, tail for stderr) and the line splitter.
pub struct LineSplitter {
    partial: Vec<u8>,
    overflow: bool,
    cap: usize,
    /// The end of the dropped part of an overlong line, to find a PEM opening that the cut hid.
    dropped_tail: Vec<u8>,
    dropped_key_opening: bool,
    after_cr: bool,
}

/// What a dropped part must not hide: the start of a PEM block.
const KEY_OPENING: &[u8] = b"-----BEGIN";
/// Appended to a cut line whose dropped part opened a PEM block. No END marker carries this
/// label, so the log hides everything after it (fail closed).
pub const DROPPED_KEY_MARKER: &str = " -----BEGIN DROPPED PRIVATE KEY-----";

impl LineSplitter {
    pub fn new(cap: usize) -> Self {
        Self {
            partial: Vec::new(),
            overflow: false,
            cap,
            dropped_tail: Vec::new(),
            dropped_key_opening: false,
            after_cr: false,
        }
    }

    /// Splits `chunk` into lines for `sink(line, cut)`; `cut` says the line was too long and
    /// its rest was dropped unseen, so the caller hides what follows (`LineState::hide_rest`).
    pub fn push(&mut self, chunk: &[u8], sink: &mut dyn FnMut(&str, bool)) {
        for &b in chunk {
            if b == b'\n' && self.after_cr {
                // CRLF is one line break.
                self.after_cr = false;
                continue;
            }
            self.after_cr = b == b'\r';
            if b == b'\n' || b == b'\r' {
                // Blank lines reach the sink too: they end a folded header for the redactor.
                self.end_line(sink);
            } else if self.partial.len() < self.cap {
                self.partial.push(b);
            } else {
                self.overflow = true;
                if !self.dropped_key_opening {
                    if self.dropped_tail.is_empty() {
                        // The kept part's end may hold the start of the marker.
                        let keep = self.partial.len().saturating_sub(KEY_OPENING.len() - 1);
                        self.dropped_tail.extend_from_slice(&self.partial[keep..]);
                    }
                    self.dropped_tail.push(b);
                    if self.dropped_tail.ends_with(KEY_OPENING) {
                        self.dropped_key_opening = true;
                    } else if self.dropped_tail.len() > 2 * KEY_OPENING.len() {
                        let cut = self.dropped_tail.len() - (KEY_OPENING.len() - 1);
                        self.dropped_tail.drain(..cut);
                    }
                }
            }
        }
    }

    /// Flushes an unterminated last line at the end of output (nothing when there is none).
    pub fn emit(&mut self, sink: &mut dyn FnMut(&str, bool)) {
        if self.partial.is_empty() {
            self.overflow = false;
            return;
        }
        self.end_line(sink);
    }

    /// The unfinished line so far names a credential (a prompt waiting for its value).
    pub fn partial_names_credential(&self) -> bool {
        !self.partial.is_empty()
            && super::super::redact::names_credential(&String::from_utf8_lossy(&self.partial))
    }

    fn end_line(&mut self, sink: &mut dyn FnMut(&str, bool)) {
        let text = String::from_utf8_lossy(&self.partial);
        if self.overflow {
            // Fail closed when the cut hid a PEM opening: in the dropped part, across the cut, or
            // as a header whose start was kept and whose rest was dropped.
            let marker = if self.dropped_key_opening
                || super::super::redact::has_unfinished_key_opening(&text)
            {
                DROPPED_KEY_MARKER
            } else {
                ""
            };
            sink(&format!("{}…{marker}", mask_unfinished(&text)), true);
        } else {
            sink(&text, false);
        }
        self.partial.clear();
        self.overflow = false;
        self.dropped_tail.clear();
        self.dropped_key_opening = false;
    }
}

pub(super) struct Stream {
    pub(super) buf: Vec<u8>,
    cap: usize,
    /// Stderr: keeps its tail, redacted as it streams.
    keep_tail: bool,
    pub(super) truncated: bool,
    lines: LineSplitter,
    /// [`super::GitOptions::stderr_watch`] and whether it was seen.
    pub(super) watch: Option<String>,
    pub(super) seen: bool,
}

impl Stream {
    pub(super) fn new(cap: usize, keep_tail: bool) -> Self {
        Self {
            buf: Vec::new(),
            cap,
            keep_tail,
            truncated: false,
            lines: LineSplitter::new(PARTIAL_LINE_CAP),
            watch: None,
            seen: false,
        }
    }

    /// `state` is the run's redaction state, shared by both streams; it carries open PEM blocks
    /// (a key whose opening scrolled out of the kept tail still has its body masked) and hiding.
    pub(super) fn push(
        &mut self,
        chunk: &[u8],
        sink: Option<LineSink<'_>>,
        state: &mut super::super::redact::LineState,
    ) {
        if !self.keep_tail {
            // Stdout stays raw in the buffer (callers parse it); its lines are redacted below.
            let room = self.cap.saturating_sub(self.buf.len());
            if chunk.len() > room {
                self.truncated = true;
            }
            self.buf.extend_from_slice(&chunk[..chunk.len().min(room)]);
        }
        let Self {
            buf,
            cap,
            keep_tail,
            truncated,
            lines,
            watch,
            seen,
        } = self;
        lines.push(chunk, &mut |l, cut| {
            line(
                l, cut, state, watch, seen, *keep_tail, buf, *cap, truncated, sink,
            );
        });
        // A line not finished yet that names a credential hides what follows on both streams.
        if lines.partial_names_credential() {
            state.hide_rest();
        }
    }

    pub(super) fn finish(
        &mut self,
        sink: Option<LineSink<'_>>,
        state: &mut super::super::redact::LineState,
    ) {
        let Self {
            buf,
            cap,
            keep_tail,
            truncated,
            lines,
            watch,
            seen,
        } = self;
        lines.emit(&mut |l, cut| {
            line(
                l, cut, state, watch, seen, *keep_tail, buf, *cap, truncated, sink,
            );
        });
    }
}

/// One output line: looked at raw for the watched line, then redacted and kept or passed on.
#[allow(clippy::too_many_arguments)] // reason: moved unchanged from worktree/git.rs to stay under the 1000-line file budget
fn line(
    raw: &str,
    cut: bool,
    state: &mut super::super::redact::LineState,
    watch: &Option<String>,
    seen: &mut bool,
    keep_tail: bool,
    buf: &mut Vec<u8>,
    cap: usize,
    truncated: &mut bool,
    sink: Option<LineSink<'_>>,
) {
    if !cut && watch.as_deref() == Some(raw.trim_end()) {
        *seen = true;
    }
    let redacted = super::super::redact::redact_log_line(raw, state);
    if cut {
        state.hide_rest();
    }
    if keep_tail {
        keep(buf, cap, truncated, &redacted);
    }
    if let Some(sink) = sink {
        sink(&redacted);
    }
}

fn keep(buf: &mut Vec<u8>, cap: usize, truncated: &mut bool, redacted: &str) {
    buf.extend_from_slice(redacted.as_bytes());
    buf.push(b'\n');
    if buf.len() > 2 * cap {
        let cut = buf.len() - cap;
        buf.drain(..cut);
        *truncated = true;
    }
}

/// The last meaningful stderr lines, for a failure message.
pub fn stderr_summary(stderr: &str) -> Option<String> {
    // Error details reach threads and reports, so they are redacted like the preparation log:
    // line by line, carrying open PEM blocks, before the last lines are kept.
    let mut open_keys = super::super::redact::LineState::default();
    let redacted: Vec<String> = stderr
        .split(['\n', '\r'])
        .map(|l| super::super::redact::redact_log_line(l, &mut open_keys))
        .collect();
    let lines: Vec<&str> = redacted
        .iter()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .collect();
    if lines.is_empty() {
        return None;
    }
    let tail = lines[lines.len().saturating_sub(3)..].join(" ");
    Some(if tail.chars().count() > 600 {
        let cut: String = tail.chars().take(599).collect();
        format!("{cut}…")
    } else {
        tail
    })
}
