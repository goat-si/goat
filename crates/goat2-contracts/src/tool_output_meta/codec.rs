//! Size bounds, writability checks, trimming and strict JSON serde for [CompactToolOutput].

use super::*;

pub(super) const INVALID: &str =
    "invalid outputMeta: an object of at most 8192 bytes as compact JSON";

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
    fn canonical_kind(kind: &Option<ThreadKind>) -> bool {
        kind.as_ref().is_none_or(|k| {
            k.is_known()
                || serde_json::from_value::<ThreadKind>(serde_json::json!(k.as_str()))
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
    let threads = value.threads.iter().flatten().all(|t| {
        clear(&t.extra, keys::ENTRY) && canonical(&t.status) && canonical_kind(&t.thread_kind)
    });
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
    let artifact = value
        .artifact
        .as_ref()
        .is_none_or(|a| clear(&a.extra, keys::ARTIFACT));
    let media_gen = value
        .media_gen
        .as_ref()
        .is_none_or(|m| clear(&m.extra, keys::MEDIA_GEN));
    clear(&value.extra, keys::TOP)
        && canonical(&value.status)
        && artifact
        && media_gen
        && html
        && app
        && thread
        && threads
        && settle
        && inner_calls
        && screen_run
        && compact_tool_output_bytes(value) <= COMPACT_TOOL_OUTPUT_MAX_BYTES
}

/// Trim variable-length thread label and code/screen metadata fields in place until
/// [compact_tool_output_is_writable] holds (or only non-cell fields remain). Shared by host
/// recovery, live approval redaction, and thread-store sealing so all layers enforce the same
/// 8 KiB fallback order.
pub fn fit_compact_tool_output(meta: &mut CompactToolOutput) {
    if compact_tool_output_is_writable(meta) {
        return;
    }
    for entry in meta.threads.iter_mut().flatten() {
        entry.message_preview = None;
        entry.title = None;
        entry.bot_name = None;
    }
    if compact_tool_output_is_writable(meta) {
        return;
    }
    if let Some(calls) = meta.inner_calls.as_mut() {
        for call in calls.iter_mut() {
            call.args_summary = None;
            call.summary = None;
        }
    }
    if !compact_tool_output_is_writable(meta)
        && let Some(targets) = meta
            .screen_run
            .as_mut()
            .and_then(|screen| screen.targets.as_mut())
    {
        for target in targets.iter_mut() {
            target.icon_hash = None;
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
    if !compact_tool_output_is_writable(meta)
        && let Some(targets) = meta
            .screen_run
            .as_mut()
            .and_then(|screen| screen.targets.as_mut())
    {
        for target in targets.iter_mut() {
            target.icon_hash = None;
        }
    }
    while !compact_tool_output_is_writable(meta) {
        let Some(screen) = meta.screen_run.as_mut() else {
            break;
        };
        let Some(calls) = screen.calls.as_mut() else {
            break;
        };
        if calls.pop().is_none() {
            break;
        }
        if calls.is_empty() {
            screen.calls = None;
        }
    }
    if !compact_tool_output_is_writable(meta) {
        meta.screen_run = None;
    }
}

/// The typed key names of each object, which its `extra` may not use. A test serializes every
/// struct with all its fields set and compares, so a field added later cannot be missed here.
pub(super) mod keys {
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
        "artifact",
        "mediaGen",
    ];
    pub const MEDIA_GEN: &[&str] = &[
        "jobId",
        "kind",
        "operation",
        "provider",
        "model",
        "attachmentId",
        "savedPath",
        "mimeType",
        "width",
        "height",
        "durationMs",
        "sha256",
        "prompt",
        "revisedPrompt",
        "aspectRatio",
        "referenceCount",
        "keyframeCount",
        "status",
    ];
    pub const ARTIFACT: &[&str] = &["artifactId", "version", "kind", "title"];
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
    pub const ENTRY: &[&str] = &[
        "threadId",
        "status",
        "host",
        "peerNodeId",
        "messageId",
        "title",
        "threadKind",
        "botId",
        "botName",
        "messagePreview",
    ];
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
    pub const SCREEN_TARGET: &[&str] = &["kind", "label", "bundleId", "tabId", "iconHash"];
    pub const SCREEN_RUN: &[&str] = &[
        "cellId",
        "title",
        "status",
        "action",
        "actionCount",
        "durationMs",
        "waitedMs",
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
