//! Compact tool-output metadata kept on a `dynamic_tool` item (Part 3, lanes B and P3-R).
//!
//! Source: GOAT v1 `packages/shared/src/toolOutput.ts:21,43-62` (`MAX_METADATA_BYTES`,
//! `CompactToolOutput`, `ToolOutputSettle`), `htmlRender.ts:23-28` (`HtmlRenderReference`) and
//! `mcpApp.ts:33-55` (`McpAppCsp`, `McpAppPermissions`, `McpAppReference`) @ 916b5ccc1b2.
//!
//! Compact metadata only: ids, a rollback flag, counts, an html-render or McpApp reference and a
//! settle note, never the tool's output, arguments or secrets. The line omits the output
//! (`outputOmitted`) and keeps this, so html-render and McpApp rows survive; the output is kept,
//! redacted and capped at [crate::limits::TOOL_OUTPUT_BLOB_MAX_BYTES], in the item's blob and read
//! through `get_turn_item` (lines written before that: re-read from the engine). Keys a newer
//! build adds are kept as written (`extra`).

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::card::ThreadKind;
use crate::serde_util::present_nonnull;

/// v1 `MAX_METADATA_BYTES`: the most bytes `outputMeta` may take as compact JSON.
pub const COMPACT_TOOL_OUTPUT_MAX_BYTES: usize = 8_192;

crate::open_enum! {
    /// v1 `CompactToolOutput.status`.
    pub enum CompactToolStatus {
    RolledBack => "rolled_back",
    }
}

/// Display width mode for an inline HTML widget (`inline` <= 728px desktop / mobile,
/// `wide` 1024px desktop).
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum WidgetDisplayMode {
    #[default]
    Inline,
    Wide,
}

fn is_default_widget_display_mode(mode: &WidgetDisplayMode) -> bool {
    *mode == WidgetDisplayMode::Inline
}

/// Clean-slate `HtmlRenderReference`: an html-render widget stored as a thread attachment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HtmlRenderReference {
    /// The id `create_asset_url` takes.
    pub attachment_id: String,
    pub title: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional, type = "number")]
    #[schemars(with = "f64")]
    pub height: Option<serde_json::Number>,
    #[serde(default, skip_serializing_if = "is_default_widget_display_mode")]
    #[ts(optional, as = "Option<WidgetDisplayMode>")]
    pub mode: WidgetDisplayMode,
    #[serde(flatten)]
    #[ts(skip)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

/// v1 `McpAppCsp`: origins the app frame may reach.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct McpAppCsp {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "Vec<String>")]
    pub connect_domains: Option<Vec<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "Vec<String>")]
    pub resource_domains: Option<Vec<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "Vec<String>")]
    pub frame_domains: Option<Vec<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "Vec<String>")]
    pub base_uri_domains: Option<Vec<String>>,
    /// Keys from a newer build, kept as written (they count toward the 8 KiB bound).
    #[serde(flatten)]
    #[ts(skip)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

/// v1 `McpAppPermissions`: v1 writes each granted permission as an empty object; any object is
/// read, and TS and the schema say the same (`Record<string, unknown>`), so the surfaces agree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct McpAppPermissions {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional, type = "Record<string, unknown>")]
    #[schemars(with = "serde_json::Map<String, serde_json::Value>")]
    pub camera: Option<serde_json::Map<String, serde_json::Value>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional, type = "Record<string, unknown>")]
    #[schemars(with = "serde_json::Map<String, serde_json::Value>")]
    pub microphone: Option<serde_json::Map<String, serde_json::Value>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional, type = "Record<string, unknown>")]
    #[schemars(with = "serde_json::Map<String, serde_json::Value>")]
    pub geolocation: Option<serde_json::Map<String, serde_json::Value>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional, type = "Record<string, unknown>")]
    #[schemars(with = "serde_json::Map<String, serde_json::Value>")]
    pub clipboard_write: Option<serde_json::Map<String, serde_json::Value>>,
    /// Keys from a newer build, kept as written (they count toward the 8 KiB bound).
    #[serde(flatten)]
    #[ts(skip)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

/// v1 `McpAppReference`: an MCP App's resource, stored as a thread attachment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct McpAppReference {
    /// The id `create_asset_url` takes.
    pub attachment_id: String,
    pub server: String,
    pub tool: String,
    pub resource_uri: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "McpAppCsp")]
    pub csp: Option<McpAppCsp>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "McpAppPermissions")]
    pub permissions: Option<McpAppPermissions>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub prefers_border: Option<bool>,
    #[serde(flatten)]
    #[ts(skip)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

