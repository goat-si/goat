//! Thread creation and update events.

use super::*;

/// A session-level provider goal change. Null clears the goal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GoalUpdated {
    #[serde(deserialize_with = "Option::deserialize")]
    pub goal: Option<crate::ProviderGoal>,
}

/// Why a thread or bot conversation cleared its active provider context window.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SessionClearReason {
    /// User invoked `/clear` or the thread clear-session action.
    #[default]
    UserClear,
    /// User explicitly reset a bot's active session.
    BotSessionReset,
}

/// `session.cleared`: resets the active provider session context without removing prior
/// transcript lines. Written at [crate::limits::SESSION_CLEARED_LINE_VERSION].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionCleared {
    #[serde(default)]
    pub reason: SessionClearReason,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "Actor")]
    pub cleared_by: Option<Actor>,
}

/// Result of `clear_session`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionClearedResult {
    pub thread_id: ThreadId,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub seq: u64,
    pub reason: SessionClearReason,
}

/// `thread.created`: kind, title, parent, engine settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadCreated {
    /// Immutable ceiling captured when this thread was spawned; absent in legacy records.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::bot::BotSessionCapabilities")]
    pub capability_ceiling: Option<crate::bot::BotSessionCapabilities>,
    pub kind: ThreadKind,
    pub title: String,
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
    /// What the starting bot dispatched this thread for; the fold copies it to
    /// `ThreadCard.botWorkKind`. Absent when no bot's thread started it; null is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::BotWorkKind")]
    pub bot_work_kind: Option<crate::BotWorkKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub side_chat_of: Option<ThreadId>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::ForkedFrom")]
    pub forked_from: Option<crate::ForkedFrom>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::EngineRef")]
    pub engine_ref: Option<crate::EngineRef>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::ThreadWorkspace")]
    pub workspace: Option<crate::ThreadWorkspace>,
    /// Idempotency key retained for retry reconciliation, 1..=256 UTF-16 units; not user content.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::subscribe::present_client_frame_id"
    )]
    #[ts(optional)]
    #[schemars(with = "String", length(min = 1, max = 256))]
    pub client_request_id: Option<String>,
    /// Keyed SHA-256 using the private persisted key over canonical source/run/title/worktree
    /// arguments; no raw arguments are stored. An unavailable key store returns not_available;
    /// a restored different key makes the saved replay hash mismatch with idempotency_conflict.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_request_hash"
    )]
    #[ts(optional)]
    #[schemars(with = "String", regex(pattern = r"^[0-9a-f]{64}$"))]
    pub request_hash: Option<String>,
    pub engine: EngineConfig,
    pub follow_up_mode: FollowUpMode,
    /// Google Workspace connectors whose data the thread starts with (a fork, a child). Empty for a
    /// new thread; absent on lines written before this field, which means unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub google_workspace_connectors: Option<Vec<String>>,
}

/// google_workspace.data: Google Workspace data of these connectors is about to enter the thread.
/// Written before the data arrives. The thread's set grows with it; only `cleared` removes from it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GoogleWorkspaceData {
    pub connectors: Vec<String>,
    /// The host has looked through the whole earlier log, so the thread's set is complete with this
    /// line. Without it a thread of unknown content stays unknown.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(optional, as = "Option<bool>")]
    pub history_checked: bool,
    /// The chats this data came with. Empty when the chat's own tool brought it, and on lines written
    /// before this field.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<ThreadId>>")]
    pub from_thread_ids: Vec<ThreadId>,
    /// Connectors a person took out of the set after GOAT looked through the history again and found
    /// none of their data. Written by the owner's own command only, never by an agent. The lines that
    /// added them stay in the log. A build older than this field ignores it and keeps the mark.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<String>>")]
    pub cleared: Vec<String>,
}

pub(super) fn present_request_hash<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<String>, D::Error> {
    let value = String::deserialize(d)?;
    if value.len() != 64
        || !value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(serde::de::Error::custom("invalid request hash"));
    }
    Ok(Some(value))
}

