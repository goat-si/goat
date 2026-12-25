//! Pure thread-action rules, promotion validation, soft-delete receipts, and timer state
//! (moved down from `goat2-host-core/src/thread_actions`, P16-1 C2.2b).

pub mod cleanup;
pub use cleanup::IdleDelete;
pub mod detach;
pub mod direct_organize;
pub mod display_parent;
pub mod move_project;
pub mod promote;
pub mod receipts_ops;
pub mod timers_state;
pub use receipts_ops::{
    drop_recovery_copies, finalize_delete_receipt, peek_restore_bot_id, peek_restore_bundle,
    persist_delete_snapshot, prune_and_read_delete_receipts_locked, purge_delete_receipt_locked,
    read_recovery_bundle, rollback_delete_receipt,
};

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

use goat2_contracts::{
    Fold, LogEvent, ProjectId, QueuedInput, RequestKind, SettledOverride, ThreadCard,
    ThreadChanged, ThreadCreated, ThreadId, ThreadStatus,
};
use serde::{Deserialize, Serialize};

use crate::api::{Reason, Refusal};
use crate::thread_rules as rules;
use crate::worktree::git::Git;
pub use rules::{CardTimes, format_ms, now_ms, parse_ms};

/// A thread action, named after its v1 command (orchestrationV2.ts:2955-2993).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OrganizeOp {
    /// `thread.settle`: optional `settledAt` (RFC 3339; default now) and v1's
    /// `expectedLatestRunId` (refused with `stale_run` when the thread ran again since).
    Settle {
        settled_at: Option<String>,
        expected_latest_run_id: Option<goat2_contracts::RunId>,
    },
    /// `thread.unsettle`.
    Unsettle,
    /// `thread.snooze`: wake time, RFC 3339, in the future.
    Snooze { snoozed_until: String },
    /// `thread.unsnooze`.
    Unsnooze,
    /// `thread.auto-settle.set`.
    SetAutoSettle { enabled: bool },
}

/// What the actor knows that the fold does not.
#[derive(Debug, Clone, Default)]
pub struct ActorFacts {
    /// A run is going, starting or waiting for its slot.
    pub running: bool,
    /// Inputs queued and not yet in a run.
    pub pending: Vec<QueuedInput>,
    /// Which queued inputs are engine continuations (automatic, like a child's result).
    pub automatic: Vec<goat2_contracts::InputId>,
    /// The thread's latest run (the active one, else the last started); filled only when an
    /// action asks for it (`Settle.expected_latest_run_id`).
    pub latest_run_id: Option<goat2_contracts::RunId>,
    /// Open requests the engine raised outside any run (its session requests).
    pub engine_requests: Vec<goat2_contracts::RequestId>,
}

/// What an admitted action does, in order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    pub cancel_requests: Vec<goat2_contracts::RequestId>,
    pub cancel_inputs: Vec<goat2_contracts::InputId>,
    pub change: Option<ThreadChanged>,
}

pub fn refuse(message: String) -> Refusal {
    Refusal::new(Reason::NotAllowed, message)
}

/// v1 Orchestrator.ts:12144-12148 wording.
pub fn changed_before_auto_settle(id: &ThreadId) -> Refusal {
    refuse(format!("Thread {id} changed before automatic settlement."))
}

/// Decide an action on the thread's current card and fold (v1 Orchestrator.ts:2702-3125 and
/// 12131-12177 for the thread-settlement commands).
pub fn decide(
    op: &OrganizeOp,
    card: &ThreadCard,
    fold: &Fold,
    facts: &ActorFacts,
    now_ms: i64,
) -> Result<Plan, Refusal> {
    let id = &card.id;
    // v1 :2709-2727 (thread.auto-settle runs as thread.settle, so it is refused the same way).
    if card.archived_at.is_some() {
        return Err(refuse(format!("Thread {id} is archived.")));
    }
    let now = format_ms(now_ms);
    let mut change = ThreadChanged::default();
    let mut plan = Plan::default();
    match op {
        OrganizeOp::Settle {
            settled_at,
            expected_latest_run_id,
        } => {
            // v1 settlementAdmission `stale` (goat/ThreadSettlementAdmission.ts:9-12, 27) and its
            // refusal (Orchestrator.ts:2801-2806). v1 queues every message as a run of its own, so
            // any queued message (a child's result or a continuation too) is a run newer than the
            // one the client saw: with an expected run, a queued input is stale, never dropped.
            if let Some(expected) = expected_latest_run_id
                && (facts.latest_run_id.as_ref() != Some(expected) || !facts.pending.is_empty())
            {
                return Err(Refusal::new(
                    Reason::StaleRun,
                    "The thread received another run before settlement.",
                ));
            }
            settle(
                card,
                fold,
                facts,
                settled_at.as_deref(),
                &now,
                &mut plan,
                &mut change,
            )?
        }
        OrganizeOp::Unsettle => {
            // v1 :3088-3097.
            let already_active = card.settled_override == Some(SettledOverride::Active);
            if !already_active {
                change.settled_override = Some(Some(SettledOverride::Active));
                change.unsettled_at = Some(Some(now.clone()));
            }
            if card.settled_at.is_some() {
                change.settled_at = Some(None);
            }
        }
        OrganizeOp::Snooze { snoozed_until } => {
            // v1 :2984-3031.
            let until = parse_ms(snoozed_until)
                .filter(|until| *until > now_ms)
                .ok_or_else(|| {
                    refuse(format!(
                        "Thread {id} snooze wake time {snoozed_until} is not in the future."
                    ))
                })?;
            if fold
                .open_requests
                .iter()
                .any(|r| !matches!(r.kind, RequestKind::Question | RequestKind::UsageLimit))
            {
                return Err(refuse(format!(
                    "Thread {id} has a pending approval and cannot be snoozed."
                )));
            }
            if facts
                .pending
                .iter()
                .any(|q| !rules::is_automatic(q, &facts.automatic))
            {
                return Err(refuse(format!(
                    "Thread {id} has a queued run and cannot be snoozed."
                )));
            }
            // v1 :3098-3107: re-snoozing acknowledges the latest wake even at the same time.
            change.snoozed_until = Some(Some(format_ms(until)));
            change.snoozed_at = Some(Some(now.clone()));
        }
        OrganizeOp::Unsnooze => {
            // v1 :3108-3117: an awake thread changes nothing; a snoozed one wakes now.
            if card.snoozed_until.is_some() {
                change.snoozed_until = Some(None);
                change.last_snooze_wake_at = Some(Some(now.clone()));
            }
            if card.snoozed_at.is_some() {
                change.snoozed_at = Some(None);
            }
        }
        OrganizeOp::SetAutoSettle { enabled } => {
            // v1 :3118-3125.
            match (enabled, card.auto_settle_disabled_at.is_some()) {
                (true, true) => change.auto_settle_disabled_at = Some(None),
                (false, false) => change.auto_settle_disabled_at = Some(Some(now.clone())),
                _ => {}
            }
        }
    }
    if change != ThreadChanged::default() {
        plan.change = Some(change);
    }
    Ok(plan)
}

