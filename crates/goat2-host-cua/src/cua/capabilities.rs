//! Negotiate rich paste, desktop notifications, auto-settle and calibrated scrolling with
//! `cua-driver-contract` v0.79.2-goat.1. Fail closed on old or malformed versions, missing schema
//! advertisements, read-only mutations, protected apps and unattributed notifications. Never
//! include payloads or notification bodies in errors or telemetry.

use std::collections::{HashMap, HashSet};

use cua_driver_contract::notifications::{
    DismissNotificationInput, ListNotificationsInput, ListNotificationsOutput,
    NotificationActionInput, NotificationIdentity, NotificationRecord, WaitNotificationInput,
    WaitNotificationOutput,
};
use cua_driver_contract::rich_paste::{
    ClipboardWriteRichInput, MAX_RICH_PASTE_BYTES, RICH_PASTE_TOO_LARGE_CODE, RichPasteFormat,
    RichPasteRequest,
};
use cua_driver_contract::{COMPUTER_DENYLIST_REFUSED_CODE, ScrollBy, ToolInput};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::desktop::input_plan::driver_version_at_least;
use super::desktop::settle::WindowSettleOptions;
use super::driver::CuaError;
use super::manifest::{AdmittedApp, ToolSet, capability_manifest, is_sensitive_application};

/// Minimum `cua-driver` release supporting the `v0.79.2-goat.1` additive contract capabilities.
pub const V0792_CAPABILITIES_MIN_DRIVER_VERSION: &str = "0.79.2-goat.1";

/// Maximum byte length retained for a notification `body_preview` after host-side bounding.
pub const MAX_NOTIFICATION_BODY_PREVIEW_BYTES: usize = 512;

/// Bound notification waits to keep stop, pause and turn cleanup responsive.
pub const MAX_HOST_WAIT_NOTIFICATION_MS: u64 = 5_000;

/// Maximum calibrated scroll units accepted by [`ScrollCalibration`].
pub const MAX_CALIBRATED_SCROLL_AMOUNT: u64 = 100;

/// Driver tool name for native auto-settle probing.
pub const WAIT_FOR_WINDOW_SETTLE_TOOL: &str = "wait_for_window_settle";

/// Negotiated driver capabilities default to all false.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DriverCapabilities {
    /// Driver is `>= 0.79.2-goat.1` and advertises `clipboard_write_rich` with `html`/`markdown`.
    pub rich_paste: bool,
    /// Driver is `>= 0.79.2-goat.1` and advertises `list_notifications`.
    pub notifications_read: bool,
    /// Driver is `>= 0.79.2-goat.1` and advertises `wait_notification`.
    pub notifications_wait: bool,
    /// Driver is `>= 0.79.2-goat.1` and advertises `notification_action`.
    pub notifications_action: bool,
    /// Driver is `>= 0.79.2-goat.1` and advertises `dismiss_notification`.
    pub notifications_dismiss: bool,
    /// Driver is `>= 0.79.2-goat.1` and advertises native `wait_for_window_settle` or an
    /// `auto_settle` parameter on input tools.
    pub auto_settle: bool,
    /// Driver advertises the dedicated `wait_for_window_settle` tool specifically.
    pub native_wait_for_window_settle: bool,
    /// Older settle schemas reject unknown keys, including `noisy_ceiling_ms`.
    #[serde(default)]
    pub native_settle_noisy_ceiling: bool,
    /// Driver is `>= 0.79.2-goat.1` and advertises calibrated scroll support (`by` + `amount`
    /// plus `scroll_calibration` or `calibrated` on `scroll`).
    pub scroll_calibration: bool,
    /// The daemon answers control calls on a second socket (driver/window_reads.rs).
    pub two_lane_daemon: bool,
    /// Pictures arrive through the shared 8 MiB frame file (live_frames/shm_ring.rs).
    pub shm_frame_ring_8mib: bool,
    /// get_window_state takes `diff_from_snapshot_id` and answers with a tree difference (driver/tree_diff.rs).
    pub ax_dsl_diff: bool,
    /// Driver advertises locked input support (`locked_input`/`lock_input`/`input_lock` parameter
    /// or dedicated `lock_input`+`unlock_input` / `set_input_lock` tools).
    #[serde(default)]
    pub locked_input: bool,
    /// Driver advertises multi-point drag path support (`drag_path` tool or `path`/`waypoints`/`points`
    /// parameter on `drag`).
    #[serde(default)]
    pub drag_path: bool,
    /// Driver advertises display monitor enumeration (`list_monitors`/`list_displays`/`get_monitors`/
    /// `display_monitors` tool, `monitors`/`include_monitors` on `get_desktop_state`, or
    /// `monitor_id`/`display_id` on `list_windows`).
    #[serde(default)]
    pub display_monitors: bool,
    /// Driver advertises smart-punctuation control on text input (`smart_punctuation` or
    /// `disable_smart_punctuation` on `type_text` or `set_value`).
    #[serde(default)]
    pub smart_punctuation: bool,
    /// Driver advertises rich text style inspection (`get_text_styles`/`read_text_styles`/`text_styles`
    /// tool, or `text_styles`/`include_text_styles` on `get_window_state` or `read_structured_text`).
    #[serde(default)]
    pub text_styles: bool,
    /// Exact optional calibration flag name advertised in `scroll`'s `inputSchema.properties`,
    /// ensuring the host never injects an unadvertised key into `deny_unknown_fields` schemas.
    #[serde(skip)]
    pub scroll_calibration_param: Option<&'static str>,
}

