//! The preparation log of one workspace preparation.
//!
//! Ported from v1 `apps/server/src/orchestration-v2/preparationLog.ts:1-47`: what GOAT did and the
//! end of the git and setup script output, kept only to explain a failure, so it holds the last
//! lines, redacted on the way in because it ends up in the thread. Redaction is an adapted subset
//! is v1's (`observability/LogTextRedaction.ts`, ported in [`super::redact`]); the log carries
//! open PEM blocks from line to line so a private key's body lines are hidden too.

use super::redact::redact_log_line;
use std::sync::{Mutex, PoisonError};

/// `preparationLog.ts:12`.
pub const MAX_LINES: usize = 40;
/// `preparationLog.ts:13`.
pub const LINE_MAX_CHARS: usize = 300;
/// v1 `ORCHESTRATION_V2_PROVIDER_FAILURE_LOG_MAX_CHARS` (`orchestrationV2.ts:1341`).
pub const FAILURE_LOG_MAX_CHARS: usize = 6_000;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PreparationLog {
    lines: Vec<String>,
    /// Labels of PEM private-key blocks opened on an earlier line and not yet closed.
    open_keys: super::redact::LineState,
}

impl PreparationLog {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    /// Open PEM blocks carried to the next line (bounded by `redact::MAX_OPEN_KEYS`).
    pub fn open_key_depth(&self) -> usize {
        self.open_keys.open_keys.len()
    }

    /// `appendPreparationLine` (`preparationLog.ts:18-29`): blank lines are dropped, long lines
    /// cut with `…`, a git progress line replaces the previous line of the same step.
    pub fn append(&mut self, raw: &str) {
        let trimmed = raw.trim_end();
        if trimmed.trim().is_empty() {
            // Not kept, but it still ends a folded header for the redaction state.
            redact_log_line("", &mut self.open_keys);
            return;
        }
        let redacted = redact_log_line(trimmed, &mut self.open_keys);
        if redacted.trim().is_empty() {
            // A line wholly inside a private key.
            return;
        }
        let line = if redacted.chars().count() <= LINE_MAX_CHARS {
            redacted
        } else {
            let cut: String = redacted.chars().take(LINE_MAX_CHARS - 1).collect();
            format!("{cut}…")
        };
        if let Some(step) = progress_step(&line)
            && self.lines.last().and_then(|p| progress_step(p)) == Some(step)
        {
            self.lines.pop();
        }
        if line == super::redact::MASK && self.lines.last().is_some_and(|l| l == &line) {
            // A hidden run of lines shows once.
            return;
        }
        self.lines.push(line);
        if self.lines.len() > MAX_LINES {
            let extra = self.lines.len() - MAX_LINES;
            self.lines.drain(..extra);
        }
    }

    /// `renderPreparationLog` (`preparationLog.ts:32-38`): one text cut from the front to fit a
    /// failure; `None` when nothing was logged.
    pub fn render(&self) -> Option<String> {
        if self.lines.is_empty() {
            return None;
        }
        let text = self.lines.join("\n");
        let len = text.chars().count();
        if len <= FAILURE_LOG_MAX_CHARS {
            return Some(text);
        }
        let cut: String = text.chars().skip(len - FAILURE_LOG_MAX_CHARS + 2).collect();
        let rest = match cut.find('\n') {
            Some(i) => &cut[i + 1..],
            None => "",
        };
        Some(format!("…\n{rest}"))
    }
}

/// Appends `raw` to a log shared between writers. A writer that panicked while holding the lock may
/// have torn the redaction state carried between lines, so after that the line is dropped: the log
/// fails closed and never stores a line the redactor could not be trusted with.
pub fn append_shared(log: &Mutex<PreparationLog>, raw: &str) {
    if let Ok(mut log) = log.lock() {
        log.append(raw);
    }
}

/// Renders a log shared between writers. Every kept line was redacted whole before it was stored,
/// so a lock poisoned by a panicking writer still renders what the log kept.
pub fn render_shared(log: &Mutex<PreparationLog>) -> Option<String> {
    log.lock().unwrap_or_else(PoisonError::into_inner).render()
}

/// v1 `PROGRESS` = `/^(.{1,80}?):\s+\d{1,3}%/`: the step of a redrawn progress line such as
/// "Receiving objects:  45% (900/2000)".
fn progress_step(line: &str) -> Option<&str> {
    for (count, (i, c)) in line.char_indices().enumerate() {
        if count > 80 {
            return None;
        }
        if c != ':' || count == 0 {
            continue;
        }
        let rest = &line[i + 1..];
        let after_ws = rest.trim_start();
        if after_ws.len() == rest.len() {
            continue;
        }
        let digits = after_ws.bytes().take_while(u8::is_ascii_digit).count();
        if (1..=3).contains(&digits) && after_ws.as_bytes().get(digits) == Some(&b'%') {
            return Some(&line[..i]);
        }
    }
    None
}
