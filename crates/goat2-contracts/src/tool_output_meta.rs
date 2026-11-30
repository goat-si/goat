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
    const TOP: &[&str] = &[
        "isError",
        "threadId",
        "messageId",
        "taskId",
        "scheduledTaskId",
        "status",
        "htmlRender",
        "goatMcpApp",
        "thread",
        "threads",
        "linkedCount",
        "unlinkedCount",
        "settle",
    ];
    let html = value
        .html_render
        .as_ref()
        .is_none_or(|h| clear(&h.extra, &["attachmentId", "title", "height", "heights"]));
    let app = value.mcp_app.as_ref().is_none_or(|a| {
        clear(
            &a.extra,
            &[
                "attachmentId",
                "server",
                "tool",
                "resourceUri",
                "csp",
                "permissions",
                "prefersBorder",
            ],
        ) && a.csp.as_ref().is_none_or(|c| {
            clear(
                &c.extra,
                &[
                    "connectDomains",
                    "resourceDomains",
                    "frameDomains",
                    "baseUriDomains",
                ],
            )
        }) && a.permissions.as_ref().is_none_or(|p| {
            clear(
                &p.extra,
                &["camera", "microphone", "geolocation", "clipboardWrite"],
            )
        })
    });
    let thread = value
        .thread
        .as_ref()
        .is_none_or(|t| clear(&t.extra, &["threadId"]));
    let threads = value
        .threads
        .iter()
        .flatten()
        .all(|t| clear(&t.extra, &["threadId", "status"]));
    let settle = value
        .settle
        .as_ref()
        .is_none_or(|s| clear(&s.extra, &["outcome", "reason"]));
    clear(&value.extra, TOP)
        && html
        && app
        && thread
        && threads
        && settle
        && compact_tool_output_bytes(value) <= COMPACT_TOOL_OUTPUT_MAX_BYTES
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
}
