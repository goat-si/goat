//! `ThreadCard`: the only thing the host reads at startup (`card.json`, `cards.sqlite`).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::ids::{BotId, Epoch, ProjectId, ProviderInstanceId, RunId, ThreadId};
use crate::limits::{
    CARD_EXCERPT_MAX_CHARS, CARD_TITLE_MAX_CHARS, LATEST_RUN_REASON_MAX_CHARS,
    NEEDS_YOU_SUMMARY_MAX_CHARS,
};
use crate::log::Fold;
use crate::model::{ModelSelection, ProviderInteractionMode, RuntimeMode};

pub use crate::goal::{ProviderGoal, ProviderGoalStatus};

/// Compact in-memory summary of a host-managed background process currently running for a thread.
/// Never persisted to disk; overlaid on `ThreadCard` by the owning host while active.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BackgroundProcessSummary {
    pub process_id: String,
    pub label: String,
    /// `"completion"` or `"monitor"`.
    pub mode: String,
    pub started_at: String,
}

crate::open_enum! {
    pub enum TitleRegenerationOutcome {
        Renamed => "renamed",
        Unchanged => "unchanged",
        Failed => "failed",
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TitleRegeneration {
    pub request_id: crate::RequestId,
    #[serde(
        deserialize_with = "regeneration_timestamp",
        serialize_with = "serialize_regeneration_timestamp"
    )]
    #[schemars(regex(pattern = crate::serde_util::RFC3339_PATTERN))]
    pub started_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LastTitleRegeneration {
    pub request_id: crate::RequestId,
    pub outcome: TitleRegenerationOutcome,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "regeneration_message",
        serialize_with = "serialize_regeneration_message"
    )]
    #[ts(optional)]
    #[schemars(with = "String", length(max = 200))]
    pub message: Option<String>,
    #[serde(
        deserialize_with = "regeneration_timestamp",
        serialize_with = "serialize_regeneration_timestamp"
    )]
    #[schemars(regex(pattern = crate::serde_util::RFC3339_PATTERN))]
    pub completed_at: String,
}

fn regeneration_timestamp<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let value = String::deserialize(d)?;
    if crate::serde_util::is_rfc3339(&value) {
        Ok(value)
    } else {
        Err(serde::de::Error::custom("invalid timestamp"))
    }
}

fn serialize_regeneration_timestamp<S: serde::Serializer>(
    value: &str,
    s: S,
) -> Result<S::Ok, S::Error> {
    if !crate::serde_util::is_rfc3339(value) {
        return Err(serde::ser::Error::custom("invalid timestamp"));
    }
    s.serialize_str(value)
}

fn regeneration_message<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<String>, D::Error> {
    let value = String::deserialize(d)?;
    if value.chars().count() > crate::limits::NEEDS_YOU_SUMMARY_MAX_CHARS {
        return Err(serde::de::Error::custom(
            "title regeneration message too long",
        ));
    }
    Ok(Some(value))
}

fn serialize_regeneration_message<S: serde::Serializer>(
    value: &Option<String>,
    s: S,
) -> Result<S::Ok, S::Error> {
    if value
        .as_ref()
        .is_some_and(|v| v.chars().count() > crate::limits::NEEDS_YOU_SUMMARY_MAX_CHARS)
    {
        return Err(serde::ser::Error::custom(
            "title regeneration message too long",
        ));
    }
    value.serialize(s)
}

crate::open_enum! {
    /// Who created the thread.
    pub enum ThreadKind => ThreadKindKnown {
    /// One per bot, forever.
    Bot => "bot",
    /// Started by a parent thread through MCP `thread.start`.
    Worker => "worker",
    /// Started by a person.
    User => "user",
    }
}

crate::open_enum! {
    /// What a bot dispatched a thread for (S1b, owner decision D5): the Threads list's
    /// `Bots · N running` row counts a bot's threads whose kind is `coding` and whose
    /// `activeRunId` is set. GOAT 1 recorded the same on its launcher as `workKind`
    /// (`coding | chore`, goat `packages/contracts/src/channelChildWork.ts:37` @916b5ccc1b2);
    /// GOAT 2 names v1's `chore` `general`. A value written by a newer build reads as
    /// [BotWorkKind::Unknown], which a client must not count as coding.
    pub enum BotWorkKind => BotWorkKindKnown {
    /// Code work: a client lists it with the bot's running coding threads.
    Coding => "coding",
    /// Any other work a bot does (answers, chats, chores): a client keeps it under the bot.
    General => "general",
    }
}

pub use crate::parent::{
    ParentRef, ParentWakePolicy, SLACK_CONVERSATION_THREAD_PREFIX, child_result_wakes_parent,
    effective_parent_wake_policy,
};

/// The provider behind an engine, as v1 `ProviderDriverKind` values (goat
/// `apps/web/src/components/settings/providerDriverMeta.ts`). It names the provider, not the
/// transport, so moving a provider between driver crates never changes persisted lines. Registry
/// agents are `acpRegistry` plus the agent id. Cloud kinds are Part 3.
///
/// Wire: `"codex"`, `"claudeAgent"`, `"grok"`, ..., `{"acpRegistry": {"agentId": "kimi"}}`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum EngineDriver {
    Codex,
    ClaudeAgent,
    Grok,
    Fx,
    Antigravity,
    Opencode,
    Cursor,
    Muse,
    Pi,
    Omo,
    Mhc,
    AcpRegistry { agent_id: String },
}

