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

mod annotate;
mod args;
mod binding;
mod blocked_host;
mod cookie_guard;
mod cursor;
mod images;
mod inspect_args;
mod leapfrog_args;
mod observation;
mod observe_budget;
mod relay_send;
mod secret_fill;
mod site_note_call;
use self::args::*;
#[cfg(test)]
pub(super) use self::binding::seed_tab_for_child_test;
use self::binding::*;
use self::cookie_guard::*;
use self::cursor::*;
use self::images::*;
pub(in crate::screen) use self::inspect_args::reset_cell_emulation;
use self::inspect_args::*;
pub(in crate::screen) use self::leapfrog_args::reset_cell_routes;
use self::leapfrog_args::*;
use self::observation::*;
use self::observe_budget::*;
use self::relay_send::*;
use self::secret_fill::*;
use self::site_note_call::*;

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
    screenshot_viewport: Option<(u64, f64, f64)>,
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
    Emulate,
    Network,
    WsFrames,
    Analyze,
    WaitForFunction,
    Pdf,
    ExportHar,
    Route,
    Unroute,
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
            "tab_emulate" => Self::Emulate,
            "tab_network" => Self::Network,
            "tab_ws_frames" => Self::WsFrames,
            "tab_analyze" => Self::Analyze,
            "tab_wait_for_function" => Self::WaitForFunction,
            "tab_pdf" => Self::Pdf,
            "tab_export_har" => Self::ExportHar,
            "tab_route" => Self::Route,
            "tab_unroute" => Self::Unroute,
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
            | Self::Network
            | Self::WsFrames
            | Self::Analyze
            | Self::WaitForFunction
            | Self::Pdf
            | Self::ExportHar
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
            | Self::Emulate
            | Self::Route
            | Self::Unroute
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
    /// The person's live agent browser policy; checked before anything else in [call_impl].
    pub browser_policy: &'a dyn super::browser_policy::BrowserPolicySource,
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
    // A person turned agent browser use off (Settings switch or the browser skill): refuse before
    // touching the tab table, site notes or any browser. Read live, so a mid-cell change applies
    // to the next call.
    let policy = ctx.browser_policy.browser_policy();
    if !policy.allows_agents() {
        return (browser_disabled(policy), false);
    }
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
        let Some((_minted, tab_ref, stored_url)) = resolve() else {
            return (stale(), false);
        };
        if stored_url.is_some_and(|url| {
            goat2_contracts::blocked_browser_hosts::url_is_blocked(&url, &policy.blocked_hosts)
        }) {
            return (blocked_host::blocked(), false);
        }
        return handle_secret_fill(port, ctx, &thread, method, &args, tab_ref).await;
    }

    let mut observe_meta: Option<ObserveMeta> = None;
    let mut annotate_marks = false;
    let mut staged_upload_roots: Option<Vec<std::path::PathBuf>> = None;
    let mut staged_upload_dirs: Vec<super::upload_guard::StagedUploadDir> = Vec::new();

    let (request, target) = match method {
        TabMethod::Open => match (url(), open_profile(&args)) {
            (_, Err(refusal)) => return (refusal, false),
            (Some(url), Ok(Some(profile))) => {
                (ScreenTabRequest::OpenWithProfile { url, profile }, None)
            }
            (Some(url), Ok(None)) => (ScreenTabRequest::Open { url }, None),
            (None, Ok(_)) => return (bad_url(), false),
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
                    // annotate: a fresh full viewport observation with its screenshot; the host
                    // draws the numbered boxes on the redacted capture.
                    match parse_bool_opt(args.get("annotate")) {
                        Ok(None | Some(false)) => {}
                        Ok(Some(true))
                            if wants_observe_screenshot
                                && !want_diff
                                && base_observation_id.is_none()
                                && full_page != Some(true) =>
                        {
                            annotate_marks = true;
                        }
                        _ => {
                            return (
                                invalid_arg(
                                    "annotate takes true with screenshot: true on a fresh viewport observation (no diff, baseObservationId or fullPage); nothing was sent.",
                                    "Call tab.annotatedScreenshot().",
                                ),
                                false,
                            );
                        }
                    }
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
                TabMethod::WaitFor if is_download_wait(&args) => {
                    match download_wait_request(&args, &tab_ref) {
                        Ok(request) => request,
                        Err(refusal) => return (refusal, false),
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
                TabMethod::Emulate => match emulate_request(&args, &tab_ref) {
                    Ok(request) => {
                        match &request {
                            ScreenTabRequest::Emulate { emulation, .. } if emulation.is_reset() => {
                                note_reset(tabs, &tab_ref)
                            }
                            _ => note_emulated(tabs, &tab_ref),
                        }
                        request
                    }
                    Err(refusal) => return (refusal, false),
                },
                TabMethod::Network => match network_request(&args, &tab_ref) {
                    Ok(request) => request,
                    Err(refusal) => return (refusal, false),
                },
                TabMethod::WsFrames => match ws_frames_request(&args, &tab_ref) {
                    Ok(request) => request,
                    Err(refusal) => return (refusal, false),
                },
                TabMethod::Analyze => match analyze_request(&args, &tab_ref) {
                    Ok(request) => request,
                    Err(refusal) => return (refusal, false),
                },
                TabMethod::WaitForFunction => match wait_for_function_request(&args, &tab_ref) {
                    Ok(request) => request,
                    Err(refusal) => return (refusal, false),
                },
                TabMethod::Pdf => match pdf_request(&args, &tab_ref) {
                    Ok(request) => request,
                    Err(refusal) => return (refusal, false),
                },
                TabMethod::ExportHar => match export_har_request(&args, &tab_ref) {
                    Ok(request) => request,
                    Err(refusal) => return (refusal, false),
                },
                TabMethod::Route => match route_request(&args, &tab_ref, tabs) {
                    Ok(request) => request,
                    Err(refusal) => return (refusal, false),
                },
                TabMethod::Unroute => match unroute_request(&args, &tab_ref) {
                    Ok(request) => request,
                    Err(refusal) => return (refusal, false),
                },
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
    // Track 6A-2: a URL this call would load, or the page the tab was last seen on, is blocked.
    let tab_url = target
        .as_ref()
        .and_then(|_| resolve())
        .and_then(|(_, _, url)| url);
    if let Some(refusal) =
        blocked_host::refusal(&policy.blocked_hosts, &request, tab_url.as_deref())
    {
        return (refusal, false);
    }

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

    let is_region_screenshot = matches!(
        &request,
        ScreenTabRequest::Screenshot {
            region: Some(_),
            ..
        }
    );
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
                update_stored_tab_geometry(tabs, id, &ok.value, TabGeometrySource::Observe);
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
                    update_stored_tab_geometry(
                        tabs,
                        id,
                        &shot_reply.value,
                        TabGeometrySource::FullScreenshot,
                    );
                }
                let obs_id = obs["observationId"].as_str().unwrap_or_default().to_owned();
                let shot_value = if annotate_marks {
                    let Some((annotated, marks)) =
                        annotate::annotate_shot(&shot_reply.value, &ok.value)
                    else {
                        return (
                            refused(
                                "invalid_image",
                                "The capture could not be annotated; nothing un-annotated is passed off as marked.",
                                "Take tab.annotatedScreenshot() again.",
                            ),
                            false,
                        );
                    };
                    obs["marks"] = marks;
                    annotated
                } else {
                    shot_reply.value
                };
                match store_screenshot_image(&shot_value, images, ctx.image_bytes, obs_id) {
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
            if !is_region_screenshot && let Some(id) = minted_id.as_deref() {
                update_stored_tab_geometry(tabs, id, &ok.value, TabGeometrySource::FullScreenshot);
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
        TabMethod::Pdf => match store_pdf(&ok.value, ctx.thread, ctx.cell_id, ctx.call_id) {
            Ok(saved) => saved,
            Err(err) => return (err, false),
        },
        TabMethod::ExportHar => fit_har(
            ok.value,
            ok.truncated,
            ctx.return_bytes.saturating_sub(RESULT_WRAPPER_BYTES),
        ),
        TabMethod::Network | TabMethod::WsFrames => fit_entries(
            ok.value,
            ok.truncated,
            ctx.return_bytes.saturating_sub(RESULT_WRAPPER_BYTES),
        ),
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
mod tests;
