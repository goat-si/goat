//! The pure core of applying one pull request read to its watch: rebuild a waiting update from its
//! base, advance the cursor, collect what changed under the person's policy and compose the update
//! text (or drop an update whose change went away). Moved out of goat2-host-core
//! core/pr_watch.rs `apply` (Wave F); the host keeps the lock, the file and the card refresh.

use crate::forge::protocol::PullRequestActivity;
use goat2_contracts::{PullRequestDetail, PullRequestState, PullRequestWatchPolicy};

use super::changes::{
    MAX_EVENT_BYTES, RetainedEvent, WatchChanges, add_no_checks, changes_with_policy, clip,
    comment_wake_count, event_id, remember_context,
};
use super::cursor::{approval_check_states, cursor, time};
use super::delivery::PROGRESS_NOTE;
use super::model::{Base, Pending, Watch, compute_checks_pending};

/// What [next_update] did to the watch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Applied {
    /// Nothing changed: the watch is not written.
    Untouched,
    /// The watch changed (a new or rebuilt pending update, or a dropped one): write it.
    Changed,
}

/// Applies one read (`detail`, the activity when it was read completely, the workflow approvals
/// count) to `watch`. `policy` is read once, after the cursor advanced; `card_updated_at` (the
/// thread card's `updated_at`) only when the policy limits conflict notices to recent threads.
pub fn next_update(
    watch: &mut Watch,
    detail: &PullRequestDetail,
    activity: &Option<PullRequestActivity>,
    approvals: Option<u32>,
    policy: impl FnOnce() -> PullRequestWatchPolicy,
    card_updated_at: impl FnOnce() -> Option<String>,
) -> Result<Applied, String> {
    let complete_read = activity.is_some();
    // A final update, one on its way to the thread, or one an older build wrote stays as it is.
    let replacing = match watch.pending.as_ref() {
        None => None,
        Some(p) if p.ended || p.batch.is_some() => return Ok(Applied::Untouched),
        Some(p) => match p.base.clone() {
            Some(base) => Some((base, p.since_ms, p.id.clone(), p.text.clone())),
            None => return Ok(Applied::Untouched),
        },
    };
    let terminal = matches!(
        detail.summary.state,
        PullRequestState::Merged | PullRequestState::Closed
    );
    // Without the activity read a rebuilt update would miss the comments it carries: it waits
    // for the next complete read (a merge or close still replaces it).
    if replacing.is_some() && !complete_read && !terminal {
        return Ok(Applied::Untouched);
    }
    if let Some((base, ..)) = replacing.as_ref() {
        base.restore(&mut *watch);
    }
    let mut base = Base::of(&*watch);
    let legacy = std::mem::take(&mut watch.cursor.context);
    if !legacy.is_empty() {
        let text = clip(&legacy.join("\n"), MAX_EVENT_BYTES);
        let id = format!("legacy:{}", event_id(&text));
        remember_context(
            &mut *watch,
            vec![RetainedEvent {
                id,
                text,
                comment: false,
            }],
        );
    }
    if let Some(pending) = watch.pending.as_ref()
        && pending.context_ids.is_empty()
        && let Some((_, text)) = pending
            .text
            .split_once("- Earlier watch events retained as context:\n")
    {
        let text = clip(text.trim_end_matches(PROGRESS_NOTE).trim(), MAX_EVENT_BYTES);
        let id = format!("legacy:{}", event_id(&text));
        remember_context(
            &mut *watch,
            vec![RetainedEvent {
                id,
                text,
                comment: false,
            }],
        );
    }
    let mut next = if terminal {
        let mut next = watch.cursor.clone();
        next.state = detail.summary.state.clone();
        next.mergeability = detail.summary.mergeability.clone();
        next
    } else {
        cursor(detail, activity.as_ref(), Some(&watch.cursor))?
    };
    if let Some(count) = approvals {
        next.workflow_approvals_required = Some(count);
        if detail.head_sha.is_some() && next.approval_head != detail.head_sha {
            next.approval_checks = None;
        }
        if detail.head_sha.is_some() {
            next.approval_head = detail.head_sha.clone();
        }
        if let Some(states) = approval_check_states(detail) {
            next.approval_checks = Some(states);
        }
    }
    let policy = policy();
    let conflict_allowed = policy.conflict_max_idle_days.is_none_or(|days| {
        card_updated_at()
            .as_deref()
            .and_then(|updated_at| time(updated_at).ok())
            .is_none_or(|updated| {
                chrono::Utc::now()
                    .signed_duration_since(updated)
                    .num_seconds()
                    <= i64::from(days) * 24 * 60 * 60
            })
    });
    let mut events = if terminal {
        WatchChanges::default()
    } else {
        changes_with_policy(
            &*watch,
            detail,
            activity.as_ref(),
            &next,
            &policy,
            conflict_allowed,
        )?
    };
    // GOAT 1 pullRequestWatch.ts:251-273,521-523 reports a head with no checks once.
    if !terminal
        && let Some(checks) = detail.checks.as_ref()
        && !checks.iter().any(|check| check.placeholder == Some(true))
    {
        let w = &mut *watch;
        if next.head != w.cursor.head {
            w.checks_waiting_since_ms = None;
            w.no_checks_reported = false;
        }
        if checks.is_empty() {
            let now = chrono::Utc::now().timestamp_millis();
            let since = *w.checks_waiting_since_ms.get_or_insert(now);
            if !w.no_checks_reported && now.saturating_sub(since) >= 15 * 60_000 {
                let commit = next
                    .head
                    .as_ref()
                    .map(|sha| format!(" on {}", sha.chars().take(7).collect::<String>()))
                    .unwrap_or_default();
                let notice = format!(
                    "- No checks have reported{commit} after {} minutes. None may be configured to run on this change.",
                    (now - since) / 60_000
                );
                add_no_checks(&mut events, &policy, &next.head, notice);
                w.no_checks_reported = true;
            }
        } else {
            w.checks_waiting_since_ms = None;
            w.no_checks_reported = true;
        }
    }
    let new_retained_other = remember_context(&mut *watch, events.context);
    // A pending wake is rebuilt from its base. Preserve the progress reset there as well,
    // because a repeated read will deduplicate the already-retained event.
    if new_retained_other {
        base.comment_wakes = 0;
    }
    let (count, comments_only) = comment_wake_count(
        watch.comment_wakes,
        next.head != watch.cursor.head,
        events.reacting_comments,
        events.reacting_other,
        new_retained_other,
    );
    watch.comment_wakes = count;
    let exhausted = comments_only && count >= 10;
    let mut lines = events.react;
    let mut context_ids = Vec::new();
    if (terminal || !lines.is_empty()) && !watch.retained_context.is_empty() {
        lines.push("- Earlier watch events retained as context:".to_owned());
        for event in &watch.retained_context {
            context_ids.push(event.id.clone());
            lines.push(event.text.clone());
        }
    }
    if complete_read {
        watch.failures = 0;
        watch.retry_at_ms = 0;
    }
    watch.checks_pending = compute_checks_pending(detail, watch.no_checks_reported);
    let text = if terminal {
        let retained = if lines.is_empty() {
            String::new()
        } else {
            format!("\n{}", lines.join("\n"))
        };
        format!(
            "Pull request #{} ({}) was {}, so GOAT stopped watching it.{retained}",
            watch.pr.number,
            watch.url,
            if detail.summary.state == PullRequestState::Merged {
                "merged"
            } else {
                "closed"
            }
        )
    } else if !lines.is_empty() {
        format!(
            "Update on pull request #{} ({}), which GOAT is watching for you:\n{}\n\n{}",
            watch.pr.number,
            watch.url,
            lines.join("\n"),
            if exhausted {
                "GOAT stopped watching after 10 comment-only updates in a row. Call goat_pull_request_watch to watch it again."
            } else {
                PROGRESS_NOTE
            }
        )
    } else {
        // Nothing to report (a waiting update whose change went away is dropped).
        watch.cursor = next;
        watch.pending = None;
        return Ok(Applied::Changed);
    };
    let ended = terminal || exhausted;
    // Persist a fresh ID with the pending wake; replay after a crash keeps that same ID.
    // Progress wakes are tagged `pr-watch:progress:` so the actor sets `background_wake`
    // (v1 `latestRunBackgroundWake`) only on non-terminal wakes. A waiting update whose text did
    // not change keeps its ID.
    let (id, since_ms) = match replacing {
        Some((_, since_ms, id, old_text)) if old_text == text && !ended => (id, since_ms),
        other => (
            if ended {
                format!("pr-watch:terminal:{}", goat2_host_kit::util::new_id("wake"))
            } else {
                format!("pr-watch:progress:{}", goat2_host_kit::util::new_id("wake"))
            },
            other.map_or_else(
                || chrono::Utc::now().timestamp_millis(),
                |(_, since, ..)| since,
            ),
        ),
    };
    watch.pending = Some(Pending {
        id,
        text,
        cursor: next,
        ended,
        batch: None,
        batch_of: None,
        base: (!ended).then_some(base),
        since_ms,
        context_ids,
    });
    Ok(Applied::Changed)
}