/// v1 thread.settle admission (:2781-2841) and transition (:3063-3087).
fn settle(
    card: &ThreadCard,
    fold: &Fold,
    facts: &ActorFacts,
    settled_at: Option<&str>,
    now: &str,
    plan: &mut Plan,
    change: &mut ThreadChanged,
) -> Result<(), Refusal> {
    let settled_at = match settled_at {
        Some(value) => Some(parse_ms(value).map(format_ms).ok_or_else(|| {
            Refusal::new(
                Reason::InvalidRequest,
                format!("settledAt {value} is not an RFC 3339 time"),
            )
        })?),
        None => None,
    };
    let admission = rules::settlement_admission(
        &fold.open_requests,
        facts.running,
        &facts.pending,
        &facts.automatic,
        &facts.engine_requests,
    );
    if let Some(blocker) = admission.blocker {
        return Err(refuse(format!("Thread {} {blocker}", card.id)));
    }
    plan.cancel_requests = admission.cancel_requests;
    plan.cancel_inputs = admission.cancel_inputs;
    let was_pinned = card.pinned_at.is_some();
    let already_settled = card.settled_override == Some(SettledOverride::Settled)
        && card.settled_at.is_some()
        && !was_pinned;
    if card.settled_override != Some(SettledOverride::Settled) {
        change.settled_override = Some(Some(SettledOverride::Settled));
    }
    if !already_settled {
        let at = settled_at.unwrap_or_else(|| now.to_owned());
        if card.settled_at.as_deref() != Some(at.as_str()) {
            change.settled_at = Some(Some(at));
        }
    }
    // A settled thread leaves Pinned and its snooze ends.
    if card.unsettled_at.is_some() {
        change.unsettled_at = Some(None);
    }
    if was_pinned {
        change.pinned_at = Some(None);
    }
    if card.pin_order_key.is_some() {
        change.pin_order_key = Some(None);
    }
    if card.snoozed_until.is_some() {
        change.snoozed_until = Some(None);
    }
    if card.snoozed_at.is_some() {
        change.snoozed_at = Some(None);
    }
    Ok(())
}

/// v1 `thread.auto-settle` (Orchestrator.ts:12131-12177), the sweep's settle: the change that
/// settles `card` at `settled_at`, decided on the index card alone. Refused when the card is not
/// the one the sweep read (`snapshot` = its epoch and `appliedSeq`, exact where v1's
/// `updatedAt` vs `snapshotAt` could tie, and never matching a thread made again under the same
/// id), when a person set the override (v1 :12140-12149), or when the card is no longer a
/// candidate (archived, pinned, auto-settle off, a request open, a run going or queued, children
/// running, snoozed, a bot's thread: [rules::is_auto_settlement_candidate]). A candidate has
/// nothing to withdraw, so the change is v1's settle transition and nothing else; the caller
/// commits it with a write conditional on `snapshot` (no actor, no fold, no other write first).
pub fn decide_auto_settle_with_watches(
    card: &ThreadCard,
    snapshot: &goat2_contracts::ThreadCursor,
    settled_at: i64,
    now_ms: i64,
    has_active_watch: bool,
) -> Result<ThreadChanged, Refusal> {
    let id = &card.id;
    if card.archived_at.is_some() {
        return Err(refuse(format!("Thread {id} is archived.")));
    }
    if card.settled_override.is_some() || crate::store::card_cursor(card) != *snapshot {
        return Err(changed_before_auto_settle(id));
    }
    if !rules::is_auto_settlement_candidate_with_watches(
        card,
        &CardTimes::of(card),
        now_ms,
        has_active_watch,
    ) {
        return Err(refuse(format!(
            "Thread {id} is not a candidate for automatic settlement."
        )));
    }
    let mut plan = Plan::default();
    let mut change = ThreadChanged::default();
    settle(
        card,
        &Fold::default(),
        &ActorFacts::default(),
        Some(&format_ms(settled_at)),
        &format_ms(now_ms),
        &mut plan,
        &mut change,
    )?;
    debug_assert!(plan.cancel_requests.is_empty() && plan.cancel_inputs.is_empty());
    Ok(change)
}