fn serialize_workspace_handoff_id<S: serde::Serializer>(
    value: &Option<String>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    if let Some(value) = value
        && (value.len() != 64
            || !value
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
    {
        return Err(serde::ser::Error::custom("invalid workspace handoff id"));
    }
    value.serialize(serializer)
}

/// `thread.changed`: only the fields that changed are present.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadChanged {
    /// Sidebar parent override. Omit to keep the current placement, null to move to top level.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present_nullable_thread_id",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<crate::ProjectText>")]
    pub organized_parent_thread_id: Option<Option<ThreadId>>,
    /// The project the thread moved to, null for no project (#7315). A changed working folder is
    /// in workspace, on the same line.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present_nullable_project_id",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<crate::ProjectText>")]
    pub project_id: Option<Option<ProjectId>>,
    /// Per-round child registration metadata accompanying child.started on the parent log.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub child_registration: Option<ChildRegistration>,
    /// Explicit child result, retained independently of the run's final assistant message.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<ThreadReport>")]
    pub report: Option<Option<ThreadReport>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::TitleRegeneration")]
    pub title_regeneration: Option<crate::TitleRegeneration>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::LastTitleRegeneration")]
    pub last_title_regeneration: Option<crate::LastTitleRegeneration>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub model_selection: Option<ModelSelection>,
    /// Host-written with modelSelection only while the thread has never started (G9). A started
    /// thread changes instance only through `provider.switched` (G16).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub provider_instance_id: Option<ProviderInstanceId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub runtime_mode: Option<RuntimeMode>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::ProviderInteractionMode")]
    pub interaction_mode: Option<crate::ProviderInteractionMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub follow_up_mode: Option<FollowUpMode>,
    /// v1 `archivedAt`: a timestamp archives the thread, `null` unarchives it.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<String>")]
    pub archived_at: Option<Option<String>>,
    /// Pin timestamp; null clears it (v1 orchestrationV2.ts:2061).
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<String>")]
    pub pinned_at: Option<Option<String>>,
    /// Client-created pin sort key; null clears it (v1 orchestrationV2.ts:2063).
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<String>")]
    pub pin_order_key: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<crate::ThreadWorkspace>")]
    pub workspace: Option<Option<crate::ThreadWorkspace>>,
    /// Durable correlation for the handoff that wrote this workspace, absent on ordinary changes.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_request_hash",
        serialize_with = "serialize_workspace_handoff_id"
    )]
    #[ts(optional)]
    #[schemars(with = "String", regex(pattern = r"^[0-9a-f]{64}$"))]
    pub workspace_handoff_id: Option<String>,
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<String>")]
    pub snoozed_until: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<String>")]
    pub snoozed_at: Option<Option<String>>,
    /// Last snooze wake timestamp; null clears it.
    #[serde(
        default,
        deserialize_with = "nullable_rfc3339",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<String>")]
    pub last_snooze_wake_at: Option<Option<String>>,

    #[serde(
        default,
        deserialize_with = "crate::serde_util::present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<String>")]
    pub settled_at: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<String>")]
    pub unsettled_at: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<crate::SettledOverride>")]
    pub settled_override: Option<Option<crate::SettledOverride>>,
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<String>")]
    pub auto_settle_disabled_at: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<crate::ForkedFrom>")]
    pub forked_from: Option<Option<crate::ForkedFrom>>,
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<crate::TitleSource>")]
    pub title_source: Option<Option<crate::TitleSource>>,
    /// Detached or updated parent link; `Some(None)` promotes a child thread into a top-level thread.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<crate::ParentRef>")]
    pub parent: Option<Option<crate::ParentRef>>,
    /// Null cuts the thread off its launcher (a detach); absent keeps it.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<crate::LaunchLineage>")]
    pub launched_by: Option<Option<crate::LaunchLineage>>,
    /// Updated thread kind (e.g., promoting a `worker` child thread to `user`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub kind: Option<ThreadKind>,
    /// B-08: fence the thread ([crate::bot_api::ExecutionFence]). Host-written only; the fold
    /// raises a card's fence and never lowers it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub execution_fence: Option<crate::bot_api::ExecutionFence>,
    /// B-08: the external bot API stamp of the thread ([crate::bot_api::BotApiOriginStamp]).
    /// Host-written only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub bot_api_origin: Option<crate::bot_api::BotApiOriginStamp>,
    /// The outside MCP client that started the thread; the fold copies it to `ThreadCard.originClient`.
    /// Host-written only.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::OriginClient")]
    pub origin_client: Option<crate::OriginClient>,
    /// The external job the thread was put in; the fold copies it to `ThreadCard.externalJobId`. Host-written only.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::ExternalJobId")]
    pub external_job_id: Option<crate::ExternalJobId>,
}
