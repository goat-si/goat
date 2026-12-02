//! Host `thread_actions` module (lane P5-T): settle / unsettle, the auto-settle switch and sweep,
//! snooze / unsnooze and the snooze wake rules, lifted from GOAT v1 at `916b5ccc1b2`
//! (`ThreadSettlementService.ts`, `Orchestrator.ts` thread commands, client-runtime
//! `state/threadSettled.ts`; rows in docs/PROVENANCE.md).
//!
//! Each action is decided and written inside the thread's actor (`Msg::Organize`), so it is
//! ordered with run starts and queue edits the way v1 serialized thread commands. An action writes
//! one `thread.changed` with only the card fields that change, and nothing when none does
//! (PRD part5/thread-actions.md section 6). The auto-settle sweep reads cards only.
//!
//! The sidebar's command frames (lane C C5-2c: `settle_thread`, `unsettle_thread`,
//! `snooze_thread`, `unsnooze_thread`, `set_auto_settle`) reach [Host::organize] through
//! `core/commands.rs`; the agent surface `thread.organize` is the next slice.

pub mod rules;
pub(crate) mod timers;
pub mod title;
pub mod title_prompt;

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

use goat2_contracts::{
    Fold, LogEvent, ProjectId, QueuedInput, RequestKind, SettledOverride, ThreadCard,
    ThreadChanged, ThreadCreated, ThreadEnvMode, ThreadId, ThreadStatus,
};
use serde::{Deserialize, Serialize};

use crate::api::Reason;
use crate::core::Host;
use crate::core::actor::{Msg, Refusal};
use crate::worktree::git::{Git, GitOptions};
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

fn refuse(message: String) -> Refusal {
    Refusal::new(Reason::NotAllowed, message)
}

