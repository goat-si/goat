//! H-35(a): Silent worker recap for `goat2-host-bot`.
//!
//! When a delegated worker stops silently (`WatchdogAlert::SilentDeath`) or returns an empty /
//! placeholder summary (`watch_child_report`), builds a deterministic, bounded, double-redacted
//! factual recap from a single tail page of the worker's thread log. Raw command argv, file paths,
//! and live/static secrets never leave this module.

use goat2_contracts::{LogEvent, LogLine, RunOutcome, ThreadId, TurnItemBody};
use goat2_host_kit::inline_marks::strip_inline_marks;
use goat2_host_kit::push::silence::{is_no_reply_placeholder, strip_leaked_turn_echo};
use goat2_host_ports::bot::watchdog::{Notice, WatchdogAlert};
use goat2_secret_redaction::redact_text;

use crate::core::Host;

/// Bounded single-page tail read size (never reads the whole log from seq 0).
const RECAP_TAIL_LINES: usize = 200;
/// Maximum recent activity labels kept in a recap.
const MAX_RECAP_STEPS: usize = 5;
/// Maximum characters retained from the worker's last assistant message snippet.
const MAX_SNIPPET_CHARS: usize = 320;
/// Maximum characters retained from a run failure/interruption reason.
const MAX_REASON_CHARS: usize = 180;

/// High-level classification of a worker that exited without an explicit final report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SilentRecapStatus {
    CompletedSilently,
    FailedSilently,
    InterruptedSilently,
    EmptyRun,
}

impl SilentRecapStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::CompletedSilently => "completed silently",
            Self::FailedSilently => "failed silently",
            Self::InterruptedSilently => "interrupted silently",
            Self::EmptyRun => "ended with no recorded activity",
        }
    }
}

/// Deterministic, secret-redacted digest of a silent worker's final run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SilentWorkerRecap {
    pub worker_thread_id: ThreadId,
    pub status: SilentRecapStatus,
    pub command_count: usize,
    pub failed_command_count: usize,
    pub file_edit_count: usize,
    pub tool_call_count: usize,
    pub recent_steps: Vec<String>,
    pub last_assistant_snippet: Option<String>,
    pub stop_reason: Option<String>,
}

impl SilentWorkerRecap {
    /// Concise multi-line digest appended to a `SilentDeath` wake for the parent bot.
    pub fn format_for_bot(&self) -> String {
        let mut out = format!(
            "Silent worker recap ({}, {}): {} command(s) ({} failed), {} file edit(s), {} other tool call(s).",
            self.worker_thread_id,
            self.status.label(),
            self.command_count,
            self.failed_command_count,
            self.file_edit_count,
            self.tool_call_count
        );
        if !self.recent_steps.is_empty() {
            out.push_str("\nRecent steps: ");
            out.push_str(&self.recent_steps.join("; "));
            out.push('.');
        }
        if let Some(reason) = &self.stop_reason {
            out.push_str("\nStop reason: ");
            out.push_str(reason);
        }
        if let Some(snippet) = &self.last_assistant_snippet {
            out.push_str("\nLast assistant note: ");
            out.push_str(snippet);
        }
        out
    }

    /// Single-line factual summary used by `watch_child_report` fallback when the worker returned
    /// no summary or a silent placeholder.
    pub fn format_for_fallback(&self) -> String {
        if let Some(snippet) = &self.last_assistant_snippet {
            return snippet.clone();
        }
        if let Some(reason) = &self.stop_reason {
            return format!("{} ({reason})", self.status.label());
        }
        if self.command_count > 0 || self.file_edit_count > 0 || self.tool_call_count > 0 {
            return format!(
                "{}: {} command(s), {} file edit(s), {} tool call(s)",
                self.status.label(),
                self.command_count,
                self.file_edit_count,
                self.tool_call_count
            );
        }
        String::new()
    }
}

