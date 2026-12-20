//! Canonical RN-parity Priority Threads sort & bucketing comparator (`IMG_3525` fix).
//!
//! Direct Rust port of:
//! - `packages/client-runtime/src/state/threadListPriority.ts`
//! - `packages/goat2-client/src/shared/threadSort.ts` (`sortByRankThenPrompt`, `threadLastPromptAt`)
//! - `apps/mobile/src/features/threads/threadListV2.ts`

use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::BTreeMap;

/// Runtime lifecycle status of a thread's active turn/run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThreadRuntimeStatus {
    Preparing,
    Queued,
    Starting,
    Running,
    Waiting,
    Idle,
    Failed,
    Completed,
    Interrupted,
    Cancelled,
}

/// Delegated subagent request lifted onto its owner thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PendingSubagentRequest {
    Approval,
    UserInput,
}

/// Priority lift inherited from folded launch children.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LaunchLift {
    Approval,
    Input,
    Working,
    Unseen,
}

/// User settlement override on a thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SettledOverride {
    #[default]
    None,
    Settled,
    Active,
}

/// Row status shared by web sidebar and mobile thread list (`resolveThreadListStatus`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThreadListStatus {
    Approval,
    Input,
    Request,
    Working,
    Waiting,
    Failed,
    Limited,
    Ready,
}

/// Priority urgency rank (`0`: needs user, `1`: working/waiting, `2`: unread/woke/held).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum ThreadPriorityRank {
    NeedsYou = 0,
    Working = 1,
    Unread = 2,
}

/// Canonical section placement (`Snoozed > Priority > Settled > Pinned > Active`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThreadListSection {
    Snoozed,
    Priority,
    Settled,
    Pinned,
    Active,
}

/// Hold state keeping a read Priority row visible until "Clear read" or settlement change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PriorityHoldState {
    pub held_settled_override: SettledOverride,
    pub released: bool,
}

/// Input snapshot for one candidate thread row.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PriorityThreadCandidate {
    pub environment_id: String,
    pub thread_id: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub latest_user_message_at_ms: Option<i64>,
    /// `None` = server omits field (fallback to `latest_user_message_at_ms`);
    /// `Some(None)` = server explicitly reports no user-authored message (`null`);
    /// `Some(Some(ms))` = server authored timestamp.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_double_option"
    )]
    pub latest_user_authored_message_at_ms: Option<Option<i64>>,
    pub has_pending_approvals: bool,
    pub has_pending_user_input: bool,
    pub pending_subagent_request: Option<PendingSubagentRequest>,
    pub pending_guest_message_count: u32,
    pub runtime_status: Option<ThreadRuntimeStatus>,
    pub runtime_is_usage_limit: bool,
    pub blocked_on_thread_wait: bool,
    pub latest_run_start_held: bool,
    pub latest_run_completed_at_ms: Option<i64>,
    pub latest_run_interrupted_or_cancelled: bool,
    /// `None` = server omits field; `Some(opt)` = explicit notification timestamp (or `null`).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_double_option"
    )]
    pub notification_completed_at_ms: Option<Option<i64>>,
    pub marked_unread_completion_at_ms: Option<i64>,
    /// `None` = older server omits field (use local watermark); `Some(opt)` = authoritative server value (or `null`).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_double_option"
    )]
    pub server_last_visited_at_ms: Option<Option<i64>>,
    pub local_last_visited_at_ms: Option<i64>,
    pub woke_at_ms: Option<i64>,
    pub snoozed_until_ms: Option<i64>,
    pub settled_override: SettledOverride,
    pub has_queued_messages: bool,
    pub pinned: bool,
    pub is_remote_delegated_child: bool,
    pub has_child_attention: bool,
    pub launch_lift: Option<LaunchLift>,
}

impl PriorityThreadCandidate {
    /// RN `threadListV2.ts` priority/hold key (`<environmentId>:<threadId>`).
    /// Note: distinct from [`crate::id::HostScopedThreadId`] (`<environmentId>::<threadId>`).
    pub fn scoped_key(&self) -> String {
        format!("{}:{}", self.environment_id, self.thread_id)
    }
}

