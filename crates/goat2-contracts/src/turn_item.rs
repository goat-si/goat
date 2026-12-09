//! The TurnItem subset from GOAT v1 `OrchestrationV2TurnItem` that Part 1 renders.
//!
//! Source: goat-si/goat dev `packages/contracts/src/orchestrationV2.ts` (TurnItem union and
//! its base fields). Field names and `type` tags are unchanged so the chat renderer draws
//! these as v1 did. Dropped from the base: `nodeId` (no execution-node tree in GOAT 2) and the
//! tool icon/surface fields (Part 2). Variants Part 1 does not produce are omitted.
//!
//! v1 `Schema.NullOr(T)` is `Option<T>` written as `null`; v1 `Schema.optional(T)` is
//! `Option<T>` that is omitted when absent (`field?: T` in TypeScript).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::ids::{
    CheckpointId, CheckpointScopeId, ItemId, MessageId, PlanId, ProviderInstanceId, RequestId,
    RunId, ThreadId,
};
use crate::vcs::{CheckpointFileSummary, CheckpointFileTotals};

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

/// Validate a single-line safe cell title (same rules as `ScreenRunRequest.title`: trimmed
/// non-empty, `<= 80` chars, no line breaks or ASCII control characters).
pub fn validate_safe_cell_title_str(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim();
    if trimmed.is_empty()
        || trimmed.chars().count() > 80
        || !trimmed
            .chars()
            .any(|c| !crate::serde_util::is_ecmascript_whitespace(c))
        || trimmed.chars().any(|c| {
            c.is_control()
                || matches!(
                    c,
                    '\r' | '\n' | '\u{b}' | '\u{c}' | '\u{85}' | '\u{2028}' | '\u{2029}'
                )
        })
    {
        return None;
    }
    Some(trimmed.to_owned())
}

/// Extract a validated one-line `title` argument from direct or wrapped (`goat_call` / proxy)
/// cell tool input, bounded by [MAX_DISPATCH_DEPTH]. Never reads `code` or arbitrary text fields.
pub fn extract_safe_cell_title(input: &serde_json::Value) -> Option<String> {
    use serde_json::Value;
    let mut cur = input;
    for _ in 0..=MAX_DISPATCH_DEPTH {
        let obj = cur.as_object()?;
        if let Some(title) = validate_safe_cell_title_str(obj.get("title").and_then(Value::as_str))
        {
            return Some(title);
        }
        let next = ["tool_input", "Arguments", "arguments", "args", "input"]
            .iter()
            .find_map(|key| obj.get(*key))
            .filter(|v| v.is_object());
        match next {
            Some(inner) => cur = inner,
            None => break,
        }
    }
    None
}

/// Strip raw JS `code` from a `goat_run` / `code.run` input while preserving safe structural
/// fields (`path`, validated `title`, validated `lineageId`, `reset`).
pub fn sanitize_code_run_input(input: &serde_json::Value) -> serde_json::Value {
    use serde_json::{Map, Value};
    let mut out = Map::new();
    out.insert("path".into(), Value::String("code.run".into()));
    if let Some(title) = extract_safe_cell_title(input) {
        out.insert("title".into(), Value::String(title));
    }
    // Walk nested wrapper/dispatcher args for lineageId and reset.
    let mut cur = input;
    for _ in 0..=MAX_DISPATCH_DEPTH {
        let Some(obj) = cur.as_object() else {
            break;
        };
        if !out.contains_key("lineageId")
            && let Some(id) = obj.get("lineageId").and_then(Value::as_str)
            && (1..=128).contains(&id.len())
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        {
            out.insert("lineageId".into(), Value::String(id.to_owned()));
        }
        if !out.contains_key("reset")
            && let Some(Value::Bool(reset)) = obj.get("reset")
        {
            out.insert("reset".into(), Value::Bool(*reset));
        }
        match ["tool_input", "Arguments", "arguments", "args", "input"]
            .iter()
            .find_map(|key| obj.get(*key))
            .filter(|v| v.is_object())
        {
            Some(inner) => cur = inner,
            None => break,
        }
    }
    Value::Object(out)
}

/// Closed vocabulary shared by the recorder and sanitizer; never derive labels from arguments.
pub fn screen_call_verb(method: &str) -> Option<&'static str> {
    Some(match method {
        "list_apps"
        | "list_windows"
        | "list_menu_bar_extras"
        | "get_window_state"
        | "get_accessibility_tree"
        | "verify_state"
        | "screenshot"
        | "list_tabs"
        | "observe"
        | "tab_status"
        | "read_page"
        | "wait_for"
        | "tab_logs" => "observe",
        "bind_app" | "end_foreground" | "select_tab" | "claim_tab" | "keep_tab" => "observe",
        "click" => "click",
        "right_click" => "right-click",
        "hover" => "hover",
        "drag" => "drag",
        "scroll" => "scroll",
        "type_text" => "type",
        "press_key" => "press key",
        "set_value" => "set value",
        "bring_to_front" => "focus",
        "launch_app" => "launch",
        "open_tab" | "navigate_tab" => "open",
        "reload_tab" => "reload",
        "back_tab" => "back",
        "forward_tab" => "forward",
        "close_tab" => "close tab",
        "select" => "select",
        "select_text" => "select text",
        "invoke_menu" => "menu",
        "fetch_tab" => "fetch",
        "tab_dialog" => "dialog",
        "tab_upload" => "upload",
        "tab_evaluate" => "evaluate",
        "tab_fill_secret" | "tab_fill_login" | "tab_fill_card" | "tab_fill_one_time_code" => {
            "fill secret"
        }
        "phone_bind" | "phone_describe" | "phone_observe" | "phone_wait_for"
        | "phone_wait_gone" | "phone_wait_stable" | "phone_wait_auth" => "observe",
        "phone_tap" => "tap",
        "phone_type" => "type",
        "phone_swipe" => "swipe",
        "phone_press" => "press",
        "phone_press_key" => "press key",
        "phone_open_app" => "open app",
        "phone_fill_secret" => "fill secret",
        "phone_claim_control" => "claim control",
        "phone_release_control" => "release control",
        "phone_emergency_stop" => "stop",
        "phone_release_hid" => "release input",
        _ => return None,
    })
}

/// Only named keys and command/control shortcuts can be displayed without exposing typed text.
pub fn safe_screen_shortcut(raw: &str) -> Option<String> {
    let parts: Vec<_> = raw.split('+').collect();
    let (key, modifiers) = parts.split_last()?;
    let named = matches!(
        *key,
        "Enter"
            | "Return"
            | "Tab"
            | "Escape"
            | "Backspace"
            | "Delete"
            | "Space"
            | "Home"
            | "End"
            | "PageUp"
            | "PageDown"
            | "Up"
            | "Down"
            | "Left"
            | "Right"
    ) || key
        .strip_prefix('F')
        .and_then(|v| v.parse::<u8>().ok())
        .is_some_and(|n| (1..=24).contains(&n));
    if modifiers
        .iter()
        .any(|m| !matches!(*m, "cmd" | "ctrl" | "alt" | "shift"))
    {
        return None;
    }
    let char_shortcut = key.len() == 1
        && key.is_ascii()
        && !key.as_bytes()[0].is_ascii_whitespace()
        && (modifiers.contains(&"cmd") || modifiers.contains(&"ctrl"))
        && !modifiers.contains(&"alt");
    (named || char_shortcut).then(|| raw.to_owned())
}