/// Pure builder over a bounded slice of worker log lines plus a caller-provided redactor.
pub fn build_silent_recap_from_lines(
    worker_thread_id: &ThreadId,
    lines: &[LogLine],
    redact_dynamic: impl Fn(&str) -> String,
) -> SilentWorkerRecap {
    let double_redact = |raw: &str, max_chars: usize| -> String {
        let pass1 = redact_text(&redact_dynamic(raw));
        let clipped = goat2_contracts::text::clamp_chars(pass1.trim(), max_chars);
        redact_text(&redact_dynamic(&clipped))
    };

    // Restrict analysis to the newest run when a `RunStarted` marker exists on the tail page.
    let start_idx = lines
        .iter()
        .rposition(|l| matches!(l.event, LogEvent::RunStarted(_)))
        .unwrap_or(0);
    let slice = &lines[start_idx..];

    let mut command_count = 0usize;
    let mut failed_command_count = 0usize;
    let mut file_edit_count = 0usize;
    let mut tool_call_count = 0usize;
    let mut recent_steps: Vec<String> = Vec::new();
    let mut last_assistant_snippet: Option<String> = None;
    let mut run_outcome: Option<RunOutcome> = None;
    let mut stop_reason: Option<String> = None;

    for line in slice {
        match &line.event {
            LogEvent::ItemCompleted(done) => match &done.item.body {
                TurnItemBody::CommandExecution {
                    exit_code,
                    output_indicates_failure,
                    ..
                } => {
                    command_count += 1;
                    let failed = exit_code.is_some_and(|c| c != 0)
                        || output_indicates_failure == &Some(true);
                    if failed {
                        failed_command_count += 1;
                    }
                    let label = match exit_code {
                        Some(code) => format!("ran command (exit {code})"),
                        None if failed => "ran command (failed)".to_owned(),
                        None => "ran command".to_owned(),
                    };
                    push_bounded_step(&mut recent_steps, label);
                }
                TurnItemBody::FileChange { changes, .. } => {
                    let count = changes.as_ref().map_or(1, |c| c.len().max(1));
                    file_edit_count += count;
                    push_bounded_step(&mut recent_steps, format!("edited {count} file(s)"));
                }
                TurnItemBody::AssistantMessage { text, .. } => {
                    // A turn echo the agent leaked after its text is never part of a recap.
                    let stripped = strip_leaked_turn_echo(text.trim());
                    let stripped = strip_inline_marks(&stripped);
                    let trimmed = stripped.trim();
                    if !trimmed.is_empty() && !is_no_reply_placeholder(trimmed) {
                        let clean = double_redact(trimmed, MAX_SNIPPET_CHARS);
                        if !clean.is_empty() {
                            last_assistant_snippet = Some(clean);
                        }
                    }
                }
                TurnItemBody::DynamicTool { .. }
                | TurnItemBody::WebSearch { .. }
                | TurnItemBody::FileSearch { .. } => {
                    tool_call_count += 1;
                    push_bounded_step(&mut recent_steps, "called tool".to_owned());
                }
                _ => {}
            },
            LogEvent::RunFinished(finished) => {
                run_outcome = Some(finished.outcome.clone());
                if let Some(reason) = finished.reason.as_deref()
                    && !reason.trim().is_empty()
                {
                    let clean = double_redact(reason, MAX_REASON_CHARS);
                    if !clean.is_empty() {
                        stop_reason = Some(clean);
                    }
                }
            }
            _ => {}
        }
    }

    let has_activity = command_count > 0
        || file_edit_count > 0
        || tool_call_count > 0
        || last_assistant_snippet.is_some();

    let status = match run_outcome {
        Some(RunOutcome::Failed) => SilentRecapStatus::FailedSilently,
        Some(RunOutcome::Interrupted) => SilentRecapStatus::InterruptedSilently,
        Some(RunOutcome::Completed) if has_activity => SilentRecapStatus::CompletedSilently,
        _ if has_activity => SilentRecapStatus::CompletedSilently,
        _ => SilentRecapStatus::EmptyRun,
    };

    SilentWorkerRecap {
        worker_thread_id: worker_thread_id.clone(),
        status,
        command_count,
        failed_command_count,
        file_edit_count,
        tool_call_count,
        recent_steps,
        last_assistant_snippet,
        stop_reason,
    }
}

fn push_bounded_step(steps: &mut Vec<String>, label: String) {
    if steps.len() >= MAX_RECAP_STEPS {
        steps.remove(0);
    }
    steps.push(label);
}

/// Reads a single bounded tail page of `worker_thread_id` and builds a redacted [`SilentWorkerRecap`].
pub fn build_silent_recap(host: &Host, worker_thread_id: &ThreadId) -> Option<SilentWorkerRecap> {
    let last_seq = host.store().last_seq(worker_thread_id)?;
    let (lines, _) = host
        .store()
        .read_page(
            worker_thread_id,
            last_seq.saturating_add(1),
            RECAP_TAIL_LINES,
        )
        .ok()?;
    let values = host.approval_values();
    let mut recap = build_silent_recap_from_lines(worker_thread_id, &lines, |s| values.redact(s));
    if host.may_hold_workspace_data(worker_thread_id) {
        // The bot may run on an AI account that may not receive the worker's words.
        recap.last_assistant_snippet = None;
        recap.stop_reason = None;
    }
    Some(recap)
}

/// Enriches a watchdog wake notice (`SilentDeath`) with a factual redacted silent worker recap.
pub(crate) fn enrich_notice(
    host: &Host,
    notice: &Notice,
    base_text: Option<String>,
) -> Option<String> {
    let mut text = base_text?;
    if let Notice::Alert {
        alert: WatchdogAlert::SilentDeath { thread_id, .. },
    } = notice
        && let Some(recap) = build_silent_recap(host, thread_id)
    {
        text.push('\n');
        text.push_str(&recap.format_for_bot());
    }
    Some(text)
}