/// v1 `CompactToolOutput.thread`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CompactThreadRef {
    pub thread_id: String,
    /// Keys from a newer build, kept as written (they count toward the 8 KiB bound).
    #[serde(flatten)]
    #[ts(skip)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

/// v1 `CompactToolOutput.threads` entry: a thread id, a rollback flag, or both.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CompactThreadEntry {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub thread_id: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "CompactToolStatus")]
    pub status: Option<CompactToolStatus>,
    /// GOAT 2: the machine name this row's thread was started on ([CompactToolOutput::host]).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub host: Option<String>,
    /// GOAT 2: the Pen 2 node id of that machine ([CompactToolOutput::peer_node_id]).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub peer_node_id: Option<String>,
    /// GOAT 2: the message a `thread.send` delivered to this thread.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub message_id: Option<String>,
    /// GOAT 2: the thread's title when a `thread.send` reached it, secrets removed.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub title: Option<String>,
    /// GOAT 2: what the thread is. `bot` means the message went to a bot's own chat.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ThreadKind")]
    pub thread_kind: Option<ThreadKind>,
    /// GOAT 2: the bot whose own chat this thread is. Absent on a thread a bot only started.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub bot_id: Option<String>,
    /// GOAT 2: that bot's name at the time, secrets removed.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub bot_name: Option<String>,
    /// GOAT 2: the sent message on one line, secrets removed, at most
    /// [crate::MESSAGE_PREVIEW_MAX_CHARS] characters.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub message_preview: Option<String>,
    /// Keys from a newer build, kept as written (they count toward the 8 KiB bound).
    #[serde(flatten)]
    #[ts(skip)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

/// GOAT 2 (owner 2026-12-08): the artifact an `artifact.create` / `update` / `promote` (or another
/// artifact path) answered with, so the timeline's artifact chip and its click survive a reload
/// without reading the call's kept output. Ids, the version number, the kind and the title only;
/// never the text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CompactArtifactRef {
    pub artifact_id: String,
    /// The version the call answered with (`version.version`, else the artifact's latest).
    #[ts(type = "number")]
    #[schemars(with = "f64")]
    pub version: serde_json::Number,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub kind: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub title: Option<String>,
    /// Keys from a newer build, kept as written (they count toward the 8 KiB bound).
    #[serde(flatten)]
    #[ts(skip)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

/// v1 `ToolOutputSettle`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ToolOutputSettle {
    pub outcome: String,
    pub reason: String,
    /// Keys from a newer build, kept as written (they count toward the 8 KiB bound).
    #[serde(flatten)]
    #[ts(skip)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

/// One inner GOAT tool invocation recorded inside a Universal Code Mode (`goat_run`) cell.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CodeRunInnerCall {
    pub path: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub args_summary: Option<String>,
    pub status: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional, type = "number")]
    #[schemars(with = "f64")]
    pub duration_ms: Option<serde_json::Number>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub summary: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub error_code: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub parallel: Option<bool>,
    /// Keys from a newer build, kept as written (they count toward the 8 KiB bound).
    #[serde(flatten)]
    #[ts(skip)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

/// Returns `true` iff `raw` is a lowercase 64-character SHA-256 hex digest.
pub fn is_valid_surface_icon_hash(raw: &str) -> bool {
    raw.len() == 64 && raw.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Safe bound target display label for a `goat_screen_run` cell (GOAT 1 `ScreenTargetLabel`
/// parity): desktop app name + optional bundle id, or browser tab hostname + optional tab id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ScreenTargetLabel {
    pub kind: String,
    pub label: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub bundle_id: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub tab_id: Option<String>,
    /// Optional 64-hex SHA-256 hash of a cached PNG icon on the host (minted via
    /// `surface_icon_url`, never raw base64 bytes).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub icon_hash: Option<String>,
    /// Keys from a newer build, kept as written (they count toward the 8 KiB bound).
    #[serde(flatten)]
    #[ts(skip)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

/// A privacy-limited receipt for one answered screen operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ScreenCallMeta {
    pub method: String,
    pub verb: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub subject: Option<ScreenTargetLabel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub shortcut: Option<String>,
    pub outcome: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub error_code: Option<String>,
    #[ts(type = "number")]
    pub duration_ms: u32,
}

/// Safe whitelisted metadata preserved on a `goat_screen_run` row (GOAT 1 parity: one-line cell
/// title, bound app/tab target labels, fixed-vocabulary step verbs, action count, status and
/// duration; never raw JS source, DOM text, typed values, or secrets).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ScreenRunMeta {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub cell_id: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub title: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub status: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub action: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional, type = "number")]
    #[schemars(with = "f64")]
    pub action_count: Option<serde_json::Number>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional, type = "number")]
    #[schemars(with = "f64")]
    pub duration_ms: Option<serde_json::Number>,
    /// The part of duration_ms the cell spent waiting for other cells.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional, type = "number")]
    #[schemars(with = "f64")]
    pub waited_ms: Option<serde_json::Number>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "Vec<String>")]
    pub steps: Option<Vec<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "Vec<ScreenTargetLabel>")]
    pub targets: Option<Vec<ScreenTargetLabel>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub error_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub calls: Option<Vec<ScreenCallMeta>>,
    /// Keys from a newer build, kept as written (they count toward the 8 KiB bound).
    #[serde(flatten)]
    #[ts(skip)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

