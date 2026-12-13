//! Wire contracts for Codex lifecycle hook discovery, trust review, and enablement.
//!
//! Mirrors `codex-rs` 0.177.4 `hooks/list` and `config/batchWrite` (`hooks.state`) while never
//! exposing raw Codex hook keys (which embed `source_path` and private provider home paths) over
//! WebSocket or Pen 2. Clients reference hooks only by opaque `hookId`, and writes re-verify
//! `hookId`, `isManaged`, and exact `currentHash` against a fresh `hooks/list` on the owning host.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{ProviderInstanceId, ThreadId};

/// Maximum number of hook updates accepted in a single atomic `codex_hooks` update batch.
pub const MAX_CODEX_HOOK_UPDATES: usize = 512;

/// Maximum serialized payload size (in bytes) of a single `codex_hooks` update batch.
pub const MAX_CODEX_HOOK_UPDATE_BYTES: usize = 256 * 1024;

/// Maximum byte length of a `trustedHash` value (`declaration/content` opaque hash).
pub const MAX_CODEX_HOOK_HASH_BYTES: usize = 512;

/// Where a discovered Codex hook originated (mirrors `codex-rs` v2 `HookSource`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum CodexHookSource {
    System,
    User,
    Project,
    Mdm,
    SessionFlags,
    Plugin,
    CloudRequirements,
    CloudManagedConfig,
    LegacyManagedConfigFile,
    LegacyManagedConfigMdm,
    #[serde(other)]
    Unknown,
}

/// Trust state of a discovered Codex hook (mirrors `codex-rs` v2 `HookTrustStatus`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum CodexHookTrustStatus {
    Managed,
    Untrusted,
    Trusted,
    Modified,
}

/// Handler definition of a discovered Codex hook (mirrors `codex-rs` v2 `HookHandlerMetadata`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(tag = "handlerType", rename_all = "camelCase")]
pub enum CodexHookHandler {
    Command {
        command: String,
        #[serde(default)]
        r#async: bool,
    },
    McpTool {
        server: String,
        tool: String,
    },
    Prompt {},
    Agent {},
}

/// One discovered Codex lifecycle hook with host-redacted display fields and an opaque `hookId`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CodexHookMetadata {
    /// Host-scoped opaque identifier (`codex_hook_<hex>`); raw Codex keys never cross the wire.
    pub hook_id: String,
    /// Lifecycle event name in camelCase (e.g. `preToolUse`, `userPromptSubmit`, `stop`).
    pub event_name: String,
    #[serde(flatten)]
    pub handler: CodexHookHandler,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub matcher: Option<String>,
    pub timeout_sec: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub status_message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub additional_context_limit: Option<u32>,
    /// Redacted file path of the hook declaration.
    pub source_path: String,
    pub source: CodexHookSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub plugin_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub environment_id: Option<String>,
    pub display_order: i32,
    pub enabled: bool,
    pub is_managed: bool,
    /// Exact opaque declaration/content hash from Codex; required to approve or re-approve trust.
    pub current_hash: String,
    pub trust_status: CodexHookTrustStatus,
}

/// One error reported by Codex while loading hooks for a working directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CodexHookErrorInfo {
    pub path: String,
    pub message: String,
}

/// Discovered Codex hooks, warnings, and errors for one working directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CodexHooksListEntry {
    pub cwd: String,
    pub hooks: Vec<CodexHookMetadata>,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default)]
    pub errors: Vec<CodexHookErrorInfo>,
}

/// Outcome status of a `codex_hooks` list or update command.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CodexHooksStatus {
    /// Listing or update succeeded cleanly.
    Ok,
    /// Installed Codex CLI predates `hooks/list` (`-32601`) or Codex is unavailable.
    Unsupported,
    /// `config/batchWrite` returned `okOverridden`: another config layer overrides `hooks.state`.
    Overridden,
    /// One or more hooks changed on disk or disappeared since the person reviewed them (TOCTOU).
    Conflict,
}

/// One hook trust or enablement mutation in a `codex_hooks` update batch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CodexHookStateUpdate {
    /// Opaque `hookId` from `codex_hooks` `list`.
    #[schemars(length(min = 1, max = 128))]
    pub hook_id: String,
    /// Exact `currentHash` approved by the person. Verified against live `hooks/list` before write.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String", length(min = 1, max = 512))]
    pub trusted_hash: Option<String>,
    /// Optional enablement toggle (refused server-side for `isManaged` hooks).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub enabled: Option<bool>,
}

/// Operation requested by a `codex_hooks` UI frame.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum CodexHooksRequest {
    /// List discovered Codex hooks for a provider instance, thread, or working directory.
    #[serde(rename_all = "camelCase")]
    List {
        /// Codex provider instance ID (defaults to `"codex"` when omitted and `threadId` is absent).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ProviderInstanceId")]
        instance_id: Option<ProviderInstanceId>,
        /// Optional working directory on this host (refused on remote Pen 2 `UiSettings` requests).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "String", length(min = 1, max = 4096))]
        cwd: Option<String>,
        /// Optional Codex thread whose instance and workspace `cwd` are resolved server-side.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        /// Bypass the host's short TTL cache and re-query Codex directly.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        force_refresh: Option<bool>,
    },
    /// Atomically approve trust hashes and/or toggle enablement for one or more Codex hooks.
    #[serde(rename_all = "camelCase")]
    Update {
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ProviderInstanceId")]
        instance_id: Option<ProviderInstanceId>,
        /// Scope working directory matching the prior `list` so project hooks resolve cleanly.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "String", length(min = 1, max = 4096))]
        cwd: Option<String>,
        /// Optional Codex thread whose instance and workspace `cwd` are resolved server-side.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[schemars(length(min = 1, max = 512))]
        updates: Vec<CodexHookStateUpdate>,
    },
}

/// Answer returned in `CommandValue.codexHooks` for both `list` and `update`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CodexHooksResult {
    pub status: CodexHooksStatus,
    /// True only if the owning Codex instance's launch arguments explicitly pass `--dangerously-bypass-hook-trust`.
    #[serde(default)]
    pub bypass_hook_trust: bool,
    pub entries: Vec<CodexHooksListEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub message: Option<String>,
}