impl EngineDriver {
    /// The v1 `ProviderDriverKind` slug (`acpRegistry` for every registry agent).
    pub fn driver_kind(&self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::ClaudeAgent => "claudeAgent",
            Self::Grok => "grok",
            Self::Fx => "fx",
            Self::Antigravity => "antigravity",
            Self::Opencode => "opencode",
            Self::Cursor => "cursor",
            Self::Muse => "muse",
            Self::Pi => "pi",
            Self::Omo => "omo",
            Self::Mhc => "mhc",
            Self::AcpRegistry { .. } => "acpRegistry",
        }
    }
}

/// Engine settings for a thread, with v1 `OrchestrationV2AppThread` field names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct EngineConfig {
    /// Additional user-selected working directories for this thread, on the engine host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub additional_workspace_roots: Option<Vec<String>>,
    pub provider_instance_id: ProviderInstanceId,
    pub model_selection: ModelSelection,
    pub runtime_mode: RuntimeMode,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ProviderInteractionMode")]
    pub interaction_mode: Option<ProviderInteractionMode>,
    pub cwd: String,
}

impl EngineConfig {
    /// Initial settings for a thread running in one primary folder.
    pub fn new(model_selection: ModelSelection, runtime_mode: RuntimeMode, cwd: String) -> Self {
        Self {
            provider_instance_id: model_selection.instance_id.clone(),
            model_selection,
            runtime_mode,
            cwd,
            interaction_mode: None,
            additional_workspace_roots: None,
        }
    }
}

/// Last seen engine session pointer (Codex threadId). Not the thread's identity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct EngineRef {
    pub driver: EngineDriver,
    pub id: String,
}

crate::open_enum! {
    /// Card status shown in lists and the inbox.
    pub enum ThreadStatus {
    Idle => "idle",
    Queued => "queued",
    Running => "running",
    NeedsYou => "needs_you",
    Failed => "failed",
    }
}

crate::open_enum! {
    /// What kind of human step a request needs.
    pub enum RequestKind {
    Approval => "approval",
    Question => "question",
    Signin => "signin",
    /// A run settled as `unknown` waits for a person to choose resend or drop.
    Resend => "resend",
    /// A choice among options (v1 `goat_decision_request`). Silence never approves.
    Decision => "decision",
    /// A secret or one-time code the person types (Paper I3, v1 `SecretRequestCard`); the request
    /// carries [crate::RequestSecret]. Listed and counted in the inbox (owner O-3).
    Secret => "secret",
    /// An agent asks a person to finish a step on its browser tab or desktop (lane P3-V stage 0,
    /// v1 `PreviewHandoffs.ts`); the request carries [crate::RequestHandoff]. Counted, listed and
    /// docked like `signin` (owner decision 2026-11-29: a separate kind, since it reads differently).
    Handoff => "handoff",
    /// The engine hit a usage limit (v1 `ChannelTaskNeedsYouKind` `usage_limit`,
    /// channelWorkerObservation.ts:44-75). Shown only on the bot's needs-you strip: no attention
    /// event, no notification, not in `openAsks` (docs/structure/71 section 1). Lane E opens it as a
    /// thread-level request (`runId` null) from `EngineEvent::UsageLimited` and closes it
    /// `withdrawn` when the limit clears.
    UsageLimit => "usage_limit",
    }
}

/// The open human request summarised on the card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NeedsYou {
    pub kind: RequestKind,
    /// At most [NEEDS_YOU_SUMMARY_MAX_CHARS] characters.
    pub summary: String,
}

/// When a request has no `expiresAt`, a typed chat approval may answer it for this long after it
/// opened (`openedAt`).
pub const CHAT_APPROVAL_WINDOW_MS: i64 = 10 * 60 * 1000;

/// The approval card a person saw when they typed a short approval ("yes", "승인") or denial
/// ("no", "거절") into the composer (`send_chat_approval`). The host compares every field with
/// its own open request inside the thread's actor and refuses on any difference, so a card that
/// changed, was replaced or expired between render and send is never answered from chat.
///
/// - `approvalContentHash`: `"sha256:"` + lowercase hex SHA-256 of the UTF-8 JSON array
///   `[requestId, kind, summary, context ?? "", itemId ?? "", expiresAt ?? ""]` (compact JSON,
///   as `JSON.stringify` writes it).
/// - `cardRevision`: the request's `openedAt` in Unix milliseconds (floor).
/// - `expiresAtMs`: `expiresAt` in Unix milliseconds, or `openedAt` plus
///   [CHAT_APPROVAL_WINDOW_MS] when the request has none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChatApprovalTargetBinding {
    pub request_id: crate::ids::RequestId,
    #[schemars(length(min = 1, max = 128))]
    pub approval_content_hash: String,
    pub card_revision: u64,
    pub expires_at_ms: i64,
}

