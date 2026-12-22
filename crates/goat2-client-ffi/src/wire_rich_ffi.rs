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
    LaunchLift, PendingBackgroundTask, PendingSubagentRequest, PriorityHoldState,
    PriorityThreadCandidate, SettledOverride, ThreadCardStatus, ThreadChildKind, ThreadListSection,
    ThreadPriorityRank, ThreadRequestKind, ThreadRuntimeStatus, priority_rank_for_card_status,
    resolve_thread_card_status, section_for_card_status, sort_and_bucket_priority_threads,
    thread_last_prompt_at_ms,
};
use goat2_client_wire::redaction::{redact_diagnostics_json_str, redact_diagnostics_text};
use goat2_client_wire::time::{
    RelativeTimeBucket, classify_relative_time, compact_relative_label,
    ms_until_relative_time_change, parse_rfc3339_ms,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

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

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct PriorityHoldStateInput {
    held_settled_override: SettledOverride,
    released: bool,
}

/// Decodes a normalized candidate row, or returns the error envelope to hand back.
fn decode_candidate(value: Value) -> Result<PriorityThreadCandidate, String> {
    for field in ["environmentId", "threadId"] {
        if value.get(field).is_none_or(Value::is_null) {
            let reason = format!("missing required field `{field}`");
            return Err(encode_err("invalid_input", reason, None));
        }
    }
    if let Some(count) = value
        .get("pendingGuestMessageCount")
        .and_then(Value::as_i64)
        && count < 0
    {
        let reason = format!("pendingGuestMessageCount must be non-negative (got {count})");
        return Err(encode_err("invalid_input", reason, None));
    }
    serde_json::from_value(value).map_err(|err| encode_err("invalid_json", err.to_string(), None))
}

fn text<'a>(object: &'a Value, key: &str) -> Option<&'a str> {
    let trimmed = object.get(key)?.as_str()?.trim();
    (!trimmed.is_empty()).then_some(trimmed)
}

fn word(object: &Value, key: &str) -> Option<String> {
    text(object, key).map(str::to_ascii_lowercase)
}

