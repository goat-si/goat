//! Turn item shared types.

use super::*;

crate::open_enum! {
    /// v1 `OrchestrationV2TurnItemStatus`.
    pub enum TurnItemStatus {
    Idle => "idle",
    Pending => "pending",
    Running => "running",
    Waiting => "waiting",
    Completed => "completed",
    Failed => "failed",
    Cancelled => "cancelled",
    Interrupted => "interrupted",
    }
}

crate::open_enum! {
    /// v1 `OrchestrationV2NativeRefStrength`.
    pub enum NativeRefStrength {
    Strong => "strong",
    Weak => "weak",
    None => "none",
    }
}

/// Provider-reported outcome for display only. Never grants permission to run a tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum AutoReviewDecision {
    Approved,
    Escalated,
    Denied,
}

/// v1 `OrchestrationV2ProviderRef`: where the engine keeps this item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NativeItemRef {
    pub driver: String,
    pub native_id: Option<String>,
    pub strength: NativeRefStrength,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub fingerprint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub ordinal: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub auto_review: Option<AutoReviewDecision>,
}

crate::open_enum! {
    /// v1 `OrchestrationV2Actor`.
    pub enum Actor {
    User => "user",
    Agent => "agent",
    System => "system",
    }
}

crate::open_enum! {
    /// v1 `OrchestrationV2CreationSource`.
    pub enum CreationSource {
    Web => "web",
    Mobile => "mobile",
    Mcp => "mcp",
    Provider => "provider",
    Server => "server",
    }
}

crate::open_enum! {
    /// v1 `OrchestrationV2UserMessageInputIntent`.
    pub enum UserMessageInputIntent {
    TurnStart => "turn_start",
    QueuedTurn => "queued_turn",
    Steer => "steer",
    PromotedQueuedToSteer => "promoted_queued_to_steer",
    }
}

crate::open_enum! {
    /// v1 `AssistantMessagePhase`.
    pub enum AssistantMessagePhase {
    Commentary => "commentary",
    PartialAnswer => "partial_answer",
    FinalAnswer => "final_answer",
    }
}

crate::open_enum! {
    /// v1 assistant `delivery: "async"`: sent mid-turn, apart from the turn's answer.
    pub enum AssistantDelivery {
    Async => "async",
    }
}

/// Where a large body or attachment lives inside the thread folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BlobRef {
    /// Path relative to the thread folder, e.g. `blobs/<itemId>.txt`.
    pub path: String,
    /// Full size in bytes.
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub size_bytes: u64,
}

crate::open_enum! {
    /// v1 `ChatAttachment` kinds Part 1 accepts.
    pub enum ChatAttachmentType => ChatAttachmentTypeKnown {
    Image => "image",
    File => "file",
    }
}

/// v1 `ChatImageAttachment` / `ChatFileAttachment`, plus where the bytes live.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChatAttachment {
    #[serde(rename = "type")]
    pub kind: ChatAttachmentType,
    pub id: String,
    pub name: String,
    pub mime_type: String,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub size_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub blob: Option<BlobRef>,
    /// Container duration in milliseconds, sniffed from video headers when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[serde(with = "crate::serde_util::safe_u64_opt")]
    #[schemars(with = "Option<u64>")]
    #[ts(as = "Option<u64>")]
    pub duration_ms: Option<u64>,
    /// Display/frame width in pixels, sniffed from video container headers when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub width: Option<u32>,
    /// Display/frame height in pixels, sniffed from video container headers when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub height: Option<u32>,
}

crate::open_enum! {
    /// v1 `OrchestrationV2PlanStep` status.
    pub enum PlanStepStatus {
    Pending => "pending",
    Running => "running",
    Completed => "completed",
    }
}

/// v1 `OrchestrationV2PlanStep`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PlanStep {
    pub id: String,
    pub text: String,
    pub status: PlanStepStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub duration_anchor_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[serde(with = "crate::serde_util::safe_u64_opt")]
    #[schemars(with = "Option<u64>")]
    #[ts(as = "Option<u64>")]
    pub duration_ms: Option<u64>,
}

/// v1 `OrchestrationV2UserInputQuestion` option.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UserInputOption {
    pub label: String,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub value: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub preview: Option<String>,
}

/// v1 `OrchestrationV2UserInputQuestion`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UserInputQuestion {
    pub id: String,
    pub header: String,
    pub question: String,
    pub options: Vec<UserInputOption>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub multi_select: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub allow_custom_answer: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub initial_answer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub required: Option<bool>,
}