/// Derived by the store from local child cards (goat2 9f5e8d8), policy derived from v1: all five
/// counts are wire-only, rebuilt from the index at open and recomputed when a child card is
/// published; the parent is republished only when its counts change, and all five are stripped
/// from persisted cards, checkpoints and the index. Remote children are excluded; archived children remain in total
/// and in done/failed for recorded terminal outcomes, but not running or needs_you.
/// Running means an active run; needs_you means open asks plus resends > 0 (not usage limits),
/// and can overlap running. Done requires no active run or queued inputs and a completed
/// latest outcome; failed requires no active run and a failed latest outcome. Interrupted,
/// stopped by person, unknown and absent outcomes contribute only to total.
/// The parent log's child.started/reported lines remain the bot's record, used by the host for
/// unreported children (Fold.runningChildIds), including restart reporting; they do not count here.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChildCounts {
    pub running: u32,
    pub total: u32,
    #[serde(default, skip_serializing_if = "is_zero")]
    #[ts(optional, as = "Option<u32>")]
    pub needs_you: u32,
    #[serde(default, skip_serializing_if = "is_zero")]
    #[ts(optional, as = "Option<u32>")]
    pub failed: u32,
    #[serde(default, skip_serializing_if = "is_zero")]
    #[ts(optional, as = "Option<u32>")]
    pub done: u32,
}

crate::open_enum! {
    /// How a message sent while a run is active is handled by default.
    pub enum FollowUpMode => FollowUpModeKnown {
    /// Mix into the current run at the next tool/model boundary (human and worker threads).
    Steer => "steer",
    /// Start a new run after the current one, one by one (bot threads).
    Followup => "followup",
    /// Merge inputs that arrive within [crate::limits::COLLECT_WINDOW_MS] into the next run.
    Collect => "collect",
    }
}

crate::open_enum! {
    /// Workspace mode (v1 environment.ts:65 @ 916b5ccc1b2).
    pub enum ThreadEnvMode => ThreadEnvModeKnown {
        Local => "local",
        Worktree => "worktree",
    }
}
crate::open_enum! {
    /// State of workspace preparation.
    pub enum WorktreePreparation => WorktreePreparationKnown {
        Ready => "ready",
        Preparing => "preparing",
        Failed => "failed",
    }
}
crate::open_enum! {
    /// Explicit settlement override.
    pub enum SettledOverride => SettledOverrideKnown {
        Settled => "settled",
        Active => "active",
    }
}
crate::open_enum! {
    /// Origin of the title; v1 titleRenamed true maps to person.
    pub enum TitleSource => TitleSourceKnown {
        Auto => "auto",
        Person => "person",
        Agent => "agent",
    }
}

/// Workspace from PRD part5/worktree.md section 2. Engine cwd is worktreePath ?? root.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadWorkspace {
    pub mode: ThreadEnvMode,
    pub root: String,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub worktree_path: Option<String>,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub branch: Option<String>,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub base_ref: Option<String>,
    pub managed: bool,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<WorktreePreparation>")]
    pub preparation: Option<WorktreePreparation>,
    /// Optional display context for an explicit worktree path (GOAT 2).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::WorkspaceNote")]
    pub note: Option<crate::WorkspaceNote>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub repository: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub same_repository: Option<bool>,
}

/// Origin of a fork (v1 orchestrationV2.ts:447 @ 916b5ccc1b2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ForkedFrom {
    pub thread_id: ThreadId,
    /// GOAT 2 addition: the source card epoch at fork time. Absence means unknown; history
    /// readers must not match an unknown epoch using only threadId and seq.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "Epoch")]
    pub epoch: Option<Epoch>,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub seq: u64,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<RunId>")]
    pub run_id: Option<RunId>,
}

/// A merge source identifies an exact log generation and stable run boundary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MergeBackSource {
    pub thread_id: ThreadId,
    pub epoch: Epoch,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub seq: u64,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<RunId>")]
    pub run_id: Option<RunId>,
}

crate::open_enum! {
    /// Latest finished run outcome, including an explicit person stop.
    pub enum LatestRunOutcome {
        Completed => "completed",
        Failed => "failed",
        Interrupted => "interrupted",
        StoppedByPerson => "stopped_by_person",
        /// Stopped because the bot's tools were narrowed (`run.finished` `stoppedBy:
        /// "tools_changed"`); [ThreadCard::latest_run_reason] says so in words.
        ToolsChanged => "tools_changed",
        KnownUnknown => "unknown",
    }
}

crate::open_enum! {
    /// Reason the thread actor stopped writing.
    pub enum FenceReason {
        LogWriteFailed => "log_write_failed",
    }
}

/// In-memory thread write fence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadFence {
    pub at: crate::IsoDateTime,
    pub reason: FenceReason,
}

crate::open_enum! {
    /// [ProviderWait::state].
    pub enum ProviderWaitState {
        /// The engine said it is retrying the provider (Codex `error` with `willRetry`, Claude
        /// `api_retry`); `failure` and `retry` say why and which attempt.
        Retrying => "retrying",
        /// No event from the engine for a while, with no tool, approval or background task
        /// pending: the model may never answer. Stop still works; nothing else happens.
        Silent => "silent",
        /// The host's wait ran out (per-cause budget, or silence after a connection retry): the
        /// run was stopped and failed with `failure`. Offer Retry and Change model.
        Exhausted => "exhausted",
    }
}

/// [ThreadCard::provider_wait]: the active run waits on its model (P0 2026-12-03 "A turn waits
/// forever when the model never answers"; GOAT 1 `ProviderRetryStallWatch.ts`,
/// `CodexAdapterV2.ts:4121` @ 916b5ccc1b2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderWait {
    pub state: ProviderWaitState,
    /// The run that waits (or, for `exhausted`, the run that failed).
    pub run_id: RunId,
    /// The cause: the provider's failure the engine is retrying, or the failure the run ended
    /// with. Absent for `silent`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub failure: Option<crate::ProviderFailure>,
    /// The engine's attempt (and its limit when it has one). Absent for `silent`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub retry: Option<crate::ProviderRetry>,
    /// When this wait began (the first retry signal, or the last engine event before silence).
    pub since: crate::IsoDateTime,
    /// When the engine's next attempt is due, when it said so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub next_retry_at: Option<crate::IsoDateTime>,
    /// When the host gives up on this wait unless the model answers (absent for `exhausted`,
    /// and for `silent`, which only informs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub gives_up_at: Option<crate::IsoDateTime>,
}