fn deserialize_double_option<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

/// Ranked entry inside the Priority bucket.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RankedPriorityThread {
    pub scoped_key: String,
    pub environment_id: String,
    pub thread_id: String,
    pub rank: ThreadPriorityRank,
    pub last_prompt_at_ms: i64,
    pub pinned: bool,
}

/// Urgency sub-counts for Priority header badges.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PriorityBucketCounts {
    pub needs_you: usize,
    pub working: usize,
    pub unread: usize,
}

/// Partitioned sections produced by [`sort_and_bucket_priority_threads`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PriorityBucketResult {
    pub priority: Vec<RankedPriorityThread>,
    pub pinned: Vec<String>,
    pub active: Vec<String>,
    pub snoozed: Vec<String>,
    pub settled: Vec<String>,
    pub counts: PriorityBucketCounts,
}

/// Exact port of RN `resolveThreadListStatus` (`threadListPriority.ts:36-62`).
pub fn resolve_thread_list_status(candidate: &PriorityThreadCandidate) -> ThreadListStatus {
    if candidate.has_pending_approvals
        || candidate.pending_subagent_request == Some(PendingSubagentRequest::Approval)
    {
        return ThreadListStatus::Approval;
    }
    if candidate.has_pending_user_input
        || candidate.pending_subagent_request == Some(PendingSubagentRequest::UserInput)
    {
        return ThreadListStatus::Input;
    }
    if candidate.pending_guest_message_count > 0 {
        return ThreadListStatus::Request;
    }
    if candidate.runtime_status == Some(ThreadRuntimeStatus::Running)
        && candidate.blocked_on_thread_wait
    {
        return ThreadListStatus::Waiting;
    }
    if candidate.runtime_status == Some(ThreadRuntimeStatus::Starting)
        && candidate.latest_run_start_held
    {
        return ThreadListStatus::Waiting;
    }
    match candidate.runtime_status {
        Some(
            ThreadRuntimeStatus::Preparing
            | ThreadRuntimeStatus::Queued
            | ThreadRuntimeStatus::Starting
            | ThreadRuntimeStatus::Running
            | ThreadRuntimeStatus::Waiting,
        ) => ThreadListStatus::Working,
        Some(ThreadRuntimeStatus::Idle) => ThreadListStatus::Waiting,
        Some(ThreadRuntimeStatus::Failed) => {
            if candidate.runtime_is_usage_limit {
                ThreadListStatus::Limited
            } else {
                ThreadListStatus::Failed
            }
        }
        _ => ThreadListStatus::Ready,
    }
}

/// Resolves effective `lastVisitedAt`: server value wins whenever the server provides the field.
pub fn resolve_last_visited_at_ms(candidate: &PriorityThreadCandidate) -> Option<i64> {
    match candidate.server_last_visited_at_ms {
        None => candidate.local_last_visited_at_ms,
        Some(server_value) => server_value,
    }
}

/// Exact port of RN `hasUnseenCompletion` (`threadListPriority.ts:116-129`).
pub fn has_unseen_completion(candidate: &PriorityThreadCandidate) -> bool {
    let automatic = match candidate.notification_completed_at_ms {
        None => {
            if candidate.latest_run_interrupted_or_cancelled {
                None
            } else {
                candidate.latest_run_completed_at_ms
            }
        }
        Some(explicit) => explicit,
    };

    let latest_completion = match (automatic, candidate.marked_unread_completion_at_ms) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    };

    let (Some(completion_ms), Some(visited_ms)) =
        (latest_completion, resolve_last_visited_at_ms(candidate))
    else {
        return false;
    };
    completion_ms > visited_ms
}

/// Exact port of RN `isThreadWoke` (`threadListPriority.ts:141-145`).
pub fn is_thread_woke(woke_at_ms: Option<i64>, last_visited_at_ms: Option<i64>) -> bool {
    let Some(woke_ms) = woke_at_ms else {
        return false;
    };
    match last_visited_at_ms {
        None => true,
        Some(visited_ms) => visited_ms < woke_ms,
    }
}