crate::open_enum! {
    /// v1 `ProviderRequestKind`.
    pub enum ProviderRequestKind {
    Command => "command",
    FileRead => "file-read",
    FileChange => "file-change",
    McpElicitation => "mcp-elicitation",
    Permission => "permission",
    /// GOAT 2: Codex lifecycle hooks wait for the person's trust review (a Codex hook failed with
    /// "hook approval required"). A notice only: trust is granted through `codex_hooks` `update`,
    /// never by answering this request; older readers keep it as an unknown kind.
    CodexHooks => "codex-hooks",
    }
}

crate::open_enum! {
    /// v1 `ProviderApprovalDecision`.
    pub enum ApprovalDecision {
    Accept => "accept",
    AcceptForSession => "acceptForSession",
    AcceptAlways => "acceptAlways",
    Decline => "decline",
    Cancel => "cancel",
    }
}

/// v1 `ProviderApprovalOption`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalOption {
    pub decision: ApprovalDecision,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub warning: Option<String>,
}

/// v1 `OrchestrationV2FileChangeDetail`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FileChangeDetail {
    pub operation: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub old_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub file_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub mime_type: Option<String>,
}

/// v1 `OrchestrationV2CommandAction`: what a read-only shell command does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CommandAction {
    Read {
        path: String,
    },
    List {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        path: Option<String>,
    },
    Search {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        query: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        path: Option<String>,
    },
}

/// v1 `OrchestrationV2FileSearchResult` (Part 3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FileSearchResult {
    pub file_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, as = "Option<u32>")]
    pub line: Option<std::num::NonZeroU32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, as = "Option<u32>")]
    pub column: Option<std::num::NonZeroU32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub preview: Option<String>,
}

/// v1 `OrchestrationV2WebSearchResult`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WebSearchResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub snippet: Option<String>,
}

crate::open_enum! {
    /// v1 `OrchestrationV2NoticeSeverity`.
    pub enum NoticeSeverity {
    Info => "info",
    Warning => "warning",
    }
}

crate::open_enum! {
    /// How a provider handoff carries the thread's context to the new instance (v1
    /// `orchestrationV2.ts:1633-1639` @ 916b5ccc1b2). The GOAT 2 host writes
    /// `full_thread_summary` first and `delta_since_target_last_seen` later.
    pub enum HandoffStrategy {
    DeltaSinceTargetLastSeen => "delta_since_target_last_seen",
    ForkDeltaSummary => "fork_delta_summary",
    FullThreadSummary => "full_thread_summary",
    CheckpointSummary => "checkpoint_summary",
    ManualContext => "manual_context",
    }
}

crate::open_enum! {
    /// Where a provider handoff stands (v1 `OrchestrationV2ContextHandoff.status`,
    /// orchestrationV2.ts:1023, folded into the item). `pending` only on a live item; the
    /// item's `item.completed` carries `ready` or `failed`. v1's `superseded` is left out: the
    /// host refuses a second move while one is pending.
    pub enum HandoffStatus {
    Pending => "pending",
    Ready => "ready",
    Failed => "failed",
    }
}

/// The runs a handoff carried over (v1 `OrchestrationV2ContextHandoff.coveredRunOrdinals`,
/// orchestrationV2.ts:1012-1015 @ 916b5ccc1b2): the thread's run ordinals `from` to `to`,
/// inclusive, counting from 1 in `run.started` order. `1 <= from <= to`, checked on read and on
/// write. The timeline row reads it as "handed off `to - from + 1` turns".
#[derive(Debug, Clone, Copy, PartialEq, Eq, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CoveredRunOrdinals {
    #[schemars(range(min = 1))]
    pub from: u32,
    #[schemars(range(min = 1))]
    pub to: u32,
}

impl Serialize for CoveredRunOrdinals {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Out {
            from: u32,
            to: u32,
        }
        if self.from == 0 || self.from > self.to {
            return Err(serde::ser::Error::custom("invalid covered runs"));
        }
        Out {
            from: self.from,
            to: self.to,
        }
        .serialize(s)
    }
}

impl<'de> Deserialize<'de> for CoveredRunOrdinals {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Raw {
            from: u32,
            to: u32,
        }
        let r = Raw::deserialize(d)?;
        if r.from == 0 || r.from > r.to {
            return Err(serde::de::Error::custom("invalid covered runs"));
        }
        Ok(Self {
            from: r.from,
            to: r.to,
        })
    }
}

crate::open_enum! {
    /// v1 `OrchestrationV2ProviderFailureClass`.
    pub enum ProviderFailureClass {
    UsageLimit => "usage_limit",
    ProviderError => "provider_error",
    TransportError => "transport_error",
    PermissionError => "permission_error",
    ValidationError => "validation_error",
    KnownUnknown => "unknown",
    }
}

