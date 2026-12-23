// Parity-Pair: packages/goat2-client/src/cardSnooze.ts
//! Pure projection, snooze hand-raise, filtering, badge aggregation, and sizing rules
//! for [`crate::activity::ActivityInboxStore`].

use crate::activity::ActivityError;
use crate::activity::types::{
    ActivityBucket, ActivityChange, ActivityFilter, ActivityItem, ActivityItemInput, ActivityTab,
    ActivityTabBadges, NeedsYouReason, SnoozeRecord,
};
use crate::contracts::CoreContractError;

/// Overhead bytes charged per queued [`ActivityChange`] to bound drain batch sizes.
const ACTIVITY_CHANGE_OVERHEAD_BYTES: u64 = 96;

#[derive(Debug, Clone)]
pub(crate) struct StoredActivityItem {
    pub(crate) input: ActivityItemInput,
    pub(crate) snooze: Option<SnoozeRecord>,
}

pub(crate) fn validate_item_input(input: &ActivityItemInput) -> Result<(), ActivityError> {
    if input.key.environment_id.trim().is_empty() {
        return Err(ActivityError::Contract(CoreContractError::InvalidInput {
            field: "environment_id".into(),
            reason: "environment_id must not be empty".into(),
        }));
    }
    if input.key.item_id.trim().is_empty() {
        return Err(ActivityError::Contract(CoreContractError::InvalidInput {
            field: "item_id".into(),
            reason: "item_id must not be empty".into(),
        }));
    }
    if input.tab == ActivityTab::All {
        return Err(ActivityError::InvalidPayload {
            reason: "activity item tab must be a concrete tab (Threads, Bots, or Approvals)".into(),
        });
    }
    Ok(())
}

pub(crate) fn can_snooze_input(input: &ActivityItemInput) -> bool {
    if input.has_pending_approvals {
        return false;
    }
    if input.has_pending_subagent_request {
        return false;
    }
    if input.pending_guest_message_count > 0 {
        return false;
    }
    true
}

fn has_any_needs_you_reason(input: &ActivityItemInput) -> bool {
    input.has_pending_approvals
        || input.has_pending_user_input
        || input.has_pending_subagent_request
        || input.pending_guest_message_count > 0
        || input.has_actionable_proposed_plan
        || input.is_failed
        || input.has_runtime_error
}

fn collect_needs_you_reasons(input: &ActivityItemInput) -> Vec<NeedsYouReason> {
    let mut reasons = Vec::new();
    if input.has_pending_approvals {
        reasons.push(NeedsYouReason::PendingApproval);
    }
    if input.has_pending_user_input {
        reasons.push(NeedsYouReason::PendingUserInput);
    }
    if input.has_pending_subagent_request {
        reasons.push(NeedsYouReason::PendingSubagentRequest);
    }
    if input.pending_guest_message_count > 0 {
        reasons.push(NeedsYouReason::PendingGuestMessage);
    }
    if input.has_actionable_proposed_plan {
        reasons.push(NeedsYouReason::ActionableProposedPlan);
    }
    if input.is_failed {
        reasons.push(NeedsYouReason::RunFailed);
    }
    if input.has_runtime_error {
        reasons.push(NeedsYouReason::RuntimeError);
    }
    reasons
}

