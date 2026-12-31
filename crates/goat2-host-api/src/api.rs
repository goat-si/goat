//! The host's internal API: what the MCP and WebSocket modules call, implemented by the core.
//!
//! Keeping this seam narrow lets `mcp/` and `ws/` be built and tested against a test double,
//! and lets the core change without touching the transports.

pub mod child_options;
pub mod commands;
pub mod envelope;
mod mailbox_args;
mod mcp_args;
mod mcp_call_args;
mod mcp_model_target;
mod remote_mcp_args;
mod reply_inbox;
mod run_watch;

use std::sync::Arc;

use goat2_contracts::{
    Epoch, ItemId, LogLine, ResetReason, RunId, ThreadCard, ThreadId, ThreadKind,
};
use serde::{Deserialize, Serialize};

pub use commands::{
    AgentSurfaceErrorCode, BotProfile, Command, CommandError, CommandReply, CommandValue, Reason,
    Refusal, command_error, is_command,
};
pub use envelope::{
    CellAbortBlockedCall, CellAbortSummary, ErrorCode, Handoff, HandoffApproval, NextCall,
    SurfaceError, SurfaceResult, drop_one_time_invite,
};
pub use mailbox_args::*;
pub use mcp_args::*;
pub use mcp_call_args::{
    THREAD_STATUS_BATCH_MAX, ThreadStatusCall, ThreadStatusCallArgs, ThreadStatusItem,
};
pub use mcp_model_target::{
    LAUNCH_MODEL_EXAMPLE, LaunchModelSelection, SET_MODEL_EXAMPLE, TASK_TARGET_EXAMPLE,
    TaskCreateTarget, ThreadModelSelectionPatch, model_shape_hint, with_model_shape_hint,
};
pub use remote_mcp_args::RemoteMcpHttpError;
pub use reply_inbox::{
    BadCursor, InboxFull, InboxWatch, REPLY_INBOX_MAX_CALLERS, REPLY_INBOX_MAX_DELIVERIES,
    REPLY_INBOX_MAX_PENDING, REPLY_INBOX_MAX_READ, REPLY_INBOX_TTL_MS, ReplyInbox,
};
pub use run_watch::{
    ReplyEnd, ReplyItem, ReplyWaitState, ReplyWatch, RunWatch, replies_snapshot, run_watch_reply,
};

/// `terminal.list` arguments (v1 `AgentTerminalEmptyInput`, agentTerminal.ts:5).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TerminalListArgs {}

/// `terminal.read` arguments (v1 `AgentTerminalReadInput`, agentTerminal.ts:8).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TerminalReadArgs {
    pub handle: String,
    pub cursor: Option<String>,
    pub max_bytes: Option<u32>,
}

/// `terminal.open` arguments (v1 `withClientRequestId(AgentTerminalEmptyInput)`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TerminalOpenArgs {
    pub client_request_id: String,
}

/// `terminal.write` arguments (v1 `withClientRequestId(AgentTerminalWriteInput)`).
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TerminalWriteArgs {
    pub handle: String,
    pub data: String,
    pub client_request_id: String,
}

impl std::fmt::Debug for TerminalWriteArgs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TerminalWriteArgs")
            .field("handle", &"<handle>")
            .field("data_bytes", &self.data.len())
            .field("client_request_id", &self.client_request_id)
            .finish()
    }
}

/// `terminal.clear` / `terminal.restart` / `terminal.close` arguments
/// (v1 `withClientRequestId(AgentTerminalHandleInput)`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TerminalHandleKeyedArgs {
    pub handle: String,
    pub client_request_id: String,
}

/// Provider capability listing arguments (v1 orchestratorMcpCapabilities.ts:12).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderListArgs {
    #[serde(default)]
    pub search: Option<String>,
    #[serde(default)]
    pub host: Option<String>,
    /// This machine and every machine bound to it. Not together with host.
    #[serde(default)]
    pub all_hosts: Option<bool>,
    /// Ids, models and effort options only, grouped over the machines that have them.
    #[serde(default)]
    pub compact: Option<bool>,
}

/// Provider diagnosis arguments (v1 providerDiagnosis.ts:105-132), with optional Pen 2 `host`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderDiagnoseArgs {
    #[serde(default)]
    pub instance_id: Option<String>,
    #[serde(default)]
    pub driver: Option<String>,
    #[serde(default)]
    pub host: Option<String>,
}