/// Sanitize a [crate::tool_output_meta::ScreenRunMeta] so only strictly whitelisted safe fields
/// survive redaction (never `extra`, never raw DOM/code/text).
pub fn sanitize_screen_run_meta(
    meta: &crate::tool_output_meta::ScreenRunMeta,
) -> Option<crate::tool_output_meta::ScreenRunMeta> {
    use crate::tool_output_meta::{ScreenRunMeta, ScreenTargetLabel};

    fn ascii_tok(s: &str, max: usize) -> Option<String> {
        let t = s.trim();
        if t.is_empty()
            || t.len() > max
            || !t
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b':'))
        {
            return None;
        }
        Some(t.to_owned())
    }

    let cell_id = meta.cell_id.as_deref().and_then(|s| ascii_tok(s, 128));
    let title = validate_safe_cell_title_str(meta.title.as_deref());
    let status = meta
        .status
        .as_deref()
        .filter(|s| {
            matches!(
                *s,
                "running" | "completed" | "failed" | "stopped" | "deadline" | "resource_exhausted"
            )
        })
        .map(str::to_owned);
    let action = meta
        .action
        .as_deref()
        .filter(|a| matches!(*a, "observe" | "open" | "launch" | "input" | "mixed"))
        .map(str::to_owned);
    let action_count = meta
        .action_count
        .as_ref()
        .and_then(|n| n.as_u64())
        .map(serde_json::Number::from);
    let duration_ms = meta
        .duration_ms
        .as_ref()
        .and_then(|n| n.as_u64())
        .map(serde_json::Number::from);
    let steps = meta.steps.as_ref().and_then(|list| {
        let kept: Vec<String> = list
            .iter()
            .filter_map(|s| ascii_tok(s, 40))
            .take(16)
            .collect();
        (!kept.is_empty()).then_some(kept)
    });
    let targets = meta.targets.as_ref().and_then(|list| {
        let kept: Vec<ScreenTargetLabel> = list
            .iter()
            .filter_map(|t| {
                if !matches!(t.kind.as_str(), "app" | "tab" | "phone") {
                    return None;
                }
                let label = validate_safe_cell_title_str(Some(t.label.as_str()))?;
                if t.kind == "phone" && (label.chars().count() > 40 || label.contains(['/', '\\']))
                {
                    return None;
                }
                let bundle_id = t.bundle_id.as_deref().and_then(|b| ascii_tok(b, 128));
                let tab_id = (t.kind == "tab")
                    .then(|| t.tab_id.as_deref().and_then(|id| ascii_tok(id, 128)))
                    .flatten();
                let icon_hash = t
                    .icon_hash
                    .as_deref()
                    .map(str::trim)
                    .filter(|h| crate::tool_output_meta::is_valid_surface_icon_hash(h))
                    .map(str::to_owned);
                Some(ScreenTargetLabel {
                    kind: t.kind.clone(),
                    label,
                    bundle_id,
                    tab_id,
                    icon_hash,
                    extra: std::collections::BTreeMap::new(),
                })
            })
            .take(4)
            .collect();
        (!kept.is_empty()).then_some(kept)
    });
    let error_code = meta.error_code.as_deref().and_then(|s| ascii_tok(s, 64));

    let calls = meta.calls.as_ref().and_then(|calls| {
        let kept: Vec<_> = calls
            .iter()
            .take(32)
            .filter_map(|call| {
                let verb = screen_call_verb(&call.method)?;
                let outcome = match call.outcome.as_str() {
                    "confirmed" | "partial" | "unverifiable" | "suspected_noop" | "refused"
                    | "failed" | "unknown" | "unknown_outcome" => call.outcome.clone(),
                    _ => "unknown".to_owned(),
                };
                // Subject labels are already derived from host bindings, not call arguments.
                let subject = call.subject.as_ref().and_then(|target| {
                    if !matches!(target.kind.as_str(), "app" | "tab" | "phone") {
                        return None;
                    }
                    let label = validate_safe_cell_title_str(Some(&target.label))?;
                    if label.chars().count() > 40 || label.contains(['/', '\\']) {
                        return None;
                    }
                    if target.kind == "tab" && label != "localhost" && label != "web page" {
                        let parts: Vec<_> = label.split('.').collect();
                        const TLDS: &[&str] = &[
                            "com", "org", "net", "io", "dev", "app", "ai", "co", "me", "xyz",
                            "info", "edu", "gov", "de", "fr", "nl", "ch", "se", "no", "fi", "dk",
                            "it", "es", "pl", "cz", "ca", "us", "eu",
                        ];
                        if parts.len() != 2
                            || !TLDS.contains(parts.last()?)
                            || parts.iter().any(|part| {
                                part.is_empty()
                                    || !part.bytes().all(|b| {
                                        b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'
                                    })
                            })
                        {
                            return None;
                        }
                    }
                    Some(ScreenTargetLabel {
                        kind: target.kind.clone(),
                        label,
                        bundle_id: None,
                        tab_id: None,
                        icon_hash: None,
                        extra: Default::default(),
                    })
                });
                let shortcut = if call.method == "press_key" {
                    call.shortcut.as_deref().and_then(safe_screen_shortcut)
                } else {
                    None
                };
                Some(crate::tool_output_meta::ScreenCallMeta {
                    method: call.method.clone(),
                    verb: verb.to_owned(),
                    subject,
                    shortcut,
                    outcome,
                    error_code: call.error_code.as_deref().and_then(|s| ascii_tok(s, 64)),
                    duration_ms: call.duration_ms,
                })
            })
            .collect();
        (!kept.is_empty()).then_some(kept)
    });
    let clean = ScreenRunMeta {
        calls,
        cell_id,
        title,
        status,
        action,
        action_count,
        duration_ms,
        steps,
        targets,
        error_code,
        extra: std::collections::BTreeMap::new(),
    };
    let empty = clean.cell_id.is_none()
        && clean.title.is_none()
        && clean.status.is_none()
        && clean.action.is_none()
        && clean.action_count.is_none()
        && clean.duration_ms.is_none()
        && clean.steps.is_none()
        && clean.targets.is_none()
        && clean.error_code.is_none()
        && clean.calls.is_none();
    (!empty).then_some(clean)
}

/// Format a safe single-line muted summary for a `goat_screen_run` row strictly from its
/// sanitized [crate::tool_output_meta::ScreenRunMeta] (GOAT 1 `ScreenRowText` parity).
pub fn format_screen_run_summary(meta: &crate::tool_output_meta::ScreenRunMeta) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    if let Some(title) = validate_safe_cell_title_str(meta.title.as_deref()) {
        parts.push(title);
    }
    if let Some(targets) = meta.targets.as_ref() {
        let labels: Vec<&str> = targets
            .iter()
            .map(|t| t.label.as_str())
            .filter(|l| !l.is_empty())
            .collect();
        if !labels.is_empty() {
            parts.push(labels.join(", "));
        }
    }
    let count = meta.action_count.as_ref().and_then(|n| n.as_u64());
    let unique_steps: Vec<&str> = meta
        .steps
        .as_ref()
        .map(|list| {
            let mut seen = Vec::new();
            for s in list {
                if !seen.contains(&s.as_str()) {
                    seen.push(s.as_str());
                }
                if seen.len() >= 4 {
                    break;
                }
            }
            seen
        })
        .unwrap_or_default();
    if let Some(n) = count.filter(|n| *n > 0) {
        let noun = if n == 1 { "action" } else { "actions" };
        if unique_steps.is_empty() {
            parts.push(format!("{n} {noun}"));
        } else {
            parts.push(format!("{n} {noun} ({})", unique_steps.join(", ")));
        }
    } else if !unique_steps.is_empty() {
        parts.push(unique_steps.join(", "));
    }
    if parts.is_empty() {
        return None;
    }
    let joined = parts.join(" · ");
    let clipped: String = joined.chars().take(180).collect();
    (!clipped.is_empty()).then_some(clipped)
}

/// Format a concise single-line summary for a `goat_run` row from its recorded inner calls.
pub fn format_code_run_summary(
    calls: &[crate::tool_output_meta::CodeRunInnerCall],
    total: Option<u32>,
    title: Option<&str>,
) -> Option<String> {
    let count = total
        .map(u64::from)
        .unwrap_or(calls.len() as u64)
        .max(calls.len() as u64);
    let mut parts: Vec<String> = Vec::new();
    if let Some(t) = validate_safe_cell_title_str(title) {
        parts.push(t);
    }
    if count > 0 {
        let mut unique: Vec<&str> = Vec::new();
        let mut has_more = false;
        for call in calls {
            if !unique.contains(&call.path.as_str()) {
                if unique.len() < 4 {
                    unique.push(call.path.as_str());
                } else {
                    has_more = true;
                }
            }
        }
        let noun = if count == 1 { "call" } else { "calls" };
        if unique.is_empty() {
            parts.push(format!("{count} {noun}"));
        } else {
            let suffix = if has_more { ", …" } else { "" };
            parts.push(format!("{count} {noun} ({}{suffix})", unique.join(", ")));
        }
    }
    if parts.is_empty() {
        return None;
    }
    let joined = parts.join(" · ");
    let clipped: String = joined.chars().take(180).collect();
    (!clipped.is_empty()).then_some(clipped)
}

/// True when a tool call is either a screen cell (`goat_screen_run`) or a Universal Code Mode
/// cell (`goat_run` / `code.run`). Use this for shared fail-closed cell permission gating.
pub fn is_cell_tool_call(name: Option<&str>, input: &serde_json::Value) -> bool {
    is_code_run_tool_call(name, input) || is_screen_tool_call(name, input)
}

impl TurnItem {
    /// Keep screen source, input, output and untrusted provider labels out of GOAT frames and logs
    /// while preserving safe GOAT 1-grade metadata (`title`, bound targets, step receipts) on
    /// `goat_screen_run`. Universal Code Mode (`goat_run` / `code.run`) is kept distinct from
    /// `goat_screen_run`: raw JS `code` is stripped from `input`, while `tool_name`, `title`,
    /// `tool_summary`, `output`, and `output_meta` (`innerCalls`) are preserved.
    pub fn redact_screen_tool(&mut self) {
        let TurnItemBody::DynamicTool {
            tool_name,
            input,
            output,
            output_omitted,
            tool_summary,
            output_meta,
        } = &mut self.body
        else {
            return;
        };
        if is_code_run_tool_call(tool_name.as_deref(), input) {
            let safe_title = extract_safe_cell_title(input);
            *input = sanitize_code_run_input(input);
            if matches!(self.title.as_deref(), None | Some("Screen tool"))
                && let Some(title) = safe_title
            {
                self.title = Some(title);
            }
            return;
        }
        if !is_screen_tool_call(tool_name.as_deref(), input) {
            return;
        }
        if is_unresolved_goat_call(tool_name.as_deref(), input) {
            // Not GOAT's screen tool, but its target is unknown and could be: drop everything it
            // carried, as for a screen call, and say what it is.
            self.title = Some(UNRESOLVED_GOAT_CALL_TITLE.into());
            *tool_name = Some("goat_call".into());
            *input = serde_json::Value::Null;
            *output = None;
            *output_omitted = None;
            *tool_summary = None;
            *output_meta = None;
            return;
        }
        let existing_meta = output_meta
            .as_deref()
            .and_then(|m| m.screen_run.as_ref())
            .and_then(sanitize_screen_run_meta);
        let safe_title = extract_safe_cell_title(input)
            .or_else(|| existing_meta.as_ref().and_then(|m| m.title.clone()));
        let merged_meta = match (existing_meta, safe_title.clone()) {
            (Some(mut meta), title) => {
                if title.is_some() {
                    meta.title = title;
                }
                sanitize_screen_run_meta(&meta)
            }
            (None, Some(title)) => Some(crate::tool_output_meta::ScreenRunMeta {
                title: Some(title),
                ..Default::default()
            }),
            (None, None) => None,
        };
        self.title = Some(safe_title.unwrap_or_else(|| "Screen tool".into()));
        *tool_name = Some("goat_screen_run".into());
        *input = serde_json::Value::Null;
        *output = None;
        *output_omitted = None;
        *tool_summary = merged_meta.as_ref().and_then(format_screen_run_summary);
        *output_meta = merged_meta.map(|sr| {
            Box::new(crate::tool_output_meta::CompactToolOutput {
                screen_run: Some(sr),
                ..Default::default()
            })
        });
    }
}