fn flag(object: &Value, key: &str) -> bool {
    object.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn count(object: &Value, key: &str) -> u32 {
    let raw = object.get(key).and_then(Value::as_u64).unwrap_or(0);
    u32::try_from(raw).unwrap_or(u32::MAX)
}

/// Reads one of the wire enums; a value from a newer host reads as absent.
fn wire_enum<T: for<'de> Deserialize<'de>>(object: &Value, key: &str) -> Option<T> {
    serde_json::from_value(Value::String(word(object, key)?)).ok()
}

fn run_status(object: &Value, key: &str) -> Option<ThreadRuntimeStatus> {
    match word(object, key)?.as_str() {
        "working" => Some(ThreadRuntimeStatus::Running),
        "needs_you" => Some(ThreadRuntimeStatus::Waiting),
        "error" | "limited" | "usage_limit" => Some(ThreadRuntimeStatus::Failed),
        _ => wire_enum(object, key),
    }
}

/// The only summary the host writes for a run whose engine could not start (`failedStart.ts`).
const FAILED_START_SUMMARY: &str = "The engine could not start. Retry or drop?";

/// Normalizes a host `ThreadCard` once for both platforms (RN `shellProjection.ts`, web
/// `cardShell.ts`), replacing the separate Swift and Kotlin readings of the same fields.
fn candidate_from_card(
    environment_id: &str,
    card: &Value,
) -> Result<PriorityThreadCandidate, String> {
    let thread_id = text(card, "id")
        .ok_or_else(|| encode_err("invalid_input", "card requires a non-empty `id`", None))?;
    let null = Value::Null;
    let part = |key: &str| card.get(key).unwrap_or(&null);
    let at = |key: &str| text(card, key).and_then(parse_rfc3339_ms);

    let open_asks = count(card, "openAsks");
    let has_active_run = text(card, "activeRunId").is_some();
    let needs_you = part("needsYou");
    // Port of `isFailedStartHold`: a failed run with a Retry banner, never a question.
    let failed_start = word(needs_you, "kind").as_deref() == Some("resend")
        && text(needs_you, "summary") == Some(FAILED_START_SUMMARY)
        && word(card, "latestRunOutcome").as_deref() == Some("failed")
        && !has_active_run
        && open_asks == 0
        && count(card, "openResends") <= 1;
    let preparation = word(part("workspace"), "preparation");
    let failed_before_start = failed_start || preparation.as_deref() == Some("failed");
    // An unknown kind from a newer host still needs an answer.
    let request_kind = (needs_you.is_object() && !failed_start)
        .then(|| wire_enum(needs_you, "kind").unwrap_or(ThreadRequestKind::Approval));

    let card_status = word(card, "status");
    // An idle card only means no run; an idle runtime is a session parked on background work.
    let run_from_card = run_status(card, "status")
        .filter(|status| *status != ThreadRuntimeStatus::Idle)
        .map(|status| match preparation.as_deref() {
            Some("preparing") if status == ThreadRuntimeStatus::Queued => {
                ThreadRuntimeStatus::Preparing
            }
            _ => status,
        });
    let runtime = part("runtime");
    let runtime_status = if failed_before_start {
        Some(ThreadRuntimeStatus::Failed)
    } else {
        run_from_card.or_else(|| run_status(runtime, "status"))
    };

    let mut pending_background_tasks: Vec<PendingBackgroundTask> = part("pendingBackgroundTasks")
        .as_array()
        .into_iter()
        .flatten()
        .map(|task| PendingBackgroundTask {
            kind: word(task, "kind").unwrap_or_default(),
            awaited: flag(task, "awaited"),
        })
        .collect();
    let awaited_process = part("activeBackgroundProcesses")
        .as_array()
        .is_some_and(|all| {
            all.iter()
                .any(|p| word(p, "mode").as_deref() == Some("completion"))
        });
    if awaited_process || count(part("children"), "running") > 0 {
        pending_background_tasks.push(PendingBackgroundTask {
            kind: "subagent".to_owned(),
            awaited: true,
        });
    }

    let launcher = part("launchedBy");
    let launched =
        word(launcher, "kind").as_deref() == Some("launch") && text(launcher, "threadId").is_some();
    let delegated = word(launcher, "via").as_deref() == Some("delegate_task");
    let has_parent = text(part("parent"), "threadId").is_some();
    let child_kind = if text(card, "sideChatOf").is_some() {
        ThreadChildKind::None
    } else if has_parent || delegated {
        ThreadChildKind::Subagent
    } else if launched {
        ThreadChildKind::Subthread
    } else {
        ThreadChildKind::None
    };

    let updated_at_ms = at("updatedAt")
        .or_else(|| at("lastActivityAt"))
        .unwrap_or(0);
    let woke_at_ms = at("wokeAt");
    let unread = flag(card, "unread");
    // The card says read or unread, not when it was read. As in RN, the visit falls just before the
    // earliest thing left to see.
    let last_visited_at_ms = if unread {
        [
            "snoozedUntil",
            "wokeAt",
            "needsYouAt",
            "latestRunCompletedAt",
        ]
        .into_iter()
        .filter_map(at)
        .fold(updated_at_ms, i64::min)
        .saturating_sub(1)
    } else {
        woke_at_ms.map_or(updated_at_ms, |woke| {
            updated_at_ms.min(woke.saturating_sub(1))
        })
    };
    let settled_override = match (word(card, "settledOverride").as_deref(), at("settledAt")) {
        (Some("settled"), _) => SettledOverride::Settled,
        (Some("active" | "unsettled"), _) => SettledOverride::Active,
        (_, Some(settled)) if at("unsettledAt").is_none_or(|unsettled| settled >= unsettled) => {
            SettledOverride::Settled
        }
        _ => SettledOverride::None,
    };

    Ok(PriorityThreadCandidate {
        environment_id: environment_id.to_owned(),
        thread_id: thread_id.to_owned(),
        created_at_ms: at("createdAt")
            .or_else(|| at("lastActivityAt"))
            .unwrap_or(updated_at_ms),
        updated_at_ms,
        latest_user_message_at_ms: at("latestUserMessageAt"),
        latest_user_authored_message_at_ms: card
            .get("latestUserAuthoredMessageAt")
            .map(|_| at("latestUserAuthoredMessageAt")),
        has_pending_approvals: flag(card, "hasPendingApprovals")
            || matches!(request_kind, None | Some(ThreadRequestKind::UsageLimit)) && open_asks > 0
            || request_kind.is_none()
                && !failed_before_start
                && card_status.as_deref() == Some("needs_you"),
        has_pending_user_input: flag(card, "hasPendingUserInput")
            || request_kind == Some(ThreadRequestKind::UsageLimit)
                && count(card, "openResends") > 0,
        has_other_open_requests: open_asks > 1,
        pending_subagent_request: wire_enum::<PendingSubagentRequest>(
            card,
            "pendingSubagentRequest",
        ),
        pending_guest_message_count: count(card, "pendingGuestMessageCount"),
        runtime_status,
        runtime_is_usage_limit: word(runtime, "lastErrorClass").as_deref() == Some("usage_limit")
            || matches!(card_status.as_deref(), Some("limited" | "usage_limit")),
        blocked_on_thread_wait: flag(card, "blockedOnThreadWait"),
        latest_run_start_held: flag(card, "latestRunStartHeld"),
        latest_run_completed_at_ms: at("latestRunCompletedAt"),
        notification_completed_at_ms: Some(None),
        marked_unread_completion_at_ms: unread.then_some(updated_at_ms),
        server_last_visited_at_ms: Some(Some(last_visited_at_ms)),
        woke_at_ms,
        snoozed_until_ms: at("snoozedUntil"),
        settled_override,
        has_queued_messages: card_status.as_deref() == Some("queued"),
        pinned: text(card, "pinnedAt").is_some(),
        is_remote_delegated_child: launched
            && delegated
            && !has_parent
            && text(launcher, "environmentId").is_some(),
        has_child_attention: count(part("children"), "needsYou") > 0,
        request_kind,
        activity_run_status: (!failed_before_start)
            .then(|| run_status(card, "activityRunStatus"))
            .flatten(),
        has_active_run: has_active_run && !failed_before_start,
        provider_waiting: part("providerWait").is_object()
            && word(part("providerWait"), "state").as_deref() != Some("exhausted"),
        start_hold: part("startHold").is_object()
            && text(part("startHold"), "runId")
                .is_none_or(|held| text(card, "activeRunId").is_none_or(|active| active == held)),
        pending_background_tasks,
        fenced: part("fenced").is_object(),
        archived: text(card, "archivedAt").is_some(),
        snoozed_at_ms: at("snoozedAt"),
        needs_you_at_ms: at("needsYouAt"),
        child_kind,
        ..Default::default()
    })
}

/// A host `ThreadCard` with the environment it came from.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HostCardInput {
    environment_id: String,
    card: Value,
    #[serde(default)]
    launch_lift: Option<LaunchLift>,
}