/// Returns `true` when the thread is currently snoozed beyond `now_ms`.
pub fn is_thread_snoozed(candidate: &PriorityThreadCandidate, now_ms: i64) -> bool {
    candidate
        .snoozed_until_ms
        .is_some_and(|until| until > now_ms)
}

/// Returns `true` when the thread is effectively settled (queued messages keep it active).
pub fn is_thread_settled(candidate: &PriorityThreadCandidate) -> bool {
    candidate.settled_override == SettledOverride::Settled && !candidate.has_queued_messages
}

/// Exact port of RN `threadListV2PriorityRank` + `resolveThreadPriorityRank` + `liftedPriorityRank`.
pub fn resolve_priority_rank(
    candidate: &PriorityThreadCandidate,
    now_ms: i64,
) -> Option<ThreadPriorityRank> {
    if is_thread_snoozed(candidate, now_ms) {
        return None;
    }
    let status = resolve_thread_list_status(candidate);
    let own_rank = if matches!(status, ThreadListStatus::Approval | ThreadListStatus::Input)
        || candidate.has_child_attention
    {
        Some(ThreadPriorityRank::NeedsYou)
    } else if candidate.is_remote_delegated_child {
        // Remote delegated children take a Priority place only when asking the user.
        None
    } else if matches!(
        status,
        ThreadListStatus::Working | ThreadListStatus::Waiting
    ) {
        Some(ThreadPriorityRank::Working)
    } else {
        let last_visited = resolve_last_visited_at_ms(candidate);
        // Matches RN `resolveThreadListV2WokeAt`: older servers omitting `lastVisitedAt`
        // (`server_last_visited_at_ms == None`) cannot persist wake acknowledgements.
        let effective_woke = if candidate.server_last_visited_at_ms.is_none()
            || candidate.settled_override == SettledOverride::Settled
        {
            None
        } else {
            candidate.woke_at_ms
        };
        if has_unseen_completion(candidate) || is_thread_woke(effective_woke, last_visited) {
            Some(ThreadPriorityRank::Unread)
        } else {
            None
        }
    };

    apply_launch_lift(own_rank, candidate.launch_lift)
}

/// Exact port of RN `holdThreadPriorityRank` (`threadListPriority.ts:187-198`).
pub fn hold_priority_rank(
    rank: Option<ThreadPriorityRank>,
    settled_override: SettledOverride,
    hold: Option<PriorityHoldState>,
) -> Option<ThreadPriorityRank> {
    let Some(hold) = hold else {
        return rank;
    };
    if hold.released || rank.is_some() {
        return rank;
    }
    if hold.held_settled_override == settled_override {
        Some(ThreadPriorityRank::Unread)
    } else {
        None
    }
}

/// Exact port of RN `resolveThreadListSection` (`threadListPriority.ts:204-215`).
pub fn resolve_thread_list_section(
    snoozed: bool,
    settled: bool,
    pinned: bool,
    priority: bool,
) -> ThreadListSection {
    if snoozed {
        return ThreadListSection::Snoozed;
    }
    if priority {
        return ThreadListSection::Priority;
    }
    if settled {
        return ThreadListSection::Settled;
    }
    if pinned {
        return ThreadListSection::Pinned;
    }
    ThreadListSection::Active
}

/// Exact port of RN `threadLastPromptAt` (`packages/goat2-client/src/shared/threadSort.ts:34-43`).
/// Streamed events move `updated_at_ms`, never prompt time, so Priority rows stay stable while running.
pub fn thread_last_prompt_at_ms(candidate: &PriorityThreadCandidate) -> i64 {
    let prompted = match candidate.latest_user_authored_message_at_ms {
        None => candidate.latest_user_message_at_ms,
        Some(authored) => authored,
    };
    candidate.created_at_ms.max(prompted.unwrap_or(0)).max(0)
}

