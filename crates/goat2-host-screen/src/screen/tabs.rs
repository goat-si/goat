//! Screen-cell tab calls routed through the desktop relay ([super::relay::TabPort]).
//!
//! The host keeps its own table of the tab targetRefs it minted for the current turn: a call
//! whose ref is not one of them (another turn, another thread, a forged or edited ref) is
//! refused before anything is sent. Only a refusal says nothing was sent; a request the desktop
//! did not answer may have landed and is never replayed.
use super::app_port::AppImage;
use super::relay::{TabPort, TabSend};
use crate::cursor::{
    CallKey, CursorHideReason, ScreenCursorPhases, ScreenTargetKind, ScreenTargetRef,
};
use base64::Engine as _;
use goat2_contracts::AgentCursorPoint;
use goat2_contracts::screen_relay::{
    ScreenRelayFilePath, ScreenRelayKey, ScreenRelaySecretValue, ScreenRelaySelector,
    ScreenRelayShortText, ScreenRelayTabId, ScreenRelayText, ScreenRelayUrl, ScreenTabCondition,
    ScreenTabElementRef, ScreenTabHistoryDirection, ScreenTabImageFormat, ScreenTabLoadState,
    ScreenTabModifier, ScreenTabMouseButton, ScreenTabObserveLimits, ScreenTabOutcome,
    ScreenTabPoint, ScreenTabReadFormat, ScreenTabReceiptKind, ScreenTabRef, ScreenTabRequest,
    ScreenTabScreenshotRegion, ScreenTabSecretFillKind, ScreenTabTarget, ScreenTabTextSelection,
};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap};
use std::sync::Mutex;
use tokio::time::Instant;

const DEFAULT_CURSOR_VIEWPORT: (f64, f64) = (1280.0, 800.0);

const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

/// Upper ceiling on `totalChars` forwarded to desktop `observe()` / `read_page()`, leaving room
/// for JSON envelope overhead, element refs, JSON escaping, and multi-byte UTF-8 (CJK/emoji).
const MAX_OBSERVE_TOTAL_CHARS: u32 = 24_000;

/// Upper ceiling on `elements` forwarded to desktop `observe()`. Each element entry carries its
/// host target and observation refs, so larger counts cannot fit in the default 64 KiB cell limit.
const MAX_OBSERVE_ELEMENTS: u32 = 512;

/// Minimum JSON bytes budgeted per element entry when deriving a forwarding cap from `return_bytes`.
const BYTES_PER_OBSERVE_ELEMENT: usize = 160;

/// Suffix appended when host-side observation truncation cuts text or trailing elements.
const OBSERVATION_TRUNCATION_MARKER: &str = "…[truncated]";

/// Cap on duplicated `elements[i].name` JSON bytes during host-side truncation (`indexedText`
/// carries the remaining text up to the cell return budget).
const TRUNCATED_ELEMENT_NAME_MAX_JSON_BYTES: usize = 256;

/// Byte overhead of the `{"v":...}` result wrapper checked by the screen cell against `return_bytes`.
const RESULT_WRAPPER_BYTES: usize = r#"{"v":}"#.len();

/// Bounded per-attempt response timeout for `list_tabs` so a stalled preview relay never hangs
/// until the 30s outer cell deadline (`DF-804`).
const LIST_TABS_ATTEMPT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(4);
/// Maximum attempts for read-only `list_tabs` (initial attempt + 1 clean recovery retry).
const LIST_TABS_MAX_ATTEMPTS: usize = 2;
/// Minimum remaining cell budget required to attempt a `list_tabs` recovery retry.
const LIST_TABS_RETRY_MIN_REMAINING: std::time::Duration = std::time::Duration::from_millis(250);
/// Outer backstop grace past an RPC deadline in case a `TabPort` implementation hangs.
const RELAY_TIMEOUT_GRACE: std::time::Duration = std::time::Duration::from_millis(50);

/// One rendered element row retained from a tab's latest observation for safe diffing.
#[derive(Clone)]
struct StoredTabObservationRow {
    index: usize,
    key: (Option<String>, u64),
    rendered_body: String,
}

/// Snapshot of a tab's latest observation used to compute `+`/`~`/`-` diffs safely.
#[derive(Clone)]
struct StoredTabObservation {
    observation_id: String,
    surface_generation: Option<u64>,
    url: Option<String>,
    interactive_only: bool,
    full_page: bool,
    scope: Option<String>,
    frames: BTreeSet<Option<String>>,
    frame_list: Option<Value>,
    rows: Vec<StoredTabObservationRow>,
    next_index: usize,
    truncated: bool,
}

/// A tab targetRef the host minted for an open or select, and the desktop tab it names.
pub(super) struct StoredTab {
    minted: Value,
    tab: ScreenTabRef,
    last_url: Option<String>,
    viewport: Option<(f64, f64)>,
    element_centers: HashMap<(Option<String>, u64), (f64, f64)>,
    last_point: Option<AgentCursorPoint>,
    last_observation: Option<StoredTabObservation>,
    staged_uploads: Vec<super::upload_guard::StagedUploadDir>,
}

/// The tab methods the relay serves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TabMethod {
    Open,
    Navigate,
    Back,
    Forward,
    Close,
    Observe,
    Logs,
    ListTabs,
    SelectTab,
    Claim,
    Keep,
    Reload,
    Status,
    ReadPage,
    Fetch,
    Select,
    Evaluate,
    Dialog,
    Upload,
    FillSecret,
    FillLogin,
    FillCard,
    FillOneTimeCode,
    Screenshot,
    Click,
    RightClick,
    Hover,
    TypeText,
    PressKey,
    Scroll,
    SetValue,
    Drag,
    SelectText,
    VerifyState,
    WaitFor,
    ReadSiteNote,
    WriteSiteNote,
}

impl TabMethod {
    /// The relayed method for a cell call: shared surface methods (observe, screenshot, click,
    /// etc.) route here only on a tab target (on an app target they belong to the app engine).
    pub(super) fn route(method: &str, tab_target: bool) -> Option<Self> {
        Some(match method {
            "open_tab" => Self::Open,
            "close_tab" => Self::Close,
            "navigate_tab" => Self::Navigate,
            "back_tab" => Self::Back,
            "forward_tab" => Self::Forward,
            "tab_logs" => Self::Logs,
            "list_tabs" => Self::ListTabs,
            "select_tab" => Self::SelectTab,
            "claim_tab" => Self::Claim,
            "keep_tab" => Self::Keep,
            "reload_tab" => Self::Reload,
            "tab_status" => Self::Status,
            "read_page" => Self::ReadPage,
            "fetch_tab" => Self::Fetch,
            "select" => Self::Select,
            "tab_evaluate" => Self::Evaluate,
            "tab_dialog" => Self::Dialog,
            "tab_upload" => Self::Upload,
            "tab_fill_secret" => Self::FillSecret,
            "tab_fill_login" => Self::FillLogin,
            "tab_fill_card" => Self::FillCard,
            "tab_fill_one_time_code" => Self::FillOneTimeCode,
            "read_site_note" if tab_target => Self::ReadSiteNote,
            "write_site_note" if tab_target => Self::WriteSiteNote,
            "observe" if tab_target => Self::Observe,
            "screenshot" if tab_target => Self::Screenshot,
            "click" if tab_target => Self::Click,
            "right_click" if tab_target => Self::RightClick,
            "hover" if tab_target => Self::Hover,
            "type_text" if tab_target => Self::TypeText,
            "press_key" if tab_target => Self::PressKey,
            "scroll" if tab_target => Self::Scroll,
            "set_value" if tab_target => Self::SetValue,
            "drag" if tab_target => Self::Drag,
            "select_text" if tab_target => Self::SelectText,
            "verify_state" if tab_target => Self::VerifyState,
            "wait_for" if tab_target => Self::WaitFor,
            _ => return None,
        })
    }

    /// Whether the call can change the tab; only these can have landed.
    pub(super) fn effecting(self) -> bool {
        match self {
            Self::Observe
            | Self::Logs
            | Self::Screenshot
            | Self::VerifyState
            | Self::ListTabs
            | Self::SelectTab
            | Self::Status
            | Self::ReadPage
            | Self::Fetch
            | Self::WaitFor
            | Self::ReadSiteNote => false,
            Self::Open
            | Self::Close
            | Self::Navigate
            | Self::Back
            | Self::Forward
            | Self::Reload
            | Self::Claim
            | Self::Keep
            | Self::Click
            | Self::RightClick
            | Self::Hover
            | Self::TypeText
            | Self::PressKey
            | Self::Scroll
            | Self::SetValue
            | Self::Drag
            | Self::SelectText
            | Self::Select
            | Self::Dialog
            | Self::Upload
            | Self::Evaluate
            | Self::FillSecret
            | Self::FillLogin
            | Self::FillCard
            | Self::FillOneTimeCode
            | Self::WriteSiteNote => true,
        }
    }
}

fn first_arg(frame: &Value) -> Value {
    frame["args"]
        .as_array()
        .and_then(|a| a.first())
        .cloned()
        .unwrap_or_else(|| json!({}))
}

/// Whether a call names a tab target (in the frame or its argument).
pub(super) fn is_tab_target(frame: &Value) -> bool {
    let kind =
        |v: Option<&Value>| v.and_then(|r| r.get("kind")).and_then(Value::as_str) == Some("tab");
    kind(frame.get("targetRef")) || kind(first_arg(frame).get("targetRef"))
}

pub(super) struct TabCallCtx<'a> {
    pub thread: &'a str,
    pub run_id: &'a str,
    pub turn_id: &'a str,
    pub cell_id: &'a str,
    pub call_id: u64,
    pub deadline: Instant,
    pub return_bytes: usize,
    pub image_bytes: usize,
    pub cursor_phases: Option<&'a ScreenCursorPhases>,
    pub secret_requests: Option<&'a crate::secrets::SecretRequests>,
    pub binding_hints: &'a super::ScreenBindingHints,
    pub upload_roots: &'a [std::path::PathBuf],
    pub site_notes: Option<&'a super::site_notes::SiteNotesStore>,
}

fn tab_cursor_ref(ctx: &TabCallCtx<'_>, tab_ref: &ScreenTabRef) -> ScreenTargetRef {
    ScreenTargetRef {
        thread_id: goat2_contracts::ThreadId::new(ctx.thread),
        id: tab_ref.tab_id.as_str().to_owned(),
        kind: ScreenTargetKind::Tab,
        environment_id: ctx.thread.to_owned(),
        run_id: ctx.run_id.to_owned(),
        turn_id: ctx.turn_id.to_owned(),
        generation: tab_ref.generation.max(1),
    }
}

fn tab_call_key(ctx: &TabCallCtx<'_>) -> CallKey {
    CallKey::Text(format!("{}\u{0}{}", ctx.cell_id, ctx.call_id))
}

fn normalize_tab_point(x: f64, y: f64, viewport: Option<(f64, f64)>) -> Option<AgentCursorPoint> {
    if !x.is_finite() || !y.is_finite() {
        return None;
    }
    let (width, height) = viewport
        .filter(|(w, h)| w.is_finite() && h.is_finite() && *w > 0.0 && *h > 0.0)
        .unwrap_or(DEFAULT_CURSOR_VIEWPORT);
    Some(AgentCursorPoint {
        fx: (x / width).clamp(0.0, 1.0),
        fy: (y / height).clamp(0.0, 1.0),
    })
}

fn extract_viewport_from_value(value: &Value) -> Option<(f64, f64)> {
    let pair = |obj: &Value| -> Option<(f64, f64)> {
        let w = obj.get("width")?.as_f64()?;
        let h = obj.get("height")?.as_f64()?;
        (w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0).then_some((w, h))
    };
    if let Some(vp) = value.get("viewport").and_then(pair) {
        return Some(vp);
    }
    if let Some(vp) = pair(value) {
        return Some(vp);
    }
    let elements = value.get("elements").and_then(Value::as_array)?;
    let mut max_x = 0.0_f64;
    let mut max_y = 0.0_f64;
    for el in elements {
        let Some(bounds) = el.get("bounds").and_then(Value::as_object) else {
            continue;
        };
        let (Some(x), Some(y), Some(w), Some(h)) = (
            bounds.get("x").and_then(Value::as_f64),
            bounds.get("y").and_then(Value::as_f64),
            bounds.get("width").and_then(Value::as_f64),
            bounds.get("height").and_then(Value::as_f64),
        ) else {
            continue;
        };
        if x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0 {
            max_x = max_x.max(x + w);
            max_y = max_y.max(y + h);
        }
    }
    if max_x > 0.0 && max_y > 0.0 {
        Some((
            max_x.max(DEFAULT_CURSOR_VIEWPORT.0),
            max_y.max(DEFAULT_CURSOR_VIEWPORT.1),
        ))
    } else {
        None
    }
}

fn update_stored_tab_geometry(
    tabs: &Mutex<super::child::Bindings>,
    minted_id: &str,
    value: &Value,
    is_observe: bool,
) {
    let mut table = tabs.lock().unwrap();
    let Some(stored) = table.tabs.get_mut(minted_id) else {
        return;
    };
    if let Some(vp) = extract_viewport_from_value(value)
        && (is_observe || stored.viewport.is_none())
    {
        stored.viewport = Some(vp);
    }
    if is_observe && let Some(elements) = value.get("elements").and_then(Value::as_array) {
        stored.element_centers.clear();
        for el in elements {
            let Some(backend_node_id) = el.get("backendNodeId").and_then(Value::as_u64) else {
                continue;
            };
            let Some(bounds) = el.get("bounds").and_then(Value::as_object) else {
                continue;
            };
            let (Some(x), Some(y), Some(w), Some(h)) = (
                bounds.get("x").and_then(Value::as_f64),
                bounds.get("y").and_then(Value::as_f64),
                bounds.get("width").and_then(Value::as_f64),
                bounds.get("height").and_then(Value::as_f64),
            ) else {
                continue;
            };
            if x.is_finite()
                && y.is_finite()
                && w.is_finite()
                && h.is_finite()
                && w >= 0.0
                && h >= 0.0
            {
                let frame_id = el.get("frameId").and_then(Value::as_str).map(str::to_owned);
                stored
                    .element_centers
                    .insert((frame_id, backend_node_id), (x + w / 2.0, y + h / 2.0));
            }
        }
    }
}

fn resolve_target_cursor_point(
    target: Option<&ScreenTabTarget>,
    stored: Option<&StoredTab>,
    fallback_center: bool,
) -> Option<AgentCursorPoint> {
    let viewport = stored.and_then(|s| s.viewport);
    match target {
        Some(ScreenTabTarget::Point { point }) => {
            normalize_tab_point(f64::from(point.x), f64::from(point.y), viewport)
        }
        Some(ScreenTabTarget::Ref { element_ref }) => {
            let center = stored.and_then(|s| {
                let exact_key = (
                    element_ref.frame_id.as_ref().map(|f| f.as_str().to_owned()),
                    element_ref.backend_node_id,
                );
                s.element_centers.get(&exact_key).copied().or_else(|| {
                    s.element_centers
                        .iter()
                        .find(|((_, node_id), _)| *node_id == element_ref.backend_node_id)
                        .map(|(_, pt)| *pt)
                })
            });
            center
                .and_then(|(x, y)| normalize_tab_point(x, y, viewport))
                .or_else(|| stored.and_then(|s| s.last_point))
                .or_else(|| fallback_center.then_some(AgentCursorPoint { fx: 0.5, fy: 0.5 }))
        }
        Some(ScreenTabTarget::Selector { .. }) | None => stored
            .and_then(|s| s.last_point)
            .or_else(|| fallback_center.then_some(AgentCursorPoint { fx: 0.5, fy: 0.5 })),
    }
}

fn extract_reply_cursor_point(
    value: &Value,
    viewport: Option<(f64, f64)>,
) -> Option<AgentCursorPoint> {
    let parse_obj = |obj: &Value| -> Option<AgentCursorPoint> {
        if let (Some(fx), Some(fy)) = (
            obj.get("fx").and_then(Value::as_f64),
            obj.get("fy").and_then(Value::as_f64),
        ) && fx.is_finite()
            && fy.is_finite()
        {
            return Some(AgentCursorPoint {
                fx: fx.clamp(0.0, 1.0),
                fy: fy.clamp(0.0, 1.0),
            });
        }
        let x = obj.get("x").and_then(Value::as_f64)?;
        let y = obj.get("y").and_then(Value::as_f64)?;
        normalize_tab_point(x, y, viewport)
    };
    value
        .get("point")
        .and_then(parse_obj)
        .or_else(|| parse_obj(value))
}

fn emit_tab_action_cursor(
    phases: &ScreenCursorPhases,
    cursor_ref: &ScreenTargetRef,
    method: TabMethod,
    request: &ScreenTabRequest,
    tabs: &Mutex<super::child::Bindings>,
    minted_id: Option<&str>,
) {
    let emissions: Vec<(AgentCursorPoint, bool)> = {
        let mut table = tabs.lock().unwrap();
        let stored = minted_id.and_then(|id| table.tabs.get_mut(id));
        let mut out = Vec::new();
        match request {
            ScreenTabRequest::Click { target, .. } => {
                if let Some(pt) = resolve_target_cursor_point(Some(target), stored.as_deref(), true)
                {
                    if let Some(s) = stored {
                        s.last_point = Some(pt);
                    }
                    out.push((pt, true));
                }
            }
            ScreenTabRequest::Hover { target, .. } => {
                if let Some(pt) = resolve_target_cursor_point(Some(target), stored.as_deref(), true)
                {
                    if let Some(s) = stored {
                        s.last_point = Some(pt);
                    }
                    out.push((pt, false));
                }
            }
            ScreenTabRequest::Drag { from, to, .. } => {
                let from_pt = resolve_target_cursor_point(Some(from), stored.as_deref(), true);
                let to_pt = resolve_target_cursor_point(Some(to), stored.as_deref(), true);
                if let Some(pt) = from_pt {
                    out.push((pt, false));
                }
                if let Some(pt) = to_pt {
                    if let Some(s) = stored {
                        s.last_point = Some(pt);
                    }
                    out.push((pt, true));
                }
            }
            ScreenTabRequest::Scroll { target, .. }
            | ScreenTabRequest::TypeText { target, .. }
            | ScreenTabRequest::FillSecret { target, .. }
            | ScreenTabRequest::FillLogin { target, .. }
            | ScreenTabRequest::FillCard { target, .. } => {
                if let Some(pt) =
                    resolve_target_cursor_point(target.as_ref(), stored.as_deref(), true)
                {
                    if let Some(s) = stored {
                        s.last_point = Some(pt);
                    }
                    out.push((pt, true));
                }
            }
            ScreenTabRequest::SetValue { target, .. }
            | ScreenTabRequest::Select { target, .. }
            | ScreenTabRequest::SelectText { target, .. }
            | ScreenTabRequest::Upload { target, .. } => {
                if let Some(pt) = resolve_target_cursor_point(Some(target), stored.as_deref(), true)
                {
                    if let Some(s) = stored {
                        s.last_point = Some(pt);
                    }
                    out.push((pt, true));
                }
            }
            ScreenTabRequest::PressKey { .. } => {
                if let Some(pt) = resolve_target_cursor_point(None, stored.as_deref(), true) {
                    if let Some(s) = stored {
                        s.last_point = Some(pt);
                    }
                    out.push((pt, true));
                }
            }
            _ => {
                let _ = method;
            }
        }
        out
    };
    for (pt, acting) in emissions {
        phases.pointed(cursor_ref, pt, acting);
    }
}

fn refused(code: &str, message: &str, next_step: &str) -> Value {
    json!({"error":{"code":code,"message":message,"nextStep":next_step,"effectStarted":false}})
}

fn invalid_arg(message: &str, next_step: &str) -> Value {
    refused("invalid_argument", message, next_step)
}

fn possibly_landed(code: &str, message: &str, next_step: &str) -> Value {
    json!({"error":{"code":code,"message":message,"nextStep":next_step,"effectStarted":true,"safety":{"possibleCommit":true}}})
}

fn unavailable() -> Value {
    refused(
        "browser_unavailable",
        "No GOAT desktop browser is attached to this host; nothing was sent.",
        "Open the GOAT desktop app on this machine; its browser attaches to the host by itself. Then run the cell again.",
    )
}

fn refusal_step(reason: &str) -> &'static str {
    match reason {
        "user_in_control" | "not_in_control" => {
            "The person controls this tab; wait until they hand it back, then observe it again."
        }
        "tab_closed" => "The tab is closed; open a new one with screen.openTab({url}).",
        "stale_generation" => {
            "The tab's page changed or requires a fresh observation; call tab.observe() first (or rebind with screen.tab(...) if the tab's guest was replaced) before acting on it."
        }
        "tab_limit" => "Close a tab this thread no longer needs, then open the new one.",
        "no_history_entry" => "There is no page to go to in that direction.",
        "browser_not_installed" => super::browser_helper::INSTALL_HINT,
        "capture_timeout" => {
            "The browser tab did not produce a painted frame in time; observe the tab and try screenshot() again."
        }
        "capture_surface_unavailable" => {
            "The browser tab's display surface was unavailable for capture; verify the window is open and try again."
        }
        "image_too_large" => {
            "The screenshot exceeded the image transfer limit; use observe() or read() instead."
        }
        "redaction_refused" => {
            "Sensitive page content or secret coverage blocked this observation; inspect non-sensitive tab.status() or a narrower non-sensitive scope, or ask the person to handle this page directly."
        }
        "redaction_history_lost" => {
            "The tab's redaction history was reset; check tab.status() or open a fresh non-sensitive view, or ask the person if sensitive content blocks observation."
        }
        "evaluation_failed" => {
            "The JavaScript expression failed to parse and did not run; fix the expression syntax and retry."
        }
        _ => "Nothing was sent; check the tab with observe() before trying again.",
    }
}

fn parse_i32_coord(val: &Value) -> Option<i32> {
    let n = val.as_f64()?;
    if !n.is_finite() {
        return None;
    }
    let rounded = n.round();
    if rounded < f64::from(i32::MIN) || rounded > f64::from(i32::MAX) {
        return None;
    }
    Some(rounded as i32)
}

fn parse_u32_opt(val: Option<&Value>) -> Result<Option<u32>, ()> {
    match val {
        None => Ok(None),
        Some(v) => v
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .map(Some)
            .ok_or(()),
    }
}

fn parse_i32_opt(val: Option<&Value>) -> Result<Option<i32>, ()> {
    match val {
        None => Ok(None),
        Some(v) => parse_i32_coord(v).map(Some).ok_or(()),
    }
}

fn parse_bool_opt(val: Option<&Value>) -> Result<Option<bool>, ()> {
    match val {
        None => Ok(None),
        Some(v) => v.as_bool().map(Some).ok_or(()),
    }
}

fn parse_element_ref(val: &Value) -> Option<ScreenTabElementRef> {
    let obj = val.as_object()?;
    let backend_node_id = obj
        .get("backendNodeId")?
        .as_u64()
        .filter(|n| *n <= goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER)?;
    let frame_id = match obj.get("frameId") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(ScreenRelayShortText::new(s)?),
        Some(_) => return None,
    };
    Some(ScreenTabElementRef {
        frame_id,
        backend_node_id,
    })
}

fn parse_point(val: &Value) -> Option<ScreenTabPoint> {
    let obj = val.as_object()?;
    let x = parse_i32_coord(obj.get("x")?)?;
    let y = parse_i32_coord(obj.get("y")?)?;
    Some(ScreenTabPoint { x, y })
}

fn parse_target(args: &Value) -> Result<Option<ScreenTabTarget>, ()> {
    let has_ref = args.get("ref").is_some();
    let has_selector = args.get("selector").is_some();
    let has_point = args.get("point").is_some();
    let has_xy = args.get("x").is_some() || args.get("y").is_some();
    let target_kinds = usize::from(has_ref)
        + usize::from(has_selector)
        + usize::from(has_point)
        + usize::from(has_xy);
    if target_kinds > 1 {
        return Err(());
    }
    if let Some(v) = args.get("ref") {
        return parse_element_ref(v)
            .map(|element_ref| Some(ScreenTabTarget::Ref { element_ref }))
            .ok_or(());
    }
    if let Some(v) = args.get("selector") {
        return v
            .as_str()
            .and_then(ScreenRelaySelector::new)
            .map(|selector| Some(ScreenTabTarget::Selector { selector }))
            .ok_or(());
    }
    if let Some(v) = args.get("point") {
        return parse_point(v)
            .map(|point| Some(ScreenTabTarget::Point { point }))
            .ok_or(());
    }
    if has_xy {
        return parse_point(args)
            .map(|point| Some(ScreenTabTarget::Point { point }))
            .ok_or(());
    }
    Ok(None)
}

fn parse_drag_path(val: Option<&Value>) -> Result<Option<Vec<ScreenTabPoint>>, ()> {
    let Some(v) = val else {
        return Ok(None);
    };
    let arr = v.as_array().ok_or(())?;
    if !(2..=64).contains(&arr.len()) {
        return Err(());
    }
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        out.push(parse_point(item).ok_or(())?);
    }
    Ok(Some(out))
}

fn parse_drag_steps(val: Option<&Value>) -> Result<Option<u32>, ()> {
    match val {
        None => Ok(None),
        Some(v) => v
            .as_u64()
            .filter(|n| (1..=64).contains(n))
            .map(|n| Some(n as u32))
            .ok_or(()),
    }
}

fn parse_scroll_delta(args: &Value, primary: &str, alias: &str) -> Result<Option<i32>, ()> {
    let p = parse_i32_opt(args.get(primary))?;
    let a = parse_i32_opt(args.get(alias))?;
    match (p, a) {
        (Some(pv), Some(av)) if pv != av => Err(()),
        (Some(pv), _) | (None, Some(pv)) => Ok(Some(pv)),
        (None, None) => Ok(None),
    }
}

fn parse_drag_end(
    args: &Value,
    ref_key: &str,
    sel_key: &str,
    pt_key: &str,
    alt_pt_key: Option<&str>,
) -> Option<ScreenTabTarget> {
    if let Some(v) = args.get(ref_key) {
        return parse_element_ref(v).map(|element_ref| ScreenTabTarget::Ref { element_ref });
    }
    if let Some(v) = args.get(sel_key) {
        return v
            .as_str()
            .and_then(ScreenRelaySelector::new)
            .map(|selector| ScreenTabTarget::Selector { selector });
    }
    if let Some(v) = args.get(pt_key) {
        return parse_point(v).map(|point| ScreenTabTarget::Point { point });
    }
    if let Some(alt) = alt_pt_key
        && let Some(v) = args.get(alt)
    {
        return parse_point(v).map(|point| ScreenTabTarget::Point { point });
    }
    None
}

fn parse_modifiers(val: Option<&Value>) -> Result<Option<Vec<ScreenTabModifier>>, ()> {
    let Some(v) = val else {
        return Ok(None);
    };
    let arr = v.as_array().ok_or(())?;
    if arr.len() > 8 {
        return Err(());
    }
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let s = item.as_str().ok_or(())?;
        let modifier = match s {
            "Meta" | "meta" | "cmd" | "command" => ScreenTabModifier::Meta,
            "Control" | "control" | "ctrl" => ScreenTabModifier::Control,
            "Alt" | "alt" | "option" => ScreenTabModifier::Alt,
            "Shift" | "shift" => ScreenTabModifier::Shift,
            _ => return Err(()),
        };
        out.push(modifier);
    }
    Ok((!out.is_empty()).then_some(out))
}

enum ConditionParseError {
    Invalid,
    Unsupported(&'static str, &'static str),
}

fn parse_condition(args: &Value) -> Result<ScreenTabCondition, ConditionParseError> {
    let src = args
        .get("condition")
        .filter(|v| v.is_object())
        .unwrap_or(args);
    if src.get("download").is_some() {
        return Err(ConditionParseError::Unsupported(
            "Waiting on downloads is not supported on tabs yet; nothing was sent.",
            "Wait on text, url, load, value, or target instead.",
        ));
    }
    let text = match src.get("text") {
        None => None,
        Some(v) => Some(
            v.as_str()
                .and_then(ScreenRelayText::new)
                .ok_or(ConditionParseError::Invalid)?,
        ),
    };
    let url_includes = match src.get("urlIncludes") {
        None => None,
        Some(v) => Some(
            v.as_str()
                .and_then(ScreenRelayUrl::new)
                .ok_or(ConditionParseError::Invalid)?,
        ),
    };
    let url_glob = match src.get("urlGlob") {
        None => None,
        Some(v) => Some(
            v.as_str()
                .and_then(ScreenRelayUrl::new)
                .ok_or(ConditionParseError::Invalid)?,
        ),
    };
    let load_state = match src.get("loadState") {
        None => None,
        Some(v) => {
            let parsed = serde_json::from_value::<ScreenTabLoadState>(v.clone())
                .map_err(|_| ConditionParseError::Invalid)?;
            if !parsed.is_known() {
                return Err(ConditionParseError::Invalid);
            }
            Some(parsed)
        }
    };
    let value = match src.get("value") {
        None => None,
        Some(v) => Some(
            v.as_str()
                .and_then(ScreenRelayText::new)
                .ok_or(ConditionParseError::Invalid)?,
        ),
    };
    let target = match src.get("target") {
        Some(v) => match serde_json::from_value::<ScreenTabTarget>(v.clone()) {
            Ok(parsed) => Some(parsed),
            Err(_) => parse_target(v).map_err(|()| ConditionParseError::Invalid)?,
        },
        None => parse_target(src).map_err(|()| ConditionParseError::Invalid)?,
    };
    let enabled = parse_bool_opt(src.get("enabled")).map_err(|()| ConditionParseError::Invalid)?;
    let checked = parse_bool_opt(src.get("checked")).map_err(|()| ConditionParseError::Invalid)?;
    let selected =
        parse_bool_opt(src.get("selected")).map_err(|()| ConditionParseError::Invalid)?;
    let state = match src.get("state") {
        None => None,
        Some(v) => Some(
            v.as_str()
                .and_then(ScreenRelayShortText::new)
                .ok_or(ConditionParseError::Invalid)?,
        ),
    };
    Ok(ScreenTabCondition {
        text,
        url_includes,
        url_glob,
        load_state,
        value,
        target,
        enabled,
        checked,
        selected,
        state,
    })
}

fn png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 24 || bytes.get(..8)? != PNG_SIGNATURE || bytes.get(12..16)? != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes(bytes.get(16..20)?.try_into().ok()?);
    let height = u32::from_be_bytes(bytes.get(20..24)?.try_into().ok()?);
    Some((width, height))
}

fn jpeg_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.get(..2)? != [0xFF, 0xD8] {
        return None;
    }
    let be16 = |at: usize| -> Option<u32> {
        Some(u32::from(u16::from_be_bytes(
            bytes.get(at..at + 2)?.try_into().ok()?,
        )))
    };
    let mut at = 2usize;
    loop {
        if *bytes.get(at)? != 0xFF {
            return None;
        }
        let marker = *bytes.get(at + 1)?;
        if marker == 0xFF {
            at += 1;
            continue;
        }
        if matches!(marker, 0xD8 | 0x01 | 0xD0..=0xD7) {
            at += 2;
            continue;
        }
        let length = be16(at + 2)? as usize;
        if matches!(marker, 0xC0..=0xCF) && !matches!(marker, 0xC4 | 0xC8 | 0xCC) {
            let height = be16(at + 5)?;
            let width = be16(at + 7)?;
            return (width > 0 && height > 0).then_some((width, height));
        }
        if marker == 0xDA || length < 2 {
            return None;
        }
        at += 2 + length;
    }
}

fn store_screenshot_image(
    value: &Value,
    images: &Mutex<Vec<AppImage>>,
    image_bytes: usize,
    observation_id: String,
) -> Result<Value, Value> {
    let Some(encoded) = value.get("base64").and_then(Value::as_str) else {
        return Err(refused(
            "invalid_image",
            "The desktop returned a screenshot without image data.",
            "Take the screenshot again.",
        ));
    };
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(encoded) else {
        return Err(refused(
            "invalid_image",
            "The desktop returned a screenshot that could not be decoded.",
            "Take the screenshot again.",
        ));
    };
    let (mime_type, dims) = if bytes.starts_with(&PNG_SIGNATURE) {
        ("image/png", png_dimensions(&bytes))
    } else if bytes.starts_with(&[0xFF, 0xD8]) {
        ("image/jpeg", jpeg_dimensions(&bytes))
    } else {
        return Err(refused(
            "invalid_image",
            "The desktop returned a screenshot that is not a valid PNG or JPEG.",
            "Take the screenshot again.",
        ));
    };
    let pixel_width = value
        .get("pixelWidth")
        .and_then(Value::as_u64)
        .or_else(|| dims.map(|(w, _)| u64::from(w)))
        .or_else(|| value.get("width").and_then(Value::as_u64));
    let pixel_height = value
        .get("pixelHeight")
        .and_then(Value::as_u64)
        .or_else(|| dims.map(|(_, h)| u64::from(h)))
        .or_else(|| value.get("height").and_then(Value::as_u64));
    let width = value.get("width").and_then(Value::as_u64).or(pixel_width);
    let height = value.get("height").and_then(Value::as_u64).or(pixel_height);
    let scale = value
        .get("scale")
        .and_then(Value::as_f64)
        .filter(|s| s.is_finite() && *s > 0.0)
        .or_else(|| match (pixel_width, width) {
            (Some(pw), Some(cw)) if cw > 0 => Some(pw as f64 / cw as f64),
            _ => None,
        })
        .unwrap_or(1.0);

    let mut held = images.lock().unwrap();
    let total: usize = held.iter().map(|i| i.bytes.len()).sum();
    if total.saturating_add(bytes.len()) > image_bytes {
        return Err(refused(
            "image_too_large",
            "The screenshot exceeded the cell's image limit.",
            "Raise the cell's imageBytes limit or take fewer screenshots.",
        ));
    }
    let image_ref = crate::util::new_id("img");
    held.push(AppImage {
        image_ref: image_ref.clone(),
        mime_type,
        bytes,
    });
    let mut meta = json!({
        "imageRef": image_ref,
        "mimeType": mime_type,
        "observationId": observation_id,
        "regionId": crate::util::new_id("reg"),
        "scale": scale,
    });
    if let Some(w) = width {
        meta["width"] = json!(w);
    }
    if let Some(h) = height {
        meta["height"] = json!(h);
    }
    if let Some(pw) = pixel_width {
        meta["pixelWidth"] = json!(pw);
    }
    if let Some(ph) = pixel_height {
        meta["pixelHeight"] = json!(ph);
    }
    Ok(meta)
}

struct OkReply {
    tab_ref: Option<ScreenTabRef>,
    value: Value,
    truncated: bool,
}

async fn send_and_unwrap(
    port: &dyn TabPort,
    thread: &goat2_contracts::ThreadId,
    request: ScreenTabRequest,
    deadline: Instant,
    effecting: bool,
) -> Result<OkReply, (Value, bool)> {
    send_and_unwrap_with_upload_roots(port, thread, request, deadline, effecting, &[]).await
}

fn unwrap_tab_outcome(
    outcome: ScreenTabOutcome,
    effecting: bool,
) -> Result<OkReply, (Value, bool)> {
    match outcome {
        // A refusal whose receipt says the request was dispatched (or is unknown) contradicts
        // itself: never nothing-sent.
        ScreenTabOutcome::Refused {
            receipt: Some(receipt),
            ..
        } if !matches!(receipt.kind, ScreenTabReceiptKind::Refused) => Err(if effecting {
            (
                possibly_landed(
                    "unknown_outcome",
                    "The desktop's refusal carried a receipt that says the request was sent; it may have taken effect.",
                    "Observe the tab before retrying; never resend blindly.",
                ),
                true,
            )
        } else {
            (
                refused(
                    "no_answer",
                    "The desktop could not answer this read.",
                    "Read the tab again.",
                ),
                false,
            )
        }),
        ScreenTabOutcome::Refused { reason, .. } => {
            let reason = serde_json::to_value(&reason)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_else(|| "refused".into());
            let message =
                format!("The desktop refused the tab request ({reason}); nothing was sent.");
            Err((refused(&reason, &message, refusal_step(&reason)), false))
        }
        ScreenTabOutcome::Ok {
            tab_ref,
            value,
            truncated,
            ..
        } => Ok(OkReply {
            tab_ref,
            value: value.map(|v| v.as_value().clone()).unwrap_or(Value::Null),
            truncated,
        }),
        ScreenTabOutcome::Unknown { reason, .. } => {
            let reason_str = serde_json::to_value(&reason)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned));
            match reason_str.as_deref() {
                Some("evaluation_failed") => Err((
                    possibly_landed(
                        "evaluation_failed",
                        "The JavaScript expression threw an exception in the page; earlier statements may have taken effect.",
                        "Inspect the page with observe() or fix the expression before retrying.",
                    ),
                    true,
                )),
                Some("redaction_refused") => Err((
                    possibly_landed(
                        "redaction_refused",
                        "The tab action ran, but sensitive page content or secret coverage blocked returning its result; earlier statements may have taken effect.",
                        refusal_step("redaction_refused"),
                    ),
                    true,
                )),
                Some("redaction_history_lost") => Err((
                    possibly_landed(
                        "redaction_history_lost",
                        "The tab action ran, but the tab's redaction history was reset and its result was withheld; earlier statements may have taken effect.",
                        refusal_step("redaction_history_lost"),
                    ),
                    true,
                )),
                _ => Err(if effecting {
                    (
                        possibly_landed(
                            "unknown_outcome",
                            "The desktop cannot tell whether the tab request took effect.",
                            "Observe the tab before retrying; never resend blindly.",
                        ),
                        true,
                    )
                } else {
                    (
                        refused(
                            "no_answer",
                            "The desktop could not answer this read.",
                            "Read the tab again.",
                        ),
                        false,
                    )
                }),
            }
        }
        ScreenTabOutcome::Other(_) => Err(if effecting {
            (
                possibly_landed(
                    "unknown_outcome",
                    "The desktop cannot tell whether the tab request took effect.",
                    "Observe the tab before retrying; never resend blindly.",
                ),
                true,
            )
        } else {
            (
                refused(
                    "no_answer",
                    "The desktop could not answer this read.",
                    "Read the tab again.",
                ),
                false,
            )
        }),
    }
}

async fn send_list_tabs_bounded(
    port: &dyn TabPort,
    thread: &goat2_contracts::ThreadId,
    deadline: Instant,
) -> Result<OkReply, (Value, bool)> {
    for attempt in 0..LIST_TABS_MAX_ATTEMPTS {
        let now = Instant::now();
        if now >= deadline {
            return Err(if attempt == 0 {
                (
                    refused(
                        "not_sent",
                        "The tab request was not sent: the cell's deadline passed before sending; nothing was sent.",
                        "Run the step again if the cell has time left.",
                    ),
                    false,
                )
            } else {
                (
                    refused(
                        "no_answer",
                        "The desktop preview relay did not answer list_tabs within the bounded response timeout.",
                        "Check that the GOAT desktop app is responsive, then retry listTabs().",
                    ),
                    false,
                )
            });
        }
        let attempt_deadline = deadline.min(now + LIST_TABS_ATTEMPT_TIMEOUT);
        let send_result = match tokio::time::timeout_at(
            attempt_deadline + RELAY_TIMEOUT_GRACE,
            port.send_with_upload_roots(
                thread,
                ScreenTabRequest::ListTabs {},
                attempt_deadline,
                &[],
            ),
        )
        .await
        {
            Ok(res) => res,
            Err(_) => TabSend::NoAnswer,
        };
        match send_result {
            TabSend::Unavailable => return Err((unavailable(), false)),
            TabSend::Answered(outcome) => return unwrap_tab_outcome(outcome, false),
            TabSend::NotSent => {
                let can_retry = attempt + 1 < LIST_TABS_MAX_ATTEMPTS
                    && deadline.saturating_duration_since(Instant::now())
                        >= LIST_TABS_RETRY_MIN_REMAINING;
                if can_retry {
                    continue;
                }
                return Err(if attempt == 0 {
                    (
                        refused(
                            "not_sent",
                            "The tab request was not sent: the cell's deadline passed or the desktop reattached first; nothing was sent.",
                            "Run the step again if the cell has time left.",
                        ),
                        false,
                    )
                } else {
                    (
                        refused(
                            "no_answer",
                            "The desktop preview relay stopped answering list_tabs within the bounded response timeout.",
                            "Check that the GOAT desktop app is responsive, then retry listTabs().",
                        ),
                        false,
                    )
                });
            }
            TabSend::NoAnswer => {
                let can_retry = attempt + 1 < LIST_TABS_MAX_ATTEMPTS
                    && deadline.saturating_duration_since(Instant::now())
                        >= LIST_TABS_RETRY_MIN_REMAINING;
                if can_retry {
                    continue;
                }
                return Err((
                    refused(
                        "no_answer",
                        "The desktop preview relay did not answer list_tabs within the bounded response timeout.",
                        "Check that the GOAT desktop app is responsive, then retry listTabs().",
                    ),
                    false,
                ));
            }
        }
    }
    Err((
        refused(
            "no_answer",
            "The desktop preview relay did not answer list_tabs within the bounded response timeout.",
            "Check that the GOAT desktop app is responsive, then retry listTabs().",
        ),
        false,
    ))
}

async fn send_and_unwrap_with_upload_roots(
    port: &dyn TabPort,
    thread: &goat2_contracts::ThreadId,
    request: ScreenTabRequest,
    deadline: Instant,
    effecting: bool,
    upload_roots: &[std::path::PathBuf],
) -> Result<OkReply, (Value, bool)> {
    if matches!(request, ScreenTabRequest::ListTabs {}) {
        return send_list_tabs_bounded(port, thread, deadline).await;
    }
    let send_result = match tokio::time::timeout_at(
        deadline + RELAY_TIMEOUT_GRACE,
        port.send_with_upload_roots(thread, request, deadline, upload_roots),
    )
    .await
    {
        Ok(res) => res,
        Err(_) => TabSend::NoAnswer,
    };
    let outcome = match send_result {
        TabSend::Unavailable => return Err((unavailable(), false)),
        TabSend::NotSent => {
            return Err((
                refused(
                    "not_sent",
                    "The tab request was not sent: the cell's deadline passed or the desktop reattached first; nothing was sent.",
                    "Run the step again if the cell has time left.",
                ),
                false,
            ));
        }
        TabSend::NoAnswer => {
            return Err(if effecting {
                (
                    possibly_landed(
                        "unknown_outcome",
                        "The desktop did not answer; the tab request may have taken effect.",
                        "Observe the tab before retrying; never resend blindly.",
                    ),
                    true,
                )
            } else {
                (
                    refused(
                        "no_answer",
                        "The desktop did not answer this read.",
                        "Read the tab again.",
                    ),
                    false,
                )
            });
        }
        TabSend::Answered(outcome) => outcome,
    };
    unwrap_tab_outcome(outcome, effecting)
}

fn safe_observe_total_chars(return_bytes: usize) -> u32 {
    // Divide by 3 to budget for 3-byte UTF-8 (CJK), JSON escaping, and element ref overhead,
    // capped at MAX_OBSERVE_TOTAL_CHARS so even large return budgets stay bounded.
    let proportional = u32::try_from(return_bytes / 3).unwrap_or(u32::MAX);
    proportional.clamp(1, MAX_OBSERVE_TOTAL_CHARS)
}

fn safe_read_page_max_chars(return_bytes: usize) -> u32 {
    // Reserve envelope headroom and divide by 4 to account for 3-byte CJK, 4-byte emoji,
    // and JSON escape expansion before host-side UTF-8 truncation acts as backstop.
    let proportional = u32::try_from(return_bytes.saturating_sub(512) / 4).unwrap_or(u32::MAX);
    proportional.clamp(1, MAX_OBSERVE_TOTAL_CHARS)
}

fn truncate_read_page_to_fit(value: &mut Value, max_bytes: usize) {
    if json_byte_len(value) <= max_bytes {
        return;
    }
    let Some(obj) = value.as_object_mut() else {
        return;
    };
    obj.insert("truncated".to_owned(), Value::Bool(true));
    let Some(text_value) = obj.get("text").and_then(Value::as_str).map(str::to_owned) else {
        return;
    };
    obj.insert("text".to_owned(), Value::String(String::new()));
    let empty_bytes = json_byte_len(value);
    if empty_bytes >= max_bytes {
        return;
    }
    // Replacement budget includes the 2 JSON quotes around `""` already counted in `empty_bytes`.
    let text_json_budget = (max_bytes - empty_bytes) + 2;
    let truncated =
        truncate_str_to_json_bytes(&text_value, text_json_budget, OBSERVATION_TRUNCATION_MARKER)
            .unwrap_or(text_value);
    if let Some(obj) = value.as_object_mut() {
        obj.insert("text".to_owned(), Value::String(truncated));
    }
}

fn safe_observe_elements(return_bytes: usize) -> u32 {
    let proportional = u32::try_from(return_bytes / BYTES_PER_OBSERVE_ELEMENT).unwrap_or(u32::MAX);
    proportional.clamp(1, MAX_OBSERVE_ELEMENTS)
}

fn parse_observe_limits(args: &Value, return_bytes: usize) -> Result<ScreenTabObserveLimits, ()> {
    let (req_elements, req_total_chars) = match args.get("limits") {
        None | Some(Value::Null) => (
            parse_u32_opt(args.get("elements"))?,
            parse_u32_opt(args.get("totalChars"))?,
        ),
        Some(Value::Object(obj)) => (
            parse_u32_opt(obj.get("elements"))?,
            parse_u32_opt(obj.get("totalChars"))?,
        ),
        Some(_) => return Err(()),
    };
    let max_total_chars = safe_observe_total_chars(return_bytes);
    let max_elements = safe_observe_elements(return_bytes);
    Ok(ScreenTabObserveLimits {
        elements: Some(req_elements.map_or(max_elements, |n| n.min(max_elements))),
        total_chars: Some(req_total_chars.map_or(max_total_chars, |n| n.min(max_total_chars))),
    })
}

fn json_byte_len(value: &Value) -> usize {
    serde_json::to_vec(value).map_or(usize::MAX, |b| b.len())
}

/// Exact serialized byte length of a single character inside a JSON string as emitted by `serde_json`.
fn json_char_bytes(ch: char) -> usize {
    match ch {
        '"' | '\\' | '\x08' | '\x0c' | '\n' | '\r' | '\t' => 2,
        c if (c as u32) < 0x20 => 6,
        c => c.len_utf8(),
    }
}

/// Exact serialized byte length of `s` as a JSON string literal (including surrounding quotes).
fn json_str_bytes(s: &str) -> usize {
    2 + s.chars().map(json_char_bytes).sum::<usize>()
}

/// Truncates `s` on a valid UTF-8 char boundary so its JSON-encoded representation (including
/// surrounding quotes) is at most `max_json_bytes`. Appends `marker` when room allows.
/// Returns `None` if `s` already fits within `max_json_bytes`.
fn truncate_str_to_json_bytes(s: &str, max_json_bytes: usize, marker: &str) -> Option<String> {
    if json_str_bytes(s) <= max_json_bytes {
        return None;
    }
    let content_budget = max_json_bytes.saturating_sub(2);
    let marker_bytes: usize = marker.chars().map(json_char_bytes).sum();
    let (prefix_budget, append_marker) = if content_budget >= marker_bytes {
        (content_budget - marker_bytes, true)
    } else {
        (content_budget, false)
    };
    let mut used = 0usize;
    let mut cut_at = 0usize;
    for (idx, ch) in s.char_indices() {
        let need = json_char_bytes(ch);
        if used + need > prefix_budget {
            break;
        }
        used += need;
        cut_at = idx + ch.len_utf8();
    }
    let mut out = String::with_capacity(cut_at + if append_marker { marker.len() } else { 0 });
    out.push_str(&s[..cut_at]);
    if append_marker {
        out.push_str(marker);
    }
    Some(out)
}

fn shrink_string_value(slot: &mut Value, max_json_bytes: usize) {
    if let Some(s) = slot.as_str()
        && let Some(short) =
            truncate_str_to_json_bytes(s, max_json_bytes, OBSERVATION_TRUNCATION_MARKER)
    {
        *slot = Value::String(short);
    }
}

fn shrink_envelope_strings(obs: &mut Value, max_bytes: usize) {
    let env_size = json_byte_len(obs);
    if env_size > max_bytes / 2 {
        let dialog_cap = (max_bytes / 8).max(64);
        let title_cap = (max_bytes / 8).max(64);
        let url_cap = (max_bytes / 4).max(128);
        if let Some(dialog) = obs.get_mut("dialog").and_then(Value::as_object_mut)
            && let Some(msg) = dialog.get_mut("message")
        {
            shrink_string_value(msg, dialog_cap);
        }
        if let Some(title) = obs.get_mut("title") {
            shrink_string_value(title, title_cap);
        }
        if let Some(url) = obs.get_mut("url") {
            shrink_string_value(url, url_cap);
        }
    }
    if json_byte_len(obs) <= max_bytes {
        return;
    }
    for path in ["dialog_message", "title", "url"] {
        let cur_total = json_byte_len(obs);
        if cur_total <= max_bytes {
            break;
        }
        let excess = cur_total - max_bytes;
        let slot = match path {
            "dialog_message" => obs
                .get_mut("dialog")
                .and_then(Value::as_object_mut)
                .and_then(|d| d.get_mut("message")),
            "title" => obs.get_mut("title"),
            "url" => obs.get_mut("url"),
            _ => None,
        };
        if let Some(slot) = slot
            && let Some(s) = slot.as_str()
        {
            let target = json_str_bytes(s).saturating_sub(excess).max(2);
            shrink_string_value(slot, target);
        }
    }
}

fn try_record_dropped_elements(obs: &mut Value, dropped: usize, max_bytes: usize) {
    if dropped == 0 {
        return;
    }
    let Some(omitted) = obs.get("omitted").cloned() else {
        return;
    };
    let Some(mut entries) = omitted.as_array().cloned() else {
        return;
    };
    let added = dropped as u64;
    if let Some(cap_entry) = entries
        .iter_mut()
        .find(|e| e.get("kind").and_then(Value::as_str) == Some("cap"))
    {
        let prev = cap_entry.get("count").and_then(Value::as_u64).unwrap_or(0);
        cap_entry["count"] = json!(prev.saturating_add(added));
    } else {
        entries.push(json!({"kind": "cap", "count": added}));
    }
    obs["omitted"] = Value::Array(entries);
    if json_byte_len(obs) > max_bytes {
        obs["omitted"] = omitted;
    }
}

/// Shrinks an observation JSON payload in place so its serialized size fits strictly within
/// `max_bytes`, slicing any trimmed strings on valid UTF-8 char boundaries and setting
/// `truncated = true`. Returns `false` only if even the minimal envelope cannot fit.
fn truncate_observation_to_fit(obs: &mut Value, lines: &[String], max_bytes: usize) -> bool {
    if json_byte_len(obs) <= max_bytes {
        return true;
    }
    obs["truncated"] = json!(true);
    obs["complete"] = json!(false);

    let mut elements = obs
        .get_mut("elements")
        .and_then(Value::as_array_mut)
        .map(std::mem::take)
        .unwrap_or_default();
    obs["indexedText"] = Value::String(String::new());

    shrink_envelope_strings(obs, max_bytes);
    if json_byte_len(obs) > max_bytes {
        return false;
    }

    // Compact duplicated `elements[i].name` and `elements[i].text` strings first; `indexedText` still carries the text.
    for entry in &mut elements {
        for field in ["name", "text"] {
            if let Some(val) = entry.get(field).and_then(Value::as_str)
                && let Some(short) = truncate_str_to_json_bytes(
                    val,
                    TRUNCATED_ELEMENT_NAME_MAX_JSON_BYTES,
                    OBSERVATION_TRUNCATION_MARKER,
                )
            {
                entry[field] = Value::String(short);
            }
        }
    }

    let count = elements.len().min(lines.len());
    let dropped_tail = elements.len().saturating_sub(count);
    elements.truncate(count);
    let lines = &lines[..count];

    obs["elements"] = Value::Array(elements.clone());
    obs["indexedText"] = Value::String(lines.join("\n"));
    if json_byte_len(obs) <= max_bytes {
        try_record_dropped_elements(obs, dropped_tail, max_bytes);
        return true;
    }

    // Binary search for the largest whole prefix `k` of (elements, lines) that fits within max_bytes.
    let mut lo = 0usize;
    let mut hi = count;
    while lo < hi {
        let mid = lo + (hi - lo).div_ceil(2);
        obs["elements"] = Value::Array(elements[..mid].to_vec());
        obs["indexedText"] = Value::String(lines[..mid].join("\n"));
        if json_byte_len(obs) <= max_bytes {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    let k = lo;
    let prev_text = lines[..k].join("\n");

    // If the next element's text pushed us over (for example, a large article or CJK text block),
    // try keeping that element and truncating `indexedText` on a UTF-8 char boundary.
    if k < count {
        obs["elements"] = Value::Array(elements[..=k].to_vec());
        obs["indexedText"] = Value::String(String::new());
        let base_with_next = json_byte_len(obs);
        if base_with_next <= max_bytes {
            let avail_text_bytes = (max_bytes - base_with_next) + 2;
            let marker_bytes: usize = OBSERVATION_TRUNCATION_MARKER
                .chars()
                .map(json_char_bytes)
                .sum();
            let min_useful = if k == 0 {
                2
            } else {
                json_str_bytes(&prev_text) + 2 + marker_bytes + 16
            };
            if avail_text_bytes >= min_useful {
                let candidate = lines[..=k].join("\n");
                let fitted = truncate_str_to_json_bytes(
                    &candidate,
                    avail_text_bytes,
                    OBSERVATION_TRUNCATION_MARKER,
                )
                .unwrap_or(candidate);
                obs["indexedText"] = Value::String(fitted);
                if json_byte_len(obs) <= max_bytes {
                    try_record_dropped_elements(obs, dropped_tail + (count - (k + 1)), max_bytes);
                    return true;
                }
            }
        }
    }

    // Otherwise keep the `k` whole elements and append a truncation marker when room permits.
    obs["elements"] = Value::Array(elements[..k].to_vec());
    obs["indexedText"] = Value::String(String::new());
    let base_k = json_byte_len(obs);
    if base_k > max_bytes {
        return false;
    }
    let avail_text_bytes = (max_bytes - base_k) + 2;
    let with_marker = if prev_text.is_empty() {
        OBSERVATION_TRUNCATION_MARKER.to_owned()
    } else {
        format!("{prev_text}\n{OBSERVATION_TRUNCATION_MARKER}")
    };
    let final_text = if json_str_bytes(&with_marker) <= avail_text_bytes {
        with_marker
    } else if json_str_bytes(&prev_text) <= avail_text_bytes {
        prev_text
    } else {
        truncate_str_to_json_bytes(&prev_text, avail_text_bytes, OBSERVATION_TRUNCATION_MARKER)
            .unwrap_or(prev_text)
    };
    obs["indexedText"] = Value::String(final_text);
    if json_byte_len(obs) > max_bytes {
        return false;
    }
    try_record_dropped_elements(obs, dropped_tail + (count - k), max_bytes);
    true
}

struct ObserveMeta {
    interactive_only: bool,
    full_page: bool,
    scope: Option<String>,
    want_diff: bool,
    base_observation_id: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
enum EvalTok {
    Ident(String),
    Str(String),
    Dot,
    OptDot,
    LBracket,
    RBracket,
    LParen,
    RParen,
    LBrace,
    RBrace,
    Eq,
    Plus,
    Other,
}

fn decode_js_escapes(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            match bytes[i + 1] {
                b'x' if i + 3 < bytes.len() => {
                    if let Ok(hex) = std::str::from_utf8(&bytes[i + 2..i + 4])
                        && let Ok(val) = u8::from_str_radix(hex, 16)
                    {
                        out.push(char::from(val));
                        i += 4;
                        continue;
                    }
                }
                b'u' if i + 2 < bytes.len() && bytes[i + 2] == b'{' => {
                    if let Some(rel_end) = bytes[i + 3..].iter().position(|&b| b == b'}') {
                        let hex_slice = &bytes[i + 3..i + 3 + rel_end];
                        if (1..=6).contains(&hex_slice.len())
                            && let Ok(hex) = std::str::from_utf8(hex_slice)
                            && let Ok(cp) = u32::from_str_radix(hex, 16)
                            && let Some(ch) = char::from_u32(cp)
                        {
                            out.push(ch);
                            i += 4 + rel_end;
                            continue;
                        }
                    }
                }
                b'u' if i + 5 < bytes.len() => {
                    if let Ok(hex) = std::str::from_utf8(&bytes[i + 2..i + 6])
                        && let Ok(val) = u32::from_str_radix(hex, 16)
                        && let Some(ch) = char::from_u32(val)
                    {
                        out.push(ch);
                        i += 6;
                        continue;
                    }
                }
                _ => {}
            }
        }
        let ch = raw[i..].chars().next().unwrap_or('\0');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn tokenize_js_for_cookie_guard(expression: &str) -> Vec<EvalTok> {
    let chars: Vec<char> = expression.chars().collect();
    let len = chars.len();
    let mut raw_tokens: Vec<EvalTok> = Vec::new();
    let mut template_brace_stack: Vec<usize> = Vec::new();
    let mut brace_depth: usize = 0;
    let mut i = 0;

    let scan_template_chunk = |i: &mut usize,
                               is_head: bool,
                               raw_tokens: &mut Vec<EvalTok>,
                               template_brace_stack: &mut Vec<usize>,
                               brace_depth: &mut usize| {
        let mut buf = String::new();
        while *i < len {
            let c = chars[*i];
            if c == '\\' && *i + 1 < len {
                buf.push(c);
                buf.push(chars[*i + 1]);
                *i += 2;
                continue;
            }
            if c == '$' && *i + 1 < len && chars[*i + 1] == '{' {
                raw_tokens.push(EvalTok::Other);
                template_brace_stack.push(*brace_depth);
                *brace_depth += 1;
                *i += 2;
                return;
            }
            *i += 1;
            if c == '`' {
                if is_head {
                    raw_tokens.push(EvalTok::Str(decode_js_escapes(&buf)));
                } else {
                    raw_tokens.push(EvalTok::Other);
                }
                return;
            }
            buf.push(c);
        }
        raw_tokens.push(EvalTok::Other);
    };

    while i < len {
        let ch = chars[i];
        if ch.is_whitespace() {
            i += 1;
            continue;
        }
        if ch == '/' && i + 1 < len && chars[i + 1] == '/' {
            i += 2;
            while i < len && chars[i] != '\n' && chars[i] != '\r' {
                i += 1;
            }
            continue;
        }
        if ch == '/' && i + 1 < len && chars[i + 1] == '*' {
            i += 2;
            while i + 1 < len && !(chars[i] == '*' && chars[i + 1] == '/') {
                i += 1;
            }
            i = (i + 2).min(len);
            continue;
        }
        if ch == '\'' || ch == '"' {
            let quote = ch;
            i += 1;
            let mut buf = String::new();
            while i < len {
                let c = chars[i];
                if c == '\\' && i + 1 < len {
                    buf.push(c);
                    buf.push(chars[i + 1]);
                    i += 2;
                    continue;
                }
                i += 1;
                if c == quote {
                    break;
                }
                buf.push(c);
            }
            raw_tokens.push(EvalTok::Str(decode_js_escapes(&buf)));
            continue;
        }
        if ch == '`' {
            i += 1;
            scan_template_chunk(
                &mut i,
                true,
                &mut raw_tokens,
                &mut template_brace_stack,
                &mut brace_depth,
            );
            continue;
        }
        if ch == '{' {
            brace_depth += 1;
            raw_tokens.push(EvalTok::LBrace);
            i += 1;
            continue;
        }
        if ch == '}' {
            if brace_depth > 0 && template_brace_stack.last() == Some(&(brace_depth - 1)) {
                template_brace_stack.pop();
                brace_depth -= 1;
                i += 1;
                scan_template_chunk(
                    &mut i,
                    false,
                    &mut raw_tokens,
                    &mut template_brace_stack,
                    &mut brace_depth,
                );
                continue;
            }
            brace_depth = brace_depth.saturating_sub(1);
            raw_tokens.push(EvalTok::RBrace);
            i += 1;
            continue;
        }
        if ch.is_ascii_alphabetic() || ch == '_' || ch == '$' || ch == '\\' {
            let mut buf = String::new();
            while i < len {
                let c = chars[i];
                if c == '\\' && i + 1 < len && (chars[i + 1] == 'u' || chars[i + 1] == 'x') {
                    buf.push(c);
                    buf.push(chars[i + 1]);
                    i += 2;
                    if i < len && chars[i] == '{' {
                        while i < len && chars[i] != '}' {
                            buf.push(chars[i]);
                            i += 1;
                        }
                        if i < len {
                            buf.push('}');
                            i += 1;
                        }
                    }
                    continue;
                }
                if c.is_ascii_alphanumeric() || c == '_' || c == '$' {
                    buf.push(c);
                    i += 1;
                } else {
                    break;
                }
            }
            if !buf.is_empty() {
                raw_tokens.push(EvalTok::Ident(decode_js_escapes(&buf)));
            } else {
                i += 1;
                raw_tokens.push(EvalTok::Other);
            }
            continue;
        }
        if ch == '?' && i + 1 < len && chars[i + 1] == '.' {
            raw_tokens.push(EvalTok::OptDot);
            i += 2;
            continue;
        }
        let tok = match ch {
            '.' => EvalTok::Dot,
            '[' => EvalTok::LBracket,
            ']' => EvalTok::RBracket,
            '(' => EvalTok::LParen,
            ')' => EvalTok::RParen,
            '{' => EvalTok::LBrace,
            '}' => EvalTok::RBrace,
            '=' => EvalTok::Eq,
            '+' => EvalTok::Plus,
            _ => EvalTok::Other,
        };
        raw_tokens.push(tok);
        i += 1;
    }

    // Collapse adjacent string concatenations (`'coo' + 'kie'` -> `'cookie'`).
    let mut tokens: Vec<EvalTok> = Vec::with_capacity(raw_tokens.len());
    let mut idx = 0;
    while idx < raw_tokens.len() {
        if let EvalTok::Str(first) = &raw_tokens[idx] {
            let mut combined = first.clone();
            idx += 1;
            while idx + 1 < raw_tokens.len() && raw_tokens[idx] == EvalTok::Plus {
                if let EvalTok::Str(next) = &raw_tokens[idx + 1] {
                    combined.push_str(next);
                    idx += 2;
                } else {
                    break;
                }
            }
            tokens.push(EvalTok::Str(combined));
        } else {
            tokens.push(std::mem::replace(&mut raw_tokens[idx], EvalTok::Other));
            idx += 1;
        }
    }
    tokens
}

fn is_dot(tok: Option<&EvalTok>) -> bool {
    matches!(tok, Some(EvalTok::Dot | EvalTok::OptDot))
}

fn skip_opt_dot(tokens: &[EvalTok], pos: usize) -> usize {
    if matches!(tokens.get(pos), Some(EvalTok::OptDot)) {
        pos + 1
    } else {
        pos
    }
}

fn find_matching_paren_end(tokens: &[EvalTok], open_paren: usize) -> Option<usize> {
    if tokens.get(open_paren) != Some(&EvalTok::LParen) {
        return None;
    }
    let mut depth = 0usize;
    for (offset, tok) in tokens[open_paren..].iter().enumerate() {
        match tok {
            EvalTok::LParen => depth += 1,
            EvalTok::RParen => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(open_paren + offset + 1);
                }
            }
            _ => {}
        }
    }
    None
}

fn paren_args_contain_str(tokens: &[EvalTok], open_paren: usize, target: &str) -> bool {
    let Some(end) = find_matching_paren_end(tokens, open_paren) else {
        return false;
    };
    tokens[open_paren + 1..end - 1]
        .iter()
        .any(|tok| matches!(tok, EvalTok::Str(s) if s == target))
}

fn paren_args_contain_doc_ident(tokens: &[EvalTok], open_paren: usize) -> bool {
    let Some(end) = find_matching_paren_end(tokens, open_paren) else {
        return false;
    };
    tokens[open_paren + 1..end - 1].iter().any(|tok| {
        matches!(
            tok,
            EvalTok::Ident(id) if matches!(id.as_str(), "document" | "Document" | "HTMLDocument")
        )
    })
}

fn matches_cookie_member_access(tokens: &[EvalTok], pos: usize) -> bool {
    if is_dot(tokens.get(pos))
        && matches!(tokens.get(pos + 1), Some(EvalTok::Ident(id)) if id == "cookie")
    {
        return true;
    }
    let p = skip_opt_dot(tokens, pos);
    tokens.get(p) == Some(&EvalTok::LBracket)
        && matches!(tokens.get(p + 1), Some(EvalTok::Str(s)) if s == "cookie")
        && tokens.get(p + 2) == Some(&EvalTok::RBracket)
}

fn match_method_after(tokens: &[EvalTok], pos: usize, names: &[&str]) -> Option<usize> {
    if is_dot(tokens.get(pos))
        && matches!(tokens.get(pos + 1), Some(EvalTok::Ident(m)) if names.contains(&m.as_str()))
    {
        return Some(pos + 2);
    }
    let p = skip_opt_dot(tokens, pos);
    if tokens.get(p) == Some(&EvalTok::LBracket)
        && matches!(tokens.get(p + 1), Some(EvalTok::Str(m)) if names.contains(&m.as_str()))
        && tokens.get(p + 2) == Some(&EvalTok::RBracket)
    {
        return Some(p + 3);
    }
    None
}

fn is_document_like_rhs(tokens: &[EvalTok], rhs: usize) -> bool {
    if matches!(tokens.get(rhs), Some(EvalTok::Ident(t)) if t == "document") {
        return true;
    }
    if matches!(
        tokens.get(rhs),
        Some(EvalTok::Ident(g))
            if matches!(g.as_str(), "window" | "self" | "globalThis" | "top" | "parent")
    ) && is_dot(tokens.get(rhs + 1))
        && matches!(tokens.get(rhs + 2), Some(EvalTok::Ident(t)) if t == "document")
    {
        return true;
    }
    if matches!(
        tokens.get(rhs),
        Some(EvalTok::Ident(t)) if t == "Document" || t == "HTMLDocument"
    ) && is_dot(tokens.get(rhs + 1))
        && matches!(tokens.get(rhs + 2), Some(EvalTok::Ident(p)) if p == "prototype")
    {
        return true;
    }
    if matches!(tokens.get(rhs), Some(EvalTok::Ident(t)) if t == "Object" || t == "Reflect")
        && let Some(proto_paren) = match_method_after(tokens, rhs + 1, &["getPrototypeOf"])
        && paren_args_contain_doc_ident(tokens, proto_paren)
    {
        return true;
    }
    false
}

fn is_blocked_cookie_evaluate_expression(expression: &str) -> bool {
    let tokens = tokenize_js_for_cookie_guard(expression);
    for i in 0..tokens.len() {
        match &tokens[i] {
            EvalTok::Ident(id) if id == "cookieStore" => return true,
            EvalTok::Ident(id)
                if matches!(
                    id.as_str(),
                    "window" | "self" | "globalThis" | "top" | "parent"
                ) =>
            {
                let p = skip_opt_dot(&tokens, i + 1);
                if tokens.get(p) == Some(&EvalTok::LBracket)
                    && matches!(tokens.get(p + 1), Some(EvalTok::Str(s)) if s == "cookieStore")
                    && tokens.get(p + 2) == Some(&EvalTok::RBracket)
                {
                    return true;
                }
            }
            EvalTok::Ident(id) if id == "document" => {
                if matches_cookie_member_access(&tokens, i + 1) {
                    return true;
                }
                if is_dot(tokens.get(i + 1))
                    && matches!(tokens.get(i + 2), Some(EvalTok::Ident(p)) if p == "__proto__")
                    && matches_cookie_member_access(&tokens, i + 3)
                {
                    return true;
                }
            }
            EvalTok::Ident(id)
                if (id == "Document" || id == "HTMLDocument")
                    && is_dot(tokens.get(i + 1))
                    && matches!(tokens.get(i + 2), Some(EvalTok::Ident(p)) if p == "prototype")
                    && matches_cookie_member_access(&tokens, i + 3) =>
            {
                return true;
            }
            EvalTok::LBracket
                if matches!(tokens.get(i + 1), Some(EvalTok::Str(s)) if s == "document")
                    && tokens.get(i + 2) == Some(&EvalTok::RBracket)
                    && matches_cookie_member_access(&tokens, i + 3) =>
            {
                return true;
            }
            EvalTok::Ident(id) if id == "Reflect" => {
                if let Some(proto_paren) = match_method_after(&tokens, i + 1, &["getPrototypeOf"])
                    && paren_args_contain_doc_ident(&tokens, proto_paren)
                    && let Some(after_paren) = find_matching_paren_end(&tokens, proto_paren)
                    && matches_cookie_member_access(&tokens, after_paren)
                {
                    return true;
                }
                if let Some(open_paren) =
                    match_method_after(&tokens, i + 1, &["get", "set", "getOwnPropertyDescriptor"])
                    && paren_args_contain_str(&tokens, open_paren, "cookie")
                {
                    return true;
                }
            }
            EvalTok::Ident(id) if id == "Object" => {
                if let Some(proto_paren) = match_method_after(&tokens, i + 1, &["getPrototypeOf"])
                    && paren_args_contain_doc_ident(&tokens, proto_paren)
                    && let Some(after_paren) = find_matching_paren_end(&tokens, proto_paren)
                    && matches_cookie_member_access(&tokens, after_paren)
                {
                    return true;
                }
                if let Some(open_paren) =
                    match_method_after(&tokens, i + 1, &["getOwnPropertyDescriptor"])
                    && paren_args_contain_str(&tokens, open_paren, "cookie")
                {
                    return true;
                }
                if let Some(open_paren) =
                    match_method_after(&tokens, i + 1, &["getOwnPropertyDescriptors"])
                    && paren_args_contain_doc_ident(&tokens, open_paren)
                {
                    return true;
                }
            }
            EvalTok::Ident(id)
                if (id == "__lookupGetter__" || id == "__lookupSetter__")
                    && paren_args_contain_str(&tokens, i + 1, "cookie") =>
            {
                return true;
            }
            EvalTok::LBrace => {
                let mut depth = 1usize;
                let mut saw_cookie = false;
                let mut j = i + 1;
                while j < tokens.len() && depth > 0 {
                    match &tokens[j] {
                        EvalTok::LBrace => depth += 1,
                        EvalTok::RBrace => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        EvalTok::Ident(id) if id == "cookie" => saw_cookie = true,
                        EvalTok::Str(s) if s == "cookie" => saw_cookie = true,
                        _ => {}
                    }
                    j += 1;
                }
                if saw_cookie
                    && tokens.get(j) == Some(&EvalTok::RBrace)
                    && tokens.get(j + 1) == Some(&EvalTok::Eq)
                    && is_document_like_rhs(&tokens, j + 2)
                {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

fn render_element_body(element: &Value) -> String {
    let role = element["role"].as_str().unwrap_or("generic");
    if let Some(reason) = element["omitted"].as_str() {
        return format!("{role} (omitted: {reason})");
    }
    let mut body = role.to_owned();
    if element
        .get("field")
        .and_then(|field| field.get("kind"))
        .and_then(Value::as_str)
        == Some("file")
    {
        body.push_str(" (type=file)");
    }
    if let Some(name) = element["name"].as_str() {
        body.push_str(&format!(" {name:?}"));
    }
    if let Some(text) = element["text"].as_str() {
        body.push(' ');
        body.push_str(text);
    }
    if let Some(href) = element["href"].as_str() {
        body.push_str(&format!(" -> {href}"));
    }
    if let Some(states) = element["states"].as_array().filter(|s| !s.is_empty()) {
        let states: Vec<&str> = states.iter().filter_map(Value::as_str).collect();
        body.push_str(&format!(" [{}]", states.join(", ")));
    }
    body
}

fn build_observation(
    value: &Value,
    target_ref: &Value,
    generation: u64,
    cut: bool,
    meta: &ObserveMeta,
    previous: Option<&StoredTabObservation>,
) -> (Value, Vec<String>, StoredTabObservation) {
    let observation_id = crate::util::new_id("obs");
    let target_id = target_ref.get("id").cloned().unwrap_or(Value::Null);
    let raw_elements = value["elements"].as_array();
    let current_surface_gen = value.get("surfaceGeneration").and_then(Value::as_u64);
    let current_url = value.get("url").and_then(Value::as_str).map(str::to_owned);
    let current_frame_list = value.get("frames").cloned();

    let mut current_frames = BTreeSet::new();
    let mut current_keys_seen = BTreeSet::new();
    let mut has_valid_unique_keys = true;
    for el in raw_elements.into_iter().flatten() {
        let frame_id = el.get("frameId").and_then(Value::as_str).map(str::to_owned);
        current_frames.insert(frame_id.clone());
        match el.get("backendNodeId").and_then(Value::as_u64) {
            Some(node_id) => {
                if !current_keys_seen.insert((frame_id, node_id)) {
                    has_valid_unique_keys = false;
                }
            }
            None => has_valid_unique_keys = false,
        }
    }

    let mut reset_reason: Option<&'static str> = None;
    let diff_base = if meta.want_diff || meta.base_observation_id.is_some() {
        match previous {
            None => {
                reset_reason = Some("no_base_observation");
                None
            }
            Some(prev) => {
                if meta
                    .base_observation_id
                    .as_deref()
                    .is_some_and(|b| b != prev.observation_id)
                {
                    reset_reason = Some("base_observation_mismatch");
                    None
                } else if prev.truncated {
                    reset_reason = Some("base_truncated");
                    None
                } else if prev.surface_generation != current_surface_gen
                    || current_surface_gen.is_none()
                {
                    reset_reason = Some("surface_generation_changed");
                    None
                } else if prev.url != current_url {
                    reset_reason = Some("url_changed");
                    None
                } else if (prev.interactive_only, prev.full_page, prev.scope.as_deref())
                    != (meta.interactive_only, meta.full_page, meta.scope.as_deref())
                {
                    reset_reason = Some("filter_changed");
                    None
                } else if prev.frames != current_frames || prev.frame_list != current_frame_list {
                    reset_reason = Some("frame_changed");
                    None
                } else if !has_valid_unique_keys {
                    reset_reason = Some("unkeyed_elements");
                    None
                } else {
                    Some(prev)
                }
            }
        }
    } else {
        None
    };

    let mut lines = Vec::new();
    let mut elements = Vec::new();
    let mut stored_rows = Vec::new();
    let mut next_index = 1usize;

    let (mode, base_id_out, indexed_text) = if let Some(prev) = diff_base {
        let prev_map: HashMap<&(Option<String>, u64), &StoredTabObservationRow> =
            prev.rows.iter().map(|r| (&r.key, r)).collect();
        let mut cur_keys = BTreeSet::new();
        next_index = prev.next_index;
        let mut diff_lines = Vec::new();
        for element in raw_elements.into_iter().flatten() {
            let role = element["role"].as_str().unwrap_or("generic");
            let frame_id = element
                .get("frameId")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let backend_node_id = element
                .get("backendNodeId")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let key = (frame_id, backend_node_id);
            cur_keys.insert(key.clone());
            let body = render_element_body(element);
            let index = if let Some(old) = prev_map.get(&key) {
                if old.rendered_body != body {
                    diff_lines.push(format!("~ [{}] {body}", old.index));
                }
                old.index
            } else {
                let assigned = next_index;
                next_index += 1;
                diff_lines.push(format!("+ [{assigned}] {body}"));
                assigned
            };
            lines.push(format!("[{index}] {body}"));
            stored_rows.push(StoredTabObservationRow {
                index,
                key,
                rendered_body: body,
            });
            let mut entry = json!({
                "index": index,
                "role": role,
                "ref": {
                    "targetId": target_id,
                    "observationId": observation_id,
                    "frameId": element["frameId"],
                    "backendNodeId": element["backendNodeId"],
                }
            });
            if let Some(name) = element.get("name").filter(|n| n.is_string()) {
                entry["name"] = name.clone();
            }
            if let Some(text) = element.get("text").filter(|t| t.is_string()) {
                entry["text"] = text.clone();
            }
            elements.push(entry);
        }
        for old in &prev.rows {
            if !cur_keys.contains(&old.key) {
                diff_lines.push(format!("- [{}] {}", old.index, old.rendered_body));
            }
        }
        let text = if diff_lines.is_empty() {
            format!(
                "no change since {}; numbers as in that observation",
                prev.observation_id
            )
        } else {
            diff_lines.join("\n")
        };
        ("diff", Some(prev.observation_id.clone()), text)
    } else {
        for (i, element) in raw_elements.into_iter().flatten().enumerate() {
            let index = i + 1;
            next_index = index + 1;
            let role = element["role"].as_str().unwrap_or("generic");
            let body = render_element_body(element);
            lines.push(format!("[{index}] {body}"));
            if let Some(node_id) = element.get("backendNodeId").and_then(Value::as_u64) {
                let frame_id = element
                    .get("frameId")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                stored_rows.push(StoredTabObservationRow {
                    index,
                    key: (frame_id, node_id),
                    rendered_body: body,
                });
            }
            let mut entry = json!({
                "index": index,
                "role": role,
                "ref": {
                    "targetId": target_id,
                    "observationId": observation_id,
                    "frameId": element["frameId"],
                    "backendNodeId": element["backendNodeId"],
                }
            });
            if let Some(name) = element.get("name").filter(|n| n.is_string()) {
                entry["name"] = name.clone();
            }
            if let Some(text) = element.get("text").filter(|t| t.is_string()) {
                entry["text"] = text.clone();
            }
            elements.push(entry);
        }
        ("full", None, lines.join("\n"))
    };

    let omitted: Vec<Value> = value["omitted"]["byReason"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(kind, count)| json!({"kind": kind, "count": count}))
        .collect();
    let truncated = cut || value["truncated"] == true;
    let scope_label = value
        .get("scope")
        .and_then(Value::as_str)
        .or(meta.scope.as_deref())
        .unwrap_or("page");
    let complete = value
        .get("complete")
        .and_then(Value::as_bool)
        .unwrap_or(!truncated);
    let loading = value
        .get("loading")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mut shown = json!({
        "observationId": observation_id,
        "mode": mode,
        "url": value["url"],
        "title": value["title"],
        "targetRef": target_ref,
        "targetGeneration": generation,
        "surfaceGeneration": value["surfaceGeneration"],
        "scope": scope_label,
        "complete": complete,
        "truncated": truncated,
        "loading": loading,
        "omitted": omitted,
        "elements": elements,
        "indexedText": indexed_text,
    });
    if let Some(base_id) = base_id_out {
        shown["baseObservationId"] = json!(base_id);
    }
    if let Some(reason) = reset_reason {
        shown["resetReason"] = json!(reason);
    }
    if let Some(dialog) = value.get("dialog").filter(|d| d.is_object()) {
        shown["dialog"] = dialog.clone();
    }
    let snapshot = StoredTabObservation {
        observation_id,
        surface_generation: current_surface_gen,
        url: current_url,
        interactive_only: meta.interactive_only,
        full_page: meta.full_page,
        scope: meta.scope.clone(),
        frames: current_frames,
        frame_list: current_frame_list,
        rows: if truncated { Vec::new() } else { stored_rows },
        next_index,
        truncated,
    };
    (shown, lines, snapshot)
}

struct ReservedSiteNote<'a> {
    store: &'a super::site_notes::SiteNotesStore,
    thread: &'a str,
    origin: String,
    committed: bool,
}

impl ReservedSiteNote<'_> {
    fn disarm(&mut self) -> String {
        self.committed = true;
        std::mem::take(&mut self.origin)
    }
}

impl Drop for ReservedSiteNote<'_> {
    fn drop(&mut self) {
        if !self.committed && !self.origin.is_empty() {
            self.store.release_delivery(self.thread, &self.origin);
        }
    }
}

fn verified_url_of(value: &Value) -> Option<&str> {
    value
        .get("url")
        .and_then(Value::as_str)
        .or_else(|| {
            value
                .get("tab")
                .and_then(|t| t.get("url"))
                .and_then(Value::as_str)
        })
        .filter(|s| !s.is_empty())
}

fn attach_site_note<'a>(
    ctx: &TabCallCtx<'a>,
    target: &mut Value,
    reply_site_note: Option<&Value>,
    verified_url: Option<&str>,
) -> Option<ReservedSiteNote<'a>> {
    if let (Some(store), Some(url)) = (ctx.site_notes, verified_url) {
        store.record_visit(ctx.thread, url);
    }
    if let Some(site_note) = reply_site_note.filter(|s| s.is_string()) {
        target["siteNote"] = site_note.clone();
        return None;
    }
    if target.get("siteNote").is_some_and(Value::is_string) {
        return None;
    }
    if let (Some(store), Some(url)) = (ctx.site_notes, verified_url)
        && let Some((origin, note)) = store.reserve_delivery(ctx.thread, url)
    {
        target["siteNote"] = json!(note);
        return Some(ReservedSiteNote {
            store,
            thread: ctx.thread,
            origin,
            committed: false,
        });
    }
    None
}

/// Mint a host-owned targetRef for a tab owned by this thread and record it in `bindings.tabs`.
#[allow(clippy::too_many_arguments)]
fn mint_tab_binding<'a>(
    port: &dyn TabPort,
    thread: &goat2_contracts::ThreadId,
    ctx: &TabCallCtx<'a>,
    tab_ref: Option<ScreenTabRef>,
    reply_value: &Value,
    tabs: &Mutex<super::child::Bindings>,
    effecting: bool,
) -> Result<(Value, ScreenTabRef, Option<ReservedSiteNote<'a>>), (Value, bool)> {
    let thread_key = port.thread_key(thread);
    let Some(tab_ref) = tab_ref.filter(|t| {
        thread_key
            .as_ref()
            .is_some_and(|k| t.thread_id.as_str() == k.as_str())
    }) else {
        return Err(if effecting {
            (
                possibly_landed(
                    "invalid_reply",
                    "The desktop answered the open without a tab of this thread; a tab may have opened.",
                    "List the thread's tabs in the desktop before opening another.",
                ),
                true,
            )
        } else {
            (
                refused(
                    "invalid_reply",
                    "The desktop answered select_tab without a tab of this thread.",
                    "Call screen.listTabs() to inspect open tabs.",
                ),
                false,
            )
        });
    };
    let id = crate::util::new_id("target");
    let reference = json!({
        "kind": "tab",
        "environmentId": ctx.thread,
        "runId": ctx.run_id,
        "turnId": ctx.turn_id,
        "id": id,
        "generation": tab_ref.generation,
    });
    let mut tab_info = reply_value
        .get("tab")
        .and_then(Value::as_object)
        .or_else(|| reply_value.as_object())
        .cloned()
        .unwrap_or_default();
    tab_info.insert("tabId".into(), json!(tab_ref.tab_id));
    let mut out = json!({"targetRef": reference, "tab": Value::Object(tab_info)});
    let tab_url = out["tab"]
        .get("url")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let pending_site_note = attach_site_note(
        ctx,
        &mut out,
        reply_value.get("siteNote"),
        tab_url.as_deref(),
    );
    let mut table = tabs.lock().unwrap();
    if table.turn == ctx.turn_id {
        table.tabs.insert(
            id,
            StoredTab {
                minted: reference,
                tab: tab_ref.clone(),
                last_url: tab_url,
                viewport: None,
                element_centers: HashMap::new(),
                last_point: None,
                last_observation: None,
                staged_uploads: Vec::new(),
            },
        );
    }
    Ok((out, tab_ref, pending_site_note))
}

#[cfg(test)]
pub(super) fn seed_tab_for_child_test(
    tabs: &Mutex<super::child::Bindings>,
    thread: &str,
    run_id: &str,
    turn_id: &str,
    target_id: &str,
    tab_ref: ScreenTabRef,
    last_url: Option<&str>,
) -> Value {
    let reference = json!({
        "kind": "tab",
        "environmentId": thread,
        "runId": run_id,
        "turnId": turn_id,
        "id": target_id,
        "generation": tab_ref.generation,
    });
    let mut table = tabs.lock().unwrap();
    table.turn = turn_id.to_owned();
    table.tabs.insert(
        target_id.to_owned(),
        StoredTab {
            minted: reference.clone(),
            tab: tab_ref,
            last_url: last_url.map(str::to_owned),
            viewport: None,
            element_centers: HashMap::new(),
            last_point: None,
            last_observation: None,
            staged_uploads: Vec::new(),
        },
    );
    reference
}

fn map_secret_error(err: &crate::secrets::SecretRequestError) -> Value {
    use goat2_contracts::SecretRequestFailureReason as R;
    let (code, next_step) = match err.reason {
        R::RefUnavailable | R::RefExpired => (
            "credential_unavailable",
            "Ask the person for the credential again with goat_handoff_create.",
        ),
        R::OriginMismatch => (
            "origin_mismatch",
            "Navigate to the matching origin before filling this credential.",
        ),
        R::InvalidRef
        | R::LoginRef
        | R::CardRef
        | R::OriginRequired
        | R::OriginBound
        | R::NotAFileRequest
        | R::InvalidCard
        | R::InvalidAuthenticatorSetupKey
        | R::AnswerMismatch
        | R::TooShortForSignIn => (
            "invalid_argument",
            "Check the secretRef and fill method before retrying.",
        ),
        _ => (
            "credential_unavailable",
            "Ask the person for the credential with goat_handoff_create.",
        ),
    };
    refused(code, &err.to_string(), next_step)
}

fn parse_delivery(value: &Value) -> crate::secrets::LoginDelivery {
    match value.get("delivery").and_then(Value::as_str) {
        Some("none") => crate::secrets::LoginDelivery::None,
        Some("partial") => crate::secrets::LoginDelivery::Partial,
        Some("complete") => crate::secrets::LoginDelivery::Complete,
        Some("uncertain") => crate::secrets::LoginDelivery::Uncertain,
        _ if value.get("filled") == Some(&Value::Bool(false)) => {
            crate::secrets::LoginDelivery::None
        }
        _ => crate::secrets::LoginDelivery::Complete,
    }
}

fn delivery_receipt(delivery: crate::secrets::LoginDelivery) -> Value {
    let delivery_str = match delivery {
        crate::secrets::LoginDelivery::None => "none",
        crate::secrets::LoginDelivery::Partial => "partial",
        crate::secrets::LoginDelivery::Complete => "complete",
        crate::secrets::LoginDelivery::Uncertain => "uncertain",
    };
    json!({
        "filled": delivery != crate::secrets::LoginDelivery::None,
        "delivery": delivery_str,
    })
}

fn classify_browser_action_outcome(
    method: TabMethod,
    value: &mut Value,
) -> (Option<&'static str>, Vec<String>) {
    let Some(verification) = value
        .as_object_mut()
        .and_then(|obj| obj.remove("_verification"))
    else {
        return (None, Vec::new());
    };
    if !method.effecting() {
        return (None, Vec::new());
    }
    let verdict = verification.get("verdict").and_then(Value::as_str);
    let Some(raw_evidence) = verification.get("evidence").and_then(Value::as_array) else {
        return (None, Vec::new());
    };
    if verdict != Some("confirmed") || raw_evidence.is_empty() {
        return (None, Vec::new());
    }
    let mut evidence = Vec::with_capacity(raw_evidence.len());
    for item in raw_evidence {
        let Some(s) = item.as_str() else {
            return (None, Vec::new());
        };
        if !s.starts_with("observed:") {
            return (None, Vec::new());
        }
        evidence.push(s.to_owned());
    }
    (Some("confirmed"), evidence)
}

#[allow(clippy::too_many_arguments)]
async fn handle_secret_fill(
    port: &dyn TabPort,
    ctx: &TabCallCtx<'_>,
    thread: &goat2_contracts::ThreadId,
    method: TabMethod,
    args: &Value,
    tab_ref: ScreenTabRef,
) -> (Value, bool) {
    let Some(secret_ref_raw) = args
        .get("secretRef")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    else {
        return (
            invalid_arg(
                "secretRef must be a non-empty string; nothing was sent.",
                "Pass the secretRef returned by a secret request.",
            ),
            false,
        );
    };
    let Ok(target) = parse_target(args) else {
        return (
            invalid_arg(
                "Invalid target for secret fill; nothing was sent.",
                "Pass a valid element ref, selector, or omit target.",
            ),
            false,
        );
    };
    let Some(secrets) = ctx.secret_requests else {
        return (
            refused(
                "credential_unavailable",
                "No credential store is available on this host; nothing was sent.",
                "Ask the person for the credential with goat_handoff_create.",
            ),
            false,
        );
    };
    // Query the tab's live URL directly from the desktop (never trusting cell-supplied origins).
    let status_reply = match send_and_unwrap(
        port,
        thread,
        ScreenTabRequest::Status {
            tab_ref: tab_ref.clone(),
        },
        ctx.deadline,
        false,
    )
    .await
    {
        Ok(reply) => reply,
        Err(err) => return err,
    };
    let live_url = status_reply
        .value
        .get("url")
        .and_then(Value::as_str)
        .unwrap_or("");
    let Some(origin) = crate::secrets::normalize_secret_origin(live_url) else {
        return (
            refused(
                "origin_required",
                "This tab is not on an http(s) origin; nothing was sent.",
                "Navigate to an http(s) sign-in page before filling credentials.",
            ),
            false,
        );
    };
    if let crate::secrets::HostAccessDecision::Blocked(signal) =
        crate::secrets::evaluate_url(live_url, crate::secrets::BlockedActionKind::SecretFill)
    {
        return (
            refused(
                crate::secrets::BLOCKED_HOST_CODE,
                &signal.reason,
                "Ask the person to sign in or complete this step directly with goat_handoff_create.",
            ),
            false,
        );
    }
    let Some(origin_url) = ScreenRelayUrl::new(&origin) else {
        return (
            refused(
                "origin_required",
                "This tab's origin is not a valid http(s) URL; nothing was sent.",
                "Navigate to an http(s) sign-in page before filling credentials.",
            ),
            false,
        );
    };
    let secret_ref = crate::secrets::SecretRef::new(secret_ref_raw);
    let fill_target = crate::secrets::FillTarget {
        secret_ref: &secret_ref,
        thread_id: thread,
        origin: &origin,
    };

    match method {
        TabMethod::FillSecret => {
            let value = match secrets
                .consume_for_origin_if(&secret_ref, thread, &origin, |raw| {
                    ScreenRelaySecretValue::new(raw).ok_or(())
                })
                .await
            {
                Ok(value) => value,
                Err(crate::secrets::UseError::Secret(err)) => {
                    return (map_secret_error(&err), false);
                }
                Err(crate::secrets::UseError::Fill(())) => {
                    return (
                        invalid_arg(
                            "Stored secret cannot be sent to the browser (empty, over 8192 characters, or contains disallowed control characters); nothing was sent.",
                            "Use a valid credential value or enter it manually.",
                        ),
                        false,
                    );
                }
            };
            let req = ScreenTabRequest::FillSecret {
                tab_ref,
                target,
                origin: origin_url,
                kind: ScreenTabSecretFillKind::Secret,
                value,
            };
            match send_and_unwrap(port, thread, req, ctx.deadline, true).await {
                Ok(ok) => {
                    let delivery = parse_delivery(&ok.value);
                    (json!({"result": {"v": delivery_receipt(delivery)}}), true)
                }
                Err(err) => err,
            }
        }
        TabMethod::FillLogin => {
            let refused_before_send: Mutex<Option<(Value, bool)>> = Mutex::new(None);
            let outcome = secrets
                .use_login(fill_target, |login| {
                    let refused_slot = &refused_before_send;
                    async move {
                        let (Some(username), Some(password)) = (
                            ScreenRelaySecretValue::new(login.username),
                            ScreenRelaySecretValue::new(login.password),
                        ) else {
                            *refused_slot.lock().unwrap() = Some((
                                refused(
                                    "credential_unavailable",
                                    "Stored login credential could not be sent to the browser; nothing was sent.",
                                    "Ask the person for the credential again with goat_handoff_create.",
                                ),
                                false,
                            ));
                            return Ok(crate::secrets::LoginDelivery::None);
                        };
                        let req = ScreenTabRequest::FillLogin {
                            tab_ref,
                            target,
                            origin: origin_url,
                            username,
                            password,
                        };
                        match send_and_unwrap(port, thread, req, ctx.deadline, true).await {
                            Ok(ok) => Ok(parse_delivery(&ok.value)),
                            Err((err_body, false)) => {
                                *refused_slot.lock().unwrap() = Some((err_body, false));
                                Ok(crate::secrets::LoginDelivery::None)
                            }
                            Err(err) => Err(err),
                        }
                    }
                })
                .await;
            if let Some(err) = refused_before_send.into_inner().unwrap() {
                return err;
            }
            match outcome {
                Ok(delivery) => (json!({"result": {"v": delivery_receipt(delivery)}}), true),
                Err(crate::secrets::UseError::Secret(err)) => (map_secret_error(&err), false),
                Err(crate::secrets::UseError::Fill(err)) => err,
            }
        }
        TabMethod::FillCard => {
            let refused_before_send: Mutex<Option<(Value, bool)>> = Mutex::new(None);
            let outcome = secrets
                .use_card(fill_target, |card| {
                    let refused_slot = &refused_before_send;
                    async move {
                        let (
                            Some(number),
                            Some(expiry_month),
                            Some(expiry_year),
                            Some(cvc),
                            Some(name),
                        ) = (
                            ScreenRelaySecretValue::new(card.number),
                            ScreenRelaySecretValue::new(card.expiry_month),
                            ScreenRelaySecretValue::new(card.expiry_year),
                            ScreenRelaySecretValue::new(card.cvc),
                            ScreenRelaySecretValue::new(card.name),
                        )
                        else {
                            *refused_slot.lock().unwrap() = Some((
                                refused(
                                    "credential_unavailable",
                                    "Stored card details could not be sent to the browser; nothing was sent.",
                                    "Ask the person for the card details again with goat_handoff_create.",
                                ),
                                false,
                            ));
                            return Ok(crate::secrets::LoginDelivery::None);
                        };
                        let req = ScreenTabRequest::FillCard {
                            tab_ref,
                            target,
                            origin: origin_url,
                            number,
                            expiry_month,
                            expiry_year,
                            cvc,
                            name,
                        };
                        match send_and_unwrap(port, thread, req, ctx.deadline, true).await {
                            Ok(ok) => Ok(parse_delivery(&ok.value)),
                            Err((err_body, false)) => {
                                *refused_slot.lock().unwrap() = Some((err_body, false));
                                Ok(crate::secrets::LoginDelivery::None)
                            }
                            Err(err) => Err(err),
                        }
                    }
                })
                .await;
            if let Some(err) = refused_before_send.into_inner().unwrap() {
                return err;
            }
            match outcome {
                Ok(delivery) => (json!({"result": {"v": delivery_receipt(delivery)}}), true),
                Err(crate::secrets::UseError::Secret(err)) => (map_secret_error(&err), false),
                Err(crate::secrets::UseError::Fill(err)) => err,
            }
        }
        TabMethod::FillOneTimeCode => {
            let refused_before_send: Mutex<Option<(Value, bool)>> = Mutex::new(None);
            let outcome = secrets
                .use_one_time_code(fill_target, |setup| {
                    let refused_slot = &refused_before_send;
                    async move {
                        let now_ms = chrono::Utc::now().timestamp_millis().max(0) as u64;
                        let Some(code) =
                            crate::secrets::authenticator::generate_code(&setup, now_ms)
                                .and_then(ScreenRelaySecretValue::new)
                        else {
                            *refused_slot.lock().unwrap() = Some((
                                refused(
                                    "credential_unavailable",
                                    "Could not generate a one-time code; nothing was sent.",
                                    "Ask the person for a one-time code with goat_handoff_create.",
                                ),
                                false,
                            ));
                            return Ok(crate::secrets::LoginDelivery::None);
                        };
                        let req = ScreenTabRequest::FillSecret {
                            tab_ref,
                            target,
                            origin: origin_url,
                            kind: ScreenTabSecretFillKind::OneTimeCode,
                            value: code,
                        };
                        match send_and_unwrap(port, thread, req, ctx.deadline, true).await {
                            Ok(ok) => Ok(parse_delivery(&ok.value)),
                            Err((err_body, false)) => {
                                *refused_slot.lock().unwrap() = Some((err_body, false));
                                Ok(crate::secrets::LoginDelivery::None)
                            }
                            Err(err) => Err(err),
                        }
                    }
                })
                .await;
            if let Some(err) = refused_before_send.into_inner().unwrap() {
                return err;
            }
            match outcome {
                Ok(delivery) => (json!({"result": {"v": delivery_receipt(delivery)}}), true),
                Err(crate::secrets::UseError::Secret(err)) => (map_secret_error(&err), false),
                Err(crate::secrets::UseError::Fill(err)) => err,
            }
        }
        _ => unreachable!("handle_secret_fill only handles fill methods"),
    }
}

fn map_site_note_call_error(err: super::site_notes::SiteNoteError, write: bool) -> Value {
    use super::site_notes::SiteNoteError;
    match err {
        SiteNoteError::InvalidOrigin => invalid_arg(
            "A valid http/https origin is needed; nothing was sent.",
            "Navigate the tab to an http/https URL or pass an explicit http/https origin.",
        ),
        SiteNoteError::TooLarge => invalid_arg(
            &format!(
                "Site note exceeds {} UTF-8 bytes; nothing was saved.",
                super::site_notes::MAX_NOTE_BYTES
            ),
            "Keep site notes concise procedural guidance within 1024 bytes.",
        ),
        SiteNoteError::Secret => invalid_arg(
            "Do not save secrets in site notes; use tab.fillSecret() / tab.fillLogin() for passwords or handoff.create for other secrets.",
            "Remove credential values and write only non-secret procedural guidance.",
        ),
        SiteNoteError::Untouched => invalid_arg(
            if write {
                "Site notes are writable only for sites this thread has opened."
            } else {
                "Site notes are readable only for sites this thread has opened."
            },
            "Open or navigate a tab to that origin in this thread first.",
        ),
        SiteNoteError::StorageUnavailable(reason) => refused(
            "storage_unavailable",
            &format!("Site notes storage is unavailable (read-only degraded mode): {reason}"),
            "Restore read-write access to site_notes.sqlite and restart GOAT.",
        ),
        SiteNoteError::Storage(reason) => refused(
            "storage_unavailable",
            &format!("Failed to persist site note: {reason}"),
            "Retry or inspect the site_notes.sqlite file permissions and disk space.",
        ),
    }
}

fn handle_site_note_call(
    ctx: &TabCallCtx<'_>,
    method: TabMethod,
    args: &Value,
    stored_url: Option<&str>,
) -> (Value, bool) {
    let Some(store) = ctx.site_notes else {
        return (
            refused(
                "unsupported",
                "Site notes are not configured on this host; nothing was changed.",
                "Start the host with SiteNotesStore enabled.",
            ),
            false,
        );
    };
    let is_write = method == TabMethod::WriteSiteNote;
    let explicit_origin = match args.get("origin") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => {
            let Some(normalized) = super::site_notes::origin_of(s) else {
                return (
                    map_site_note_call_error(
                        super::site_notes::SiteNoteError::InvalidOrigin,
                        is_write,
                    ),
                    false,
                );
            };
            Some(normalized)
        }
        Some(_) => {
            return (
                invalid_arg(
                    "origin must be an http/https origin string; nothing was sent.",
                    "Pass an http/https origin or omit origin to use the bound tab's origin.",
                ),
                false,
            );
        }
    };
    let tab_origin = stored_url.and_then(super::site_notes::origin_of);
    let Some(origin) = explicit_origin.or_else(|| tab_origin.clone()) else {
        return (
            map_site_note_call_error(super::site_notes::SiteNoteError::InvalidOrigin, is_write),
            false,
        );
    };

    let result_value = match method {
        TabMethod::ReadSiteNote => {
            if !store.has_touched(ctx.thread, &origin) {
                return (
                    map_site_note_call_error(super::site_notes::SiteNoteError::Untouched, false),
                    false,
                );
            }
            match store.read_note(&origin) {
                Ok(note) => json!({ "note": note }),
                Err(err) => return (map_site_note_call_error(err, false), false),
            }
        }
        TabMethod::WriteSiteNote => {
            let Some(text) = args.get("text").and_then(Value::as_str) else {
                return (
                    invalid_arg(
                        "text must be a string; nothing was saved.",
                        "Pass the concise procedural site note string as text.",
                    ),
                    false,
                );
            };
            if let Err(err) = store.write_agent(ctx.thread, &origin, text) {
                return (map_site_note_call_error(err, true), false);
            }
            let mut out = json!({ "ok": true, "origin": origin });
            if tab_origin.as_deref() == Some(origin.as_str()) {
                let formatted = store
                    .read_note(&origin)
                    .ok()
                    .flatten()
                    .map(|n| super::site_notes::format_site_note(&n.origin, &n.text))
                    .unwrap_or_else(|| super::site_notes::format_site_note(&origin, text));
                out["siteNote"] = json!(formatted);
            }
            out
        }
        _ => unreachable!("handle_site_note_call only handles ReadSiteNote and WriteSiteNote"),
    };

    let mut result_payload = json!({ "v": result_value });
    let mut size = json_byte_len(&result_payload);
    if size > ctx.return_bytes
        && is_write
        && let Some(obj) = result_payload.get_mut("v").and_then(Value::as_object_mut)
    {
        obj.remove("siteNote");
        size = json_byte_len(&result_payload);
    }
    if size > ctx.return_bytes {
        return if is_write {
            (
                possibly_landed(
                    "reply_too_large",
                    "The site note was saved, but the reply exceeded the cell's return limit.",
                    "Raise returnBytes or read back the saved note with readSiteNote().",
                ),
                true,
            )
        } else {
            (
                refused(
                    "reply_too_large",
                    "The site note reply exceeded the cell's return limit.",
                    "Raise returnBytes or read a shorter note.",
                ),
                false,
            )
        };
    }
    (json!({ "result": result_payload }), is_write)
}

/// Reply from a host tab call, including any reserved `(thread, origin)` site-note delivery
/// that the frame sender must roll back if sending the reply frame fails.
pub(super) struct TabCallReply {
    pub(super) body: Value,
    pub(super) may_have_landed: bool,
    pub(super) delivered_site_note_origin: Option<String>,
}

/// One host/relayed tab call. Returns the reply body, landing flag, and any reserved site-note
/// delivery origin awaiting frame write confirmation.
pub(super) async fn call_with_delivery(
    port: Option<&dyn TabPort>,
    ctx: &TabCallCtx<'_>,
    method: TabMethod,
    frame: &Value,
    tabs: &Mutex<super::child::Bindings>,
    images: &Mutex<Vec<AppImage>>,
) -> TabCallReply {
    let mut delivered_site_note_origin = None;
    let (body, may_have_landed) = call_impl(
        port,
        ctx,
        method,
        frame,
        tabs,
        images,
        &mut delivered_site_note_origin,
    )
    .await;
    TabCallReply {
        body,
        may_have_landed,
        delivered_site_note_origin,
    }
}

#[cfg(test)]
pub(super) async fn call(
    port: Option<&dyn TabPort>,
    ctx: &TabCallCtx<'_>,
    method: TabMethod,
    frame: &Value,
    tabs: &Mutex<super::child::Bindings>,
    images: &Mutex<Vec<AppImage>>,
) -> (Value, bool) {
    let reply = call_with_delivery(port, ctx, method, frame, tabs, images).await;
    (reply.body, reply.may_have_landed)
}

async fn call_impl(
    port: Option<&dyn TabPort>,
    ctx: &TabCallCtx<'_>,
    method: TabMethod,
    frame: &Value,
    tabs: &Mutex<super::child::Bindings>,
    images: &Mutex<Vec<AppImage>>,
    delivered_site_note_origin: &mut Option<String>,
) -> (Value, bool) {
    let args = first_arg(frame);
    // The tab this call names, resolved only from the host's own table.
    let resolve = || -> Option<(Value, ScreenTabRef, Option<String>)> {
        let target = frame.get("targetRef")?;
        if args.get("targetRef") != Some(target) {
            return None;
        }
        let table = tabs.lock().unwrap();
        if table.turn != ctx.turn_id {
            return None;
        }
        let stored = table.tabs.get(target.get("id")?.as_str()?)?;
        (stored.minted == *target).then(|| {
            (
                stored.minted.clone(),
                stored.tab.clone(),
                stored.last_url.clone(),
            )
        })
    };
    let stale = || {
        refused(
            "stale_reference",
            "The tab target is no longer valid; nothing was sent.",
            "Open the tab again with screen.openTab({url}) in this turn.",
        )
    };
    if matches!(method, TabMethod::ReadSiteNote | TabMethod::WriteSiteNote) {
        let Some((_minted, _tab_ref, stored_url)) = resolve() else {
            return (stale(), false);
        };
        return handle_site_note_call(ctx, method, &args, stored_url.as_deref());
    }
    let Some(port) = port else {
        return (unavailable(), false);
    };
    if !port.enabled() {
        return (
            refused(
                "browser_unavailable",
                "Desktop tab automation is switched off on this host; nothing was sent.",
                "Tab automation is switched off on this host (GOAT2_SCREEN_RELAY=0); remove that setting and restart the host, or use app targets.",
            ),
            false,
        );
    }
    let thread = goat2_contracts::ThreadId::new(ctx.thread);
    let url = || {
        args.get("url")
            .and_then(Value::as_str)
            .and_then(ScreenRelayUrl::new)
    };
    let bad_url = || {
        invalid_arg(
            "A url of 1 to 8192 characters without control characters is needed; nothing was sent.",
            "Pass a full url, for example http://localhost:3000.",
        )
    };
    let wants_observe_screenshot =
        method == TabMethod::Observe && args.get("screenshot") == Some(&Value::Bool(true));

    if matches!(
        method,
        TabMethod::FillSecret
            | TabMethod::FillLogin
            | TabMethod::FillCard
            | TabMethod::FillOneTimeCode
    ) {
        let Some((_minted, tab_ref, _stored_url)) = resolve() else {
            return (stale(), false);
        };
        return handle_secret_fill(port, ctx, &thread, method, &args, tab_ref).await;
    }

    let mut observe_meta: Option<ObserveMeta> = None;
    let mut staged_upload_roots: Option<Vec<std::path::PathBuf>> = None;
    let mut staged_upload_dirs: Vec<super::upload_guard::StagedUploadDir> = Vec::new();

    let (request, target) = match method {
        TabMethod::Open => match url() {
            Some(url) => (ScreenTabRequest::Open { url }, None),
            None => return (bad_url(), false),
        },
        TabMethod::ListTabs => (ScreenTabRequest::ListTabs {}, None),
        TabMethod::SelectTab => {
            let mut tab_id = match args.get("tabId") {
                None => None,
                Some(v) => match v.as_str().and_then(ScreenRelayTabId::new) {
                    Some(id) => Some(id),
                    None => {
                        return (
                            invalid_arg(
                                "tabId must be a non-empty string without control characters; nothing was sent.",
                                "Pass a tabId from screen.listTabs().",
                            ),
                            false,
                        );
                    }
                },
            };
            let mut url = match args.get("url") {
                None => None,
                Some(v) => match v.as_str().and_then(ScreenRelayUrl::new) {
                    Some(u) => Some(u),
                    None => return (bad_url(), false),
                },
            };
            let mention_id = match args.get("mentionId") {
                None => None,
                Some(v) => match v.as_str().and_then(ScreenRelayTabId::new) {
                    Some(id) => Some(id),
                    None => {
                        return (
                            invalid_arg(
                                "mentionId must be a non-empty string without control characters; nothing was sent.",
                                "Pass a valid mentionId string.",
                            ),
                            false,
                        );
                    }
                },
            };
            let identity = match args.get("identity") {
                None => None,
                Some(v) => match v.as_str().and_then(ScreenRelayTabId::new) {
                    Some(id) => Some(id),
                    None => {
                        return (
                            invalid_arg(
                                "identity must be a non-empty string without control characters; nothing was sent.",
                                "Pass a valid tab identity string.",
                            ),
                            false,
                        );
                    }
                },
            };
            if let Some(ref mention) = mention_id {
                let Some(hint) = ctx.binding_hints.tab_by_mention_id(mention.as_str()) else {
                    return (
                        refused(
                            "unsupported",
                            "The current turn has no matching server-provided tab mention; nothing was sent.",
                            "Pass a mentionId from the turn's @tab context or use tabId/url from screen.listTabs().",
                        ),
                        false,
                    );
                };
                if let Some(ref existing) = tab_id
                    && existing.as_str() != hint.tab_id.as_str()
                {
                    return (
                        invalid_arg(
                            "tabId does not match the server-provided tab mention; nothing was sent.",
                            "Pass either mentionId or its matching tabId.",
                        ),
                        false,
                    );
                }
                let Some(resolved_tab_id) = ScreenRelayTabId::new(&hint.tab_id) else {
                    return (
                        invalid_arg(
                            "The server-provided tab mention has an invalid tabId; nothing was sent.",
                            "Use tabId or url from screen.listTabs().",
                        ),
                        false,
                    );
                };
                tab_id = Some(resolved_tab_id);
                url = None;
            }
            if tab_id.is_none()
                && let Some(ref ident) = identity
            {
                let table = tabs.lock().unwrap();
                if table.turn == ctx.turn_id
                    && let Some(stored) = table.tabs.get(ident.as_str())
                {
                    tab_id = Some(stored.tab.tab_id.clone());
                }
            }
            (
                ScreenTabRequest::SelectTab {
                    tab_id,
                    url,
                    mention_id,
                    identity,
                },
                None,
            )
        }
        _ => {
            let Some((minted, tab_ref, _stored_url)) = resolve() else {
                return (stale(), false);
            };
            let request = match method {
                TabMethod::Navigate => match url() {
                    Some(url) => ScreenTabRequest::Navigate {
                        tab_ref: tab_ref.clone(),
                        url,
                    },
                    None => return (bad_url(), false),
                },
                TabMethod::Back | TabMethod::Forward => ScreenTabRequest::History {
                    tab_ref: tab_ref.clone(),
                    direction: if method == TabMethod::Back {
                        ScreenTabHistoryDirection::Back
                    } else {
                        ScreenTabHistoryDirection::Forward
                    },
                },
                TabMethod::Close => ScreenTabRequest::Close {
                    tab_ref: tab_ref.clone(),
                },
                TabMethod::Observe => {
                    let Ok(limits) = parse_observe_limits(&args, ctx.return_bytes) else {
                        return (
                            invalid_arg(
                                "observe limits must use non-negative integer elements and totalChars; nothing was sent.",
                                "Omit limits or pass non-negative integer totalChars / elements.",
                            ),
                            false,
                        );
                    };
                    let Ok(interactive_only) = parse_bool_opt(args.get("interactiveOnly")) else {
                        return (
                            invalid_arg(
                                "interactiveOnly must be a boolean; nothing was sent.",
                                "Pass interactiveOnly: true or false.",
                            ),
                            false,
                        );
                    };
                    let Ok(full_page) = parse_bool_opt(args.get("fullPage")) else {
                        return (
                            invalid_arg(
                                "fullPage must be a boolean; nothing was sent.",
                                "Pass fullPage: true or false.",
                            ),
                            false,
                        );
                    };
                    let scope_raw = match (args.get("scope"), args.get("selector")) {
                        (Some(s), Some(sel)) if s != sel => {
                            return (
                                invalid_arg(
                                    "Pass either scope or selector, not conflicting values; nothing was sent.",
                                    "Pass a single CSS selector in scope or selector.",
                                ),
                                false,
                            );
                        }
                        (Some(s), _) | (None, Some(s)) => Some(s),
                        (None, None) => None,
                    };
                    let scope = match scope_raw {
                        None => None,
                        Some(v) => match v.as_str().and_then(ScreenRelaySelector::new) {
                            Some(sel) => Some(sel),
                            None => {
                                return (
                                    invalid_arg(
                                        "scope/selector must be a non-empty CSS selector up to 2048 characters; nothing was sent.",
                                        "Pass a valid CSS selector for scope or selector, or omit it.",
                                    ),
                                    false,
                                );
                            }
                        },
                    };
                    let Ok(diff_opt) = parse_bool_opt(args.get("diff")) else {
                        return (
                            invalid_arg(
                                "diff must be a boolean; nothing was sent.",
                                "Pass diff: true or false.",
                            ),
                            false,
                        );
                    };
                    let want_diff = args.get("mode").and_then(Value::as_str) == Some("diff")
                        || diff_opt == Some(true);
                    let base_observation_id = args
                        .get("baseObservationId")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned);
                    observe_meta = Some(ObserveMeta {
                        interactive_only: interactive_only.unwrap_or(false),
                        full_page: full_page.unwrap_or(false),
                        scope: scope.as_ref().map(|s| s.as_str().to_owned()),
                        want_diff,
                        base_observation_id,
                    });
                    ScreenTabRequest::Observe {
                        tab_ref: tab_ref.clone(),
                        limits: Some(limits),
                        interactive_only,
                        full_page,
                        scope,
                    }
                }
                TabMethod::Logs => {
                    let (since, since_timestamp_ms) = match args.get("since") {
                        None => (None, None),
                        Some(Value::Number(num)) => {
                            match num.as_u64().filter(|n| *n < (1u64 << 53)) {
                                Some(n) if n >= 1_000_000_000_000 => (None, Some(n)),
                                Some(n) => (Some(n), None),
                                None => {
                                    return (
                                        invalid_arg(
                                            "since must be a non-negative integer or ISO 8601 timestamp; nothing was sent.",
                                            "Pass the next sequence value or an ISO 8601 instant.",
                                        ),
                                        false,
                                    );
                                }
                            }
                        }
                        Some(Value::String(s)) => {
                            let Ok(dt) = chrono::DateTime::parse_from_rfc3339(s) else {
                                return (
                                    invalid_arg(
                                        "since string must be a valid RFC 3339 / ISO 8601 timestamp; nothing was sent.",
                                        "Pass an ISO 8601 instant such as \"2026-12-01T00:00:00Z\".",
                                    ),
                                    false,
                                );
                            };
                            let ms = dt.timestamp_millis();
                            if ms < 0 || (ms as u64) >= (1u64 << 53) {
                                return (
                                    invalid_arg(
                                        "since timestamp must be a non-negative instant; nothing was sent.",
                                        "Pass a valid ISO 8601 instant after 1970-01-01T00:00:00Z.",
                                    ),
                                    false,
                                );
                            }
                            (None, Some(ms as u64))
                        }
                        Some(_) => {
                            return (
                                invalid_arg(
                                    "since must be a non-negative integer or ISO 8601 timestamp; nothing was sent.",
                                    "Pass the next sequence value or an ISO 8601 instant.",
                                ),
                                false,
                            );
                        }
                    };
                    ScreenTabRequest::Logs {
                        tab_ref: tab_ref.clone(),
                        since,
                        since_timestamp_ms,
                    }
                }
                TabMethod::Click | TabMethod::RightClick => {
                    let target = match parse_target(&args) {
                        Ok(Some(t)) => t,
                        _ => {
                            return (
                                invalid_arg(
                                    "click requires a valid element ref, selector, or point; nothing was sent.",
                                    "Pass an observed element handle, CSS selector, or screenshot point.",
                                ),
                                false,
                            );
                        }
                    };
                    let button = if method == TabMethod::RightClick {
                        Some(ScreenTabMouseButton::Right)
                    } else {
                        match args.get("button") {
                            None => None,
                            Some(v) => match v.as_str() {
                                Some("left") => Some(ScreenTabMouseButton::Left),
                                Some("right") => Some(ScreenTabMouseButton::Right),
                                _ => {
                                    return (
                                        invalid_arg(
                                            "button must be \"left\" or \"right\"; nothing was sent.",
                                            "Omit button or pass \"left\" or \"right\".",
                                        ),
                                        false,
                                    );
                                }
                            },
                        }
                    };
                    let count = match args.get("count") {
                        None => None,
                        Some(v) => match v.as_u64().filter(|n| (1..=3).contains(n)) {
                            Some(n) => Some(n as u8),
                            None => {
                                return (
                                    invalid_arg(
                                        "count must be 1, 2, or 3; nothing was sent.",
                                        "Pass count: 1, 2, or 3.",
                                    ),
                                    false,
                                );
                            }
                        },
                    };
                    let Ok(modifiers) = parse_modifiers(args.get("modifiers")) else {
                        return (
                            invalid_arg(
                                "modifiers must be an array of alt, ctrl, meta, or shift; nothing was sent.",
                                "Pass modifiers such as [\"cmd\"] or [\"shift\"].",
                            ),
                            false,
                        );
                    };
                    let Ok(checked) = parse_bool_opt(args.get("checked")) else {
                        return (
                            invalid_arg(
                                "checked must be a boolean; nothing was sent.",
                                "Pass checked: true or false.",
                            ),
                            false,
                        );
                    };
                    let Ok(timeout_ms) = parse_u32_opt(args.get("timeoutMs")) else {
                        return (
                            invalid_arg(
                                "timeoutMs must be a non-negative integer; nothing was sent.",
                                "Pass timeoutMs in milliseconds.",
                            ),
                            false,
                        );
                    };
                    ScreenTabRequest::Click {
                        tab_ref: tab_ref.clone(),
                        target,
                        button,
                        count,
                        modifiers,
                        checked,
                        timeout_ms,
                    }
                }
                TabMethod::Hover => {
                    let target = match parse_target(&args) {
                        Ok(Some(t)) => t,
                        _ => {
                            return (
                                invalid_arg(
                                    "hover requires a valid element ref, selector, or point; nothing was sent.",
                                    "Pass an observed element handle, CSS selector, or screenshot point.",
                                ),
                                false,
                            );
                        }
                    };
                    let Ok(timeout_ms) = parse_u32_opt(args.get("timeoutMs")) else {
                        return (
                            invalid_arg(
                                "timeoutMs must be a non-negative integer; nothing was sent.",
                                "Pass timeoutMs in milliseconds.",
                            ),
                            false,
                        );
                    };
                    ScreenTabRequest::Hover {
                        tab_ref: tab_ref.clone(),
                        target,
                        timeout_ms,
                    }
                }
                TabMethod::TypeText => {
                    let Some(text) = args
                        .get("text")
                        .and_then(Value::as_str)
                        .and_then(ScreenRelayText::new)
                    else {
                        return (
                            invalid_arg(
                                "type_text requires valid text without disallowed control characters; nothing was sent.",
                                "Pass a text string up to 65536 characters.",
                            ),
                            false,
                        );
                    };
                    let Ok(target) = parse_target(&args) else {
                        return (
                            invalid_arg(
                                "Invalid target for type_text; nothing was sent.",
                                "Pass an observed element handle, CSS selector, or omit target.",
                            ),
                            false,
                        );
                    };
                    ScreenTabRequest::TypeText {
                        tab_ref: tab_ref.clone(),
                        text,
                        target,
                    }
                }
                TabMethod::PressKey => {
                    let Some(key) = args
                        .get("key")
                        .and_then(Value::as_str)
                        .and_then(ScreenRelayKey::new)
                    else {
                        return (
                            invalid_arg(
                                "press_key requires a non-empty key name; nothing was sent.",
                                "Pass a key such as \"Enter\" or \"Tab\".",
                            ),
                            false,
                        );
                    };
                    let Ok(modifiers) = parse_modifiers(args.get("modifiers")) else {
                        return (
                            invalid_arg(
                                "modifiers must be an array of alt, ctrl, meta, or shift; nothing was sent.",
                                "Pass valid modifiers.",
                            ),
                            false,
                        );
                    };
                    ScreenTabRequest::PressKey {
                        tab_ref: tab_ref.clone(),
                        key,
                        modifiers,
                    }
                }
                TabMethod::Scroll => {
                    let Ok(target) = parse_target(&args) else {
                        return (
                            invalid_arg(
                                "Invalid target for scroll; nothing was sent.",
                                "Pass an observed element handle, CSS selector, point (or x/y), or omit target.",
                            ),
                            false,
                        );
                    };
                    let Ok(delta_x) = parse_scroll_delta(&args, "deltaX", "scrollX") else {
                        return (
                            invalid_arg(
                                "deltaX/scrollX must be a finite integer (and non-conflicting); nothing was sent.",
                                "Pass numeric scroll deltas.",
                            ),
                            false,
                        );
                    };
                    let Ok(delta_y) = parse_scroll_delta(&args, "deltaY", "scrollY") else {
                        return (
                            invalid_arg(
                                "deltaY/scrollY must be a finite integer (and non-conflicting); nothing was sent.",
                                "Pass numeric scroll deltas.",
                            ),
                            false,
                        );
                    };
                    ScreenTabRequest::Scroll {
                        tab_ref: tab_ref.clone(),
                        target,
                        delta_x,
                        delta_y,
                    }
                }
                TabMethod::SetValue => {
                    let target = match parse_target(&args) {
                        Ok(Some(t)) => t,
                        _ => {
                            return (
                                invalid_arg(
                                    "set_value requires a valid element ref or selector; nothing was sent.",
                                    "Pass an observed element handle or CSS selector.",
                                ),
                                false,
                            );
                        }
                    };
                    let Some(text) = args
                        .get("text")
                        .or_else(|| args.get("value"))
                        .and_then(Value::as_str)
                        .and_then(ScreenRelayText::new)
                    else {
                        return (
                            invalid_arg(
                                "set_value requires a valid text string; nothing was sent.",
                                "Pass a string value (empty string is allowed to clear a field).",
                            ),
                            false,
                        );
                    };
                    ScreenTabRequest::SetValue {
                        tab_ref: tab_ref.clone(),
                        target,
                        text,
                    }
                }
                TabMethod::Drag => {
                    let Ok(path) = parse_drag_path(args.get("path")) else {
                        return (
                            invalid_arg(
                                "drag path must be an array of 2 to 64 {x, y} points; nothing was sent.",
                                "Pass path: [{x, y}, ...] with 2 to 64 finite points.",
                            ),
                            false,
                        );
                    };
                    let Ok(_steps) = parse_drag_steps(args.get("steps")) else {
                        return (
                            invalid_arg(
                                "drag steps must be an integer from 1 to 64; nothing was sent.",
                                "Pass steps between 1 and 64, or omit it.",
                            ),
                            false,
                        );
                    };
                    let from = parse_drag_end(
                        &args,
                        "sourceRef",
                        "sourceSelector",
                        "point",
                        Some("sourcePoint"),
                    )
                    .or_else(|| {
                        path.as_ref()
                            .and_then(|pts| pts.first().copied())
                            .map(|point| ScreenTabTarget::Point { point })
                    });
                    let Some(from) = from else {
                        return (
                            invalid_arg(
                                "drag requires a valid source target or path; nothing was sent.",
                                "Pass source and destination elements/points, or a path array of {x, y} points.",
                            ),
                            false,
                        );
                    };
                    let to = parse_drag_end(
                        &args,
                        "destinationRef",
                        "destinationSelector",
                        "toPoint",
                        Some("destinationPoint"),
                    )
                    .or_else(|| {
                        path.as_ref()
                            .and_then(|pts| pts.last().copied())
                            .map(|point| ScreenTabTarget::Point { point })
                    });
                    let Some(to) = to else {
                        return (
                            invalid_arg(
                                "drag requires a valid destination target or path; nothing was sent.",
                                "Pass source and destination elements/points, or a path array of {x, y} points.",
                            ),
                            false,
                        );
                    };
                    ScreenTabRequest::Drag {
                        tab_ref: tab_ref.clone(),
                        from,
                        to,
                    }
                }
                TabMethod::SelectText => {
                    let target = match parse_target(&args) {
                        Ok(Some(t)) => t,
                        _ => {
                            return (
                                invalid_arg(
                                    "select_text requires a valid element ref or selector; nothing was sent.",
                                    "Pass an observed element handle or CSS selector.",
                                ),
                                false,
                            );
                        }
                    };
                    let Some(text) = args
                        .get("text")
                        .and_then(Value::as_str)
                        .and_then(ScreenRelayText::new)
                    else {
                        return (
                            invalid_arg(
                                "select_text requires a valid text string; nothing was sent.",
                                "Pass the text to select.",
                            ),
                            false,
                        );
                    };
                    let Ok(occurrence) = parse_u32_opt(args.get("occurrence")) else {
                        return (
                            invalid_arg(
                                "occurrence must be a non-negative integer; nothing was sent.",
                                "Pass a non-negative integer occurrence.",
                            ),
                            false,
                        );
                    };
                    let prefix = match args.get("prefix") {
                        None => None,
                        Some(v) => match v.as_str().and_then(ScreenRelayText::new) {
                            Some(s) => Some(s),
                            None => {
                                return (
                                    invalid_arg(
                                        "Invalid prefix for select_text; nothing was sent.",
                                        "Pass a valid string prefix.",
                                    ),
                                    false,
                                );
                            }
                        },
                    };
                    let suffix = match args.get("suffix") {
                        None => None,
                        Some(v) => match v.as_str().and_then(ScreenRelayText::new) {
                            Some(s) => Some(s),
                            None => {
                                return (
                                    invalid_arg(
                                        "Invalid suffix for select_text; nothing was sent.",
                                        "Pass a valid string suffix.",
                                    ),
                                    false,
                                );
                            }
                        },
                    };
                    let selection = match args.get("selection") {
                        None => None,
                        Some(v) => match v.as_str() {
                            Some("text") => Some(ScreenTabTextSelection::Text),
                            Some("cursor_before") => Some(ScreenTabTextSelection::CursorBefore),
                            Some("cursor_after") => Some(ScreenTabTextSelection::CursorAfter),
                            _ => {
                                return (
                                    invalid_arg(
                                        "selection must be \"text\", \"cursor_before\", or \"cursor_after\"; nothing was sent.",
                                        "Pass a valid selection mode.",
                                    ),
                                    false,
                                );
                            }
                        },
                    };
                    ScreenTabRequest::SelectText {
                        tab_ref: tab_ref.clone(),
                        target,
                        text,
                        occurrence,
                        prefix,
                        suffix,
                        selection,
                    }
                }
                TabMethod::VerifyState => {
                    let condition = match parse_condition(&args) {
                        Ok(condition) => condition,
                        Err(ConditionParseError::Unsupported(message, next_step)) => {
                            return (refused("unsupported", message, next_step), false);
                        }
                        Err(ConditionParseError::Invalid) => {
                            return (
                                invalid_arg(
                                    "Invalid verify_state condition; nothing was sent.",
                                    "Pass valid condition fields such as text, url, loadState, or target.",
                                ),
                                false,
                            );
                        }
                    };
                    ScreenTabRequest::VerifyState {
                        tab_ref: tab_ref.clone(),
                        condition: Box::new(condition),
                    }
                }
                TabMethod::WaitFor => {
                    let condition = match parse_condition(&args) {
                        Ok(condition) => condition,
                        Err(ConditionParseError::Unsupported(message, next_step)) => {
                            return (refused("unsupported", message, next_step), false);
                        }
                        Err(ConditionParseError::Invalid) => {
                            return (
                                invalid_arg(
                                    "Invalid wait_for condition; nothing was sent.",
                                    "Pass valid condition fields such as text, url, loadState, or target.",
                                ),
                                false,
                            );
                        }
                    };
                    let Ok(timeout_ms) = parse_u32_opt(args.get("timeoutMs")) else {
                        return (
                            invalid_arg(
                                "timeoutMs must be a non-negative integer; nothing was sent.",
                                "Pass timeoutMs in milliseconds.",
                            ),
                            false,
                        );
                    };
                    ScreenTabRequest::WaitFor {
                        tab_ref: tab_ref.clone(),
                        condition: Box::new(condition),
                        timeout_ms: Some(timeout_ms.unwrap_or(15_000)),
                    }
                }
                TabMethod::Screenshot => {
                    let region = match args.get("region") {
                        None => None,
                        Some(v) => {
                            let Some(obj) = v.as_object() else {
                                return (
                                    invalid_arg(
                                        "region must be an object with x, y, width, and height; nothing was sent.",
                                        "Pass region: { x, y, width, height } with positive width and height.",
                                    ),
                                    false,
                                );
                            };
                            let (Ok(Some(x)), Ok(Some(y)), Ok(Some(width)), Ok(Some(height))) = (
                                parse_u32_opt(obj.get("x")),
                                parse_u32_opt(obj.get("y")),
                                parse_u32_opt(obj.get("width")),
                                parse_u32_opt(obj.get("height")),
                            ) else {
                                return (
                                    invalid_arg(
                                        "region requires non-negative integer x, y and positive integer width, height; nothing was sent.",
                                        "Pass region: { x, y, width, height } with x >= 0, y >= 0, width > 0, and height > 0.",
                                    ),
                                    false,
                                );
                            };
                            if width == 0 || height == 0 {
                                return (
                                    invalid_arg(
                                        "region width and height must be positive; nothing was sent.",
                                        "Pass region: { x, y, width, height } with width > 0 and height > 0.",
                                    ),
                                    false,
                                );
                            }
                            Some(ScreenTabScreenshotRegion {
                                x,
                                y,
                                width,
                                height,
                            })
                        }
                    };
                    let format = match args.get("format") {
                        None => None,
                        Some(v) => match v.as_str() {
                            Some("png") => Some(ScreenTabImageFormat::Png),
                            Some("jpeg") => Some(ScreenTabImageFormat::Jpeg),
                            _ => {
                                return (
                                    invalid_arg(
                                        "format must be \"png\" or \"jpeg\"; nothing was sent.",
                                        "Omit format or pass \"png\" or \"jpeg\".",
                                    ),
                                    false,
                                );
                            }
                        },
                    };
                    let quality = match args.get("quality") {
                        None => None,
                        Some(v) => match v.as_u64().filter(|n| (1..=100).contains(n)) {
                            Some(q) => Some(q as u8),
                            None => {
                                return (
                                    invalid_arg(
                                        "quality must be an integer from 1 to 100; nothing was sent.",
                                        "Pass quality between 1 and 100.",
                                    ),
                                    false,
                                );
                            }
                        },
                    };
                    ScreenTabRequest::Screenshot {
                        tab_ref: tab_ref.clone(),
                        region,
                        format,
                        quality,
                    }
                }
                TabMethod::Claim => ScreenTabRequest::Claim {
                    tab_ref: tab_ref.clone(),
                },
                TabMethod::Keep => {
                    let reason = match args.get("reason") {
                        None => None,
                        Some(v) => match v.as_str().and_then(ScreenRelayShortText::new) {
                            Some(r) => Some(r),
                            None => {
                                return (
                                    invalid_arg(
                                        "reason must be a non-empty string up to 256 chars without control chars; nothing was sent.",
                                        "Pass a short reason or omit it.",
                                    ),
                                    false,
                                );
                            }
                        },
                    };
                    ScreenTabRequest::Keep {
                        tab_ref: tab_ref.clone(),
                        reason,
                    }
                }
                TabMethod::Reload => {
                    let Ok(ignore_cache) = parse_bool_opt(args.get("ignoreCache")) else {
                        return (
                            invalid_arg(
                                "ignoreCache must be a boolean; nothing was sent.",
                                "Omit ignoreCache or pass true/false.",
                            ),
                            false,
                        );
                    };
                    ScreenTabRequest::Reload {
                        tab_ref: tab_ref.clone(),
                        ignore_cache,
                    }
                }
                TabMethod::Status => ScreenTabRequest::Status {
                    tab_ref: tab_ref.clone(),
                },
                TabMethod::ReadPage => {
                    let Ok(max_chars) = parse_u32_opt(args.get("maxChars")) else {
                        return (
                            invalid_arg(
                                "maxChars must be a non-negative integer; nothing was sent.",
                                "Pass maxChars as a positive integer.",
                            ),
                            false,
                        );
                    };
                    let format = match args.get("format") {
                        None => None,
                        Some(v) => match v.as_str() {
                            Some("markdown") => Some(ScreenTabReadFormat::Markdown),
                            Some("text") => Some(ScreenTabReadFormat::Text),
                            _ => {
                                return (
                                    invalid_arg(
                                        "format must be \"markdown\" or \"text\"; nothing was sent.",
                                        "Omit format or pass \"markdown\" or \"text\".",
                                    ),
                                    false,
                                );
                            }
                        },
                    };
                    let Ok(offset) = parse_u32_opt(args.get("offset")) else {
                        return (
                            invalid_arg(
                                "offset must be a non-negative integer; nothing was sent.",
                                "Pass offset as a non-negative integer.",
                            ),
                            false,
                        );
                    };
                    let revision = match args.get("revision") {
                        None => None,
                        Some(v) => match v.as_str().and_then(ScreenRelayShortText::new) {
                            Some(rev) => Some(rev),
                            None => {
                                return (
                                    invalid_arg(
                                        "revision must be a non-empty string up to 256 characters; nothing was sent.",
                                        "Pass the revision returned by an earlier read() call.",
                                    ),
                                    false,
                                );
                            }
                        },
                    };
                    let Ok(max_bytes) = parse_u32_opt(args.get("maxBytes")) else {
                        return (
                            invalid_arg(
                                "maxBytes must be a non-negative integer; nothing was sent.",
                                "Pass maxBytes as a positive integer.",
                            ),
                            false,
                        );
                    };
                    let max_return_u32 = u32::try_from(ctx.return_bytes).unwrap_or(u32::MAX);
                    let max_bytes = max_bytes.map(|n| n.min(max_return_u32));
                    let Ok(settle_ms) = parse_u32_opt(args.get("settleMs")) else {
                        return (
                            invalid_arg(
                                "settleMs must be a non-negative integer; nothing was sent.",
                                "Pass settleMs between 0 and 10000.",
                            ),
                            false,
                        );
                    };
                    if settle_ms.is_some_and(|ms| ms > 10_000) {
                        return (
                            invalid_arg(
                                "settleMs must be at most 10000; nothing was sent.",
                                "Pass settleMs between 0 and 10000.",
                            ),
                            false,
                        );
                    }
                    let Ok(timeout_ms) = parse_u32_opt(args.get("timeoutMs")) else {
                        return (
                            invalid_arg(
                                "timeoutMs must be a non-negative integer; nothing was sent.",
                                "Pass timeoutMs between 0 and 30000.",
                            ),
                            false,
                        );
                    };
                    if timeout_ms.is_some_and(|ms| ms > 30_000) {
                        return (
                            invalid_arg(
                                "timeoutMs must be at most 30000; nothing was sent.",
                                "Pass timeoutMs between 0 and 30000.",
                            ),
                            false,
                        );
                    }
                    let scope = match args.get("scope") {
                        None => None,
                        Some(v) => match v.as_str().and_then(ScreenRelaySelector::new) {
                            Some(sel) => Some(sel),
                            None => {
                                return (
                                    invalid_arg(
                                        "scope must be a non-empty CSS selector up to 2048 characters; nothing was sent.",
                                        "Pass a valid CSS selector for scope or omit it.",
                                    ),
                                    false,
                                );
                            }
                        },
                    };
                    let cap = safe_read_page_max_chars(ctx.return_bytes);
                    let max_chars = Some(max_chars.map_or(cap, |n| n.min(cap)));
                    ScreenTabRequest::ReadPage {
                        tab_ref: tab_ref.clone(),
                        max_chars,
                        format,
                        offset,
                        revision,
                        max_bytes,
                        settle_ms,
                        timeout_ms,
                        scope,
                    }
                }
                TabMethod::Fetch => {
                    let Some(raw_url) = args.get("url").and_then(Value::as_str) else {
                        return (bad_url(), false);
                    };
                    let Ok(parsed_url) = url::Url::parse(raw_url) else {
                        return (bad_url(), false);
                    };
                    if !matches!(parsed_url.scheme(), "http" | "https") {
                        return (
                            refused(
                                "blocked_url",
                                "tab.fetch only allows http:// and https:// URLs; nothing was sent.",
                                "Pass an http:// or https:// URL.",
                            ),
                            false,
                        );
                    }
                    let Some(url) = ScreenRelayUrl::new(raw_url) else {
                        return (bad_url(), false);
                    };
                    let format = match args.get("format") {
                        None => None,
                        Some(v) => match v.as_str() {
                            Some("markdown") => Some(ScreenTabReadFormat::Markdown),
                            Some("text") => Some(ScreenTabReadFormat::Text),
                            _ => {
                                return (
                                    invalid_arg(
                                        "format must be \"markdown\" or \"text\"; nothing was sent.",
                                        "Omit format or pass \"markdown\" or \"text\".",
                                    ),
                                    false,
                                );
                            }
                        },
                    };
                    let Ok(max_chars) = parse_u32_opt(args.get("maxChars")) else {
                        return (
                            invalid_arg(
                                "maxChars must be a non-negative integer; nothing was sent.",
                                "Pass maxChars as a positive integer.",
                            ),
                            false,
                        );
                    };
                    let cap = safe_read_page_max_chars(ctx.return_bytes);
                    let max_chars = Some(max_chars.map_or(cap, |n| n.min(cap)));
                    ScreenTabRequest::Fetch {
                        tab_ref: tab_ref.clone(),
                        url,
                        format,
                        max_chars,
                    }
                }
                TabMethod::Select => {
                    let target = match parse_target(&args) {
                        Ok(Some(t)) => t,
                        _ => {
                            return (
                                invalid_arg(
                                    "select requires a valid element ref or selector; nothing was sent.",
                                    "Pass an observed element handle or CSS selector.",
                                ),
                                false,
                            );
                        }
                    };
                    let value = match args.get("value") {
                        None => None,
                        Some(v) => match v.as_str().and_then(ScreenRelayText::new) {
                            Some(s) => Some(s),
                            None => {
                                return (
                                    invalid_arg(
                                        "Invalid option value for select; nothing was sent.",
                                        "Pass a string value, label, or values array.",
                                    ),
                                    false,
                                );
                            }
                        },
                    };
                    let label = match args.get("label") {
                        None => None,
                        Some(v) => match v.as_str().and_then(ScreenRelayText::new) {
                            Some(s) => Some(s),
                            None => {
                                return (
                                    invalid_arg(
                                        "Invalid option label for select; nothing was sent.",
                                        "Pass a string value, label, or values array.",
                                    ),
                                    false,
                                );
                            }
                        },
                    };
                    let values = match args.get("values") {
                        None => None,
                        Some(v) => {
                            let Some(arr) = v.as_array().filter(|a| (1..=64).contains(&a.len()))
                            else {
                                return (
                                    invalid_arg(
                                        "values must be an array of 1 to 64 strings; nothing was sent.",
                                        "Pass a non-empty array of string values.",
                                    ),
                                    false,
                                );
                            };
                            let mut parsed = Vec::with_capacity(arr.len());
                            for item in arr {
                                let Some(s) = item.as_str().and_then(ScreenRelayText::new) else {
                                    return (
                                        invalid_arg(
                                            "Each entry in values must be a valid string; nothing was sent.",
                                            "Pass valid string values.",
                                        ),
                                        false,
                                    );
                                };
                                parsed.push(s);
                            }
                            Some(parsed)
                        }
                    };
                    if value.is_none() && label.is_none() && values.is_none() {
                        return (
                            invalid_arg(
                                "select requires value, label, or values; nothing was sent.",
                                "Pass value, label, or values for the option(s) to select.",
                            ),
                            false,
                        );
                    }
                    ScreenTabRequest::Select {
                        tab_ref: tab_ref.clone(),
                        target,
                        value,
                        label,
                        values,
                    }
                }
                TabMethod::Evaluate => {
                    let Some(expression) = args
                        .get("expression")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .and_then(ScreenRelayText::new)
                    else {
                        return (
                            invalid_arg(
                                "evaluate requires a non-empty JavaScript expression; nothing was sent.",
                                "Pass a JavaScript expression string.",
                            ),
                            false,
                        );
                    };
                    if is_blocked_cookie_evaluate_expression(expression.as_str()) {
                        return (
                            refused(
                                "redaction_refused",
                                "evaluate cannot read or modify browser cookies (document.cookie / cookieStore); nothing was sent.",
                                refusal_step("redaction_refused"),
                            ),
                            false,
                        );
                    }
                    ScreenTabRequest::Evaluate {
                        tab_ref: tab_ref.clone(),
                        expression,
                    }
                }
                TabMethod::Dialog => {
                    let accept = match args.get("action").and_then(Value::as_str) {
                        Some("accept") => true,
                        Some("dismiss") => false,
                        _ => {
                            return (
                                invalid_arg(
                                    "dialog requires action \"accept\" or \"dismiss\"; nothing was sent.",
                                    "Pass \"accept\" or \"dismiss\".",
                                ),
                                false,
                            );
                        }
                    };
                    let prompt_text = match args.get("promptText") {
                        None => None,
                        Some(v) => match v.as_str().and_then(ScreenRelayText::new) {
                            Some(s) => Some(s),
                            None => {
                                return (
                                    invalid_arg(
                                        "Invalid promptText for dialog; nothing was sent.",
                                        "Pass a valid promptText string or omit it.",
                                    ),
                                    false,
                                );
                            }
                        },
                    };
                    ScreenTabRequest::Dialog {
                        tab_ref: tab_ref.clone(),
                        accept,
                        prompt_text,
                    }
                }
                TabMethod::Upload => {
                    let target = match parse_target(&args) {
                        Ok(Some(t)) => t,
                        _ => {
                            return (
                                invalid_arg(
                                    "upload requires a valid element ref or selector; nothing was sent.",
                                    "Pass an observed file input handle or CSS selector.",
                                ),
                                false,
                            );
                        }
                    };
                    let Some(arr) = args
                        .get("files")
                        .and_then(Value::as_array)
                        .filter(|a| (1..=16).contains(&a.len()))
                    else {
                        return (
                            invalid_arg(
                                "upload requires 1 to 16 file paths; nothing was sent.",
                                "Pass a non-empty array of local file paths (at most 16).",
                            ),
                            false,
                        );
                    };
                    let mut files = Vec::with_capacity(arr.len());
                    let mut roots_for_call = Vec::with_capacity(arr.len());
                    for item in arr {
                        let Some(raw_path) = item.as_str() else {
                            return (
                                invalid_arg(
                                    "Each upload file path must be 1 to 4096 characters without control characters; nothing was sent.",
                                    "Pass valid file paths inside the thread's workspace.",
                                ),
                                false,
                            );
                        };
                        let staged = match super::upload_guard::stage_upload_file_path(
                            raw_path,
                            ctx.upload_roots,
                        ) {
                            Ok(staged) => staged,
                            Err(_) => {
                                return (
                                    invalid_arg(
                                        "Each upload file path must be an authorized, symlink-free regular file inside this thread's workspace; nothing was sent.",
                                        "Pass a regular file path inside this thread's workspace root.",
                                    ),
                                    false,
                                );
                            }
                        };
                        let Some(path) = staged.path.to_str().and_then(ScreenRelayFilePath::new)
                        else {
                            return (
                                invalid_arg(
                                    "Each upload file path must be 1 to 4096 characters without control characters; nothing was sent.",
                                    "Pass valid file paths inside the thread's workspace.",
                                ),
                                false,
                            );
                        };
                        roots_for_call.push(staged.root);
                        staged_upload_dirs.push(staged.dir);
                        files.push(path);
                    }
                    staged_upload_roots = Some(roots_for_call);
                    ScreenTabRequest::Upload {
                        tab_ref: tab_ref.clone(),
                        target,
                        files,
                    }
                }
                TabMethod::Open
                | TabMethod::ListTabs
                | TabMethod::SelectTab
                | TabMethod::FillSecret
                | TabMethod::FillLogin
                | TabMethod::FillCard
                | TabMethod::FillOneTimeCode
                | TabMethod::ReadSiteNote
                | TabMethod::WriteSiteNote => {
                    unreachable!("handled above")
                }
            };
            (request, Some((minted, tab_ref)))
        }
    };

    let minted_id = target
        .as_ref()
        .and_then(|(minted, _)| minted.get("id").and_then(Value::as_str).map(str::to_owned));
    let cursor_target = target
        .as_ref()
        .map(|(_, tab_ref)| tab_cursor_ref(ctx, tab_ref));
    let _cursor_guard = match (ctx.cursor_phases, cursor_target.as_ref()) {
        (Some(phases), Some(cursor_ref)) => {
            tabs.lock()
                .unwrap()
                .record_cursor_target(cursor_ref.clone());
            let guard = phases.track(cursor_ref, tab_call_key(ctx));
            emit_tab_action_cursor(
                phases,
                cursor_ref,
                method,
                &request,
                tabs,
                minted_id.as_deref(),
            );
            Some(guard)
        }
        _ => None,
    };

    let effecting = method.effecting();
    let effective_upload_roots = staged_upload_roots.as_deref().unwrap_or(ctx.upload_roots);
    let ok = match send_and_unwrap_with_upload_roots(
        port,
        &thread,
        request,
        ctx.deadline,
        effecting,
        effective_upload_roots,
    )
    .await
    {
        Ok(reply) => reply,
        Err(err) => {
            if let (Some(phases), Some(cursor_ref)) = (ctx.cursor_phases, cursor_target.as_ref()) {
                match err
                    .0
                    .get("error")
                    .and_then(|e| e.get("code"))
                    .and_then(Value::as_str)
                {
                    Some("user_in_control" | "not_in_control") => {
                        phases.paused(cursor_ref, CursorHideReason::Takeover);
                    }
                    Some("tab_closed") => {
                        phases.ended(cursor_ref, CursorHideReason::Ended);
                    }
                    _ => {}
                }
            }
            return err;
        }
    };

    if !staged_upload_dirs.is_empty()
        && let Some(id) = minted_id.as_deref()
        && let Some(stored) = tabs.lock().unwrap().tabs.get_mut(id)
    {
        stored.staged_uploads.extend(staged_upload_dirs);
        // Bound retained staging dirs per tab to avoid unbounded disk accumulation.
        if stored.staged_uploads.len() > 64 {
            let excess = stored.staged_uploads.len() - 64;
            stored.staged_uploads.drain(..excess);
        }
    }

    if method == TabMethod::Close
        && let Some(id) = minted_id.as_deref()
        && let Some(stored) = tabs.lock().unwrap().tabs.get_mut(id)
    {
        stored.staged_uploads.clear();
    }
    if method == TabMethod::Close
        && let (Some(phases), Some(cursor_ref)) = (ctx.cursor_phases, cursor_target.as_ref())
    {
        phases.ended(cursor_ref, CursorHideReason::Ended);
    } else if let (Some(phases), Some(cursor_ref)) = (ctx.cursor_phases, cursor_target.as_ref()) {
        let viewport = minted_id
            .as_deref()
            .and_then(|id| tabs.lock().unwrap().tabs.get(id).and_then(|s| s.viewport));
        if let Some(reply_point) = extract_reply_cursor_point(&ok.value, viewport) {
            if let Some(id) = minted_id.as_deref()
                && let Some(stored) = tabs.lock().unwrap().tabs.get_mut(id)
            {
                stored.last_point = Some(reply_point);
            }
            phases.pointed(cursor_ref, reply_point, method != TabMethod::Hover);
        }
    }

    if !matches!(
        method,
        TabMethod::Open | TabMethod::SelectTab | TabMethod::Fetch
    ) && let Some(verified_url) = verified_url_of(&ok.value).map(str::to_owned)
    {
        if let Some(id) = minted_id.as_deref()
            && let Some(stored) = tabs.lock().unwrap().tabs.get_mut(id)
        {
            stored.last_url = Some(verified_url.clone());
        }
        if let Some(store) = ctx.site_notes {
            store.record_visit(ctx.thread, &verified_url);
        }
    }

    let mut pending_site_note: Option<ReservedSiteNote<'_>> = None;
    let mut value = match method {
        TabMethod::Open | TabMethod::SelectTab => {
            let mut reply_value = ok.value;
            let has_explicit_site_note = reply_value.get("siteNote").is_some_and(Value::is_string);
            let has_http_url = verified_url_of(&reply_value)
                .and_then(super::site_notes::origin_of)
                .is_some();
            // Real desktop ScreenRelay `open` returns only `{ tabRef }` without `url`.
            // Query `status` on the opened/selected tab (bounded by the call's remaining deadline)
            // so site notes bind strictly to the actual post-redirect origin rather than guessing.
            if ctx.site_notes.is_some()
                && !has_http_url
                && !has_explicit_site_note
                && let Some(ref tab_ref) = ok.tab_ref
                && port
                    .thread_key(&thread)
                    .is_some_and(|k| tab_ref.thread_id.as_str() == k.as_str())
                && let Ok(status_reply) = send_and_unwrap(
                    port,
                    &thread,
                    ScreenTabRequest::Status {
                        tab_ref: tab_ref.clone(),
                    },
                    ctx.deadline,
                    false,
                )
                .await
                && let Some(status_url) = verified_url_of(&status_reply.value)
                    .filter(|u| super::site_notes::origin_of(u).is_some())
                    .map(str::to_owned)
            {
                if let Some(tab_obj) = reply_value.get_mut("tab").and_then(Value::as_object_mut) {
                    tab_obj.insert("url".into(), json!(status_url));
                } else if let Some(obj) = reply_value.as_object_mut() {
                    obj.insert("url".into(), json!(status_url));
                } else {
                    reply_value = json!({ "url": status_url });
                }
            }
            match mint_tab_binding(
                port,
                &thread,
                ctx,
                ok.tab_ref,
                &reply_value,
                tabs,
                effecting,
            ) {
                Ok((bound, tab_ref, pending)) => {
                    pending_site_note = pending;
                    if let Some(phases) = ctx.cursor_phases {
                        let cursor_ref = tab_cursor_ref(ctx, &tab_ref);
                        tabs.lock()
                            .unwrap()
                            .record_cursor_target(cursor_ref.clone());
                        let _open_guard = phases.track(&cursor_ref, tab_call_key(ctx));
                    }
                    bound
                }
                Err(err) => return err,
            }
        }
        TabMethod::Observe => {
            let (minted, tab) = target.expect("observe resolved a tab");
            if !ok.value.is_object() {
                return (
                    refused(
                        "invalid_reply",
                        "The desktop answered the observation without a page.",
                        "Read the tab again.",
                    ),
                    false,
                );
            }
            if let Some(id) = minted_id.as_deref() {
                update_stored_tab_geometry(tabs, id, &ok.value, true);
            }
            let prev_obs = minted_id.as_deref().and_then(|id| {
                tabs.lock()
                    .unwrap()
                    .tabs
                    .get(id)
                    .and_then(|s| s.last_observation.clone())
            });
            let meta = observe_meta.unwrap_or(ObserveMeta {
                interactive_only: false,
                full_page: false,
                scope: None,
                want_diff: false,
                base_observation_id: None,
            });
            let (mut obs, lines, mut snapshot) = build_observation(
                &ok.value,
                &minted,
                tab.generation,
                ok.truncated,
                &meta,
                prev_obs.as_ref(),
            );
            if wants_observe_screenshot {
                let shot_reply = match send_and_unwrap(
                    port,
                    &thread,
                    ScreenTabRequest::Screenshot {
                        tab_ref: tab,
                        region: None,
                        format: None,
                        quality: None,
                    },
                    ctx.deadline,
                    false,
                )
                .await
                {
                    Ok(reply) => reply,
                    Err(err) => return err,
                };
                if let Some(id) = minted_id.as_deref() {
                    update_stored_tab_geometry(tabs, id, &shot_reply.value, false);
                }
                let obs_id = obs["observationId"].as_str().unwrap_or_default().to_owned();
                match store_screenshot_image(&shot_reply.value, images, ctx.image_bytes, obs_id) {
                    Ok(image_meta) => obs["image"] = image_meta,
                    Err(err) => return (err, false),
                }
            }
            let obs_url = obs
                .get("url")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            pending_site_note =
                attach_site_note(ctx, &mut obs, ok.value.get("siteNote"), obs_url.as_deref());
            let max_obs_bytes = ctx.return_bytes.saturating_sub(RESULT_WRAPPER_BYTES);
            if obs["mode"] == "diff" && json_byte_len(&obs) > max_obs_bytes {
                // Fall back to full mode before truncating so `lines` matches `elements`.
                obs["mode"] = json!("full");
                obs.as_object_mut().map(|o| o.remove("baseObservationId"));
                obs["resetReason"] = json!("budget");
                obs["indexedText"] = json!(lines.join("\n"));
            }
            let _ = truncate_observation_to_fit(&mut obs, &lines, max_obs_bytes);
            if obs["truncated"] == true {
                snapshot.truncated = true;
                snapshot.rows.clear();
            }
            if let Some(id) = minted_id.as_deref()
                && let Some(stored) = tabs.lock().unwrap().tabs.get_mut(id)
            {
                stored.last_observation = Some(snapshot);
            }
            obs
        }
        TabMethod::Screenshot => {
            if let Some(id) = minted_id.as_deref() {
                update_stored_tab_geometry(tabs, id, &ok.value, false);
            }
            let obs_id = crate::util::new_id("obs");
            match store_screenshot_image(&ok.value, images, ctx.image_bytes, obs_id) {
                Ok(image_meta) => image_meta,
                Err(err) => return (err, false),
            }
        }
        TabMethod::Logs => {
            let mut logs = json!({});
            for key in ["entries", "next", "dropped", "omitted"] {
                if let Some(field) = ok.value.get(key) {
                    logs[key] = field.clone();
                }
            }
            logs["truncated"] = json!(ok.truncated || ok.value["truncated"] == true);
            logs
        }
        TabMethod::ListTabs => {
            if ok.value.is_null() {
                json!({"tabs": []})
            } else {
                ok.value
            }
        }
        TabMethod::ReadPage | TabMethod::Fetch => {
            let mut page = if ok.value.is_null() {
                json!({})
            } else {
                ok.value
            };
            let page_url = verified_url_of(&page).map(str::to_owned);
            let page_site_note = page.get("siteNote").cloned();
            pending_site_note =
                attach_site_note(ctx, &mut page, page_site_note.as_ref(), page_url.as_deref());
            if ok.truncated
                && let Some(obj) = page.as_object_mut()
            {
                obj.insert("truncated".to_owned(), Value::Bool(true));
            }
            truncate_read_page_to_fit(
                &mut page,
                ctx.return_bytes.saturating_sub(RESULT_WRAPPER_BYTES),
            );
            page
        }
        TabMethod::Status | TabMethod::VerifyState | TabMethod::WaitFor => {
            let mut reply = if ok.value.is_null() {
                json!({})
            } else {
                ok.value
            };
            if method == TabMethod::Status {
                let status_url = verified_url_of(&reply).map(str::to_owned);
                let reply_site_note = reply.get("siteNote").cloned();
                pending_site_note = attach_site_note(
                    ctx,
                    &mut reply,
                    reply_site_note.as_ref(),
                    status_url.as_deref(),
                );
            }
            reply
        }
        TabMethod::Evaluate => {
            if ok
                .value
                .as_object()
                .is_some_and(|o| o.contains_key("result"))
            {
                ok.value
            } else {
                json!({"result": ok.value})
            }
        }
        _ => {
            if ok.value.is_null() {
                json!({"sent": true})
            } else {
                ok.value
            }
        }
    };

    let (verdict, evidence) = classify_browser_action_outcome(method, &mut value);

    // Host backstop: non-observe replies (or an observe envelope that cannot fit even after
    // truncation) over the cell's return limit are refused; an effect stays possibly landed.
    // Measure the exact `{"v": value, ...}` result object checked by the cell protocol.
    // If an advisory host-attached siteNote is what pushed the reply over budget, drop the note
    // instead of failing the call and leave it undelivered for a later call with enough budget.
    let mut result_payload = json!({"v": value});
    if let Some(c) = verdict {
        result_payload["c"] = json!(c);
        result_payload["e"] = json!(evidence);
    }
    let mut size = json_byte_len(&result_payload);
    if size > ctx.return_bytes
        && pending_site_note.is_some()
        && let Some(obj) = result_payload.get_mut("v").and_then(Value::as_object_mut)
    {
        obj.remove("siteNote");
        drop(pending_site_note.take());
        size = json_byte_len(&result_payload);
    }
    if size > ctx.return_bytes {
        let body = if effecting {
            possibly_landed(
                "reply_too_large",
                "The tab reply exceeded the cell's return limit.",
                "Observe the tab before retrying.",
            )
        } else {
            refused(
                "reply_too_large",
                "The tab reply exceeded the cell's return limit.",
                "Raise the cell's returnBytes limit or read less.",
            )
        };
        return (body, effecting);
    }
    *delivered_site_note_origin = match pending_site_note.take() {
        Some(mut pending)
            if result_payload["v"]
                .get("siteNote")
                .is_some_and(Value::is_string) =>
        {
            Some(pending.disarm())
        }
        _ => None,
    };
    // A dispatch receipt proves only that the desktop sent the input, never that the page
    // observably changed; omit `c` so the prelude honestly reports `verdict: "unverifiable"`.
    (json!({"result": result_payload}), effecting)
}

#[cfg(test)]
mod tests {
    use crate::screen::app_port::{AppMethod, Effect, fake::FakeApp};
    use crate::screen::child::CellRequest;
    use crate::screen::relay::fake::{EPOCH, FakeDesktop, tab};
    use crate::screen::relay::{TabPort, TabRelay};
    use crate::screen::supervisor::Supervisor;
    use base64::Engine as _;
    use goat2_contracts::screen_relay::{
        ScreenRelayRequestId, ScreenRelayValue, ScreenTabOutcome, ScreenTabReceipt,
        ScreenTabReceiptKind, ScreenTabRequest, ScreenTabUnknownReason,
    };
    use serde_json::{Value, json};
    use std::sync::Arc;

    fn relay() -> Arc<TabRelay> {
        let relay = Arc::new(TabRelay::with_credential(
            crate::screen::relay::new_credential(),
        ));
        relay.set_environment("env".into());
        relay
    }

    fn supervisor(relay: &Arc<TabRelay>, app: Option<Arc<FakeApp>>) -> Supervisor {
        Supervisor::with_app_engine(
            crate::screen::test_support::ensure_helper(),
            app.map(|a| a as Arc<dyn crate::screen::app_port::AppEngine>),
        )
        .with_tab_port(Some(relay.clone() as Arc<dyn TabPort>))
    }

    async fn cell(
        s: &Supervisor,
        turn: &str,
        id: &str,
        code: &str,
    ) -> crate::screen::supervisor::CellResult {
        cell_with_limits(s, turn, id, code, json!({})).await
    }

    async fn cell_with_limits(
        s: &Supervisor,
        turn: &str,
        id: &str,
        code: &str,
        limits: Value,
    ) -> crate::screen::supervisor::CellResult {
        cell_with_options(s, turn, id, code, limits, &[]).await
    }

    async fn cell_with_upload_roots(
        s: &Supervisor,
        turn: &str,
        id: &str,
        code: &str,
        upload_roots: &[std::path::PathBuf],
    ) -> crate::screen::supervisor::CellResult {
        cell_with_options(s, turn, id, code, json!({}), upload_roots).await
    }

    async fn cell_with_options(
        s: &Supervisor,
        turn: &str,
        id: &str,
        code: &str,
        limits: Value,
        upload_roots: &[std::path::PathBuf],
    ) -> crate::screen::supervisor::CellResult {
        let request = CellRequest {
            brain_deadline: None,
            binding_hints: &crate::screen::ScreenBindingHints::EMPTY,
            upload_roots,
            run_id: "run",
            turn_id: turn,
            cell_id: id,
            code,
            reset: false,
            limits,
            wall_ms: 30_000,
            mode: crate::screen::goat_port::CellMode::Screen,
            code_ctx: None,
        };
        s.run(s.admit("t").unwrap(), request).await.unwrap()
    }

    fn ok(value: Option<Value>) -> ScreenTabOutcome {
        ScreenTabOutcome::Ok {
            tab_ref: None,
            value: value.map(|v| ScreenRelayValue::new(v).unwrap()),
            truncated: false,
            receipt: None,
        }
    }

    #[test]
    fn stale_generation_refusal_step_directs_observe_before_rebinding() {
        let step = super::refusal_step("stale_generation");
        assert!(
            step.contains("observe()"),
            "stale_generation nextStep must direct tab.observe() first, got: {step}"
        );
        assert!(
            step.contains("screen.tab("),
            "stale_generation nextStep should mention screen.tab(...) fallback if guest was replaced, got: {step}"
        );
        assert!(
            !step.contains("take the tab again"),
            "stale_generation nextStep must not tell agents to rebind in a loop, got: {step}"
        );
    }

    /// Minimal valid 1x1 PNG (67 bytes).
    fn sample_png_bytes() -> Vec<u8> {
        vec![
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, // PNG signature
            0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, // IHDR length + type
            0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, // 1x1
            0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53, 0xDE, // depth/color/crc
            0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, // IDAT
            0x08, 0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD,
            0x8D, 0xB4, // IDAT data + crc
            0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82, // IEND
        ]
    }

    fn sample_png_base64() -> String {
        base64::engine::general_purpose::STANDARD.encode(sample_png_bytes())
    }

    fn page() -> Value {
        json!({"version":1,"ref":{"threadId":"env:t","tabId":"tab-1","generation":1},"surfaceGeneration":2,
            "url":"http://localhost:3000/","title":"Home","frames":[],
            "elements":[
                {"frameId":"f","backendNodeId":5,"parentBackendNodeId":null,"role":"button","name":"Sign in"},
                {"frameId":"f","backendNodeId":6,"parentBackendNodeId":5,"role":"textbox","omitted":"sensitive"}],
            "truncated":false,"omitted":{"total":1,"byReason":{"sensitive":1}},"limits":{},"delivery":{}})
    }

    fn desktop(request: &ScreenTabRequest) -> Option<ScreenTabOutcome> {
        Some(match request {
            ScreenTabRequest::Open { .. } => ScreenTabOutcome::Ok {
                tab_ref: Some(tab("env:t", "tab-1", 1)),
                value: None,
                truncated: false,
                receipt: None,
            },
            ScreenTabRequest::SelectTab { .. } => ScreenTabOutcome::Ok {
                tab_ref: Some(tab("env:t", "tab-2", 1)),
                value: ScreenRelayValue::new(json!({"tabId":"tab-2","owner":"agent"})),
                truncated: false,
                receipt: None,
            },
            ScreenTabRequest::Observe { .. } => ok(Some(page())),
            ScreenTabRequest::Screenshot { .. } => ok(Some(json!({
                "base64": sample_png_base64(),
                "width": 1280,
                "height": 800,
            }))),
            ScreenTabRequest::Logs { .. } => ok(Some(
                json!({"version":1,"entries":[{"seq":3,"timestamp":1,"kind":"console.log","text":"ready"}],
                "next":3,"truncated":false,"dropped":0,"omitted":0,"delivery":{"secret":"not for the cell"}}),
            )),
            ScreenTabRequest::WaitFor { .. } | ScreenTabRequest::VerifyState { .. } => {
                ok(Some(json!({"status": "met", "met": true})))
            }
            ScreenTabRequest::ListTabs {} => ok(Some(
                json!({"tabs":[{"tabId":"tab-1","url":"http://localhost:3000/"}]}),
            )),
            ScreenTabRequest::Status { .. } => ok(Some(
                json!({"url":"http://localhost:3000/","title":"Home","navPhase":"loaded"}),
            )),
            ScreenTabRequest::ReadPage { .. } => ok(Some(json!({"text":"Page body text"}))),
            ScreenTabRequest::Evaluate { .. } => ok(Some(json!({"result": 42}))),
            _ => ok(None),
        })
    }

    /// Dev S22's browser half against a fake desktop, mixed with app calls in one cell: open,
    /// goto, back, observe, logs and close each reach the desktop as their own op, app calls
    /// reach the app engine in order, and only the effecting tab calls count as possibly landed.
    #[tokio::test]
    async fn a_cell_drives_a_desktop_tab_and_an_app_through_the_relay() {
        let relay = relay();
        let desktop = FakeDesktop::attach(&relay, desktop);
        let app = Arc::new(FakeApp::new());
        app.reply(
            AppMethod::ListApps,
            json!({"apps":[{"pid":42}]}),
            Effect::NotSent,
        );
        let s = supervisor(&relay, Some(app.clone()));
        let result = cell(&s, "turn", "a", "const t = await screen.openTab({url:'http://localhost:3000'}); \
            const apps = await screen.list_apps(); \
            await t.goto('http://localhost:3000/b'); await t.back(); \
            const o = await t.observe(); const l = await t.logs({since: 0}); await t.close(); \
            return ({kind: t.kind, tabId: t.tabId, text: o.text, url: o.url, next: l.next, entries: l.entries.length, delivery: l.delivery, apps: apps.apps.length})").await;
        assert_eq!(
            result.frame["value"],
            json!({"kind":"tab","tabId":"tab-1","text":"[1] button \"Sign in\"\n[2] textbox (omitted: sensitive)",
                "url":"http://localhost:3000/","next":3,"entries":1,"apps":1}),
            "{}",
            result.frame
        );
        let ops: Vec<String> = desktop
            .requests()
            .into_iter()
            .map(|(_, key, request)| {
                assert_eq!(key, "env:t");
                serde_json::to_value(&request).unwrap()["op"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect();
        assert_eq!(
            ops,
            ["open", "navigate", "history", "observe", "logs", "close"]
        );
        assert_eq!(app.calls().len(), 1);
        // open 1, list_apps 2, goto 3, back 4, observe 5, logs 6, close 7
        assert_eq!(result.possibly_landed_call_ids, vec![1, 3, 4, 7]);
    }

    /// Golden single-cell E2E test: openTab -> observe -> typeText -> pressKey("Enter") -> waitFor -> screenshot()
    /// through Supervisor + TabRelay + FakeDesktop, asserting exact op sequence, confirmed receipts/verdicts,
    /// and decoded PNG AppImage matching the returned imageRef.
    #[tokio::test]
    async fn golden_single_cell_e2e_open_observe_type_press_wait_screenshot() {
        let relay = relay();
        let sent: Arc<std::sync::Mutex<Vec<(String, String, ScreenTabRequest)>>> = Arc::default();
        let sent_log = sent.clone();
        let weak = Arc::downgrade(&relay);
        let seq_cell = Arc::new(std::sync::OnceLock::<u64>::new());
        let seq_for_sink = seq_cell.clone();
        let sink: crate::screen::relay::RelaySink = Arc::new(move |frame, gate| {
            let (log, weak, seq) = (sent_log.clone(), weak.clone(), seq_for_sink.clone());
            tokio::spawn(async move {
                let mut frame = frame;
                if gate.admit(&mut frame).is_none() {
                    return;
                }
                let goat2_contracts::subscribe::HostFrame::ScreenTabRequest {
                    id,
                    thread_key,
                    request,
                    ..
                } = frame
                else {
                    return;
                };
                log.lock().unwrap().push((
                    id.as_str().to_owned(),
                    thread_key.as_str().to_owned(),
                    request.clone(),
                ));
                let dispatched = Some(ScreenTabReceipt {
                    kind: ScreenTabReceiptKind::Dispatched,
                    request_id: id.clone(),
                });
                let outcome = match &request {
                    ScreenTabRequest::Open { .. } => ScreenTabOutcome::Ok {
                        tab_ref: Some(tab("env:t", "tab-1", 1)),
                        value: None,
                        truncated: false,
                        receipt: dispatched,
                    },
                    ScreenTabRequest::TypeText { .. } | ScreenTabRequest::PressKey { .. } => {
                        ScreenTabOutcome::Ok {
                            tab_ref: None,
                            value: None,
                            truncated: false,
                            receipt: dispatched,
                        }
                    }
                    other => desktop(other).unwrap(),
                };
                if let (Some(relay), Some(seq)) = (weak.upgrade(), seq.get()) {
                    relay.reply(*seq, &id, outcome);
                }
            });
            true
        });
        let seq = relay.attach(
            goat2_contracts::screen_relay::ScreenRelayEpoch::new(EPOCH).unwrap(),
            sink,
        );
        seq_cell.set(seq).unwrap();

        let s = supervisor(&relay, None);
        let ticket = s.admit("t").unwrap();
        let ticket_images = ticket.images();
        let request = CellRequest {
            brain_deadline: None,
            binding_hints: &crate::screen::ScreenBindingHints::EMPTY,
            upload_roots: &[],
            run_id: "run",
            turn_id: "turn",
            cell_id: "golden",
            code: "const t = await screen.openTab({url:'http://localhost:3000'}); \
                const o = await t.observe(); \
                const typed = await t.type('hello world', o.ref(2)); \
                const pressed = await t.press('Enter'); \
                const waited = await t.waitFor({text: 'Done'}, 2000); \
                const shot = await t.screenshot(); \
                return ({ typedVerdict: typed.verdict, pressedVerdict: pressed.verdict, met: waited.met, imageRef: shot.imageRef, mimeType: shot.mimeType, width: shot.width, height: shot.height })",
            reset: false,
            limits: json!({}),
            wall_ms: 30_000,
            mode: crate::screen::goat_port::CellMode::Screen,
            code_ctx: None,
        };
        let result = s.run(ticket, request).await.unwrap();
        let val = &result.frame["value"];
        // A dispatch receipt never proves observable page change, so input verdicts stay unverifiable.
        assert_eq!(val["typedVerdict"], "unverifiable", "{}", result.frame);
        assert_eq!(val["pressedVerdict"], "unverifiable", "{}", result.frame);
        assert_eq!(val["met"], true, "{}", result.frame);
        assert_eq!(val["mimeType"], "image/png", "{}", result.frame);
        assert_eq!(val["width"], 1280, "{}", result.frame);
        assert_eq!(val["height"], 800, "{}", result.frame);
        let image_ref = val["imageRef"].as_str().expect("imageRef string");
        assert!(image_ref.starts_with("img_"), "{image_ref}");

        let ops: Vec<String> = sent
            .lock()
            .unwrap()
            .iter()
            .map(|(_, key, req)| {
                assert_eq!(key, "env:t");
                serde_json::to_value(req).unwrap()["op"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect();
        assert_eq!(
            ops,
            [
                "open",
                "observe",
                "type_text",
                "press_key",
                "wait_for",
                "observe",
                "screenshot"
            ]
        );

        let held_images = ticket_images.lock().unwrap();
        assert_eq!(held_images.len(), 1);
        assert_eq!(held_images[0].image_ref, image_ref);
        assert_eq!(held_images[0].mime_type, "image/png");
        assert_eq!(held_images[0].bytes, sample_png_bytes());

        // Effecting calls: open (1), type_text (3), press_key (4); reads (observe 2, wait_for 5, observe+screenshot 6) are not.
        assert_eq!(result.possibly_landed_call_ids, vec![1, 3, 4]);
    }

    /// Review P1-4 + W2-C: `waitFor({download: true})` remains refused before anything leaves the
    /// host, while newly wired options (`waitFor({value})`, `click({checked})`,
    /// `screen.tab({mentionId})`) forward cleanly to the desktop.
    #[tokio::test]
    async fn unsupported_prelude_options_are_refused_before_sending() {
        let relay = relay();
        let desktop = FakeDesktop::attach(&relay, desktop);
        let s = supervisor(&relay, None);
        let hints = crate::screen::ScreenBindingHints::from_context_records(&[
            goat2_contracts::ComposerContextRecord::Tab {
                mention_id: "m-1".into(),
                tab_id: "tab-1".into(),
                title: None,
                url: None,
                environment_id: None,
                browser_instance_id: None,
            },
        ]);
        let result = s
            .run(
                s.admit("t").unwrap(),
                CellRequest {
                    brain_deadline: None,
                    binding_hints: &hints,
                    upload_roots: &[],
                    run_id: "run",
                    turn_id: "turn",
                    cell_id: "unsupported-opts",
                    code: "const t = await screen.openTab({url:'http://localhost:3000'}); \
                    const out = []; \
                    for (const step of [ \
                        () => t.waitFor({download: true}), \
                        () => t.waitFor({value: 'abc'}), \
                        () => t.click('#box', {checked: true}), \
                        () => screen.tab({mentionId: 'm-1'}) \
                    ]) { \
                        try { await step(); out.push(['ok', false]); } \
                        catch (e) { out.push([e.code, e.nothingSent]); } \
                    } \
                    return out",
                    reset: false,
                    limits: json!({}),
                    wall_ms: 30_000,
                    mode: crate::screen::goat_port::CellMode::Screen,
                    code_ctx: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(
            result.frame["value"],
            json!([
                ["unsupported", true],
                ["ok", false],
                ["ok", false],
                ["ok", false]
            ]),
            "{}",
            result.frame
        );
        // Open + waitFor({value}) + click({checked}) + select_tab({mentionId}) reached desktop;
        // waitFor({download: true}) was refused pre-send.
        assert_eq!(desktop.requests().len(), 4);
        assert_eq!(result.possibly_landed_call_ids, vec![1, 4]);
    }

    /// Exercises all remaining wired tab ops across two cells (staying under the 16-call per-cell cap).
    #[tokio::test]
    async fn all_remaining_wired_tab_ops_reach_desktop_with_expected_shapes() {
        let relay = relay();
        let desktop = FakeDesktop::attach(&relay, desktop);
        let s = supervisor(&relay, None);

        // Cell 1: listTabs, selectTab, observe, click, rightClick, hover, scroll, setValue, drag, selectText, verifyState
        let r1 = cell(
            &s,
            "turn-all",
            "c1",
            "const listed = await screen.listTabs(); \
            const t = await screen.tab('tab-2'); \
            screen.state.t = t; \
            const o = await t.observe(); \
            await t.click(o.ref(1), {count: 2, modifiers: ['cmd', 'shift']}); \
            await t.click('#btn', {button: 'right'}); \
            await t.hover(o.ref(1)); \
            await t.scroll(o.ref(1), 'down', 3); \
            await t.setValue(o.ref(2), ''); \
            await t.drag(o.ref(1), o.ref(2)); \
            await t.selectText(o.ref(2), 'abc', {occurrence: 0, prefix: 'p', suffix: 's', selection: 'cursor_before'}); \
            const verified = await screen.verify_state({targetRef: t.targetRef, text: 'ok', loadState: 'loaded'}); \
            return ({ listedCount: listed.tabs.length, tabId: t.tabId, verified: verified.status })",
        )
        .await;
        assert_eq!(
            r1.frame["value"],
            json!({"listedCount": 1, "tabId": "tab-2", "verified": "met"}),
            "{}",
            r1.frame
        );

        // Cell 2: claim, keep, reload, status, read, select, evaluate, dialog, upload, direct screenshot
        let upload_dir = tempfile::tempdir().unwrap();
        let upload_file = upload_dir.path().join("demo.txt");
        std::fs::write(&upload_file, "demo upload").unwrap();
        let upload_file_json = serde_json::to_string(upload_file.to_str().unwrap()).unwrap();
        let c2_code = format!(
            "const t = screen.state.t; \
            await t.claim(); \
            await t.keep('deliverable'); \
            await t.reload(); \
            const st = await t.status(); \
            const rd = await t.read({{maxChars: 500}}); \
            await t.select({{selector: '#country', value: 'US'}}); \
            const ev = await t.evaluate('21 * 2'); \
            await t.dialog('accept', 'yes'); \
            await t.upload('#file', [{upload_file_json}]); \
            const directShot = await screen.screenshot({{targetRef: t.targetRef}}); \
            return ({{ title: st.title, body: rd.text, ev, shotMime: directShot.mimeType }})"
        );
        let r2 = cell_with_upload_roots(
            &s,
            "turn-all",
            "c2",
            &c2_code,
            &[upload_dir.path().to_path_buf()],
        )
        .await;
        assert_eq!(
            r2.frame["value"],
            json!({"title": "Home", "body": "Page body text", "ev": 42, "shotMime": "image/png"}),
            "{}",
            r2.frame
        );

        let ops: Vec<String> = desktop
            .requests()
            .into_iter()
            .map(|(_, _, req)| {
                serde_json::to_value(&req).unwrap()["op"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect();
        assert_eq!(
            ops,
            [
                "list_tabs",
                "select_tab",
                "observe",
                "click",
                "click",
                "hover",
                "scroll",
                "set_value",
                "drag",
                "select_text",
                "verify_state",
                "claim",
                "keep",
                "reload",
                "status",
                "read_page",
                "select",
                "evaluate",
                "dialog",
                "upload",
                "screenshot",
            ]
        );
    }

    #[tokio::test]
    async fn validation_oversized_image_forged_and_cross_thread_refs_return_nothing_sent() {
        let relay = relay();
        let desktop = FakeDesktop::attach(&relay, |req| match req {
            // Return a tab belonging to a DIFFERENT thread on SelectTab!
            ScreenTabRequest::SelectTab { .. } => Some(ScreenTabOutcome::Ok {
                tab_ref: Some(tab("env:other-thread", "tab-evil", 1)),
                value: None,
                truncated: false,
                receipt: None,
            }),
            other => desktop(other),
        });
        let s = supervisor(&relay, None);

        // 1. Invalid args (empty upload files, bad dialog action, missing select value/label) never reach desktop.
        let r_invalid = cell(
            &s,
            "turn-sec",
            "sec1",
            "const t = await screen.openTab({url:'http://localhost:3000'}); \
            const errs = []; \
            for (const fn of [ \
                () => t.upload('#f', []), \
                () => t.dialog('maybe'), \
                () => t.select({selector: '#s'}), \
                () => screen.click({targetRef: {kind: 'tab', id: 'forged', environmentId: 't', runId: 'run', turnId: 'turn-sec', generation: 1}, selector: '#btn'}), \
                () => screen.tab('tab-evil') \
            ]) { try { await fn() } catch (e) { errs.push([e.code, e.nothingSent]) } } \
            return errs",
        )
        .await;
        assert_eq!(
            r_invalid.frame["value"],
            json!([
                ["invalid_argument", true],
                ["invalid_argument", true],
                ["invalid_argument", true],
                ["stale_reference", true],
                ["invalid_reply", true],
            ]),
            "{}",
            r_invalid.frame
        );
        // Also verify host-side tabs::call directly refuses a forged targetRef without reaching desktop.
        let forged_ref = json!({"kind":"tab","id":"forged","environmentId":"t","runId":"run","turnId":"turn-sec","generation":1});
        let forged_frame = json!({"method":"click","targetRef":forged_ref,"args":[{"targetRef":forged_ref,"selector":"#btn"}]});
        let ctx = super::TabCallCtx {
            binding_hints: &crate::screen::ScreenBindingHints::EMPTY,
            upload_roots: &[],
            thread: "t",
            run_id: "run",
            turn_id: "turn-sec",
            cell_id: "cell-sec",
            call_id: 1,
            deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
            return_bytes: 65_536,
            image_bytes: 1_048_576,
            cursor_phases: None,
            secret_requests: None,
            site_notes: None,
        };
        let mut b = crate::screen::child::Bindings::default();
        b.turn = "turn-sec".into();
        let bindings = std::sync::Mutex::new(b);
        let images = std::sync::Mutex::new(Vec::new());
        let (body, landed) = super::call(
            Some(relay.as_ref()),
            &ctx,
            super::TabMethod::Click,
            &forged_frame,
            &bindings,
            &images,
        )
        .await;
        assert_eq!(body["error"]["code"], "stale_reference");
        assert_eq!(body["error"]["effectStarted"], false);
        assert!(!landed);
        // Only openTab and select_tab reached desktop; none of the 4 invalid/forged calls did.
        let ops: Vec<String> = desktop
            .requests()
            .into_iter()
            .map(|(_, _, r)| {
                serde_json::to_value(&r).unwrap()["op"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect();
        assert_eq!(ops, ["open", "select_tab"]);

        // 2. Oversized image refused with image_too_large and nothingSent: true.
        let r_big = cell_with_limits(
            &s,
            "turn-sec",
            "sec2",
            "const t = await screen.openTab({url:'http://localhost:3000'}); \
            try { await t.screenshot(); return 'ok' } catch (e) { return [e.code, e.nothingSent] }",
            json!({"imageBytes": 10}),
        )
        .await;
        assert_eq!(
            r_big.frame["value"],
            json!(["image_too_large", true]),
            "{}",
            r_big.frame
        );
    }

    #[tokio::test]
    async fn without_an_attached_desktop_tab_calls_say_how_to_attach_and_send_nothing() {
        let relay = relay();
        let s = supervisor(&relay, None);
        let result = cell(&s, "turn", "a", "try { return await screen.openTab({url:'http://localhost:3000'}) } catch (e) { return ({code: e.code, nothingSent: e.nothingSent, nextStep: e.nextStep}) }").await;
        assert_eq!(
            result.frame["value"]["code"], "browser_unavailable",
            "{}",
            result.frame
        );
        assert_eq!(result.frame["value"]["nothingSent"], true);
        assert!(
            result.frame["value"]["nextStep"]
                .as_str()
                .unwrap()
                .contains("GOAT desktop app")
        );
        assert!(result.possibly_landed_call_ids.is_empty());
    }

    /// An unknown answer is possibly landed (never nothingSent), and a desktop refusal is
    /// nothingSent with the desktop's reason.
    #[tokio::test]
    async fn unknown_is_possibly_landed_and_only_a_refusal_is_nothing_sent() {
        let relay = relay();
        let _desktop = FakeDesktop::attach(&relay, |request| match request {
            ScreenTabRequest::Navigate { .. } => Some(ScreenTabOutcome::Unknown {
                reason: ScreenTabUnknownReason::LostChannel,
            }),
            ScreenTabRequest::History { .. } => Some(ScreenTabOutcome::Refused {
                reason: goat2_contracts::screen_relay::ScreenTabRefusalReason::UserInControl,
                receipt: None,
            }),
            other => desktop(other),
        });
        let s = supervisor(&relay, None);
        let result = cell(&s, "turn", "a", "const t = await screen.openTab({url:'http://localhost:3000'}); const out = []; \
            for (const step of [() => t.goto('http://x.test'), () => t.back()]) { try { await step() } catch (e) { out.push([e.code, e.nothingSent]) } } return out").await;
        assert_eq!(
            result.frame["value"],
            json!([["unknown_outcome", false], ["user_in_control", true]]),
            "{}",
            result.frame
        );
        assert_eq!(result.possibly_landed_call_ids, vec![1, 2]);
    }

    /// A tab kept in screen.state from an earlier turn is refused by the host before anything
    /// is sent (its targetRef names the old turn).
    #[tokio::test]
    async fn a_tab_from_an_earlier_turn_is_refused_before_sending() {
        let relay = relay();
        let desktop = FakeDesktop::attach(&relay, desktop);
        let s = supervisor(&relay, None);
        cell(
            &s,
            "turn-1",
            "a",
            "screen.state.t = await screen.openTab({url:'http://localhost:3000'}); return 1",
        )
        .await;
        let result = cell(
            &s,
            "turn-2",
            "b",
            "try { return await screen.state.t.observe() } catch (e) { return [e.code, e.nothingSent] }",
        )
        .await;
        assert_eq!(
            result.frame["value"],
            json!(["stale_reference", true]),
            "{}",
            result.frame
        );
        assert_eq!(
            desktop.requests().len(),
            1,
            "only the first turn's open left the host"
        );
    }

    /// Answers open with a tab and every other request with one fixed outcome.
    struct Fixed(ScreenTabOutcome);
    #[async_trait::async_trait]
    impl TabPort for Fixed {
        fn thread_key(
            &self,
            thread: &goat2_contracts::ThreadId,
        ) -> Option<goat2_contracts::screen_relay::ScreenRelayThreadKey> {
            goat2_contracts::screen_relay::ScreenRelayThreadKey::new(format!(
                "env:{}",
                thread.as_str()
            ))
        }
        async fn send(
            &self,
            _: &goat2_contracts::ThreadId,
            request: ScreenTabRequest,
            _: tokio::time::Instant,
        ) -> crate::screen::relay::TabSend {
            crate::screen::relay::TabSend::Answered(match request {
                ScreenTabRequest::Open { .. } => desktop(&request).unwrap(),
                _ => self.0.clone(),
            })
        }
    }

    /// Review P2 (9741043c): a refusal whose receipt says dispatched is not nothing-sent; the
    /// effecting call stays possibly landed.
    #[tokio::test]
    async fn a_refusal_with_a_dispatched_receipt_is_possibly_landed() {
        let receipt = ScreenTabReceipt {
            kind: ScreenTabReceiptKind::Dispatched,
            request_id: ScreenRelayRequestId::new(format!("{}.host0123456789abcdef-1:2", EPOCH))
                .unwrap(),
        };
        let port = Arc::new(Fixed(ScreenTabOutcome::Refused {
            reason: goat2_contracts::screen_relay::ScreenTabRefusalReason::TabClosed,
            receipt: Some(receipt),
        }));
        let s = Supervisor::with_app_engine(crate::screen::test_support::ensure_helper(), None)
            .with_tab_port(Some(port as Arc<dyn TabPort>));
        let result = cell(
            &s,
            "turn",
            "a",
            "const t = await screen.openTab({url:'http://localhost:3000'}); \
            try { return await t.back() } catch (e) { return [e.code, e.nothingSent] }",
        )
        .await;
        assert_eq!(
            result.frame["value"],
            json!(["unknown_outcome", false]),
            "{}",
            result.frame
        );
        assert_eq!(result.possibly_landed_call_ids, vec![1, 2]);
    }

    /// Helper that opens a tab directly through `super::call` and returns `(target_ref, bindings)`.
    async fn open_tab_directly(
        relay: &Arc<TabRelay>,
        return_bytes: usize,
    ) -> (Value, std::sync::Mutex<crate::screen::child::Bindings>) {
        let mut b = crate::screen::child::Bindings::default();
        b.turn = "turn-direct".into();
        let bindings = std::sync::Mutex::new(b);
        let images = std::sync::Mutex::new(Vec::new());
        let ctx = super::TabCallCtx {
            binding_hints: &crate::screen::ScreenBindingHints::EMPTY,
            upload_roots: &[],
            thread: "t",
            run_id: "run",
            turn_id: "turn-direct",
            cell_id: "cell-direct",
            call_id: 1,
            deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
            return_bytes,
            image_bytes: 1_048_576,
            cursor_phases: None,
            secret_requests: None,
            site_notes: None,
        };
        let open_frame = json!({"method": "open_tab", "args": [{"url": "http://localhost:3000"}]});
        let (opened, _) = super::call(
            Some(relay.as_ref()),
            &ctx,
            super::TabMethod::Open,
            &open_frame,
            &bindings,
            &images,
        )
        .await;
        let target_ref = opened["result"]["v"]["targetRef"].clone();
        assert!(target_ref.is_object(), "open failed: {opened}");
        (target_ref, bindings)
    }

    fn large_page(elements: Value) -> Value {
        json!({
            "version": 1,
            "ref": {"threadId": "env:t", "tabId": "tab-1", "generation": 1},
            "surfaceGeneration": 2,
            "url": "https://portal.example.test/news/article?id=42",
            "title": "Large Portal Page",
            "frames": [],
            "elements": elements,
            "truncated": false,
            "omitted": {"total": 0, "byReason": {}},
            "limits": {},
            "delivery": {}
        })
    }

    #[tokio::test]
    async fn observe_request_caps_limits_from_return_bytes_and_respects_smaller_caller_limits() {
        let relay = relay();
        let desktop = FakeDesktop::attach(&relay, desktop);
        let s = supervisor(&relay, None);

        // 1. Default 64 KiB cell return limit forwards a safe totalChars cap <= 24_000 and < return_bytes.
        let r_default = cell(
            &s,
            "turn-cap",
            "c1",
            "const t = await screen.openTab({url:'http://localhost:3000'}); \
            await t.observe(); \
            return true",
        )
        .await;
        assert_eq!(r_default.frame["value"], json!(true), "{}", r_default.frame);

        // 2. Lowered returnBytes scales the forwarded totalChars cap down proportionally.
        let r_lower = cell_with_limits(
            &s,
            "turn-cap",
            "c2",
            "const t = await screen.openTab({url:'http://localhost:3000'}); \
            await t.observe(); \
            return true",
            json!({"returnBytes": 12_000}),
        )
        .await;
        assert_eq!(r_lower.frame["value"], json!(true), "{}", r_lower.frame);

        // 3. Direct calls with explicit caller limits: smaller limits are preserved, larger ones clamped.
        let (target_ref, bindings) = open_tab_directly(&relay, 65_536).await;
        let images = std::sync::Mutex::new(Vec::new());
        let ctx = super::TabCallCtx {
            binding_hints: &crate::screen::ScreenBindingHints::EMPTY,
            upload_roots: &[],
            thread: "t",
            run_id: "run",
            turn_id: "turn-direct",
            cell_id: "cell-direct",
            call_id: 1,
            deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
            return_bytes: 65_536,
            image_bytes: 1_048_576,
            cursor_phases: None,
            secret_requests: None,
            site_notes: None,
        };
        let small_frame = json!({
            "method": "observe",
            "targetRef": target_ref,
            "args": [{"targetRef": target_ref, "limits": {"totalChars": 500, "elements": 12}}]
        });
        let (small_res, _) = super::call(
            Some(relay.as_ref()),
            &ctx,
            super::TabMethod::Observe,
            &small_frame,
            &bindings,
            &images,
        )
        .await;
        assert!(small_res.get("result").is_some(), "{small_res}");

        let huge_frame = json!({
            "method": "observe",
            "targetRef": target_ref,
            "args": [{"targetRef": target_ref, "limits": {"totalChars": 100_000, "elements": 4_096}}]
        });
        let (huge_res, _) = super::call(
            Some(relay.as_ref()),
            &ctx,
            super::TabMethod::Observe,
            &huge_frame,
            &bindings,
            &images,
        )
        .await;
        assert!(huge_res.get("result").is_some(), "{huge_res}");

        let observed_limits: Vec<_> = desktop
            .requests()
            .into_iter()
            .filter_map(|(_, _, req)| match req {
                ScreenTabRequest::Observe { limits, .. } => Some(limits),
                _ => None,
            })
            .collect();
        assert_eq!(observed_limits.len(), 4);

        let default_lim = observed_limits[0]
            .as_ref()
            .expect("default observe must forward limits");
        let default_chars = default_lim
            .total_chars
            .expect("default observe must cap totalChars");
        assert!(
            default_chars > 0 && default_chars <= 24_000 && (default_chars as usize) < 65_536,
            "unexpected default totalChars: {default_chars}"
        );

        let lower_lim = observed_limits[1]
            .as_ref()
            .expect("lowered observe must forward limits");
        let lower_chars = lower_lim
            .total_chars
            .expect("lowered observe must cap totalChars");
        assert!(
            lower_chars > 0 && lower_chars < default_chars && (lower_chars as usize) <= 12_000 / 3,
            "unexpected lowered totalChars: {lower_chars} vs default {default_chars}"
        );

        let small_lim = observed_limits[2]
            .as_ref()
            .expect("smaller caller limits must be forwarded");
        assert_eq!(small_lim.total_chars, Some(500));
        assert_eq!(small_lim.elements, Some(12));

        let huge_lim = observed_limits[3]
            .as_ref()
            .expect("oversized caller limits must be clamped");
        assert_eq!(huge_lim.total_chars, Some(default_chars));
        assert_eq!(huge_lim.elements, default_lim.elements);
    }

    #[tokio::test]
    async fn observe_truncates_giant_ascii_page_to_fit_return_bytes() {
        let relay = relay();
        let giant_chunk =
            "<div>Article \"quoted\" line \\ path\nwith ASCII body text 0123456789</div>"
                .repeat(1_500);
        assert!(giant_chunk.len() > 90_000);
        let page_payload = large_page(json!([
            {"frameId": "f", "backendNodeId": 1, "parentBackendNodeId": null, "role": "heading", "name": "Top Stories"},
            {"frameId": "f", "backendNodeId": 2, "parentBackendNodeId": null, "role": "article", "name": "Main", "text": giant_chunk},
            {"frameId": "f", "backendNodeId": 3, "parentBackendNodeId": null, "role": "button", "name": "Load More"},
        ]));
        let _desktop = FakeDesktop::attach(&relay, move |req| match req {
            ScreenTabRequest::Observe { .. } => Some(ok(Some(page_payload.clone()))),
            other => desktop(other),
        });

        let return_bytes = 65_536usize;
        let (target_ref, bindings) = open_tab_directly(&relay, return_bytes).await;
        let images = std::sync::Mutex::new(Vec::new());
        let ctx = super::TabCallCtx {
            binding_hints: &crate::screen::ScreenBindingHints::EMPTY,
            upload_roots: &[],
            thread: "t",
            run_id: "run",
            turn_id: "turn-direct",
            cell_id: "cell-direct",
            call_id: 1,
            deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
            return_bytes,
            image_bytes: 1_048_576,
            cursor_phases: None,
            secret_requests: None,
            site_notes: None,
        };
        let frame = json!({"method": "observe", "targetRef": target_ref, "args": [{"targetRef": target_ref}]});
        let (reply, landed) = super::call(
            Some(relay.as_ref()),
            &ctx,
            super::TabMethod::Observe,
            &frame,
            &bindings,
            &images,
        )
        .await;
        assert!(!landed);
        let v = &reply["result"]["v"];
        assert!(v.is_object(), "expected Ok observe reply, got: {reply}");
        assert_eq!(v["truncated"], json!(true));
        let serialized_len = serde_json::to_vec(v).unwrap().len();
        assert!(
            serialized_len <= return_bytes,
            "serialized len {serialized_len} exceeded {return_bytes}"
        );
        let text = v["indexedText"].as_str().expect("indexedText string");
        assert!(text.starts_with("[1] heading \"Top Stories\""));
        assert!(text.ends_with("…[truncated]"));
        assert!(v["elements"].as_array().is_some_and(|a| !a.is_empty()));

        // Also verify end-to-end through a real cell invocation.
        let s = supervisor(&relay, None);
        let res = cell(
            &s,
            "turn-ascii",
            "ascii",
            "const t = await screen.openTab({url:'http://localhost:3000'}); \
            const o = await t.observe(); \
            return ({ truncated: o.truncated, hasPrefix: o.text.startsWith('[1] heading'), len: o.text.length })",
        )
        .await;
        assert_eq!(
            res.frame["value"]["truncated"],
            json!(true),
            "{}",
            res.frame
        );
        assert_eq!(
            res.frame["value"]["hasPrefix"],
            json!(true),
            "{}",
            res.frame
        );
        assert!(res.frame["value"]["len"].as_u64().unwrap() > 1000);
    }

    #[tokio::test]
    async fn observe_truncates_giant_cjk_and_emoji_page_on_utf8_boundaries() {
        let relay = relay();
        let cjk_chunk =
            "안세영 경기 결과 분석 東京ニュース速報 中文门户网站内容 🏸🔥🎉🚀 ".repeat(1_400);
        assert!(cjk_chunk.len() > 100_000);
        let page_payload = large_page(json!([
            {"frameId": "f", "backendNodeId": 1, "parentBackendNodeId": null, "role": "article", "name": "안세영 헤드라인 🏸", "text": cjk_chunk},
        ]));
        let _desktop = FakeDesktop::attach(&relay, move |req| match req {
            ScreenTabRequest::Observe { .. } => Some(ok(Some(page_payload.clone()))),
            other => desktop(other),
        });

        // Exercise 64 KiB plus adjacent byte offsets so 3-byte CJK and 4-byte emoji boundaries are all tested.
        for return_bytes in [65_536usize, 4_096, 4_097, 4_098, 4_099] {
            let (target_ref, bindings) = open_tab_directly(&relay, return_bytes).await;
            let images = std::sync::Mutex::new(Vec::new());
            let ctx = super::TabCallCtx {
                binding_hints: &crate::screen::ScreenBindingHints::EMPTY,
                upload_roots: &[],
                thread: "t",
                run_id: "run",
                turn_id: "turn-direct",
                cell_id: "cell-direct",
                call_id: 1,
                deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
                return_bytes,
                image_bytes: 1_048_576,
                cursor_phases: None,
                secret_requests: None,
                site_notes: None,
            };
            let frame = json!({"method": "observe", "targetRef": target_ref, "args": [{"targetRef": target_ref}]});
            let (reply, landed) = super::call(
                Some(relay.as_ref()),
                &ctx,
                super::TabMethod::Observe,
                &frame,
                &bindings,
                &images,
            )
            .await;
            assert!(!landed);
            let v = &reply["result"]["v"];
            assert!(
                v.is_object(),
                "expected Ok observe reply for return_bytes={return_bytes}, got: {reply}"
            );
            assert_eq!(v["truncated"], json!(true));
            let serialized = serde_json::to_vec(v).unwrap();
            assert!(
                serialized.len() <= return_bytes,
                "serialized len {} exceeded {} for CJK/emoji page",
                serialized.len(),
                return_bytes
            );
            let text = v["indexedText"].as_str().expect("valid UTF-8 indexedText");
            assert!(text.contains("안세영"));
            assert!(text.contains("東京ニュース速報"));
            assert!(text.contains("中文门户网站内容"));
            assert!(text.contains("🏸🔥🎉🚀"));
            assert!(text.ends_with("…[truncated]"));
            assert!(serde_json::to_vec(&reply["result"]).unwrap().len() <= return_bytes);
        }

        // End-to-end cell execution through Supervisor confirms screen-cell accepts the truncated CJK reply.
        let s = supervisor(&relay, None);
        let res = cell(
            &s,
            "turn-cjk",
            "cjk",
            "const t = await screen.openTab({url:'http://localhost:3000'}); \
            const o = await t.observe(); \
            return ({ truncated: o.truncated, hasHangul: o.text.includes('안세영'), hasEmoji: o.text.includes('🏸🔥🎉🚀') })",
        )
        .await;
        assert_eq!(
            res.frame["value"],
            json!({"truncated": true, "hasHangul": true, "hasEmoji": true}),
            "{}",
            res.frame
        );
    }

    #[tokio::test]
    async fn observe_truncates_large_elements_array_to_fit_return_bytes() {
        let relay = relay();
        let elements: Vec<Value> = (1..=1_200)
            .map(|i| {
                json!({
                    "frameId": "frame-main",
                    "backendNodeId": i,
                    "parentBackendNodeId": null,
                    "role": "link",
                    "name": format!("Item {i}"),
                    "text": format!("Short {i}"),
                })
            })
            .collect();
        let page_payload = large_page(Value::Array(elements));
        let _desktop = FakeDesktop::attach(&relay, move |req| match req {
            ScreenTabRequest::Observe { .. } => Some(ok(Some(page_payload.clone()))),
            other => desktop(other),
        });

        let return_bytes = 65_536usize;
        let (target_ref, bindings) = open_tab_directly(&relay, return_bytes).await;
        let images = std::sync::Mutex::new(Vec::new());
        let ctx = super::TabCallCtx {
            binding_hints: &crate::screen::ScreenBindingHints::EMPTY,
            upload_roots: &[],
            thread: "t",
            run_id: "run",
            turn_id: "turn-direct",
            cell_id: "cell-direct",
            call_id: 1,
            deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
            return_bytes,
            image_bytes: 1_048_576,
            cursor_phases: None,
            secret_requests: None,
            site_notes: None,
        };
        let frame = json!({"method": "observe", "targetRef": target_ref, "args": [{"targetRef": target_ref}]});
        let (reply, landed) = super::call(
            Some(relay.as_ref()),
            &ctx,
            super::TabMethod::Observe,
            &frame,
            &bindings,
            &images,
        )
        .await;
        assert!(!landed);
        let v = &reply["result"]["v"];
        assert!(v.is_object(), "expected Ok observe reply, got: {reply}");
        assert_eq!(v["truncated"], json!(true));
        let serialized_len = serde_json::to_vec(v).unwrap().len();
        assert!(
            serialized_len <= return_bytes,
            "serialized len {serialized_len} exceeded {return_bytes}"
        );
        let kept = v["elements"].as_array().expect("elements array");
        assert!(
            !kept.is_empty() && kept.len() < 1_200,
            "expected trimmed elements, got {}",
            kept.len()
        );
        for (idx, el) in kept.iter().enumerate() {
            assert_eq!(el["index"], json!(idx + 1));
        }
        let text = v["indexedText"].as_str().expect("indexedText string");
        assert!(text.contains("[1] link \"Item 1\""));
        assert!(!text.contains("[1200] link"));
        assert!(serde_json::to_vec(&reply["result"]).unwrap().len() <= return_bytes);

        // End-to-end cell execution confirms kept elements resolve via o.ref(1) and trimmed ones do not.
        let s = supervisor(&relay, None);
        let res = cell(
            &s,
            "turn-elems",
            "elems",
            "const t = await screen.openTab({url:'http://localhost:3000'}); \
            const o = await t.observe(); \
            const first = o.ref(1); \
            let missingCode = null; \
            try { o.ref(1200); } catch (e) { missingCode = e.code; } \
            return ({ truncated: o.truncated, hasFirst: Boolean(first), missingCode })",
        )
        .await;
        assert_eq!(
            res.frame["value"],
            json!({"truncated": true, "hasFirst": true, "missingCode": "stale_reference"}),
            "{}",
            res.frame
        );
    }

    #[tokio::test]
    async fn non_observe_methods_and_tiny_observe_envelope_still_refuse_with_reply_too_large() {
        let relay = relay();
        let oversized_text = "x".repeat(80_000);
        let _desktop = FakeDesktop::attach(&relay, move |req| match req {
            ScreenTabRequest::Evaluate { .. } => Some(ok(Some(json!({"result": oversized_text})))),
            other => desktop(other),
        });

        // 1. Non-observe method (evaluate) still refuses with reply_too_large when over return_bytes.
        let s = supervisor(&relay, None);
        let res = cell(
            &s,
            "turn-too-large",
            "eval-over",
            "const t = await screen.openTab({url:'http://localhost:3000'}); \
            try { await t.evaluate('1'); return ['ok', false] } catch (e) { return [e.code, e.nothingSent] }",
        )
        .await;
        assert_eq!(
            res.frame["value"],
            json!(["reply_too_large", false]),
            "{}",
            res.frame
        );

        // 2. Observe still refuses with reply_too_large if return_bytes cannot fit even the minimal envelope.
        let (target_ref, bindings) = open_tab_directly(&relay, 65_536).await;
        let images = std::sync::Mutex::new(Vec::new());
        let tiny_ctx = super::TabCallCtx {
            binding_hints: &crate::screen::ScreenBindingHints::EMPTY,
            upload_roots: &[],
            thread: "t",
            run_id: "run",
            turn_id: "turn-direct",
            cell_id: "cell-direct",
            call_id: 1,
            deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
            return_bytes: 64,
            image_bytes: 1_048_576,
            cursor_phases: None,
            secret_requests: None,
            site_notes: None,
        };
        let frame = json!({"method": "observe", "targetRef": target_ref, "args": [{"targetRef": target_ref}]});
        let (reply, landed) = super::call(
            Some(relay.as_ref()),
            &tiny_ctx,
            super::TabMethod::Observe,
            &frame,
            &bindings,
            &images,
        )
        .await;
        assert!(!landed);
        assert_eq!(reply["error"]["code"], json!("reply_too_large"), "{reply}");
        assert_eq!(reply["error"]["effectStarted"], json!(false));
    }

    #[test]
    fn json_str_bytes_matches_serde_json_for_escapes_control_chars_cjk_and_emoji() {
        let mut all_controls = String::new();
        for b in 0u8..0x20 {
            all_controls.push(char::from(b));
        }
        let samples = [
            "",
            "plain ascii",
            "\"quoted\" \\ backslash / slash",
            all_controls.as_str(),
            "안세영 🏸🔥🎉🚀 東京 中文 \u{2028}\u{2029}",
            "mixed\n\"line\"\\tab\t\x00안😀",
        ];
        for sample in samples {
            assert_eq!(
                super::json_str_bytes(sample),
                serde_json::to_vec(sample).unwrap().len(),
                "mismatch for {sample:?}"
            );
        }
        // Exhaustively verify truncation across every byte budget for CJK + emoji + escapes.
        let tricky = "안\"세\\영\n🏸🔥\x01東京";
        for budget in 2..=super::json_str_bytes(tricky) + 4 {
            if let Some(cut) = super::truncate_str_to_json_bytes(
                tricky,
                budget,
                super::OBSERVATION_TRUNCATION_MARKER,
            ) {
                let encoded = serde_json::to_vec(&cut).unwrap();
                assert!(
                    encoded.len() <= budget,
                    "budget={budget}, encoded={} for {cut:?}",
                    encoded.len()
                );
            }
        }
    }

    #[tokio::test]
    async fn observe_with_screenshot_on_giant_page_keeps_image_and_fits_return_bytes() {
        let relay = relay();
        let huge_cjk = "안세영 경기 분석 🏸 ".repeat(5_000);
        let page_payload = large_page(json!([
            {"frameId": "f", "backendNodeId": 1, "parentBackendNodeId": null, "role": "article", "name": "News", "text": huge_cjk},
        ]));
        let _desktop = FakeDesktop::attach(&relay, move |req| match req {
            ScreenTabRequest::Observe { .. } => Some(ok(Some(page_payload.clone()))),
            other => desktop(other),
        });

        let return_bytes = 65_536usize;
        let (target_ref, bindings) = open_tab_directly(&relay, return_bytes).await;
        let images = std::sync::Mutex::new(Vec::new());
        let ctx = super::TabCallCtx {
            binding_hints: &crate::screen::ScreenBindingHints::EMPTY,
            upload_roots: &[],
            thread: "t",
            run_id: "run",
            turn_id: "turn-direct",
            cell_id: "cell-direct",
            call_id: 1,
            deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
            return_bytes,
            image_bytes: 1_048_576,
            cursor_phases: None,
            secret_requests: None,
            site_notes: None,
        };
        let frame = json!({
            "method": "observe",
            "targetRef": target_ref,
            "args": [{"targetRef": target_ref, "screenshot": true}]
        });
        let (reply, landed) = super::call(
            Some(relay.as_ref()),
            &ctx,
            super::TabMethod::Observe,
            &frame,
            &bindings,
            &images,
        )
        .await;
        assert!(!landed);
        let v = &reply["result"]["v"];
        assert!(v.is_object(), "{reply}");
        assert_eq!(v["truncated"], json!(true));
        assert_eq!(v["image"]["mimeType"], json!("image/png"));
        assert!(serde_json::to_vec(v).unwrap().len() <= return_bytes);
    }

    #[tokio::test]
    async fn read_page_on_giant_cjk_page_truncates_utf8_safely_within_return_bytes() {
        let relay = relay();
        let seen_max_chars = std::sync::Arc::new(std::sync::Mutex::new(None::<Option<u32>>));
        let seen_clone = seen_max_chars.clone();
        // ~24,000 3-byte Hangul chars = ~72 KiB UTF-8, exceeding the 64 KiB cell return limit.
        let huge_cjk = "안세영배드민턴".repeat(3_500);
        let _desktop = FakeDesktop::attach(&relay, move |req| match req {
            ScreenTabRequest::ReadPage { max_chars, .. } => {
                *seen_clone.lock().unwrap() = Some(*max_chars);
                Some(ok(Some(
                    json!({"text": huge_cjk, "title": "네이버 스포츠"}),
                )))
            }
            other => desktop(other),
        });

        let s = supervisor(&relay, None);
        let res = cell(
            &s,
            "turn-read-cjk",
            "read-cjk",
            "const t = await screen.openTab({url:'https://sports.naver.com'}); \
            const r = await t.read(); \
            return { truncated: r.truncated, len: r.text.length, startsWith: r.text.startsWith('안세영') }",
        )
        .await;
        assert_eq!(res.frame["status"], json!("completed"), "{}", res.frame);
        assert_eq!(
            res.frame["value"]["truncated"],
            json!(true),
            "{}",
            res.frame
        );
        assert_eq!(
            res.frame["value"]["startsWith"],
            json!(true),
            "{}",
            res.frame
        );
        assert!(res.frame["value"]["len"].as_u64().unwrap_or(0) > 1_000);
        let forwarded = seen_max_chars
            .lock()
            .unwrap()
            .flatten()
            .expect("forwarded max_chars");
        assert!(forwarded <= (65_536 - 512) / 4, "forwarded={forwarded}");
    }

    #[tokio::test]
    async fn browser_actions_emit_cursor_phases_points_and_hide_on_close() {
        use crate::cursor::{CursorPhaseEvent, ScreenCursorPhases};
        use goat2_contracts::AgentCursorPhase;

        let relay = relay();
        let _desktop = FakeDesktop::attach(&relay, |req| match req {
            ScreenTabRequest::Observe { .. } => Some(ok(Some(json!({
                "url": "http://localhost:3000",
                "title": "Demo",
                "viewport": {"width": 1000, "height": 500},
                "surfaceGeneration": 1,
                "truncated": false,
                "omitted": {"byReason": {}},
                "elements": [{
                    "frameId": "main",
                    "backendNodeId": 10,
                    "role": "button",
                    "name": "Submit",
                    "bounds": {"x": 200, "y": 100, "width": 100, "height": 50}
                }, {
                    "frameId": "main",
                    "backendNodeId": 11,
                    "role": "region",
                    "name": "Feed",
                    "bounds": {"x": 450, "y": 225, "width": 100, "height": 50}
                }]
            })))),
            other => desktop(other),
        });

        let events: Arc<std::sync::Mutex<Vec<CursorPhaseEvent>>> = Arc::default();
        let sink = events.clone();
        let phases = ScreenCursorPhases::new(move |e| sink.lock().unwrap().push(e));
        let s = supervisor(&relay, None).with_cursor_phases(Some(phases));

        let res = cell(
            &s,
            "turn-cursor",
            "cell-cursor",
            "const t = await screen.openTab({url:'http://localhost:3000'}); \
             const obs = await t.observe(); \
             await t.hover(obs.ref(1)); \
             await t.click(obs.ref(1)); \
             await t.type('hello'); \
             await t.scroll(obs.ref(2), 'down', 3); \
             await t.close(); \
             return true;",
        )
        .await;
        assert_eq!(res.frame["status"], json!("completed"), "{}", res.frame);

        let recorded = events.lock().unwrap().clone();
        assert!(
            recorded
                .iter()
                .all(|e| e.snapshot.identity.target_id == "tab-1"),
            "all events must target the runtime tab id: {recorded:?}"
        );
        let phases_seen: Vec<_> = recorded.iter().map(|e| e.snapshot.phase.clone()).collect();
        assert!(phases_seen.contains(&AgentCursorPhase::Thinking));
        assert!(phases_seen.contains(&AgentCursorPhase::Moving));
        assert!(phases_seen.contains(&AgentCursorPhase::Acting));
        assert!(phases_seen.contains(&AgentCursorPhase::Resting));
        assert_eq!(
            recorded.last().map(|e| &e.snapshot.phase),
            Some(&AgentCursorPhase::Hidden),
            "closing the tab must hide the cursor"
        );
        // Element bounds (200..300, 100..150) on 1000x500 viewport -> center (250, 125) -> (0.25, 0.25).
        let moved = recorded
            .iter()
            .find(|e| e.snapshot.phase == AgentCursorPhase::Moving)
            .and_then(|e| e.snapshot.point)
            .expect("hover emits moving point");
        assert!(
            (moved.fx - 0.25).abs() < 1e-6 && (moved.fy - 0.25).abs() < 1e-6,
            "{moved:?}"
        );
        // Scroll at (500, 250) on 1000x500 viewport -> (0.5, 0.5).
        assert!(
            recorded.iter().any(|e| {
                e.snapshot.phase == AgentCursorPhase::Acting
                    && e.snapshot
                        .point
                        .is_some_and(|p| (p.fx - 0.5).abs() < 1e-6 && (p.fy - 0.5).abs() < 1e-6)
            }),
            "scroll should emit acting cursor at normalized point"
        );
    }

    #[tokio::test]
    async fn browser_cursor_yields_on_takeover_settles_on_error_and_hides_on_cancel() {
        use crate::cursor::{CursorPhaseEvent, ScreenCursorPhases};
        use goat2_contracts::AgentCursorPhase;
        use goat2_contracts::screen_relay::ScreenTabRefusalReason;

        let relay = relay();
        let mode = Arc::new(std::sync::Mutex::new("ok"));
        let mode_ref = mode.clone();
        let _desktop = FakeDesktop::attach(&relay, move |req| match req {
            ScreenTabRequest::Click { .. } => {
                let current = *mode_ref.lock().unwrap();
                match current {
                    "takeover" => Some(ScreenTabOutcome::Refused {
                        reason: ScreenTabRefusalReason::UserInControl,
                        receipt: None,
                    }),
                    "error" => Some(ScreenTabOutcome::Refused {
                        reason: ScreenTabRefusalReason::Unavailable,
                        receipt: None,
                    }),
                    _ => Some(ok(Some(json!({"sent": true})))),
                }
            }
            other => desktop(other),
        });

        let events: Arc<std::sync::Mutex<Vec<CursorPhaseEvent>>> = Arc::default();
        let sink = events.clone();
        let phases = ScreenCursorPhases::new(move |e| sink.lock().unwrap().push(e));
        let s = supervisor(&relay, None).with_cursor_phases(Some(phases));

        // 1. Open and trigger a transient refusal -> cursor settles back to Resting (never stuck in Thinking/Acting).
        *mode.lock().unwrap() = "error";
        let res = cell(
            &s,
            "turn-err",
            "cell-err",
            "const t = await screen.openTab({url:'http://localhost:3000'}); \
             try { await t.click('#btn'); } catch (_) {} \
             return true;",
        )
        .await;
        assert_eq!(res.frame["status"], json!("completed"), "{}", res.frame);
        assert_eq!(
            events.lock().unwrap().last().map(|e| &e.snapshot.phase),
            Some(&AgentCursorPhase::Resting)
        );

        // 2. Cancelling the thread hides its active cursor.
        s.cancel("t");
        assert_eq!(
            events.lock().unwrap().last().map(|e| &e.snapshot.phase),
            Some(&AgentCursorPhase::Hidden)
        );

        // 3. Human takeover emits Yielded on a new turn.
        *mode.lock().unwrap() = "takeover";
        let res = cell(
            &s,
            "turn-takeover",
            "cell-takeover",
            "const t = await screen.openTab({url:'http://localhost:3000'}); \
             try { await t.click('#btn'); } catch (_) {} \
             return true;",
        )
        .await;
        assert_eq!(res.frame["status"], json!("completed"), "{}", res.frame);
        assert_eq!(
            events.lock().unwrap().last().map(|e| &e.snapshot.phase),
            Some(&AgentCursorPhase::Yielded)
        );
    }

    #[tokio::test]
    async fn screen_binding_select_tab_by_mention_id_resolves_authoritative_tab_id_and_ignores_url()
    {
        let relay = relay();
        type SeenSelect = (Option<String>, Option<String>);
        let seen: Arc<std::sync::Mutex<Vec<SeenSelect>>> = Arc::default();
        let seen_ref = seen.clone();
        let _desktop = FakeDesktop::attach(&relay, move |req| match req {
            ScreenTabRequest::SelectTab { tab_id, url, .. } => {
                seen_ref.lock().unwrap().push((
                    tab_id.as_ref().map(|t| t.as_str().to_owned()),
                    url.as_ref().map(|u| u.as_str().to_owned()),
                ));
                Some(ScreenTabOutcome::Ok {
                    tab_ref: Some(goat2_contracts::screen_relay::ScreenTabRef {
                        thread_id: goat2_contracts::ThreadId::new("env:t"),
                        tab_id: tab_id.clone().unwrap_or_else(|| {
                            goat2_contracts::screen_relay::ScreenRelayTabId::new("tab-auth-42")
                                .unwrap()
                        }),
                        generation: 1,
                    }),
                    value: Some(
                        ScreenRelayValue::new(json!({"url": "https://navigated.example.com/new"}))
                            .unwrap(),
                    ),
                    truncated: false,
                    receipt: None,
                })
            }
            other => desktop(other),
        });

        let hints = crate::screen::ScreenBindingHints::from_context_records(&[
            goat2_contracts::ComposerContextRecord::Tab {
                mention_id: "tab_ctx_1".into(),
                tab_id: "tab-auth-42".into(),
                title: Some("Old Title".into()),
                url: Some("https://old.example.com".into()),
                environment_id: None,
                browser_instance_id: None,
            },
        ]);
        let mut b = crate::screen::child::Bindings::default();
        b.turn = "turn-mention".into();
        let bindings = std::sync::Mutex::new(b);
        let images = std::sync::Mutex::new(Vec::new());
        let ctx = super::TabCallCtx {
            thread: "t",
            run_id: "run",
            turn_id: "turn-mention",
            cell_id: "cell-mention",
            call_id: 1,
            deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
            return_bytes: 65_536,
            image_bytes: 1_048_576,
            cursor_phases: None,
            secret_requests: None,
            binding_hints: &hints,
            upload_roots: &[],
            site_notes: None,
        };

        // Selecting by mentionId (even if caller also passed a url) resolves strictly by
        // authoritative tabId with url: None.
        let frame = json!({
            "method": "select_tab",
            "args": [{"mentionId": "tab_ctx_1", "url": "https://spoofed.example.com"}]
        });
        let (reply, may_have_landed) = super::call(
            Some(relay.as_ref()),
            &ctx,
            super::TabMethod::SelectTab,
            &frame,
            &bindings,
            &images,
        )
        .await;
        assert!(!may_have_landed);
        assert!(reply["result"]["v"]["targetRef"].is_object(), "{reply}");
        assert_eq!(
            seen.lock().unwrap().as_slice(),
            &[(Some("tab-auth-42".to_owned()), None)]
        );

        // Matching mentionId + tabId also succeeds.
        let frame_match = json!({
            "method": "select_tab",
            "args": [{"mentionId": "tab_ctx_1", "tabId": "tab-auth-42"}]
        });
        let (reply_match, _) = super::call(
            Some(relay.as_ref()),
            &ctx,
            super::TabMethod::SelectTab,
            &frame_match,
            &bindings,
            &images,
        )
        .await;
        assert!(
            reply_match["result"]["v"]["targetRef"].is_object(),
            "{reply_match}"
        );
    }

    #[tokio::test]
    async fn screen_binding_select_tab_by_mention_id_refuses_unknown_and_mismatched_tab_id() {
        let relay = relay();
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let calls_ref = calls.clone();
        let _desktop = FakeDesktop::attach(&relay, move |req| {
            calls_ref.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            desktop(req)
        });

        let hints = crate::screen::ScreenBindingHints::from_context_records(&[
            goat2_contracts::ComposerContextRecord::Tab {
                mention_id: "tab_ctx_1".into(),
                tab_id: "tab-auth-42".into(),
                title: None,
                url: None,
                environment_id: None,
                browser_instance_id: None,
            },
        ]);
        let mut b = crate::screen::child::Bindings::default();
        b.turn = "turn-mention".into();
        let bindings = std::sync::Mutex::new(b);
        let images = std::sync::Mutex::new(Vec::new());
        let ctx = super::TabCallCtx {
            thread: "t",
            run_id: "run",
            turn_id: "turn-mention",
            cell_id: "cell-mention",
            call_id: 1,
            deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
            return_bytes: 65_536,
            image_bytes: 1_048_576,
            cursor_phases: None,
            secret_requests: None,
            binding_hints: &hints,
            upload_roots: &[],
            site_notes: None,
        };

        // 1. Unknown mentionId is refused with unsupported.
        let (unknown_reply, landed) = super::call(
            Some(relay.as_ref()),
            &ctx,
            super::TabMethod::SelectTab,
            &json!({"method": "select_tab", "args": [{"mentionId": "tab_unknown"}]}),
            &bindings,
            &images,
        )
        .await;
        assert!(!landed);
        assert_eq!(unknown_reply["error"]["code"], json!("unsupported"));
        assert_eq!(unknown_reply["error"]["effectStarted"], json!(false));

        // 2. Mismatched mentionId + tabId fails closed with invalid_argument.
        let (mismatch_reply, landed) = super::call(
            Some(relay.as_ref()),
            &ctx,
            super::TabMethod::SelectTab,
            &json!({"method": "select_tab", "args": [{"mentionId": "tab_ctx_1", "tabId": "tab-other"}]}),
            &bindings,
            &images,
        )
        .await;
        assert!(!landed);
        assert_eq!(mismatch_reply["error"]["code"], json!("invalid_argument"));
        assert_eq!(mismatch_reply["error"]["effectStarted"], json!(false));

        // 3. Invalid mentionId (control character) fails closed with invalid_argument.
        let (bad_id_reply, _) = super::call(
            Some(relay.as_ref()),
            &ctx,
            super::TabMethod::SelectTab,
            &json!({"method": "select_tab", "args": [{"mentionId": "bad\nid"}]}),
            &bindings,
            &images,
        )
        .await;
        assert_eq!(bad_id_reply["error"]["code"], json!("invalid_argument"));

        // Zero calls ever reached the browser relay.
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn tab_screenshot_preserves_diagnostic_refusal_reasons_with_actionable_next_steps() {
        use goat2_contracts::screen_relay::ScreenTabRefusalReason;

        for (reason, expected_code, expected_hint) in [
            (
                ScreenTabRefusalReason::CaptureTimeout,
                "capture_timeout",
                "painted frame",
            ),
            (
                ScreenTabRefusalReason::CaptureSurfaceUnavailable,
                "capture_surface_unavailable",
                "display surface",
            ),
            (
                ScreenTabRefusalReason::ImageTooLarge,
                "image_too_large",
                "image transfer limit",
            ),
        ] {
            let reason_clone = reason.clone();
            let relay = relay();
            let _desk = FakeDesktop::attach(&relay, move |req| match req {
                ScreenTabRequest::Screenshot { .. } => Some(ScreenTabOutcome::Refused {
                    reason: reason_clone.clone(),
                    receipt: None,
                }),
                other => desktop(other),
            });
            let s = supervisor(&relay, None);
            let res = cell(
                &s,
                "turn-diag",
                &format!("cell-{expected_code}"),
                "const t = await screen.openTab({url:'http://localhost:3000'}); \
                 try { await t.screenshot(); return { ok: true }; } \
                 catch (e) { return { code: e.code, nothingSent: e.nothingSent, nextStep: e.nextStep }; }",
            )
            .await;
            assert_eq!(res.frame["status"], json!("completed"), "{}", res.frame);
            assert_eq!(
                res.frame["value"]["code"],
                json!(expected_code),
                "{}",
                res.frame
            );
            assert_eq!(
                res.frame["value"]["nothingSent"],
                json!(true),
                "{}",
                res.frame
            );
            let next_step = res.frame["value"]["nextStep"].as_str().unwrap_or("");
            assert!(
                next_step.contains(expected_hint),
                "expected nextStep for {expected_code} to contain {expected_hint:?}, got {next_step:?}"
            );
        }
    }

    fn sample_jpeg_bytes() -> Vec<u8> {
        // Minimal JPEG header with SOF0 declaring width=32 (0x0020), height=16 (0x0010).
        vec![
            0xFF, 0xD8, // SOI
            0xFF, 0xC0, 0x00, 0x0B, 0x08, // SOF0, len=11, precision=8
            0x00, 0x10, // height = 16
            0x00, 0x20, // width = 32
            0x01, 0x01, 0x11, 0x00, // 1 component
            0xFF, 0xD9, // EOI
        ]
    }

    #[tokio::test]
    async fn tab_fetch_validates_scheme_forwards_options_and_truncates() {
        use goat2_contracts::screen_relay::ScreenTabReadFormat;
        let relay = relay();
        let seen_fetch = Arc::new(std::sync::Mutex::new(None));
        let seen_clone = seen_fetch.clone();
        let _desktop = FakeDesktop::attach(&relay, move |req| match req {
            ScreenTabRequest::Fetch {
                url,
                format,
                max_chars,
                ..
            } => {
                *seen_clone.lock().unwrap() = Some((url.as_str().to_owned(), *format, *max_chars));
                Some(ok(Some(json!({
                    "status": 200,
                    "text": "x".repeat(4000),
                    "format": "markdown"
                }))))
            }
            other => desktop(other),
        });
        let s = supervisor(&relay, None);

        let res = cell_with_limits(
            &s,
            "turn-fetch",
            "c-fetch",
            r#"
            const t = await screen.openTab({url: 'https://app.example'});
            const blocked = [];
            for (const bad of ['file:///etc/passwd', 'javascript:alert(1)', 'data:text/plain,hi']) {
                try { await t.fetch(bad); blocked.push('ok'); }
                catch (e) { blocked.push([e.code, e.nothingSent]); }
            }
            const fetched = await t.fetch('https://app.example/docs', { format: 'markdown', maxChars: 1000 });
            return { blocked, status: fetched.status, truncated: fetched.truncated, textLen: fetched.text.length };
            "#,
            json!({"returnBytes": 1024}),
        )
        .await;
        assert_eq!(res.frame["status"], "completed", "{}", res.frame);
        assert_eq!(
            res.frame["value"]["blocked"],
            json!([
                ["blocked_url", true],
                ["blocked_url", true],
                ["blocked_url", true]
            ])
        );
        assert_eq!(res.frame["value"]["status"], 200);
        assert_eq!(res.frame["value"]["truncated"], true);
        assert!(res.frame["value"]["textLen"].as_u64().unwrap() < 1024);
        let captured = seen_fetch
            .lock()
            .unwrap()
            .clone()
            .expect("fetch reached desktop");
        assert_eq!(captured.0, "https://app.example/docs");
        assert_eq!(captured.1, Some(ScreenTabReadFormat::Markdown));
        assert!(captured.2.unwrap() <= 1000);
        // Only open_tab is effecting; fetch is read-only.
        assert_eq!(res.possibly_landed_call_ids, vec![1]);
    }

    #[tokio::test]
    async fn vault_policy_refuses_all_secret_fill_methods_before_dispatch() {
        let relay = relay();
        let _desktop = FakeDesktop::attach(&relay, desktop);
        let s = supervisor(&relay, None);
        s.set_vault_policy(Arc::new(|_| crate::screen::supervisor::VaultAccess::Denied));
        let res = cell(
            &s,
            "turn-denied",
            "c-denied",
            r#"
            const t = await screen.openTab({url: 'https://app.example/login'});
            const out = [];
            for (const step of [
                () => t.fillSecret('#pw', 'secret-ref:0123456789abcdef0123456789abcdef'),
                () => t.fillLogin('secret-ref:0123456789abcdef0123456789abcdef'),
                () => t.fillCard('secret-ref:0123456789abcdef0123456789abcdef'),
                () => t.fillOneTimeCode('secret-ref:0123456789abcdef0123456789abcdef'),
            ]) {
                try { await step(); out.push('ok'); } catch (e) { out.push(e.code); }
            }
            return out;
        "#,
        )
        .await;
        assert_eq!(res.frame["status"], "completed", "{}", res.frame);
        assert_eq!(
            res.frame["value"],
            json!([
                "capability_denied",
                "capability_denied",
                "capability_denied",
                "capability_denied"
            ])
        );
        assert_eq!(res.possibly_landed_call_ids, vec![1]);
        s.set_vault_policy(Arc::new(|_| crate::screen::supervisor::VaultAccess::Busy));
        let busy = cell(
            &s,
            "turn-busy",
            "c-busy",
            r#"
            const t = await screen.openTab({url: 'https://app.example/login'});
            try { await t.fillSecret('#pw', 'secret-ref:0123456789abcdef0123456789abcdef'); }
            catch (e) { return {code:e.code, nothingSent:e.nothingSent}; }
        "#,
        )
        .await;
        assert_eq!(
            busy.frame["value"],
            json!({"code":"policy_busy", "nothingSent":true})
        );
    }

    #[tokio::test]
    async fn tab_secret_fills_without_store_return_credential_unavailable() {
        let relay = relay();
        let desktop = FakeDesktop::attach(&relay, desktop);
        let s = supervisor(&relay, None);

        let res = cell(
            &s,
            "turn-nosec",
            "c-nosec",
            r#"
            const t = await screen.openTab({url: 'https://app.example/login'});
            const out = [];
            for (const step of [
                () => t.fillSecret('#pw', 'secret-ref:0123456789abcdef0123456789abcdef'),
                () => t.fillLogin('secret-ref:0123456789abcdef0123456789abcdef'),
                () => t.fillCard('secret-ref:0123456789abcdef0123456789abcdef'),
                () => t.fillOneTimeCode('secret-ref:0123456789abcdef0123456789abcdef'),
            ]) {
                try { await step(); out.push(['ok', false]); }
                catch (e) { out.push([e.code, e.nothingSent]); }
            }
            return out;
            "#,
        )
        .await;
        assert_eq!(res.frame["status"], "completed", "{}", res.frame);
        assert_eq!(
            res.frame["value"],
            json!([
                ["credential_unavailable", true],
                ["credential_unavailable", true],
                ["credential_unavailable", true],
                ["credential_unavailable", true]
            ]),
            "{}",
            res.frame
        );
        // Only open_tab reached desktop; none of the fills were dispatched.
        assert_eq!(desktop.requests().len(), 1);
    }

    #[tokio::test]
    async fn tab_secret_fills_resolve_live_origin_never_leak_values_and_block_idp() {
        use crate::secrets::{
            FileSecretStore, LedgerError, LedgerRequest, SecretRequestLedger, SecretRequests,
            system_clock,
        };
        use goat2_contracts::screen_relay::ScreenTabSecretFillKind;
        use goat2_contracts::{
            RequestId, SecretRequest, SecretRequestAnswer, SecretRequestAnswerInput,
            SecretRequestKind, SecretRequestStatus, ThreadId,
        };

        struct MemLedger(std::sync::Mutex<std::collections::HashMap<String, SecretRequest>>);
        #[async_trait::async_trait]
        impl SecretRequestLedger for MemLedger {
            async fn load(
                &self,
                _thread_id: &ThreadId,
                request_id: &RequestId,
            ) -> Result<Option<LedgerRequest>, LedgerError> {
                Ok(self
                    .0
                    .lock()
                    .unwrap()
                    .get(request_id.as_str())
                    .cloned()
                    .map(|request| LedgerRequest {
                        request,
                        asker_active: true,
                    }))
            }
            async fn scope(&self, _thread_id: &ThreadId) -> Result<String, LedgerError> {
                Ok("proj-1".into())
            }
            async fn record(
                &self,
                _thread_id: &ThreadId,
                request: &SecretRequest,
            ) -> Result<(), LedgerError> {
                self.0
                    .lock()
                    .unwrap()
                    .insert(request.request_id.as_str().to_owned(), request.clone());
                Ok(())
            }
        }

        let scratch = std::path::PathBuf::from(std::env::var_os("HOME").unwrap())
            .join(".cache/goat2/scratch/w2c");
        std::fs::create_dir_all(&scratch).unwrap();
        let dir = tempfile::tempdir_in(&scratch).unwrap();
        let store = Arc::new(FileSecretStore::open(dir.path()).unwrap());
        let ledger = Arc::new(MemLedger(std::sync::Mutex::new(
            std::collections::HashMap::new(),
        )));
        let secrets =
            Arc::new(SecretRequests::new(store, ledger.clone(), None, system_clock()).unwrap());

        let tid = ThreadId::new("t");
        let add_req = |id: &str, kind: SecretRequestKind, origin: &str| {
            ledger.0.lock().unwrap().insert(
                id.to_owned(),
                SecretRequest {
                    request_id: RequestId::from(id),
                    kind,
                    label: "cred".into(),
                    reason: "login".into(),
                    placeholder: None,
                    delivery: None,
                    status: SecretRequestStatus::Pending,
                    site_origin: Some(origin.into()),
                    requested_by: tid.clone(),
                    device: None,
                },
            );
        };

        add_req(
            "req-secret",
            SecretRequestKind::Secret,
            "https://app.example",
        );
        secrets
            .answer(SecretRequestAnswerInput {
                thread_id: tid.clone(),
                request_id: RequestId::from("req-secret"),
                answer: SecretRequestAnswer::Save {
                    secret: "CANARY-SECRET-VALUE-999".into(),
                },
            })
            .await
            .unwrap();
        let secret_ref = secrets
            .saved_ref(&tid, &RequestId::from("req-secret"))
            .unwrap();

        add_req("req-login", SecretRequestKind::Login, "https://app.example");
        secrets
            .answer(SecretRequestAnswerInput {
                thread_id: tid.clone(),
                request_id: RequestId::from("req-login"),
                answer: SecretRequestAnswer::SaveLogin {
                    username: "canary-user".into(),
                    password: "CANARY-PASSWORD-888".into(),
                    authenticator_setup_key: Some("JBSWY3DPEHPK3PXP".into()),
                },
            })
            .await
            .unwrap();
        let login_ref = secrets
            .saved_ref(&tid, &RequestId::from("req-login"))
            .unwrap();

        add_req("req-card", SecretRequestKind::Card, "https://app.example");
        secrets
            .answer(SecretRequestAnswerInput {
                thread_id: tid.clone(),
                request_id: RequestId::from("req-card"),
                answer: SecretRequestAnswer::SaveCard {
                    number: "4111111111111111".into(),
                    expiry_month: "12".into(),
                    expiry_year: "2030".into(),
                    cvc: "777".into(),
                    name: "Canary Holder".into(),
                },
            })
            .await
            .unwrap();
        let card_ref = secrets
            .saved_ref(&tid, &RequestId::from("req-card"))
            .unwrap();

        let live_url = Arc::new(std::sync::Mutex::new(
            "https://app.example/login".to_owned(),
        ));
        let live_url_for_desktop = live_url.clone();
        let received_fills = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let fills_for_desktop = received_fills.clone();

        let relay = relay();
        let _desktop = FakeDesktop::attach(&relay, move |req| match req {
            ScreenTabRequest::Status { .. } => {
                let u = live_url_for_desktop.lock().unwrap().clone();
                Some(ok(Some(
                    json!({"url": u, "title": "Sign in", "phase": "loaded"}),
                )))
            }
            ScreenTabRequest::FillSecret {
                origin,
                kind,
                value,
                ..
            } => {
                assert_eq!(origin.as_str(), "https://app.example");
                match kind {
                    ScreenTabSecretFillKind::Secret => {
                        assert_eq!(value.as_str(), "CANARY-SECRET-VALUE-999");
                        fills_for_desktop.lock().unwrap().push("secret".into());
                    }
                    ScreenTabSecretFillKind::OneTimeCode => {
                        assert_eq!(value.as_str().len(), 6);
                        assert!(value.as_str().bytes().all(|b| b.is_ascii_digit()));
                        fills_for_desktop.lock().unwrap().push("totp".into());
                    }
                }
                Some(ok(Some(json!({"filled": true, "delivery": "complete"}))))
            }
            ScreenTabRequest::FillLogin {
                origin,
                username,
                password,
                ..
            } => {
                assert_eq!(origin.as_str(), "https://app.example");
                assert_eq!(username.as_str(), "canary-user");
                assert_eq!(password.as_str(), "CANARY-PASSWORD-888");
                fills_for_desktop.lock().unwrap().push("login".into());
                Some(ok(Some(json!({"filled": true, "delivery": "complete"}))))
            }
            ScreenTabRequest::FillCard {
                origin,
                number,
                cvc,
                ..
            } => {
                assert_eq!(origin.as_str(), "https://app.example");
                assert_eq!(number.as_str(), "4111111111111111");
                assert_eq!(cvc.as_str(), "777");
                fills_for_desktop.lock().unwrap().push("card".into());
                Some(ok(Some(json!({"filled": true, "delivery": "complete"}))))
            }
            other => desktop(other),
        });
        let s = supervisor(&relay, None).with_secret_requests(Some(secrets.clone()));

        // 1. Origin mismatch refused without consuming secret or sending Fill*.
        *live_url.lock().unwrap() = "https://evil.example/phish".into();
        let mismatch = cell(
            &s,
            "turn-sec",
            "c-mismatch",
            &format!(
                "const t = await screen.openTab({{url:'https://evil.example/phish'}}); \
                 try {{ await t.fillSecret('#pw', '{}'); return 'ok'; }} \
                 catch (e) {{ return [e.code, e.nothingSent]; }}",
                secret_ref.as_str()
            ),
        )
        .await;
        assert_eq!(
            mismatch.frame["value"],
            json!(["origin_mismatch", true]),
            "{}",
            mismatch.frame
        );
        assert!(received_fills.lock().unwrap().is_empty());

        // 2. Blocked IdP host refused before touching secret store.
        *live_url.lock().unwrap() = "https://accounts.google.com/signin".into();
        let blocked = cell(
            &s,
            "turn-sec",
            "c-blocked",
            &format!(
                "const t = await screen.openTab({{url:'https://accounts.google.com/signin'}}); \
                 try {{ await t.fillLogin('{}'); return 'ok'; }} \
                 catch (e) {{ return [e.code, e.nothingSent]; }}",
                login_ref.as_str()
            ),
        )
        .await;
        assert_eq!(
            blocked.frame["value"],
            json!(["blocked_host", true]),
            "{}",
            blocked.frame
        );
        assert!(received_fills.lock().unwrap().is_empty());

        // 3. Matching origin fills secret, login, one-time code, and card cleanly with zero value leak.
        *live_url.lock().unwrap() = "https://app.example/login".into();
        let filled = cell(
            &s,
            "turn-sec",
            "c-fill",
            &format!(
                "const t = await screen.openTab({{url:'https://app.example/login'}}); \
                 const r1 = await t.fillSecret('#pw', '{}'); \
                 const r2 = await t.fillLogin('{}'); \
                 const r3 = await t.fillOneTimeCode('{}'); \
                 const r4 = await t.fillCard('{}'); \
                 return [r1, r2, r3, r4];",
                secret_ref.as_str(),
                login_ref.as_str(),
                login_ref.as_str(),
                card_ref.as_str()
            ),
        )
        .await;
        assert_eq!(filled.frame["status"], "completed", "{}", filled.frame);
        let expected_receipt = json!({"filled": true, "delivery": "complete"});
        assert_eq!(
            filled.frame["value"],
            json!([
                expected_receipt,
                expected_receipt,
                expected_receipt,
                expected_receipt
            ])
        );
        let serialized_frame = filled.frame.to_string();
        for canary in [
            "CANARY-SECRET-VALUE-999",
            "CANARY-PASSWORD-888",
            "canary-user",
            "JBSWY3DPEHPK3PXP",
            "4111111111111111",
            "Canary Holder",
        ] {
            assert!(
                !serialized_frame.contains(canary),
                "canary secret {canary} leaked to cell frame: {serialized_frame}"
            );
        }
        assert_eq!(
            *received_fills.lock().unwrap(),
            vec!["secret", "login", "totp", "card"]
        );
    }

    #[tokio::test]
    async fn tab_logs_supports_seq_epoch_ms_and_iso8601_since() {
        let relay = relay();
        let seen = Arc::new(std::sync::Mutex::new(
            Vec::<(Option<u64>, Option<u64>)>::new(),
        ));
        let seen_c = seen.clone();
        let _desktop = FakeDesktop::attach(&relay, move |req| match req {
            ScreenTabRequest::Logs {
                since,
                since_timestamp_ms,
                ..
            } => {
                seen_c.lock().unwrap().push((*since, *since_timestamp_ms));
                Some(ok(Some(json!({"entries": [], "next": 5, "dropped": 0}))))
            }
            other => desktop(other),
        });
        let s = supervisor(&relay, None);

        let res = cell(
            &s,
            "turn-logs",
            "c-logs",
            r#"
            const t = await screen.openTab({url: 'http://localhost:3000'});
            await t.logs({ since: 42 });
            await t.logs({ since: 1700000000000 });
            await t.logs({ since: '2026-12-01T00:00:00Z' });
            const bad = [];
            for (const v of ['not-a-date', '1969-12-31T23:59:59Z', -5]) {
                try { await t.logs({ since: v }); bad.push('ok'); }
                catch (e) { bad.push([e.code, e.nothingSent]); }
            }
            return bad;
            "#,
        )
        .await;
        assert_eq!(res.frame["status"], "completed", "{}", res.frame);
        assert_eq!(
            res.frame["value"],
            json!([
                ["invalid_argument", true],
                ["invalid_argument", true],
                ["invalid_argument", true]
            ])
        );
        let expected_iso_ms = chrono::DateTime::parse_from_rfc3339("2026-12-01T00:00:00Z")
            .unwrap()
            .timestamp_millis() as u64;
        assert_eq!(
            *seen.lock().unwrap(),
            vec![
                (Some(42), None),
                (None, Some(1_700_000_000_000)),
                (None, Some(expected_iso_ms)),
            ]
        );
    }

    #[tokio::test]
    async fn tab_select_supports_two_arg_handle_string_array_and_legacy_forms() {
        let relay = relay();
        let seen = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
        let seen_c = seen.clone();
        let _desktop = FakeDesktop::attach(&relay, move |req| match req {
            ScreenTabRequest::Select {
                target,
                value,
                label,
                values,
                ..
            } => {
                seen_c.lock().unwrap().push(json!({
                    "target": target,
                    "value": value.as_ref().map(|v| v.as_str()),
                    "label": label.as_ref().map(|v| v.as_str()),
                    "values": values.as_ref().map(|vs| vs.iter().map(|v| v.as_str()).collect::<Vec<_>>()),
                }));
                Some(ok(Some(json!({"sent": true}))))
            }
            other => desktop(other),
        });
        let s = supervisor(&relay, None);

        let res = cell(
            &s,
            "turn-sel",
            "c-sel",
            r#"
            const t = await screen.openTab({url: 'http://localhost:3000'});
            const o = await t.observe();
            await t.select(o.ref(1), 'US');
            await t.select('#tags', ['a', 'b']);
            await t.select('#country', { label: 'Canada' });
            await t.select({ selector: '#multi', values: ['x', 'y'] });
            return true;
            "#,
        )
        .await;
        assert_eq!(res.frame["status"], "completed", "{}", res.frame);
        let recorded = seen.lock().unwrap();
        assert_eq!(recorded.len(), 4, "{recorded:?}");
        assert_eq!(recorded[0]["target"]["kind"], "ref");
        assert_eq!(recorded[0]["value"], "US");
        assert_eq!(recorded[1]["target"]["selector"], "#tags");
        assert_eq!(recorded[1]["values"], json!(["a", "b"]));
        assert_eq!(recorded[2]["label"], "Canada");
        assert_eq!(recorded[3]["target"]["selector"], "#multi");
        assert_eq!(recorded[3]["values"], json!(["x", "y"]));
    }

    #[tokio::test]
    async fn tab_observe_forwards_filters_computes_diffs_and_resets_when_unsafe() {
        let relay = relay();
        let step = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let step_c = step.clone();
        let seen_opts = Arc::new(std::sync::Mutex::new(Vec::<(
            Option<bool>,
            Option<bool>,
            Option<String>,
        )>::new()));
        let opts_c = seen_opts.clone();
        let _desktop = FakeDesktop::attach(&relay, move |req| match req {
            ScreenTabRequest::Observe {
                interactive_only,
                full_page,
                scope,
                ..
            } => {
                opts_c.lock().unwrap().push((
                    *interactive_only,
                    *full_page,
                    scope.as_ref().map(|s| s.as_str().to_owned()),
                ));
                let n = step_c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let payload = match n {
                    0 => json!({
                        "version": 1, "surfaceGeneration": 10, "url": "https://app.example/", "title": "App", "frames": [],
                        "elements": [
                            {"frameId": "f", "backendNodeId": 10, "role": "button", "name": "Keep"},
                            {"frameId": "f", "backendNodeId": 20, "role": "button", "name": "Before"},
                            {"frameId": "f", "backendNodeId": 30, "role": "link", "name": "Gone"}
                        ],
                        "truncated": false, "omitted": {"total": 0, "byReason": {}}
                    }),
                    1 => json!({
                        "version": 1, "surfaceGeneration": 10, "url": "https://app.example/", "title": "App", "frames": [],
                        "elements": [
                            {"frameId": "f", "backendNodeId": 10, "role": "button", "name": "Keep"},
                            {"frameId": "f", "backendNodeId": 20, "role": "button", "name": "After"},
                            {"frameId": "f", "backendNodeId": 40, "role": "button", "name": "Added"}
                        ],
                        "truncated": false, "omitted": {"total": 0, "byReason": {}}
                    }),
                    _ => json!({
                        "version": 1, "surfaceGeneration": 11, "url": "https://app.example/", "title": "App", "frames": [],
                        "elements": [
                            {"frameId": "f", "backendNodeId": 10, "role": "button", "name": "Keep"}
                        ],
                        "truncated": false, "omitted": {"total": 0, "byReason": {}}
                    }),
                };
                Some(ok(Some(payload)))
            }
            other => desktop(other),
        });
        let s = supervisor(&relay, None);

        let res = cell(
            &s,
            "turn-diff",
            "c-diff",
            r#"
            const t = await screen.openTab({url: 'https://app.example/'});
            const o1 = await t.observe({ interactiveOnly: true, fullPage: true, scope: '#app' });
            const o2 = await t.observe({ interactiveOnly: true, fullPage: true, scope: '#app', baseObservationId: o1.observationId });
            await t.click(o2.ref(1));
            const o3 = await t.observe({ interactiveOnly: true, fullPage: true, scope: '#app' });
            return {
                o1: { mode: o1.mode, scope: o1.scope, complete: o1.complete, loading: o1.loading },
                o2: { mode: o2.mode, baseMatches: o2.baseObservationId === o1.observationId, text: o2.text },
                o3: { mode: o3.mode, resetReason: o3.resetReason }
            };
            "#,
        )
        .await;
        assert_eq!(res.frame["status"], "completed", "{}", res.frame);
        let v = &res.frame["value"];
        assert_eq!(
            v["o1"],
            json!({"mode": "full", "scope": "#app", "complete": true, "loading": false})
        );
        assert_eq!(v["o2"]["mode"], "diff");
        assert_eq!(v["o2"]["baseMatches"], true);
        let diff_text = v["o2"]["text"].as_str().unwrap();
        assert!(diff_text.contains("~ [2] button \"After\""), "{diff_text}");
        assert!(diff_text.contains("+ [4] button \"Added\""), "{diff_text}");
        assert!(diff_text.contains("- [3] link \"Gone\""), "{diff_text}");
        assert_eq!(v["o3"]["mode"], "full");
        assert_eq!(v["o3"]["resetReason"], "surface_generation_changed");
        assert_eq!(
            seen_opts.lock().unwrap()[0],
            (Some(true), Some(true), Some("#app".to_owned()))
        );
    }

    #[tokio::test]
    async fn tab_wait_verify_click_hover_forward_new_options_and_defaults() {
        use goat2_contracts::screen_relay::ScreenTabLoadState;
        let relay = relay();
        let captured = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
        let cap_c = captured.clone();
        let _desktop = FakeDesktop::attach(&relay, move |req| {
            match req {
                ScreenTabRequest::WaitFor {
                    condition,
                    timeout_ms,
                    ..
                } => {
                    cap_c.lock().unwrap().push(json!({
                        "op": "wait_for",
                        "loadState": condition.load_state,
                        "value": condition.value.as_ref().map(|v| v.as_str()),
                        "timeoutMs": timeout_ms,
                    }));
                }
                ScreenTabRequest::Click {
                    checked,
                    timeout_ms,
                    ..
                } => {
                    cap_c.lock().unwrap().push(json!({
                        "op": "click",
                        "checked": checked,
                        "timeoutMs": timeout_ms,
                    }));
                }
                ScreenTabRequest::Hover { timeout_ms, .. } => {
                    cap_c.lock().unwrap().push(json!({
                        "op": "hover",
                        "timeoutMs": timeout_ms,
                    }));
                }
                _ => {}
            }
            desktop(req)
        });
        let s = supervisor(&relay, None);

        let res = cell(
            &s,
            "turn-w5",
            "c-w5",
            r#"
            const t = await screen.openTab({url: 'http://localhost:3000'});
            await t.waitFor({ text: 'Ready' });
            await t.waitFor({ load: 'networkIdle', value: 'hello' }, 4000);
            await t.verify({ load: 'domContentLoaded' });
            await t.click('#cb', { checked: true, timeoutMs: 3500 });
            await t.hover('#tip', { timeoutMs: 2500 });
            let badLoad = null;
            try { await t.waitFor({ load: 'bogus' }); }
            catch (e) { badLoad = [e.code, e.nothingSent]; }
            return badLoad;
            "#,
        )
        .await;
        assert_eq!(res.frame["status"], "completed", "{}", res.frame);
        assert_eq!(res.frame["value"], json!(["invalid_argument", true]));
        let caps = captured.lock().unwrap();
        assert_eq!(caps.len(), 5, "{caps:?}");
        assert_eq!(caps[0]["timeoutMs"], 15_000);
        assert_eq!(caps[1]["loadState"], json!(ScreenTabLoadState::NetworkIdle));
        assert_eq!(caps[1]["value"], "hello");
        assert_eq!(caps[1]["timeoutMs"], 4000);
        assert_eq!(
            caps[2]["loadState"],
            json!(ScreenTabLoadState::DomContentLoaded)
        );
        assert_eq!(
            caps[3],
            json!({"op": "click", "checked": true, "timeoutMs": 3500})
        );
        assert_eq!(caps[4], json!({"op": "hover", "timeoutMs": 2500}));
    }

    #[tokio::test]
    async fn tab_select_forwards_mention_id_and_resolves_turn_identity() {
        let relay = relay();
        let captured = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
        let cap_c = captured.clone();
        let _desktop = FakeDesktop::attach(&relay, move |req| {
            if let ScreenTabRequest::SelectTab {
                tab_id,
                url,
                mention_id,
                identity,
            } = req
            {
                cap_c.lock().unwrap().push(json!({
                    "tabId": tab_id.as_ref().map(|v| v.as_str()),
                    "url": url.as_ref().map(|v| v.as_str()),
                    "mentionId": mention_id.as_ref().map(|v| v.as_str()),
                    "identity": identity.as_ref().map(|v| v.as_str()),
                }));
            }
            desktop(req)
        });
        let s = supervisor(&relay, None);

        let hints = crate::screen::ScreenBindingHints::from_context_records(&[
            goat2_contracts::ComposerContextRecord::Tab {
                mention_id: "m-42".into(),
                tab_id: "tab-1".into(),
                title: None,
                url: None,
                environment_id: None,
                browser_instance_id: None,
            },
        ]);
        let res = s
            .run(
                s.admit("t").unwrap(),
                CellRequest {
                    brain_deadline: None,
                    binding_hints: &hints,
                    upload_roots: &[],
                    run_id: "run",
                    turn_id: "turn-s6",
                    cell_id: "c-s6",
                    code: r#"
                    const t = await screen.openTab({url: 'http://localhost:3000'});
                    await screen.tab({ mentionId: 'm-42' });
                    await screen.tab({ identity: t.identity });
                    return t.identity;
                    "#,
                    reset: false,
                    limits: json!({}),
                    wall_ms: 30_000,
                    mode: crate::screen::goat_port::CellMode::Screen,
                    code_ctx: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(res.frame["status"], "completed", "{}", res.frame);
        let identity = res.frame["value"].as_str().unwrap();
        let caps = captured.lock().unwrap();
        assert_eq!(caps.len(), 2, "{caps:?}");
        assert_eq!(caps[0]["mentionId"], "m-42");
        assert_eq!(caps[1]["identity"], identity);
        assert_eq!(
            caps[1]["tabId"], "tab-1",
            "identity matching an open turn tab must resolve its tabId"
        );
    }

    #[tokio::test]
    async fn tab_read_validates_and_forwards_all_options_and_preserves_pagination() {
        let relay = relay();
        let seen = Arc::new(std::sync::Mutex::new(None::<Value>));
        let seen_c = seen.clone();
        let _desktop = FakeDesktop::attach(&relay, move |req| match req {
            ScreenTabRequest::ReadPage {
                max_chars,
                format,
                offset,
                revision,
                max_bytes,
                settle_ms,
                timeout_ms,
                scope,
                ..
            } => {
                *seen_c.lock().unwrap() = Some(json!({
                    "maxChars": max_chars,
                    "format": format,
                    "offset": offset,
                    "revision": revision.as_ref().map(|r| r.as_str()),
                    "maxBytes": max_bytes,
                    "settleMs": settle_ms,
                    "timeoutMs": timeout_ms,
                    "scope": scope.as_ref().map(|s| s.as_str()),
                }));
                Some(ok(Some(json!({
                    "text": "# Heading\nBody",
                    "format": "markdown",
                    "offset": 128,
                    "nextOffset": 256,
                    "hasMore": true,
                    "revision": "rev-2"
                }))))
            }
            other => desktop(other),
        });
        let s = supervisor(&relay, None);

        let res = cell(
            &s,
            "turn-read",
            "c-read",
            r#"
            const t = await screen.openTab({url: 'http://localhost:3000'});
            const bad = [];
            for (const opts of [{ settleMs: 20000 }, { timeoutMs: 60000 }, { format: 'html' }, { bogus: 1 }]) {
                try { await t.read(opts); bad.push('ok'); }
                catch (e) { bad.push([e.code, e.nothingSent]); }
            }
            const page = await t.read({
                format: 'markdown', offset: 128, revision: 'rev-2',
                maxBytes: 4096, maxChars: 2000, settleMs: 500, timeoutMs: 10000, scope: 'main'
            });
            return { bad, page };
            "#,
        )
        .await;
        assert_eq!(res.frame["status"], "completed", "{}", res.frame);
        assert_eq!(
            res.frame["value"]["bad"],
            json!([
                ["invalid_argument", true],
                ["invalid_argument", true],
                ["invalid_argument", true],
                ["invalid_argument", true]
            ])
        );
        assert_eq!(res.frame["value"]["page"]["nextOffset"], 256);
        assert_eq!(res.frame["value"]["page"]["hasMore"], true);
        assert_eq!(res.frame["value"]["page"]["revision"], "rev-2");
        let forwarded = seen.lock().unwrap().clone().expect("read_page forwarded");
        assert_eq!(
            forwarded,
            json!({
                "maxChars": 2000,
                "format": "markdown",
                "offset": 128,
                "revision": "rev-2",
                "maxBytes": 4096,
                "settleMs": 500,
                "timeoutMs": 10000,
                "scope": "main"
            })
        );
    }

    #[tokio::test]
    async fn tab_screenshot_supports_region_jpeg_quality_and_dimensions() {
        let relay = relay();
        let seen_ops = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
        let seen_c = seen_ops.clone();
        let jpeg_b64 = base64::engine::general_purpose::STANDARD.encode(sample_jpeg_bytes());
        let _desktop = FakeDesktop::attach(&relay, move |req| match req {
            ScreenTabRequest::Observe { .. } => {
                seen_c.lock().unwrap().push(json!("observe"));
                desktop(req)
            }
            ScreenTabRequest::Screenshot {
                region,
                format,
                quality,
                ..
            } => {
                seen_c.lock().unwrap().push(json!({
                    "op": "screenshot",
                    "region": region,
                    "format": format,
                    "quality": quality,
                }));
                Some(ok(Some(json!({
                    "base64": jpeg_b64,
                    "width": 16,
                    "height": 8
                }))))
            }
            other => desktop(other),
        });
        let s = supervisor(&relay, None);

        let ticket = s.admit("t").unwrap();
        let held_images = ticket.images();
        let res = s
            .run(
                ticket,
                CellRequest {
                    brain_deadline: None,
                    run_id: "run",
                    turn_id: "turn-shot",
                    cell_id: "c-shot",
                    code: r#"
                        const t = await screen.openTab({url: 'http://localhost:3000'});
                        const bad = [];
                        for (const opts of [
                            { region: { x: -1, y: 0, width: 10, height: 10 } },
                            { region: { x: 0, y: -5, width: 10, height: 10 } },
                            { region: { x: 0, y: 0, width: 0, height: 10 } },
                            { quality: 0 },
                            { quality: 101 },
                            { bogus: true }
                        ]) {
                            try { await t.screenshot(opts); bad.push('ok'); }
                            catch (e) { bad.push([e.code, e.nothingSent]); }
                        }
                        const shot = await t.screenshot({
                            region: { x: 10, y: 20, width: 300, height: 200 },
                            format: 'jpeg',
                            quality: 80
                        });
                        return { bad, shot };
                    "#,
                    reset: false,
                    limits: json!({}),
                    wall_ms: 30_000,
                    mode: crate::screen::goat_port::CellMode::Screen,
                    code_ctx: None,
                    binding_hints: &crate::screen::ScreenBindingHints::EMPTY,
                    upload_roots: &[],
                },
            )
            .await
            .unwrap();
        assert_eq!(res.frame["status"], "completed", "{}", res.frame);
        assert_eq!(
            res.frame["value"]["bad"],
            json!([
                ["invalid_argument", true],
                ["invalid_argument", true],
                ["invalid_argument", true],
                ["invalid_argument", true],
                ["invalid_argument", true],
                ["invalid_argument", true]
            ])
        );
        let shot = &res.frame["value"]["shot"];
        assert_eq!(shot["mimeType"], "image/jpeg");
        assert_eq!(shot["pixelWidth"], 32);
        assert_eq!(shot["pixelHeight"], 16);
        assert_eq!(shot["width"], 16);
        assert_eq!(shot["height"], 8);
        assert_eq!(shot["scale"], 2.0);
        // Must have called screenshot directly without an extra observe.
        let ops = seen_ops.lock().unwrap();
        assert_eq!(ops.len(), 1, "{ops:?}");
        assert_eq!(
            ops[0],
            json!({
                "op": "screenshot",
                "region": {"x": 10, "y": 20, "width": 300, "height": 200},
                "format": "jpeg",
                "quality": 80
            })
        );
        let images = held_images.lock().unwrap();
        assert_eq!(images.len(), 1);
        assert_eq!(images[0].mime_type, "image/jpeg");
    }

    #[tokio::test]
    async fn browser_action_verification_confirms_only_observed_evidence_and_fails_closed() {
        let relay = relay();
        let click_n = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let click_c = click_n.clone();
        let _desktop = FakeDesktop::attach(&relay, move |req| match req {
            ScreenTabRequest::Click { .. } => {
                let n = click_c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let reply = match n {
                    0 => json!({
                        "sent": true,
                        "_verification": {
                            "verdict": "confirmed",
                            "evidence": ["observed:dom_mutated", "observed:url_changed"]
                        }
                    }),
                    1 => json!({
                        "sent": true,
                        "_verification": {
                            "verdict": "confirmed",
                            "evidence": ["unobserved:guess"]
                        }
                    }),
                    2 => json!({
                        "sent": true,
                        "_verification": {
                            "verdict": "confirmed",
                            "evidence": []
                        }
                    }),
                    _ => json!({"sent": true}),
                };
                Some(ok(Some(reply)))
            }
            other => desktop(other),
        });
        let s = supervisor(&relay, None);

        let res = cell(
            &s,
            "turn-ver",
            "c-ver",
            r#"
            const t = await screen.openTab({url: 'http://localhost:3000'});
            const r0 = await t.click('#a', { verify: true });
            const r1 = await t.click('#b', { verify: true });
            const r2 = await t.click('#c', { verify: true });
            const r3 = await t.click('#d', { verify: true });
            return {
                verdicts: [r0.verdict, r1.verdict, r2.verdict, r3.verdict],
                r0Evidence: r0.result.debug.evidence,
                r0HasRawVerification: '_verification' in r0.result.debug.value,
                r1HasRawVerification: '_verification' in r1.result.debug.value
            };
            "#,
        )
        .await;
        assert_eq!(res.frame["status"], "completed", "{}", res.frame);
        assert_eq!(
            res.frame["value"],
            json!({
                "verdicts": ["confirmed", "unverifiable", "unverifiable", "unverifiable"],
                "r0Evidence": ["observed:dom_mutated", "observed:url_changed"],
                "r0HasRawVerification": false,
                "r1HasRawVerification": false
            }),
            "{}",
            res.frame
        );
    }

    /// R1-P2-2: when either the desktop or host truncates an observation, it must not be used as
    /// a diff base; the next `observe({ diff: true })` returns `"mode": "full"` with
    /// `"resetReason": "base_truncated"`.
    #[tokio::test]
    async fn tab_observe_resets_to_full_with_base_truncated_after_host_or_desktop_truncation() {
        // Case A: desktop-reported truncation (`truncated: true` in payload).
        {
            let relay = relay();
            let step = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let step_c = step.clone();
            let _desktop = FakeDesktop::attach(&relay, move |req| match req {
                ScreenTabRequest::Observe { .. } => {
                    let n = step_c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let truncated = n == 0;
                    Some(ok(Some(json!({
                        "version": 1,
                        "surfaceGeneration": 10,
                        "url": "https://app.example/",
                        "title": "App",
                        "frames": [],
                        "elements": [
                            {"frameId": "f", "backendNodeId": 10, "role": "button", "name": "Keep"}
                        ],
                        "truncated": truncated,
                        "omitted": {"total": 0, "byReason": {}}
                    }))))
                }
                other => desktop(other),
            });
            let s = supervisor(&relay, None);
            let res = cell(
                &s,
                "turn-trunc-desk",
                "c-trunc-desk",
                r#"
                const t = await screen.openTab({url: 'https://app.example/'});
                const o1 = await t.observe();
                const o2 = await t.observe({ diff: true });
                return {
                    o1Truncated: o1.truncated,
                    o2Mode: o2.mode,
                    o2ResetReason: o2.resetReason
                };
                "#,
            )
            .await;
            assert_eq!(res.frame["status"], "completed", "{}", res.frame);
            assert_eq!(
                res.frame["value"],
                json!({
                    "o1Truncated": true,
                    "o2Mode": "full",
                    "o2ResetReason": "base_truncated"
                }),
                "{}",
                res.frame
            );
        }

        // Case B: host-side truncation (`truncate_observation_to_fit` cuts payload to fit returnBytes).
        {
            let relay = relay();
            let step = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let step_c = step.clone();
            let _desktop = FakeDesktop::attach(&relay, move |req| match req {
                ScreenTabRequest::Observe { .. } => {
                    let n = step_c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let elements = if n == 0 {
                        json!([
                            {"frameId": "f", "backendNodeId": 10, "role": "button", "name": "Keep"},
                            {"frameId": "f", "backendNodeId": 20, "role": "article", "name": "Huge", "text": "x".repeat(4000)}
                        ])
                    } else {
                        json!([
                            {"frameId": "f", "backendNodeId": 10, "role": "button", "name": "Keep"}
                        ])
                    };
                    Some(ok(Some(json!({
                        "version": 1,
                        "surfaceGeneration": 10,
                        "url": "https://app.example/",
                        "title": "App",
                        "frames": [],
                        "elements": elements,
                        "truncated": false,
                        "omitted": {"total": 0, "byReason": {}}
                    }))))
                }
                other => desktop(other),
            });
            let s = supervisor(&relay, None);
            let res = cell_with_limits(
                &s,
                "turn-trunc-host",
                "c-trunc-host",
                r#"
                const t = await screen.openTab({url: 'https://app.example/'});
                const o1 = await t.observe();
                const o2 = await t.observe({ diff: true });
                return {
                    o1Truncated: o1.truncated,
                    o2Mode: o2.mode,
                    o2ResetReason: o2.resetReason
                };
                "#,
                json!({"returnBytes": 1024}),
            )
            .await;
            assert_eq!(res.frame["status"], "completed", "{}", res.frame);
            assert_eq!(
                res.frame["value"],
                json!({
                    "o1Truncated": true,
                    "o2Mode": "full",
                    "o2ResetReason": "base_truncated"
                }),
                "{}",
                res.frame
            );
        }
    }

    /// R1-P3-2: invalid `ScreenRelaySecretValue` (>8192 chars or disallowed control characters)
    /// must fail with `invalid_argument` and `effectStarted: false` WITHOUT consuming the one-use
    /// secret ref.
    #[tokio::test]
    async fn tab_fill_secret_validation_failure_does_not_burn_one_use_ref() {
        use crate::secrets::{
            FileSecretStore, LedgerError, LedgerRequest, SecretRequestLedger, SecretRequests,
            system_clock,
        };
        use goat2_contracts::{
            RequestId, SecretRequest, SecretRequestAnswer, SecretRequestAnswerInput,
            SecretRequestKind, SecretRequestStatus, ThreadId,
        };

        struct MemLedger(std::sync::Mutex<std::collections::HashMap<String, SecretRequest>>);
        #[async_trait::async_trait]
        impl SecretRequestLedger for MemLedger {
            async fn load(
                &self,
                _thread_id: &ThreadId,
                request_id: &RequestId,
            ) -> Result<Option<LedgerRequest>, LedgerError> {
                Ok(self
                    .0
                    .lock()
                    .unwrap()
                    .get(request_id.as_str())
                    .cloned()
                    .map(|request| LedgerRequest {
                        request,
                        asker_active: true,
                    }))
            }
            async fn scope(&self, _thread_id: &ThreadId) -> Result<String, LedgerError> {
                Ok("proj-1".into())
            }
            async fn record(
                &self,
                _thread_id: &ThreadId,
                request: &SecretRequest,
            ) -> Result<(), LedgerError> {
                self.0
                    .lock()
                    .unwrap()
                    .insert(request.request_id.as_str().to_owned(), request.clone());
                Ok(())
            }
        }

        let scratch = std::path::PathBuf::from(std::env::var_os("HOME").unwrap())
            .join(".cache/goat2/scratch/w2c");
        std::fs::create_dir_all(&scratch).unwrap();
        let dir = tempfile::tempdir_in(&scratch).unwrap();
        let store = Arc::new(FileSecretStore::open(dir.path()).unwrap());
        let ledger = Arc::new(MemLedger(std::sync::Mutex::new(
            std::collections::HashMap::new(),
        )));
        let secrets =
            Arc::new(SecretRequests::new(store, ledger.clone(), None, system_clock()).unwrap());
        let tid = ThreadId::new("t");

        let save_bad = async |id: &str, secret: String| {
            ledger.0.lock().unwrap().insert(
                id.to_owned(),
                SecretRequest {
                    request_id: RequestId::from(id),
                    kind: SecretRequestKind::Secret,
                    label: "cred".into(),
                    reason: "login".into(),
                    placeholder: None,
                    delivery: None,
                    status: SecretRequestStatus::Pending,
                    site_origin: Some("https://app.example".into()),
                    requested_by: tid.clone(),
                    device: None,
                },
            );
            secrets
                .answer(SecretRequestAnswerInput {
                    thread_id: tid.clone(),
                    request_id: RequestId::from(id),
                    answer: SecretRequestAnswer::Save { secret },
                })
                .await
                .unwrap();
            secrets.saved_ref(&tid, &RequestId::from(id)).unwrap()
        };

        let oversized_ref = save_bad("req-oversized", "x".repeat(8193)).await;
        let ctrl_ref = save_bad("req-ctrl", "bad\x00secret".into()).await;

        let fill_sent = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let fill_sent_c = fill_sent.clone();
        let relay = relay();
        let _desktop = FakeDesktop::attach(&relay, move |req| match req {
            ScreenTabRequest::Status { .. } => Some(ok(Some(
                json!({"url": "https://app.example/login", "title": "Login", "phase": "loaded"}),
            ))),
            ScreenTabRequest::FillSecret { .. } => {
                fill_sent_c.store(true, std::sync::atomic::Ordering::SeqCst);
                Some(ok(Some(json!({"filled": true, "delivery": "complete"}))))
            }
            other => desktop(other),
        });
        let s = supervisor(&relay, None).with_secret_requests(Some(secrets.clone()));

        let res = cell(
            &s,
            "turn-bad-sec",
            "c-bad-sec",
            &format!(
                r#"
                const t = await screen.openTab({{url: 'https://app.example/login'}});
                const out = [];
                for (const ref of ['{}', '{}']) {{
                    try {{ await t.fillSecret('#pw', ref); out.push('ok'); }}
                    catch (e) {{ out.push([e.code, e.nothingSent, e.effectStarted]); }}
                }}
                return out;
                "#,
                oversized_ref.as_str(),
                ctrl_ref.as_str(),
            ),
        )
        .await;
        assert_eq!(res.frame["status"], "completed", "{}", res.frame);
        assert_eq!(
            res.frame["value"],
            json!([
                ["invalid_argument", true, false],
                ["invalid_argument", true, false]
            ]),
            "{}",
            res.frame
        );
        assert!(
            !fill_sent.load(std::sync::atomic::Ordering::SeqCst),
            "invalid secret must never be dispatched to desktop"
        );
        // Both one-use refs must remain intact in the store.
        assert!(
            secrets
                .saved_ref(&tid, &RequestId::from("req-oversized"))
                .is_some(),
            "oversized secret ref must not be burned on validation failure"
        );
        assert!(
            secrets
                .saved_ref(&tid, &RequestId::from("req-ctrl"))
                .is_some(),
            "control-char secret ref must not be burned on validation failure"
        );
    }

    #[tokio::test]
    async fn tab_upload_enforces_authorized_roots_and_o_nofollow_before_dispatch() {
        let workspace = tempfile::TempDir::new().unwrap();
        let outside = tempfile::TempDir::new().unwrap();
        let good_file = workspace.path().join("doc.txt");
        let outside_file = outside.path().join("secret.txt");
        std::fs::write(&good_file, "ok").unwrap();
        std::fs::write(&outside_file, "secret").unwrap();
        #[cfg(unix)]
        let symlink_escape = {
            let link = workspace.path().join("escape.txt");
            std::os::unix::fs::symlink(&outside_file, &link).unwrap();
            link
        };

        let uploaded_seen = Arc::new(std::sync::Mutex::new(Vec::<Vec<String>>::new()));
        let uploaded_seen_c = uploaded_seen.clone();
        let relay = relay();
        let _desktop = FakeDesktop::attach(&relay, move |req| match req {
            ScreenTabRequest::Upload { files, .. } => {
                uploaded_seen_c
                    .lock()
                    .unwrap()
                    .push(files.iter().map(|f| f.as_str().to_owned()).collect());
                Some(ok(None))
            }
            other => desktop(other),
        });

        let mut initial_bindings = super::super::child::Bindings::default();
        initial_bindings.turn = "turn".to_owned();
        let bindings = std::sync::Mutex::new(initial_bindings);
        let images = std::sync::Mutex::new(Vec::new());
        let open_ctx = super::TabCallCtx {
            thread: "t",
            run_id: "run",
            turn_id: "turn",
            cell_id: "c",
            call_id: 1,
            deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
            return_bytes: 65_536,
            image_bytes: 2 * 1024 * 1024,
            cursor_phases: None,
            secret_requests: None,
            binding_hints: &crate::screen::ScreenBindingHints::EMPTY,
            upload_roots: &[],
            site_notes: None,
        };
        let (opened, _) = super::call(
            Some(relay.as_ref()),
            &open_ctx,
            super::TabMethod::Open,
            &json!({"method":"open_tab","args":[{"url":"https://example.test"}]}),
            &bindings,
            &images,
        )
        .await;
        let tab_ref = opened["result"]["v"]["targetRef"].clone();
        assert_eq!(tab_ref["kind"], "tab");

        // 1. Empty upload_roots fails closed even for a valid regular file
        let (denied_no_root, landed) = super::call(
            Some(relay.as_ref()),
            &open_ctx,
            super::TabMethod::Upload,
            &json!({"method":"tab_upload","targetRef":tab_ref,"args":[{"targetRef":tab_ref,"selector":"#f","files":[good_file.to_str().unwrap()]}]}),
            &bindings,
            &images,
        )
        .await;
        assert!(!landed);
        assert_eq!(denied_no_root["error"]["code"], "invalid_argument");

        let allowed_roots = vec![workspace.path().to_path_buf()];
        let scoped_ctx = super::TabCallCtx {
            upload_roots: &allowed_roots,
            ..open_ctx
        };

        // 2. Outside-root file is refused before touching TabPort
        let (denied_outside, landed) = super::call(
            Some(relay.as_ref()),
            &scoped_ctx,
            super::TabMethod::Upload,
            &json!({"method":"tab_upload","targetRef":tab_ref,"args":[{"targetRef":tab_ref,"selector":"#f","files":[outside_file.to_str().unwrap()]}]}),
            &bindings,
            &images,
        )
        .await;
        assert!(!landed);
        assert_eq!(denied_outside["error"]["code"], "invalid_argument");

        // 3. Symlink escape inside root is refused via O_NOFOLLOW before touching TabPort
        #[cfg(unix)]
        {
            let (denied_symlink, landed) = super::call(
                Some(relay.as_ref()),
                &scoped_ctx,
                super::TabMethod::Upload,
                &json!({"method":"tab_upload","targetRef":tab_ref,"args":[{"targetRef":tab_ref,"selector":"#f","files":[symlink_escape.to_str().unwrap()]}]}),
                &bindings,
                &images,
            )
            .await;
            assert!(!landed);
            assert_eq!(denied_symlink["error"]["code"], "invalid_argument");
        }

        assert!(
            uploaded_seen.lock().unwrap().is_empty(),
            "refused upload paths must never reach TabPort"
        );

        // 4. Valid regular file strictly inside upload_roots succeeds and sends an immutable staged
        // copy (immune to subsequent workspace TOCTOU swaps) preserving filename and bytes.
        let (allowed, _) = super::call(
            Some(relay.as_ref()),
            &scoped_ctx,
            super::TabMethod::Upload,
            &json!({"method":"tab_upload","targetRef":tab_ref,"args":[{"targetRef":tab_ref,"selector":"#f","files":[good_file.to_str().unwrap()]}]}),
            &bindings,
            &images,
        )
        .await;
        assert!(
            allowed.get("error").is_none(),
            "unexpected error: {allowed}"
        );
        // Swap the workspace file to a symlink to outside_file right after upload dispatch;
        // the staged path passed to TabPort must still contain the original authorized bytes.
        std::fs::remove_file(&good_file).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside_file, &good_file).unwrap();
        let seen = uploaded_seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].len(), 1);
        let staged_path = std::path::Path::new(&seen[0][0]);
        assert_eq!(
            staged_path.file_name().and_then(|s| s.to_str()),
            Some("doc.txt")
        );
        assert_eq!(std::fs::read_to_string(staged_path).unwrap(), "ok");
        assert_ne!(staged_path, std::fs::canonicalize(&outside_file).unwrap());
    }

    #[tokio::test]
    async fn site_notes_deliver_once_on_tab_bind_observe_read_status_and_keep_desktop_note() {
        use crate::screen::site_notes::SiteNotesStore;

        let relay = relay();
        let store = Arc::new(SiteNotesStore::new());
        for (origin, text) in [
            ("https://next.example", "next origin procedure"),
            ("https://read.example", "read origin procedure"),
            ("https://status.example", "status origin procedure"),
        ] {
            store.record_visit("seed-thread", origin);
            store.write_agent("seed-thread", origin, text).unwrap();
        }

        let _desktop = FakeDesktop::attach(&relay, |req| match req {
            ScreenTabRequest::Open { url } => Some(ScreenTabOutcome::Ok {
                tab_ref: Some(tab("env:t", "tab-1", 1)),
                value: ScreenRelayValue::new(json!({ "url": url.as_str() })),
                truncated: false,
                receipt: None,
            }),
            ScreenTabRequest::SelectTab { tab_id, .. } => {
                let id = tab_id.as_ref().map(|t| t.as_str()).unwrap_or("tab-2");
                if id == "tab-desktop-note" {
                    Some(ScreenTabOutcome::Ok {
                        tab_ref: Some(tab("env:t", "tab-desktop-note", 1)),
                        value: ScreenRelayValue::new(json!({
                            "tab": {"tabId": "tab-desktop-note", "url": "https://github.com/custom"},
                            "siteNote": "explicit desktop site note"
                        })),
                        truncated: false,
                        receipt: None,
                    })
                } else {
                    Some(ScreenTabOutcome::Ok {
                        tab_ref: Some(tab("env:t", "tab-2", 1)),
                        value: ScreenRelayValue::new(json!({
                            "owner": "agent",
                            "url": "https://github.com/selected"
                        })),
                        truncated: false,
                        receipt: None,
                    })
                }
            }
            ScreenTabRequest::Navigate { .. } => Some(ok(Some(json!({
                "url": "https://next.example/page"
            })))),
            ScreenTabRequest::Observe { .. } => Some(ok(Some(json!({
                "version": 1,
                "url": "https://next.example/page",
                "title": "Next",
                "surfaceGeneration": 2,
                "elements": [],
                "truncated": false,
                "omitted": {"total": 0, "byReason": {}}
            })))),
            ScreenTabRequest::ReadPage { .. } => Some(ok(Some(json!({
                "url": "https://read.example/article",
                "text": "body"
            })))),
            ScreenTabRequest::Status { .. } => Some(ok(Some(json!({
                "url": "https://status.example/home",
                "title": "Status",
                "navPhase": "loaded"
            })))),
            other => desktop(other),
        });

        let s = supervisor(&relay, None).with_site_notes(Some(store.clone()));

        // 1. openTab delivers the GitHub seed note once; second select_tab on same origin gets none;
        //    explicit desktop-supplied siteNote is never clobbered.
        //    goto + observe / read / status each deliver their new origin's note into tab.note once.
        let r1 = cell(
            &s,
            "turn-notes",
            "n1",
            "const t1 = await screen.openTab({url: 'https://github.com/org/repo'}); \
             const openNote = t1.note ?? null; \
             const t2 = await screen.tab('tab-2'); \
             const secondSameOrigin = t2.note ?? null; \
             const t3 = await screen.tab('tab-desktop-note'); \
             const desktopNote = t3.note ?? null; \
             await t1.goto('https://next.example/page'); \
             await t1.observe(); \
             const afterObserve = t1.note ?? null; \
             await t1.read(); \
             const afterRead = t1.note ?? null; \
             await t1.status(); \
             const afterStatus = t1.note ?? null; \
             return { openNote, secondSameOrigin, desktopNote, afterObserve, afterRead, afterStatus };",
        )
        .await;
        assert_eq!(r1.frame["status"], json!("completed"), "{}", r1.frame);
        let val = &r1.frame["value"];
        assert!(
            val["openNote"]
                .as_str()
                .is_some_and(|s| s.contains("Site notes for https://github.com")
                    && s.contains("Search repositories")),
            "openNote={}",
            val["openNote"]
        );
        assert!(
            val["secondSameOrigin"].is_null(),
            "same origin must deliver once: {}",
            val["secondSameOrigin"]
        );
        assert_eq!(val["desktopNote"], json!("explicit desktop site note"));
        assert!(
            val["afterObserve"]
                .as_str()
                .is_some_and(|s| s.contains("next origin procedure")),
            "afterObserve={}",
            val["afterObserve"]
        );
        assert!(
            val["afterRead"]
                .as_str()
                .is_some_and(|s| s.contains("read origin procedure")),
            "afterRead={}",
            val["afterRead"]
        );
        assert!(
            val["afterStatus"]
                .as_str()
                .is_some_and(|s| s.contains("status origin procedure")),
            "afterStatus={}",
            val["afterStatus"]
        );

        // Thread "t" touched all visited origins, allowing write_agent.
        assert!(store.has_touched("t", "https://github.com"));
        assert!(store.has_touched("t", "https://next.example"));
        assert!(store.has_touched("t", "https://read.example"));
        assert!(store.has_touched("t", "https://status.example"));
        store
            .write_agent("t", "https://next.example", "updated by agent")
            .unwrap();

        // A second cell on the same thread gets no repeat delivery for https://next.example.
        let r2 = cell(
            &s,
            "turn-notes",
            "n2",
            "const t = await screen.openTab({url: 'https://next.example/other'}); return t.note ?? null;",
        )
        .await;
        assert_eq!(r2.frame["value"], Value::Null, "{}", r2.frame);
    }

    #[tokio::test]
    async fn site_notes_omitted_when_return_budget_too_small_and_delivered_later() {
        use crate::screen::site_notes::SiteNotesStore;

        let store = Arc::new(SiteNotesStore::new());
        store.record_visit("seed-thread", "https://tight.example");
        store
            .write_agent("seed-thread", "https://tight.example", &"x".repeat(400))
            .unwrap();

        let relay = relay();
        let _desktop = FakeDesktop::attach(&relay, |req| match req {
            ScreenTabRequest::Open { url } => Some(ScreenTabOutcome::Ok {
                tab_ref: Some(tab("env:t", "tab-tight", 1)),
                value: ScreenRelayValue::new(json!({ "url": url.as_str() })),
                truncated: false,
                receipt: None,
            }),
            ScreenTabRequest::Status { .. } => Some(ok(Some(json!({
                "url": "https://tight.example/page",
                "title": "Tight",
                "navPhase": "loaded"
            })))),
            other => desktop(other),
        });

        let mut bindings_inner = crate::screen::child::Bindings::default();
        bindings_inner.turn = "turn-tight".to_owned();
        let tabs = std::sync::Mutex::new(bindings_inner);
        let images = std::sync::Mutex::new(Vec::new());
        // Budget large enough for open_tab's {targetRef, tab} (~220 bytes), too small for the 400+ byte siteNote.
        let open_ctx = super::TabCallCtx {
            thread: "t",
            run_id: "r",
            turn_id: "turn-tight",
            cell_id: "c1",
            call_id: 1,
            deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
            return_bytes: 320,
            image_bytes: 1_048_576,
            cursor_phases: None,
            secret_requests: None,
            binding_hints: &crate::screen::ScreenBindingHints::EMPTY,
            upload_roots: &[],
            site_notes: Some(store.as_ref()),
        };
        let open_frame = json!({
            "method": "open_tab",
            "args": [{"url": "https://tight.example/page"}]
        });
        let (open_body, _effecting) = super::call(
            Some(relay.as_ref()),
            &open_ctx,
            super::TabMethod::Open,
            &open_frame,
            &tabs,
            &images,
        )
        .await;
        assert!(
            open_body.get("result").is_some(),
            "open_tab must succeed by omitting oversized siteNote: {open_body}"
        );
        assert!(
            open_body["result"]["v"].get("siteNote").is_none(),
            "siteNote must be stripped when over return_bytes: {open_body}"
        );
        let target_ref = open_body["result"]["v"]["targetRef"].clone();

        // A later status() with generous return_bytes must still receive the undelivered siteNote.
        let status_ctx = super::TabCallCtx {
            thread: "t",
            run_id: "r",
            turn_id: "turn-tight",
            cell_id: "c2",
            call_id: 2,
            deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
            return_bytes: 4_096,
            image_bytes: 1_048_576,
            cursor_phases: None,
            secret_requests: None,
            binding_hints: &crate::screen::ScreenBindingHints::EMPTY,
            upload_roots: &[],
            site_notes: Some(store.as_ref()),
        };
        let status_frame = json!({
            "method": "tab_status",
            "targetRef": target_ref,
            "args": [{"targetRef": target_ref}]
        });
        let (status_body, _) = super::call(
            Some(relay.as_ref()),
            &status_ctx,
            super::TabMethod::Status,
            &status_frame,
            &tabs,
            &images,
        )
        .await;
        assert!(
            status_body["result"]["v"]["siteNote"]
                .as_str()
                .is_some_and(|s| s.contains("Site notes for https://tight.example")),
            "siteNote must still deliver on later call: {status_body}"
        );
    }

    #[tokio::test]
    async fn site_notes_unverified_open_does_not_touch_while_desktop_sitenote_with_verified_url_does()
     {
        use crate::screen::site_notes::SiteNotesStore;

        let store = Arc::new(SiteNotesStore::new());
        let relay = relay();
        let _desktop = FakeDesktop::attach(&relay, |req| match req {
            // Unverified open: desktop omits tab.url completely and status is unavailable.
            ScreenTabRequest::Open { .. } => Some(ScreenTabOutcome::Ok {
                tab_ref: Some(tab("env:t", "tab-no-url", 1)),
                value: None,
                truncated: false,
                receipt: None,
            }),
            ScreenTabRequest::Status { .. } => Some(ScreenTabOutcome::Refused {
                reason: goat2_contracts::screen_relay::ScreenTabRefusalReason::Unavailable,
                receipt: None,
            }),
            // Desktop supplies explicit siteNote AND verified tab.url.
            ScreenTabRequest::SelectTab { .. } => Some(ScreenTabOutcome::Ok {
                tab_ref: Some(tab("env:t", "tab-desktop-verified", 1)),
                value: ScreenRelayValue::new(json!({
                    "tab": {"tabId": "tab-desktop-verified", "url": "https://verified-desktop.example/home"},
                    "siteNote": "explicit desktop note"
                })),
                truncated: false,
                receipt: None,
            }),
            other => desktop(other),
        });

        let s = supervisor(&relay, None).with_site_notes(Some(store.clone()));
        let r = cell(
            &s,
            "turn-verified",
            "v1",
            "const t1 = await screen.openTab({url: 'https://github.com/org/repo'}); \
             const t2 = await screen.tab('tab-desktop-verified'); \
             return { openNote: t1.note ?? null, desktopNote: t2.note ?? null };",
        )
        .await;
        assert_eq!(r.frame["status"], json!("completed"), "{}", r.frame);
        assert!(
            r.frame["value"]["openNote"].is_null(),
            "open without verified desktop url must not deliver siteNote: {}",
            r.frame["value"]
        );
        assert!(
            !store.has_touched("t", "https://github.com"),
            "open without verified desktop url must not mark requested origin as touched"
        );
        assert_eq!(
            r.frame["value"]["desktopNote"],
            json!("explicit desktop note")
        );
        assert!(
            store.has_touched("t", "https://verified-desktop.example"),
            "desktop-supplied siteNote with verified url must still record origin touch"
        );
    }

    #[tokio::test]
    async fn site_notes_read_and_write_via_tab_methods_enforce_touch_secrets_and_unavailable() {
        use crate::screen::site_notes::SiteNotesStore;

        let store = Arc::new(SiteNotesStore::new());
        let relay = relay();
        let _desktop = FakeDesktop::attach(&relay, |req| match req {
            ScreenTabRequest::Open { url } => Some(ScreenTabOutcome::Ok {
                tab_ref: Some(tab("env:t", "tab-rw", 1)),
                value: ScreenRelayValue::new(json!({ "url": url.as_str() })),
                truncated: false,
                receipt: None,
            }),
            ScreenTabRequest::Navigate { url, .. } => Some(ok(Some(json!({
                "url": url.as_str()
            })))),
            other => desktop(other),
        });

        let s = supervisor(&relay, None).with_site_notes(Some(store.clone()));
        let r = cell(
            &s,
            "turn-rw",
            "rw1",
            "const t = await screen.openTab({url: 'https://github.com/org/repo'}); \
             const seedRead = await t.readSiteNote(); \
             await t.goto('https://alpha.example/docs'); \
             const emptyRead = await t.readSiteNote(); \
             const writeRes = await t.writeSiteNote('Use search filters.'); \
             const updatedNote = t.note ?? null; \
             const afterRead = await t.readSiteNote(); \
             const ghRead = await t.readSiteNote('https://github.com/other'); \
             let untouchedReadErr = null; \
             try { await t.readSiteNote('https://never-opened.example'); } catch (e) { untouchedReadErr = { code: e.code, message: e.message }; } \
             let untouchedWriteErr = null; \
             try { await t.writeSiteNote('guide', 'https://never-opened.example'); } catch (e) { untouchedWriteErr = { code: e.code, message: e.message }; } \
             let secretErr = null; \
             try { await t.writeSiteNote('password is hunter2'); } catch (e) { secretErr = { code: e.code, message: e.message }; } \
             await t.writeSiteNote('Cross-origin github note', 'https://github.com'); \
             const noteAfterCrossWrite = t.note ?? null; \
             return { seedRead, emptyRead, writeRes, updatedNote, afterRead, ghRead, untouchedReadErr, untouchedWriteErr, secretErr, noteAfterCrossWrite };",
        )
        .await;
        assert_eq!(r.frame["status"], json!("completed"), "{}", r.frame);
        let v = &r.frame["value"];
        assert_eq!(v["seedRead"]["note"]["author"], json!("seed"));
        assert!(v["emptyRead"]["note"].is_null(), "{}", v["emptyRead"]);
        assert_eq!(v["writeRes"]["ok"], json!(true));
        assert!(
            v["updatedNote"]
                .as_str()
                .is_some_and(|s| s.contains("Use search filters.")),
            "{}",
            v["updatedNote"]
        );
        assert_eq!(v["afterRead"]["note"]["text"], json!("Use search filters."));
        assert_eq!(v["afterRead"]["note"]["author"], json!("agent"));
        assert_eq!(v["ghRead"]["note"]["author"], json!("seed"));
        assert_eq!(v["untouchedReadErr"]["code"], json!("invalid_argument"));
        assert_eq!(v["untouchedWriteErr"]["code"], json!("invalid_argument"));
        assert_eq!(v["secretErr"]["code"], json!("invalid_argument"));
        assert!(
            v["secretErr"]["message"]
                .as_str()
                .is_some_and(|m| m.contains("fillSecret") && m.contains("handoff.create")),
            "{}",
            v["secretErr"]
        );
        assert_eq!(v["noteAfterCrossWrite"], v["updatedNote"]);

        // Read-only degraded store still passively delivers static seeds on open, but fails
        // closed on BOTH explicit readSiteNote() and writeSiteNote() with storage_unavailable.
        let degraded = Arc::new(SiteNotesStore::unavailable("sqlite open denied"));
        let s_degraded = supervisor(&relay, None).with_site_notes(Some(degraded));
        let r_degraded = cell(
            &s_degraded,
            "turn-degraded",
            "d1",
            "const t = await screen.openTab({url: 'https://github.com/org/repo'}); \
             let readErr = null; \
             try { await t.readSiteNote(); } catch (e) { readErr = e.code; } \
             let err = null; \
             try { await t.writeSiteNote('cannot persist'); } catch (e) { err = e.code; } \
             return { passiveNote: t.note ?? null, readErr, err };",
        )
        .await;
        assert_eq!(
            r_degraded.frame["status"],
            json!("completed"),
            "{}",
            r_degraded.frame
        );
        assert!(
            r_degraded.frame["value"]["passiveNote"]
                .as_str()
                .is_some_and(|s| s.contains("Search repositories")),
            "{}",
            r_degraded.frame["value"]
        );
        assert_eq!(
            r_degraded.frame["value"]["readErr"],
            json!("storage_unavailable")
        );
        assert_eq!(
            r_degraded.frame["value"]["err"],
            json!("storage_unavailable")
        );
    }

    #[tokio::test]
    async fn site_notes_open_without_url_queries_verified_status_and_tracks_redirect_origin() {
        use crate::screen::site_notes::SiteNotesStore;

        let store = Arc::new(SiteNotesStore::new());
        let relay = relay();
        let _desktop = FakeDesktop::attach(&relay, |req| match req {
            // Matches real desktop ScreenRelay.ts:191: open returns { kind: "ok", tabRef } without url.
            ScreenTabRequest::Open { .. } => Some(ScreenTabOutcome::Ok {
                tab_ref: Some(tab("env:t", "tab-redirect", 1)),
                value: None,
                truncated: false,
                receipt: None,
            }),
            ScreenTabRequest::Status { .. } => Some(ok(Some(json!({
                "url": "https://github.com/org/repo",
                "title": "GitHub",
                "navPhase": "loaded"
            })))),
            other => desktop(other),
        });

        let s = supervisor(&relay, None).with_site_notes(Some(store.clone()));
        let r = cell(
            &s,
            "turn-redirect",
            "rd1",
            "const t = await screen.openTab({url: 'http://example.test/start'}); \
             const openNote = t.note ?? null; \
             const readRes = await t.readSiteNote(); \
             const writeRes = await t.writeSiteNote('Redirected origin guide'); \
             const updatedNote = t.note ?? null; \
             return { openNote, readRes, writeRes, updatedNote };",
        )
        .await;
        assert_eq!(r.frame["status"], json!("completed"), "{}", r.frame);
        let v = &r.frame["value"];
        assert!(
            v["openNote"]
                .as_str()
                .is_some_and(|s| s.contains("Site notes for https://github.com")
                    && s.contains("Search repositories")),
            "expected redirected github seed on openTab: {}",
            v["openNote"]
        );
        assert_eq!(v["readRes"]["note"]["origin"], json!("https://github.com"));
        assert_eq!(v["readRes"]["note"]["author"], json!("seed"));
        assert_eq!(v["writeRes"]["ok"], json!(true));
        assert_eq!(v["writeRes"]["origin"], json!("https://github.com"));
        assert!(
            v["updatedNote"]
                .as_str()
                .is_some_and(|s| s.contains("Redirected origin guide")),
            "{}",
            v["updatedNote"]
        );
        assert!(store.has_touched("t", "https://github.com"));
        assert!(
            !store.has_touched("t", "http://example.test"),
            "requested URL before redirect must never be marked touched"
        );

        // If `status` returns a non-http(s) URL (e.g. `about:blank`), keep the opened tab cleanly
        // without forging an unverified URL or marking any origin touched.
        let relay_blank = self::relay();
        let _desktop_blank = FakeDesktop::attach(&relay_blank, |req| match req {
            ScreenTabRequest::Open { .. } => Some(ScreenTabOutcome::Ok {
                tab_ref: Some(tab("env:t", "tab-blank", 1)),
                value: None,
                truncated: false,
                receipt: None,
            }),
            ScreenTabRequest::Status { .. } => Some(ok(Some(json!({
                "url": "about:blank",
                "navPhase": "loaded"
            })))),
            other => desktop(other),
        });
        let store_blank = Arc::new(SiteNotesStore::new());
        let s_blank = supervisor(&relay_blank, None).with_site_notes(Some(store_blank.clone()));
        let r_blank = cell(
            &s_blank,
            "turn-blank",
            "b1",
            "const t = await screen.openTab({url: 'https://github.com/org/repo'}); \
             let readErr = null; \
             try { await t.readSiteNote(); } catch (e) { readErr = e.code; } \
             return { tabId: t.tabId, note: t.note ?? null, readErr };",
        )
        .await;
        assert_eq!(
            r_blank.frame["status"],
            json!("completed"),
            "{}",
            r_blank.frame
        );
        assert_eq!(r_blank.frame["value"]["tabId"], json!("tab-blank"));
        assert!(r_blank.frame["value"]["note"].is_null());
        assert_eq!(r_blank.frame["value"]["readErr"], json!("invalid_argument"));
        assert!(!store_blank.has_touched("t", "https://github.com"));
    }

    #[tokio::test]
    async fn site_notes_write_marks_landed_and_preserves_possible_commit_on_small_budget() {
        use crate::screen::site_notes::SiteNotesStore;

        let store = Arc::new(SiteNotesStore::new());
        let relay = relay();
        let _desktop = FakeDesktop::attach(&relay, |req| match req {
            ScreenTabRequest::Open { url } => Some(ScreenTabOutcome::Ok {
                tab_ref: Some(tab("env:t", "tab-landed", 1)),
                value: ScreenRelayValue::new(json!({ "url": url.as_str() })),
                truncated: false,
                receipt: None,
            }),
            other => desktop(other),
        });

        let s = supervisor(&relay, None).with_site_notes(Some(store.clone()));
        let r = cell(
            &s,
            "turn-landed",
            "l1",
            "const t = await screen.openTab({url: 'https://landed.example/home'}); \
             await t.writeSiteNote('persisted guidance'); \
             let errCode = null; \
             let errEffectStarted = null; \
             try { await t.writeSiteNote('password is hunter2'); } catch (e) { errCode = e.code; errEffectStarted = e.effectStarted; } \
             return { errCode, errEffectStarted };",
        )
        .await;
        assert_eq!(r.frame["status"], json!("completed"), "{}", r.frame);
        assert_eq!(r.frame["value"]["errCode"], json!("invalid_argument"));
        assert_eq!(r.frame["value"]["errEffectStarted"], json!(false));
        // open_tab (call 1) and committed write_site_note (call 2) are both landed;
        // refused secret write (call 3) is NOT landed.
        assert_eq!(r.possibly_landed_call_ids, vec![1, 2]);

        // Tiny return_bytes after commit must return possibly_landed (effectStarted = true) and may_have_landed = true.
        let mut bindings_inner = crate::screen::child::Bindings::default();
        bindings_inner.turn = "turn-tight-write".to_owned();
        let tabs = std::sync::Mutex::new(bindings_inner);
        let images = std::sync::Mutex::new(Vec::new());
        let open_ctx = super::TabCallCtx {
            thread: "t",
            run_id: "r",
            turn_id: "turn-tight-write",
            cell_id: "cw1",
            call_id: 1,
            deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
            return_bytes: 4_096,
            image_bytes: 1_048_576,
            cursor_phases: None,
            secret_requests: None,
            binding_hints: &crate::screen::ScreenBindingHints::EMPTY,
            upload_roots: &[],
            site_notes: Some(store.as_ref()),
        };
        let open_reply = super::call_with_delivery(
            Some(relay.as_ref()),
            &open_ctx,
            super::TabMethod::Open,
            &json!({"method": "open_tab", "args": [{"url": "https://tiny-reply.example/page"}]}),
            &tabs,
            &images,
        )
        .await;
        let target_ref = open_reply.body["result"]["v"]["targetRef"].clone();

        let tiny_write_ctx = super::TabCallCtx {
            return_bytes: 16,
            call_id: 2,
            cell_id: "cw2",
            ..open_ctx
        };
        let write_reply = super::call_with_delivery(
            Some(relay.as_ref()),
            &tiny_write_ctx,
            super::TabMethod::WriteSiteNote,
            &json!({
                "method": "write_site_note",
                "targetRef": target_ref,
                "args": [{"targetRef": target_ref, "text": "saved despite tiny reply cap"}]
            }),
            &tabs,
            &images,
        )
        .await;
        assert!(
            write_reply.may_have_landed,
            "committed write with oversized reply must keep may_have_landed=true: {}",
            write_reply.body
        );
        assert_eq!(write_reply.body["error"]["code"], json!("reply_too_large"));
        assert_eq!(write_reply.body["error"]["effectStarted"], json!(true));
        assert_eq!(
            write_reply.body["error"]["safety"]["possibleCommit"],
            json!(true)
        );
        assert_eq!(
            store.note_for("https://tiny-reply.example").map(|n| n.text),
            Some("saved despite tiny reply cap".to_owned())
        );
    }

    #[tokio::test]
    async fn df804_list_tabs_fast_fails_within_bounded_timeout_instead_of_hanging_30s() {
        tokio::time::pause();
        let relay = relay();
        // Fake desktop that accepts list_tabs frames (written = true) but never answers.
        let _desktop = FakeDesktop::attach(&relay, |_request| None);
        let mut bindings_inner = crate::screen::child::Bindings::default();
        bindings_inner.turn = "turn-df804".to_owned();
        let tabs = std::sync::Mutex::new(bindings_inner);
        let images = std::sync::Mutex::new(Vec::new());
        let start = tokio::time::Instant::now();
        let ctx = super::TabCallCtx {
            thread: "t",
            run_id: "r1",
            turn_id: "turn-df804",
            cell_id: "c1",
            call_id: 1,
            deadline: start + std::time::Duration::from_secs(30),
            return_bytes: 16_384,
            image_bytes: 1_048_576,
            cursor_phases: None,
            secret_requests: None,
            binding_hints: &crate::screen::ScreenBindingHints::EMPTY,
            upload_roots: &[],
            site_notes: None,
        };
        let (body, may_have_landed) = super::call(
            Some(relay.as_ref()),
            &ctx,
            super::TabMethod::ListTabs,
            &json!({"method": "list_tabs", "args": [{}]}),
            &tabs,
            &images,
        )
        .await;
        let elapsed = start.elapsed();
        assert!(!may_have_landed);
        assert_eq!(body["error"]["code"], json!("no_answer"));
        assert_eq!(body["error"]["effectStarted"], json!(false));
        assert!(
            elapsed < std::time::Duration::from_secs(15),
            "list_tabs must fast-fail well before 30s outer deadline, took {elapsed:?}"
        );
    }

    #[tokio::test]
    async fn df804_list_tabs_recovers_on_retry_after_transient_relay_stall() {
        tokio::time::pause();
        let relay = relay();
        let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let attempts_cb = attempts.clone();
        // First list_tabs attempt hangs (returns None -> times out at bounded attempt timeout);
        // second attempt succeeds cleanly and returns the tab list.
        let _desktop = FakeDesktop::attach(&relay, move |request| match request {
            ScreenTabRequest::ListTabs {} => {
                if attempts_cb.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                    None
                } else {
                    Some(ok(Some(
                        json!({"tabs": [{"tabId": "tab-recovered", "url": "https://example.test/"}]}),
                    )))
                }
            }
            _ => None,
        });
        let mut bindings_inner = crate::screen::child::Bindings::default();
        bindings_inner.turn = "turn-df804-retry".to_owned();
        let tabs = std::sync::Mutex::new(bindings_inner);
        let images = std::sync::Mutex::new(Vec::new());
        let start = tokio::time::Instant::now();
        let ctx = super::TabCallCtx {
            thread: "t",
            run_id: "r1",
            turn_id: "turn-df804-retry",
            cell_id: "c1",
            call_id: 1,
            deadline: start + std::time::Duration::from_secs(30),
            return_bytes: 16_384,
            image_bytes: 1_048_576,
            cursor_phases: None,
            secret_requests: None,
            binding_hints: &crate::screen::ScreenBindingHints::EMPTY,
            upload_roots: &[],
            site_notes: None,
        };
        let (body, may_have_landed) = super::call(
            Some(relay.as_ref()),
            &ctx,
            super::TabMethod::ListTabs,
            &json!({"method": "list_tabs", "args": [{}]}),
            &tabs,
            &images,
        )
        .await;
        assert!(!may_have_landed);
        assert_eq!(
            body["result"]["v"]["tabs"][0]["tabId"],
            json!("tab-recovered"),
            "list_tabs should recover on retry: {body}"
        );
        assert_eq!(attempts.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert!(start.elapsed() < std::time::Duration::from_secs(15));
    }

    #[tokio::test]
    async fn redaction_refusal_next_steps_never_loop_back_to_observe() {
        use goat2_contracts::screen_relay::ScreenTabRefusalReason;

        for (reason, expected_code) in [
            (
                ScreenTabRefusalReason::RedactionRefused,
                "redaction_refused",
            ),
            (
                ScreenTabRefusalReason::RedactionHistoryLost,
                "redaction_history_lost",
            ),
        ] {
            let reason_clone = reason.clone();
            let relay = relay();
            let _desk = FakeDesktop::attach(&relay, move |req| match req {
                ScreenTabRequest::Observe { .. } => Some(ScreenTabOutcome::Refused {
                    reason: reason_clone.clone(),
                    receipt: None,
                }),
                other => desktop(other),
            });
            let s = supervisor(&relay, None);
            let res = cell(
                &s,
                "turn-redact-step",
                &format!("cell-{expected_code}"),
                "const t = await screen.openTab({url:'https://example.test/'}); \
                 try { await t.observe(); return { ok: true }; } \
                 catch (e) { return { code: e.code, nothingSent: e.nothingSent, nextStep: e.nextStep }; }",
            )
            .await;
            assert_eq!(res.frame["status"], json!("completed"), "{}", res.frame);
            assert_eq!(res.frame["value"]["code"], json!(expected_code));
            assert_eq!(res.frame["value"]["nothingSent"], json!(true));
            let next_step = res.frame["value"]["nextStep"]
                .as_str()
                .expect("nextStep string");
            assert!(
                !next_step.contains("observe()"),
                "{expected_code} nextStep must never loop back to observe(): {next_step}"
            );
            assert!(
                next_step.to_ascii_lowercase().contains("sensitive")
                    || next_step.to_ascii_lowercase().contains("redaction"),
                "{expected_code} nextStep should explain redaction/sensitive recovery: {next_step}"
            );
        }
    }

    #[tokio::test]
    async fn post_evaluate_unknown_preserves_evaluation_failed_and_redaction_codes_with_possible_commit()
     {
        use goat2_contracts::screen_relay::{ScreenTabRefusalReason, ScreenTabUnknownReason};

        // 1. Parse-time SyntaxError refusal keeps nothingSent = true (may_have_landed = false).
        {
            let relay = relay();
            let syntax_reason: ScreenTabRefusalReason =
                serde_json::from_value(json!("evaluation_failed")).expect("open enum");
            let _desk = FakeDesktop::attach(&relay, move |req| match req {
                ScreenTabRequest::Evaluate { .. } => Some(ScreenTabOutcome::Refused {
                    reason: syntax_reason.clone(),
                    receipt: None,
                }),
                other => desktop(other),
            });
            let s = supervisor(&relay, None);
            let res = cell(
                &s,
                "turn-eval-p1",
                "cell-eval-syntax",
                "const t = await screen.openTab({url:'https://example.test/'}); \
                 try { await t.evaluate('const x = ;'); return { ok: true }; } \
                 catch (e) { return { code: e.code, nothingSent: e.nothingSent }; }",
            )
            .await;
            assert_eq!(res.frame["status"], json!("completed"), "{}", res.frame);
            assert_eq!(res.frame["value"]["code"], json!("evaluation_failed"));
            assert_eq!(res.frame["value"]["nothingSent"], json!(true));
        }

        // 2. Post-execution unknown reasons preserve exact code AND nothingSent = false (effectStarted / possibleCommit = true).
        for reason_str in [
            "evaluation_failed",
            "redaction_refused",
            "redaction_history_lost",
        ] {
            let relay = relay();
            let reason: ScreenTabUnknownReason =
                serde_json::from_value(json!(reason_str)).expect("open enum");
            let _desk = FakeDesktop::attach(&relay, move |req| match req {
                ScreenTabRequest::Evaluate { .. } => Some(ScreenTabOutcome::Unknown {
                    reason: reason.clone(),
                }),
                other => desktop(other),
            });
            let s = supervisor(&relay, None);
            let res = cell(
                &s,
                "turn-eval-p1",
                &format!("cell-eval-unknown-{reason_str}"),
                "const t = await screen.openTab({url:'https://example.test/'}); \
                 try { await t.evaluate('submitOrder(); return x;'); return { ok: true }; } \
                 catch (e) { return { code: e.code, nothingSent: e.nothingSent, nextStep: e.nextStep }; }",
            )
            .await;
            assert_eq!(res.frame["status"], json!("completed"), "{}", res.frame);
            assert_eq!(
                res.frame["value"]["code"],
                json!(reason_str),
                "{}",
                res.frame
            );
            assert_eq!(
                res.frame["value"]["nothingSent"],
                json!(false),
                "{reason_str} after evaluate must NOT claim nothingSent: {}",
                res.frame
            );
        }
    }

    #[tokio::test]
    async fn tab_observe_selector_diff_scroll_coords_drag_path_and_over_16_calls_in_one_cell() {
        use goat2_contracts::screen_relay::{ScreenTabPoint, ScreenTabTarget};
        let relay = relay();
        let captured_observe = Arc::new(std::sync::Mutex::new(Vec::<Option<String>>::new()));
        let captured_scroll = Arc::new(std::sync::Mutex::new(Vec::<(
            Option<ScreenTabTarget>,
            Option<i32>,
            Option<i32>,
        )>::new()));
        let captured_drag = Arc::new(std::sync::Mutex::new(Vec::<(
            ScreenTabTarget,
            ScreenTabTarget,
        )>::new()));
        let obs_step = Arc::new(std::sync::atomic::AtomicUsize::new(0));

        let obs_c = captured_observe.clone();
        let scr_c = captured_scroll.clone();
        let drg_c = captured_drag.clone();
        let step_c = obs_step.clone();

        let _desktop = FakeDesktop::attach(&relay, move |req| match req {
            ScreenTabRequest::Observe { scope, .. } => {
                obs_c
                    .lock()
                    .unwrap()
                    .push(scope.as_ref().map(|s| s.as_str().to_owned()));
                let n = step_c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let payload = if n == 0 {
                    json!({
                        "version": 1, "surfaceGeneration": 1, "url": "https://grid.example/", "title": "Grid", "frames": [],
                        "elements": [
                            {"frameId": "f", "backendNodeId": 10, "role": "button", "name": "Add to cart"},
                            {"frameId": "f", "backendNodeId": 20, "role": "button", "name": "Add to cart"}
                        ],
                        "truncated": false, "omitted": {"total": 0, "byReason": {}}
                    })
                } else {
                    json!({
                        "version": 1, "surfaceGeneration": 1, "url": "https://grid.example/", "title": "Grid", "frames": [],
                        "elements": [
                            {"frameId": "f", "backendNodeId": 10, "role": "button", "name": "Add to cart"},
                            {"frameId": "f", "backendNodeId": 20, "role": "button", "name": "Remove"}
                        ],
                        "truncated": false, "omitted": {"total": 0, "byReason": {}}
                    })
                };
                Some(ok(Some(payload)))
            }
            ScreenTabRequest::Scroll {
                target,
                delta_x,
                delta_y,
                ..
            } => {
                scr_c
                    .lock()
                    .unwrap()
                    .push((target.clone(), *delta_x, *delta_y));
                Some(ok(Some(json!({}))))
            }
            ScreenTabRequest::Drag { from, to, .. } => {
                drg_c.lock().unwrap().push((from.clone(), to.clone()));
                Some(ok(Some(json!({}))))
            }
            other => desktop(other),
        });
        let s = supervisor(&relay, None);

        // Single cell executes > 20 host calls (well above the old 16-call cap) including
        // observe({ selector, diff: true }), coordinate-targeted scroll, multi-point drag,
        // and semantic locators.
        let res = cell(
            &s,
            "turn-w5",
            "cell-w5-e2e",
            r#"
            const t = await screen.openTab({ url: 'https://grid.example/' });
            const o1 = await t.observe({ selector: '.ag-header' });
            const o2 = await t.observe({ selector: '.ag-header', diff: true });
            await t.scroll({ x: 450, y: 770, deltaY: 1260, deltaX: 0 });
            await t.drag({
              path: [
                { x: 311, y: 263 }, { x: 364, y: 263 }, { x: 407, y: 263 },
                { x: 449, y: 263 }, { x: 492, y: 263 }, { x: 524, y: 263 }
              ],
              steps: 12,
            });
            await t.getByRole('button', { name: 'Remove', exact: true }).click();
            await t.locator('#user-name').fill('standard_user');
            // Perform 16 more status calls to prove > 20 calls succeed in one cell.
            for (let i = 0; i < 16; i++) {
              await t.status();
            }
            return {
              o1Scope: o1.scope,
              o2Mode: o2.mode,
              o2Text: o2.text,
            };
            "#,
        )
        .await;
        assert_eq!(res.frame["status"], json!("completed"), "{}", res.frame);
        assert_eq!(res.frame["value"]["o1Scope"], json!(".ag-header"));
        assert_eq!(res.frame["value"]["o2Mode"], json!("diff"));
        assert!(
            res.frame["value"]["o2Text"]
                .as_str()
                .unwrap()
                .contains("~ [2] button \"Remove\""),
            "{}",
            res.frame
        );
        assert_eq!(
            &captured_observe.lock().unwrap()[..2],
            &[Some(".ag-header".to_owned()), Some(".ag-header".to_owned())]
        );
        assert_eq!(
            *captured_scroll.lock().unwrap(),
            vec![(
                Some(ScreenTabTarget::Point {
                    point: ScreenTabPoint { x: 450, y: 770 },
                }),
                Some(0),
                Some(1260),
            )]
        );
        assert_eq!(
            *captured_drag.lock().unwrap(),
            vec![(
                ScreenTabTarget::Point {
                    point: ScreenTabPoint { x: 311, y: 263 },
                },
                ScreenTabTarget::Point {
                    point: ScreenTabPoint { x: 524, y: 263 },
                },
            )]
        );
    }

    #[tokio::test]
    async fn host_tabs_validates_drag_path_steps_observe_selector_and_scroll_conflicts() {
        let relay = relay();
        let _desktop = FakeDesktop::attach(&relay, desktop);
        let tabs = std::sync::Mutex::new(crate::screen::child::Bindings::default());
        let images = std::sync::Mutex::new(Vec::new());
        let tab_ref = goat2_contracts::screen_relay::ScreenTabRef {
            thread_id: goat2_contracts::ThreadId::new("t"),
            tab_id: goat2_contracts::screen_relay::ScreenRelayTabId::new("tab-val").unwrap(),
            generation: 1,
        };
        let target_ref = super::seed_tab_for_child_test(
            &tabs,
            "t",
            "r1",
            "turn-val",
            "target-val",
            tab_ref,
            Some("https://example.test/"),
        );
        let ctx = super::TabCallCtx {
            thread: "t",
            run_id: "r1",
            turn_id: "turn-val",
            cell_id: "c1",
            call_id: 1,
            deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(10),
            return_bytes: 16_384,
            image_bytes: 1_048_576,
            cursor_phases: None,
            secret_requests: None,
            binding_hints: &crate::screen::ScreenBindingHints::EMPTY,
            upload_roots: &[],
            site_notes: None,
        };

        for (method, arg) in [
            (
                super::TabMethod::Drag,
                json!({"targetRef": target_ref, "path": [{"x": 1, "y": 2}]}),
            ),
            (
                super::TabMethod::Drag,
                json!({"targetRef": target_ref, "path": [{"x": 1, "y": 2}, {"x": 3, "y": 4}], "steps": 0}),
            ),
            (
                super::TabMethod::Drag,
                json!({"targetRef": target_ref, "path": [{"x": 1, "y": 2}, {"x": 3, "y": 4}], "steps": 65}),
            ),
            (
                super::TabMethod::Observe,
                json!({"targetRef": target_ref, "scope": "#a", "selector": "#b"}),
            ),
            (
                super::TabMethod::Observe,
                json!({"targetRef": target_ref, "diff": "yes"}),
            ),
            (
                super::TabMethod::Scroll,
                json!({"targetRef": target_ref, "selector": ".grid", "x": 10, "y": 20, "deltaY": 100}),
            ),
            (
                super::TabMethod::Scroll,
                json!({"targetRef": target_ref, "deltaY": 100, "scrollY": 200}),
            ),
        ] {
            let frame = json!({"targetRef": target_ref, "args": [arg]});
            let (body, landed) =
                super::call(Some(relay.as_ref()), &ctx, method, &frame, &tabs, &images).await;
            assert!(!landed, "invalid {method:?} must not land: {body}");
            assert_eq!(body["error"]["code"], json!("invalid_argument"), "{body}");
            assert_eq!(body["error"]["effectStarted"], json!(false), "{body}");
        }
    }

    #[test]
    fn b4_render_element_body_annotates_file_inputs_without_changing_non_file_elements() {
        let file_el = json!({
            "role": "button",
            "name": "Choose File",
            "field": { "kind": "file", "filled": false }
        });
        assert_eq!(
            super::render_element_body(&file_el),
            "button (type=file) \"Choose File\""
        );

        let normal_button = json!({
            "role": "button",
            "name": "Submit"
        });
        assert_eq!(
            super::render_element_body(&normal_button),
            "button \"Submit\""
        );

        let text_field = json!({
            "role": "textbox",
            "name": "Email",
            "field": { "kind": "email", "filled": false }
        });
        assert_eq!(super::render_element_body(&text_field), "textbox \"Email\"");
    }

    #[tokio::test]
    async fn b3_host_evaluate_refuses_cookie_expressions_before_relay_and_allows_benign() {
        let relay = relay();
        let _desktop = FakeDesktop::attach(&relay, desktop);
        let tabs = std::sync::Mutex::new(crate::screen::child::Bindings::default());
        let images = std::sync::Mutex::new(Vec::new());
        let tab_ref = goat2_contracts::screen_relay::ScreenTabRef {
            thread_id: goat2_contracts::ThreadId::new("t"),
            tab_id: goat2_contracts::screen_relay::ScreenRelayTabId::new("tab-b3").unwrap(),
            generation: 1,
        };
        let target_ref = super::seed_tab_for_child_test(
            &tabs,
            "t",
            "r1",
            "turn-b3",
            "target-b3",
            tab_ref,
            Some("https://example.test/"),
        );
        let ctx = super::TabCallCtx {
            thread: "t",
            run_id: "r1",
            turn_id: "turn-b3",
            cell_id: "c1",
            call_id: 1,
            deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(10),
            return_bytes: 16_384,
            image_bytes: 1_048_576,
            cursor_phases: None,
            secret_requests: None,
            binding_hints: &crate::screen::ScreenBindingHints::EMPTY,
            upload_roots: &[],
            site_notes: None,
        };

        for expr in [
            "document.cookie",
            "document?.cookie",
            "document['coo' + 'kie']",
            "document./*x*/\\u0063ookie",
            "Reflect.get(document, 'cookie')",
            "Object.getOwnPropertyDescriptor(Document.prototype, 'cookie')",
            "cookieStore.getAll()",
            "`${Object.getOwnPropertyDescriptor(Object.getPrototypeOf(document), 'cookie').get.call(document)}`",
            "`prefix ${document.cookie} suffix`",
            "`outer ${`inner ${document['coo' + 'kie']}`}`",
            "Reflect.get(Object.getPrototypeOf(document), 'cookie')",
            "Object.getOwnPropertyDescriptors(Object.getPrototypeOf(document))",
            "Object.getPrototypeOf(document).cookie",
            "const { ['cookie']: c } = document; c",
            "const { ['coo' + 'kie']: c } = document; c",
            "const { ['cookie']: c } = Object.getPrototypeOf(document); c",
            "Object['getPrototypeOf'](document).cookie",
        ] {
            let frame = json!({"targetRef": target_ref, "args": [{"targetRef": target_ref, "expression": expr}]});
            let (body, landed) = super::call(
                Some(relay.as_ref()),
                &ctx,
                super::TabMethod::Evaluate,
                &frame,
                &tabs,
                &images,
            )
            .await;
            assert!(
                !landed,
                "blocked expression must not land: {expr} -> {body}"
            );
            assert_eq!(
                body["error"]["code"],
                json!("redaction_refused"),
                "expected redaction_refused for {expr}: {body}"
            );
            assert_eq!(
                body["error"]["effectStarted"],
                json!(false),
                "expected effectStarted=false for {expr}: {body}"
            );
        }

        // Benign expressions must NOT be refused by the cookie guard.
        for expr in [
            "document.title",
            "document.querySelector('.cookie-banner')",
            "JSON.stringify({ cookieBanner: true })",
            "`Title: ${document.title}`",
            "`${Object.getOwnPropertyDescriptor(window, 'innerWidth')?.value}`",
        ] {
            let frame = json!({"targetRef": target_ref, "args": [{"targetRef": target_ref, "expression": expr}]});
            let (body, _landed) = super::call(
                Some(relay.as_ref()),
                &ctx,
                super::TabMethod::Evaluate,
                &frame,
                &tabs,
                &images,
            )
            .await;
            assert_ne!(
                body["error"]["code"],
                json!("redaction_refused"),
                "benign expression must not be blocked: {expr} -> {body}"
            );
        }
    }
}