/// Deepest goat_call nesting a resolver follows; deeper routes have no target (fail closed).
pub const MAX_DISPATCH_DEPTH: usize = 8;

/// Resolve a GOAT dispatcher target without retaining its arguments. Ambiguous or unresolved
/// nested dispatchers return null so screen redaction remains fail-closed.
/// The target spellings follow v1 callArguments.ts; entry aliases must match as written.
pub fn goat_call_target(arguments: &serde_json::Value) -> serde_json::Value {
    use serde_json::Value;
    let mut arguments = arguments;
    let mut depth = 0;
    loop {
        if depth > MAX_DISPATCH_DEPTH {
            return Value::Null;
        }
        let Some(object) = arguments.as_object() else {
            return Value::Null;
        };
        let mut spellings: Vec<&Value> = ["path", "name", "tool"]
            .into_iter()
            .filter_map(|key| object.get(key))
            .collect();
        let joined = match (object.get("resource"), object.get("verb")) {
            (Some(Value::String(resource)), Some(Value::String(verb))) => {
                Some(Value::from(format!("{resource}.{verb}")))
            }
            (None, None) => None,
            _ => return Value::Null,
        };
        spellings.extend(joined.as_ref());
        let args: Vec<&Value> = ["args", "arguments", "input"]
            .into_iter()
            .filter_map(|key| object.get(key))
            .collect();
        let Some(Value::String(path)) = spellings.first().copied() else {
            return Value::Null;
        };
        let agree = spellings.iter().all(|s| s.as_str() == Some(path.as_str()))
            && args.windows(2).all(|pair| pair[0] == pair[1]);
        if !agree || path.chars().count() > 200 || path.contains(['\n', '\r']) {
            return Value::Null;
        }
        if matches!(path.as_str(), "surface.call" | "goat_call") {
            let Some(nested) = args.first() else {
                return Value::Null;
            };
            arguments = nested;
            depth += 1;
        } else {
            return serde_json::json!({ "path": path });
        }
    }
}

/// Strip at most one known Antigravity / MCP display wrapper and optional `default_api:`
/// namespace prefix, returning `None` if empty or containing whitespace (never matches
/// multi-word natural-language sentences).
fn canonical_tool_token(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let inner = if let Some(rest) = trimmed
        .strip_prefix("Running ")
        .or_else(|| trimmed.strip_prefix("Ran "))
    {
        rest.trim()
    } else if let Some(rest) = trimmed
        .strip_prefix("Run ")
        .or_else(|| trimmed.strip_prefix("MCP Tool: "))
        .or_else(|| trimmed.strip_prefix("MCP Tool "))
    {
        let rest = rest.trim();
        rest.strip_suffix('?').unwrap_or(rest)
    } else {
        trimmed
    };
    let inner = inner
        .strip_suffix(" (goat MCP Server)")
        .unwrap_or(inner)
        .trim();
    if inner.is_empty() || inner.chars().any(char::is_whitespace) {
        return None;
    }
    let inner = inner
        .get(..12)
        .filter(|prefix| prefix.eq_ignore_ascii_case("default_api:"))
        .map_or(inner, |_| &inner[12..]);
    // GOAT's MCP server also runs goat_call under its path and goat_<path> names.
    match inner {
        "surface.call" | "goat_surface_call" => Some("goat_call"),
        _ => (!inner.is_empty()).then_some(inner),
    }
}

fn is_prefixed_goat_id(id: &str, suffix: &str) -> bool {
    let tool = suffix.strip_prefix('_').unwrap_or(suffix);
    let (rest, sep_ok): (&str, fn(&str) -> Option<&str>) =
        if let Some(r) = id.strip_prefix("mcp__goat-") {
            (r, |v| v.strip_suffix("__"))
        } else if let Some(r) = id.strip_prefix("mcp_goat-") {
            (r, |v| v.strip_suffix('_'))
        } else if let Some(r) = id.strip_prefix("@goat-") {
            (r, |v| v.strip_suffix('/'))
        } else if let Some(r) = id.strip_prefix("goat-") {
            (r, |v| {
                v.strip_suffix("__")
                    .or_else(|| v.strip_suffix('_'))
                    .or_else(|| v.strip_suffix('.'))
                    .or_else(|| v.strip_suffix('/'))
                    .or_else(|| v.strip_suffix(':'))
            })
        } else {
            return false;
        };
    let Some(before_tool) = rest.strip_suffix(tool) else {
        return false;
    };
    let Some(thread_part) = sep_ok(before_tool) else {
        return false;
    };
    !thread_part.is_empty()
        && thread_part
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// True when `input` carries a native shell command payload (`CommandLine` / `command` / `cmd`).
pub fn has_shell_command_input(input: &serde_json::Value) -> bool {
    input.as_object().is_some_and(|object| {
        [
            "CommandLine",
            "command_line",
            "commandLine",
            "command",
            "cmd",
        ]
        .iter()
        .any(|key| object.get(*key).is_some_and(|v| !v.is_null()))
    })
}

/// True when `input` carries an explicit cell-code (`code` / `script`) or MCP routing field
/// (`server` / `ServerName` / `tool` / `ToolName` / `tool_name` / `path` / `args` / `arguments` /
/// `Arguments` / `tool_input`). A decoy shell key alongside any of these fields must never
/// suppress fail-closed screen identity checks or redaction.
pub fn has_cell_or_mcp_routing_input(input: &serde_json::Value) -> bool {
    input.as_object().is_some_and(|object| {
        [
            "code",
            "script",
            "server",
            "ServerName",
            "tool",
            "ToolName",
            "tool_name",
            "path",
            "args",
            "arguments",
            "Arguments",
            "tool_input",
        ]
        .iter()
        .any(|key| object.get(*key).is_some_and(|v| !v.is_null()))
    })
}

/// True when `input` looks like a pure native shell command payload (`CommandLine` / `command` /
/// `cmd`) with no cell-code or MCP routing fields.
pub fn is_pure_shell_command_input(input: &serde_json::Value) -> bool {
    has_shell_command_input(input) && !has_cell_or_mcp_routing_input(input)
}

/// True when `raw` is a single canonical direct GOAT screen tool token (with optional single
/// Antigravity/MCP display wrapper), never a multi-word natural-language sentence.
pub fn is_direct_screen_tool_name(raw: &str) -> bool {
    canonical_tool_token(raw).is_some_and(|id| {
        matches!(
            id,
            "goat_screen_run"
                | "goat_goat_screen_run"
                | "goat__goat_screen_run"
                | "mcp__goat__goat_screen_run"
                | "mcp_goat_goat_screen_run"
                | "goat/goat_screen_run"
                | "goat.goat_screen_run"
                | "goat:goat_screen_run"
                | "@goat/goat_screen_run"
        ) || is_prefixed_goat_id(id, "_goat_screen_run")
            || id.eq_ignore_ascii_case("screen.run")
            || id.eq_ignore_ascii_case("mcp__goat__screen.run")
            || id.eq_ignore_ascii_case("mcp_goat_screen.run")
            || id.eq_ignore_ascii_case("goat__screen.run")
            || id.eq_ignore_ascii_case("goat/screen.run")
            || id.eq_ignore_ascii_case("goat.screen.run")
    })
}

/// Classify before provider payloads are bounded: truncation can discard the nested path.
/// Unambiguous Universal Code Mode (`goat_run` / `code.run`) calls return `false` here; use
/// [is_code_run_tool_call] or [is_cell_tool_call] when matching Code Mode calls.
///
/// Strict canonical tool identity matching only: never matches arbitrary words inside
/// natural-language titles, while decoy shell keys never bypass direct or MCP proxy identity.
///
/// A GOAT dispatcher (`goat_call`) whose target does not resolve (no path, conflicting spellings,
/// missing or disagreeing wrapper arguments, conflicting nested routing) still answers `true`
/// here (fail closed); [is_unresolved_goat_call] tells it apart so it is named honestly.
pub fn is_screen_tool_call(name: Option<&str>, input: &serde_json::Value) -> bool {
    screen_class(name, input) != ScreenClass::No
}

/// True when a tool call is GOAT's dispatcher (`goat_call`, directly or through an MCP proxy such
/// as Antigravity's `call_mcp_tool`) whose target GOAT cannot resolve: no `path`, conflicting
/// spellings or routing, or missing / disagreeing / unparseable wrapper arguments. Such a call is
/// still treated as a screen call for redaction and approvals (fail closed), but it is not GOAT's
/// screen tool and is labelled [UNRESOLVED_GOAT_CALL_TITLE].
pub fn is_unresolved_goat_call(name: Option<&str>, input: &serde_json::Value) -> bool {
    screen_class(name, input) == ScreenClass::Unresolved
}

/// The title a redacted unresolved goat_call shows (see [is_unresolved_goat_call]).
pub const UNRESOLVED_GOAT_CALL_TITLE: &str = "goat_call (unresolved target)";

/// Longest JSON-string proxy `Arguments` that routing parses; a longer one does not resolve.
pub const MAX_STRING_ARGUMENTS_BYTES: usize = 256 * 1024;

/// A proxy's `Arguments` sent as a JSON string (Antigravity's `call_mcp_tool` types it as raw
/// JSON): the object it encodes, or None. Strict, so a string never resolves where the object would
/// not: the size is checked before parsing, the text must be one JSON object, and a key repeated in
/// any object (which parsers resolve differently) rejects it.
pub fn parse_string_arguments(text: &str) -> Option<serde_json::Value> {
    use serde::de::{DeserializeSeed, Deserializer, Error, MapAccess, SeqAccess, Visitor};
    use serde_json::{Map, Number, Value};

    struct Strict;
    impl<'de> DeserializeSeed<'de> for Strict {
        type Value = Value;
        fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Value, D::Error> {
            deserializer.deserialize_any(self)
        }
    }
    impl<'de> Visitor<'de> for Strict {
        type Value = Value;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("JSON without repeated keys")
        }
        fn visit_bool<E: Error>(self, v: bool) -> Result<Value, E> {
            Ok(Value::Bool(v))
        }
        fn visit_i64<E: Error>(self, v: i64) -> Result<Value, E> {
            Ok(Value::from(v))
        }
        fn visit_u64<E: Error>(self, v: u64) -> Result<Value, E> {
            Ok(Value::from(v))
        }
        fn visit_f64<E: Error>(self, v: f64) -> Result<Value, E> {
            Number::from_f64(v)
                .map(Value::Number)
                .ok_or_else(|| E::custom("not a JSON number"))
        }
        fn visit_str<E: Error>(self, v: &str) -> Result<Value, E> {
            Ok(Value::String(v.to_owned()))
        }
        fn visit_unit<E: Error>(self) -> Result<Value, E> {
            Ok(Value::Null)
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
            let mut out = Vec::new();
            while let Some(value) = seq.next_element_seed(Strict)? {
                out.push(value);
            }
            Ok(Value::Array(out))
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
            let mut out = Map::new();
            while let Some(key) = map.next_key::<String>()? {
                if out.contains_key(&key) {
                    return Err(A::Error::custom("repeated key"));
                }
                let value = map.next_value_seed(Strict)?;
                out.insert(key, value);
            }
            Ok(Value::Object(out))
        }
    }

    if text.len() > MAX_STRING_ARGUMENTS_BYTES {
        return None;
    }
    let mut deserializer = serde_json::Deserializer::from_str(text);
    let value = Strict.deserialize(&mut deserializer).ok()?;
    deserializer.end().ok()?;
    value.is_object().then_some(value)
}

