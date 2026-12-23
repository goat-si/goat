//! Pure domain logic for host-managed asynchronous background processes (`process.run`,
//! `process.read`, `process.list`, `process.stop`).
//!
//! Keeps output buffering, timeout/yield clamping, monitor line matching, environment scrubbing,
//! and wake message formatting deterministic and testable without OS process I/O.

use std::collections::VecDeque;

use goat2_engine_api::output_cap::cut_middle;
use serde::{Deserialize, Serialize};

pub use crate::win_handle_list::{
    ExplicitHandleSpawnSpec, IsolatedStdioChild, StdioMode, spawn_isolated_stdio_child,
};

/// Default initial synchronous yield window for `process.run` (ms): return immediately unless the
/// caller explicitly asks to wait briefly for fast commands.
pub const DEFAULT_WAIT_MS: u64 = 0;
/// Maximum initial synchronous yield window for `process.run` (ms).
pub const MAX_WAIT_MS: u64 = 30_000;

/// Default execution timeout for `completion` mode (30 minutes).
pub const DEFAULT_COMPLETION_TIMEOUT_MS: u64 = 30 * 60 * 1_000;
/// Hard cap for `completion` mode timeout (2 hours).
pub const MAX_COMPLETION_TIMEOUT_MS: u64 = 2 * 60 * 60 * 1_000;

/// Default execution timeout for `monitor` mode (5 minutes).
pub const DEFAULT_MONITOR_TIMEOUT_MS: u64 = 5 * 60 * 1_000;
/// Hard cap for `monitor` mode timeout (30 minutes).
pub const MAX_MONITOR_TIMEOUT_MS: u64 = 30 * 60 * 1_000;

/// Minimum allowed timeout (1 second) so zero/sub-second values never thrash.
pub const MIN_TIMEOUT_MS: u64 = 1_000;

/// Maximum concurrent running background processes allowed per thread.
pub const MAX_RUNNING_PER_THREAD: usize = 8;
/// Maximum concurrent running background processes allowed across the entire host.
pub const MAX_GLOBAL_RUNNING_PROCESSES: usize = 64;
/// Maximum finished background processes retained in memory per thread for inspection.
pub const MAX_RECENT_ENDED_PER_THREAD: usize = 16;

/// Retained head bytes in the in-memory output buffer (16 KiB).
pub const OUTPUT_HEAD_BYTES: usize = 16 * 1024;
/// Retained tail bytes in the in-memory output buffer (48 KiB).
pub const OUTPUT_TAIL_BYTES: usize = 48 * 1024;
/// Maximum bytes persisted to a process's redacted spool log file (4 MiB).
pub const MAX_LOG_FILE_BYTES: u64 = 4 * 1024 * 1024;
/// Maximum bytes buffered for a single unterminated line before bounded flush/redaction (64 KiB).
pub const MAX_LINE_BUFFER_BYTES: usize = 64 * 1024;
/// Maximum bytes forwarded per matched monitor event line (4 KiB).
pub const MAX_MONITOR_LINE_BYTES: usize = 4 * 1024;
/// Output bytes `process.run`, `process.stop` and `process.read` without `tailBytes` answer, start and end
/// together.
pub const DEFAULT_READ_OUTPUT_BYTES: usize = 16 * 1024;
/// Maximum tail bytes returned by a single `process.read` call.
pub const MAX_READ_TAIL_BYTES: usize = 64 * 1024;

/// Minimum coalescing interval between monitor line-event wakes (ms).
pub const MONITOR_COALESCE_MS: u64 = 1_000;
/// Maximum monitor event wakes emitted per process before auto-muting further line wakes.
pub const MAX_MONITOR_WAKES_PER_PROCESS: usize = 50;
/// Maximum lines packed into a single coalesced monitor wake.
pub const MAX_MONITOR_LINES_PER_WAKE: usize = 25;
/// Maximum characters of matched lines embedded directly in a monitor wake.
pub const MAX_WAKE_EXCERPT_CHARS: usize = 4_000;
/// Maximum characters of a finished command's output embedded directly in its wake, start and end together
/// (by the output's average character, so Korean text is not cut to a third).
pub const MAX_WAKE_OUTPUT_CHARS: usize = 4_000;
/// Maximum characters allowed for a human-readable process label.
pub const MAX_LABEL_CHARS: usize = 160;

/// How a background process wakes its owning thread.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProcessMode {
    /// Run to completion (or timeout) and emit a single terminal wake with exit status and output.
    #[default]
    Completion,
    /// Emit coalesced wakes whenever matching stdout lines arrive, plus a final wake on exit.
    Monitor,
}