crate::open_enum! {
    /// [RunStartHold::reason]: why a queued run start waits for an active native turn to clear
    /// (GOAT 1 `RunStartHoldReactor.ts`).
    pub enum RunStartHoldReason {
        UnownedTurn => "unowned_turn",
        RestartSurvivor => "restart_survivor",
    }
}

/// [ThreadCard::start_hold]: a queued start waits behind an active native turn in the engine
/// (GOAT 1 `RunStartHold.ts`, `RunStartHoldReactor.ts`). In memory only: cleared when the held
/// turn begins or finishes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RunStartHold {
    pub run_id: RunId,
    pub reason: RunStartHoldReason,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub native_turn_id: Option<String>,
}

/// [ThreadCard::run_stop]: an interrupt/stop was requested for an active run and is waiting for
/// the engine turn to settle (GOAT 1 `Orchestrator.ts` `run_interrupt_request`). In memory only:
/// cleared when the run finishes or the session exits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RunStopState {
    pub run_id: RunId,
    pub requested_at: crate::IsoDateTime,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::IsoDateTime")]
    pub unresponsive_at: Option<crate::IsoDateTime>,
    pub background: bool,
}

/// [ThreadCard::handoff_pending]: the pending move's handoff id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HandoffPending {
    pub context_handoff_id: crate::ids::ContextHandoffId,
}

/// Checkout placement read in memory by the owning host, never stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CardCheckout {
    /// Main checkout root, absent when the folder is outside a git work tree.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub main_root: Option<String>,
}