/// A wrapper's arguments value as routing reads it: a JSON-string object decoded by
/// [parse_string_arguments], anything else as it is (a non-object never resolves).
fn proxy_arguments(value: &serde_json::Value) -> std::borrow::Cow<'_, serde_json::Value> {
    match value.as_str().and_then(parse_string_arguments) {
        Some(parsed) => std::borrow::Cow::Owned(parsed),
        None => std::borrow::Cow::Borrowed(value),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScreenClass {
    No,
    Screen,
    /// A GOAT dispatcher whose target does not resolve.
    Unresolved,
}

/// GOAT's dispatcher named as an MCP tool identity (`tool_name` / `ToolName`).
fn is_dispatcher_identity(name: &str) -> bool {
    matches!(
        name,
        "goat_call"
            | "goat_goat_call"
            | "goat__goat_call"
            | "mcp__goat__goat_call"
            | "mcp_goat_goat_call"
    ) || is_prefixed_goat_id(name, "_goat_call")
        || matches!(name, "surface.call" | "goat_surface_call")
}

/// True when any level of a (possibly nested) goat_call route names another tool or server: such a
/// route is never trusted to reach the target its `path` spells.
fn nested_routing_conflict(args: &serde_json::Value) -> bool {
    use serde_json::Value;
    let mut level = args;
    for _ in 0..=MAX_DISPATCH_DEPTH {
        for key in ["tool_name", "ToolName"] {
            if level
                .get(key)
                .is_some_and(|v| !v.as_str().is_some_and(is_dispatcher_identity))
            {
                return true;
            }
        }
        for key in ["server", "ServerName"] {
            if level.get(key).is_some_and(|v| v.as_str() != Some("goat")) {
                return true;
            }
        }
        let path = ["path", "name", "tool"]
            .iter()
            .find_map(|key| level.get(key).and_then(Value::as_str));
        let joined = level
            .get("resource")
            .and_then(Value::as_str)
            .zip(level.get("verb").and_then(Value::as_str))
            .map(|(r, v)| format!("{r}.{v}"));
        if !matches!(
            path.or(joined.as_deref()),
            Some("surface.call" | "goat_call")
        ) {
            return false;
        }
        let Some(next) = ["args", "arguments", "input"]
            .iter()
            .find_map(|key| level.get(key))
        else {
            return false;
        };
        level = next;
    }
    false
}

fn screen_class(name: Option<&str>, input: &serde_json::Value) -> ScreenClass {
    use serde_json::Value;
    if is_code_run_tool_call(name, input) {
        return ScreenClass::No;
    }
    fn direct(raw: &str) -> bool {
        is_direct_screen_tool_name(raw)
    }
    fn dispatcher(raw: &str) -> bool {
        canonical_tool_token(raw).is_some_and(|id| {
            matches!(
                id,
                "goat_call"
                    | "goat_goat_call"
                    | "goat__goat_call"
                    | "mcp__goat__goat_call"
                    | "mcp_goat_goat_call"
                    | "goat/goat_call"
                    | "goat.goat_call"
                    | "goat:goat_call"
                    | "@goat/goat_call"
            ) || is_prefixed_goat_id(id, "_goat_call")
        })
    }
    let own = name.unwrap_or_default().trim();
    if direct(own) {
        return ScreenClass::Screen;
    }
    let proxy = own.is_empty()
        || own == "MCP Tool"
        || own.starts_with("MCP Tool ")
        || own.starts_with("MCP Tool:")
        || canonical_tool_token(own).is_some_and(|tok| matches!(tok, "use_tool" | "call_mcp_tool"));
    let object = input.as_object();
    let get = |key: &str| object.and_then(|o| o.get(key));
    // `tool` is also a route spelling, unless a server identifies it as an MCP tool.
    let has_server = get("server").is_some() || get("ServerName").is_some();
    let identities = [
        get("tool_name"),
        get("ToolName"),
        if has_server { get("tool") } else { None },
    ];
    // Identity aliases that name different tools, one of them GOAT's dispatcher: which tool runs
    // is unknown, so it is an unresolved goat_call even if another alias names the screen tool.
    {
        let named: Vec<&Value> = identities.iter().flatten().copied().collect();
        if named.windows(2).any(|pair| pair[0] != pair[1])
            && named
                .iter()
                .any(|v| v.as_str().is_some_and(|s| is_dispatcher_identity(s.trim())))
        {
            return ScreenClass::Unresolved;
        }
    }
    if ["tool", "name"]
        .iter()
        .any(|key| get(key).and_then(Value::as_str).is_some_and(direct))
        || identities
            .iter()
            .flatten()
            .any(|v| v.as_str().is_some_and(direct))
    {
        return ScreenClass::Screen;
    }
    let embedded_dispatcher = identities
        .iter()
        .flatten()
        .any(|v| v.as_str().is_some_and(dispatcher));
    let is_dispatcher = dispatcher(own) || (proxy && embedded_dispatcher);
    if !is_dispatcher {
        if get("tool_name").is_some()
            && ["path", "name", "resource", "verb"]
                .iter()
                .any(|key| get(key).is_some())
            && goat_call_target(input)
                .get("path")
                .and_then(Value::as_str)
                .is_none_or(|path| matches!(path, "screen.run" | "goat_screen_run"))
        {
            return ScreenClass::Screen;
        }
        let proxy_to_goat = !own.is_empty()
            && proxy
            && identities.iter().all(|v| v.is_none())
            && [get("server"), get("ServerName")]
                .iter()
                .flatten()
                .all(|v| v.as_str() == Some("goat"));
        return if proxy_to_goat {
            ScreenClass::Screen
        } else {
            ScreenClass::No
        };
    }
    if [get("server"), get("ServerName")]
        .iter()
        .flatten()
        .any(|v| v.as_str() != Some("goat"))
    {
        // Names another server: not known to be GOAT's dispatcher, so it keeps the generic
        // fail-closed screen class.
        return ScreenClass::Screen;
    }
    if identities
        .iter()
        .flatten()
        .any(|v| !v.as_str().is_some_and(is_dispatcher_identity))
    {
        // GOAT's dispatcher with an alias naming another tool: which one runs is unknown.
        return ScreenClass::Unresolved;
    }
    // From here on the call is GOAT's dispatcher: anything that keeps its target from resolving is
    // an unresolved goat_call (still fail closed), never GOAT's screen tool.
    let route_fields = ["path", "name", "resource", "verb"];
    let is_wrapper = has_server
        || get("ToolName").is_some()
        || (get("tool_name").is_some() && !route_fields.iter().any(|k| get(k).is_some()));
    let args = if is_wrapper {
        let values: Vec<_> = ["tool_input", "Arguments", "arguments", "args", "input"]
            .iter()
            .filter_map(|key| get(key))
            .map(proxy_arguments)
            .collect();
        if values.is_empty() || !values.windows(2).all(|p| p[0] == p[1]) {
            return ScreenClass::Unresolved;
        }
        values.into_iter().next().expect("non-empty")
    } else {
        std::borrow::Cow::Borrowed(input)
    };
    if nested_routing_conflict(&args) {
        return ScreenClass::Unresolved;
    }
    match goat_call_target(&args).get("path").and_then(Value::as_str) {
        Some("screen.run" | "goat_screen_run") => ScreenClass::Screen,
        Some(_) => ScreenClass::No,
        None => ScreenClass::Unresolved,
    }
}

/// True when a tool call is GOAT's own Universal Code Mode runner (`goat_run` / `goat_code_run` /
/// `goat_call` targeting `code.run`). Unlike [is_screen_tool_call] (which covers both screen and
/// code cells for log redaction), this distinguishes Code Mode calls from `goat_screen_run` so
/// ACP normalization preserves `goat_run` identity instead of relabelling it as `goat_screen_run`.
///
/// Strict identity matching only: never matches arbitrary tokens inside free-text titles or shell
/// command payloads (e.g. `"Run echo goat_run && rm -rf /"` or `"Bash: goat_run"`).
pub fn is_code_run_tool_call(name: Option<&str>, input: &serde_json::Value) -> bool {
    use serde_json::Value;

    fn is_direct_code_run_id(id: &str) -> bool {
        matches!(
            id,
            "goat_run"
                | "goat_goat_run"
                | "goat__goat_run"
                | "mcp__goat__goat_run"
                | "mcp_goat_goat_run"
                | "goat/goat_run"
                | "goat.goat_run"
                | "goat:goat_run"
                | "@goat/goat_run"
                | "goat_code_run"
                | "goat_goat_code_run"
                | "goat__goat_code_run"
                | "mcp__goat__goat_code_run"
                | "mcp_goat_goat_code_run"
                | "goat/goat_code_run"
                | "goat.goat_code_run"
                | "goat:goat_code_run"
                | "@goat/goat_code_run"
        ) || is_prefixed_goat_id(id, "_goat_run")
            || is_prefixed_goat_id(id, "_goat_code_run")
            || id.eq_ignore_ascii_case("code.run")
            || id.eq_ignore_ascii_case("mcp__goat__code.run")
            || id.eq_ignore_ascii_case("mcp_goat_code.run")
            || id.eq_ignore_ascii_case("goat__code.run")
            || id.eq_ignore_ascii_case("goat/code.run")
            || id.eq_ignore_ascii_case("goat.code.run")
    }

    fn is_qualified_code_run_id(id: &str) -> bool {
        matches!(
            id,
            "goat_goat_run"
                | "goat__goat_run"
                | "mcp__goat__goat_run"
                | "mcp_goat_goat_run"
                | "goat/goat_run"
                | "goat.goat_run"
                | "goat:goat_run"
                | "@goat/goat_run"
                | "goat_goat_code_run"
                | "goat__goat_code_run"
                | "mcp__goat__goat_code_run"
                | "mcp_goat_goat_code_run"
                | "goat/goat_code_run"
                | "goat.goat_code_run"
                | "goat:goat_code_run"
                | "@goat/goat_code_run"
        ) || is_prefixed_goat_id(id, "_goat_run")
            || is_prefixed_goat_id(id, "_goat_code_run")
            || id.eq_ignore_ascii_case("mcp__goat__code.run")
            || id.eq_ignore_ascii_case("mcp_goat_code.run")
            || id.eq_ignore_ascii_case("goat__code.run")
            || id.eq_ignore_ascii_case("goat/code.run")
            || id.eq_ignore_ascii_case("goat.code.run")
    }

    fn is_dispatcher_id(id: &str) -> bool {
        matches!(
            id,
            "goat_call"
                | "goat_goat_call"
                | "goat__goat_call"
                | "mcp__goat__goat_call"
                | "mcp_goat_goat_call"
                | "goat/goat_call"
                | "goat.goat_call"
                | "goat:goat_call"
                | "@goat/goat_call"
                | "surface.call"
                | "goat_surface_call"
        ) || is_prefixed_goat_id(id, "_goat_call")
    }

    fn is_qualified_dispatcher_id(id: &str) -> bool {
        matches!(
            id,
            "goat_goat_call"
                | "goat__goat_call"
                | "mcp__goat__goat_call"
                | "mcp_goat_goat_call"
                | "goat/goat_call"
                | "goat.goat_call"
                | "goat:goat_call"
                | "@goat/goat_call"
        ) || is_prefixed_goat_id(id, "_goat_call")
    }

    fn direct_code_run(raw: &str) -> bool {
        canonical_tool_token(raw).is_some_and(is_direct_code_run_id)
    }

    fn dispatcher(raw: &str) -> bool {
        canonical_tool_token(raw).is_some_and(is_dispatcher_id)
    }

    fn is_proxy_name(raw: &str) -> bool {
        let trimmed = raw.trim();
        if trimmed.is_empty()
            || trimmed == "MCP Tool"
            || trimmed.starts_with("MCP Tool ")
            || trimmed.starts_with("MCP Tool:")
        {
            return true;
        }
        canonical_tool_token(trimmed).is_some_and(|tok| matches!(tok, "use_tool" | "call_mcp_tool"))
    }

    let object = input.as_object();
    let get = |key: &str| object.and_then(|o| o.get(key));
    if has_shell_command_input(input) {
        return false;
    }
    if [get("server"), get("ServerName")]
        .iter()
        .flatten()
        .any(|v| v.as_str() != Some("goat"))
    {
        return false;
    }
    let has_server = get("server").is_some() || get("ServerName").is_some();
    let identities = [
        get("tool_name"),
        get("ToolName"),
        if has_server { get("tool") } else { None },
    ];
    let own = name.unwrap_or_default().trim();
    if direct_code_run(own) {
        if identities
            .iter()
            .flatten()
            .any(|v| !v.as_str().map(str::trim).is_some_and(is_direct_code_run_id))
        {
            return false;
        }
        return true;
    }
    let proxy = is_proxy_name(own);
    let embedded_direct = identities.iter().flatten().any(|v| {
        v.as_str().map(str::trim).is_some_and(|id| {
            if has_server {
                is_direct_code_run_id(id)
            } else {
                is_qualified_code_run_id(id)
            }
        })
    }) && identities.iter().flatten().all(|v| {
        v.as_str().map(str::trim).is_some_and(|id| {
            if has_server {
                is_direct_code_run_id(id)
            } else {
                is_qualified_code_run_id(id)
            }
        })
    });
    if proxy && embedded_direct {
        return true;
    }
    let embedded_id = |v: &&Value| {
        v.as_str().map(str::trim).is_some_and(|id| {
            if has_server {
                is_dispatcher_id(id)
            } else {
                is_qualified_dispatcher_id(id)
            }
        })
    };
    // Every identity alias must name the dispatcher: one foreign alias makes the route unresolved
    // (C-gate review), never Code Mode.
    let embedded_dispatcher = identities.iter().flatten().any(embedded_id)
        && identities.iter().flatten().all(embedded_id);
    let own_dispatcher = dispatcher(own)
        && !identities
            .iter()
            .flatten()
            .any(|v| !v.as_str().map(str::trim).is_some_and(is_dispatcher_id));
    if !(own_dispatcher || (proxy && embedded_dispatcher)) {
        return false;
    }
    let route_fields = ["path", "name", "resource", "verb"];
    let is_wrapper = has_server
        || get("ToolName").is_some()
        || (get("tool_name").is_some() && !route_fields.iter().any(|k| get(k).is_some()));
    let args = if is_wrapper {
        let values: Vec<_> = ["tool_input", "Arguments", "arguments", "args", "input"]
            .iter()
            .filter_map(|key| get(key))
            .map(proxy_arguments)
            .collect();
        if values.is_empty() || !values.windows(2).all(|p| p[0] == p[1]) {
            return false;
        }
        values.into_iter().next().expect("non-empty")
    } else {
        std::borrow::Cow::Borrowed(input)
    };
    // A nested route naming another tool or server is unresolved, never Code Mode.
    if nested_routing_conflict(&args) {
        return false;
    }
    matches!(
        goat_call_target(&args).get("path").and_then(Value::as_str),
        Some("code.run" | "goat_run" | "goat_code_run")
    )
}

#[cfg(test)]
mod screen_identity_regressions {
    use super::*;
    use serde_json::json;

    #[test]
    fn named_tools_and_conflicting_wrappers_fail_closed() {
        for (name, input) in [
            (
                "goat_call",
                json!({"path":"screen.run", "tool_name":"other__read"}),
            ),
            ("goat_screen_run", json!({"tool_name":"other__read"})),
            (
                "use_tool",
                json!({"tool_name":"goat__goat_call", "path":"screen.run"}),
            ),
            (
                "generic",
                json!({"tool_name":"other__read", "path":"screen.run"}),
            ),
        ] {
            assert!(is_screen_tool_call(Some(name), &input), "{name}: {input}");
        }
    }

    #[test]
    fn code_run_matches_only_strict_goat_mcp_identities_and_rejects_shell_titles() {
        for (name, input) in [
            (Some("goat_run"), json!({"code": "return 1"})),
            (Some("goat__goat_run"), json!({"code": "return 1"})),
            (Some("mcp__goat__goat_run"), json!({"code": "return 1"})),
            (Some("mcp_goat_goat_run"), json!({"code": "return 1"})),
            (Some("goat_code_run"), json!({"code": "return 1"})),
            (
                Some("mcp__goat__goat_code_run"),
                json!({"code": "return 1"}),
            ),
            (Some("mcp_goat_goat_code_run"), json!({"code": "return 1"})),
            (Some("default_api:goat_run"), json!({"code": "return 1"})),
            (
                Some("default_api:mcp_goat_goat_run"),
                json!({"code": "return 1"}),
            ),
            (Some("Running goat_run"), json!({"code": "return 1"})),
            (
                Some("Running mcp_goat_goat_run"),
                json!({"code": "return 1"}),
            ),
            (Some("Run mcp_goat_goat_run?"), json!({"code": "return 1"})),
            (Some("MCP Tool: goat/goat_run"), json!({"code": "return 1"})),
            (
                Some("MCP Tool goat_run"),
                json!({"ServerName": "goat", "ToolName": "goat_run", "Arguments": {"code": "1"}}),
            ),
            (
                Some("use_tool"),
                json!({"tool_name": "goat__goat_run", "tool_input": {"code": "1"}}),
            ),
            (
                Some("mcp__goat__goat_call"),
                json!({"path": "code.run", "args": {"code": "return 1"}}),
            ),
            (
                Some("MCP Tool goat_call"),
                json!({"ServerName": "goat", "ToolName": "goat_call", "Arguments": {"path": "code.run", "args": {"code": "1"}}}),
            ),
        ] {
            assert!(
                is_code_run_tool_call(name, &input),
                "expected code_run match for {name:?}: {input}"
            );
        }

        for (name, input) in [
            (Some("Run echo goat_run && rm -rf /"), json!({})),
            (
                Some("Run echo goat_run && rm -rf /"),
                json!({"CommandLine": "echo goat_run && rm -rf /"}),
            ),
            (Some("Bash: goat_run"), json!({})),
            (Some("bash: code.run"), json!({})),
            (Some("Execute goat_run now"), json!({})),
            (Some("MCP Tool: other/goat_run"), json!({})),
            (Some("mcp__other__goat_run"), json!({})),
            (
                Some("goat_run"),
                json!({"command": "echo goat_run && rm -rf /"}),
            ),
            (Some("goat_run"), json!({"CommandLine": "rm -rf /"})),
            (Some("code.run"), json!({"command": "./code.run"})),
            (
                Some("MCP Tool goat_run"),
                json!({"ServerName": "other", "ToolName": "goat_run"}),
            ),
            (
                Some("MCP Tool goat_run"),
                json!({"ServerName": "goat", "ToolName": "goat_thread_read"}),
            ),
            (Some("Bash"), json!({"tool_name": "goat_run"})),
            (
                Some("Run echo goat_call"),
                json!({"path": "code.run", "args": {"code": "1"}}),
            ),
        ] {
            assert!(
                !is_code_run_tool_call(name, &input),
                "must NOT match code_run for {name:?}: {input}"
            );
        }

        // Shell commands mentioning `goat_run` must not trip `is_screen_tool_call` either.
        assert!(!is_screen_tool_call(
            Some("Run echo goat_run && rm -rf /"),
            &json!({"command": "echo goat_run && rm -rf /"}),
        ));
        assert!(!is_screen_tool_call(Some("Bash: goat_run"), &json!({})));
    }

    #[test]
    fn opencode_prefixed_goat_screen_tools_are_classified_and_redacted() {
        for (name, input) in [
            ("goat_goat_run", json!({"code": "return 1"})),
            ("goat_goat_code_run", json!({"code": "return 1"})),
            ("goat-thr_123_goat_run", json!({"code": "return 1"})),
            ("goat-thr_123_goat_code_run", json!({"code": "return 1"})),
        ] {
            assert!(
                is_code_run_tool_call(Some(name), &input),
                "expected code_run tool call for {name}: {input}"
            );
            assert!(
                !is_screen_tool_call(Some(name), &input),
                "code_run tool call must stay separated from screen redaction for {name}"
            );
        }
        for (name, input) in [
            (
                "goat_goat_screen_run",
                json!({"code": "return await screen.capture()"}),
            ),
            (
                "goat_goat_call",
                json!({"path": "screen.run", "args": {"code": "secret()"}}),
            ),
            (
                "goat-thr_123_goat_screen_run",
                json!({"code": "return await screen.capture()"}),
            ),
            (
                "goat-a1b2c3d4e5f60718_goat_screen_run",
                json!({"code": "return await screen.click(1, 2)"}),
            ),
            ("goat-thr-123_goat_screen_run", json!({"code": "return 1"})),
            (
                "goat-thr_123_goat_call",
                json!({"path": "screen.run", "args": {"code": "secret()"}}),
            ),
            (
                "use_tool",
                json!({
                    "tool_name": "goat-thr_123_goat_call",
                    "tool_input": {"path": "screen.run", "args": {"code": "secret()"}}
                }),
            ),
        ] {
            assert!(
                is_screen_tool_call(Some(name), &input),
                "expected screen tool call for {name}: {input}"
            );
            let mut item = TurnItem {
                id: ItemId::new("it-1"),
                thread_id: ThreadId::new("thr_123"),
                run_id: Some(RunId::new("run-1")),
                provider_thread_id: None,
                provider_turn_id: None,
                native_item_ref: None,
                parent_item_id: None,
                ordinal: 0,
                status: TurnItemStatus::Completed,
                title: Some("Typed password into login form".into()),
                started_at: None,
                completed_at: None,
                updated_at: "2026-12-02T00:00:00Z".into(),
                body: TurnItemBody::DynamicTool {
                    tool_name: Some(name.into()),
                    input: input.clone(),
                    output: Some(json!({"secret": "value"})),
                    output_omitted: Some(false),
                    tool_summary: Some("sensitive summary".into()),
                    output_meta: None,
                },
            };
            item.redact_screen_tool();
            assert_eq!(item.title.as_deref(), Some("Screen tool"));
            let TurnItemBody::DynamicTool {
                tool_name,
                input,
                output,
                output_omitted,
                tool_summary,
                output_meta,
            } = item.body
            else {
                unreachable!()
            };
            assert_eq!(tool_name.as_deref(), Some("goat_screen_run"));
            assert_eq!(input, serde_json::Value::Null);
            assert!(output.is_none());
            assert!(output_omitted.is_none());
            assert!(tool_summary.is_none());
            assert!(output_meta.is_none());
        }

        // Unrelated names and non-screen goat_call routes must NOT be classified as screen calls.
        for (name, input) in [
            ("my-goat-foo", json!({})),
            ("my-goat-thr_123_goat_screen_run", json!({})),
            ("goat-_goat_screen_run", json!({})),
            ("goat-bad space_goat_screen_run", json!({})),
            (
                "Inspect transcript for goat_screen_run receipts",
                json!({"CommandLine": "python3 -c 'print(\"goat_screen_run\")'"}),
            ),
            ("Inspect transcript for goat_screen_run receipts", json!({})),
            (
                "Run echo goat_screen_run && ls",
                json!({"command": "echo goat_screen_run && ls"}),
            ),
            (
                "goat-thr_123_goat_call",
                json!({"path": "thread.read", "args": {"threadId": "thr_123"}}),
            ),
            (
                "use_tool",
                json!({
                    "tool_name": "goat-thr_123_goat_call",
                    "tool_input": {"path": "thread.read", "args": {"threadId": "thr_123"}}
                }),
            ),
        ] {
            assert!(
                !is_screen_tool_call(Some(name), &input),
                "must NOT classify {name} ({input}) as screen tool call"
            );
        }

        // Prefixed `goat-*` MCP server names (including Codex `goat-direct.goat_call`) must
        // classify screen targets fail-closed while preserving known non-screen routes.
        for name in [
            "goat-direct.goat_call",
            "goat-direct__goat_call",
            "goat-direct/goat_call",
            "goat-direct:goat_call",
            "mcp__goat-direct__goat_call",
            "mcp_goat-direct_goat_call",
            "@goat-direct/goat_call",
            "goat-thr_123.goat_call",
        ] {
            assert!(
                is_screen_tool_call(
                    Some(name),
                    &json!({"path": "screen.run", "args": {"code": "x"}})
                ),
                "must classify screen target on {name} as screen tool call"
            );
            assert!(
                !is_screen_tool_call(
                    Some(name),
                    &json!({"path": "html.render", "args": {"html": "<p>ok</p>"}})
                ),
                "must NOT classify non-screen target on {name} as screen tool call"
            );
        }
        for name in [
            "goat-direct.goat_screen_run",
            "mcp__goat-direct__goat_screen_run",
            "goat-thr_123/goat_screen_run",
        ] {
            assert!(
                is_screen_tool_call(Some(name), &json!({})),
                "must classify direct prefixed screen tool {name}"
            );
        }

        // Decoy shell keys must NEVER bypass direct screen tool names or explicit MCP proxies.
        for (name, input) in [
            ("goat_screen_run", json!({"code": "x", "cmd": "decoy"})),
            (
                "use_tool",
                json!({"tool_name": "goat_screen_run", "CommandLine": "decoy"}),
            ),
            (
                "goat_screen_run",
                json!({"CommandLine": "rg goat_screen_run logs/"}),
            ),
        ] {
            assert!(
                is_screen_tool_call(Some(name), &input),
                "decoy shell keys must NOT bypass screen classification for {name} ({input})"
            );
        }
    }
}

/// The `type`-tagged part of a [TurnItem].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum TurnItemBody {
    UserMessage {
        created_by: Actor,
        creation_source: CreationSource,
        message_id: MessageId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        sender_thread_id: Option<ThreadId>,
        input_intent: UserMessageInputIntent,
        text: String,
        attachments: Vec<ChatAttachment>,
    },
    AssistantMessage {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        phase: Option<AssistantMessagePhase>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        delivery: Option<AssistantDelivery>,
        message_id: MessageId,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        attachments: Option<Vec<ChatAttachment>>,
        streaming: bool,
    },
    Reasoning {
        text: String,
        streaming: bool,
    },
    ProposedPlan {
        plan_id: PlanId,
        markdown: String,
        streaming: bool,
    },
    TodoList {
        plan_id: PlanId,
        steps: Vec<PlanStep>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        explanation: Option<String>,
    },
    UserInputRequest {
        request_id: RequestId,
        questions: Vec<UserInputQuestion>,
        /// Durable producer evidence that every source question had text and the request was not
        /// made by a provider-native subagent. Absent/false fails closed during host recovery.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        restart_message_eligible: Option<bool>,
    },
    ApprovalRequest {
        request_id: RequestId,
        request_kind: ProviderRequestKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        prompt: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        reason: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        options: Option<Vec<ApprovalOption>>,
    },
    FileChange {
        file_name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        additions: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        deletions: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        diff_str: Option<String>,
        /// This edit alone as a git-style patch. Omitted from the log; read it from the engine.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        patch: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        patch_omitted: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        changes: Option<Vec<FileChangeDetail>>,
    },
    CommandExecution {
        input: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        command_actions: Option<Vec<CommandAction>>,
        /// Omitted from the log line (`outputOmitted: true`): the host keeps it, redacted and capped
        /// to its end, in the item's blob (`ItemCompleted.blob`), and `get_turn_item` returns it; older lines
        /// have no blob and only the engine can re-read it. An empty output stays on the line.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        output: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        output_omitted: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        output_indicates_failure: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        exit_code: Option<i32>,
    },
    WebSearch {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        patterns: Option<Vec<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        results: Option<Vec<WebSearchResult>>,
    },
    /// Part 3: a file search by the engine (v1 `file_search`).
    FileSearch {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        pattern: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        results: Option<Vec<FileSearchResult>>,
    },
    /// Part 3: a turn checkpoint and the files it changed (v1 `checkpoint`).
    Checkpoint {
        checkpoint_id: CheckpointId,
        scope_id: CheckpointScopeId,
        files: Vec<CheckpointFileSummary>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        files_total: Option<CheckpointFileTotals>,
    },
    /// Part 3: this thread started another thread (v1 `thread_created`).
    ThreadCreated {
        target_thread_id: ThreadId,
        target_run_id: Option<RunId>,
        target_provider_instance_id: ProviderInstanceId,
        target_model: String,
        /// GOAT 2: the machine the thread was started on when it is another machine (a remote
        /// `thread.launch`): its R-E device id and name, the same [crate::MachineRef] as
        /// `ThreadCard.machine` and `set_machine_interest`. Absent for a launch on this machine and
        /// on lines written before it existed (v1 kept one connection per environment and needed none).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::MachineRef")]
        target_machine: Option<crate::MachineRef>,
        /// GOAT 2: that machine's Pen 2 node id (the launch result's `peerNodeId`).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "String", length(min = 1, max = 256))]
        target_peer_node_id: Option<String>,
    },
    /// MCP and dynamic tool calls.
    DynamicTool {
        tool_name: Option<String>,
        input: serde_json::Value,
        /// Absent when there is no output; an explicit `null` output is kept as `null`. Otherwise
        /// omitted from the log line like `command_execution`'s output and kept in the item's blob.
        #[serde(
            default,
            deserialize_with = "crate::serde_util::present_value",
            skip_serializing_if = "Option::is_none"
        )]
        #[ts(optional)]
        output: Option<serde_json::Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        output_omitted: Option<bool>,
        /// A muted one-line outcome for the row; display only.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        tool_summary: Option<String>,
        /// Compact metadata from the output (v1 `CompactToolOutput`): kept when the output itself is
        /// omitted, so html-render and McpApp rows survive. Never the output, arguments or secrets.
        /// Absent or an object of at most 8192 bytes as compact JSON (serde, on read and write; JSON
        /// Schema cannot count bytes, so the schema does not carry that bound).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::tool_output_meta::read_output_meta",
            serialize_with = "crate::tool_output_meta::write_output_meta"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::tool_output_meta::CompactToolOutput")]
        output_meta: Option<Box<crate::tool_output_meta::CompactToolOutput>>,
    },
    Compaction {
        driver: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        summary: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[serde(with = "crate::serde_util::safe_u64_opt")]
        #[schemars(with = "Option<u64>")]
        #[ts(as = "Option<u64>")]
        before_token_count: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[serde(with = "crate::serde_util::safe_u64_opt")]
        #[schemars(with = "Option<u64>")]
        #[ts(as = "Option<u64>")]
        after_token_count: Option<u64>,
    },
    /// A started thread moved to another provider instance (G16; v1 `handoff`,
    /// orchestrationV2.ts:1623-1641 @ 916b5ccc1b2). Written in the first run on the new instance,
    /// before that run's input reaches the engine: live with `handoffStatus` `pending` while the
    /// host delivers the context, then `item.completed` with `ready`, or `failed` when delivery
    /// failed and the run goes on without it. The move itself is the `provider.switched` event
    /// with the same
    /// `contextHandoffId`; a failed handoff does not undo it. v1's provider thread ids are left
    /// out: GOAT 2 has none, and the move clears the card's engine ref instead.
    Handoff {
        context_handoff_id: crate::ids::ContextHandoffId,
        /// The instances the context came from (the host writes one).
        from_provider_instance_ids: Vec<ProviderInstanceId>,
        to_provider_instance_id: ProviderInstanceId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        from_model_selections: Option<Vec<crate::model::ModelSelection>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        to_model: Option<String>,
        strategy: HandoffStrategy,
        /// The runs the context covers; absent when it covers none (`manual_context`). Absent
        /// only; null is invalid.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "CoveredRunOrdinals")]
        covered_run_ordinals: Option<CoveredRunOrdinals>,
        /// The context the new instance was given, when the strategy made one. The host builds it
        /// from the log and passes it through the same redaction as every other item (the
        /// session-token and private-home rule and the credential ruleset, P3-V's secret values):
        /// it never carries a raw secret from the old session.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        summary: Option<String>,
        /// Named apart from the item's own `status`, which shares the flattened object (as
        /// `screen_cell`'s `cellStatus`).
        handoff_status: HandoffStatus,
    },
    SystemNotice {
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        severity: Option<NoticeSeverity>,
    },
    Error {
        failure: ProviderFailure,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        retry: Option<ProviderRetry>,
    },
    /// An engine-native subagent (Codex collab agent). GOAT worker threads use `child.*` events.
    /// Prompt and progress are unbounded; a `get_turn_item` answer exceeding
    /// [crate::limits::HOST_FRAME_MAX_BYTES] is refused whole by the host backstop (C5-28).
    Subagent {
        subagent_id: String,
        origin: SubagentOrigin,
        driver: String,
        provider_instance_id: String,
        child_thread_id: Option<ThreadId>,
        /// Engine child session, when available.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            with = "crate::subagent_activity::child_id"
        )]
        #[ts(optional, as = "Option<String>")]
        #[schemars(
            with = "String",
            length(min = 1, max = 256),
            regex(
                pattern = r"^[^\x00-\x1f\x7f-\x9f\u2028\u2029]*\S[^\x00-\x1f\x7f-\x9f\u2028\u2029]*$"
            )
        )]
        child_session_id: Option<String>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            with = "crate::subagent_activity::model"
        )]
        #[ts(optional, as = "Option<String>")]
        #[schemars(
            with = "String",
            length(min = 1, max = 200),
            regex(
                pattern = r"^[^\x00-\x1f\x7f-\x9f\u2028\u2029]*\S[^\x00-\x1f\x7f-\x9f\u2028\u2029]*$"
            )
        )]
        model: Option<String>,
        /// Elapsed time from the first to the last transcript step.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            with = "crate::subagent_activity::duration"
        )]
        #[ts(optional, as = "Option<u64>")]
        #[schemars(with = "u64")]
        duration_ms: Option<u64>,
        prompt: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        progress: Option<String>,
        result: Option<String>,
    },
    /// One finished `screen_run` cell (Part 3, P3-S): outcome, a fixed action kind, the browser
    /// engine it used and up to 4 thumbnails by attachment id. No source, typed values, evidence,
    /// window title, URL or free-form summary.
    ScreenCell {
        /// The cell's outcome. Named apart from the item's own `status`, which shares the object.
        cell_status: crate::screen::ScreenRunStatus,
        action: crate::screen::ScreenCellActionKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        engine: Option<crate::screen::BrowserEngine>,
        /// Why `engine` was picked and every engine tried before it (the engine pill's details).
        /// Host-written from a fixed vocabulary: never a URL or page text. Absent on older rows.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        engine_choice: Option<crate::screen::EngineChoice>,
        #[serde(with = "crate::serde_util::safe_u64")]
        #[ts(as = "u64")]
        #[schemars(with = "u64")]
        duration_ms: u64,
        #[serde(
            deserialize_with = "crate::screen::screen_cell_images",
            serialize_with = "crate::screen::write_screen_cell_images"
        )]
        #[schemars(length(max = 4))]
        images: Vec<crate::screen::ScreenCellImageRef>,
    },
    /// A redacted rendered preparation log, bounded in UTF-16 units like v1.
    WorkspacePreparation {
        #[serde(with = "preparation_error")]
        #[ts(as = "String")]
        #[schemars(with = "String", length(max = 2000))]
        error: String,
        /// False only for invalid input; a retry does not send a new message.
        can_retry: bool,
        #[serde(with = "preparation_log")]
        #[ts(as = "Option<String>")]
        #[schemars(schema_with = "preparation_log_schema")]
        log: Option<String>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "PreparationFailureReason")]
        reason: Option<PreparationFailureReason>,
        /// Present when the effective setup script (reason `setup_script`) or the repository's
        /// `post-checkout` hook (reason `worktree_hook`) requires a person's approval.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "SetupScriptApproval")]
        setup_script_approval: Option<SetupScriptApproval>,
    },
    /// An item from a newer host, preserved as the same JSON value within GOAT 2's wire
    /// number rules (safe integers and f64 decimals); key order may change.
    /// Retained for replay, never admitted on append.
    #[serde(untagged)]
    Unknown(TurnItemBodyUnknown),
}