/// v1 `CompactToolOutput`. Built by the engines from a raw tool result (lane B's port of
/// `compactDynamicToolOutput`); at most [COMPACT_TOOL_OUTPUT_MAX_BYTES] as compact JSON.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CompactToolOutput {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub is_error: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub thread_id: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub message_id: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub task_id: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub scheduled_task_id: Option<String>,
    /// GOAT 2: the machine name a remote thread.launch / task.create / thread.send result named
    /// (`host`), so a line whose output is omitted still says where the thread runs. A local
    /// launch names this machine here and carries no [Self::peer_node_id].
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub host: Option<String>,
    /// GOAT 2: the Pen 2 node id of the peer that ran the call (`peerNodeId`); present only when
    /// the call reached another machine.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub peer_node_id: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "CompactToolStatus")]
    pub status: Option<CompactToolStatus>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "HtmlRenderReference")]
    pub html_render: Option<HtmlRenderReference>,
    /// v1 `MCP_APP_OUTPUT_KEY` (`goatMcpApp`, legacyT3Names.ts:182).
    #[serde(
        rename = "goatMcpApp",
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(rename = "goatMcpApp", optional)]
    #[schemars(with = "McpAppReference")]
    pub mcp_app: Option<McpAppReference>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "CompactThreadRef")]
    pub thread: Option<CompactThreadRef>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "Vec<CompactThreadEntry>")]
    pub threads: Option<Vec<CompactThreadEntry>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional, type = "number")]
    #[schemars(with = "f64")]
    pub linked_count: Option<serde_json::Number>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional, type = "number")]
    #[schemars(with = "f64")]
    pub unlinked_count: Option<serde_json::Number>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ToolOutputSettle")]
    pub settle: Option<ToolOutputSettle>,
    /// Decomposed inner GOAT tool calls executed inside a Universal Code Mode (`goat_run`) cell.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "Vec<CodeRunInnerCall>")]
    pub inner_calls: Option<Vec<CodeRunInnerCall>>,
    /// Total inner calls executed in a `goat_run` cell when `innerCalls` was truncated to fit
    /// [COMPACT_TOOL_OUTPUT_MAX_BYTES].
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional, type = "number")]
    #[schemars(with = "f64")]
    pub inner_calls_total: Option<serde_json::Number>,
    /// Safe whitelisted metadata for a `goat_screen_run` cell (never raw code/DOM/secrets).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ScreenRunMeta")]
    pub screen_run: Option<ScreenRunMeta>,
    /// GOAT 2: the artifact an artifact path answered with ([CompactArtifactRef]).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "CompactArtifactRef")]
    pub artifact: Option<CompactArtifactRef>,
    /// GOAT 2: compact metadata for generated images or videos (`media.*` or native tool capture).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::media_gen::CompactMediaGenRef")]
    pub media_gen: Option<crate::media_gen::CompactMediaGenRef>,
    /// Keys from a newer build, kept as written. Writers (lane B's port of v1
    /// `compactDynamicToolOutput`) emit only v1's keys, so extras appear only from a newer build;
    /// they count toward the 8 KiB bound, and one that repeats a typed key is refused on write.
    #[serde(flatten)]
    #[ts(skip)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

mod codec;
#[cfg(test)]
use codec::{INVALID, keys};
pub use codec::{
    compact_tool_output_bytes, compact_tool_output_is_writable, fit_compact_tool_output,
};
pub(crate) use codec::{read_output_meta, write_output_meta};

#[cfg(test)]
#[path = "tool_output_meta_tests.rs"]
mod tests;
