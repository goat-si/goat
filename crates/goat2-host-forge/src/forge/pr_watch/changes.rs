//! Convert changes since the cursor into wake lines and context under the watch policy.

use crate::forge::protocol::{PullRequestActivity, PullRequestRemark};
use goat2_contracts::{PullRequestCheck, PullRequestCheckStatus, PullRequestDetail};
use serde::{Deserialize, Serialize};

use super::cursor::{approval_change, time, timestamp};
use super::model::{Cursor, Watch};

pub const MAX_RETAINED_EVENTS: usize = 100;
pub const MAX_RETAINED_BYTES: usize = 32 * 1024;
pub const MAX_EVENT_BYTES: usize = 4 * 1024;
pub const OMITTED_CONTEXT: &str =
    "- Earlier retained watch events were omitted after reaching the limit.";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct RetainedEvent {
    pub id: String,
    pub text: String,
    pub comment: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum EventKind {
    Comment,
    Other,
}

pub fn clip(value: &str, max: usize) -> String {
    if value.len() <= max {
        return value.to_owned();
    }
    let mut end = max.saturating_sub(3).min(value.len());
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &value[..end])
}

pub fn event_id(key: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(key.as_bytes()))
}

pub fn context_bytes(events: &[RetainedEvent]) -> usize {
    serde_json::to_vec(events).map_or_else(
        |_| events.iter().map(|e| e.id.len() + e.text.len() + 32).sum(),
        |bytes| bytes.len(),
    )
}

pub fn bound_context(events: &mut Vec<RetainedEvent>) {
    for event in events.iter_mut() {
        event.id = clip(&event.id, 128);
        event.text = clip(&event.text, MAX_EVENT_BYTES);
    }
    let mut dropped = false;
    while events.len() > MAX_RETAINED_EVENTS || context_bytes(events) > MAX_RETAINED_BYTES {
        events.remove(0);
        dropped = true;
    }
    if dropped && !events.iter().any(|e| e.id == "omitted") {
        let notice = RetainedEvent {
            id: "omitted".into(),
            text: OMITTED_CONTEXT.into(),
            comment: false,
        };
        events.insert(0, notice);
        while events.len() > MAX_RETAINED_EVENTS || context_bytes(events) > MAX_RETAINED_BYTES {
            events.remove(1);
        }
    }
}

#[derive(Default)]
pub struct WatchChanges {
    pub react: Vec<String>,
    pub context: Vec<RetainedEvent>,
    pub reacting_comments: bool,
    pub reacting_other: bool,
}
impl WatchChanges {
    pub fn add(
        &mut self,
        mode: goat2_contracts::PullRequestWatchWakeMode,
        kind: EventKind,
        key: &str,
        lines: Vec<String>,
    ) {
        use goat2_contracts::PullRequestWatchWakeMode::*;
        match mode {
            React => {
                self.reacting_comments |= kind == EventKind::Comment;
                self.reacting_other |= kind == EventKind::Other;
                self.react.extend(lines);
            }
            KeepAsContext => {
                let event = RetainedEvent {
                    id: event_id(key),
                    text: clip(&lines.join("\n"), MAX_EVENT_BYTES),
                    comment: kind == EventKind::Comment,
                };
                if !self.context.iter().any(|existing| existing.id == event.id) {
                    self.context.push(event);
                }
                bound_context(&mut self.context);
            }
            Ignore => {}
        }
    }
}

pub fn remember_context(watch: &mut Watch, incoming: Vec<RetainedEvent>) -> bool {
    let mut new_progress = false;
    for event in incoming {
        if !watch.retained_context.iter().any(|old| {
            old.id == event.id || (old.id.starts_with("legacy:") && old.text == event.text)
        }) {
            new_progress |= !event.comment;
            watch.retained_context.push(event);
        }
    }
    bound_context(&mut watch.retained_context);
    new_progress
}

pub fn add_no_checks(
    events: &mut WatchChanges,
    policy: &goat2_contracts::PullRequestWatchPolicy,
    head: &Option<String>,
    notice: String,
) {
    events.add(
        policy.checks_failed,
        EventKind::Other,
        &format!("no-checks:{head:?}"),
        vec![notice],
    );
}

pub fn comment_wake_count(
    previous: u32,
    head_moved: bool,
    reacting_comments: bool,
    reacting_other: bool,
    new_retained_other: bool,
) -> (u32, bool) {
    let comments_only = reacting_comments && !reacting_other;
    let mut count = if head_moved || reacting_other || new_retained_other {
        0
    } else {
        previous
    };
    if comments_only {
        count = count.saturating_add(1);
    }
    (count, comments_only)
}