#[cfg(any(test, feature = "test-support"))]
pub fn decide_auto_settle(
    card: &ThreadCard,
    snapshot: &goat2_contracts::ThreadCursor,
    settled_at: i64,
    now_ms: i64,
) -> Result<ThreadChanged, Refusal> {
    let has_watch = card
        .pull_requests
        .as_deref()
        .is_some_and(|prs| prs.iter().any(|pr| pr.watching));
    decide_auto_settle_with_watches(card, snapshot, settled_at, now_ms, has_watch)
}

/// v1 `dispatchMessage` (Orchestrator.ts:5211-5258): a message the thread accepts takes it out of
/// Done and, unless it is an automatic wake, out of its snooze. Any explicit settle choice is
/// cleared (`settledOverride` and `settledAt` to null; `unsettledAt` stamped now, or kept when
/// the override was `active`), so the thread is again an auto-settle candidate once it is quiet.
/// `automatic`: v1's `notification` or `delegatedCompletion` wakes, in GOAT 2 a child's result
/// or an engine continuation; those leave a snooze in place (v1 :5235-5238). Written in the same
/// batch as the `input.accepted` line.
pub fn on_input_accepted(card: &ThreadCard, automatic: bool, now_ms: i64) -> Option<ThreadChanged> {
    let mut change = ThreadChanged::default();
    if let Some(over) = &card.settled_override {
        change.settled_override = Some(None);
        if card.settled_at.is_some() {
            change.settled_at = Some(None);
        }
        if *over != SettledOverride::Active {
            change.unsettled_at = Some(Some(format_ms(now_ms)));
        }
    }
    if !automatic && card.snoozed_until.is_some() {
        change.snoozed_until = Some(None);
        if card.snoozed_at.is_some() {
            change.snoozed_at = Some(None);
        }
    }
    (change != ThreadChanged::default()).then_some(change)
}

/// v1 `thread.pin` (Orchestrator.ts:3126-3140, goat/PinSettlement.ts): pinning keeps an existing
/// pin's time and key, brings a settled thread back (`settledOverride` active, `settledAt` null,
/// `unsettledAt` now) and ends a snooze. `None` when nothing changes (already pinned, not
/// settled, not snoozed). A snoozed thread also gets `lastSnoozeWakeAt` now (v1 :3138).
pub fn pin_change(
    card: &ThreadCard,
    order_key: Option<String>,
    now_ms: i64,
) -> Option<ThreadChanged> {
    let mut change = ThreadChanged::default();
    if card.pinned_at.is_none() {
        change.pinned_at = Some(Some(format_ms(now_ms)));
        if let Some(key) = order_key {
            change.pin_order_key = Some(Some(key));
        }
    }
    if card.settled_override == Some(SettledOverride::Settled) {
        change.settled_override = Some(Some(SettledOverride::Active));
        if card.settled_at.is_some() {
            change.settled_at = Some(None);
        }
        change.unsettled_at = Some(Some(format_ms(now_ms)));
    }
    if card.snoozed_until.is_some() {
        change.snoozed_until = Some(None);
        // v1 :3138: pinning a snoozed thread wakes it now.
        change.last_snooze_wake_at = Some(Some(format_ms(now_ms)));
    }
    if card.snoozed_at.is_some() {
        change.snoozed_at = Some(None);
    }
    (change != ThreadChanged::default()).then_some(change)
}

/// Whether the sidebar shows the thread as snoozed now.
pub fn effective_snoozed(card: &ThreadCard, now_ms: i64) -> bool {
    rules::is_snoozed(card, &CardTimes::of(card), now_ms)
}

/// Strategy used when promoting a thread's worktree branch into its target branch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromoteMode {
    #[default]
    FastForward,
    MergeNoFf,
    Squash,
}

/// Request parameters for promoting a thread's worktree branch.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromoteRequest {
    pub target_branch: Option<String>,
    #[serde(default)]
    pub mode: PromoteMode,
    pub commit_message: Option<String>,
}

/// Result of a successful `thread.promote` operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromoteOutcome {
    pub thread_id: ThreadId,
    pub source_branch: String,
    pub target_branch: String,
    pub previous_target_oid: String,
    pub promoted_oid: String,
    pub mode: PromoteMode,
}

/// Validated branch and workspace plan produced before running git commands for promotion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromotePlan {
    pub workspace_root: PathBuf,
    pub worktree_path: PathBuf,
    pub source_branch: String,
    pub requested_target_branch: Option<String>,
    pub fallback_base_ref: Option<String>,
}

pub fn validate_branch_name(label: &str, name: &str) -> Result<String, Refusal> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(Refusal::new(
            Reason::InvalidRequest,
            format!("{label} branch name cannot be empty."),
        ));
    }
    if trimmed.starts_with('-')
        || trimmed.starts_with('/')
        || trimmed.ends_with('/')
        || trimmed.ends_with('.')
        || trimmed.ends_with(".lock")
        || trimmed.contains("..")
        || trimmed.contains("//")
        || trimmed.contains("@{")
        || trimmed
            .chars()
            .any(|c| (c as u32) <= 0x20 || c == '\x7f' || "~^:?*[]\\".contains(c))
    {
        return Err(Refusal::new(
            Reason::InvalidRequest,
            format!("{label} branch name \"{trimmed}\" is invalid."),
        ));
    }
    Ok(trimmed.to_owned())
}