impl DriverCapabilities {
    /// Negotiates capabilities fail-closed from the driver's reported semver and its advertised
    /// `tools/list` schema map (`tool_name -> inputSchema.properties` keys).
    pub fn negotiate(
        driver_version: &str,
        advertised_tools: &HashMap<String, HashSet<String>>,
    ) -> Self {
        if !driver_version_at_least(driver_version, V0792_CAPABILITIES_MIN_DRIVER_VERSION) {
            return Self::default();
        }
        let rich_paste = advertised_tools
            .get(ClipboardWriteRichInput::TOOL_NAME)
            .is_some_and(|props| props.contains("html") && props.contains("markdown"));
        let notifications_read = advertised_tools.contains_key(ListNotificationsInput::TOOL_NAME);
        let notifications_wait = advertised_tools.contains_key(WaitNotificationInput::TOOL_NAME);
        let notifications_action = advertised_tools
            .get(NotificationActionInput::TOOL_NAME)
            .is_some_and(|props| props.contains("identity") && props.contains("action_id"));
        let notifications_dismiss = advertised_tools
            .get(DismissNotificationInput::TOOL_NAME)
            .is_some_and(|props| props.contains("identity"));
        let native_wait_for_window_settle =
            advertised_tools.contains_key(WAIT_FOR_WINDOW_SETTLE_TOOL);
        let native_settle_noisy_ceiling = advertised_tools
            .get(WAIT_FOR_WINDOW_SETTLE_TOOL)
            .is_some_and(|props| props.contains("noisy_ceiling_ms"));
        let auto_settle_param =
            ["click", "type_text", "press_key", "set_value"]
                .iter()
                .any(|tool| {
                    advertised_tools
                        .get(*tool)
                        .is_some_and(|props| props.contains("auto_settle"))
                });
        let auto_settle = native_wait_for_window_settle || auto_settle_param;
        let scroll_calibration_param = advertised_tools.get("scroll").and_then(|props| {
            if !(props.contains("by") && props.contains("amount")) {
                return None;
            }
            if props.contains("scroll_calibration") {
                Some("scroll_calibration")
            } else if props.contains("calibrated") {
                Some("calibrated")
            } else {
                None
            }
        });
        let scroll_calibration = scroll_calibration_param.is_some();
        let ax_dsl_diff = advertised_tools
            .get("get_window_state")
            .is_some_and(|props| props.contains("diff_from_snapshot_id"));
        let locked_input = (advertised_tools.contains_key("lock_input")
            && advertised_tools.contains_key("unlock_input"))
            || advertised_tools.contains_key("set_input_lock")
            || [
                "click",
                "drag",
                "scroll",
                "type_text",
                "press_key",
                "run_steps",
                "start_session",
            ]
            .iter()
            .any(|tool| {
                advertised_tools.get(*tool).is_some_and(|props| {
                    props.contains("locked_input")
                        || props.contains("lock_input")
                        || props.contains("input_lock")
                })
            });
        let drag_path = advertised_tools
            .get("drag_path")
            .is_some_and(|props| {
                props.contains("path") || props.contains("waypoints") || props.contains("points")
            })
            || advertised_tools.get("drag").is_some_and(|props| {
                props.contains("path") || props.contains("waypoints") || props.contains("points")
            });
        let display_monitors = [
            "list_monitors",
            "list_displays",
            "get_monitors",
            "display_monitors",
        ]
        .iter()
        .any(|tool| advertised_tools.contains_key(*tool))
            || advertised_tools
                .get("get_desktop_state")
                .is_some_and(|props| props.contains("monitors") || props.contains("include_monitors"))
            || advertised_tools
                .get("list_windows")
                .is_some_and(|props| props.contains("monitor_id") || props.contains("display_id"));
        let smart_punctuation = ["type_text", "set_value"].iter().any(|tool| {
            advertised_tools.get(*tool).is_some_and(|props| {
                props.contains("smart_punctuation") || props.contains("disable_smart_punctuation")
            })
        });
        let text_styles = ["get_text_styles", "read_text_styles", "text_styles"]
            .iter()
            .any(|tool| advertised_tools.contains_key(*tool))
            || ["get_window_state", "read_structured_text"]
                .iter()
                .any(|tool| {
                    advertised_tools.get(*tool).is_some_and(|props| {
                        props.contains("text_styles") || props.contains("include_text_styles")
                    })
                });
        Self {
            rich_paste,
            notifications_read,
            notifications_wait,
            notifications_action,
            notifications_dismiss,
            auto_settle,
            native_wait_for_window_settle,
            native_settle_noisy_ceiling,
            scroll_calibration,
            scroll_calibration_param,
            two_lane_daemon: false,
            shm_frame_ring_8mib: false,
            ax_dsl_diff,
            locked_input,
            drag_path,
            display_monitors,
            smart_punctuation,
            text_styles,
        }
    }
}

