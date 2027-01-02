//! Subagent partial/prior output preservation and explicit parent notification when a child
//! result cannot be delivered to its parent thread.

use goat2_contracts::{
    ChildResultStatus, LogEvent, NotificationSource, NotifyKind, RunId, ThreadId, UserNotified,
};

use crate::api::ReportOutcome;

/// Formats a child run's summary for its parent while preserving both partial live output and
/// prior completed excerpt when an interrupted or failed child has no explicit report.
pub fn preserve_child_summary(
    report: Option<(ReportOutcome, String)>,
    live_answer: String,
    prior_excerpt: Option<&str>,
    status: ChildResultStatus,
    reason: Option<&str>,
) -> (ChildResultStatus, String) {
    if let Some((outcome, text)) = report {
        let summary = match outcome {
            ReportOutcome::Succeeded | ReportOutcome::Failed => text,
            ReportOutcome::Blocked => format!("blocked: {text}"),
            ReportOutcome::Cancelled => format!("cancelled: {text}"),
        };
        let mapped = match outcome {
            ReportOutcome::Succeeded => ChildResultStatus::Completed,
            ReportOutcome::Failed | ReportOutcome::Blocked => ChildResultStatus::Failed,
            ReportOutcome::Cancelled => ChildResultStatus::Interrupted,
        };
        return (mapped, summary);
    }

    let is_interrupted = matches!(
        status,
        ChildResultStatus::Interrupted | ChildResultStatus::InterruptedByRestart
    );
    let prior = is_interrupted
        .then_some(prior_excerpt)
        .flatten()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let live = live_answer.trim();
    let mut summary = match (prior, live.is_empty()) {
        (Some(prev), true) => prev.to_owned(),
        (Some(prev), false) if live.contains(prev) => live.to_owned(),
        (Some(prev), false) => format!("{prev}\n\n{live}"),
        (None, false) => live.to_owned(),
        (None, true) => String::new(),
    };

    if let Some(reason) = reason.map(str::trim).filter(|r| !r.is_empty()) {
        if summary.is_empty() {
            summary = reason.to_owned();
        } else if matches!(
            status,
            ChildResultStatus::Failed | ChildResultStatus::KnownUnknown
        ) && !summary.contains(reason)
        {
            summary = format!("{summary}\n\n{reason}");
        }
    }
    (status, summary)
}

/// Maximum UTF-8 bytes of a child summary excerpt embedded in an undeliverable-result notice.
pub const UNDELIVERABLE_SUMMARY_PREVIEW_BYTES: usize = 512;

/// Builds a visible parent `LogEvent::UserNotified` explaining that a child result could not be
/// delivered to the parent's agent turn (e.g. refused due to fence, mode boundary, or queue error).
pub fn undeliverable_child_notice_event(
    child_thread_id: &ThreadId,
    child_run_id: Option<&RunId>,
    status: &ChildResultStatus,
    summary: &str,
    delivery_reason: &str,
) -> LogEvent {
    let status_label = match status {
        ChildResultStatus::Completed => "completed",
        ChildResultStatus::Failed => "failed",
        ChildResultStatus::Interrupted | ChildResultStatus::InterruptedByRestart => "interrupted",
        ChildResultStatus::NotStarted => "not_started",
        ChildResultStatus::KnownUnknown | ChildResultStatus::Unknown(_) => "unknown",
    };
    let run_suffix = child_run_id
        .map(|r| format!(" (run {r})"))
        .unwrap_or_default();
    let preview =
        goat2_contracts::text::clamp_bytes(summary.trim(), UNDELIVERABLE_SUMMARY_PREVIEW_BYTES);
    let reason = delivery_reason.trim();
    let mut text = format!(
        "Child result undeliverable from {child_thread_id}{run_suffix} [{status_label}]: {reason}."
    );
    if !preview.is_empty() {
        text.push_str("\nPreserved output: ");
        text.push_str(&preview);
    }
    LogEvent::UserNotified(UserNotified {
        run_id: None,
        kind: NotifyKind::Notice,
        text,
        source: Some(NotificationSource::Fallback),
        stall: None,
        work: None,
        webhook: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interrupted_child_preserves_prior_and_partial_output() {
        let (st, summary) = preserve_child_summary(
            None,
            "partial step 2".into(),
            Some("prior step 1"),
            ChildResultStatus::Interrupted,
            Some("stopped by parent"),
        );
        assert_eq!(st, ChildResultStatus::Interrupted);
        assert!(summary.contains("prior step 1"));
        assert!(summary.contains("partial step 2"));

        let (_, prior_only) = preserve_child_summary(
            None,
            String::new(),
            Some("prior completed output"),
            ChildResultStatus::Interrupted,
            Some("stopped"),
        );
        assert_eq!(prior_only, "prior completed output");

        // A failed second run with no live output must NEVER leak a previous run's excerpt.
        let (fail_st, fail_summary) = preserve_child_summary(
            None,
            String::new(),
            Some("run 1 assistant answer"),
            ChildResultStatus::Failed,
            Some("engine start failed: run 2 spawn failed"),
        );
        assert_eq!(fail_st, ChildResultStatus::Failed);
        assert_eq!(fail_summary, "engine start failed: run 2 spawn failed");
    }

    #[test]
    fn undeliverable_child_notice_contains_child_reason_and_utf8_preview() {
        let ev = undeliverable_child_notice_event(
            &ThreadId::new("thr_child_9"),
            Some(&RunId::new("run_42")),
            &ChildResultStatus::Completed,
            &"한국어 결과 ".repeat(120),
            "parent queue refused: plan_mode_read_only",
        );
        let LogEvent::UserNotified(notice) = ev else {
            panic!("expected UserNotified");
        };
        assert_eq!(notice.kind, NotifyKind::Notice);
        assert!(notice.text.contains("Child result undeliverable"));
        assert!(notice.text.contains("thr_child_9"));
        assert!(notice.text.contains("run_42"));
        assert!(notice.text.contains("plan_mode_read_only"));
        assert!(notice.text.contains("Preserved output:"));
    }
}