/// Pure validation of a thread card before promoting its worktree branch.
pub fn validate_promote_card(
    card: &ThreadCard,
    running: bool,
    req: &PromoteRequest,
) -> Result<PromotePlan, Refusal> {
    let id = &card.id;
    if card.archived_at.is_some() {
        return Err(refuse(format!("Thread {id} is archived.")));
    }
    if running || card.status == ThreadStatus::Running {
        return Err(refuse(format!(
            "Thread {id} is still running. Stop it before promoting."
        )));
    }
    let Some(workspace) = &card.workspace else {
        return Err(refuse(format!("Thread {id} has no worktree to promote.")));
    };
    let Some(worktree_path) = workspace
        .worktree_path
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
    else {
        return Err(refuse(format!("Thread {id} has no worktree to promote.")));
    };
    let Some(raw_source) = workspace
        .branch
        .as_deref()
        .map(str::trim)
        .filter(|b| !b.is_empty())
    else {
        return Err(refuse(format!("Thread {id} has no branch to promote.")));
    };
    let source_branch = validate_branch_name("Source", raw_source)?;
    let requested_target_branch = match req.target_branch.as_deref() {
        Some(target) => {
            let clean = validate_branch_name("Target", target)?;
            if clean == source_branch {
                return Err(Refusal::new(
                    Reason::InvalidRequest,
                    format!("Source and target branch cannot both be \"{source_branch}\"."),
                ));
            }
            Some(clean)
        }
        None => None,
    };
    Ok(PromotePlan {
        workspace_root: PathBuf::from(&workspace.root),
        worktree_path: PathBuf::from(worktree_path),
        source_branch,
        requested_target_branch,
        fallback_base_ref: workspace.base_ref.clone(),
    })
}

pub async fn ensure_clean_checkout(git: &Git, path: &Path, label: &str) -> Result<(), Refusal> {
    if !path.is_dir() {
        return Err(refuse(format!(
            "{label} directory {} does not exist.",
            path.display()
        )));
    }
    let git_dir = git
        .stdout(
            "thread.promote",
            path,
            &["rev-parse", "--path-format=absolute", "--git-dir"],
        )
        .await
        .map_err(|err| {
            refuse(format!(
                "{label} is not a valid git checkout: {}",
                err.detail
            ))
        })?;
    let git_dir = PathBuf::from(git_dir.trim());
    for sentinel in [
        "MERGE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "BISECT_LOG",
        "rebase-merge",
        "rebase-apply",
    ] {
        if git_dir.join(sentinel).exists() {
            return Err(refuse(format!(
                "{label} has an in-progress git operation ({sentinel}). Finish or abort it before promoting."
            )));
        }
    }
    let status = git
        .stdout(
            "thread.promote",
            path,
            &[
                "-c",
                "status.showUntrackedFiles=normal",
                "status",
                "--porcelain",
            ],
        )
        .await
        .map_err(|err| {
            refuse(format!(
                "Could not inspect {label} working tree: {}",
                err.detail
            ))
        })?;
    if !status.trim().is_empty() {
        return Err(refuse(format!(
            "{label} has uncommitted changes. Commit or clean them before promoting."
        )));
    }
    Ok(())
}

/// Number of days soft-deleted thread recovery receipts and snapshots are retained.
pub const THREAD_DELETE_RECEIPT_RETENTION_DAYS: i64 = 7;
/// File name storing soft-delete recovery receipts under `<data_dir>`.
pub const THREAD_DELETE_RECEIPTS_FILE: &str = "thread-delete-receipts.json";
pub const THREAD_DELETE_RECEIPTS_VERSION: u32 = 1;
pub const DELETED_THREADS_DIR: &str = "deleted-threads";
pub const RESTORE_BUNDLE_FILE: &str = "restore-bundle.json";
pub const RESTORE_BUNDLE_VERSION: u32 = 1;

pub static RECEIPTS_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));

static ACTIVE_RECEIPT_OPS: LazyLock<Mutex<HashSet<String>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));

pub type DeletePauseBarriers = (Arc<tokio::sync::Barrier>, Arc<tokio::sync::Barrier>);

pub static DELETE_AFTER_RECEIPT_PAUSE: LazyLock<Mutex<HashMap<ThreadId, DeletePauseBarriers>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Test hook: pauses `delete_thread_with_receipt` for `thread_id` immediately after committing
/// the `delete_in_progress = true` receipt and releasing `RECEIPTS_LOCK`, before removing the
/// live thread from the store.
#[doc(hidden)]
pub fn set_delete_after_receipt_pause(thread_id: ThreadId, pause: Option<DeletePauseBarriers>) {
    let mut map = DELETE_AFTER_RECEIPT_PAUSE
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    match pause {
        Some(barriers) => {
            map.insert(thread_id, barriers);
        }
        None => {
            map.remove(&thread_id);
        }
    }
}

pub struct ActiveReceiptGuard(String);

impl ActiveReceiptGuard {
    pub fn enter(receipt_id: String) -> Self {
        ACTIVE_RECEIPT_OPS
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(receipt_id.clone());
        Self(receipt_id)
    }
}

impl Drop for ActiveReceiptGuard {
    fn drop(&mut self) {
        ACTIVE_RECEIPT_OPS
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&self.0);
    }
}

pub fn is_receipt_op_active(receipt_id: &str) -> bool {
    ACTIVE_RECEIPT_OPS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .contains(receipt_id)
}