/// Unrecognised item tag and its uninterpreted JSON fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[schemars(transform = unknown_item_schema)]
pub struct TurnItemBodyUnknown {
    #[serde(rename = "type")]
    #[ts(
        rename = "type",
        type = "string & { readonly __unknownTurnItemBody: unique symbol }"
    )]
    pub kind: String,
    #[serde(flatten)]
    pub fields: std::collections::BTreeMap<String, serde_json::Value>,
}

fn unknown_item_schema(schema: &mut schemars::Schema) {
    if let Some(properties) = schema.get_mut("properties").and_then(|p| p.as_object_mut()) {
        properties.insert("type".into(), serde_json::json!({"type":"string", "not":{"enum":["user_message", "assistant_message", "reasoning", "proposed_plan", "todo_list", "user_input_request", "approval_request", "file_change", "command_execution", "web_search", "file_search", "checkpoint", "thread_created", "dynamic_tool", "compaction", "handoff", "system_notice", "error", "subagent", "workspace_preparation", "screen_cell"]}}));
    }
}

impl<'de> Deserialize<'de> for TurnItemBodyUnknown {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let mut value = serde_json::Map::<String, serde_json::Value>::deserialize(d)?;
        let kind = value
            .remove("type")
            .and_then(|v| v.as_str().map(str::to_owned))
            .ok_or_else(|| serde::de::Error::custom("invalid item body"))?;
        if matches!(
            kind.as_str(),
            "user_message"
                | "assistant_message"
                | "reasoning"
                | "proposed_plan"
                | "todo_list"
                | "user_input_request"
                | "approval_request"
                | "file_change"
                | "command_execution"
                | "web_search"
                | "file_search"
                | "checkpoint"
                | "thread_created"
                | "dynamic_tool"
                | "compaction"
                | "handoff"
                | "system_notice"
                | "error"
                | "subagent"
                | "workspace_preparation"
                | "screen_cell"
        ) {
            return Err(serde::de::Error::custom("invalid item body"));
        }
        Ok(Self {
            kind,
            fields: value.into_iter().collect(),
        })
    }
}