/// `provider.addable_list` arguments, with optional Pen 2 `host`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderAddableListArgs {
    #[serde(default)]
    pub host: Option<String>,
}

/// Arguments for a fork of the caller's thread or direct child.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadForkArgs {
    /// Optional per-spawn ceiling, intersected with the source and caller ceilings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<goat2_contracts::bot::BotSessionCapabilities>,
    pub thread_id: Option<ThreadId>,
    pub source_point: MergeBackSourcePoint,
    pub title: Option<String>,
    pub workspace: Option<ForkWorkspace>,
    pub client_request_id: String,
}

/// Workspace selection supported by the fork command.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ForkWorkspace {
    Current,
    Worktree { include_uncommitted: Option<bool> },
}

/// Arguments for transferring a fork's completed run to its origin.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadMergeBackArgs {
    pub source_thread_id: Option<ThreadId>,
    pub target_thread_id: ThreadId,
    pub source_point: MergeBackSourcePoint,
    pub client_request_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum MergeBackSourcePoint {
    LatestStable,
    Run { run_id: RunId },
    Checkpoint { checkpoint_id: String },
}

/// Branch ref listing for a thread's project workspace.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorktreeListArgs {
    pub thread_id: Option<ThreadId>,
    pub query: Option<goat2_contracts::VcsListRefsQuery>,
    pub cursor: Option<u32>,
    pub limit: Option<u32>,
    pub ref_kind: Option<goat2_contracts::VcsRefKind>,
    pub include_matching_remote_refs: Option<bool>,
}

/// Local worktree inventory arguments.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorktreeInventoryArgs {
    pub repo: Option<String>,
}

fn default_true() -> bool {
    true
}

/// Local worktree removal arguments.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorktreeRemoveArgs {
    pub path: Option<String>,
    pub thread_id: Option<String>,
    pub force: Option<bool>,
    pub delete_branch: Option<bool>,
    pub delete_unsaved_branch: Option<bool>,
    pub client_request_id: String,
}

/// Local cleanup preview arguments.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorktreeCleanupArgs {
    pub repo: Option<String>,
    #[serde(default = "default_true")]
    pub dry_run: bool,
    pub client_request_id: String,
}

/// Agent workspace listing arguments (v1 agentWorkspace.ts:33).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspaceListArgs {
    pub project_id: Option<goat2_contracts::ProjectId>,
    pub thread_id: Option<ThreadId>,
    pub path: Option<String>,
    pub limit: Option<u32>,
    pub cursor: Option<String>,
    /// The machine that owns the thread (a peer's node id or name); omit for this machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
}

/// Agent workspace file page arguments (v1 agentWorkspace.ts:14).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspaceReadArgs {
    pub project_id: Option<goat2_contracts::ProjectId>,
    pub thread_id: Option<ThreadId>,
    pub path: String,
    pub offset: Option<u64>,
    pub max_bytes: Option<u32>,
    /// The machine that owns the thread (a peer's node id or name); omit for this machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
}

/// Conditional agent workspace write (v1 agentWorkspace.ts:61).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspaceWriteArgs {
    pub project_id: Option<goat2_contracts::ProjectId>,
    pub thread_id: Option<ThreadId>,
    pub path: String,
    pub contents: String,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub expected_version: Option<String>,
    pub text_format: Option<goat2_contracts::workspace_files::WorkspaceTextFormat>,
    pub client_request_id: String,
}