static PROMOTE_LOCKS: LazyLock<Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub fn promote_lock_for(workspace_root: &Path) -> Arc<tokio::sync::Mutex<()>> {
    let key =
        std::fs::canonicalize(workspace_root).unwrap_or_else(|_| workspace_root.to_path_buf());
    let mut map = PROMOTE_LOCKS.lock().unwrap_or_else(|p| p.into_inner());
    map.entry(key)
        .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
        .clone()
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// Durable 7-day soft-delete recovery receipt recorded when a thread is deleted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadDeleteReceipt {
    pub receipt_id: String,
    pub thread_id: ThreadId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<ProjectId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_root: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    pub deleted_at: String,
    pub expires_at: String,
    pub snapshot_dir: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restored_at: Option<String>,
    /// Durable delete-intent flag set when the receipt is committed BEFORE removing the live
    /// thread from the store, and cleared once the live thread is removed. Allows startup and
    /// reconciliation to roll back an interrupted delete whose thread is still live.
    #[serde(default, skip_serializing_if = "is_false")]
    pub delete_in_progress: bool,
    /// Durable restore-intent flag set before publishing the restored thread into the store and
    /// cleared once `restored_at` is persisted (or rolled back on failure).
    #[serde(default, skip_serializing_if = "is_false")]
    pub restore_in_progress: bool,
    /// Set once a restored receipt's on-disk snapshot directory has been confirmed removed.
    #[serde(default, skip_serializing_if = "is_false")]
    pub snapshot_purged: bool,
}

impl ThreadDeleteReceipt {
    /// Converts an internal host receipt into the wire contract summary, omitting host-local paths.
    pub fn to_wire(&self) -> goat2_contracts::ThreadDeleteReceipt {
        goat2_contracts::ThreadDeleteReceipt {
            receipt_id: self.receipt_id.clone(),
            thread_id: self.thread_id.clone(),
            title: self.title.clone(),
            project_id: self.project_id.clone(),
            branch: self.branch.clone(),
            deleted_at: self.deleted_at.clone(),
            expires_at: self.expires_at.clone(),
            restored_at: self.restored_at.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeleteReceiptsFile {
    version: u32,
    receipts: Vec<ThreadDeleteReceipt>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadRestoreBundle {
    pub version: u32,
    pub card: ThreadCard,
    pub events: Vec<LogEvent>,
    /// True iff this thread was listed in its bot's `BotProfile.chat_tabs` when soft-deleted.
    /// Distinguishes genuine bot chat tabs from external channel conversations, unlinked channel
    /// threads, child/side-chat threads, and a bot's primary session thread.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub was_bot_chat_tab: bool,
}

/// Whether `bundle` represents a bot chat tab (and not a channel, unlinked, child, side-chat,
/// or session thread) that must be validated against `BOT_CHAT_TABS_MAX` and re-attached to
/// `BotProfile.chat_tabs` upon restore.
pub fn is_bot_chat_tab_bundle(bundle: &ThreadRestoreBundle) -> bool {
    bundle.was_bot_chat_tab
        && bundle.card.kind == goat2_contracts::ThreadKind::Bot
        && bundle.card.parent.is_none()
        && bundle.card.side_chat_of.is_none()
        && !goat2_contracts::is_external_channel_thread_id(bundle.card.id.as_str())
        && !goat2_contracts::is_unlinked_external_channel_thread_id(bundle.card.id.as_str())
}

/// Reads a receipt's contained restore bundle and returns the owning `BotId` iff it represents
/// a genuine bot chat tab ([is_bot_chat_tab_bundle]).
pub fn bundle_restored_bot_tab(
    data_dir: &Path,
    snapshot_dir: &str,
) -> Option<goat2_contracts::BotId> {
    let dir = validate_snapshot_dir(data_dir, snapshot_dir).ok()?;
    let bundle_path = dir.join(RESTORE_BUNDLE_FILE);
    let real_bundle = std::fs::canonicalize(&bundle_path).ok()?;
    if !real_bundle.starts_with(&dir) {
        return None;
    }
    let bytes = std::fs::read(&real_bundle).ok()?;
    let bundle: ThreadRestoreBundle = serde_json::from_slice(&bytes).ok()?;
    is_bot_chat_tab_bundle(&bundle)
        .then_some(bundle.card.bot_id)
        .flatten()
}

/// Reads persisted soft-delete recovery receipts from `<data_dir>/thread-delete-receipts.json`.
pub fn read_delete_receipts(data_dir: &Path) -> std::io::Result<Vec<ThreadDeleteReceipt>> {
    let path = data_dir.join(THREAD_DELETE_RECEIPTS_FILE);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err),
    };
    let parsed: DeleteReceiptsFile = serde_json::from_slice(&bytes)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    if parsed.version != THREAD_DELETE_RECEIPTS_VERSION {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("unsupported delete receipts version {}", parsed.version),
        ));
    }
    Ok(parsed.receipts)
}

