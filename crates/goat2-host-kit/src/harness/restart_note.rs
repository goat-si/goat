//! What a parent agent reads about a child after the host restarted.

use goat2_contracts::limits::CHILD_SUMMARY_MAX_BYTES;
use goat2_contracts::text::clamp_bytes;
use goat2_contracts::{ThreadReport, ThreadReportOutcome};

/// Stands before the last text of a child the restart cut off: its last step may have finished.
pub const RESTART_DUPLICATE_NOTE: &str = "The host restarted while this child was working. Its last step may already have taken effect. Check the workspace and any outside system before running the same work again.";

/// The summary of a settled child: its own report, or its last text. `cut_off` says that the restart
/// ended its run; the note comes first, so the size limit never removes it.
pub fn child_summary(
    report: Option<&ThreadReport>,
    never_started: bool,
    cut_off: bool,
    last_text: &str,
) -> String {
    let summary = match report {
        Some(report) => match &report.outcome {
            ThreadReportOutcome::Blocked => format!("blocked: {}", report.summary),
            ThreadReportOutcome::Cancelled => format!("cancelled: {}", report.summary),
            _ => report.summary.clone(),
        },
        None if never_started => "Child did not start: no input was accepted.".to_owned(),
        None if cut_off && last_text.trim().is_empty() => RESTART_DUPLICATE_NOTE.to_owned(),
        None if cut_off => format!("{RESTART_DUPLICATE_NOTE}\n\n{last_text}"),
        None => last_text.to_owned(),
    };
    clamp_bytes(&summary, CHILD_SUMMARY_MAX_BYTES)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(outcome: ThreadReportOutcome) -> ThreadReport {
        ThreadReport {
            run_id: "run-1".into(),
            outcome,
            summary: "done".into(),
        }
    }

    #[test]
    fn only_a_child_the_restart_cut_off_gets_the_note() {
        assert_eq!(child_summary(None, false, false, "last text"), "last text");
        assert_eq!(
            child_summary(None, true, true, "last text"),
            "Child did not start: no input was accepted."
        );
        assert_eq!(
            child_summary(None, false, true, "last text"),
            format!("{RESTART_DUPLICATE_NOTE}\n\nlast text")
        );
        assert_eq!(
            child_summary(None, false, true, " "),
            RESTART_DUPLICATE_NOTE
        );
    }

    #[test]
    fn a_report_speaks_for_the_child() {
        for (outcome, text) in [
            (ThreadReportOutcome::Succeeded, "done"),
            (ThreadReportOutcome::Failed, "done"),
            (ThreadReportOutcome::Blocked, "blocked: done"),
            (ThreadReportOutcome::Cancelled, "cancelled: done"),
        ] {
            assert_eq!(
                child_summary(Some(&report(outcome)), false, true, "x"),
                text
            );
        }
    }

    #[test]
    fn a_long_text_is_cut_and_the_note_stays() {
        let summary = child_summary(None, false, true, &"가".repeat(CHILD_SUMMARY_MAX_BYTES));
        assert!(summary.starts_with(RESTART_DUPLICATE_NOTE));
        assert!(summary.len() <= CHILD_SUMMARY_MAX_BYTES);
    }
}