const CODERABBIT_ACK_PATTERN: &str = r"(?s)<!-- This is an auto-generated reply by CodeRabbit -->.*?<summary>[^\p{L}<]*Actions? performed</summary>\s*(?:<dl>\s*<dd>\s*<br>\s*)?(?:Full review|Review) triggered\.";

pub fn is_coderabbit_acknowledgement(remark: &PullRequestRemark) -> bool {
    use std::sync::OnceLock;
    static ACK: OnceLock<Option<regex::Regex>> = OnceLock::new();
    let Some(author) = remark.author.as_ref() else {
        return false;
    };
    let login = author.login.to_ascii_lowercase();
    if login.strip_suffix("[bot]").unwrap_or(&login) != "coderabbitai" {
        return false;
    }
    let mut units = 0usize;
    let prefix: String = remark
        .body
        .chars()
        .take_while(|ch| {
            units += ch.len_utf16();
            units <= 1000
        })
        .collect();
    ACK.get_or_init(|| regex::Regex::new(CODERABBIT_ACK_PATTERN).ok())
        .as_ref()
        .is_some_and(|re| re.is_match(&prefix))
}

pub fn remark_mode(
    remark: &PullRequestRemark,
    policy: &goat2_contracts::PullRequestWatchPolicy,
) -> goat2_contracts::PullRequestWatchWakeMode {
    let Some(author) = remark.author.as_ref() else {
        return policy.human_remarks;
    };
    let login = author.login.to_ascii_lowercase();
    let bot = author.is_bot == Some(true) || login.ends_with("[bot]");
    let canonical = login.strip_suffix("[bot]").unwrap_or(&login);
    let allowed = policy.allowed_bot_logins.iter().any(|entry| {
        let entry = entry.to_ascii_lowercase();
        entry.strip_suffix("[bot]").unwrap_or(&entry) == canonical
    });
    if bot && !allowed {
        policy.bot_remarks
    } else {
        policy.human_remarks
    }
}

