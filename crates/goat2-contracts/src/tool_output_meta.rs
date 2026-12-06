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
    /// Keys from a newer build, kept as written. Writers (lane B's port of v1
    /// `compactDynamicToolOutput`) emit only v1's keys, so extras appear only from a newer build;
    /// they count toward the 8 KiB bound, and one that repeats a typed key is refused on write.
    #[serde(flatten)]
    #[ts(skip)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

const INVALID: &str = "invalid outputMeta: an object of at most 8192 bytes as compact JSON";

/// Bytes [CompactToolOutput] takes as compact JSON (the bound's measure).
pub fn compact_tool_output_bytes(value: &CompactToolOutput) -> usize {
    serde_json::to_vec(value)
        .map(|v| v.len())
        .unwrap_or(usize::MAX)
}

/// Whether a value may be written: within the byte bound, and no `extra` key (at any level) names
/// a typed field of its object, whether that field is set (the key would be written twice) or not
/// (it would read back as the typed field, e.g. an `isError` that is not a boolean or a `status`
/// the store never checked). Names are compared, never values, so any float writes as it reads.
pub fn compact_tool_output_is_writable(value: &CompactToolOutput) -> bool {
    fn clear(extra: &BTreeMap<String, serde_json::Value>, typed: &[&str]) -> bool {
        typed.iter().all(|name| !extra.contains_key(*name))
    }
    // An Unknown holding a known wire name would read back as the known variant (pool P3, slice 15).
    fn canonical(status: &Option<CompactToolStatus>) -> bool {
        status.as_ref().is_none_or(|s| {
            s.is_known()
                || serde_json::from_value::<CompactToolStatus>(serde_json::json!(s.as_str()))
                    .is_ok_and(|read| !read.is_known())
        })
    }
    let html = value
        .html_render
        .as_ref()
        .is_none_or(|h| clear(&h.extra, keys::HTML));
    let app = value.mcp_app.as_ref().is_none_or(|a| {
        clear(&a.extra, keys::APP)
            && a.csp.as_ref().is_none_or(|c| clear(&c.extra, keys::CSP))
            && a.permissions
                .as_ref()
                .is_none_or(|p| clear(&p.extra, keys::PERMISSIONS))
    });
    let thread = value
        .thread
        .as_ref()
        .is_none_or(|t| clear(&t.extra, keys::THREAD));
    let threads = value
        .threads
        .iter()
        .flatten()
        .all(|t| clear(&t.extra, keys::ENTRY) && canonical(&t.status));
    let settle = value
        .settle
        .as_ref()
        .is_none_or(|s| clear(&s.extra, keys::SETTLE));
    let inner_calls = value
        .inner_calls
        .iter()
        .flatten()
        .all(|c| clear(&c.extra, keys::INNER_CALL));
    let screen_run = value.screen_run.as_ref().is_none_or(|s| {
        clear(&s.extra, keys::SCREEN_RUN)
            && s.targets
                .iter()
                .flatten()
                .all(|t| clear(&t.extra, keys::SCREEN_TARGET))
    });
    clear(&value.extra, keys::TOP)
        && canonical(&value.status)
        && html
        && app
        && thread
        && threads
        && settle
        && inner_calls
        && screen_run
        && compact_tool_output_bytes(value) <= COMPACT_TOOL_OUTPUT_MAX_BYTES
}

/// Trim variable-length code/screen metadata fields in place until
/// [compact_tool_output_is_writable] holds (or only non-cell fields remain). Shared by host
/// recovery, live approval redaction, and thread-store sealing so all layers enforce the same
/// 8 KiB fallback order.
pub fn fit_compact_tool_output(meta: &mut CompactToolOutput) {
    if compact_tool_output_is_writable(meta) {
        return;
    }
    if let Some(calls) = meta.inner_calls.as_mut() {
        for call in calls.iter_mut() {
            call.args_summary = None;
            call.summary = None;
        }
    }
    while !compact_tool_output_is_writable(meta) {
        let Some(calls) = meta.inner_calls.as_mut() else {
            break;
        };
        if calls.pop().is_none() {
            meta.inner_calls = None;
            break;
        }
        if calls.is_empty() {
            meta.inner_calls = None;
        }
    }
    if !compact_tool_output_is_writable(meta) {
        meta.inner_calls = None;
        meta.inner_calls_total = None;
    }
    while !compact_tool_output_is_writable(meta) {
        let Some(calls) = meta
            .screen_run
            .as_mut()
            .and_then(|screen| screen.calls.as_mut())
        else {
            break;
        };
        if calls.pop().is_none() {
            break;
        }
        if calls.is_empty() {
            meta.screen_run.as_mut().unwrap().calls = None;
        }
    }
    if !compact_tool_output_is_writable(meta) {
        meta.screen_run = None;
    }
}