impl ProcessMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Completion => "completion",
            Self::Monitor => "monitor",
        }
    }
}

/// How wake inputs are admitted into the owning thread.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProcessWakeMode {
    /// Queue as a follow-up (or start a new turn immediately when idle).
    #[default]
    Followup,
    /// Steer an active turn mid-flight if running, or start a new turn when idle.
    Steer,
}

/// Lifecycle state of a host-managed background process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BgProcessStatus {
    Running,
    Completed,
    Failed,
    TimedOut,
    Stopped,
}

impl BgProcessStatus {
    pub fn is_terminal(self) -> bool {
        !matches!(self, Self::Running)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::TimedOut => "timed_out",
            Self::Stopped => "stopped",
        }
    }
}

/// Clamp `waitMs` to `[0, MAX_WAIT_MS]`.
pub fn clamp_wait_ms(wait_ms: Option<u64>) -> u64 {
    wait_ms.unwrap_or(DEFAULT_WAIT_MS).min(MAX_WAIT_MS)
}

/// Clamp `timeoutMs` according to [`ProcessMode`].
pub fn clamp_timeout_ms(mode: ProcessMode, timeout_ms: Option<u64>) -> u64 {
    let (default_ms, max_ms) = match mode {
        ProcessMode::Completion => (DEFAULT_COMPLETION_TIMEOUT_MS, MAX_COMPLETION_TIMEOUT_MS),
        ProcessMode::Monitor => (DEFAULT_MONITOR_TIMEOUT_MS, MAX_MONITOR_TIMEOUT_MS),
    };
    timeout_ms
        .unwrap_or(default_ms)
        .clamp(MIN_TIMEOUT_MS, max_ms)
}

/// Clamp `tailBytes` for `process.read`.
pub fn clamp_read_tail_bytes(tail_bytes: Option<usize>) -> usize {
    tail_bytes
        .unwrap_or(DEFAULT_READ_OUTPUT_BYTES)
        .clamp(1, MAX_READ_TAIL_BYTES)
}

/// Normalize a human-readable process label (falling back to a truncated command preview).
pub fn normalize_label(label: Option<&str>, command: &str) -> String {
    let raw = label
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| command.trim());
    let single_line: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate_chars(&single_line, MAX_LABEL_CHARS)
}

/// Returns `true` when an environment variable holds GOAT host runtime identity or credentials
/// and must never be inherited by an agent-spawned background process.
pub fn should_scrub_env_key(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    if upper.starts_with("GOAT2_")
        || upper.starts_with("GOAT_MCP_")
        || upper.starts_with("GOAT_ACP_")
        || upper.starts_with("GOAT_HOST_")
        || upper.starts_with("GOAT_PEN_")
    {
        return true;
    }
    matches!(
        upper.as_str(),
        "ELECTRON_RUN_AS_NODE"
            | "CLAUDE_CODE_SESSION_ACCESS_TOKEN"
            | "CODEX_APP_TOOLS_TOKEN"
            | "CODEX_DESKTOP_MCP_BINDINGS"
            | "CODEX_MCP_PARENT_BINDING"
            | "CODEX_MCP_PARENT_BINDING_ID"
            | "CODEX_MCP_PARENT_PID"
    )
}

/// Bounded head+tail output buffer preserving startup context and final lines/errors.
#[derive(Debug, Clone)]
pub struct HeadTailBuffer {
    head_cap: usize,
    tail_cap: usize,
    head: Vec<u8>,
    tail: VecDeque<u8>,
    total_bytes: u64,
    omitted_bytes: u64,
}

impl Default for HeadTailBuffer {
    fn default() -> Self {
        Self::new(OUTPUT_HEAD_BYTES, OUTPUT_TAIL_BYTES)
    }
}

impl HeadTailBuffer {
    pub fn new(head_cap: usize, tail_cap: usize) -> Self {
        Self {
            head_cap,
            tail_cap,
            head: Vec::new(),
            tail: VecDeque::new(),
            total_bytes: 0,
            omitted_bytes: 0,
        }
    }