/// One row per thread. Every text field is bounded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadCard {
    /// Runtime-only availability of promoting a queued input into the active turn.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub can_promote_to_steer: Option<bool>,
    /// Active host-managed background processes (`process.run`) owned by this thread.
    /// In memory only (never persisted to card.json or the index); absent when empty.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "Vec<BackgroundProcessSummary>")]
    pub active_background_processes: Option<Vec<BackgroundProcessSummary>>,
    /// Whether a non-compaction user input is known to have reached the engine. `false` means
    /// the known history has none; absent means the card predates this projection (it is not
    /// backfilled), the thread was imported or forked, or it cannot be reconstructed. Absence is
    /// not an empty conversation.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub has_delivered_conversation: Option<bool>,
    /// The latest provider goal, absent after it is cleared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub goal: Option<ProviderGoal>,
    /// Effective host-projected mode; not a durable thread setting.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(as = "ProviderInteractionMode")]
    #[schemars(with = "ProviderInteractionMode")]
    pub interaction_mode: Option<ProviderInteractionMode>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "TitleRegeneration")]
    pub title_regeneration: Option<TitleRegeneration>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "LastTitleRegeneration")]
    pub last_title_regeneration: Option<LastTitleRegeneration>,
    /// Wire-only origin set by a forwarding host; absent means this host. Never stored.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::MachineRef")]
    pub machine: Option<crate::MachineRef>,
    /// Wire-only. Never written to card.json, a checkpoint, goat.jsonl or the card index (the
    /// store strips it). The host publishes it (lane E, goat2 49a5cb333fc): after a failed log
    /// write it republishes the card at the same `cardSeq` with `fenced` set, and every later
    /// cards snapshot (resume and overflow catch-up included) carries it until the host restarts.
    ///
    /// Contract for the host: set it only when the thread actor trips its fence after a failed
    /// log write. The fence lives in memory, so a host restart clears it. Tripping writes
    /// nothing, so cardSeq does not move: republish the card at the same cardSeq (like the
    /// read-state refresh, CardUpdate::Refreshed) and include fenced in every later snapshot
    /// until restart.
    ///
    /// Contract for clients: replace a card that arrives at the same cardSeq; the cards resume
    /// cursor stays at the last written cardSeq. While fenced is present, show the thread as
    /// stopped and drop its live run, queue and starting rows. The card's other fields reflect
    /// the last written state.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ThreadFence")]
    pub fenced: Option<ThreadFence>,
    /// The active run waits on its model ([ProviderWait]). In memory only, as `fenced`: never
    /// written to card.json or the index, served on every published card while it lasts, and
    /// the card is republished at the same cardSeq when it changes (clients replace it). Cleared
    /// when the model answers or the run ends (`exhausted` stays until the next run starts) and by
    /// a host restart. Absent when none; null is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ProviderWait")]
    pub provider_wait: Option<ProviderWait>,
    /// A queued start waits behind an active native turn ([RunStartHold]). In memory only, as
    /// `fenced` and `providerWait`: never persisted to disk, overlaid when served, and cleared when
    /// the run starts or finishes. Absent when none; null is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "RunStartHold")]
    pub start_hold: Option<RunStartHold>,
    /// An interrupt/stop was requested for an active run ([RunStopState]). In memory only, as
    /// `fenced` and `providerWait`: never persisted to disk, overlaid when served, and cleared when
    /// the run finishes or the session exits. Absent when none; null is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "RunStopState")]
    pub run_stop: Option<RunStopState>,
    /// The repository the thread's workspace belongs to, as the sidebar groups projects across
    /// machines: GOAT 1's repository grouping key (`origin.canonicalKey ?? canonicalKey` of the
    /// folder's [crate::RepositoryIdentity], v1 `repositoryGroupingKeyOf`, environment.ts:428-430;
    /// projectGrouping.ts:120-167 @ 916b5ccc1b2), a normalized remote such as
    /// `github.com/owner/repo`, never a remote URL or its credentials. The owning host derives it
    /// from the workspace root (else the engine cwd), serves it on every published card, and
    /// persists the last confirmed value in `card.json`, the card index, and checkpoints so
    /// deleted worktrees keep their repository identity across restarts. A client on another
    /// machine matches it against its own projects' repository identities, since a relayed card's
    /// `projectId` names a project on the owning machine. Absent when the folder has no git
    /// remote, is not known yet, or the card comes from an older host; null is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub repository_key: Option<String>,
    /// Root commit SHA (`git rev-list --max-parents=0 --first-parent HEAD`, lowercase 40-hex) of
    /// the thread's non-shallow git repository, used as a guarded 2nd-tier grouping key when no
    /// remote identity is configured. Persisted alongside `repository_key` so deleted worktrees
    /// retain identity across restarts. Absent for shallow/unborn/non-git folders or older hosts;
    /// null and non-40-hex values are invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_root_commit_sha"
    )]
    #[ts(optional)]
    #[schemars(with = "String", regex(pattern = r"^[0-9a-f]{40}$"))]
    pub root_commit_sha: Option<String>,
    /// Checkout read by the owning host and persisted with the card so deleted worktrees retain
    /// their last-known checkout placement across restarts.
    /// An empty object means the folder exists outside a git work tree.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "CardCheckout")]
    pub checkout: Option<CardCheckout>,
    /// A provider move whose handoff has not settled (G16): derived from `Fold.pendingHandoff`,
    /// persisted with the card so the host finds every pending handoff at start without reading
    /// folds. Absent when none; null is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "HandoffPending")]
    pub handoff_pending: Option<HandoffPending>,
    pub id: ThreadId,
    pub kind: ThreadKind,
    /// At most [CARD_TITLE_MAX_CHARS] characters.
    pub title: String,
    /// Card index column for lookups by project.
    pub project_id: Option<ProjectId>,
    pub bot_id: Option<BotId>,
    /// For forks, `forkedFrom` records lineage for merge-back; `parent` controls child admission,
    /// the child budget and a bot parent's worker brief.
    pub parent: Option<ParentRef>,
    /// Who launched this thread (`thread.launch`, remote `task.create`, `ssh.thread_launch`,
    /// or promotion; v1 `OrchestrationV2ThreadLauncher`, `orchestrationV2.ts:193`).
    /// Distinct from `parent` (local `task.create` / `thread.start` subagent lineage).
    /// Absent when started directly by a person or for local subagents; null is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::LaunchLineage")]
    pub launched_by: Option<crate::LaunchLineage>,
    /// Sidebar only. Absent follows launch lineage, null forces top level, an ID groups
    /// this thread under another thread on the same machine. Does not confer ownership.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present_nullable_thread_id",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<crate::ProjectText>")]
    pub organized_parent_thread_id: Option<Option<ThreadId>>,
    /// What the bot that started this thread dispatched it for ([BotWorkKind]), recorded once by
    /// the host when the thread is created (`thread.created` `botWorkKind`) and never changed.
    /// Set only on threads a bot's thread started or launched (a registered bot's session thread,
    /// or a thread that itself carries a kind; a card's `botId` alone does not count): the bot's
    /// `botWorkKind` argument, else GOAT 1's rule (a worktree outside Scratch is `coding`,
    /// anything else `general`). Absent-only; null is invalid. Absent means not a bot's work, or
    /// unknown on a card created before S1b or relayed from an older host; a client never counts
    /// an absent kind as coding. Whether the thread runs is `activeRunId`, never `status`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "BotWorkKind")]
    pub bot_work_kind: Option<BotWorkKind>,
    /// The main thread for a side chat (v1 `sideChatOf`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub side_chat_of: Option<ThreadId>,
    pub engine: EngineConfig,
    /// Effective thread working directory, populated by the host store. Absent-only; null is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub effective_cwd: Option<String>,
    pub engine_ref: Option<EngineRef>,
    pub status: ThreadStatus,
    pub needs_you: Option<NeedsYou>,
    /// Active run for per-row lifecycle, absent-only. A child with status `needs_you` and an
    /// active run is still running; `latestRunOutcome` describes only the last finished run.
    ///
    /// Populated by the store since goat2 9c135e0: set from Fold.activeRunId in refresh_counts
    /// (also when a card is loaded, so cached and old cards are corrected), present while a run is
    /// active (including `needs_you` mid-run), cleared by restart settlement. So on a card a
    /// current host serves, absence means no active run. On a relayed card (`machine` is set)
    /// absence is unknown: MeshHello carries no protocol bump or capability for this field, so a
    /// client cannot tell whether the originating machine's store sets it.
    ///
    /// Persisted in card.json and checkpoints (not wire-only). Once populated, the store
    /// recomputes it on every load, so a stale stored value does not survive, and run start
    /// and end republish the card, so the cards stream carries it.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "RunId")]
    pub active_run_id: Option<RunId>,
    /// The confirmed pause that can still be continued in this session.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "RunId")]
    pub persistence_paused_run_id: Option<RunId>,
    /// When the run in `activeRunId` started (C5-25, lane F: the live "Working 3m" on lists): the
    /// `run.started` line's `at`, copied from `Fold.activeRunStartedAt` like `activeRunId`, and
    /// cleared with it. Absent-only; null is invalid. Absent while a run is active means unknown:
    /// a store before lane A's fold of this field, an active run resumed from a checkpoint written
    /// before it, or a relayed card (as for `activeRunId`). A client then shows plain "Working".
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::IsoDateTime")]
    pub active_run_started_at: Option<crate::IsoDateTime>,
    /// When the thread was created (C5-34, M-B for the mobile list's ordering fallback and side
    /// chats; v1 thread shell `createdAt`, orchestrationV2.ts:2052 @916b5ccc1b2): the
    /// `thread.created` line's `at`, set once by the store's fold and never changed.
    /// Absent-only; null is invalid. Absent means unknown, and may stay so: a thread whose card
    /// was folded before lane A's fold of this field is not backfilled (the store keeps a valid
    /// `card.json` and folds only the lines after it, and a compacted log replays from its
    /// checkpoint), and neither is a `thread.created` line whose `at` is not a valid timestamp
    /// or a card relayed from an older host. A client then falls back to `lastActivityAt` or
    /// `updatedAt`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::IsoDateTime")]
    pub created_at: Option<crate::IsoDateTime>,
    /// When the person's side of the thread last changed (C5-34, M-B; v1 `latestUserMessageAt`,
    /// orchestrationV2.ts:2035 @916b5ccc1b2, the `updated_at` of the newest user-role message,
    /// ProjectionShellThreadRows.ts:288-296, which counted wakes and agent messages too and moved
    /// when a queued message was edited): the `at` of the newest `input.accepted` line from any
    /// source (the person, a child's result or the system) or `input.changed` line that replaces
    /// a queued input's text. Cancelling or delivering an input does not move it. Absent-only; null
    /// is invalid. Absent means no input yet, or unknown on a card folded before lane A's fold of
    /// this field (not backfilled, as for `createdAt`) or relayed from an older host. v1 left out
    /// its idle-compaction message; v1's person-only `latestUserAuthoredMessageAt` has no GOAT 2
    /// field.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::IsoDateTime")]
    pub latest_user_message_at: Option<crate::IsoDateTime>,
    /// Start of the last answer, at most [CARD_EXCERPT_MAX_CHARS] characters (v1
    /// `latestAnswerExcerpt`).
    pub latest_answer_excerpt: String,
    pub children: ChildCounts,
    pub follow_up_mode: FollowUpMode,
    /// v1 `archivedAt`: when the thread was archived (`thread.changed {archivedAt}`), else `null`.
    /// Archived cards stay in the index.
    pub archived_at: Option<String>,
    /// v1 `pinnedAt` (orchestrationV2.ts:474): when the thread was pinned (`thread.changed
    /// {pinnedAt}`), RFC 3339 UTC; omitted when not pinned. Host state, not UI state (owner).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub pinned_at: Option<String>,
    /// v1 `pinOrderKey` (orchestrationV2.ts:476): the client's sort key for the pinned section
    /// (drag order); omitted when unset. Cleared on unpin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub pin_order_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub workspace: Option<ThreadWorkspace>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub snoozed_until: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub snoozed_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub settled_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub unsettled_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub settled_override: Option<SettledOverride>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub auto_settle_disabled_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub forked_from: Option<ForkedFrom>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub title_source: Option<TitleSource>,
    /// Oldest counted open ask or resend, absent when any counted request has an unknown opening
    /// time. An absent derived value is unknown when a card predates these fields. Consumers must
    /// choose a conservative fallback, not infer no open request. P5-T keeps the request visible.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::rfc3339_opt"
    )]
    #[ts(optional = nullable, as = "Option<String>")]
    #[schemars(with = "Option<String>")]
    pub needs_you_at: Option<String>,
    /// Maximum time of a user input or run start/finish. Absent is unknown, not no activity;
    /// P5-T falls back to updatedAt on older cached cards.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::rfc3339_opt"
    )]
    #[ts(optional = nullable, as = "Option<String>")]
    #[schemars(with = "Option<String>")]
    pub last_activity_at: Option<String>,
    /// Time of the last run.finished. Restart settlement uses restart time, not crash time.
    /// Absent is unknown, not no failed run; P5-T does not failure-wake on an absent value.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::rfc3339_opt"
    )]
    #[ts(optional = nullable, as = "Option<String>")]
    #[schemars(with = "Option<String>")]
    pub latest_run_completed_at: Option<String>,
    /// Outcome of the last finished run. Absent on old cached cards or before a run finishes;
    /// absent means unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub latest_run_outcome: Option<LatestRunOutcome>,
    /// The last finished run's `run.finished` reason, at most [LATEST_RUN_REASON_MAX_CHARS]
    /// characters; absent when it had none (or on cards folded before this field).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub latest_run_reason: Option<String>,
    /// Last snooze wake time, host-written through thread.changed. The host stamps it on unsnooze,
    /// pinning a snoozed thread, mark-unread clearing an expired snooze, and when the snooze timer
    /// fires; a timer wake writes the expired snoozedUntil, keeping v1's inactivity math unchanged.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::rfc3339_opt"
    )]
    #[ts(optional = nullable, as = "Option<String>")]
    #[schemars(with = "Option<String>")]
    pub last_snooze_wake_at: Option<String>,
    /// RFC 3339 UTC timestamp.
    pub updated_at: String,
    /// Generation of this thread's `goat.jsonl`.
    pub epoch: Epoch,
    /// Last `goat.jsonl` seq folded into this card, at most [crate::limits::MAX_SAFE_WIRE_INTEGER].
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub applied_seq: u64,
    /// Card index global sequence, the `subscribeCards` cursor, at most
    /// [crate::limits::MAX_SAFE_WIRE_INTEGER]. On a card with `machine` set (R-D), the host's seq in that
    /// machine's projection: it never moves the local cursor.
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub card_seq: u64,
    /// Open requests that need a person (`fold.openRequests` except kind `resend`), folded by the
    /// store. Omitted when 0.
    #[serde(default, skip_serializing_if = "is_zero")]
    #[ts(as = "Option<u32>", optional)]
    pub open_asks: u32,
    /// Derived by the host when it serves a card: the thread's last item not from the person is
    /// newer than the `lastReadSeq` that `mark_read` keeps in `~/.goat2/ui-state.json`. Read state
    /// is UI state, not thread history (PRD model.md, storage.md): the store never sets it, so it
    /// is never written to `card.json` or `goat.jsonl` and is not part of the frozen format.
    /// Omitted when false.
    #[serde(default, skip_serializing_if = "is_false")]
    #[ts(as = "Option<bool>", optional)]
    pub unread: bool,
    /// Host-derived active timer snooze wake timestamp (RFC 3339 UTC). Set when the host's
    /// snooze timer retires an expired snooze; cleared when `mark_read` advances `lastReadSeq`
    /// past the wake seq, when a person replies, or when the thread is snoozed, settled,
    /// archived, or pinned at/after the wake. Manual unsnooze never sets `woke_at`. Derived by
    /// the host from `~/.goat2/ui-state.json` on serve, never written to `card.json` or
    /// `goat.jsonl`. Omitted when None.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::rfc3339_opt"
    )]
    #[ts(optional = nullable, as = "Option<String>")]
    #[schemars(with = "Option<String>")]
    pub woke_at: Option<String>,
    /// The last finished run's token usage (v1 provider thread `contextUsage`), folded from
    /// `run.finished.tokenUsage`; a run without one keeps the previous value. Live numbers during a
    /// run arrive as the non-stored `thread_usage` frame.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub context_usage: Option<Box<crate::ThreadTokenUsageSnapshot>>,
    /// Open `resend` requests (a run waiting for the person's resend or drop), the complement of
    /// `openAsks` for the inbox and rail count (owner O-2: listed and counted, still outside
    /// `openAsks`). Omitted when 0; folded by the store with `openAsks`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub open_resends: Option<u32>,
    /// Wire-only compact linked pull requests and watch state projected by the host (`serve_card`).
    /// Absent when empty; null is invalid. Never written to `card.json`, checkpoints, `goat.jsonl`
    /// or `cards.sqlite` (the store strips it).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::forge::card_pull_requests_serde"
    )]
    #[ts(optional, as = "Option<Vec<crate::ThreadCardPullRequest>>")]
    #[schemars(with = "Vec<crate::ThreadCardPullRequest>", length(max = 32))]
    pub pull_requests: Option<Vec<crate::ThreadCardPullRequest>>,
    /// Wire-only. True when the latest finished run answered a non-terminal background progress
    /// wake (such as a PR watch update while the watch remains active) with no human steer (v1
    /// `latestRunBackgroundWake`, `threadShellProjection.ts:528-543` @ `064e2b2814d`). Feeds
    /// desktop notifications' 5 s completion grace window. Omitted when false; stripped by store.
    #[serde(default, skip_serializing_if = "is_false")]
    #[ts(as = "Option<bool>", optional)]
    pub background_wake: bool,
    /// Wire-only. True while the thread's input queue is held (paused). Projected by `serve_card`
    /// from the host's durable queue hold store; omitted when false and stripped by the store.
    #[serde(default, skip_serializing_if = "is_false")]
    #[ts(as = "Option<bool>", optional)]
    pub queue_held: bool,
    /// Wire-only. Monotonic queue revision for optimistic CAS (`expectedQueueRevision`). Projected
    /// by `serve_card`; omitted when None and stripped by the store.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_nonnull"
    )]
    #[ts(optional, type = "number")]
    #[schemars(with = "u64")]
    pub queue_revision: Option<u64>,
    /// Wire-only. True when context usage is at or above the 65% pre-compaction context fork
    /// threshold. Projected by `serve_card`; omitted when false and stripped by the store.
    #[serde(default, skip_serializing_if = "is_false")]
    #[ts(as = "Option<bool>", optional)]
    pub pre_compaction_recommended: bool,
    /// B-08: how far this thread's runs may reach ([crate::bot_api::ExecutionFence]). Durable,
    /// written by the host with `thread.changed` when an external API call starts the thread, and
    /// sticky: the fold never lowers it. Absent = none.
    #[serde(
        default,
        skip_serializing_if = "crate::bot_api::ExecutionFence::is_none"
    )]
    #[ts(optional, as = "Option<crate::bot_api::ExecutionFence>")]
    pub execution_fence: crate::bot_api::ExecutionFence,
    /// B-08: the external bot API call that started this thread, checked again at every API check
    /// point ([crate::bot_api::BotApiOriginStamp]). Durable, written by the host only. Absent for
    /// every other thread.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub bot_api_origin: Option<crate::bot_api::BotApiOriginStamp>,
    /// Wire-only. The bot thread's B-13 1-hour cache policy as this host process runs it
    /// ([crate::CacheKeepWarmStatus]). Projected by `serve_card`; omitted when None and stripped by
    /// the store.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cache_keep_warm: Option<crate::CacheKeepWarmStatus>,
}