/// Atomically writes `<data_dir>/thread-delete-receipts.json` via write-and-rename.
pub fn write_delete_receipts(
    data_dir: &Path,
    receipts: &[ThreadDeleteReceipt],
) -> std::io::Result<()> {
    std::fs::create_dir_all(data_dir)?;
    let path = data_dir.join(THREAD_DELETE_RECEIPTS_FILE);
    let tmp = data_dir.join(format!(
        ".{THREAD_DELETE_RECEIPTS_FILE}.tmp-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    let payload = DeleteReceiptsFile {
        version: THREAD_DELETE_RECEIPTS_VERSION,
        receipts: receipts.to_vec(),
    };
    let mut bytes = serde_json::to_vec_pretty(&payload)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    bytes.push(b'\n');
    let result = (|| -> std::io::Result<()> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, &path)?;
        #[cfg(unix)]
        std::fs::File::open(data_dir)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

pub fn is_receipt_expired(receipt: &ThreadDeleteReceipt, now_ms: i64) -> bool {
    parse_ms(&receipt.expires_at).is_none_or(|exp| now_ms > exp)
}

/// Enforces strict path containment: `snapshot_dir` must be an absolute path with no `..`
/// components that canonicalizes strictly inside `<data_dir>/deleted-threads/`.
pub fn validate_snapshot_dir(data_dir: &Path, snapshot_dir: &str) -> Result<PathBuf, String> {
    if snapshot_dir.trim().is_empty() {
        return Err("snapshot path cannot be empty".into());
    }
    let candidate = PathBuf::from(snapshot_dir);
    if !candidate.is_absolute() {
        return Err("snapshot path must be absolute".into());
    }
    if candidate
        .components()
        .any(|c| matches!(c, Component::ParentDir))
    {
        return Err("snapshot path must not contain '..' components".into());
    }
    let base = data_dir.join(DELETED_THREADS_DIR);
    let real_base = std::fs::canonicalize(&base)
        .map_err(|err| format!("deleted-threads directory is unavailable: {err}"))?;
    let real_candidate = std::fs::canonicalize(&candidate)
        .map_err(|err| format!("snapshot directory is unavailable: {err}"))?;
    if !real_candidate.starts_with(&real_base) || real_candidate == real_base {
        return Err(format!(
            "snapshot path {} is outside {}",
            candidate.display(),
            base.display()
        ));
    }
    Ok(real_candidate)
}

pub fn remove_snapshot_checked(
    data_dir: &Path,
    snapshot_dir: &str,
    receipt_id: &str,
) -> Result<(), Refusal> {
    if snapshot_dir.trim().is_empty() {
        return Err(Refusal::new(
            Reason::NotAllowed,
            format!(
                "Recovery snapshot path for delete receipt \"{receipt_id}\" is invalid: snapshot path cannot be empty"
            ),
        ));
    }
    let candidate = PathBuf::from(snapshot_dir);
    if !candidate.is_absolute()
        || candidate
            .components()
            .any(|c| matches!(c, Component::ParentDir))
    {
        return Err(Refusal::new(
            Reason::NotAllowed,
            format!(
                "Recovery snapshot path for delete receipt \"{receipt_id}\" is invalid: path must be absolute without '..'"
            ),
        ));
    }
    // Treat ONLY ErrorKind::NotFound as absence; permission or other metadata errors fail closed.
    match std::fs::symlink_metadata(&candidate) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(Refusal::new(
                    Reason::NotAllowed,
                    format!(
                        "Recovery snapshot path for delete receipt \"{receipt_id}\" is invalid: refusing symlink"
                    ),
                ));
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => {
            return Err(Refusal::new(
                Reason::Internal,
                format!("could not inspect recovery snapshot for \"{receipt_id}\": {err}"),
            ));
        }
    }
    let real_cand = validate_snapshot_dir(data_dir, snapshot_dir).map_err(|reason| {
        Refusal::new(
            Reason::NotAllowed,
            format!(
                "Recovery snapshot path for delete receipt \"{receipt_id}\" is invalid: {reason}"
            ),
        )
    })?;
    std::fs::remove_dir_all(&real_cand).map_err(|err| {
        Refusal::new(
            Reason::Internal,
            format!("could not remove recovery snapshot for \"{receipt_id}\": {err}"),
        )
    })?;
    match std::fs::symlink_metadata(&real_cand) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Ok(_) => Err(Refusal::new(
            Reason::Internal,
            format!("recovery snapshot for \"{receipt_id}\" still exists after removal"),
        )),
        Err(err) => Err(Refusal::new(
            Reason::Internal,
            format!("could not confirm removal of recovery snapshot for \"{receipt_id}\": {err}"),
        )),
    }
}

pub fn copy_dir_contained(root: &Path, src: &Path, dst: &Path) -> Result<(), (Reason, String)> {
    let real_src = std::fs::canonicalize(src).map_err(|err| {
        (
            Reason::Internal,
            format!("could not resolve {}: {err}", src.display()),
        )
    })?;
    if !real_src.starts_with(root) {
        return Err((
            Reason::NotAllowed,
            format!(
                "snapshot path {} escapes its snapshot directory",
                src.display()
            ),
        ));
    }
    std::fs::create_dir_all(dst).map_err(|err| {
        (
            Reason::Internal,
            format!(
                "could not create staging directory {}: {err}",
                dst.display()
            ),
        )
    })?;
    for entry in std::fs::read_dir(&real_src).map_err(|err| {
        (
            Reason::Internal,
            format!(
                "could not read snapshot directory {}: {err}",
                real_src.display()
            ),
        )
    })? {
        let entry = entry.map_err(|err| {
            (
                Reason::Internal,
                format!("could not read snapshot entry: {err}"),
            )
        })?;
        let path = entry.path();
        let meta = std::fs::symlink_metadata(&path).map_err(|err| {
            (
                Reason::Internal,
                format!("could not stat snapshot entry {}: {err}", path.display()),
            )
        })?;
        if meta.file_type().is_symlink() {
            return Err((
                Reason::NotAllowed,
                format!(
                    "refusing symlink {} inside recovery snapshot",
                    path.display()
                ),
            ));
        }
        let real_entry = std::fs::canonicalize(&path).map_err(|err| {
            (
                Reason::Internal,
                format!("could not resolve snapshot entry {}: {err}", path.display()),
            )
        })?;
        if !real_entry.starts_with(root) {
            return Err((
                Reason::NotAllowed,
                format!(
                    "snapshot entry {} escapes its snapshot directory",
                    path.display()
                ),
            ));
        }
        let target = dst.join(entry.file_name());
        if meta.file_type().is_dir() {
            copy_dir_contained(root, &real_entry, &target)?;
        } else if meta.file_type().is_file() {
            let mut src_file = std::fs::File::open(&real_entry).map_err(|err| {
                (
                    Reason::Internal,
                    format!("could not open snapshot file {}: {err}", path.display()),
                )
            })?;
            let mut dst_file = std::fs::File::create(&target).map_err(|err| {
                (
                    Reason::Internal,
                    format!("could not create staged file {}: {err}", target.display()),
                )
            })?;
            std::io::copy(&mut src_file, &mut dst_file).map_err(|err| {
                (
                    Reason::Internal,
                    format!("could not copy snapshot file {}: {err}", path.display()),
                )
            })?;
            dst_file.sync_all().map_err(|err| {
                (
                    Reason::Internal,
                    format!("could not sync staged file {}: {err}", target.display()),
                )
            })?;
        }
    }
    #[cfg(unix)]
    std::fs::File::open(dst)
        .and_then(|dir| dir.sync_all())
        .map_err(|err| {
            (
                Reason::Internal,
                format!("could not sync staging directory {}: {err}", dst.display()),
            )
        })?;
    Ok(())
}