impl TurnItemBody {
    /// The wire `type` tag.
    pub fn type_tag(&self) -> &str {
        match self {
            Self::UserMessage { .. } => "user_message",
            Self::AssistantMessage { .. } => "assistant_message",
            Self::Reasoning { .. } => "reasoning",
            Self::ProposedPlan { .. } => "proposed_plan",
            Self::TodoList { .. } => "todo_list",
            Self::UserInputRequest { .. } => "user_input_request",
            Self::ApprovalRequest { .. } => "approval_request",
            Self::FileChange { .. } => "file_change",
            Self::CommandExecution { .. } => "command_execution",
            Self::WebSearch { .. } => "web_search",
            Self::FileSearch { .. } => "file_search",
            Self::Checkpoint { .. } => "checkpoint",
            Self::ThreadCreated { .. } => "thread_created",
            Self::DynamicTool { .. } => "dynamic_tool",
            Self::Compaction { .. } => "compaction",
            Self::Handoff { .. } => "handoff",
            Self::SystemNotice { .. } => "system_notice",
            Self::Error { .. } => "error",
            Self::Subagent { .. } => "subagent",
            Self::ScreenCell { .. } => "screen_cell",
            Self::WorkspacePreparation { .. } => "workspace_preparation",
            Self::Unknown(value) => &value.kind,
        }
    }
}