impl HostCardInput {
    fn into_candidate(self) -> Result<PriorityThreadCandidate, String> {
        let mut candidate = candidate_from_card(&self.environment_id, &self.card)?;
        candidate.launch_lift = self.launch_lift;
        Ok(candidate)
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ResolveThreadCardStatusInput {
    #[serde(default = "default_schema_version", alias = "schema_version")]
    schema_version: i32,
    now_ms: i64,
    #[serde(flatten)]
    host_card: HostCardInput,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ThreadCardStatusData {
    scoped_key: String,
    thread_id: String,
    #[serde(flatten)]
    card: ThreadCardStatus,
    priority_rank: Option<ThreadPriorityRank>,
    /// `null` for an archived card.
    section: Option<ThreadListSection>,
    last_prompt_at_ms: i64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SortPriorityThreadsInput {
    #[serde(default = "default_schema_version", alias = "schema_version")]
    schema_version: i32,
    #[serde(default)]
    candidates: Vec<Value>,
    /// Host cards, normalized here so clients need not build `candidates` themselves.
    #[serde(default)]
    cards: Vec<HostCardInput>,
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

/// Projects one host `ThreadCard` (`{ schemaVersion, nowMs, environmentId, card, launchLift? }`) to the
/// status, attention, snooze, unread, archived, child kind, rank and section its row shows.
/// iOS and Android both call this instead of reading status fields from the card themselves.
#[uniffi::export]
pub fn wire_resolve_thread_card_status_json(input_json: String) -> String {
    let input: ResolveThreadCardStatusInput = match decode_object_json(&input_json) {
        Ok(parsed) => parsed,
        Err(err_json) => return err_json,
    };
    if let Err(err_json) = validate_schema_version(input.schema_version) {
        return err_json;
    }
    let candidate = match input.host_card.into_candidate() {
        Ok(candidate) => candidate,
        Err(err_json) => return err_json,
    };
    let card = resolve_thread_card_status(&candidate, input.now_ms);
    let priority_rank = priority_rank_for_card_status(&candidate, &card);
    encode_ok(ThreadCardStatusData {
        scoped_key: candidate.scoped_key(),
        card,
        priority_rank,
        section: section_for_card_status(&candidate, &card, priority_rank),
        last_prompt_at_ms: thread_last_prompt_at_ms(&candidate),
        thread_id: candidate.thread_id,
    })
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

    let rows = input.candidates.into_iter().map(decode_candidate);
    let cards = input.cards.into_iter().map(HostCardInput::into_candidate);
    let candidates: Vec<PriorityThreadCandidate> = match rows.chain(cards).collect() {
        Ok(candidates) => candidates,
        Err(err_json) => return err_json,
    };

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

#[cfg(test)]
mod card_status_tests {
    use super::*;
    use serde_json::{Value, json};

    fn data(raw: &str) -> Value {
        let env: Value = serde_json::from_str(raw).expect("valid JSON envelope");
        assert_eq!(env["ok"], true, "unexpected error envelope: {env}");
        env["data"].clone()
    }

    /// Thread id | candidate fields | bucket | rank.
    const CANDIDATES: &str = r#"
activity | {"activityRunStatus":"starting"} | priority | Working
background | {"pendingBackgroundTasks":[{"kind":"subagent"}],"childKind":"subthread"} | priority | Working
dev-server | {"pendingBackgroundTasks":[{"kind":"command"}]} | active |
handoff | {"requestKind":"handoff"} | priority | NeedsYou
raised-hand | {"hasPendingApprovals":true,"snoozedUntilMs":20000} | priority | NeedsYou
old-question | {"requestKind":"question","needsYouAtMs":2000,"snoozedAtMs":3000,"snoozedUntilMs":20000} | snoozed |
archived | {"runtimeStatus":"running","archived":true} | archived |
"#;

    #[test]
    fn sort_ranks_activity_background_attention_snooze_and_archived_from_card_status() {
        for line in CANDIDATES.trim().lines() {
            let cells: Vec<&str> = line.split('|').map(str::trim).collect();
            let mut row: Value = serde_json::from_str(cells[1]).expect(line);
            row["environmentId"] = json!("env");
            row["threadId"] = json!(cells[0]);
            let input = json!({"schemaVersion": 1, "nowMs": 10_000, "candidates": [row]});
            let sorted = data(&wire_sort_priority_threads_json(input.to_string()));
            let placed = &sorted[cells[2]][0];
            if cells[2] == "priority" {
                assert_eq!(placed["threadId"], cells[0], "{line}");
                assert_eq!(placed["rank"], cells[3], "{line}");
                let kind = row["childKind"].as_str().unwrap_or("none");
                assert_eq!(placed["childKind"], kind, "{line}");
            } else {
                assert_eq!(placed, &json!(format!("env:{}", cells[0])), "{line}");
            }
        }
    }

    /// Card fields | status | rank | section, for a card last updated at 12:00 and read at 13:00.
    const HOST_CARDS: &str = r#"
{} | ready | null | active
{"activityRunStatus":"preparing"} | working | "Working" | priority
{"status":"queued","workspace":{"preparation":"preparing"}} | working | "Working" | priority
{"status":"queued","workspace":{"preparation":"failed"}} | failed | null | active
{"status":"running","activeRunId":"r","startHold":{"runId":"r","reason":"unowned_turn"}} | waiting | "Working" | priority
{"status":"running","activeRunId":"r2","startHold":{"runId":"r1","reason":"unowned_turn"}} | working | "Working" | priority
{"snoozedAt":"2026-12-20T12:00:00Z","snoozedUntil":"2026-12-20T12:30:00Z"} | ready | "Unread" | priority
{"status":"failed","snoozedAt":"2026-12-20T10:00:00Z","snoozedUntil":"2026-12-21T00:00:00Z"} | failed | null | snoozed
{"status":"failed","snoozedAt":"2026-12-20T10:00:00Z","snoozedUntil":"2026-12-21T00:00:00Z","latestRunCompletedAt":"2026-12-20T11:00:00Z"} | failed | null | active
{"status":"failed","snoozedAt":"2026-12-20T10:00:00Z","snoozedUntil":"2026-12-20T12:30:00Z","latestRunCompletedAt":"2026-12-20T11:00:00Z"} | failed | null | active
{"needsYou":{"kind":"question"},"openAsks":1,"needsYouAt":"2026-12-20T09:00:00Z","snoozedAt":"2026-12-20T10:00:00Z","snoozedUntil":"2026-12-21T00:00:00Z"} | input | null | snoozed
{"needsYou":{"kind":"question"},"openAsks":2,"needsYouAt":"2026-12-20T09:00:00Z","snoozedAt":"2026-12-20T10:00:00Z","snoozedUntil":"2026-12-21T00:00:00Z"} | input | "NeedsYou" | priority
{"needsYou":{"kind":"decision"},"openAsks":1,"needsYouAt":"2026-12-20T09:00:00Z","snoozedAt":"2026-12-20T10:00:00Z","snoozedUntil":"2026-12-21T00:00:00Z"} | input | "NeedsYou" | priority
{"needsYou":{"kind":"usage_limit"},"snoozedAt":"2026-12-20T10:00:00Z","snoozedUntil":"2026-12-21T00:00:00Z"} | limited | null | snoozed
{"needsYou":{"kind":"usage_limit"},"openResends":1,"snoozedAt":"2026-12-20T10:00:00Z","snoozedUntil":"2026-12-21T00:00:00Z"} | input | "NeedsYou" | priority
{"status":"running","activeRunId":"r","providerWait":{"state":"silent"}} | waiting | "Working" | priority
{"status":"failed","providerWait":{"state":"exhausted"}} | failed | null | active
{"runtime":{"status":"failed","lastErrorClass":"usage_limit"}} | limited | null | active
{"children":{"total":2,"running":1}} | waiting | "Working" | priority
{"activeBackgroundProcesses":[{"mode":"monitor"}]} | ready | null | active
{"pendingBackgroundTasks":[{"kind":"monitor","awaited":true}]} | waiting | "Working" | priority
{"status":"needs_you","openAsks":1,"needsYou":{"kind":"decision"}} | input | "NeedsYou" | priority
{"status":"needs_you","needsYou":{"kind":"from_a_newer_host"}} | approval | "NeedsYou" | priority
{"status":"needs_you","needsYou":{"kind":"usage_limit"}} | limited | null | active
{"status":"needs_you","latestRunOutcome":"failed","openResends":1,"needsYou":{"kind":"resend","summary":"The engine could not start. Retry or drop?"}} | failed | null | active
{"status":"running","activeRunId":"r","fenced":{"reason":"io"}} | ready | null | active
{"unread":true} | ready | "Unread" | priority
{"wokeAt":"2026-12-20T11:00:00Z"} | ready | "Unread" | priority
{"status":"running","snoozedUntil":"2026-12-21T00:00:00Z"} | working | null | snoozed
{"settledAt":"2026-12-20T11:00:00Z"} | ready | null | settled
"#;

    #[test]
    fn host_cards_resolve_to_one_status_rank_and_section() {
        let now_ms = parse_rfc3339_ms("2026-12-20T13:00:00Z").expect("now");
        for line in HOST_CARDS.trim().lines() {
            let cells: Vec<&str> = line.split(" | ").collect();
            let mut card =
                json!({"id": "t1", "status": "idle", "updatedAt": "2026-12-20T12:00:00Z"});
            let fields: Value = serde_json::from_str(cells[0]).expect(line);
            for (key, value) in fields.as_object().expect(line) {
                card[key] = value.clone();
            }
            let input = json!({"nowMs": now_ms, "environmentId": "env", "card": card});
            let row = data(&wire_resolve_thread_card_status_json(input.to_string()));
            assert_eq!(row["status"], cells[1], "{line}");
            assert_eq!(row["priorityRank"].to_string(), cells[2], "{line}");
            assert_eq!(row["section"], cells[3], "{line}");

            // The list places the same card in the same section.
            let input = json!({"nowMs": now_ms, "cards": [{"environmentId": "env", "card": card}]});
            let sorted = data(&wire_sort_priority_threads_json(input.to_string()));
            assert_eq!(sorted[cells[3]].as_array().map(Vec::len), Some(1), "{line}");
        }
    }

    const CHILD_KINDS: &str = r#"
{"id":"t"} | none
{"id":"t","parent":{"threadId":"p"}} | subagent
{"id":"t","launchedBy":{"kind":"launch","threadId":"p","via":"delegate_task"}} | subagent
{"id":"t","launchedBy":{"kind":"launch","threadId":"p"}} | subthread
{"id":"t","launchedBy":{"kind":"promotion","threadId":"p"}} | none
{"id":"t","sideChatOf":"p"} | none
"#;

    #[test]
    fn host_cards_carry_child_kind_and_archived_and_reject_bad_input() {
        let resolve = |card: Value| {
            let input = json!({"nowMs": 1, "environmentId": "env", "card": card});
            wire_resolve_thread_card_status_json(input.to_string())
        };
        for line in CHILD_KINDS.trim().lines() {
            let (card, kind) = line.split_once(" | ").expect(line);
            let card = serde_json::from_str(card).expect(line);
            assert_eq!(data(&resolve(card))["childKind"], kind, "{line}");
        }
        let archived = data(&resolve(
            json!({"id": "t", "status": "running", "archivedAt": "2026-12-20T12:00:00Z"}),
        ));
        assert_eq!(archived["archived"], true);
        assert_eq!(archived["priorityRank"], Value::Null);
        assert_eq!(archived["section"], Value::Null);
        for bad in [json!({"status": "idle"}), json!("card"), Value::Null] {
            let env: Value = serde_json::from_str(&resolve(bad)).expect("envelope");
            assert_eq!(env["error"]["code"], "invalid_input");
        }
    }
}