/// Prunes expired soft-delete recovery receipts past `expires_at` ONLY after confirming their
/// snapshot folders are removed, and retries cleanup of any restored receipts whose snapshots
/// were not yet confirmed purged. Any receipt whose snapshot cannot be removed is retained in
/// the ledger so later sweeps retry until removal succeeds.
pub fn prune_expired_delete_receipts(data_dir: &Path, now_ms: i64) -> std::io::Result<usize> {
    let receipts = read_delete_receipts(data_dir)?;
    if receipts.is_empty() {
        return Ok(0);
    }
    let mut kept = Vec::with_capacity(receipts.len());
    let mut pruned = 0usize;
    let mut changed = false;
    for mut receipt in receipts {
        if is_receipt_expired(&receipt, now_ms) {
            match remove_snapshot_checked(data_dir, &receipt.snapshot_dir, &receipt.receipt_id) {
                Ok(()) => {
                    pruned += 1;
                    changed = true;
                }
                Err(err) => {
                    tracing::warn!(
                        receipt_id = %receipt.receipt_id,
                        reason = %err.message,
                        "retaining expired delete receipt until snapshot removal succeeds"
                    );
                    kept.push(receipt);
                }
            }
        } else if receipt.restored_at.is_some() && !receipt.snapshot_purged {
            if remove_snapshot_checked(data_dir, &receipt.snapshot_dir, &receipt.receipt_id).is_ok()
            {
                receipt.snapshot_purged = true;
                changed = true;
            }
            kept.push(receipt);
        } else {
            kept.push(receipt);
        }
    }
    if changed {
        write_delete_receipts(data_dir, &kept)?;
    }
    Ok(pruned)
}

/// Reconciles durable delete/restore intents and retired-snapshot cleanup records against the
/// live store for any receipt that does NOT have an active in-process operation guard in
/// `ACTIVE_RECEIPT_OPS`.
///
/// Active in-flight delete/restore transactions hold an `ActiveReceiptGuard` until they finish
/// (including finalization/rollback), so runtime callers never mistake a live operation for a
/// crashed one, while any durable intent left behind after a crash or transient finalization
/// write error reconciles immediately once the guard is gone.
pub fn reconcile_delete_receipts_locked(
    data_dir: &Path,
    store: &dyn crate::store::ThreadStore,
    cell_journals: &crate::screen::journal::CellJournalStore,
) -> std::io::Result<()> {
    reconcile_delete_receipts_locked_with(data_dir, store, cell_journals, |_, _| false)
}

/// Like [reconcile_delete_receipts_locked], invoking `on_restored_bot_tab` before finalizing a
/// crashed mid-restore bot chat tab receipt so the caller can re-attach it to `BotProfile.chat_tabs`
/// (returning `false` defers finalization and preserves the snapshot until bots are loaded).
pub fn reconcile_delete_receipts_locked_with(
    data_dir: &Path,
    store: &dyn crate::store::ThreadStore,
    cell_journals: &crate::screen::journal::CellJournalStore,
    mut on_restored_bot_tab: impl FnMut(&goat2_contracts::BotId, &ThreadId) -> bool,
) -> std::io::Result<()> {
    let receipts = read_delete_receipts(data_dir)?;
    if receipts.is_empty() {
        return Ok(());
    }
    let now = now_ms();
    let mut changed = false;
    let mut kept = Vec::with_capacity(receipts.len());
    for mut receipt in receipts {
        if receipt.delete_in_progress {
            if is_receipt_op_active(&receipt.receipt_id) {
                kept.push(receipt);
                continue;
            }
            if store.card(&receipt.thread_id).is_some() {
                // Host crashed (or rolled back with a transient write error) after persisting the
                // receipt and before removing the live thread. Roll back the interrupted delete:
                // remove its snapshot and drop the orphaned receipt once removal is confirmed.
                if remove_snapshot_checked(data_dir, &receipt.snapshot_dir, &receipt.receipt_id)
                    .is_ok()
                {
                    changed = true;
                    continue;
                }
                kept.push(receipt);
                continue;
            }
            // The live thread is already gone and no delete guard is active (crash or transient
            // finalization write error): finalize the receipt so Recently deleted shows it.
            receipt.delete_in_progress = false;
            changed = true;
        }
        if receipt.restore_in_progress {
            if is_receipt_op_active(&receipt.receipt_id) {
                kept.push(receipt);
                continue;
            }
            if store.card(&receipt.thread_id).is_some() {
                if let Some(bot_id) = bundle_restored_bot_tab(data_dir, &receipt.snapshot_dir)
                    && !on_restored_bot_tab(&bot_id, &receipt.thread_id)
                {
                    kept.push(receipt);
                    continue;
                }
                receipt.restore_in_progress = false;
                if receipt.restored_at.is_none() {
                    receipt.restored_at = Some(format_ms(now));
                }
                let _ = cell_journals.unfence_thread(receipt.thread_id.as_str());
                if !receipt.snapshot_purged
                    && remove_snapshot_checked(data_dir, &receipt.snapshot_dir, &receipt.receipt_id)
                        .is_ok()
                {
                    receipt.snapshot_purged = true;
                }
            } else {
                receipt.restore_in_progress = false;
            }
            changed = true;
        } else if receipt.restored_at.is_some()
            && !receipt.snapshot_purged
            && remove_snapshot_checked(data_dir, &receipt.snapshot_dir, &receipt.receipt_id).is_ok()
        {
            receipt.snapshot_purged = true;
            changed = true;
        }
        kept.push(receipt);
    }
    if changed {
        write_delete_receipts(data_dir, &kept)?;
    }
    Ok(())
}