/// `threads/<threadId>/card.json`: `{"v":1,"card":ThreadCard,"fold":Fold}`, replaced atomically. `v` is
/// [crate::limits::CARD_FILE_PENDING_HANDOFF_VERSION] (2) while the fold holds a pending handoff
/// ([CardFile::version_for]; C5-24). A card with a goal uses
/// [crate::limits::CARD_FILE_GOAL_VERSION]; the card index row stores the same document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CardFile {
    pub v: u32,
    pub card: ThreadCard,
    pub fold: Fold,
}

impl CardFile {
    /// A card file at [CardFile::version_for_card] its card and fold.
    pub fn new(card: ThreadCard, fold: Fold) -> Self {
        Self {
            v: Self::version_for_card(&card, &fold),
            card,
            fold,
        }
    }

    /// `v` for a card file holding this fold: [crate::limits::CARD_FILE_BRANCH_VERSION] while
    /// branch state is present, else [crate::limits::CARD_FILE_PENDING_HANDOFF_VERSION] while a
    /// handoff is pending, else [crate::limits::CARD_FILE_FORMAT_VERSION].
    pub fn version_for(fold: &Fold) -> u32 {
        if fold.branch_state.is_some() {
            crate::limits::CARD_FILE_BRANCH_VERSION
        } else if fold.pending_handoff.is_some() {
            crate::limits::CARD_FILE_PENDING_HANDOFF_VERSION
        } else {
            crate::limits::CARD_FILE_FORMAT_VERSION
        }
    }