/// Exact comparator for RN `sortByRankThenPrompt`:
/// 1. Lowest urgency rank first (`NeedsYou < Working < Unread`)
/// 2. Most recently prompted by user first (`last_prompt_at_ms DESC`)
/// 3. Deterministic tie-break by `scoped_key ASC`
pub fn compare_priority_entries(
    left: &RankedPriorityThread,
    right: &RankedPriorityThread,
) -> Ordering {
    left.rank
        .cmp(&right.rank)
        .then_with(|| right.last_prompt_at_ms.cmp(&left.last_prompt_at_ms))
        .then_with(|| left.scoped_key.cmp(&right.scoped_key))
}

/// Partitions `candidates` into canonical sections and sorts the Priority bucket identically to RN.
pub fn sort_and_bucket_priority_threads(
    candidates: &[PriorityThreadCandidate],
    now_ms: i64,
    holds: &BTreeMap<String, PriorityHoldState>,
) -> PriorityBucketResult {
    let mut result = PriorityBucketResult::default();

    for candidate in candidates {
        let key = candidate.scoped_key();
        let snoozed = is_thread_snoozed(candidate, now_ms);
        let settled = is_thread_settled(candidate);
        let base_rank = resolve_priority_rank(candidate, now_ms);
        let rank = if snoozed {
            None
        } else {
            hold_priority_rank(
                base_rank,
                candidate.settled_override,
                holds.get(&key).copied(),
            )
        };

        let section =
            resolve_thread_list_section(snoozed, settled, candidate.pinned, rank.is_some());
        match section {
            ThreadListSection::Priority => {
                let final_rank = rank.unwrap_or(ThreadPriorityRank::Unread);
                match final_rank {
                    ThreadPriorityRank::NeedsYou => result.counts.needs_you += 1,
                    ThreadPriorityRank::Working => result.counts.working += 1,
                    ThreadPriorityRank::Unread => result.counts.unread += 1,
                }
                result.priority.push(RankedPriorityThread {
                    scoped_key: key,
                    environment_id: candidate.environment_id.clone(),
                    thread_id: candidate.thread_id.clone(),
                    rank: final_rank,
                    last_prompt_at_ms: thread_last_prompt_at_ms(candidate),
                    pinned: candidate.pinned,
                });
            }
            ThreadListSection::Pinned => result.pinned.push(key),
            ThreadListSection::Active => result.active.push(key),
            ThreadListSection::Snoozed => result.snoozed.push(key),
            ThreadListSection::Settled => result.settled.push(key),
        }
    }

    result.priority.sort_by(compare_priority_entries);
    result
}