/// Mirrors `threadRaisedHandWhileSnoozed` in `packages/client-runtime/src/state/threadSettled.ts`.
/// When `snoozed_at_ms` is unknown (`None`), existing questions and failures remain visible rather
/// than being hidden behind an invented snooze start timestamp.
fn raised_hand_while_snoozed(
    input: &ActivityItemInput,
    snoozed_at_ms: Option<u64>,
) -> Option<NeedsYouReason> {
    if input.has_pending_approvals {
        return Some(NeedsYouReason::PendingApproval);
    }
    if input.has_pending_subagent_request {
        return Some(NeedsYouReason::PendingSubagentRequest);
    }
    if input.pending_guest_message_count > 0 {
        return Some(NeedsYouReason::PendingGuestMessage);
    }
    if input.has_pending_user_input {
        let is_new_or_unknown = match (snoozed_at_ms, input.pending_user_input_at_ms) {
            (Some(snoozed_at), Some(asked_at)) => asked_at > snoozed_at,
            _ => true,
        };
        if is_new_or_unknown {
            return Some(NeedsYouReason::PendingUserInput);
        }
    }
    let failure_reason = if input.is_failed {
        Some(NeedsYouReason::RunFailed)
    } else if input.has_runtime_error {
        Some(NeedsYouReason::RuntimeError)
    } else {
        None
    };
    if let Some(reason) = failure_reason {
        let is_fresh_failure = match (snoozed_at_ms, input.failed_at_ms) {
            (None, _) => true,
            (Some(snoozed_at), Some(failed_at)) => failed_at > snoozed_at,
            (Some(_), None) => false,
        };
        if is_fresh_failure {
            return Some(reason);
        }
    }
    None
}

fn is_unread_input(input: &ActivityItemInput) -> bool {
    match input.last_read_at_ms {
        None => true,
        Some(read_at) => input.last_activity_at_ms > read_at,
    }
}

pub(crate) fn project_bucket_without_snooze(input: &ActivityItemInput) -> ActivityBucket {
    if has_any_needs_you_reason(input) {
        return ActivityBucket::NeedsYou;
    }
    if input.is_running {
        return ActivityBucket::Running;
    }
    if !input.is_settled && is_unread_input(input) {
        return ActivityBucket::UnreadDone;
    }
    ActivityBucket::Settled
}

pub(crate) fn project_bucket_stored(stored: &StoredActivityItem, now_ms: u64) -> ActivityBucket {
    let input = &stored.input;
    let effectively_snoozed = match (input.snoozed_until_ms, stored.snooze.as_ref()) {
        (Some(until_ms), Some(record)) if until_ms > now_ms => {
            raised_hand_while_snoozed(input, record.snoozed_at_ms).is_none()
        }
        (Some(until_ms), None) if until_ms > now_ms => {
            raised_hand_while_snoozed(input, input.snoozed_at_ms).is_none()
        }
        _ => false,
    };
    if effectively_snoozed {
        ActivityBucket::Snoozed
    } else {
        project_bucket_without_snooze(input)
    }
}

pub(crate) fn project_item_without_snooze(
    input: &ActivityItemInput,
) -> (ActivityBucket, Vec<NeedsYouReason>) {
    let reasons = collect_needs_you_reasons(input);
    if !reasons.is_empty() {
        return (ActivityBucket::NeedsYou, reasons);
    }
    if input.is_running {
        return (ActivityBucket::Running, reasons);
    }
    if !input.is_settled && is_unread_input(input) {
        return (ActivityBucket::UnreadDone, reasons);
    }
    (ActivityBucket::Settled, reasons)
}

pub(crate) fn project_stored(stored: &StoredActivityItem, now_ms: u64) -> ActivityItem {
    let input = &stored.input;
    let mut woke_early_reason = None;

    let effectively_snoozed = match (input.snoozed_until_ms, stored.snooze.as_ref()) {
        (Some(until_ms), Some(record)) if until_ms > now_ms => {
            if let Some(reason) = raised_hand_while_snoozed(input, record.snoozed_at_ms) {
                woke_early_reason = Some(reason);
                false
            } else {
                true
            }
        }
        (Some(until_ms), None) if until_ms > now_ms => {
            if let Some(reason) = raised_hand_while_snoozed(input, input.snoozed_at_ms) {
                woke_early_reason = Some(reason);
                false
            } else {
                true
            }
        }
        _ => false,
    };

    let (bucket, needs_you_reasons) = if effectively_snoozed {
        (ActivityBucket::Snoozed, Vec::new())
    } else {
        project_item_without_snooze(input)
    };

    let is_unread = match bucket {
        ActivityBucket::NeedsYou | ActivityBucket::UnreadDone => true,
        ActivityBucket::Running => is_unread_input(input),
        ActivityBucket::Snoozed | ActivityBucket::Settled => false,
    };

    ActivityItem {
        key: input.key.clone(),
        kind: input.kind,
        tab: input.tab,
        title: input.title.clone(),
        owned_by_current_user: input.owned_by_current_user,
        bucket,
        needs_you_reasons,
        is_unread,
        is_pinned: input.is_pinned,
        is_archived: input.is_archived,
        last_activity_at_ms: input.last_activity_at_ms,
        last_read_at_ms: input.last_read_at_ms,
        snooze: if effectively_snoozed {
            stored.snooze.clone()
        } else {
            None
        },
        woke_early_reason,
    }
}