/// The typed key names of each object, which its `extra` may not use. A test serializes every
/// struct with all its fields set and compares, so a field added later cannot be missed here.
mod keys {
    pub const TOP: &[&str] = &[
        "isError",
        "threadId",
        "messageId",
        "taskId",
        "scheduledTaskId",
        "host",
        "peerNodeId",
        "status",
        "htmlRender",
        "goatMcpApp",
        "thread",
        "threads",
        "linkedCount",
        "unlinkedCount",
        "settle",
        "innerCalls",
        "innerCallsTotal",
        "screenRun",
    ];
    pub const HTML: &[&str] = &["attachmentId", "title", "height", "mode"];
    pub const APP: &[&str] = &[
        "attachmentId",
        "server",
        "tool",
        "resourceUri",
        "csp",
        "permissions",
        "prefersBorder",
    ];
    pub const CSP: &[&str] = &[
        "connectDomains",
        "resourceDomains",
        "frameDomains",
        "baseUriDomains",
    ];
    pub const PERMISSIONS: &[&str] = &["camera", "microphone", "geolocation", "clipboardWrite"];
    pub const THREAD: &[&str] = &["threadId"];
    pub const ENTRY: &[&str] = &["threadId", "status", "host", "peerNodeId"];
    pub const SETTLE: &[&str] = &["outcome", "reason"];
    pub const INNER_CALL: &[&str] = &[
        "path",
        "argsSummary",
        "status",
        "durationMs",
        "summary",
        "errorCode",
        "parallel",
    ];
    pub const SCREEN_TARGET: &[&str] = &["kind", "label", "bundleId", "tabId"];
    pub const SCREEN_RUN: &[&str] = &[
        "cellId",
        "title",
        "status",
        "action",
        "actionCount",
        "durationMs",
        "steps",
        "targets",
        "errorCode",
        "calls",
    ];
}

/// A JSON value read with every object key at most once (serde_json's `Value` keeps the last of
/// a repeated key, so a long first copy would slip past the byte bound unmeasured). It sees the
/// raw keys only when `outputMeta` is decoded from text through serde's buffered content (the
/// item and frame readers); a log line the store replays is first parsed whole into a
/// `serde_json::Value`, which has already folded repeats, so there the bound applies to the
/// folded object (the store never writes a repeated key, and the line itself is length-bounded).
/// Nesting depth is bounded by the outer reader (serde_json's 128 levels from text), and the
/// 8 KiB bound bounds an in-memory value in practice.
struct Strict(serde_json::Value);

impl<'de> Deserialize<'de> for Strict {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::{Error, MapAccess, SeqAccess, Visitor};
        use serde_json::Value;
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Strict;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("JSON")
            }
            fn visit_unit<E: Error>(self) -> Result<Strict, E> {
                Ok(Strict(Value::Null))
            }
            fn visit_none<E: Error>(self) -> Result<Strict, E> {
                Ok(Strict(Value::Null))
            }
            fn visit_bool<E: Error>(self, v: bool) -> Result<Strict, E> {
                Ok(Strict(Value::Bool(v)))
            }
            fn visit_i64<E: Error>(self, v: i64) -> Result<Strict, E> {
                Ok(Strict(Value::from(v)))
            }
            fn visit_u64<E: Error>(self, v: u64) -> Result<Strict, E> {
                Ok(Strict(Value::from(v)))
            }
            fn visit_f64<E: Error>(self, v: f64) -> Result<Strict, E> {
                serde_json::Number::from_f64(v)
                    .map(|n| Strict(Value::Number(n)))
                    .ok_or_else(|| E::custom(INVALID))
            }
            fn visit_str<E: Error>(self, v: &str) -> Result<Strict, E> {
                Ok(Strict(Value::String(v.to_owned())))
            }
            fn visit_string<E: Error>(self, v: String) -> Result<Strict, E> {
                Ok(Strict(Value::String(v)))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Strict, A::Error> {
                let mut out = Vec::new();
                while let Some(Strict(v)) = seq.next_element::<Strict>()? {
                    out.push(v);
                }
                Ok(Strict(Value::Array(out)))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Strict, A::Error> {
                let mut out = serde_json::Map::new();
                while let Some(key) = map.next_key::<String>()? {
                    let Strict(v) = map.next_value::<Strict>()?;
                    if out.insert(key, v).is_some() {
                        return Err(A::Error::custom(INVALID));
                    }
                }
                Ok(Strict(Value::Object(out)))
            }
        }
        d.deserialize_any(V)
    }
}