impl WorkspaceWriteArgs {
    pub fn valid(&self) -> bool {
        self.expected_version.as_ref().is_none_or(|v| {
            v.len() == 71
                && v.starts_with("sha256:")
                && v[7..]
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
    }
}

/// Agent workspace search arguments; content search extends the v1 path search.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspaceSearchArgs {
    pub project_id: Option<goat2_contracts::ProjectId>,
    pub thread_id: Option<ThreadId>,
    pub query: String,
    pub limit: Option<u32>,
    pub kind: Option<String>,
    pub case_sensitive: Option<bool>,
    pub whole_word: Option<bool>,
    pub use_regex: Option<bool>,
    /// The machine that owns the thread (a peer's node id or name); omit for this machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
}

impl WorkspaceSearchArgs {
    pub fn valid(&self) -> bool {
        !self.query.trim().is_empty()
            && self.query.encode_utf16().count() <= 256
            && self.limit.is_none_or(|n| (1..=100).contains(&n))
            && self
                .kind
                .as_deref()
                .is_none_or(|k| k == "name" || k == "content")
    }
}

// ---------------------------------------------------------------- live updates

/// One whole host_status value.
#[derive(Debug, Clone, PartialEq)]
pub struct HostStatusValue {
    pub pressure: goat2_contracts::HostPressure,
    pub disk: goat2_contracts::HostDiskPressure,
    pub admission: goat2_contracts::HostAdmission,
    /// A desktop adapter is attached to the tab relay (host_status.screenRelayReady, P3-S).
    pub screen_relay_ready: bool,
    /// Route health of this host's provider instances (host_status.providerRoutes; empty when none
    /// routes through an endpoint the host checks).
    pub provider_routes: Vec<goat2_contracts::ProviderRouteHealth>,
    /// The selected source-control text generator is ready.
    pub git_text_generation: bool,
    /// Folders whose disk checks do not answer in time (fs_gate), oldest first, at most 32.
    pub folders_not_responding: Vec<goat2_contracts::HostFolderNotResponding>,
    /// The applied Hub generation and roster (host_status.poolOwner).
    pub pool_owner: Option<goat2_contracts::PoolOwner>,
    /// The physical main when it lives on another machine (host_status.poolMain).
    pub pool_main: Option<goat2_contracts::PoolMainBot>,
    /// The Pool's brain as this machine's replica shows it (host_status.poolBrain).
    pub pool_brain: Option<goat2_contracts::PoolBrainStatus>,
    /// host_status.vaultFence.
    pub vault_fence: Option<goat2_contracts::VaultFenceHostStatus>,
    /// host_status.vaultLock.
    pub vault_lock: Option<goat2_contracts::VaultLockStatus>,
}

/// A card index change, broadcast to every `subscribe_cards`. `Reset`: the host's card relay fell
/// behind the store across a deletion (no tombstones) and cards were missed; start over from the
/// store, as after a lag, and tell clients with this reason.
#[derive(Debug, Clone)]
pub enum CardUpdate {
    Changed(Arc<ThreadCard>),
    Removed {
        thread_id: ThreadId,
        card_seq: u64,
    },
    Reset(ResetReason),
    BotChanged(Arc<BotProfile>),
    BotProposalChanged(Arc<goat2_contracts::BotProposal>),
    /// The same card version served again with host-derived state changed (`unread` after
    /// `mark_read`, `fenced` when the thread's actor trips its write fence): cardSeq does not
    /// move, so it goes only to subscribers that already have this version (CardsSeen::has); one
    /// that does not gets the state with the card itself.
    Refreshed(Arc<ThreadCard>),
    /// Several [CardUpdate::Refreshed] cards at once (`mark_read_many`), one per thread.
    RefreshedMany(Arc<[Arc<ThreadCard>]>),
    BotRemoved {
        bot_id: goat2_contracts::BotId,
    },
    /// A bot's work rows changed (the host's work ledger; `bot_work_changed`).
    BotWorkChanged {
        bot_id: goat2_contracts::BotId,
        rows: Arc<Vec<goat2_contracts::BotWorkRow>>,
    },
    /// Proactive Bot status or latest briefing changed (`proactive_changed`).
    ProactiveChanged {
        status: Arc<goat2_contracts::ProactiveStatusSnapshot>,
    },
}

impl CardUpdate {
    /// The update for cards served again; None without a card.
    pub fn refreshed(mut cards: Vec<Arc<ThreadCard>>) -> Option<Self> {
        match cards.len() {
            0 => None,
            1 => cards.pop().map(Self::Refreshed),
            _ => Some(Self::RefreshedMany(cards.into())),
        }
    }