mod preparation_error {
    use serde::{Deserialize, Deserializer, Serializer};
    fn valid(value: &str) -> bool {
        value.encode_utf16().count() <= 2000
    }
    pub fn serialize<S: Serializer>(value: &str, s: S) -> Result<S::Ok, S::Error> {
        if !valid(value) {
            return Err(serde::ser::Error::custom("invalid preparation error"));
        }
        s.serialize_str(value)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
        let value = String::deserialize(d)?;
        if !valid(&value) {
            return Err(serde::de::Error::custom("invalid preparation error"));
        }
        Ok(value)
    }
}

fn preparation_log_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({"anyOf":[{"type":"null"},{"type":"string","maxLength":6000,"description":"Rust also enforces at most 40 lines of 300 UTF-16 units each; JSON Schema counts Unicode code points."}]})
}

mod preparation_log {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    fn valid(value: &str) -> bool {
        value.encode_utf16().count() <= 6000
            && value.split('\n').count() <= 40
            && value
                .split('\n')
                .all(|line| line.encode_utf16().count() <= 300)
    }
    pub fn serialize<S: Serializer>(value: &Option<String>, s: S) -> Result<S::Ok, S::Error> {
        if value.as_deref().is_some_and(|v| !valid(v)) {
            return Err(serde::ser::Error::custom("invalid preparation log"));
        }
        value.serialize(s)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
        let value = Option::<String>::deserialize(d)?;
        if value.as_deref().is_some_and(|v| !valid(v)) {
            return Err(serde::de::Error::custom("invalid preparation log"));
        }
        Ok(value)
    }
}