    pub fn push(&mut self, mut bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        self.total_bytes = self.total_bytes.saturating_add(bytes.len() as u64);

        if self.head.len() < self.head_cap {
            let take = (self.head_cap - self.head.len()).min(bytes.len());
            self.head.extend_from_slice(&bytes[..take]);
            bytes = &bytes[take..];
        }
        if bytes.is_empty() || self.tail_cap == 0 {
            if !bytes.is_empty() {
                self.omitted_bytes = self.omitted_bytes.saturating_add(bytes.len() as u64);
            }
            return;
        }
        if bytes.len() >= self.tail_cap {
            self.omitted_bytes = self
                .omitted_bytes
                .saturating_add(self.tail.len() as u64)
                .saturating_add((bytes.len() - self.tail_cap) as u64);
            self.tail.clear();
            self.tail.extend(&bytes[bytes.len() - self.tail_cap..]);
            return;
        }
        let overflow = (self.tail.len() + bytes.len()).saturating_sub(self.tail_cap);
        if overflow > 0 {
            self.tail.drain(..overflow);
            self.omitted_bytes = self.omitted_bytes.saturating_add(overflow as u64);
        }
        self.tail.extend(bytes);
    }

    pub fn total_bytes(&self) -> u64 {
        self.total_bytes
    }

    pub fn omitted_bytes(&self) -> u64 {
        self.omitted_bytes
    }

    /// Render the combined head+tail snapshot as valid UTF-8 with an explicit omission marker
    /// whenever middle bytes were dropped.
    pub fn render(&self) -> String {
        if self.omitted_bytes == 0 {
            let mut combined = Vec::with_capacity(self.head.len() + self.tail.len());
            combined.extend_from_slice(&self.head);
            combined.extend(self.tail.iter().copied());
            return String::from_utf8_lossy(&combined).into_owned();
        }
        let head_str = String::from_utf8_lossy(&self.head);
        let tail_slice: Vec<u8> = self.tail.iter().copied().collect();
        let tail_start = skip_leading_utf8_continuation(&tail_slice);
        let tail_str = String::from_utf8_lossy(&tail_slice[tail_start..]);
        format!("{head_str}{}{tail_str}", dropped_marker(self.omitted_bytes))
    }
}

/// What [HeadTailBuffer::render] puts where bytes were dropped.
fn dropped_marker(bytes: u64) -> String {
    format!("\n\n[... {bytes} bytes omitted ...]\n\n")
}

/// `output` (a [HeadTailBuffer::render]ed snapshot, redacted) within `max_bytes`: a third for the start,
/// the rest for the end, where a command says how it failed. Answers the text and the bytes this cut
/// left out, with those `dropped` before it added to the marker's count.
pub fn fit_output(output: &str, max_bytes: usize, dropped: u64) -> (String, u64) {
    let head = max_bytes / 3;
    match cut_middle(output, head, max_bytes - head) {
        Some(cut) => {
            // The earlier marker stands for the dropped bytes: count those, not its text.
            let earlier = dropped_marker(dropped);
            let left_out = &output[cut.head.len()..output.len() - cut.tail.len()];
            let marker = if dropped > 0 && left_out.contains(&earlier) {
                earlier.len()
            } else {
                0
            };
            let omitted = ((cut.omitted_bytes - marker) as u64).saturating_add(dropped);
            let gap = if cut.head.is_empty() || cut.head.ends_with('\n') {
                ""
            } else {
                "\n"
            };
            let text = format!(
                "{}{gap}[... {omitted} bytes omitted ...]\n{}",
                cut.head, cut.tail
            );
            (text, omitted)
        }
        None => (output.to_owned(), dropped),
    }
}

fn skip_leading_utf8_continuation(bytes: &[u8]) -> usize {
    let mut i = 0;
    while i < bytes.len() && (bytes[i] & 0b1100_0000) == 0b1000_0000 {
        i += 1;
    }
    i
}

/// Line filter for `monitor` mode.
#[derive(Debug, Clone)]
pub struct MonitorMatcher {
    pattern: Option<String>,
}

impl MonitorMatcher {
    pub fn new(pattern: Option<String>) -> Self {
        let pattern = pattern.and_then(|p| {
            let trimmed = p.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        });
        Self { pattern }
    }

    pub fn matches(&self, line: &str) -> bool {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return false;
        }
        match self.pattern.as_deref() {
            Some(needle) => trimmed.contains(needle),
            None => true,
        }
    }
}

/// A background process that finished or timed out, as its completion wake reports it.
#[derive(Debug, Clone, Copy)]
pub struct CompletionWake<'a> {
    pub process_id: &'a str,
    pub label: &'a str,
    pub status: BgProcessStatus,
    pub exit_code: Option<i32>,
    pub duration_ms: u64,
    /// The kept output, already redacted; the wake shows its start and end.
    pub redacted_output: &'a str,
    /// Output bytes left out of `redacted_output` before.
    pub omitted_bytes: u64,
    pub log_path: Option<&'a str>,
}