pub fn changes_with_policy(
    w: &Watch,
    detail: &PullRequestDetail,
    activity: Option<&PullRequestActivity>,
    next: &Cursor,
    policy: &goat2_contracts::PullRequestWatchPolicy,
    conflict_allowed: bool,
) -> Result<WatchChanges, String> {
    use goat2_contracts::PullRequestWatchWakeMode as Mode;
    let mut result = WatchChanges::default();
    if let Some(removal) = detail.merge_queue_removal.as_ref()
        && w.pr.host.eq_ignore_ascii_case("github.com")
        && Some(&removal.id) != w.cursor.merge_queue_removal.as_ref()
        && removal.reason.as_deref() != Some("merged")
        && (w.cursor.merge_queue_baselined
            || w.started_at
                .as_deref()
                .and_then(|started| time(started).ok())
                .zip(time(&removal.removed_at).ok())
                .is_some_and(|(started, removed)| removed.timestamp() >= started.timestamp()))
    {
        result.add(
            policy.checks_failed,
            EventKind::Other,
            &format!("queue:{}", removal.id),
            vec![format!(
                "- It was removed from the merge queue without merging{}.",
                removal
                    .reason
                    .as_ref()
                    .map(|r| format!(": {}", clip(r, 512)))
                    .unwrap_or_default()
            )],
        );
    }
    let commit = next
        .head
        .as_ref()
        .map(|sha| format!(" on {}", sha.chars().take(7).collect::<String>()))
        .unwrap_or_default();
    if let (Some(previous), Some(_), Some(checks)) = (
        &w.cursor.failed_checks,
        &next.failed_checks,
        detail.checks.as_ref(),
    ) && !checks.iter().any(|check| check.placeholder == Some(true))
    {
        let head_moved = w.cursor.head.is_some() && next.head != w.cursor.head;
        let fresh: Vec<_> = checks
            .iter()
            .filter(|c| {
                matches!(
                    c.status,
                    PullRequestCheckStatus::Failure | PullRequestCheckStatus::Cancelled
                )
            })
            .filter(|c| head_moved || !previous.contains(&c.name))
            .collect();
        if !fresh.is_empty() {
            let line = |check: &PullRequestCheck| {
                format!(
                    "  - {} ({}){}",
                    clip(&check.name, 256),
                    match check.required {
                        Some(true) => "required",
                        Some(false) => "advisory",
                        None => "required status unknown",
                    },
                    check
                        .url
                        .as_ref()
                        .map(|u| format!(" {}", clip(u, 1024)))
                        .unwrap_or_default()
                )
            };
            if policy.checks_failed == Mode::KeepAsContext {
                for check in fresh {
                    result.add(
                        policy.checks_failed,
                        EventKind::Other,
                        &format!("failed:{:?}:{}:{:?}", next.head, check.name, check.url),
                        vec![format!("- Checks failed{commit}:"), line(check)],
                    );
                }
            } else {
                let mut lines = vec![format!("- Checks failed{commit}:")];
                lines.extend(fresh.iter().map(|check| line(check)));
                result.add(policy.checks_failed, EventKind::Other, "failures", lines);
            }
        }
    }
    if let Some(line) = approval_change(
        w.cursor.workflow_approvals_required,
        next.workflow_approvals_required,
    ) {
        result.add(
            policy.checks_failed,
            EventKind::Other,
            &format!(
                "approval:{:?}:{:?}",
                next.head, next.workflow_approvals_required
            ),
            vec![line],
        );
    }
    // A cursor can carry checks over from an earlier read; only checks in this read are reported.
    if next.checks.is_some()
        && (next.head != w.cursor.head || next.checks != w.cursor.checks)
        && let Some(checks) = detail.checks.as_ref()
    {
        let required = checks.iter().any(|c| c.required == Some(true));
        let selected: Vec<_> = checks
            .iter()
            .filter(|c| !required || c.required == Some(true))
            .collect();
        if selected.iter().all(|c| {
            !matches!(
                c.status,
                PullRequestCheckStatus::Failure | PullRequestCheckStatus::Cancelled
            )
        }) {
            result.add(
                policy.checks_passed,
                EventKind::Other,
                &format!("passed:{:?}:{:?}", next.head, next.checks),
                vec![format!(
                    "- All {} {}{} passed{}.",
                    selected.len(),
                    if required { "required " } else { "" },
                    if selected.len() == 1 {
                        "check"
                    } else {
                        "checks"
                    },
                    commit
                )],
            );
        }
    }
    let through = time(&w.cursor.remarks_through)?;
    let fresh: Vec<_> = activity
        .map(|activity| {
            activity
                .comments
                .iter()
                .filter(|r| {
                    let Ok(at) = time(timestamp(r)) else {
                        return false;
                    };
                    (at > through || (at == through && !w.cursor.remark_ids.contains(&r.id)))
                        && r.author
                            .as_ref()
                            .is_none_or(|a| !a.login.eq_ignore_ascii_case(&activity.viewer))
                        && !is_coderabbit_acknowledgement(r)
                })
                .collect()
        })
        .unwrap_or_default();
    let render = |r: &PullRequestRemark| {
        format!(
            "  - {}: {}{}",
            r.author
                .as_ref()
                .map(|a| clip(&a.login, 256))
                .unwrap_or_else(|| "someone".into()),
            if r.body.trim().is_empty() {
                clip(r.review_state.as_deref().unwrap_or("reviewed"), 300)
            } else {
                clip(&r.body, 1200)
            },
            r.url
                .as_ref()
                .map(|u| format!(" {}", clip(u, 1024)))
                .unwrap_or_default()
        )
    };
    for mode in [Mode::React, Mode::KeepAsContext] {
        let remarks: Vec<_> = fresh
            .iter()
            .copied()
            .filter(|r| remark_mode(r, policy) == mode)
            .collect();
        if mode == Mode::KeepAsContext {
            for r in remarks {
                result.add(
                    mode,
                    EventKind::Comment,
                    &format!("remark:{}:{}", r.id, timestamp(r)),
                    vec!["- 1 new comment:".into(), render(r)],
                );
            }
        } else if !remarks.is_empty() {
            let mut lines = vec![format!(
                "- {} new {}:",
                remarks.len(),
                if remarks.len() == 1 {
                    "comment"
                } else {
                    "comments"
                }
            )];
            lines.extend(remarks.iter().map(|r| render(r)));
            result.add(mode, EventKind::Comment, "remarks", lines);
        }
    }
    let head_moved = w.cursor.head.is_some() && next.head != w.cursor.head;
    if conflict_allowed && next.conflicting && (!w.cursor.conflicting || head_moved) {
        result.add(
            policy.conflicts,
            EventKind::Other,
            &format!("conflict:{:?}", next.head),
            vec![format!(
                "- The branch now conflicts with {}.",
                clip(&detail.summary.base_branch, 256)
            )],
        );
    } else if conflict_allowed
        && !next.conflicting
        && next.rebase_required == Some(true)
        && (!w.cursor.rebase_notified || head_moved)
        && (w.cursor.rebase_required == Some(false)
            || (head_moved && w.cursor.rebase_required.is_some()))
    {
        result.add(
            policy.conflicts,
            EventKind::Other,
            &format!("rebase:{:?}", next.head),
            vec![format!(
                "- The branch requires a rebase onto {}.",
                clip(&detail.summary.base_branch, 256)
            )],
        );
    }
    Ok(result)
}