/// v1 `OrchestrationV2ProviderFailure`. Producers redact credentials before construction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderFailure {
    pub class: ProviderFailureClass,
    pub message: String,
    pub code: Option<String>,
    pub retryable: Option<bool>,
    /// v1 `optional(NullOr(IsoDateTime))`: absent, `null` and a value are distinct.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<String>")]
    pub reset_at: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub log: Option<String>,
}

/// v1 `OrchestrationV2ProviderRetry`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderRetry {
    pub attempt: u32,
    pub max_attempts: Option<u32>,
    /// v1 `NullOr`: written as `null` when unknown; a missing field reads as `null`.
    #[serde(default, with = "crate::serde_util::safe_u64_opt")]
    #[schemars(with = "Option<u64>")]
    #[ts(as = "Option<u64>")]
    pub retry_delay_ms: Option<u64>,
}

crate::open_enum! {
    /// v1 subagent `origin`.
    pub enum SubagentOrigin {
    ProviderNative => "provider_native",
    AppOwned => "app_owned",
    }
}

crate::open_enum! {
    /// GOAT 2 preparation failure classification; unknown values are preserved on replay.
    pub enum PreparationFailureReason {
        Fetch => "fetch",
        Add => "add",
        SetupScript => "setup_script",
        /// The repository's `post-checkout` hook is unapproved or changed since its approval.
        WorktreeHook => "worktree_hook",
        DiskSpace => "disk_space",
        BranchConflict => "branch_conflict",
        InvalidInput => "invalid_input",
        /// The project folder is not there: a path that no longer exists, or a drive or share
        /// that is not mounted (#4106). Retryable once it is back.
        FolderMissing => "folder_missing",
        /// The project folder cannot be read for lack of permission, on macOS usually a privacy
        /// (TCC) grant for a removable or network volume (#4106).
        FolderPermissionDenied => "folder_permission_denied",
        /// Reading the project folder failed or did not answer: I/O error, interrupted or stale
        /// handle, a disconnected device (#4106).
        FolderIoError => "folder_io_error",
    }
}

/// What a refused workspace preparation offers for a person's approval (`approve_worktree_script`).
///
/// Reason `setup_script`: the setup script's `name`, its `command` preview (`***` unless it is a
/// known safe command: shell text may hold credentials) and the digest of the command plus the
/// local files it references. Reason `worktree_hook`: `name` is the hook (`post-checkout`),
/// `command` the hook file's path, and `digest` the SHA-256 of that whole file. The preview is
/// never the complete approved content; the digest is what gets approved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SetupScriptApproval {
    pub name: String,
    pub command: String,
    /// Lowercase SHA-256 of the effective script and its referenced files, or of the hook file.
    pub digest: String,
}

/// A finished item, as `item.completed` stores it and the chat renderer draws it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TurnItem {
    pub id: ItemId,
    pub thread_id: ThreadId,
    pub run_id: Option<RunId>,
    pub provider_thread_id: Option<String>,
    pub provider_turn_id: Option<String>,
    pub native_item_ref: Option<NativeItemRef>,
    pub parent_item_id: Option<ItemId>,
    pub ordinal: u32,
    pub status: TurnItemStatus,
    pub title: Option<String>,
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
    pub updated_at: String,
    #[serde(flatten)]
    pub body: TurnItemBody,
}

#[test]
fn auto_review_round_trips_only_display_decisions_and_preserves_legacy_items() {
    use serde_json::json;
    let mut wire = json!({
        "id": "tool-1", "threadId": "thread-1", "ordinal": 1,
        "status": "completed", "updatedAt": "2026-12-14T00:00:00Z",
        "type": "command_execution", "input": "ls",
        "nativeItemRef": {"driver": "antigravity", "nativeId": "call", "strength": "weak"}
    });
    let round_trip = |value| {
        let item: TurnItem = serde_json::from_value(value).unwrap();
        serde_json::to_value(item).unwrap()
    };
    assert_eq!(
        round_trip(wire.clone())["nativeItemRef"],
        wire["nativeItemRef"]
    );
    for label in ["approved", "escalated", "denied"] {
        wire["nativeItemRef"]["autoReview"] = json!(label);
        assert_eq!(
            round_trip(wire.clone())["nativeItemRef"],
            wire["nativeItemRef"]
        );
    }
    wire["nativeItemRef"]["autoReview"] = json!("auto_approve");
    assert!(serde_json::from_value::<TurnItem>(wire).is_err());
}
