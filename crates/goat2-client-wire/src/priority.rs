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

/// Kind of the open request a card carries (`needsYou.kind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThreadRequestKind {
    Approval,
    Question,
    Decision,
    Resend,
    Handoff,
    Secret,
    Signin,
    UsageLimit,
}

/// What a row is to the thread that started it. A side chat is neither kind of child.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThreadChildKind {
    #[default]
    #[serde(alias = "root", alias = "side_chat")]
    None,
    Subagent,
    #[serde(alias = "launched_subthread")]
    Subthread,
}

/// One entry of `pendingBackgroundTasks`. `kind` stays open: an unknown kind never holds a row.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PendingBackgroundTask {
    pub kind: String,
    pub awaited: bool,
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
#[serde(default, rename_all = "camelCase")]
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
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_double_option"
    )]
    pub notification_completed_at_ms: Option<Option<i64>>,
    pub marked_unread_completion_at_ms: Option<i64>,
    /// `None` = older server omits field (use local watermark); `Some(opt)` = authoritative server value (or `null`).
    #[serde(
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
    pub request_kind: Option<ThreadRequestKind>,
    /// Status of the run in progress. It wins over `runtime_status`, as in RN `shellRuntime`.
    pub activity_run_status: Option<ThreadRuntimeStatus>,
    pub has_active_run: bool,
    /// The active run waits on its model (`providerWait`, unless `exhausted`).
    pub provider_waiting: bool,
    /// The host holds this run's start behind another native turn (`startHold`).
    pub start_hold: bool,
    pub pending_background_tasks: Vec<PendingBackgroundTask>,
    /// The host stopped writing this thread: nothing on it is live or answerable.
    pub fenced: bool,
    pub archived: bool,
    pub snoozed_at_ms: Option<i64>,
    pub needs_you_at_ms: Option<i64>,
    /// More than one ask is open. `needs_you_at_ms` is the oldest, so the newest one's time is unknown.
    pub has_other_open_requests: bool,
    pub child_kind: ThreadChildKind,
}

/// Everything a thread row shows about its state, from one projection for iOS and Android.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadCardStatus {
    pub status: ThreadListStatus,
    /// Run status after `activityRunStatus`, the active run and background work are applied.
    pub runtime_status: Option<ThreadRuntimeStatus>,
    /// The person has to act, on this thread or on one of its children.
    pub needs_attention: bool,
    /// Background work the agent waits on keeps the thread open after its own run ended.
    pub waiting_on_background: bool,
    pub unread: bool,
    pub woke: bool,
    pub snoozed: bool,
    pub settled: bool,
    pub archived: bool,
    pub child_kind: ThreadChildKind,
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
    #[serde(default)]
    pub child_kind: ThreadChildKind,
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
    /// Archived rows belong to no list section and are never counted.
    #[serde(default)]
    pub archived: Vec<String>,
    pub counts: PriorityBucketCounts,
}

/// A run is preparing, queued, starting or executing (a `Waiting` run already ended its turn).
fn is_executing(status: Option<ThreadRuntimeStatus>) -> bool {
    use ThreadRuntimeStatus::{Preparing, Queued, Running, Starting};
    matches!(status, Some(Preparing | Queued | Starting | Running))
}

/// Port of `backgroundWorkHoldsCompletion` (`orchestrationV2PendingBackgroundWork.ts`): commands and
/// monitors are often a dev server, so they hold a thread only when the agent awaits them.
pub fn background_work_holds_completion(tasks: &[PendingBackgroundTask]) -> bool {
    tasks
        .iter()
        .any(|task| task.awaited || matches!(task.kind.as_str(), "subagent" | "background_task"))
}

/// Port of RN `shellRuntime` (`models.ts`): the run in progress wins, then an active run the status
/// has not caught up with, then background work, which parks a finished run at `Idle`.
fn effective_runtime_status(candidate: &PriorityThreadCandidate) -> Option<ThreadRuntimeStatus> {
    if candidate.fenced {
        return None;
    }
    let reported = candidate.activity_run_status.or(candidate.runtime_status);
    if is_executing(reported) {
        return reported;
    }
    if candidate.has_active_run && reported != Some(ThreadRuntimeStatus::Waiting) {
        return Some(ThreadRuntimeStatus::Running);
    }
    if reported != Some(ThreadRuntimeStatus::Failed)
        && background_work_holds_completion(&candidate.pending_background_tasks)
    {
        return Some(ThreadRuntimeStatus::Idle);
    }
    reported
}

