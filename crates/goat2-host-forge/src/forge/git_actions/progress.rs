//! Live progress reporting for `git_run_action` (phases, hooks, and hook stdout/stderr).
//!
//! Ported from GOAT 1 `apps/server/src/git/commitMessage.ts:3,38-50` (`sanitizeProgressText`)
//! and `apps/server/src/git/GitManager.ts:1834-1935,2819-2970` @ `9a305e95e5b`.

use std::sync::Arc;

use goat2_contracts::{GitActionProgressEvent, GitActionProgressPhase, GitStackedAction};

/// Maximum sanitized length for one streamed progress line (v1 `MAX_PROGRESS_TEXT_LENGTH`).
pub const MAX_PROGRESS_TEXT_LEN: usize = 500;

/// Sink receiving live [`GitActionProgressEvent`] frames during a `git_run_action` execution.
pub type GitActionProgressSink = Arc<dyn Fn(GitActionProgressEvent) + Send + Sync>;

/// Pre-mutation admission fence checked before a queued `git_run_action` takes effect
/// (for example, re-verifying peer authorization on `/mesh/panel_stream` after waiting on
/// `command_lock` or `repo_lock`). Once mutation begins, the action finishes cleanly rather
/// than aborting mid-write.
pub type GitActionAdmissionCheck = Arc<dyn Fn() -> bool + Send + Sync>;

tokio::task_local! {
    /// Active WS progress sink scoped around `ClientFrame::GitRunAction` handling.
    pub static ACTIVE_GIT_ACTION_PROGRESS: GitActionProgressSink;
    /// Optional pre-mutation admission predicate scoped around peer-originated `GitRunAction`.
    pub static ACTIVE_GIT_ACTION_ADMISSION_CHECK: GitActionAdmissionCheck;
}

/// Returns the active progress sink for the current task, if any.
pub fn active_sink() -> Option<GitActionProgressSink> {
    ACTIVE_GIT_ACTION_PROGRESS.try_with(Arc::clone).ok()
}

/// Returns `true` when no admission check is scoped or when the scoped check still authorizes
/// starting a `git_run_action` mutation.
pub fn admission_allowed() -> bool {
    ACTIVE_GIT_ACTION_ADMISSION_CHECK
        .try_with(|check| check())
        .unwrap_or(true)
}

/// Emits a progress event when a sink is scoped on the current task; no-op otherwise.
pub fn emit(event: GitActionProgressEvent) {
    let _ = ACTIVE_GIT_ACTION_PROGRESS.try_with(|sink| sink(event));
}

/// Computes the ordered phase list announced by `action_started` (v1 `GitManager.ts:2819-2824`).
pub fn phases_for_action(
    action: GitStackedAction,
    feature_branch: bool,
) -> Vec<GitActionProgressPhase> {
    let wants_commit = matches!(
        action,
        GitStackedAction::Commit | GitStackedAction::CommitPush | GitStackedAction::CommitPushPr
    );
    let wants_push = matches!(
        action,
        GitStackedAction::Push
            | GitStackedAction::CommitPush
            | GitStackedAction::CommitPushPr
            | GitStackedAction::CreatePr
    );
    let wants_pr = matches!(
        action,
        GitStackedAction::CreatePr | GitStackedAction::CommitPushPr
    );
    let mut phases = Vec::with_capacity(4);
    if feature_branch {
        phases.push(GitActionProgressPhase::Branch);
    }
    if wants_commit {
        phases.push(GitActionProgressPhase::Commit);
    }
    if wants_push {
        phases.push(GitActionProgressPhase::Push);
    }
    if wants_pr {
        phases.push(GitActionProgressPhase::Pr);
    }
    phases
}

/// Strips ANSI escape sequences and non-whitespace control characters, trims, and bounds a
/// streamed hook line to [`MAX_PROGRESS_TEXT_LEN`] Unicode scalar values.
pub fn sanitize_progress_text(raw: &str) -> Option<String> {
    let stripped = strip_ansi_and_controls(raw);
    let trimmed = stripped.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut out = String::new();
    for ch in trimmed.chars().take(MAX_PROGRESS_TEXT_LEN) {
        out.push(ch);
    }
    let final_str = out.trim_end();
    if final_str.is_empty() {
        None
    } else {
        Some(final_str.to_owned())
    }
}

fn strip_ansi_and_controls(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            match chars.peek().copied() {
                // CSI: ESC [ ... final byte 0x40..=0x7E
                Some('[') => {
                    chars.next();
                    for next in chars.by_ref() {
                        if ('@'..='~').contains(&next) {
                            break;
                        }
                    }
                }
                // OSC: ESC ] ... BEL or ESC \
                Some(']') => {
                    chars.next();
                    while let Some(next) = chars.next() {
                        if next == '\x07' {
                            break;
                        }
                        if next == '\x1b' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                // 2-byte escape sequence
                Some(_) => {
                    chars.next();
                }
                None => {}
            }
            continue;
        }
        if ch == '\t' {
            out.push(' ');
        } else if !ch.is_control() {
            out.push(ch);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_strips_ansi_controls_and_caps_length() {
        assert_eq!(sanitize_progress_text("   \r\n\t  "), None);
        assert_eq!(
            sanitize_progress_text("\x1b[32m✓\x1b[0m lint\tpassed\x07"),
            Some("✓ lint passed".to_owned())
        );
        let long = format!("{}😀", "a".repeat(MAX_PROGRESS_TEXT_LEN));
        let sanitized = sanitize_progress_text(&long).expect("non-empty");
        assert_eq!(sanitized.chars().count(), MAX_PROGRESS_TEXT_LEN);
        assert_eq!(sanitized, "a".repeat(MAX_PROGRESS_TEXT_LEN));
    }

    #[tokio::test]
    async fn task_local_emits_only_when_scoped() {
        // Unscoped emit is a silent no-op.
        emit(GitActionProgressEvent::HookStarted {
            hook_name: "pre-commit".to_owned(),
        });

        let events = Arc::new(std::sync::Mutex::new(Vec::new()));
        let captured = Arc::clone(&events);
        let sink: GitActionProgressSink = Arc::new(move |ev| {
            captured.lock().expect("lock").push(ev);
        });
        ACTIVE_GIT_ACTION_PROGRESS
            .scope(sink, async {
                emit(GitActionProgressEvent::PhaseStarted {
                    phase: GitActionProgressPhase::Commit,
                    label: "Committing...".to_owned(),
                });
            })
            .await;
        assert_eq!(events.lock().expect("lock").len(), 1);
    }
}