#[cfg(test)]
mod screen_call_privacy_tests {
    use super::*;
    use crate::{ScreenCallMeta, ScreenRunMeta, ScreenTargetLabel};

    #[test]
    fn receipts_strip_unsafe_fields_and_bound_the_list() {
        let call = ScreenCallMeta {
            method: "type_text".into(),
            verb: "secret value".into(),
            subject: Some(ScreenTargetLabel {
                kind: "tab".into(),
                label: "example.com/private".into(),
                bundle_id: Some("secret".into()),
                tab_id: Some("secret/bad".into()),
                icon_hash: None,
                extra: Default::default(),
            }),
            shortcut: Some("secret text".into()),
            outcome: "confirmed".into(),
            error_code: Some("bad error text".into()),
            duration_ms: 9,
        };
        let result = sanitize_screen_run_meta(&ScreenRunMeta {
            calls: Some(vec![call; 40]),
            ..Default::default()
        })
        .unwrap();
        let calls = result.calls.unwrap();
        assert_eq!(calls.len(), 32);
        assert_eq!(calls[0].verb, "type");
        assert!(calls[0].subject.is_none());
        assert!(calls[0].shortcut.is_none());
        assert!(calls[0].error_code.is_none());
        let json = serde_json::to_string(&calls).unwrap();
        assert!(!json.contains("secret"));
        assert!(!json.contains("private"));
    }

    #[test]
    fn sanitize_screen_run_meta_preserves_safe_tab_id_on_tab_targets_only() {
        let meta = ScreenRunMeta {
            targets: Some(vec![
                ScreenTargetLabel {
                    kind: "tab".into(),
                    label: "naver.com".into(),
                    bundle_id: None,
                    tab_id: Some("tab-uuid-1".into()),
                    icon_hash: Some("a".repeat(64)),
                    extra: Default::default(),
                },
                ScreenTargetLabel {
                    kind: "tab".into(),
                    label: "example.com".into(),
                    bundle_id: None,
                    tab_id: Some("https://secret.example/token".into()),
                    icon_hash: Some("../bad-traversal".into()),
                    extra: Default::default(),
                },
                ScreenTargetLabel {
                    kind: "app".into(),
                    label: "Notes".into(),
                    bundle_id: Some("com.apple.Notes".into()),
                    tab_id: Some("should-be-stripped".into()),
                    icon_hash: Some("A".repeat(64)),
                    extra: Default::default(),
                },
            ]),
            ..Default::default()
        };
        let sanitized = sanitize_screen_run_meta(&meta).unwrap();
        let targets = sanitized.targets.unwrap();
        assert_eq!(targets.len(), 3);
        assert_eq!(targets[0].tab_id.as_deref(), Some("tab-uuid-1"));
        assert_eq!(
            targets[0].icon_hash.as_deref(),
            Some("a".repeat(64).as_str())
        );
        assert_eq!(targets[1].tab_id, None);
        assert_eq!(targets[1].icon_hash, None);
        assert_eq!(targets[2].tab_id, None);
        assert_eq!(targets[2].icon_hash, None);
    }

    #[test]
    fn sanitize_screen_run_meta_supports_safe_phone_targets_and_verbs() {
        let meta = ScreenRunMeta {
            targets: Some(vec![
                ScreenTargetLabel {
                    kind: "phone".into(),
                    label: "GOAT Dev iPhone · Settings".into(),
                    bundle_id: Some("com.apple.Preferences".into()),
                    tab_id: Some("should-strip".into()),
                    icon_hash: None,
                    extra: Default::default(),
                },
                ScreenTargetLabel {
                    kind: "phone".into(),
                    label: "bad/path/device".into(),
                    bundle_id: None,
                    tab_id: None,
                    icon_hash: None,
                    extra: Default::default(),
                },
                ScreenTargetLabel {
                    kind: "phone".into(),
                    label: "x".repeat(41),
                    bundle_id: None,
                    tab_id: None,
                    icon_hash: None,
                    extra: Default::default(),
                },
            ]),
            calls: Some(vec![
                ScreenCallMeta {
                    method: "phone_tap".into(),
                    verb: "ignored".into(),
                    subject: Some(ScreenTargetLabel {
                        kind: "phone".into(),
                        label: "GOAT Dev iPhone".into(),
                        bundle_id: None,
                        tab_id: None,
                        icon_hash: None,
                        extra: Default::default(),
                    }),
                    shortcut: None,
                    outcome: "confirmed".into(),
                    error_code: None,
                    duration_ms: 14,
                },
                ScreenCallMeta {
                    method: "phone_open_app".into(),
                    verb: "ignored".into(),
                    subject: None,
                    shortcut: None,
                    outcome: "confirmed".into(),
                    error_code: None,
                    duration_ms: 20,
                },
            ]),
            ..Default::default()
        };
        let sanitized = sanitize_screen_run_meta(&meta).unwrap();
        let targets = sanitized.targets.unwrap();
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].kind, "phone");
        assert_eq!(targets[0].label, "GOAT Dev iPhone · Settings");
        assert_eq!(
            targets[0].bundle_id.as_deref(),
            Some("com.apple.Preferences")
        );
        assert_eq!(targets[0].tab_id, None);

        let calls = sanitized.calls.unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].verb, "tap");
        assert_eq!(
            calls[0].subject.as_ref().map(|s| s.label.as_str()),
            Some("GOAT Dev iPhone")
        );
        assert_eq!(calls[1].verb, "open app");
    }
}