/// Explicit v0.79.2-goat.1 opt-ins. All default to false to preserve least privilege.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct V0792ManifestOptIn {
    pub rich_paste: bool,
    pub notifications_read: bool,
    pub notifications_action: bool,
    pub notifications_dismiss: bool,
    pub native_auto_settle: bool,
}

/// Builds a capability manifest extending the standard production toolset ONLY with explicitly
/// opted-in `v0.79.2-goat.1` tools (never modifying default `ALLOWED_TOOLS` or `EXCLUDED_TOOLS`).
pub fn capability_manifest_with_v0792_opt_in(
    applications: &[AdmittedApp],
    opt_in: V0792ManifestOptIn,
) -> String {
    let mut tools = ToolSet::of_version(super::pin::DRIVER_VERSION).startup_tools(false);
    if opt_in.rich_paste {
        tools.push(ClipboardWriteRichInput::TOOL_NAME);
    }
    if opt_in.notifications_read {
        tools.push(ListNotificationsInput::TOOL_NAME);
        tools.push(WaitNotificationInput::TOOL_NAME);
    }
    if opt_in.notifications_action {
        tools.push(NotificationActionInput::TOOL_NAME);
    }
    if opt_in.notifications_dismiss {
        tools.push(DismissNotificationInput::TOOL_NAME);
    }
    if opt_in.native_auto_settle {
        tools.push(WAIT_FOR_WINDOW_SETTLE_TOOL);
    }
    capability_manifest(applications, Some(&tools))
}