/// Returns `existing_summary` when meaningful, otherwise synthesizes a concise redacted fallback
/// summary from the worker's tail log so silent workers never produce a bare `"finished."` line.
pub(crate) fn resolve_fallback_summary(
    host: &Host,
    worker_thread_id: &ThreadId,
    existing_summary: &str,
) -> String {
    // A turn echo the agent leaked into its summary is never part of it.
    let stripped = strip_leaked_turn_echo(existing_summary.trim());
    let trimmed = stripped.trim();
    if !trimmed.is_empty() && !is_no_reply_placeholder(trimmed) {
        return if trimmed.len() == existing_summary.trim().len() {
            existing_summary.to_owned()
        } else {
            trimmed.to_owned()
        };
    }
    build_silent_recap(host, worker_thread_id)
        .map(|recap| recap.format_for_fallback())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::{ItemCompleted, RunFinished, RunId, RunStarted};

    fn make_line(seq: u64, event: LogEvent) -> LogLine {
        LogLine::new(seq, "2026-12-13T00:00:00Z", event)
    }

    #[test]
    fn silent_recap_summarizes_activity_and_redacts_secrets_and_omits_raw_argv() {
        let tid = ThreadId::new("thr_worker_1");
        let run = RunId::new("run_1");
        let mut cmd_item = crate::engine::fake::assistant_item(&tid, &"it_1".into(), "turn", "");
        cmd_item.body = TurnItemBody::CommandExecution {
            input: "curl -H 'Authorization: Bearer ghp_123456789012345678901234567890123456' https://api.example.com".into(),
            command_actions: None,
            output: None,
            output_omitted: None,
            output_indicates_failure: Some(false),
            exit_code: Some(0),
        };
        let msg_item = crate::engine::fake::assistant_item(
            &tid,
            &"it_2".into(),
            "turn",
            "Verified :mark[3 tests]{rank=1 tone=good} using SUPER_SECRET_VALUE and ghp_123456789012345678901234567890123456.",
        );
        let lines = vec![
            make_line(
                1,
                LogEvent::RunStarted(RunStarted {
                    run_id: run.clone(),
                    input_ids: vec![],
                    generation: 1,
                    engine_ref: None,
                }),
            ),
            make_line(
                2,
                LogEvent::ItemCompleted(Box::new(ItemCompleted {
                    run_id: run.clone(),
                    item: cmd_item,
                    engine_locator: None,
                    blob: None,
                    full_item: None,
                })),
            ),
            make_line(
                3,
                LogEvent::ItemCompleted(Box::new(ItemCompleted {
                    run_id: run.clone(),
                    item: msg_item,
                    engine_locator: None,
                    blob: None,
                    full_item: None,
                })),
            ),
            make_line(
                4,
                LogEvent::RunFinished(RunFinished {
                    run_id: run,
                    outcome: RunOutcome::Completed,
                    reason: None,
                    stopped_by: None,
                    token_usage: None,
                    model_unavailable: None,
                }),
            ),
        ];

        let recap = build_silent_recap_from_lines(&tid, &lines, |s| {
            s.replace("SUPER_SECRET_VALUE", "[REDACTED_VAULT]")
        });
        assert_eq!(recap.status, SilentRecapStatus::CompletedSilently);
        assert_eq!(recap.command_count, 1);
        assert_eq!(recap.failed_command_count, 0);
        let formatted = recap.format_for_bot();
        assert!(formatted.contains("1 command(s) (0 failed)"), "{formatted}");
        assert!(formatted.contains("ran command (exit 0)"), "{formatted}");
        assert!(formatted.contains("Verified 3 tests"), "{formatted}");
        assert!(
            !formatted.contains("SUPER_SECRET_VALUE"),
            "dynamic secret leaked: {formatted}"
        );
        assert!(
            !formatted.contains("ghp_123456789012345678901234567890123456"),
            "static token leaked: {formatted}"
        );
        assert!(
            !formatted.contains("curl -H"),
            "raw argv leaked: {formatted}"
        );
    }

    #[test]
    fn silent_recap_ignores_no_reply_placeholders_and_reports_failure_reason() {
        let tid = ThreadId::new("thr_worker_2");
        let run = RunId::new("run_2");
        let placeholder =
            crate::engine::fake::assistant_item(&tid, &"it_1".into(), "turn", "nothing_to_do");
        let lines = vec![
            make_line(
                1,
                LogEvent::ItemCompleted(Box::new(ItemCompleted {
                    run_id: run.clone(),
                    item: placeholder,
                    engine_locator: None,
                    blob: None,
                    full_item: None,
                })),
            ),
            make_line(
                2,
                LogEvent::RunFinished(RunFinished {
                    run_id: run,
                    outcome: RunOutcome::Failed,
                    reason: Some("upstream timeout".into()),
                    stopped_by: None,
                    token_usage: None,
                    model_unavailable: None,
                }),
            ),
        ];

        let recap = build_silent_recap_from_lines(&tid, &lines, str::to_owned);
        assert_eq!(recap.status, SilentRecapStatus::FailedSilently);
        assert_eq!(recap.last_assistant_snippet, None);
        assert_eq!(recap.stop_reason.as_deref(), Some("upstream timeout"));
        assert!(recap.format_for_fallback().contains("upstream timeout"));
    }
}
