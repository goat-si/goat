//! Compact tool-output metadata kept on a `dynamic_tool` item (Part 3, lanes B and P3-R).
//!
//! Source: GOAT v1 `packages/shared/src/toolOutput.ts:21,43-62` (`MAX_METADATA_BYTES`,
//! `CompactToolOutput`, `ToolOutputSettle`), `htmlRender.ts:23-28` (`HtmlRenderReference`) and
//! `mcpApp.ts:33-55` (`McpAppCsp`, `McpAppPermissions`, `McpAppReference`) @ 916b5ccc1b2.
//!
//! Compact metadata only: ids, a rollback flag, counts, an html-render or McpApp reference and a
//! settle note, never the tool's output, arguments or secrets. The store omits large outputs
//! (`outputOmitted`) and keeps this, so html-render and McpApp rows survive; the full output is
//! read again through `get_turn_item`. Keys a newer build adds are kept as written (`extra`).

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

/// v1 `HtmlRenderReference`: an html-render frame stored as a thread attachment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HtmlRenderReference {
    /// The id `create_asset_url` takes.
    pub attachment_id: String,
    pub title: String,
    #[ts(type = "number")]
    #[schemars(with = "f64")]
    pub height: serde_json::Number,
    /// Measured heights as `[width, height]` pairs.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional, type = "Array<[number, number]>")]
    #[schemars(with = "Vec<(f64, f64)>")]
    pub heights: Option<Vec<(serde_json::Number, serde_json::Number)>>,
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
}

/// v1 `McpAppPermissions`: each granted permission is an empty object.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct McpAppPermissions {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional, type = "Record<string, never>")]
    #[schemars(with = "serde_json::Map<String, serde_json::Value>")]
    pub camera: Option<serde_json::Map<String, serde_json::Value>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional, type = "Record<string, never>")]
    #[schemars(with = "serde_json::Map<String, serde_json::Value>")]
    pub microphone: Option<serde_json::Map<String, serde_json::Value>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional, type = "Record<string, never>")]
    #[schemars(with = "serde_json::Map<String, serde_json::Value>")]
    pub geolocation: Option<serde_json::Map<String, serde_json::Value>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional, type = "Record<string, never>")]
    #[schemars(with = "serde_json::Map<String, serde_json::Value>")]
    pub clipboard_write: Option<serde_json::Map<String, serde_json::Value>>,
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
}

/// v1 `ToolOutputSettle`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ToolOutputSettle {
    pub outcome: String,
    pub reason: String,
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
    #[schemars(with = "i64")]
    pub linked_count: Option<serde_json::Number>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional, type = "number")]
    #[schemars(with = "i64")]
    pub unlinked_count: Option<serde_json::Number>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ToolOutputSettle")]
    pub settle: Option<ToolOutputSettle>,
    /// Keys from a newer build, kept as written.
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

/// `outputMeta` on read: absent or an object (never `null`), within the byte bound. One fixed
/// message for every failure, so nothing from the input is echoed.
pub(crate) fn read_output_meta<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<Box<CompactToolOutput>>, D::Error> {
    let value = serde_json::Value::deserialize(d).map_err(|_| serde::de::Error::custom(INVALID))?;
    if !value.is_object() {
        return Err(serde::de::Error::custom(INVALID));
    }
    let parsed: CompactToolOutput =
        serde_json::from_value(value).map_err(|_| serde::de::Error::custom(INVALID))?;
    if compact_tool_output_bytes(&parsed) > COMPACT_TOOL_OUTPUT_MAX_BYTES {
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
        && compact_tool_output_bytes(meta) > COMPACT_TOOL_OUTPUT_MAX_BYTES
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
            over.as_str(),
        ] {
            let err = read_output_meta(&mut serde_json::Deserializer::from_str(text))
                .unwrap_err()
                .to_string();
            assert_eq!(err, INVALID, "{text}");
        }
    }
}