/// Validate a [`RichPasteRequest`] before RPC. Reject empty content and payloads above
/// [`MAX_RICH_PASTE_BYTES`] (1 MiB, `RICH_PASTE_TOO_LARGE_CODE`). Never log or echo `content` or
/// `plain_fallback` in errors. Reject `restore_clipboard: true` because
/// [`ClipboardWriteRichInput`] denies unknown fields and cannot guarantee restoration.
pub fn validate_and_build_rich_paste(
    req: &RichPasteRequest,
    session: Option<&str>,
) -> Result<ClipboardWriteRichInput, CuaError> {
    if req.restore_clipboard {
        return Err(CuaError::Invalid {
            tool: ClipboardWriteRichInput::TOOL_NAME.into(),
            reason: "restore_clipboard is not supported by clipboard_write_rich; refusing fail-closed rather than mutating the clipboard without restoration".into(),
        });
    }
    if req.content.is_empty() {
        return Err(CuaError::Invalid {
            tool: ClipboardWriteRichInput::TOOL_NAME.into(),
            reason: "rich paste content must not be empty".into(),
        });
    }
    if let Err(err) = req.validate() {
        return Err(CuaError::Tool {
            tool: ClipboardWriteRichInput::TOOL_NAME.into(),
            code: Some(RICH_PASTE_TOO_LARGE_CODE.to_owned()),
            message: format!(
                "rich paste payload exceeds the {MAX_RICH_PASTE_BYTES}-byte limit ({} bytes)",
                err.byte_len
            ),
            structured: Some(Box::new(json!({
                "dispatched": false,
                "effect": "refused",
                "code": RICH_PASTE_TOO_LARGE_CODE,
                "byte_len": err.byte_len,
                "max_bytes": err.max_bytes,
            }))),
        });
    }
    let plain_fallback = req
        .plain_fallback
        .as_ref()
        .filter(|s| !s.is_empty())
        .cloned();
    let session = session
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let (html, markdown) = match req.format {
        RichPasteFormat::Html => (Some(req.content.clone()), None),
        RichPasteFormat::Markdown => (None, Some(req.content.clone())),
    };
    Ok(ClipboardWriteRichInput {
        html,
        markdown,
        plain_fallback,
        session,
    })
}

fn non_empty_trimmed(s: Option<&str>) -> Option<&str> {
    s.map(str::trim).filter(|v| !v.is_empty())
}

/// True when a notification identity either originates from an excluded/protected application
/// (checking BOTH `app_id` and `app_name`) or lacks any originating app attribution.
pub fn is_notification_excluded_or_unattributed(identity: &NotificationIdentity) -> bool {
    let app_id = non_empty_trimmed(identity.app_id.as_deref());
    let app_name = non_empty_trimmed(identity.app_name.as_deref());
    if app_id.is_none() && app_name.is_none() {
        return true;
    }
    app_id.is_some_and(is_sensitive_application) || app_name.is_some_and(is_sensitive_application)
}

fn denylist_refusal(tool: &str, message: &str) -> CuaError {
    CuaError::Tool {
        tool: tool.into(),
        code: Some(COMPUTER_DENYLIST_REFUSED_CODE.to_owned()),
        message: message.into(),
        structured: Some(Box::new(json!({
            "dispatched": false,
            "effect": "refused",
            "code": COMPUTER_DENYLIST_REFUSED_CODE,
        }))),
    }
}

/// Validates a pre-dispatch `app_id` filter on `list_notifications` or `wait_notification`.
/// Refusing excluded apps before dispatch prevents timing/arrival existence oracles.
pub fn validate_notification_filter_app(tool: &str, app_id: Option<&str>) -> Result<(), CuaError> {
    if let Some(id) = non_empty_trimmed(app_id)
        && is_sensitive_application(id)
    {
        return Err(denylist_refusal(
            tool,
            "notifications for excluded or protected applications are refused before dispatch",
        ));
    }
    Ok(())
}

/// Validates a [`NotificationIdentity`] before mutating (`notification_action`,
/// `dismiss_notification`), enforcing TOCTOU tuple completeness and hard denylist protection.
pub fn validate_notification_identity(
    tool: &str,
    identity: &NotificationIdentity,
) -> Result<(), CuaError> {
    if identity.notification_id.trim().is_empty()
        || identity.title.trim().is_empty()
        || identity.body_digest.trim().is_empty()
    {
        return Err(CuaError::Invalid {
            tool: tool.into(),
            reason:
                "notification identity requires non-empty notification_id, title, and body_digest"
                    .into(),
        });
    }
    if is_notification_excluded_or_unattributed(identity) {
        return Err(denylist_refusal(
            tool,
            "notification target is excluded or lacks originating app attribution; refused fail-closed",
        ));
    }
    Ok(())
}