/// `outputMeta` on read: absent or an object (never `null`), within the byte bound. One fixed
/// message for every failure, so nothing from the input is echoed.
pub(crate) fn read_output_meta<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<Box<CompactToolOutput>>, D::Error> {
    let Strict(value) = Strict::deserialize(d).map_err(|_| serde::de::Error::custom(INVALID))?;
    // Measured as read (no repeated keys), before typed parsing, so nothing is dropped unmeasured.
    let read_bytes = serde_json::to_vec(&value).map_or(usize::MAX, |v| v.len());
    if !value.is_object() || read_bytes > COMPACT_TOOL_OUTPUT_MAX_BYTES {
        return Err(serde::de::Error::custom(INVALID));
    }
    let parsed: CompactToolOutput =
        serde_json::from_value(value).map_err(|_| serde::de::Error::custom(INVALID))?;
    if !compact_tool_output_is_writable(&parsed) {
        return Err(serde::de::Error::custom(INVALID));
    }
    Ok(Some(Box::new(parsed)))
}

/// `outputMeta` on write: the same bound, so no build writes a line it cannot read back.
pub(crate) fn write_output_meta<S: serde::Serializer>(
    value: &Option<Box<CompactToolOutput>>,
    s: S,
) -> Result<S::Ok, S::Error> {
    if let Some(meta) = value
        && !compact_tool_output_is_writable(meta)
    {
        return Err(serde::ser::Error::custom(INVALID));
    }
    Serialize::serialize(value, s)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Read directly (the item union hides the cause), every failure is the one fixed message.
    #[test]
    fn every_read_failure_is_the_fixed_message() {
        let over = format!(r#"{{"futureKey":"{}"}}"#, "SENTINEL".repeat(1100));
        for text in [
            "null",
            "[]",
            r#""SENTINEL""#,
            r#"{"isError":"SENTINEL"}"#,
            r#"{"threads":[{"threadId":7}]}"#,
            r#"{"futureKey":1,"futureKey":2}"#,
            over.as_str(),
        ] {
            let err = read_output_meta(&mut serde_json::Deserializer::from_str(text))
                .unwrap_err()
                .to_string();
            assert_eq!(err, INVALID, "{text}");
        }
    }

    /// The key lists match the structs: each struct with every field set serializes exactly the
    /// listed keys (lane C P3 on slice 15), so a new field cannot be left out of the check.
    #[test]
    fn key_lists_match_the_structs() {
        fn names<T: Serialize>(value: &T) -> Vec<String> {
            let mut out: Vec<String> = serde_json::to_value(value)
                .unwrap()
                .as_object()
                .unwrap()
                .keys()
                .cloned()
                .collect();
            out.sort();
            out
        }
        fn sorted(list: &[&str]) -> Vec<String> {
            let mut out: Vec<String> = list.iter().map(|s| s.to_string()).collect();
            out.sort();
            out
        }
        let map = || Some(serde_json::Map::new());
        let csp = McpAppCsp {
            connect_domains: Some(vec![]),
            resource_domains: Some(vec![]),
            frame_domains: Some(vec![]),
            base_uri_domains: Some(vec![]),
            extra: BTreeMap::new(),
        };
        let permissions = McpAppPermissions {
            camera: map(),
            microphone: map(),
            geolocation: map(),
            clipboard_write: map(),
            extra: BTreeMap::new(),
        };
        let app = McpAppReference {
            attachment_id: "a".into(),
            server: "s".into(),
            tool: "t".into(),
            resource_uri: "u".into(),
            csp: Some(csp.clone()),
            permissions: Some(permissions.clone()),
            prefers_border: Some(true),
            extra: BTreeMap::new(),
        };
        let html = HtmlRenderReference {
            attachment_id: "a".into(),
            title: "t".into(),
            height: Some(1.into()),
            mode: WidgetDisplayMode::Wide,
            extra: BTreeMap::new(),
        };
        let thread = CompactThreadRef {
            thread_id: "t".into(),
            extra: BTreeMap::new(),
        };
        let entry = CompactThreadEntry {
            thread_id: Some("t".into()),
            status: Some(CompactToolStatus::RolledBack),
            host: Some("cc-02".into()),
            peer_node_id: Some("p".into()),
            extra: BTreeMap::new(),
        };
        let settle = ToolOutputSettle {
            outcome: "o".into(),
            reason: "r".into(),
            extra: BTreeMap::new(),
        };
        let inner_call = CodeRunInnerCall {
            path: "project.list".into(),
            args_summary: Some("{}".into()),
            status: "completed".into(),
            duration_ms: Some(12.into()),
            summary: Some("ok".into()),
            error_code: Some("none".into()),
            parallel: Some(false),
            extra: BTreeMap::new(),
        };
        let screen_target = ScreenTargetLabel {
            kind: "app".into(),
            label: "Calculator".into(),
            bundle_id: Some("com.apple.calculator".into()),
            tab_id: Some("tab-1".into()),
            extra: BTreeMap::new(),
        };
        let screen_run = ScreenRunMeta {
            cell_id: Some("cell_1".into()),
            title: Some("Calculator: 1 + 1".into()),
            status: Some("completed".into()),
            action: Some("input".into()),
            action_count: Some(2.into()),
            duration_ms: Some(100.into()),
            steps: Some(vec!["bindApp".into(), "click".into()]),
            targets: Some(vec![screen_target.clone()]),
            error_code: Some("none".into()),
            calls: Some(vec![]),
            extra: BTreeMap::new(),
        };
        let top = CompactToolOutput {
            is_error: Some(true),
            thread_id: Some("t".into()),
            message_id: Some("m".into()),
            task_id: Some("k".into()),
            scheduled_task_id: Some("s".into()),
            host: Some("cc-02".into()),
            peer_node_id: Some("p".into()),
            status: Some(CompactToolStatus::RolledBack),
            html_render: Some(html.clone()),
            mcp_app: Some(app.clone()),
            thread: Some(thread.clone()),
            threads: Some(vec![entry.clone()]),
            linked_count: Some(1.into()),
            unlinked_count: Some(1.into()),
            settle: Some(settle.clone()),
            inner_calls: Some(vec![inner_call.clone()]),
            inner_calls_total: Some(1.into()),
            screen_run: Some(screen_run.clone()),
            extra: BTreeMap::new(),
        };
        assert_eq!(names(&top), sorted(keys::TOP));
        assert_eq!(names(&html), sorted(keys::HTML));
        assert_eq!(names(&app), sorted(keys::APP));
        assert_eq!(names(&csp), sorted(keys::CSP));
        assert_eq!(names(&permissions), sorted(keys::PERMISSIONS));
        assert_eq!(names(&thread), sorted(keys::THREAD));
        assert_eq!(names(&entry), sorted(keys::ENTRY));
        assert_eq!(names(&settle), sorted(keys::SETTLE));
        assert_eq!(names(&inner_call), sorted(keys::INNER_CALL));
        assert_eq!(names(&screen_target), sorted(keys::SCREEN_TARGET));
        assert_eq!(names(&screen_run), sorted(keys::SCREEN_RUN));
        assert!(compact_tool_output_is_writable(&top));

        // A status built as Unknown with a known wire name is refused (it would read back known).
        let mut odd = top.clone();
        odd.status = Some(CompactToolStatus::Unknown("rolled_back".into()));
        assert!(!compact_tool_output_is_writable(&odd));
        let mut odd = top;
        odd.threads = Some(vec![CompactThreadEntry {
            status: Some(CompactToolStatus::Unknown("rolled_back".into())),
            ..entry
        }]);
        assert!(!compact_tool_output_is_writable(&odd));
    }
}
