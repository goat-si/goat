//! Thin ABI-diet UniFFI facade over Layer-0 `goat2-client-wire` and `goat2-client-rich`.
//!
//! ABI Diet rules enforced:
//! - Pure `#[uniffi::export]` functions only (zero new UniFFI Record/Enum bloat).
//! - Signed `i64`/`i32` ONLY on all FFI parameters and envelope fields — zero `u64`/`u32`.
//! - Compact `schemaVersion: 1` JSON envelopes (`schema_version` accepted as input alias).
//! - Zero production `.unwrap()`/`.expect()`; malformed JSON or invalid inputs return structured
//!   error envelopes fail-closed without panicking.

use std::collections::BTreeMap;

use goat2_client_rich::chart::parse_chart_json;
use goat2_client_rich::detector::{
    RichBlockKind, RichDocumentSegment, RichFenceMetadata, RichFenceRoute, classify_fence_language,
    ends_inside_open_fence, extract_rich_segments, fence_language, is_js_whitespace, js_trim,
    parse_fence_metadata, route_rich_fence,
};
use goat2_client_rich::genui::parse_and_validate_genui_card;
use goat2_client_rich::live_html::{
    LiveHtmlDocumentOptions, LiveHtmlRenderMode, LiveHtmlThemeMode, LiveHtmlThemeTokens,
    build_isolated_bridge_script, build_live_html_document, csp_for_mode, navigation_decision,
};
use goat2_client_wire::errors::{RpcErrorInput, classify_rpc_error};
use goat2_client_wire::id::{
    FleetRemoteMachineKey, RemoteMachineThreadId, parse_fleet_remote_machine_key,
    parse_host_scoped_thread_id_strict, parse_remote_machine_thread_id,
};
use goat2_client_wire::priority::{
    LaunchLift, PendingSubagentRequest, PriorityHoldState, PriorityThreadCandidate,
    SettledOverride, ThreadRuntimeStatus, sort_and_bucket_priority_threads,
};
use goat2_client_wire::redaction::{redact_diagnostics_json_str, redact_diagnostics_text};
use goat2_client_wire::time::{
    RelativeTimeBucket, classify_relative_time, compact_relative_label,
    ms_until_relative_time_change, parse_rfc3339_ms,
};
use serde::{Deserialize, Serialize};

/// Canonical envelope version for structured `wire_*_json` and `rich_*_json` FFI calls
/// (excluding `wire_redact_diagnostics_json`, which returns the scrubbed JSON/text directly).
pub const WIRE_RICH_SCHEMA_VERSION: i32 = 1;