/// Validates [`NotificationActionInput`] before dispatch (identity + non-empty `action_id`).
pub fn validate_notification_action_input(input: &NotificationActionInput) -> Result<(), CuaError> {
    validate_notification_identity(NotificationActionInput::TOOL_NAME, &input.identity)?;
    if input.action_id.trim().is_empty() {
        return Err(CuaError::Invalid {
            tool: NotificationActionInput::TOOL_NAME.into(),
            reason: "action_id must not be empty".into(),
        });
    }
    Ok(())
}

/// Validates [`DismissNotificationInput`] before dispatch.
pub fn validate_dismiss_notification_input(
    input: &DismissNotificationInput,
) -> Result<(), CuaError> {
    validate_notification_identity(DismissNotificationInput::TOOL_NAME, &input.identity)
}

fn truncate_utf8_bytes(s: String, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = s[..end].to_owned();
    out.push('…');
    out
}

/// Filters and bounds a single [`NotificationRecord`], returning `None` if it originates from an
/// excluded/protected app or has no app attribution.
pub fn filter_notification_record(mut record: NotificationRecord) -> Option<NotificationRecord> {
    if is_notification_excluded_or_unattributed(&record.identity) {
        return None;
    }
    record.body_preview = record
        .body_preview
        .map(|preview| truncate_utf8_bytes(preview, MAX_NOTIFICATION_BODY_PREVIEW_BYTES));
    Some(record)
}

/// Remove excluded and unattributed notifications and bound previews.
pub fn filter_and_redact_notifications(
    mut output: ListNotificationsOutput,
) -> ListNotificationsOutput {
    output.notifications = output
        .notifications
        .into_iter()
        .filter_map(filter_notification_record)
        .collect();
    output
}

/// Filters a [`WaitNotificationOutput`] so an excluded/unattributed notification NEVER leaks even
/// as an arrival boolean (`matched` is cleared to `false` alongside `notification: None`).
pub fn filter_wait_notification_output(
    mut output: WaitNotificationOutput,
) -> WaitNotificationOutput {
    if let Some(rec) = output.notification.take() {
        if let Some(allowed) = filter_notification_record(rec) {
            output.notification = Some(allowed);
        } else {
            output.matched = false;
            output.notification = None;
        }
    } else if output.matched {
        // Never report `matched: true` without an attributable notification record.
        output.matched = false;
    }
    output
}

/// Clamps [`WaitNotificationInput::timeout_ms`] to a safe upper bound (`max_ms`) so waits cannot
/// stall emergency stop, pause, or turn deadlines.
pub fn clamp_wait_notification_input(
    input: &WaitNotificationInput,
    max_ms: u64,
) -> WaitNotificationInput {
    let mut clamped = input.clone();
    let effective = input
        .timeout_ms
        .unwrap_or(max_ms)
        .min(max_ms)
        .min(MAX_HOST_WAIT_NOTIFICATION_MS);
    clamped.timeout_ms = Some(effective);
    clamped
}

/// Prefer native settling only when negotiated and requested.
pub fn should_prefer_native_auto_settle(
    caps: &DriverCapabilities,
    opts: Option<WindowSettleOptions>,
) -> bool {
    caps.native_wait_for_window_settle && opts.is_some()
}

/// Calibrated scroll specification normalized against [`DriverCapabilities`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScrollCalibration {
    pub by: ScrollBy,
    pub amount: u64,
    pub calibrated: bool,
}

impl ScrollCalibration {
    /// Clamp to `1..=MAX_CALIBRATED_SCROLL_AMOUNT` and enable calibration only if negotiated.
    pub fn resolve(caps: &DriverCapabilities, by: ScrollBy, amount: u64) -> Self {
        Self {
            by,
            amount: amount.clamp(1, MAX_CALIBRATED_SCROLL_AMOUNT),
            calibrated: caps.scroll_calibration,
        }
    }

    /// Send only advertised scroll fields to strict `deny_unknown_fields` schemas.
    pub fn apply_to_args(&self, caps: &DriverCapabilities, args: &mut Map<String, Value>) {
        args.insert("by".into(), json!(self.by.as_str()));
        args.insert("amount".into(), json!(self.amount));
        // Always strip unadvertised calibration hints first so older drivers never fail closed.
        args.remove("scroll_calibration");
        args.remove("calibrated");
        if self.calibrated
            && let Some(param) = caps.scroll_calibration_param
        {
            args.insert(param.into(), json!(true));
        }
    }
}