fn apply_launch_lift(
    own_rank: Option<ThreadPriorityRank>,
    lift: Option<LaunchLift>,
) -> Option<ThreadPriorityRank> {
    let lifted = lift.map(|l| match l {
        LaunchLift::Approval | LaunchLift::Input => ThreadPriorityRank::NeedsYou,
        LaunchLift::Working => ThreadPriorityRank::Working,
        LaunchLift::Unseen => ThreadPriorityRank::Unread,
    });
    match (own_rank, lifted) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base(id: &str) -> PriorityThreadCandidate {
        PriorityThreadCandidate {
            environment_id: "env-1".to_owned(),
            thread_id: id.to_owned(),
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
            ..Default::default()
        }
    }

    #[test]
    fn orders_priority_by_rank_then_last_prompt_ignoring_streamed_updated_at() {
        let mut approval = base("approval");
        approval.has_pending_approvals = true;
        approval.created_at_ms = 1_000;

        let mut working_old_prompt = base("working-old");
        working_old_prompt.runtime_status = Some(ThreadRuntimeStatus::Running);
        working_old_prompt.latest_user_authored_message_at_ms = Some(Some(2_000));
        // High streamed updated_at must NOT jump ahead of newer user prompt (`IMG_3525`).
        working_old_prompt.updated_at_ms = 999_999;

        let mut working_new_prompt = base("working-new");
        working_new_prompt.runtime_status = Some(ThreadRuntimeStatus::Running);
        working_new_prompt.latest_user_authored_message_at_ms = Some(Some(5_000));
        working_new_prompt.updated_at_ms = 5_000;

        let mut unread = base("unread");
        unread.latest_run_completed_at_ms = Some(8_000);
        unread.server_last_visited_at_ms = Some(Some(4_000));

        let result = sort_and_bucket_priority_threads(
            &[unread, working_old_prompt, approval, working_new_prompt],
            10_000,
            &BTreeMap::new(),
        );
        let ids: Vec<&str> = result
            .priority
            .iter()
            .map(|r| r.thread_id.as_str())
            .collect();
        assert_eq!(
            ids,
            vec!["approval", "working-new", "working-old", "unread"]
        );
        assert_eq!(
            result.counts,
            PriorityBucketCounts {
                needs_you: 1,
                working: 2,
                unread: 1
            }
        );
    }

    #[test]
    fn priority_holds_keep_read_rows_until_released_or_settled_changes() {
        let mut read = base("done");
        read.latest_run_completed_at_ms = Some(5_000);
        read.server_last_visited_at_ms = Some(Some(6_000));

        let key = read.scoped_key();
        let mut holds = BTreeMap::new();
        holds.insert(
            key.clone(),
            PriorityHoldState {
                held_settled_override: SettledOverride::None,
                released: false,
            },
        );

        // Held while settled_override matches.
        let held = sort_and_bucket_priority_threads(&[read.clone()], 10_000, &holds);
        assert_eq!(held.priority.len(), 1);
        assert_eq!(held.priority[0].rank, ThreadPriorityRank::Unread);

        // Clear read releases the hold.
        holds.get_mut(&key).unwrap().released = true;
        let released = sort_and_bucket_priority_threads(&[read.clone()], 10_000, &holds);
        assert!(released.priority.is_empty());
        assert_eq!(released.active, vec![key.clone()]);

        // Settling ends an unreleased hold.
        holds.get_mut(&key).unwrap().released = false;
        let mut settled = read;
        settled.settled_override = SettledOverride::Settled;
        let after_settle = sort_and_bucket_priority_threads(&[settled], 10_000, &holds);
        assert!(after_settle.priority.is_empty());
        assert_eq!(after_settle.settled, vec![key]);
    }

    #[test]
    fn snooze_wins_over_priority_and_remote_delegated_child_only_ranks_for_attention() {
        let mut snoozed_running = base("snoozed");
        snoozed_running.runtime_status = Some(ThreadRuntimeStatus::Running);
        snoozed_running.snoozed_until_ms = Some(20_000);

        let mut remote_working = base("remote-work");
        remote_working.is_remote_delegated_child = true;
        remote_working.runtime_status = Some(ThreadRuntimeStatus::Running);

        let mut remote_asking = base("remote-ask");
        remote_asking.is_remote_delegated_child = true;
        remote_asking.has_pending_user_input = true;

        let result = sort_and_bucket_priority_threads(
            &[snoozed_running, remote_working, remote_asking],
            10_000,
            &BTreeMap::new(),
        );
        assert_eq!(result.snoozed, vec!["env-1:snoozed"]);
        assert_eq!(result.active, vec!["env-1:remote-work"]);
        assert_eq!(result.priority.len(), 1);
        assert_eq!(result.priority[0].thread_id, "remote-ask");
        assert_eq!(result.priority[0].rank, ThreadPriorityRank::NeedsYou);
    }

    #[test]
    fn launch_lift_promotes_launcher_and_section_precedence_matches_rn() {
        let mut launcher = base("launcher");
        launcher.launch_lift = Some(LaunchLift::Working);
        assert_eq!(
            resolve_priority_rank(&launcher, 10_000),
            Some(ThreadPriorityRank::Working)
        );

        assert_eq!(
            resolve_thread_list_section(true, true, true, true),
            ThreadListSection::Snoozed
        );
        assert_eq!(
            resolve_thread_list_section(false, true, true, true),
            ThreadListSection::Priority
        );
        assert_eq!(
            resolve_thread_list_section(false, true, true, false),
            ThreadListSection::Settled
        );
        assert_eq!(
            resolve_thread_list_section(false, false, true, false),
            ThreadListSection::Pinned
        );
        assert_eq!(
            resolve_thread_list_section(false, false, false, false),
            ThreadListSection::Active
        );
    }

    #[test]
    fn preserves_three_state_double_option_over_json_and_gates_woke_on_server_visited() {
        let omitted: PriorityThreadCandidate = serde_json::from_str(
            r#"{"environmentId":"e","threadId":"t","createdAtMs":100,"updatedAtMs":100,"latestUserMessageAtMs":500,"hasPendingApprovals":false,"hasPendingUserInput":false,"pendingGuestMessageCount":0,"runtimeIsUsageLimit":false,"blockedOnThreadWait":false,"latestRunStartHeld":false,"latestRunInterruptedOrCancelled":false,"settledOverride":"none","hasQueuedMessages":false,"pinned":false,"isRemoteDelegatedChild":false,"hasChildAttention":false}"#,
        )
        .unwrap();
        assert_eq!(omitted.latest_user_authored_message_at_ms, None);
        assert_eq!(omitted.server_last_visited_at_ms, None);
        // Omitted authored falls back to latestUserMessageAtMs.
        assert_eq!(thread_last_prompt_at_ms(&omitted), 500);

        let explicit_null: PriorityThreadCandidate = serde_json::from_str(
            r#"{"environmentId":"e","threadId":"t","createdAtMs":100,"updatedAtMs":100,"latestUserMessageAtMs":500,"latestUserAuthoredMessageAtMs":null,"notificationCompletedAtMs":null,"serverLastVisitedAtMs":null,"localLastVisitedAtMs":50,"wokeAtMs":200,"hasPendingApprovals":false,"hasPendingUserInput":false,"pendingGuestMessageCount":0,"runtimeIsUsageLimit":false,"blockedOnThreadWait":false,"latestRunStartHeld":false,"latestRunInterruptedOrCancelled":false,"settledOverride":"none","hasQueuedMessages":false,"pinned":false,"isRemoteDelegatedChild":false,"hasChildAttention":false}"#,
        )
        .unwrap();
        assert_eq!(explicit_null.latest_user_authored_message_at_ms, Some(None));
        assert_eq!(explicit_null.notification_completed_at_ms, Some(None));
        assert_eq!(explicit_null.server_last_visited_at_ms, Some(None));
        // Explicit null authored does NOT fall back to latestUserMessageAtMs; uses createdAtMs.
        assert_eq!(thread_last_prompt_at_ms(&explicit_null), 100);
        // Server provides `serverLastVisitedAtMs: null`, so woke row qualifies as Unread.
        assert_eq!(
            resolve_priority_rank(&explicit_null, 1_000),
            Some(ThreadPriorityRank::Unread)
        );

        // Older server omitting `serverLastVisitedAtMs` must NOT pin woke row in Priority.
        let mut legacy = base("legacy-woke");
        legacy.woke_at_ms = Some(200);
        legacy.server_last_visited_at_ms = None;
        assert_eq!(resolve_priority_rank(&legacy, 1_000), None);

        // Serialize -> deserialize round-trip preserves `None` (omitted) vs `Some(None)` (`null`).
        let legacy_json = serde_json::to_string(&legacy).unwrap();
        assert!(!legacy_json.contains("serverLastVisitedAtMs"));
        let round_tripped_legacy: PriorityThreadCandidate =
            serde_json::from_str(&legacy_json).unwrap();
        assert_eq!(round_tripped_legacy.server_last_visited_at_ms, None);

        let null_json = serde_json::to_string(&explicit_null).unwrap();
        assert!(null_json.contains("\"serverLastVisitedAtMs\":null"));
        let round_tripped_null: PriorityThreadCandidate = serde_json::from_str(&null_json).unwrap();
        assert_eq!(round_tripped_null.server_last_visited_at_ms, Some(None));
    }
}