const FALLBACK_SERIALIZATION_ERROR_JSON: &str = r#"{"schemaVersion":1,"ok":false,"error":{"code":"serialization_failed","message":"failed to encode JSON envelope"}}"#;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct OkEnvelope<T: Serialize> {
    schema_version: i32,
    ok: bool,
    data: T,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ErrEnvelope {
    schema_version: i32,
    ok: bool,
    error: FfiJsonError,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct FfiJsonError {
    code: String,
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    incomplete: Option<bool>,
}

fn encode_ok<T: Serialize>(data: T) -> String {
    match serde_json::to_string(&OkEnvelope {
        schema_version: WIRE_RICH_SCHEMA_VERSION,
        ok: true,
        data,
    }) {
        Ok(json) => json,
        Err(err) => encode_err("serialization_failed", err.to_string(), None),
    }
}

fn encode_err(code: &str, message: impl Into<String>, incomplete: Option<bool>) -> String {
    serde_json::to_string(&ErrEnvelope {
        schema_version: WIRE_RICH_SCHEMA_VERSION,
        ok: false,
        error: FfiJsonError {
            code: code.to_owned(),
            message: message.into(),
            incomplete,
        },
    })
    .unwrap_or_else(|_| FALLBACK_SERIALIZATION_ERROR_JSON.to_owned())
}

fn default_schema_version() -> i32 {
    WIRE_RICH_SCHEMA_VERSION
}

fn default_true() -> bool {
    true
}

fn default_live_html_mode() -> LiveHtmlRenderMode {
    LiveHtmlRenderMode::LiveHtml
}

fn validate_schema_version(version: i32) -> Result<(), String> {
    if version == WIRE_RICH_SCHEMA_VERSION {
        Ok(())
    } else {
        Err(encode_err(
            "unsupported_schema_version",
            format!("unsupported schemaVersion {version}; expected {WIRE_RICH_SCHEMA_VERSION}"),
            None,
        ))
    }
}

fn decode_object_json<T: for<'de> Deserialize<'de>>(raw_json: &str) -> Result<T, String> {
    let value: serde_json::Value = serde_json::from_str(raw_json)
        .map_err(|err| encode_err("invalid_json", err.to_string(), None))?;
    if !value.is_object() {
        return Err(encode_err(
            "invalid_json",
            "expected a JSON object payload",
            None,
        ));
    }
    serde_json::from_value(value).map_err(|err| encode_err("invalid_json", err.to_string(), None))
}

fn deserialize_double_option<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct PriorityHoldStateInput {
    held_settled_override: SettledOverride,
    released: bool,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct PriorityThreadCandidateInput {
    environment_id: Option<String>,
    thread_id: Option<String>,
    created_at_ms: i64,
    updated_at_ms: i64,
    latest_user_message_at_ms: Option<i64>,
    #[serde(deserialize_with = "deserialize_double_option")]
    latest_user_authored_message_at_ms: Option<Option<i64>>,
    has_pending_approvals: bool,
    has_pending_user_input: bool,
    pending_subagent_request: Option<PendingSubagentRequest>,
    pending_guest_message_count: i32,
    runtime_status: Option<ThreadRuntimeStatus>,
    runtime_is_usage_limit: bool,
    blocked_on_thread_wait: bool,
    latest_run_start_held: bool,
    latest_run_completed_at_ms: Option<i64>,
    latest_run_interrupted_or_cancelled: bool,
    #[serde(deserialize_with = "deserialize_double_option")]
    notification_completed_at_ms: Option<Option<i64>>,
    marked_unread_completion_at_ms: Option<i64>,
    #[serde(deserialize_with = "deserialize_double_option")]
    server_last_visited_at_ms: Option<Option<i64>>,
    local_last_visited_at_ms: Option<i64>,
    woke_at_ms: Option<i64>,
    snoozed_until_ms: Option<i64>,
    settled_override: SettledOverride,
    has_queued_messages: bool,
    pinned: bool,
    is_remote_delegated_child: bool,
    has_child_attention: bool,
    launch_lift: Option<LaunchLift>,
}

impl TryFrom<PriorityThreadCandidateInput> for PriorityThreadCandidate {
    type Error = String;

    fn try_from(input: PriorityThreadCandidateInput) -> Result<Self, Self::Error> {
        let environment_id = input
            .environment_id
            .ok_or_else(|| "missing required field `environmentId`".to_owned())?;
        let thread_id = input
            .thread_id
            .ok_or_else(|| "missing required field `threadId`".to_owned())?;
        let pending_guest_message_count = u32::try_from(input.pending_guest_message_count)
            .map_err(|_| {
                format!(
                    "pendingGuestMessageCount must be non-negative (got {})",
                    input.pending_guest_message_count
                )
            })?;
        Ok(Self {
            environment_id,
            thread_id,
            created_at_ms: input.created_at_ms,
            updated_at_ms: input.updated_at_ms,
            latest_user_message_at_ms: input.latest_user_message_at_ms,
            latest_user_authored_message_at_ms: input.latest_user_authored_message_at_ms,
            has_pending_approvals: input.has_pending_approvals,
            has_pending_user_input: input.has_pending_user_input,
            pending_subagent_request: input.pending_subagent_request,
            pending_guest_message_count,
            runtime_status: input.runtime_status,
            runtime_is_usage_limit: input.runtime_is_usage_limit,
            blocked_on_thread_wait: input.blocked_on_thread_wait,
            latest_run_start_held: input.latest_run_start_held,
            latest_run_completed_at_ms: input.latest_run_completed_at_ms,
            latest_run_interrupted_or_cancelled: input.latest_run_interrupted_or_cancelled,
            notification_completed_at_ms: input.notification_completed_at_ms,
            marked_unread_completion_at_ms: input.marked_unread_completion_at_ms,
            server_last_visited_at_ms: input.server_last_visited_at_ms,
            local_last_visited_at_ms: input.local_last_visited_at_ms,
            woke_at_ms: input.woke_at_ms,
            snoozed_until_ms: input.snoozed_until_ms,
            settled_override: input.settled_override,
            has_queued_messages: input.has_queued_messages,
            pinned: input.pinned,
            is_remote_delegated_child: input.is_remote_delegated_child,
            has_child_attention: input.has_child_attention,
            launch_lift: input.launch_lift,
        })
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SortPriorityThreadsInput {
    #[serde(default = "default_schema_version", alias = "schema_version")]
    schema_version: i32,
    #[serde(default)]
    candidates: Vec<PriorityThreadCandidateInput>,
    now_ms: i64,
    #[serde(default)]
    holds: BTreeMap<String, PriorityHoldStateInput>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClassifyRpcErrorInput {
    #[serde(default = "default_schema_version", alias = "schema_version")]
    schema_version: i32,
    #[serde(default)]
    raw_message: String,
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    subsystem: Option<String>,
    #[serde(default)]
    http_status: Option<i32>,
    #[serde(default)]
    json_rpc_code: Option<i64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ParsedHostScopedIdData {
    is_scoped: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    environment_id: Option<String>,
    thread_id: String,
    canonical_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    remote_machine: Option<RemoteMachineThreadId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    fleet_remote_key: Option<FleetRemoteMachineKey>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct FormattedRelativeTimeData {
    timestamp_ms: i64,
    bucket: RelativeTimeBucket,
    compact_label: String,
    ms_until_change: i64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct RichSegmentsData {
    segments: Vec<RichDocumentSegment>,
    ends_inside_open_fence: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct RichFenceRouteData {
    route: RichFenceRoute,
    kind: RichBlockKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    language: Option<String>,
    meta: RichFenceMetadata,
}

#[derive(Debug, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct LiveHtmlThemeTokensInput {
    mode: LiveHtmlThemeMode,
    font_scale: f32,
    tokens: BTreeMap<String, String>,
}

impl Default for LiveHtmlThemeTokensInput {
    fn default() -> Self {
        Self {
            mode: LiveHtmlThemeMode::Dark,
            font_scale: 1.0,
            tokens: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LiveHtmlOptionsInput {
    #[serde(default = "default_schema_version", alias = "schema_version")]
    schema_version: i32,
    #[serde(default = "default_live_html_mode")]
    mode: LiveHtmlRenderMode,
    #[serde(default)]
    theme: LiveHtmlThemeTokensInput,
    #[serde(default)]
    bridge_nonce: String,
    #[serde(default)]
    fullscreen: bool,
    #[serde(default)]
    compact: bool,
    #[serde(default = "default_true")]
    is_final: bool,
    /// When `true` on non-SVG modes with a non-empty `bridgeNonce`, omits the page-world bridge
    /// from the HTML document and returns `isolatedBridgeScript` for `WKContentWorld.defaultClient`.
    #[serde(default)]
    include_isolated_bridge_script: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct LiveHtmlDocumentData {
    html: String,
    csp: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    isolated_bridge_script: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct NavigationDecisionInput {
    #[serde(default = "default_schema_version", alias = "schema_version")]
    schema_version: i32,
    url: String,
    #[serde(default)]
    is_main_frame: bool,
    #[serde(default)]
    is_user_link_activated: bool,
    #[serde(default = "default_live_html_mode")]
    mode: LiveHtmlRenderMode,
    #[serde(default)]
    source_url: Option<String>,
    #[serde(default)]
    allowed_frame_domains: Vec<String>,
}

/// Partitions and sorts priority thread candidates with exact RN parity.
#[uniffi::export]
pub fn wire_sort_priority_threads_json(input_json: String) -> String {
    let input: SortPriorityThreadsInput = match decode_object_json(&input_json) {
        Ok(parsed) => parsed,
        Err(err_json) => return err_json,
    };
    if let Err(err_json) = validate_schema_version(input.schema_version) {
        return err_json;
    }

    let mut candidates = Vec::with_capacity(input.candidates.len());
    for candidate in input.candidates {
        match PriorityThreadCandidate::try_from(candidate) {
            Ok(valid) => candidates.push(valid),
            Err(reason) => return encode_err("invalid_input", reason, None),
        }
    }

    let holds: BTreeMap<String, PriorityHoldState> = input
        .holds
        .into_iter()
        .map(|(k, v)| {
            (
                k,
                PriorityHoldState {
                    held_settled_override: v.held_settled_override,
                    released: v.released,
                },
            )
        })
        .collect();
    let result = sort_and_bucket_priority_threads(&candidates, input.now_ms, &holds);
    encode_ok(result)
}

/// Classifies an RPC or transport error into sanitized retryability and localization keys.
#[uniffi::export]
pub fn wire_classify_rpc_error_json(input_json: String) -> String {
    let input: ClassifyRpcErrorInput = match decode_object_json(&input_json) {
        Ok(parsed) => parsed,
        Err(err_json) => return err_json,
    };
    if let Err(err_json) = validate_schema_version(input.schema_version) {
        return err_json;
    }

    let http_status = match input.http_status {
        Some(status) => match u16::try_from(status) {
            Ok(valid) => Some(valid),
            Err(_) => {
                return encode_err(
                    "invalid_input",
                    format!("httpStatus out of range (0..=65535): {status}"),
                    None,
                );
            }
        },
        None => None,
    };

    let classified = classify_rpc_error(&RpcErrorInput {
        raw_message: &input.raw_message,
        code: input.code.as_deref(),
        subsystem: input.subsystem.as_deref(),
        http_status,
        json_rpc_code: input.json_rpc_code,
    });
    encode_ok(classified)
}

/// Scrubs credentials from diagnostic text via the shared `goat2-secret-redaction` engine.
#[uniffi::export]
pub fn wire_redact_diagnostics_text(text: String) -> String {
    redact_diagnostics_text(&text)
}

/// Scrubs credentials structurally from a diagnostic JSON string (falling back to text scrubbing).
/// Returns the scrubbed JSON/text string directly (not wrapped in a `schemaVersion` envelope).
#[uniffi::export]
pub fn wire_redact_diagnostics_json(json_str: String) -> String {
    redact_diagnostics_json_str(&json_str)
}

/// Parses a host-scoped, unscoped, remote-machine, or fleet-remote identifier into a JSON envelope.
#[uniffi::export]
pub fn wire_parse_host_scoped_id_json(raw: String) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return encode_err("invalid_input", "raw id must not be empty", None);
    }
    if trimmed.chars().any(|c| {
        let cp = c as u32;
        cp <= 0x1F || (0x7F..=0x9F).contains(&cp) || matches!(c, '\u{2028}' | '\u{2029}')
    }) {
        return encode_err(
            "invalid_input",
            "raw id must not contain control characters",
            None,
        );
    }

    let data = if let Some(scoped) = parse_host_scoped_thread_id_strict(trimmed) {
        let canonical_id = scoped.composite_id();
        let remote_machine = parse_remote_machine_thread_id(&scoped.thread_id);
        let fleet_remote_key = parse_fleet_remote_machine_key(&scoped.environment_id);
        ParsedHostScopedIdData {
            is_scoped: true,
            environment_id: Some(scoped.environment_id),
            thread_id: scoped.thread_id,
            canonical_id,
            remote_machine,
            fleet_remote_key,
        }
    } else {
        ParsedHostScopedIdData {
            is_scoped: false,
            environment_id: None,
            thread_id: trimmed.to_owned(),
            canonical_id: trimmed.to_owned(),
            remote_machine: parse_remote_machine_thread_id(trimmed),
            fleet_remote_key: parse_fleet_remote_machine_key(trimmed),
        }
    };
    encode_ok(data)
}

/// Parses an RFC3339 timestamp and computes its relative bucket, compact label, and next tick delay.
#[uniffi::export]
pub fn wire_format_relative_time_json(iso: String, now_ms: i64) -> String {
    let Some(timestamp_ms) = parse_rfc3339_ms(&iso) else {
        return encode_err("invalid_timestamp", "invalid RFC3339 timestamp", None);
    };
    let bucket = classify_relative_time(timestamp_ms, now_ms);
    let compact_label = compact_relative_label(Some(timestamp_ms), now_ms);
    let ms_until_change = ms_until_relative_time_change(timestamp_ms, now_ms);
    encode_ok(FormattedRelativeTimeData {
        timestamp_ms,
        bucket,
        compact_label,
        ms_until_change,
    })
}

/// Splits markdown into interleaved plain-markdown and detected rich visual block segments.
#[uniffi::export]
pub fn rich_extract_segments_json(markdown: String) -> String {
    let segments = extract_rich_segments(&markdown);
    let ends_inside_open_fence = ends_inside_open_fence(&markdown);
    encode_ok(RichSegmentsData {
        segments,
        ends_inside_open_fence,
    })
}

/// Routes a fenced block info string to its canonical renderer route, block kind, and metadata.
#[uniffi::export]
pub fn rich_route_fence_json(
    info: Option<String>,
    is_closed: bool,
    math_enabled: bool,
    genui_budgeted: bool,
) -> String {
    let info_ref = info.as_deref();
    let route = route_rich_fence(info_ref, is_closed, math_enabled, genui_budgeted);
    let language = fence_language(info_ref);
    let kind = language
        .as_deref()
        .map(classify_fence_language)
        .unwrap_or(RichBlockKind::Code);
    let meta_str = info_ref
        .map(js_trim)
        .and_then(|trimmed| {
            trimmed
                .find(is_js_whitespace)
                .map(|ws_idx| js_trim(&trimmed[ws_idx..]))
        })
        .unwrap_or("");
    let meta = parse_fence_metadata(meta_str);
    encode_ok(RichFenceRouteData {
        route,
        kind,
        language,
        meta,
    })
}

/// Parses and validates a GenUI v1 card JSON payload under zero-egress security rules.
#[uniffi::export]
pub fn rich_validate_genui_card_json(raw: String, streaming: bool) -> String {
    match parse_and_validate_genui_card(&raw, streaming) {
        Ok(spec) => encode_ok(spec),
        Err(failure) => encode_err(&failure.code, failure.message, Some(failure.incomplete)),
    }
}

/// Builds a CSP-hardened LiveHTML/SVG document with KitCSS tokens and egress lockdown.
#[uniffi::export]
pub fn rich_build_live_html_document_json(fragment: String, options_json: String) -> String {
    let input: LiveHtmlOptionsInput = match decode_object_json(&options_json) {
        Ok(parsed) => parsed,
        Err(err_json) => return err_json,
    };
    if let Err(err_json) = validate_schema_version(input.schema_version) {
        return err_json;
    }

    let use_isolated_bridge = input.include_isolated_bridge_script
        && input.mode != LiveHtmlRenderMode::Svg
        && !input.bridge_nonce.is_empty();
    let isolated_bridge_script = if use_isolated_bridge {
        Some(build_isolated_bridge_script(&input.bridge_nonce))
    } else {
        None
    };

    let options = LiveHtmlDocumentOptions {
        mode: input.mode,
        theme: LiveHtmlThemeTokens {
            mode: input.theme.mode,
            font_scale: input.theme.font_scale,
            tokens: input.theme.tokens,
        },
        bridge_nonce: if input.include_isolated_bridge_script
            || input.mode == LiveHtmlRenderMode::Svg
        {
            String::new()
        } else {
            input.bridge_nonce
        },
        fullscreen: input.fullscreen,
        compact: input.compact,
        is_final: input.is_final,
    };

    let html = build_live_html_document(&fragment, &options);
    let csp = csp_for_mode(options.mode);
    encode_ok(LiveHtmlDocumentData {
        html,
        csp,
        isolated_bridge_script,
    })
}

/// Evaluates fail-closed WebView navigation policy for a target URL.
#[uniffi::export]
pub fn rich_navigation_decision_json(input_json: String) -> String {
    let input: NavigationDecisionInput = match decode_object_json(&input_json) {
        Ok(parsed) => parsed,
        Err(err_json) => return err_json,
    };
    if let Err(err_json) = validate_schema_version(input.schema_version) {
        return err_json;
    }

    let decision = navigation_decision(
        &input.url,
        input.is_main_frame,
        input.is_user_link_activated,
        input.mode,
        input.source_url.as_deref(),
        &input.allowed_frame_domains,
    );
    encode_ok(decision)
}

/// Parses, repairs (when streaming), bounds-checks, and normalizes a `chart-json` payload.
#[uniffi::export]
pub fn rich_parse_chart_json(raw: String, streaming: bool) -> String {
    match parse_chart_json(&raw, streaming) {
        Ok(result) => encode_ok(result),
        Err(err) => encode_err("invalid_chart_json", err.reason, None),
    }
}

#[cfg(test)]
#[path = "wire_rich_ffi_tests.rs"]
mod tests;