    /// Version a cached card and its fold: branch state (v4) wins over goal (v3), pending handoff
    /// (v2), and baseline (v1).
    pub fn version_for_card(card: &ThreadCard, fold: &Fold) -> u32 {
        if fold.branch_state.is_some() {
            crate::limits::CARD_FILE_BRANCH_VERSION
        } else if card.goal.is_some() {
            crate::limits::CARD_FILE_GOAL_VERSION
        } else {
            Self::version_for(fold)
        }
    }
}

/// A text field above its bound.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LimitViolation {
    pub field: &'static str,
    pub max: usize,
    pub actual: usize,
}

impl std::fmt::Display for LimitViolation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} has {} characters, limit {}",
            self.field, self.actual, self.max
        )
    }
}

impl std::error::Error for LimitViolation {}

fn check_chars(field: &'static str, value: &str, max: usize) -> Result<(), LimitViolation> {
    let actual = value.chars().count();
    if actual > max {
        Err(LimitViolation { field, max, actual })
    } else {
        Ok(())
    }
}

impl ThreadCard {
    /// Resolve the thread's effective working directory:
    /// - For a worktree-mode thread, returns its `worktree_path` only once preparation is ready
    ///   (or legacy `None`); a preparing, failed, or pathless worktree never falls back to
    ///   `workspace.root` or `engine.cwd` (returns `""`).
    /// - For non-worktree threads, returns `worktree_path` (if set), `workspace.root`, or
    ///   `engine.cwd`, in that order.
    pub fn resolved_cwd(&self) -> &str {
        if let Some(workspace) = &self.workspace {
            if workspace.mode == ThreadEnvMode::Worktree {
                if matches!(
                    workspace.preparation,
                    Some(WorktreePreparation::Preparing | WorktreePreparation::Failed)
                ) {
                    return "";
                }
                return workspace
                    .worktree_path
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("");
            }
            if let Some(wt) = workspace
                .worktree_path
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                return wt;
            }
            let root = workspace.root.trim();
            if !root.is_empty() {
                return root;
            }
        }
        self.engine.cwd.trim()
    }

    pub fn resolved_cwd_option(&self) -> Option<String> {
        let cwd = self.resolved_cwd();
        (!cwd.is_empty()).then(|| cwd.to_owned())
    }

    /// Check every bounded text field. Writers clamp with [crate::text::clamp_chars] first.
    pub fn check_limits(&self) -> Result<(), LimitViolation> {
        check_chars("title", &self.title, CARD_TITLE_MAX_CHARS)?;
        check_chars(
            "latestAnswerExcerpt",
            &self.latest_answer_excerpt,
            CARD_EXCERPT_MAX_CHARS,
        )?;
        if let Some(reason) = &self.latest_run_reason {
            check_chars("latestRunReason", reason, LATEST_RUN_REASON_MAX_CHARS)?;
        }
        if let Some(needs_you) = &self.needs_you {
            check_chars(
                "needsYou.summary",
                &needs_you.summary,
                NEEDS_YOU_SUMMARY_MAX_CHARS,
            )?;
        }
        Ok(())
    }
}

fn present_root_commit_sha<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<String>, D::Error> {
    let value = String::deserialize(d)?;
    if value.len() != 40
        || !value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(serde::de::Error::custom(
            "rootCommitSha must be a 40-char lowercase hex SHA",
        ));
    }
    Ok(Some(value))
}

fn is_zero(v: &u32) -> bool {
    *v == 0
}
fn is_false(v: &bool) -> bool {
    !*v
}