    /// The cards this update carries: the changed one, or every refreshed one. Empty for the rest.
    pub fn cards(&self) -> &[Arc<ThreadCard>] {
        match self {
            Self::Changed(card) | Self::Refreshed(card) => std::slice::from_ref(card),
            Self::RefreshedMany(cards) => cards,
            _ => &[],
        }
    }
}

/// A live thread change, broadcast to every `subscribe_thread` of that thread.
#[derive(Debug, Clone)]
pub enum ThreadLive {
    /// A finished log line, already on disk.
    Line(Arc<LogLine>),
    /// Append-only streaming text: `offset` = UTF-16 units already sent for this item.
    Text {
        item_id: ItemId,
        /// The stream this text belongs to ([StreamingItem::stream]).
        stream: u64,
        offset: u64,
        stream_kind: goat2_contracts::ContentStreamKind,
        text: String,
    },
    /// A running item, never written to the thread log.
    ItemStarted(Arc<goat2_contracts::TurnItem>),
    /// The item finished (its `item.completed` line follows or preceded); drop its buffer.
    TextDone { item_id: ItemId },
    /// A live usage snapshot, never stored as a frame.
    Usage {
        usage: Box<goat2_contracts::ThreadTokenUsageSnapshot>,
        updated_at: String,
    },
    /// The thread's next-prompt suggestion changed (None clears it). Live only; sent to the
    /// person's own UI sockets as `prompt_suggestion`, never to a peer.
    PromptSuggestion(Option<Box<goat2_contracts::PromptSuggestion>>),
    /// The thread's running native subagents and workflows changed, all of them (empty: none run).
    /// Live only; sent to the person's own UI sockets as `thread_live_work`, never to a peer.
    LiveWork(Arc<goat2_contracts::ThreadLiveWork>),
    /// The thread's log was replaced or removed.
    Reset { epoch: Epoch, reason: ResetReason },
}

/// Text of an item still streaming, sent whole (offset 0) when a subscriber joins.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamingItem {
    pub item_id: ItemId,
    /// The host-unique id of this stream (never reused while the host runs): what
    /// [WsHost::live_streams] answers about.
    pub stream: u64,
    pub stream_kind: goat2_contracts::ContentStreamKind,
    /// UTF-16 units of the stream dropped before `text` (a `command_output` item keeps only its
    /// tail, [goat2_contracts::limits::COMMAND_OUTPUT_TAIL_UTF16]); 0 for every other kind.
    pub base: u64,
    pub text: String,
}

/// One page of the attention feed (C5-22): the lost span right after the asked position, if any,
/// then events after it, oldest first. The store builds both in one step from its recorded lost
/// ranges, so a page carries at most one gap and it comes first (the page stops before the next
/// lost range).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AttentionPage {
    pub gap: Option<goat2_contracts::AttentionGap>,
    pub events: Vec<goat2_contracts::ChannelAttentionEvent>,
}

/// `appearance.theme_read` arguments.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AppearanceThemeReadArgs {
    /// Reads only the environment theme's CSS, from this byte on (`cssPage.nextOffset`).
    #[serde(default)]
    pub css_offset: Option<u32>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MemorySearchArgs {
    pub query: String,
    #[serde(default)]
    pub scope: Option<goat2_contracts::MemoryScope>,
    #[serde(default)]
    pub project_key: Option<String>,
    #[serde(default)]
    pub thread_id: Option<String>,
    #[serde(default)]
    pub limit: Option<u32>,
    #[serde(skip)]
    pub scope_environment_id: Option<String>,
}

mod memory_search;

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MemoryReadArgs {
    pub path: String,
    #[serde(default)]
    pub include_history: Option<bool>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MemoryEditArgs {
    pub path: String,
    pub content: String,
    #[serde(default)]
    pub base_revision: Option<String>,
    #[serde(default)]
    pub allow_shrink: Option<bool>,
    #[serde(default)]
    pub source_id: Option<String>,
    #[serde(default)]
    pub client_request_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MemoryRememberArgs {
    pub scope: goat2_contracts::MemoryScope,
    pub text: String,
    #[serde(default)]
    pub memory_id: Option<String>,
    #[serde(default)]
    pub project_key: Option<String>,
    #[serde(default)]
    pub source_id: Option<String>,
    #[serde(default)]
    pub provenance: Option<String>,
    /// Memory v3 filing for `scope:"user"` (`auto` when absent): rules, entity, work, playbook, task.
    #[serde(default)]
    pub category: Option<goat2_contracts::MemoryCategory>,
    /// Page name for an explicit category (person, organization, service, project, task list).
    #[serde(default)]
    pub subject: Option<String>,
    /// Frontmatter `kind` of a new entity page (person, org, school, course, service, place).
    #[serde(default)]
    pub entity_kind: Option<String>,
    /// Task due date `YYYY-MM-DD`.
    #[serde(default)]
    pub due: Option<String>,
    /// Task state (`open` when absent).
    #[serde(default)]
    pub status: Option<goat2_contracts::MemoryTaskStatus>,
    #[serde(default)]
    pub client_request_id: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MemoryForgetArgs {
    #[serde(default)]
    pub memory_id: Option<String>,
    #[serde(default)]
    pub sentence: Option<String>,
    #[serde(default)]
    pub source_id: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub client_request_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MemorySourceArgs {
    pub path: String,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MemoryStatusArgs {}