/// Format a terminal completion/timeout wake delivered to the owning thread.
pub fn format_completion_wake(wake: &CompletionWake<'_>) -> String {
    let CompletionWake {
        process_id,
        label,
        status,
        exit_code,
        duration_ms,
        redacted_output,
        omitted_bytes,
        log_path,
    } = *wake;
    let exit_str = match exit_code {
        Some(code) => code.to_string(),
        None => "none".to_owned(),
    };
    let output = redacted_output.trim();
    let max_bytes = MAX_WAKE_OUTPUT_CHARS * output.len() / output.chars().count().max(1);
    let mut fitted = fit_output(output, max_bytes, omitted_bytes);
    if fitted.0.chars().count() > MAX_WAKE_OUTPUT_CHARS + 100 {
        // The wide characters are in the omitted middle: a byte each at most for the shown ends.
        fitted = fit_output(output, MAX_WAKE_OUTPUT_CHARS, omitted_bytes);
    }
    let (excerpt, omitted_bytes) = fitted;
    let mut msg = format!(
        "[Background process {status}] {label}\nprocessId: {process_id} | exitCode: {exit_str} | durationMs: {duration_ms}",
        status = status.as_str(),
    );
    if let Some(path) = log_path {
        msg.push_str(&format!("\nlogPath: {path}"));
    }
    if omitted_bytes > 0 {
        msg.push_str(&format!(
            "\noutputOmittedBytes: {omitted_bytes} (call process.read for more)"
        ));
    }
    if excerpt.is_empty() {
        msg.push_str("\n\n(no output)");
    } else {
        msg.push_str("\n\nOutput:\n");
        msg.push_str(&excerpt);
    }
    msg
}

/// Format a coalesced line-event wake in `monitor` mode.
pub fn format_monitor_wake(
    process_id: &str,
    label: &str,
    event_seq: usize,
    redacted_lines: &[String],
    capped: bool,
) -> String {
    let joined = redacted_lines.join("\n");
    let excerpt = truncate_chars(&joined, MAX_WAKE_EXCERPT_CHARS);
    let mut msg = format!(
        "[Background monitor event #{event_seq}] {label}\nprocessId: {process_id} | lines: {}\n\n{excerpt}",
        redacted_lines.len()
    );
    if capped {
        msg.push_str("\n\n(monitor wake limit reached; process continues running until exit or process.stop)");
    }
    msg
}