/// v1 Orchestrator.ts:12144-12148 wording.
pub(crate) fn changed_before_auto_settle(id: &ThreadId) -> Refusal {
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
                .any(|r| r.kind != RequestKind::Question)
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
pub(crate) fn decide_auto_settle(
    card: &ThreadCard,
    snapshot: &goat2_contracts::ThreadCursor,
    settled_at: i64,
    now_ms: i64,
) -> Result<ThreadChanged, Refusal> {
    let id = &card.id;
    if card.archived_at.is_some() {
        return Err(refuse(format!("Thread {id} is archived.")));
    }
    if card.settled_override.is_some() || crate::store::card_cursor(card) != *snapshot {
        return Err(changed_before_auto_settle(id));
    }
    if !rules::is_auto_settlement_candidate(card, &CardTimes::of(card), now_ms) {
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

/// v1 `dispatchMessage` (Orchestrator.ts:5211-5258): a message the thread accepts takes it out of
/// Done and, unless it is an automatic wake, out of its snooze. Any explicit settle choice is
/// cleared (`settledOverride` and `settledAt` to null; `unsettledAt` stamped now, or kept when
/// the override was `active`), so the thread is again an auto-settle candidate once it is quiet.
/// `automatic`: v1's `notification` or `delegatedCompletion` wakes, in GOAT 2 a child's result
/// or an engine continuation; those leave a snooze in place (v1 :5235-5238). Written in the same
/// batch as the `input.accepted` line.
pub(crate) fn on_input_accepted(
    card: &ThreadCard,
    automatic: bool,
    now_ms: i64,
) -> Option<ThreadChanged> {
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
pub(crate) fn pin_change(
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

fn validate_branch_name(label: &str, name: &str) -> Result<String, Refusal> {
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

async fn ensure_clean_checkout(git: &Git, path: &Path, label: &str) -> Result<(), Refusal> {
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
const THREAD_DELETE_RECEIPTS_VERSION: u32 = 1;
const DELETED_THREADS_DIR: &str = "deleted-threads";
const RESTORE_BUNDLE_FILE: &str = "restore-bundle.json";
const RESTORE_BUNDLE_VERSION: u32 = 1;

pub(super) static RECEIPTS_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));

static PROMOTE_LOCKS: LazyLock<Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn promote_lock_for(workspace_root: &Path) -> Arc<tokio::sync::Mutex<()>> {
    let key =
        std::fs::canonicalize(workspace_root).unwrap_or_else(|_| workspace_root.to_path_buf());
    let mut map = PROMOTE_LOCKS.lock().unwrap_or_else(|p| p.into_inner());
    map.entry(key)
        .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
        .clone()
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
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeleteReceiptsFile {
    version: u32,
    receipts: Vec<ThreadDeleteReceipt>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThreadRestoreBundle {
    version: u32,
    card: ThreadCard,
    events: Vec<LogEvent>,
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

fn is_receipt_expired(receipt: &ThreadDeleteReceipt, now_ms: i64) -> bool {
    parse_ms(&receipt.expires_at).is_none_or(|exp| now_ms > exp)
}

/// Enforces strict path containment: `snapshot_dir` must be an absolute path with no `..`
/// components that canonicalizes strictly inside `<data_dir>/deleted-threads/`.
fn validate_snapshot_dir(data_dir: &Path, snapshot_dir: &str) -> Result<PathBuf, String> {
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

fn remove_snapshot_safely(data_dir: &Path, snapshot_dir: &str) {
    let candidate = PathBuf::from(snapshot_dir);
    if !candidate.exists() {
        return;
    }
    match validate_snapshot_dir(data_dir, snapshot_dir) {
        Ok(real_cand) => {
            let _ = std::fs::remove_dir_all(&real_cand);
        }
        Err(reason) => {
            tracing::warn!(
                snapshot_dir,
                reason,
                "refusing to delete snapshot outside deleted-threads directory"
            );
        }
    }
}

/// Prunes expired soft-delete recovery receipts past `expires_at`, deleting their snapshot folders.
pub fn prune_expired_delete_receipts(data_dir: &Path, now_ms: i64) -> std::io::Result<usize> {
    let receipts = read_delete_receipts(data_dir)?;
    let mut kept = Vec::with_capacity(receipts.len());
    let mut expired = Vec::new();
    for receipt in receipts {
        if is_receipt_expired(&receipt, now_ms) {
            expired.push(receipt);
        } else {
            kept.push(receipt);
        }
    }
    if expired.is_empty() {
        return Ok(0);
    }
    write_delete_receipts(data_dir, &kept)?;
    for receipt in &expired {
        remove_snapshot_safely(data_dir, &receipt.snapshot_dir);
    }
    Ok(expired.len())
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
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

fn fallback_thread_created_from_card(card: &ThreadCard) -> ThreadCreated {
    ThreadCreated {
        kind: card.kind.clone(),
        title: card.title.clone(),
        project_id: card.project_id.clone(),
        bot_id: card.bot_id.clone(),
        parent: card.parent.clone(),
        launched_by: card.launched_by.clone(),
        engine: card.engine.clone(),
        follow_up_mode: card.follow_up_mode.clone(),
        side_chat_of: card.side_chat_of.clone(),
        forked_from: card.forked_from.clone(),
        engine_ref: None,
        workspace: card.workspace.clone(),
        client_request_id: None,
        request_hash: None,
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

/// Persisted soft-delete recovery receipts and thread promotion on [`Host`].
impl Host {
    /// Run a thread action in the thread's actor and return the card after it.
    pub async fn organize(&self, id: &ThreadId, op: OrganizeOp) -> Result<ThreadCard, Refusal> {
        crate::core::commands::ask(self, id, |tx| Msg::Organize(op, tx)).await
    }

    fn is_thread_running(&self, id: &ThreadId) -> bool {
        self.runtime_of(id).and_then(|rt| rt.active_run).is_some()
            || self
                .inner
                .store
                .card(id)
                .is_some_and(|card| card.status == ThreadStatus::Running)
    }

    fn has_active_local_thread_for_root(
        &self,
        workspace_root: &Path,
        exclude_id: &ThreadId,
    ) -> bool {
        let target_real =
            std::fs::canonicalize(workspace_root).unwrap_or_else(|_| workspace_root.to_path_buf());
        for card in self.inner.store.cards() {
            if card.id == *exclude_id || card.archived_at.is_some() {
                continue;
            }
            let Some(ws) = &card.workspace else {
                continue;
            };
            if ws.mode != ThreadEnvMode::Local {
                continue;
            }
            let card_root = Path::new(&ws.root);
            let card_real =
                std::fs::canonicalize(card_root).unwrap_or_else(|_| card_root.to_path_buf());
            if card_real != target_real {
                continue;
            }
            if card.status == ThreadStatus::Running
                || self
                    .runtime_of(&card.id)
                    .and_then(|rt| rt.active_run)
                    .is_some()
            {
                return true;
            }
        }
        false
    }

    /// Promotes a child thread by detaching it from its parent into a top-level thread.
    ///
    /// Runs inside the thread's actor so the detach is ordered with runs and queue edits, writes a
    /// `thread.changed` clearing `parent` (and promoting `kind` from `worker` to `user`), updates
    /// the host runtime so the detached thread no longer counts against the former parent's child
    /// budget or wakes/reports to it, and stops any idle worker session.
    pub async fn promote_thread(&self, id: &ThreadId) -> Result<ThreadCard, Refusal> {
        crate::core::commands::ask(self, id, Msg::Promote).await
    }

    /// Promotes a thread's worktree branch into a target branch without switching the project
    /// root's checked-out branch.
    pub async fn promote_worktree_branch(
        &self,
        id: &ThreadId,
        req: PromoteRequest,
    ) -> Result<PromoteOutcome, Refusal> {
        Box::pin(self.promote_worktree_branch_inner(id, req)).await
    }

    async fn promote_worktree_branch_inner(
        &self,
        id: &ThreadId,
        req: PromoteRequest,
    ) -> Result<PromoteOutcome, Refusal> {
        let card = self
            .inner
            .store
            .card(id)
            .ok_or_else(|| Refusal::new(Reason::ThreadNotFound, "thread not found"))?;
        let running = self.is_thread_running(id);
        let plan = validate_promote_card(&card, running, &req)?;

        // Serialize all promotions against the same repository.
        let _project_lock = promote_lock_for(&plan.workspace_root).lock_owned().await;
        let git = Git::default();

        ensure_clean_checkout(&git, &plan.worktree_path, "Worktree").await?;
        if !plan.workspace_root.is_dir() {
            return Err(refuse(format!(
                "Project root checkout directory {} does not exist.",
                plan.workspace_root.display()
            )));
        }

        // Reject detached HEAD in workspace.root fail-closed.
        let root_branch_out = git
            .run(
                "thread.promote",
                &plan.workspace_root,
                &["symbolic-ref", "--quiet", "--short", "HEAD"],
                GitOptions {
                    allow_non_zero_exit: true,
                    ..Default::default()
                },
            )
            .await
            .map_err(|err| {
                refuse(format!(
                    "Could not inspect project root HEAD: {}",
                    err.detail
                ))
            })?;
        let root_branch = root_branch_out.stdout.trim().to_owned();
        if !root_branch_out.success() || root_branch.is_empty() {
            return Err(refuse(
                "Project root checkout is in detached HEAD state. Check out a branch before promoting."
                    .into(),
            ));
        }

        let target_branch = match plan.requested_target_branch {
            Some(explicit) => explicit,
            None => {
                let candidate = plan
                    .fallback_base_ref
                    .as_deref()
                    .and_then(|raw| raw.strip_prefix("refs/heads/").or(Some(raw)))
                    .filter(|b| !b.starts_with("refs/remotes/"));
                let mut resolved = None;
                if let Some(base) = candidate
                    && let Ok(clean) = validate_branch_name("Target", base)
                {
                    let exists = git
                        .lenient(
                            "thread.promote",
                            &plan.workspace_root,
                            &[
                                "rev-parse",
                                "--verify",
                                "--quiet",
                                "--end-of-options",
                                &format!("refs/heads/{clean}^{{commit}}"),
                            ],
                        )
                        .await
                        .is_ok_and(|s| !s.trim().is_empty());
                    if exists {
                        resolved = Some(clean);
                    }
                }
                match resolved {
                    Some(b) => b,
                    None => validate_branch_name("Target", &root_branch)?,
                }
            }
        };
        if target_branch == plan.source_branch {
            return Err(Refusal::new(
                Reason::InvalidRequest,
                format!("Source and target branch cannot both be \"{target_branch}\"."),
            ));
        }

        let updating_checked_out_root = root_branch == target_branch;
        if updating_checked_out_root {
            if self.has_active_local_thread_for_root(&plan.workspace_root, id) {
                return Err(refuse(format!(
                    "Another active local thread is running in {}. Stop it before promoting into \"{target_branch}\".",
                    plan.workspace_root.display()
                )));
            }
            ensure_clean_checkout(&git, &plan.workspace_root, "Project root checkout").await?;
        }

        let source_ref = format!("refs/heads/{}", plan.source_branch);
        let target_ref = format!("refs/heads/{target_branch}");
        let source_oid = git
            .stdout(
                "thread.promote",
                &plan.workspace_root,
                &[
                    "rev-parse",
                    "--verify",
                    "--end-of-options",
                    &format!("{source_ref}^{{commit}}"),
                ],
            )
            .await
            .map_err(|err| {
                refuse(format!(
                    "Source branch \"{}\" does not exist: {}",
                    plan.source_branch, err.detail
                ))
            })?
            .trim()
            .to_owned();
        let previous_target_oid = git
            .stdout(
                "thread.promote",
                &plan.workspace_root,
                &[
                    "rev-parse",
                    "--verify",
                    "--end-of-options",
                    &format!("{target_ref}^{{commit}}"),
                ],
            )
            .await
            .map_err(|err| {
                refuse(format!(
                    "Target branch \"{target_branch}\" does not exist: {}",
                    err.detail
                ))
            })?
            .trim()
            .to_owned();

        let ahead_count: u64 = git
            .stdout(
                "thread.promote",
                &plan.workspace_root,
                &[
                    "rev-list",
                    "--count",
                    "--end-of-options",
                    &format!("{previous_target_oid}..{source_oid}"),
                ],
            )
            .await
            .map_err(|err| {
                refuse(format!(
                    "Could not inspect commits to promote: {}",
                    err.detail
                ))
            })?
            .trim()
            .parse()
            .unwrap_or(0);
        if ahead_count == 0 {
            return Err(refuse(format!(
                "Source branch \"{}\" has no commits ahead of \"{target_branch}\".",
                plan.source_branch
            )));
        }

        // Refuse if any linked worktree (other than workspace.root itself) has `target_branch`
        // checked out: updating refs/heads/<target_branch> via update-ref would otherwise move
        // that worktree's HEAD underneath its working tree.
        let worktrees =
            crate::worktree::list::list_worktrees(&git, "thread.promote", &plan.workspace_root)
                .await
                .map_err(|err| {
                    refuse(format!(
                        "Could not inspect repository worktrees before promotion: {}",
                        err.detail
                    ))
                })?;
        for wt in &worktrees {
            if wt.branch.as_deref() == Some(target_branch.as_str())
                && !crate::worktree::directory::same_real_path(&wt.path, &plan.workspace_root)
            {
                return Err(refuse(format!(
                    "Target branch \"{target_branch}\" is checked out in another worktree ({}) and cannot be updated in place.",
                    wt.path.display()
                )));
            }
        }

        let commit_msg = req
            .commit_message
            .as_deref()
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("Promote thread {} ({})", id, plan.source_branch));

        let candidate_oid = match req.mode {
            PromoteMode::FastForward => {
                let ancestor = git
                    .run(
                        "thread.promote",
                        &plan.workspace_root,
                        &[
                            "merge-base",
                            "--is-ancestor",
                            &previous_target_oid,
                            &source_oid,
                        ],
                        GitOptions {
                            allow_non_zero_exit: true,
                            ..Default::default()
                        },
                    )
                    .await
                    .map_err(|err| {
                        refuse(format!(
                            "Fast-forward promote of \"{}\" into \"{target_branch}\" failed: {}",
                            plan.source_branch, err.detail
                        ))
                    })?;
                if !ancestor.success() {
                    return Err(refuse(format!(
                        "Fast-forward promote of \"{}\" into \"{target_branch}\" failed: target branch is not an ancestor of source branch.",
                        plan.source_branch
                    )));
                }
                source_oid.clone()
            }
            PromoteMode::MergeNoFf | PromoteMode::Squash => {
                let scratch_parent = self.inner.opts.data_dir.join("scratch");
                std::fs::create_dir_all(&scratch_parent).map_err(|err| {
                    Refusal::new(
                        Reason::Internal,
                        format!("Could not prepare scratch directory for promotion: {err}"),
                    )
                })?;
                let tmp_wt =
                    scratch_parent.join(format!("promote-{}", uuid::Uuid::new_v4().simple()));
                let tmp_wt_str = tmp_wt.to_string_lossy().into_owned();

                git.run(
                    "thread.promote",
                    &plan.workspace_root,
                    &[
                        "worktree",
                        "add",
                        "--quiet",
                        "--detach",
                        &tmp_wt_str,
                        &previous_target_oid,
                    ],
                    GitOptions::default(),
                )
                .await
                .map_err(|err| {
                    Refusal::new(
                        Reason::Internal,
                        format!(
                            "Could not create temporary promotion worktree: {}",
                            err.detail
                        ),
                    )
                })?;

                let merge_result: Result<String, Refusal> = async {
                    match req.mode {
                        PromoteMode::MergeNoFf => {
                            git.run(
                                "thread.promote",
                                &tmp_wt,
                                &["merge", "--no-ff", "-m", &commit_msg, &source_oid],
                                GitOptions::default(),
                            )
                            .await
                            .map_err(|err| {
                                refuse(format!(
                                    "Merge promote of \"{}\" into \"{target_branch}\" failed: {}",
                                    plan.source_branch, err.detail
                                ))
                            })?;
                        }
                        PromoteMode::Squash => {
                            git.run(
                                "thread.promote",
                                &tmp_wt,
                                &["merge", "--squash", &source_oid],
                                GitOptions::default(),
                            )
                            .await
                            .map_err(|err| {
                                refuse(format!(
                                    "Squash promote of \"{}\" into \"{target_branch}\" failed: {}",
                                    plan.source_branch, err.detail
                                ))
                            })?;
                            git.run(
                                "thread.promote",
                                &tmp_wt,
                                &["commit", "-m", &commit_msg],
                                GitOptions::default(),
                            )
                            .await
                            .map_err(|err| {
                                refuse(format!(
                                    "Squash commit for \"{}\" into \"{target_branch}\" failed: {}",
                                    plan.source_branch, err.detail
                                ))
                            })?;
                        }
                        PromoteMode::FastForward => unreachable!(),
                    }
                    let oid = git
                        .stdout("thread.promote", &tmp_wt, &["rev-parse", "HEAD"])
                        .await
                        .map_err(|err| {
                            Refusal::new(
                                Reason::Internal,
                                format!("Could not read promoted commit OID: {}", err.detail),
                            )
                        })?
                        .trim()
                        .to_owned();
                    Ok(oid)
                }
                .await;

                // Always remove temporary detached worktree on both success and failure.
                let _ = git
                    .run(
                        "thread.promote",
                        &plan.workspace_root,
                        &["worktree", "remove", "--force", &tmp_wt_str],
                        GitOptions {
                            allow_non_zero_exit: true,
                            ..Default::default()
                        },
                    )
                    .await;
                if tmp_wt.exists() {
                    let _ = std::fs::remove_dir_all(&tmp_wt);
                }
                let _ = git
                    .run(
                        "thread.promote",
                        &plan.workspace_root,
                        &["worktree", "prune"],
                        GitOptions {
                            allow_non_zero_exit: true,
                            ..Default::default()
                        },
                    )
                    .await;

                merge_result?
            }
        };

        // Re-verify source thread did not start running before updating the target ref (TOCTOU guard).
        if self.is_thread_running(id) {
            return Err(refuse(format!(
                "Thread {id} started running before promotion completed."
            )));
        }

        if updating_checked_out_root {
            if self.has_active_local_thread_for_root(&plan.workspace_root, id) {
                return Err(refuse(format!(
                    "Another active local thread started in {} before promotion completed.",
                    plan.workspace_root.display()
                )));
            }
            ensure_clean_checkout(&git, &plan.workspace_root, "Project root checkout").await?;
            let current_target_oid = git
                .stdout(
                    "thread.promote",
                    &plan.workspace_root,
                    &[
                        "rev-parse",
                        "--verify",
                        "--end-of-options",
                        &format!("{target_ref}^{{commit}}"),
                    ],
                )
                .await
                .map_err(|err| {
                    refuse(format!(
                        "Could not re-verify target branch \"{target_branch}\": {}",
                        err.detail
                    ))
                })?
                .trim()
                .to_owned();
            if current_target_oid != previous_target_oid {
                return Err(refuse(format!(
                    "Target branch \"{target_branch}\" moved concurrently during promotion."
                )));
            }
            git.run(
                "thread.promote",
                &plan.workspace_root,
                &[
                    "merge",
                    "--ff-only",
                    "--no-overwrite-ignore",
                    "--quiet",
                    &candidate_oid,
                ],
                GitOptions::default(),
            )
            .await
            .map_err(|err| {
                refuse(format!(
                    "Could not fast-forward project root on \"{target_branch}\": {}",
                    err.detail
                ))
            })?;
        } else {
            // Target branch is not checked out in workspace.root: update ref atomically via CAS
            // without touching workspace.root's checked-out branch or working tree.
            git.run(
                "thread.promote",
                &plan.workspace_root,
                &[
                    "update-ref",
                    &target_ref,
                    &candidate_oid,
                    &previous_target_oid,
                ],
                GitOptions::default(),
            )
            .await
            .map_err(|err| {
                refuse(format!(
                    "Atomic ref update for \"{target_branch}\" failed: {}",
                    err.detail
                ))
            })?;
        }

        Ok(PromoteOutcome {
            thread_id: id.clone(),
            source_branch: plan.source_branch,
            target_branch,
            previous_target_oid,
            promoted_oid: candidate_oid,
            mode: req.mode,
        })
    }

    /// Delete a thread. When [`SOFT_DELETE_RECEIPTS_ENV`] is enabled, delegates to
    /// [`Host::delete_thread_with_receipt`] to persist a 7-day recovery snapshot; otherwise
    /// performs a direct hard delete so deleting a thread immediately removes its folder and
    /// never blocks on recovery-receipt storage before the restore/purge UI lands.
    pub async fn delete_thread(&self, id: &ThreadId) -> Result<(), Refusal> {
        if is_soft_delete_receipts_enabled() {
            Box::pin(self.delete_thread_with_receipt(id))
                .await
                .map(|_| ())
        } else {
            Box::pin(self.delete_thread_hard(id)).await
        }
    }

    async fn delete_thread_hard(&self, id: &ThreadId) -> Result<(), Refusal> {
        if self.inner.store.card(id).is_none() {
            return Err(Refusal::new(
                crate::api::Reason::ThreadNotFound,
                "thread not found",
            ));
        }
        let not_found = || Refusal::new(crate::api::Reason::ThreadNotFound, "thread not found");
        let actor = self.actor(id).ok_or_else(not_found)?;
        let (reply, answer) = tokio::sync::oneshot::channel();
        actor.send(Msg::Delete(reply)).map_err(|_| not_found())?;
        answer.await.unwrap_or_else(|_| {
            Err(Refusal::new(
                crate::api::Reason::Internal,
                "the thread's actor stopped",
            ))
        })?;
        let had_worktree = self
            .inner
            .store
            .card(id)
            .and_then(|c| c.workspace)
            .and_then(|w| w.worktree_path)
            .is_some();
        if let Err(error) = self.inner.cell_journals.begin_thread_delete(id.as_str()) {
            self.retire_actor(id, &actor);
            return Err(Refusal::new(
                Reason::Internal,
                format!("could not fence thread cell state: {error}"),
            ));
        }
        let (seq, result) = self.delete_published(id);
        self.retire_actor(id, &actor);
        let cleanup = if self.inner.store.card(id).is_some() {
            self.inner.cell_journals.unfence_thread(id.as_str())
        } else {
            self.inner.cell_journals.purge_fenced_thread(id.as_str())
        };
        if seq.is_some() || result.is_ok() {
            self.inner.project_scripts.stop_all_for_thread(id).await;
            self.forget_thread(id);
            let terminals = self.inner.terminals.clone();
            let thread_id = id.clone();
            let cleanup = tokio::spawn(async move {
                if let Err(err) = terminals.close_thread(thread_id.as_str()).await {
                    tracing::warn!(
                        thread_id = %thread_id,
                        error = %err,
                        "failed to close terminals for deleted thread"
                    );
                }
            });
            self.track(&cleanup);
            if had_worktree
                && crate::worktree::cleanup_run::rules(&self.inner.settings.get())
                    .is_some_and(|r| r.worktree_on_delete)
            {
                self.inner.storage_cleanup.request_sweep();
            }
        }
        if let Err(error) = cleanup {
            return Err(Refusal::new(
                Reason::Internal,
                format!("thread cell-state cleanup pending: {error}"),
            ));
        }
        match (seq, result) {
            (_, Ok(())) => Ok(()),
            (Some(_), Err(err)) => Err(Refusal::new(
                crate::api::Reason::Internal,
                format!("the thread was deleted but not all of it reached the disk: {err}"),
            )),
            (None, Err(err)) => Err(Refusal::new(
                crate::api::Reason::Internal,
                format!("the thread could not be deleted: {err}"),
            )),
        }
    }

    /// Delete a thread, persisting a 7-day recovery snapshot and returning its
    /// [`ThreadDeleteReceipt`]. If deleting from the store fails before removing the card, the
    /// snapshot and receipt are rolled back cleanly.
    pub async fn delete_thread_with_receipt(
        &self,
        id: &ThreadId,
    ) -> Result<ThreadDeleteReceipt, Refusal> {
        Box::pin(self.delete_thread_with_receipt_inner(id)).await
    }

    async fn delete_thread_with_receipt_inner(
        &self,
        id: &ThreadId,
    ) -> Result<ThreadDeleteReceipt, Refusal> {
        if self.inner.store.card(id).is_none() {
            return Err(Refusal::new(
                crate::api::Reason::ThreadNotFound,
                "thread not found",
            ));
        }
        let not_found = || Refusal::new(crate::api::Reason::ThreadNotFound, "thread not found");
        // The actor that takes the delete is the one retired below (never a newer one).
        let actor = self.actor(id).ok_or_else(not_found)?;
        let (reply, answer) = tokio::sync::oneshot::channel();
        actor.send(Msg::Delete(reply)).map_err(|_| not_found())?;
        answer.await.unwrap_or_else(|_| {
            Err(Refusal::new(
                crate::api::Reason::Internal,
                "the thread's actor stopped",
            ))
        })?;

        let card = self.inner.store.card(id).ok_or_else(not_found)?;
        let had_worktree = card
            .workspace
            .as_ref()
            .and_then(|w| w.worktree_path.as_ref())
            .is_some();

        // Snapshot thread store folder and event log BEFORE calling delete_published.
        let receipt_id = format!("del_{}", uuid::Uuid::new_v4().simple());
        let deleted_ms = now_ms();
        let expires_ms = deleted_ms + THREAD_DELETE_RECEIPT_RETENTION_DAYS * rules::DAY_MS;
        let data_dir = self.inner.opts.data_dir.clone();
        let snapshot_dir = data_dir.join(DELETED_THREADS_DIR).join(&receipt_id);

        let lines = self.inner.store.read_after(id, 0).unwrap_or_default();
        let mut events: Vec<LogEvent> = lines.into_iter().map(|line| line.event).collect();
        if !events
            .iter()
            .any(|event| matches!(event, LogEvent::ThreadCreated(_)))
        {
            events.insert(
                0,
                LogEvent::ThreadCreated(Box::new(fallback_thread_created_from_card(&card))),
            );
        }

        let receipt = ThreadDeleteReceipt {
            receipt_id: receipt_id.clone(),
            thread_id: id.clone(),
            title: (!card.title.is_empty()).then(|| card.title.clone()),
            project_id: card.project_id.clone(),
            workspace_root: card.workspace.as_ref().map(|w| w.root.clone()),
            worktree_path: card
                .workspace
                .as_ref()
                .and_then(|w| w.worktree_path.clone()),
            branch: card.workspace.as_ref().and_then(|w| w.branch.clone()),
            deleted_at: format_ms(deleted_ms),
            expires_at: format_ms(expires_ms),
            snapshot_dir: snapshot_dir.to_string_lossy().into_owned(),
            restored_at: None,
        };

        // Run blocking filesystem snapshot copy and fail-closed receipt persistence off the async runtime.
        let persist_result = {
            let data_dir = data_dir.clone();
            let snapshot_dir = snapshot_dir.clone();
            let thread_id_str = id.as_str().to_owned();
            let card_clone = card.clone();
            let receipt_clone = receipt.clone();
            tokio::task::spawn_blocking(move || -> Result<(), String> {
                let snapshot_write = (|| -> std::io::Result<()> {
                    std::fs::create_dir_all(&snapshot_dir)?;
                    let thread_store_dir = data_dir.join("threads").join(&thread_id_str);
                    if thread_store_dir.is_dir() {
                        copy_dir_recursive(&thread_store_dir, &snapshot_dir.join("thread-files"))?;
                    }
                    let bundle = ThreadRestoreBundle {
                        version: RESTORE_BUNDLE_VERSION,
                        card: card_clone,
                        events,
                    };
                    let mut bytes = serde_json::to_vec_pretty(&bundle)
                        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
                    bytes.push(b'\n');
                    std::fs::write(snapshot_dir.join(RESTORE_BUNDLE_FILE), bytes)?;
                    Ok(())
                })();
                if let Err(err) = snapshot_write {
                    let _ = std::fs::remove_dir_all(&snapshot_dir);
                    return Err(format!(
                        "could not create soft-delete recovery snapshot: {err}"
                    ));
                }

                let _guard = RECEIPTS_LOCK.lock().unwrap_or_else(|p| p.into_inner());
                let existing = match read_delete_receipts(&data_dir) {
                    Ok(receipts) => receipts,
                    Err(err) => {
                        let _ = std::fs::remove_dir_all(&snapshot_dir);
                        return Err(format!("could not read soft-delete receipts: {err}"));
                    }
                };
                let mut kept = Vec::with_capacity(existing.len() + 1);
                let mut expired = Vec::new();
                for item in existing {
                    if is_receipt_expired(&item, deleted_ms) {
                        expired.push(item);
                    } else {
                        kept.push(item);
                    }
                }
                kept.push(receipt_clone);
                if let Err(err) = write_delete_receipts(&data_dir, &kept) {
                    let _ = std::fs::remove_dir_all(&snapshot_dir);
                    return Err(format!("could not persist soft-delete receipt: {err}"));
                }
                for item in &expired {
                    remove_snapshot_safely(&data_dir, &item.snapshot_dir);
                }
                Ok(())
            })
            .await
            .map_err(|err| format!("soft-delete persistence task failed: {err}"))
            .and_then(|res| res)
        };
        if let Err(message) = persist_result {
            self.retire_actor(id, &actor);
            return Err(Refusal::new(Reason::Internal, message));
        }

        // The deleted actor still holds the id (and refuses everything) through the store delete,
        // so a concurrent command never spawns a replacement for a card that still exists.
        if let Err(error) = self.inner.cell_journals.begin_thread_delete(id.as_str()) {
            self.retire_actor(id, &actor);
            let rollback_snapshot = receipt.snapshot_dir.clone();
            let _ = tokio::task::spawn_blocking(move || {
                let _guard = RECEIPTS_LOCK.lock().unwrap_or_else(|p| p.into_inner());
                if let Ok(mut receipts) = read_delete_receipts(&data_dir) {
                    receipts.retain(|r| r.receipt_id != receipt_id);
                    if write_delete_receipts(&data_dir, &receipts).is_ok() {
                        remove_snapshot_safely(&data_dir, &rollback_snapshot);
                    }
                }
            })
            .await;
            return Err(Refusal::new(
                Reason::Internal,
                format!("could not fence thread cell state: {error}"),
            ));
        }
        let (seq, result) = self.delete_published(id);
        self.retire_actor(id, &actor);
        let cleanup = if self.inner.store.card(id).is_some() {
            self.inner.cell_journals.unfence_thread(id.as_str())
        } else {
            self.inner.cell_journals.purge_fenced_thread(id.as_str())
        };
        // The host's other state for the thread goes only once its card is gone; after a failed
        // delete the thread is still there, and a fresh actor may already be using it.
        if seq.is_some() || result.is_ok() {
            self.inner.project_scripts.stop_all_for_thread(id).await;
            self.forget_thread(id);
            let terminals = self.inner.terminals.clone();
            let thread_id = id.clone();
            let cleanup = tokio::spawn(async move {
                if let Err(err) = terminals.close_thread(thread_id.as_str()).await {
                    tracing::warn!(
                        thread_id = %thread_id,
                        error = %err,
                        "failed to close terminals for deleted thread"
                    );
                }
            });
            self.track(&cleanup);
            if had_worktree
                && crate::worktree::cleanup_run::rules(&self.inner.settings.get())
                    .is_some_and(|r| r.worktree_on_delete)
            {
                self.inner.storage_cleanup.request_sweep();
            }
        }
        if let Err(error) = cleanup {
            return Err(Refusal::new(
                Reason::Internal,
                format!("thread cell-state cleanup pending: {error}"),
            ));
        }
        match (seq, result) {
            (_, Ok(())) => Ok(receipt),
            (Some(_), Err(err)) => Err(Refusal::new(
                crate::api::Reason::Internal,
                format!("the thread was deleted but not all of it reached the disk: {err}"),
            )),
            // Nothing changed in the store: roll back snapshot and receipt cleanly.
            (None, Err(err)) => {
                let rollback_snapshot = receipt.snapshot_dir.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    let _guard = RECEIPTS_LOCK.lock().unwrap_or_else(|p| p.into_inner());
                    match read_delete_receipts(&data_dir) {
                        Ok(mut receipts) => {
                            receipts.retain(|r| r.receipt_id != receipt_id);
                            let _ = write_delete_receipts(&data_dir, &receipts);
                        }
                        Err(read_err) => {
                            tracing::warn!(
                                %read_err,
                                "could not read delete receipts during delete rollback"
                            );
                        }
                    }
                    remove_snapshot_safely(&data_dir, &rollback_snapshot);
                })
                .await;
                Err(Refusal::new(
                    crate::api::Reason::Internal,
                    format!("the thread could not be deleted: {err}"),
                ))
            }
        }
    }

    /// Lists non-expired soft-delete recovery receipts after pruning expired entries.
    pub fn list_delete_receipts(&self) -> Result<Vec<ThreadDeleteReceipt>, Refusal> {
        let _guard = RECEIPTS_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let data_dir = &self.inner.opts.data_dir;
        prune_expired_delete_receipts(data_dir, now_ms()).map_err(|err| {
            Refusal::new(
                Reason::Internal,
                format!("could not prune delete receipts: {err}"),
            )
        })?;
        read_delete_receipts(data_dir).map_err(|err| {
            Refusal::new(
                Reason::Internal,
                format!("could not read delete receipts: {err}"),
            )
        })
    }

    /// Looks up a single non-expired soft-delete recovery receipt by id.
    pub fn get_delete_receipt(
        &self,
        receipt_id: &str,
    ) -> Result<Option<ThreadDeleteReceipt>, Refusal> {
        let receipts = self.list_delete_receipts()?;
        Ok(receipts.into_iter().find(|r| r.receipt_id == receipt_id))
    }

    /// Prunes expired soft-delete receipts at `now_ms`, removing their expired snapshot folders.
    pub fn prune_expired_delete_receipts(&self, now_ms: i64) -> Result<usize, Refusal> {
        let _guard = RECEIPTS_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        prune_expired_delete_receipts(&self.inner.opts.data_dir, now_ms).map_err(|err| {
            Refusal::new(
                Reason::Internal,
                format!("could not prune delete receipts: {err}"),
            )
        })
    }

    /// Restores a soft-deleted thread from its 7-day recovery receipt back into the live store,
    /// performing blocking filesystem I/O off the async runtime.
    pub async fn restore_deleted_thread(&self, receipt_id: &str) -> Result<ThreadCard, Refusal> {
        let host = self.clone();
        let receipt_id = receipt_id.to_owned();
        tokio::task::spawn_blocking(move || host.restore_deleted_thread_blocking(&receipt_id))
            .await
            .map_err(|err| {
                Refusal::new(
                    Reason::Internal,
                    format!("restore task failed for delete receipt: {err}"),
                )
            })?
    }

    fn restore_deleted_thread_blocking(&self, receipt_id: &str) -> Result<ThreadCard, Refusal> {
        let _guard = RECEIPTS_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let data_dir = &self.inner.opts.data_dir;
        let now = now_ms();
        let mut receipts = read_delete_receipts(data_dir).map_err(|err| {
            Refusal::new(
                Reason::Internal,
                format!("could not read delete receipts: {err}"),
            )
        })?;

        let Some(pos) = receipts.iter().position(|r| r.receipt_id == receipt_id) else {
            return Err(Refusal::new(
                Reason::InvalidRequest,
                format!("Delete receipt \"{receipt_id}\" was not found."),
            ));
        };
        let receipt = receipts[pos].clone();

        if receipt.restored_at.is_some() {
            return Err(refuse(format!(
                "Delete receipt \"{receipt_id}\" has already been restored."
            )));
        }
        if is_receipt_expired(&receipt, now) {
            let _ = prune_expired_delete_receipts(data_dir, now);
            return Err(refuse(format!(
                "Delete receipt \"{receipt_id}\" has expired and can no longer be restored."
            )));
        }
        if self.inner.store.card(&receipt.thread_id).is_some() {
            return Err(refuse(format!(
                "Thread {} already exists and cannot be overwritten by restore.",
                receipt.thread_id
            )));
        }

        self.inner
            .cell_journals
            .fence_thread(receipt.thread_id.as_str())
            .map_err(|e| {
                Refusal::new(
                    Reason::Internal,
                    format!("could not fence thread cell state for restore: {e}"),
                )
            })?;
        self.inner
            .cell_journals
            .purge_fenced_thread(receipt.thread_id.as_str())
            .map_err(|e| {
                Refusal::new(
                    Reason::Internal,
                    format!("thread cell-state cleanup pending: {e}"),
                )
            })?;

        // Enforce strict path containment inside <data_dir>/deleted-threads/ before reading any file.
        let snapshot_dir = validate_snapshot_dir(data_dir, &receipt.snapshot_dir).map_err(|err| {
            Refusal::new(
                Reason::NotAllowed,
                format!("Recovery snapshot path for delete receipt \"{receipt_id}\" is invalid: {err}"),
            )
        })?;
        let bundle_path = snapshot_dir.join(RESTORE_BUNDLE_FILE);
        if !snapshot_dir.is_dir() || !bundle_path.is_file() {
            return Err(Refusal::new(
                Reason::Internal,
                format!("Recovery snapshot for delete receipt \"{receipt_id}\" is missing."),
            ));
        }
        let real_bundle = std::fs::canonicalize(&bundle_path).map_err(|err| {
            Refusal::new(
                Reason::Internal,
                format!("Could not resolve recovery snapshot bundle for \"{receipt_id}\": {err}"),
            )
        })?;
        if !real_bundle.starts_with(&snapshot_dir) {
            return Err(Refusal::new(
                Reason::NotAllowed,
                format!(
                    "Recovery snapshot bundle for delete receipt \"{receipt_id}\" escapes its snapshot directory."
                ),
            ));
        }

        let bundle_bytes = std::fs::read(&real_bundle).map_err(|err| {
            Refusal::new(
                Reason::Internal,
                format!("Could not read recovery snapshot for \"{receipt_id}\": {err}"),
            )
        })?;
        let bundle: ThreadRestoreBundle = serde_json::from_slice(&bundle_bytes).map_err(|err| {
            Refusal::new(
                Reason::Internal,
                format!("Recovery snapshot for \"{receipt_id}\" is corrupted: {err}"),
            )
        })?;
        if bundle.version != RESTORE_BUNDLE_VERSION {
            return Err(Refusal::new(
                Reason::Internal,
                format!(
                    "Unsupported recovery snapshot version {} for \"{receipt_id}\".",
                    bundle.version
                ),
            ));
        }

        let mut events_iter = bundle.events.into_iter();
        let created = match events_iter.next() {
            Some(LogEvent::ThreadCreated(created)) => *created,
            _ => fallback_thread_created_from_card(&bundle.card),
        };
        let replay_events: Vec<LogEvent> = events_iter
            .filter(|event| !matches!(event, LogEvent::ThreadCreated(_) | LogEvent::Checkpoint(_)))
            .collect();

        self.create(&receipt.thread_id, created).map_err(|err| {
            Refusal::new(
                Reason::Internal,
                format!("Could not recreate thread {}: {err}", receipt.thread_id),
            )
        })?;

        // Restore any thread blobs if present in the snapshot.
        let snapshot_blobs = snapshot_dir.join("thread-files").join("blobs");
        if snapshot_blobs.is_dir() {
            let live_blobs = data_dir
                .join("threads")
                .join(receipt.thread_id.as_str())
                .join("blobs");
            if let Err(err) = copy_dir_recursive(&snapshot_blobs, &live_blobs) {
                let _ = self.delete_published(&receipt.thread_id);
                return Err(Refusal::new(
                    Reason::Internal,
                    format!("Could not restore thread blobs: {err}"),
                ));
            }
        }

        if !replay_events.is_empty()
            && let Err(err) = self.append(&receipt.thread_id, replay_events)
        {
            let _ = self.delete_published(&receipt.thread_id);
            return Err(Refusal::new(
                Reason::Internal,
                format!("Could not replay restored thread events: {err}"),
            ));
        }

        let restored_card = self.inner.store.card(&receipt.thread_id).ok_or_else(|| {
            Refusal::new(
                Reason::Internal,
                format!(
                    "Restored thread {} did not appear in store.",
                    receipt.thread_id
                ),
            )
        })?;

        receipts[pos].restored_at = Some(format_ms(now));
        write_delete_receipts(data_dir, &receipts).map_err(|err| {
            Refusal::new(
                Reason::Internal,
                format!("Thread restored but failed to update delete receipt: {err}"),
            )
        })?;

        self.inner
            .cell_journals
            .unfence_thread(receipt.thread_id.as_str())
            .map_err(|e| {
                Refusal::new(
                    Reason::Internal,
                    format!("thread restored but cell state remains fenced: {e}"),
                )
            })?;

        Ok(restored_card)
    }

    /// One auto-settle pass over the card index with the host's quiet time (what the timer
    /// runs); returns how many threads it settled.
    pub async fn sweep_auto_settle(&self) -> usize {
        timers::sweep(self, self.inner.opts.auto_settle_after).await
    }

    /// One auto-settle pass with an explicit quiet time (tests and tools; the background sweep
    /// uses `HostOptions::auto_settle_after`).
    pub async fn sweep_auto_settle_after(&self, after: std::time::Duration) -> usize {
        timers::sweep(self, Some(after)).await
    }
}