/// Reconciles interrupted delete/restore intents and pending retired-snapshot cleanups on host
/// startup (when no delete/restore commands are in flight).
pub fn reconcile_delete_receipts_on_startup(
    data_dir: &Path,
    store: &dyn crate::store::ThreadStore,
    cell_journals: &crate::screen::journal::CellJournalStore,
) {
    let _guard = RECEIPTS_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    if let Err(err) = reconcile_delete_receipts_locked(data_dir, store, cell_journals) {
        tracing::warn!(%err, "could not reconcile delete receipts on startup");
    }
}

pub fn copy_dir_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        let target = dst.join(entry.file_name());
        if file_type.is_dir() {
            copy_dir_recursive(&entry.path(), &target)?;
        } else if file_type.is_file() {
            std::fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

/// Copy `<data_dir>/threads/<id>` into `<snapshot_dir>/thread-files` for a soft-delete snapshot
/// while the store holds the thread's lock with no compaction running, so no compaction swap or
/// cold blob pack changes the folder halfway through the copy (a snapshot with a new hot log but
/// without its new segment would not restore). Only a folder the store does not hold (it cannot
/// compact it either), or a store with no such lock, is copied without it; any other error fails
/// the copy.
pub fn copy_thread_dir_held(
    store: &dyn crate::store::ThreadStore,
    id: &ThreadId,
    data_dir: &Path,
    snapshot_dir: &Path,
) -> std::io::Result<()> {
    let (src, dst) = (
        data_dir.join("threads").join(id.as_str()),
        snapshot_dir.join("thread-files"),
    );
    let (src, dst) = (src.as_path(), dst.as_path());
    if !src.is_dir() {
        return Ok(());
    }
    let mut copied = None;
    let held = store.with_thread_held(id, &mut |_| {
        copied = Some(copy_dir_recursive(src, dst));
    });
    match (held, copied) {
        (_, Some(result)) => result,
        (Err(crate::store::StoreError::ThreadMissing(_)), None) => copy_dir_recursive(src, dst),
        (Err(crate::store::StoreError::Io(e)), None)
            if e.kind() == std::io::ErrorKind::Unsupported =>
        {
            copy_dir_recursive(src, dst)
        }
        (Err(e), None) => Err(std::io::Error::other(format!(
            "the thread folder could not be held for its snapshot: {e}"
        ))),
        (Ok(()), None) => Ok(()),
    }
}

#[cfg(test)]
#[path = "snapshot_copy_tests.rs"]
mod snapshot_copy_tests;

pub fn fallback_thread_created_from_card(card: &ThreadCard) -> ThreadCreated {
    ThreadCreated {
        capability_ceiling: None,
        kind: card.kind.clone(),
        title: card.title.clone(),
        project_id: card.project_id.clone(),
        bot_id: card.bot_id.clone(),
        parent: card.parent.clone(),
        launched_by: card.launched_by.clone(),
        bot_work_kind: card.bot_work_kind.clone(),
        engine: card.engine.clone(),
        follow_up_mode: card.follow_up_mode.clone(),
        side_chat_of: card.side_chat_of.clone(),
        forked_from: card.forked_from.clone(),
        engine_ref: None,
        workspace: card.workspace.clone(),
        client_request_id: None,
        request_hash: None,
        google_workspace_connectors: None,
    }
}

/// Environment flag controlling 7-day soft-delete recovery snapshots on [`Host::delete_thread`].
/// Defaults to enabled (`true`); set `GOAT2_SOFT_DELETE_RECEIPTS=0` or `false` to opt out to
/// immediate hard deletes. [`Host::delete_thread_with_receipt`] always creates a 7-day recovery
/// snapshot and receipt directly.
pub const SOFT_DELETE_RECEIPTS_ENV: &str = "GOAT2_SOFT_DELETE_RECEIPTS";

/// Returns `true` unless `GOAT2_SOFT_DELETE_RECEIPTS` is explicitly disabled (`"0"` or `"false"`).
pub fn is_soft_delete_receipts_enabled() -> bool {
    match std::env::var(SOFT_DELETE_RECEIPTS_ENV) {
        Ok(v) => {
            let trimmed = v.trim();
            !(trimmed == "0" || trimmed.eq_ignore_ascii_case("false"))
        }
        Err(_) => true,
    }
}