pub fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut iter = text.chars();
    let taken: String = iter.by_ref().take(max_chars).collect();
    if iter.next().is_some() {
        format!("{taken}…")
    } else {
        taken
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamps_wait_and_timeouts() {
        assert_eq!(clamp_wait_ms(None), 0);
        assert_eq!(clamp_wait_ms(Some(5_000)), 5_000);
        assert_eq!(clamp_wait_ms(Some(999_999)), MAX_WAIT_MS);

        assert_eq!(
            clamp_timeout_ms(ProcessMode::Completion, None),
            DEFAULT_COMPLETION_TIMEOUT_MS
        );
        assert_eq!(
            clamp_timeout_ms(ProcessMode::Completion, Some(10)),
            MIN_TIMEOUT_MS
        );
        assert_eq!(
            clamp_timeout_ms(ProcessMode::Completion, Some(u64::MAX)),
            MAX_COMPLETION_TIMEOUT_MS
        );
        assert_eq!(
            clamp_timeout_ms(ProcessMode::Monitor, None),
            DEFAULT_MONITOR_TIMEOUT_MS
        );
        assert_eq!(
            clamp_timeout_ms(ProcessMode::Monitor, Some(u64::MAX)),
            MAX_MONITOR_TIMEOUT_MS
        );
    }

    #[test]
    fn head_tail_buffer_preserves_edges_and_utf8() {
        let mut buf = HeadTailBuffer::new(8, 8);
        buf.push(b"12345678");
        buf.push(b"MIDDLE_DROPPED");
        buf.push("가나다라마".as_bytes());
        assert!(buf.omitted_bytes() > 0);
        let rendered = buf.render();
        assert!(rendered.starts_with("12345678"));
        assert!(rendered.contains("bytes omitted"));
        assert!(rendered.ends_with("라마"));
    }

    #[test]
    fn monitor_matcher_filters_lines() {
        let any = MonitorMatcher::new(None);
        assert!(!any.matches("   \n"));
        assert!(any.matches("READY"));

        let filtered = MonitorMatcher::new(Some("ERROR".into()));
        assert!(!filtered.matches("INFO ok"));
        assert!(filtered.matches("2026 ERROR boom"));
    }

    #[test]
    fn env_scrub_strips_host_credentials_only() {
        assert!(should_scrub_env_key("GOAT2_HOST_TOKEN"));
        assert!(should_scrub_env_key("goat2_data_dir"));
        assert!(should_scrub_env_key("GOAT_MCP_TOKEN"));
        assert!(should_scrub_env_key("GOAT_ACP_MCP_CALL"));
        assert!(should_scrub_env_key("ELECTRON_RUN_AS_NODE"));
        assert!(should_scrub_env_key("CODEX_APP_TOOLS_TOKEN"));
        assert!(!should_scrub_env_key("PATH"));
        assert!(!should_scrub_env_key("HOME"));
        assert!(!should_scrub_env_key("ASIDE_API_TOKEN"));
    }

    #[test]
    fn completion_and_monitor_wake_formatting() {
        let done = format_completion_wake(&CompletionWake {
            process_id: "proc_1",
            label: "Run aside exec",
            status: BgProcessStatus::Completed,
            exit_code: Some(0),
            duration_ms: 12_340,
            redacted_output: "all good",
            omitted_bytes: 0,
            log_path: Some("/tmp/proc_1.log"),
        });
        assert!(done.contains("[Background process completed] Run aside exec"));
        assert!(done.contains("exitCode: 0"));
        assert!(done.contains("all good"));

        let ev = format_monitor_wake(
            "proc_2",
            "Watch CI",
            3,
            &["line1".into(), "line2".into()],
            true,
        );
        assert!(ev.contains("[Background monitor event #3] Watch CI"));
        assert!(ev.contains("monitor wake limit reached"));
    }

    #[test]
    fn a_failed_command_wakes_with_its_start_its_last_lines_and_every_omitted_byte() {
        let output = format!("cargo test\n{}error: 오류 🚨\n", "ok ...\n".repeat(5_000));
        let wake = format_completion_wake(&CompletionWake {
            process_id: "proc_1",
            label: "tests",
            status: BgProcessStatus::Failed,
            exit_code: Some(101),
            duration_ms: 1,
            redacted_output: &output,
            omitted_bytes: 1_000,
            log_path: Some("/tmp/proc_1.log"),
        });
        assert!(wake.contains("exitCode: 101") && wake.contains("logPath: /tmp/proc_1.log"));
        assert!(wake.contains("Output:\ncargo test\n"));
        assert!(wake.ends_with("error: 오류 🚨"));
        assert!(wake.len() < MAX_WAKE_OUTPUT_CHARS + 400);
        let (shown, omitted) = fit_output(output.trim(), MAX_WAKE_OUTPUT_CHARS, 1_000);
        let marker = format!("[... {omitted} bytes omitted ...]\n");
        assert_eq!(
            shown.len() - marker.len() + omitted as usize,
            output.trim().len() + 1_000
        );
        assert!(wake.contains(&format!("outputOmittedBytes: {omitted} (call process.read")));
    }

    #[test]
    fn a_wake_shows_as_many_korean_characters_as_latin_ones() {
        let output = "가나다\n".repeat(5_000);
        let wake = format_completion_wake(&CompletionWake {
            process_id: "proc_1",
            label: "log",
            status: BgProcessStatus::Completed,
            exit_code: Some(0),
            duration_ms: 1,
            redacted_output: &output,
            omitted_bytes: 0,
            log_path: None,
        });
        let shown = wake.chars().filter(|c| "가나다\n".contains(*c)).count();
        assert!((3_900..=4_020).contains(&shown), "{shown}");

        // A wide middle does not make room for longer plain ends.
        let ends = "ok ...\n".repeat(2_000);
        let mixed = format!("{ends}{}{ends}", "가".repeat(50_000));
        let wake = format_completion_wake(&CompletionWake {
            process_id: "proc_1",
            label: "log",
            status: BgProcessStatus::Completed,
            exit_code: Some(0),
            duration_ms: 1,
            redacted_output: &mixed,
            omitted_bytes: 0,
            log_path: None,
        });
        assert!(wake.chars().count() < MAX_WAKE_OUTPUT_CHARS + 400);
    }

    #[test]
    fn output_that_fits_is_answered_as_it_is() {
        assert_eq!(fit_output("done\n", 100, 0), ("done\n".to_owned(), 0));
        assert_eq!(fit_output("done\n", 100, 7), ("done\n".to_owned(), 7));
    }
}