/// Row status only; [`resolve_thread_card_status`] is the full projection.
pub fn resolve_thread_list_status(candidate: &PriorityThreadCandidate) -> ThreadListStatus {
    list_status(candidate, effective_runtime_status(candidate))
}

/// RN `resolveThreadListStatus` (`threadListPriority.ts:36-62`) plus the card's own request kinds.
fn list_status(
    candidate: &PriorityThreadCandidate,
    runtime: Option<ThreadRuntimeStatus>,
) -> ThreadListStatus {
    use ThreadRequestKind::{
        Approval, Decision, Handoff, Question, Resend, Secret, Signin, UsageLimit,
    };
    if candidate.fenced {
        return ThreadListStatus::Ready;
    }
    let request = candidate.request_kind;
    if candidate.has_pending_approvals
        || request == Some(Approval)
        || candidate.pending_subagent_request == Some(PendingSubagentRequest::Approval)
    {
        return ThreadListStatus::Approval;
    }
    if candidate.has_pending_user_input
        || matches!(request, Some(Question | Decision | Resend))
        || candidate.pending_subagent_request == Some(PendingSubagentRequest::UserInput)
    {
        return ThreadListStatus::Input;
    }
    if matches!(request, Some(Handoff | Secret | Signin))
        || candidate.pending_guest_message_count > 0
    {
        return ThreadListStatus::Request;
    }
    if request == Some(UsageLimit) {
        return ThreadListStatus::Limited;
    }
    // The host starts the run before its turn, so a held start reads `Running`; the hold is cleared
    // when the turn begins.
    let held = candidate.start_hold
        || match runtime {
            Some(ThreadRuntimeStatus::Running) => candidate.blocked_on_thread_wait,
            Some(ThreadRuntimeStatus::Starting) => candidate.latest_run_start_held,
            _ => false,
        };
    match runtime {
        Some(
            ThreadRuntimeStatus::Preparing
            | ThreadRuntimeStatus::Queued
            | ThreadRuntimeStatus::Starting
            | ThreadRuntimeStatus::Running
            | ThreadRuntimeStatus::Waiting,
        ) => {
            if held || candidate.provider_waiting {
                ThreadListStatus::Waiting
            } else {
                ThreadListStatus::Working
            }
        }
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

/// The one card-to-status projection behind every mobile thread row, and the only input
/// [`priority_rank_for_card_status`] ranks from.
pub fn resolve_thread_card_status(
    candidate: &PriorityThreadCandidate,
    now_ms: i64,
) -> ThreadCardStatus {
    let runtime_status = effective_runtime_status(candidate);
    let status = list_status(candidate, runtime_status);
    let own_request = match status {
        ThreadListStatus::Approval | ThreadListStatus::Input => true,
        // A guest message alone shows as a request but does not outrank running work.
        ThreadListStatus::Request => matches!(
            candidate.request_kind,
            Some(
                ThreadRequestKind::Handoff | ThreadRequestKind::Secret | ThreadRequestKind::Signin
            )
        ),
        _ => false,
    };
    let raised_hand = raised_hand_while_snoozed(candidate, status);
    // Port of RN `threadWokeAt`: an early wake keeps its own time after the snooze expires, so a row
    // the person already read does not resurface.
    let woke_at = match candidate.snoozed_until_ms {
        None => candidate.woke_at_ms,
        Some(_) if raised_hand => match status {
            ThreadListStatus::Failed | ThreadListStatus::Limited => {
                candidate.latest_run_completed_at_ms
            }
            _ => candidate.needs_you_at_ms,
        }
        .or(candidate.snoozed_at_ms),
        Some(until) => (until <= now_ms).then_some(until),
    };
    // Matches RN `resolveThreadListV2WokeAt`: older servers omitting `lastVisitedAt`
    // (`server_last_visited_at_ms == None`) cannot persist wake acknowledgements.
    let effective_woke = woke_at.filter(|_| {
        candidate.server_last_visited_at_ms.is_some()
            && candidate.settled_override != SettledOverride::Settled
    });
    ThreadCardStatus {
        status,
        runtime_status,
        needs_attention: own_request || (candidate.has_child_attention && !candidate.fenced),
        waiting_on_background: runtime_status == Some(ThreadRuntimeStatus::Idle)
            && background_work_holds_completion(&candidate.pending_background_tasks),
        unread: has_unseen_completion(candidate),
        woke: is_thread_woke(effective_woke, resolve_last_visited_at_ms(candidate)),
        snoozed: candidate
            .snoozed_until_ms
            .is_some_and(|until| until > now_ms)
            && !raised_hand,
        settled: is_thread_settled(candidate),
        archived: candidate.archived,
        child_kind: candidate.child_kind,
    }
}

/// The host's `is_snoozed` rule (`goat2-host-ports` `thread_rules.rs`, RN
/// `threadRaisedHandWhileSnoozed`): a request or a fresh failure ends a snooze early.
fn raised_hand_while_snoozed(
    candidate: &PriorityThreadCandidate,
    status: ThreadListStatus,
) -> bool {
    match status {
        ThreadListStatus::Approval | ThreadListStatus::Request => true,
        // Snoozing an open question means "ask me later". Every other request wakes the row, and so
        // does a question whose time is unknown.
        ThreadListStatus::Input => {
            let only_a_question = matches!(
                candidate.request_kind,
                None | Some(ThreadRequestKind::Question)
            ) && candidate.pending_subagent_request.is_none()
                && candidate.pending_guest_message_count == 0
                && !candidate.has_other_open_requests;
            match (candidate.snoozed_at_ms, candidate.needs_you_at_ms) {
                (Some(snoozed_at), Some(asked_at)) if only_a_question => asked_at > snoozed_at,
                _ => true,
            }
        }
        ThreadListStatus::Limited
            if candidate.request_kind == Some(ThreadRequestKind::UsageLimit) =>
        {
            false
        }
        // A failure with an unknown finish time does not wake.
        ThreadListStatus::Failed | ThreadListStatus::Limited => {
            candidate.snoozed_at_ms.is_none_or(|snoozed_at| {
                candidate
                    .latest_run_completed_at_ms
                    .is_some_and(|failed_at| failed_at > snoozed_at)
            })
        }
        _ => false,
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

/// Returns `true` while the thread is snoozed beyond `now_ms` and has not raised its hand.
pub fn is_thread_snoozed(candidate: &PriorityThreadCandidate, now_ms: i64) -> bool {
    resolve_thread_card_status(candidate, now_ms).snoozed
}

/// Returns `true` when the thread is effectively settled (queued messages keep it active).
pub fn is_thread_settled(candidate: &PriorityThreadCandidate) -> bool {
    candidate.settled_override == SettledOverride::Settled && !candidate.has_queued_messages
}

/// Port of RN `threadListV2PriorityRank` + `resolveThreadPriorityRank` + `liftedPriorityRank`.
pub fn resolve_priority_rank(
    candidate: &PriorityThreadCandidate,
    now_ms: i64,
) -> Option<ThreadPriorityRank> {
    priority_rank_for_card_status(candidate, &resolve_thread_card_status(candidate, now_ms))
}

/// Ranks a row from its already resolved [`ThreadCardStatus`], so rank and row never disagree.
pub fn priority_rank_for_card_status(
    candidate: &PriorityThreadCandidate,
    card: &ThreadCardStatus,
) -> Option<ThreadPriorityRank> {
    if card.archived || card.snoozed {
        return None;
    }
    let is_running = matches!(
        card.status,
        ThreadListStatus::Working | ThreadListStatus::Waiting
    );
    let own_rank = own_rank(
        card.needs_attention,
        candidate.is_remote_delegated_child,
        is_running,
        card.unread || card.woke,
    );
    apply_launch_lift(own_rank, candidate.launch_lift)
}

/// RN `resolveThreadPriorityRank`. A failed thread has a place only while it is unread.
pub(crate) fn own_rank(
    needs_person: bool,
    is_remote_task: bool,
    is_running: bool,
    is_unread: bool,
) -> Option<ThreadPriorityRank> {
    if needs_person {
        Some(ThreadPriorityRank::NeedsYou)
    } else if is_remote_task {
        // Remote delegated children take a Priority place only when asking the user.
        None
    } else if is_running {
        Some(ThreadPriorityRank::Working)
    } else {
        is_unread.then_some(ThreadPriorityRank::Unread)
    }
}

/// Section of one row, or `None` when it is archived.
pub fn section_for_card_status(
    candidate: &PriorityThreadCandidate,
    card: &ThreadCardStatus,
    rank: Option<ThreadPriorityRank>,
) -> Option<ThreadListSection> {
    (!card.archived).then(|| {
        resolve_thread_list_section(card.snoozed, card.settled, candidate.pinned, rank.is_some())
    })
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
        let card = resolve_thread_card_status(candidate, now_ms);
        let base_rank = priority_rank_for_card_status(candidate, &card);
        let rank = if card.snoozed || card.archived {
            None
        } else {
            hold_priority_rank(
                base_rank,
                candidate.settled_override,
                holds.get(&key).copied(),
            )
        };

        let Some(section) = section_for_card_status(candidate, &card, rank) else {
            result.archived.push(key);
            continue;
        };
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
                    child_kind: card.child_kind,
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

pub(crate) fn apply_launch_lift(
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

    /// Row fields | status | whether background work holds the row.
    const CARD_STATUS: &str = r#"
{} | ready | false
{"activityRunStatus":"preparing"} | working | false
{"runtimeStatus":"starting"} | working | false
{"runtimeStatus":"failed","activityRunStatus":"running"} | working | false
{"hasActiveRun":true} | working | false
{"runtimeStatus":"queued","startHold":true} | waiting | false
{"runtimeStatus":"running","startHold":true} | waiting | false
{"runtimeStatus":"completed","startHold":true} | ready | false
{"runtimeStatus":"running","providerWaiting":true} | waiting | false
{"providerWaiting":true} | ready | false
{"runtimeStatus":"failed"} | failed | false
{"runtimeStatus":"completed"} | ready | false
{"requestKind":"usage_limit"} | limited | false
{"requestKind":"signin"} | request | false
{"requestKind":"resend"} | input | false
{"runtimeStatus":"running","requestKind":"approval"} | approval | false
{"fenced":true,"hasActiveRun":true,"hasPendingApprovals":true} | ready | false
{"pendingBackgroundTasks":[{"kind":"subagent"}]} | waiting | true
{"pendingBackgroundTasks":[{"kind":"command"}]} | ready | false
{"runtimeStatus":"completed","pendingBackgroundTasks":[{"kind":"command","awaited":true}]} | waiting | true
{"runtimeStatus":"running","pendingBackgroundTasks":[{"kind":"subagent"}]} | working | false
{"runtimeStatus":"failed","pendingBackgroundTasks":[{"kind":"subagent"}]} | failed | false
"#;

    #[test]
    fn card_status_covers_run_background_and_request_precedence() {
        for line in CARD_STATUS.trim().lines() {
            let cells: Vec<&str> = line.split(" | ").collect();
            let row: PriorityThreadCandidate = serde_json::from_str(cells[0]).unwrap();
            let card = serde_json::to_value(resolve_thread_card_status(&row, 10_000)).unwrap();
            assert_eq!(card["status"], cells[1], "{line}");
            assert_eq!(card["waitingOnBackground"].to_string(), cells[2], "{line}");
        }
    }

    #[test]
    fn card_status_wakes_snoozed_rows_only_for_new_requests_or_failures() {
        let mut c = base("snoozed");
        c.snoozed_at_ms = Some(3_000);
        c.snoozed_until_ms = Some(20_000);
        c.request_kind = Some(ThreadRequestKind::Question);
        c.needs_you_at_ms = Some(2_000);
        assert!(resolve_thread_card_status(&c, 10_000).snoozed);
        assert!(!resolve_thread_card_status(&c, 20_000).snoozed);
        c.needs_you_at_ms = Some(4_000);
        assert!(!resolve_thread_card_status(&c, 10_000).snoozed);

        c.request_kind = None;
        c.runtime_status = Some(ThreadRuntimeStatus::Failed);
        c.latest_run_completed_at_ms = Some(2_000);
        assert!(resolve_thread_card_status(&c, 10_000).snoozed);
        c.latest_run_completed_at_ms = Some(4_000);
        assert!(!resolve_thread_card_status(&c, 10_000).snoozed);

        c.archived = true;
        assert_eq!(resolve_priority_rank(&c, 10_000), None);
    }
}