pub(crate) fn matches_filter(item: &ActivityItem, filter: &ActivityFilter) -> bool {
    if filter.tab != ActivityTab::All && item.tab != filter.tab {
        return false;
    }
    if filter.owned_agents_only && !item.owned_by_current_user {
        return false;
    }
    if !filter.include_archived && item.is_archived {
        return false;
    }
    if !filter.include_snoozed && item.bucket == ActivityBucket::Snoozed {
        return false;
    }
    if !filter.include_settled && item.bucket == ActivityBucket::Settled {
        return false;
    }
    if let Some(env_id) = &filter.environment_id
        && &item.key.environment_id != env_id
    {
        return false;
    }
    true
}

pub(crate) fn add_bucket_to_badge(badge: &mut ActivityTabBadges, bucket: ActivityBucket) {
    match bucket {
        ActivityBucket::NeedsYou => {
            badge.needs_you_count = badge.needs_you_count.saturating_add(1);
            badge.total_unread_count = badge.total_unread_count.saturating_add(1);
        }
        ActivityBucket::Running => {
            badge.running_count = badge.running_count.saturating_add(1);
        }
        ActivityBucket::UnreadDone => {
            badge.unread_done_count = badge.unread_done_count.saturating_add(1);
            badge.total_unread_count = badge.total_unread_count.saturating_add(1);
        }
        ActivityBucket::Snoozed => {
            badge.snoozed_count = badge.snoozed_count.saturating_add(1);
        }
        ActivityBucket::Settled => {}
    }
}

pub(crate) fn sub_bucket_from_badge(badge: &mut ActivityTabBadges, bucket: ActivityBucket) {
    match bucket {
        ActivityBucket::NeedsYou => {
            badge.needs_you_count = badge.needs_you_count.saturating_sub(1);
            badge.total_unread_count = badge.total_unread_count.saturating_sub(1);
        }
        ActivityBucket::Running => {
            badge.running_count = badge.running_count.saturating_sub(1);
        }
        ActivityBucket::UnreadDone => {
            badge.unread_done_count = badge.unread_done_count.saturating_sub(1);
            badge.total_unread_count = badge.total_unread_count.saturating_sub(1);
        }
        ActivityBucket::Snoozed => {
            badge.snoozed_count = badge.snoozed_count.saturating_sub(1);
        }
        ActivityBucket::Settled => {}
    }
}

pub(crate) fn concrete_tab_index(tab: ActivityTab) -> Option<usize> {
    match tab {
        ActivityTab::Threads => Some(0),
        ActivityTab::Bots => Some(1),
        ActivityTab::Approvals => Some(2),
        ActivityTab::All => None,
    }
}

pub(crate) fn estimate_change_bytes(change: &ActivityChange) -> u64 {
    let payload_bytes = match change {
        ActivityChange::ItemUpserted { item, .. } => {
            (item.key.environment_id.len() + item.key.item_id.len() + item.title.len()) as u64
                + (item.needs_you_reasons.len() as u64 * 16)
        }
        ActivityChange::ItemRemoved { key, .. } => {
            (key.environment_id.len() + key.item_id.len()) as u64
        }
        ActivityChange::SummaryUpdated { summary, .. } => (summary.by_tab.len() as u64) * 32 + 40,
    };
    ACTIVITY_CHANGE_OVERHEAD_BYTES.saturating_add(payload_bytes)
}
