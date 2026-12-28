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
use crate::screen::shot_options::ShotOptions;
use base64::Engine as _;
use goat2_contracts::AgentCursorPoint;
use goat2_contracts::screen_relay::{
    ScreenRelayFilePath, ScreenRelayKey, ScreenRelaySecretValue, ScreenRelaySelector,
    ScreenRelayShortText, ScreenRelayTabId, ScreenRelayText, ScreenRelayUrl, ScreenTabCondition,
    ScreenTabCoordinateSpace, ScreenTabElementRef, ScreenTabHistoryDirection, ScreenTabLoadState,
    ScreenTabModifier, ScreenTabMouseButton, ScreenTabObserveLimits, ScreenTabOutcome,
    ScreenTabPoint, ScreenTabReadFormat, ScreenTabReceiptKind, ScreenTabRef, ScreenTabRequest,
    ScreenTabSecretFillKind, ScreenTabTarget, ScreenTabTextSelection,
};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};
use tokio::time::Instant;

pub(in crate::screen) mod agent_url;
mod annotate;
mod args;
pub mod auth_diagnostics;
mod auth_wall;
mod batch;
pub(crate) use batch::preflight_batch_budget_info;
mod binding;
mod blocked_host;
mod cookie_guard;
pub(crate) use self::cookie_guard::is_blocked_cookie_evaluate_expression;
pub(crate) use self::leapfrog_args::route_host_blocked;
mod cursor;
mod images;
pub(crate) use images::jpeg_dimensions;
mod inspect_args;
mod leapfrog_args;
mod method;
mod observation;
mod observe_budget;
mod ref_guard;
mod relay_send;
mod request_input;
mod request_page;
mod secret_fill;
mod shot_map;
mod site_note_call;
use self::args::*;
#[cfg(test)]
pub(super) use self::binding::seed_tab_for_child_test;
use self::binding::*;
use self::cursor::*;
use self::images::*;
pub(in crate::screen) use self::inspect_args::reset_cell_emulation;
use self::inspect_args::*;
pub(in crate::screen) use self::leapfrog_args::reset_cell_routes;
use self::leapfrog_args::*;
pub(super) use self::method::TabMethod;
use self::observation::*;
use self::observe_budget::*;
use self::relay_send::*;
use self::request_input::input_request;
use self::request_page::page_request;
use self::secret_fill::*;
pub(in crate::screen) use self::shot_map::TabScale;
use self::shot_map::{CaptureFrame, SentCapture, ShotMap, keep_delivered, map_call_points};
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
    /// Where the row's body is in the snapshot's text.
    body: std::ops::Range<usize>,
    metadata_sig: String,
    /// Whether the agent has been shown the row; false for one the host cut from a long page.
    shown: bool,
}

/// Snapshot of a tab's latest observation used to compute `+`/`~`/`-` diffs safely.
#[derive(Clone)]
struct StoredTabObservation {
    generation: u64,
    guard: Option<ref_guard::RefGuard>,
    observation_id: String,
    surface_generation: Option<u64>,
    url: Option<String>,
    interactive_only: bool,
    full_page: bool,
    scope: Option<String>,
    frames: BTreeSet<Option<String>>,
    frame_list: Option<Value>,
    scroll_line: Option<String>,
    /// The numbered rows, one per line. Shared, so keeping or copying a snapshot copies no row.
    text: Arc<String>,
    rows: Vec<StoredTabObservationRow>,
    next_index: usize,
    /// The backend cut the page, or none of it could be shown: the rows cannot be a diff base.
    truncated: bool,
}

impl StoredTabObservation {
    fn body(&self, row: &StoredTabObservationRow) -> &str {
        &self.text[row.body.clone()]
    }
}

/// A tab targetRef the host minted for an open or select, and the desktop tab it names.
pub(super) type ElementRect = (f64, f64, f64, f64);

pub(super) struct StoredTab {
    minted: Value,
    tab: ScreenTabRef,
    last_url: Option<String>,
    /// A call that may have moved the page returned no URL, so last_url may name an earlier page (Part 4-2).
    url_stale: bool,
    viewport: Option<(f64, f64)>,
    screenshot_viewport: Option<(u64, f64, f64)>,
    /// The pictures delivered to this binding, newest last: how their pixels map to the page.
    shots: std::collections::VecDeque<ShotMap>,
    element_centers: HashMap<(Option<String>, u64), (f64, f64)>,
    element_bounds: HashMap<(Option<String>, u64), ElementRect>,
    last_point: Option<AgentCursorPoint>,
    last_observation: Option<StoredTabObservation>,
    staged_uploads: Vec<super::upload_guard::StagedUploadDir>,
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

/// Reply from a host tab call, including any reserved `(thread, origin)` site-note deliveries
/// that the frame sender must roll back if sending the reply frame fails.
pub(super) struct TabCallReply<'a> {
    pub(super) mutation: Option<ref_guard::PendingMutation<'a>>,
    pub(super) body: Value,
    pub(super) may_have_landed: bool,
    pub(super) delivered_site_note_origins: Vec<String>,
}

/// Pre-dispatch clipboard ownership check for tab paste chords.
pub(super) enum TabClipboardPaste<'a> {
    NotPaste,
    Paste(Option<&'a dyn super::app_port::AppEngine>),
}

struct CallDelivery<'a> {
    mutation: ref_guard::PendingMutation<'a>,
    clipboard_paste: TabClipboardPaste<'a>,
    delivered_site_note_origins: Vec<String>,
}

/// One host/relayed tab call. Returns the reply body, landing flag, and any reserved site-note
/// delivery origins awaiting frame write confirmation.
pub(super) async fn call_with_delivery<'a>(
    port: Option<&dyn TabPort>,
    ctx: &TabCallCtx<'_>,
    method: TabMethod,
    frame: &Value,
    tabs: &'a Mutex<super::child::Bindings>,
    images: &Mutex<Vec<AppImage>>,
    clipboard_paste: TabClipboardPaste<'a>,
) -> TabCallReply<'a> {
    let mut delivery = CallDelivery {
        mutation: ref_guard::PendingMutation::new(tabs),
        clipboard_paste,
        delivered_site_note_origins: Vec::new(),
    };
    let (body, may_have_landed) =
        call_impl(port, ctx, method, frame, tabs, images, &mut delivery).await;
    TabCallReply {
        mutation: Some(delivery.mutation),
        body,
        may_have_landed,
        delivered_site_note_origins: delivery.delivered_site_note_origins,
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
    let r = call_with_delivery(
        port,
        ctx,
        method,
        frame,
        tabs,
        images,
        TabClipboardPaste::NotPaste,
    )
    .await;
    r.mutation.unwrap().delivered();
    (r.body, r.may_have_landed)
}

async fn call_impl(
    port: Option<&dyn TabPort>,
    ctx: &TabCallCtx<'_>,
    method: TabMethod,
    frame: &Value,
    tabs: &Mutex<super::child::Bindings>,
    images: &Mutex<Vec<AppImage>>,
    delivery: &mut CallDelivery<'_>,
) -> (Value, bool) {
    if method == TabMethod::Batch {
        return batch::execute_batch(port, ctx, frame, tabs, images, delivery).await;
    }
    call_single_step(port, ctx, method, frame, tabs, images, delivery).await
}

async fn call_single_step(
    port: Option<&dyn TabPort>,
    ctx: &TabCallCtx<'_>,
    method: TabMethod,
    frame: &Value,
    tabs: &Mutex<super::child::Bindings>,
    images: &Mutex<Vec<AppImage>>,
    delivery: &mut CallDelivery<'_>,
) -> (Value, bool) {
    let result = dispatch_step(port, ctx, method, frame, tabs, images, delivery).await;
    delivery.mutation.answered(method, frame, &result.0);
    result
}

async fn dispatch_step(
    port: Option<&dyn TabPort>,
    ctx: &TabCallCtx<'_>,
    method: TabMethod,
    frame: &Value,
    tabs: &Mutex<super::child::Bindings>,
    images: &Mutex<Vec<AppImage>>,
    delivery: &mut CallDelivery<'_>,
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
    // Pixels of a delivered screenshot become pixels of the newest capture once, before anything
    // reads the arguments.
    let mapped = match resolve() {
        None => None,
        Some((minted, tab_ref, _)) => match map_call_points(&args, tabs, &minted, &tab_ref) {
            Ok(mapped) => mapped,
            Err(refusal) => return (refusal, false),
        },
    };
    let args = mapped.as_ref().unwrap_or(&args);
    if matches!(method, TabMethod::ReadSiteNote | TabMethod::WriteSiteNote) {
        let Some((_minted, _tab_ref, stored_url)) = resolve() else {
            return (stale(), false);
        };
        return handle_site_note_call(ctx, method, args, stored_url.as_deref());
    }
    let Some(port) = port else {
        return (unavailable(), false);
    };
    if !port.enabled() {
        return (
            refused(
                "browser_unavailable",
                "Desktop tab automation is switched off on this host; nothing was sent.",
                "Tab automation is switched off on this host (GOAT2_SCREEN_RELAY=0); report the blocker and hand rendering to a GOAT browser worker.",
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
    let shot_options = match (method, args.get("shot")) {
        (TabMethod::Screenshot, _) => parse_shot(args),
        (_, Some(shot)) if wants_observe_screenshot => parse_shot(shot),
        _ => Ok(ShotOptions::default()),
    };
    let shot_options = match shot_options {
        Ok(options) => options,
        Err(refusal) => return (refusal, false),
    };

    let output = if method == TabMethod::Screenshot {
        match Output::parse(args, &shot_options) {
            Ok(out) => Some(out),
            Err(error) => return (error, false),
        }
    } else {
        None
    };
    if matches!(
        method,
        TabMethod::FillSecret
            | TabMethod::FillLogin
            | TabMethod::FillCard
            | TabMethod::FillOneTimeCode
    ) {
        let Some((minted, tab_ref, stored_url)) = resolve() else {
            return (stale(), false);
        };
        if let Some(url) = stored_url.filter(|url| {
            goat2_contracts::blocked_browser_hosts::url_is_blocked(url, &policy.blocked_hosts)
        }) {
            return (blocked_host::blocked(&url, &policy.blocked_hosts), false);
        }
        if let Some(id) = minted["id"].as_str()
            && let Err(error) =
                ref_guard::verify(tabs, id, method, args, port, &thread, ctx.deadline).await
        {
            return (error, false);
        }
        let _secret_cursor_guard = ctx.cursor_phases.map(|phases| {
            let cursor_ref = tab_cursor_ref(ctx, &tab_ref);
            tabs.lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .record_cursor_target(cursor_ref.clone());
            phases.track_with_action(
                &cursor_ref,
                tab_call_key(ctx),
                Some(goat2_contracts::AgentCursorAction::Typing),
            )
        });
        let host_snapshot = {
            let table = tabs.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            let id = minted.get("id").and_then(Value::as_str);
            id.and_then(|id| table.tabs.get(id)?.last_observation.as_ref())
                .map(|observed| {
                    let rows = observed
                        .rows
                        .iter()
                        .map(|row| {
                            (
                                row.key.clone(),
                                (observed.body(row).to_owned(), row.metadata_sig.clone()),
                            )
                        })
                        .collect();
                    HostTabSnapshot {
                        observation_id: observed.observation_id.clone(),
                        generation: observed.generation,
                        surface_generation: observed.surface_generation,
                        observed_url: observed.url.clone(),
                        frames: observed.frame_list.clone(),
                        rows,
                    }
                })
        };
        delivery.mutation.arm(&tab_ref);
        return handle_secret_fill(
            port,
            ctx,
            &thread,
            method,
            args,
            tab_ref,
            host_snapshot.as_ref(),
        )
        .await;
    }

    let mut observe_meta: Option<ObserveMeta> = None;
    let mut annotate_marks = false;
    let mut staged_upload_roots: Option<Vec<std::path::PathBuf>> = None;
    let mut staged_upload_dirs: Vec<super::upload_guard::StagedUploadDir> = Vec::new();

    let (request, target) = match method {
        TabMethod::Open => {
            let requested_engine = match args.get("engine") {
                None => None,
                Some(v) => match parse_browser_engine_arg(v) {
                    Some(engine) => Some(engine),
                    None => {
                        return (
                            invalid_arg(
                                "engine must be one of \"builtin\", \"chrome\", \"aside\", or \"ego\"; nothing was sent.",
                                "Pass engine: \"chrome\" or engine: \"builtin\" (or omit engine to use host routing).",
                            ),
                            false,
                        );
                    }
                },
            };
            let requested_profile = match args.get("profile") {
                None => None,
                Some(v) => match v.as_str().and_then(ScreenRelayShortText::new) {
                    Some(p) => Some(p),
                    None => {
                        return (
                            invalid_arg(
                                "profile must be a non-empty short string without control characters; nothing was sent.",
                                "Pass profile: \"Work\" matching a connected Chrome profile label.",
                            ),
                            false,
                        );
                    }
                },
            };
            match (url(), open_profile(args), requested_engine) {
                (_, Err(refusal), _) => return (refusal, false),
                (None, _, _) => return (bad_url(), false),
                (Some(url), Ok(Some(profile)), Some(goat2_contracts::BrowserEngine::Builtin)) => {
                    (ScreenTabRequest::OpenWithProfile { url, profile }, None)
                }
                (Some(_), Ok(Some(_)), Some(goat2_contracts::BrowserEngine::Chrome)) => {
                    return (
                        refused(
                            "restricted_url",
                            "Chrome MV3 extension forbids incognito/profileId launches; use `profile` to pick a connected Chrome profile; nothing was sent.",
                            refusal_step("restricted_url"),
                        ),
                        false,
                    );
                }
                (Some(_), Ok(Some(_)), Some(_)) => {
                    return (
                        invalid_arg(
                            "incognito and profileId are only supported on engine: \"builtin\"; nothing was sent.",
                            "Pass engine: \"builtin\" (or omit engine) when using incognito or profileId.",
                        ),
                        false,
                    );
                }
                (Some(url), Ok(None), Some(engine)) => (
                    ScreenTabRequest::OpenInEngine {
                        url,
                        engine,
                        profile: requested_profile,
                    },
                    None,
                ),
                (Some(url), Ok(Some(profile)), None) => {
                    (ScreenTabRequest::OpenWithProfile { url, profile }, None)
                }
                (Some(url), Ok(None), None) => (ScreenTabRequest::Open { url }, None),
            }
        }
        TabMethod::ListTabs => {
            let requested_engine = match args.get("engine") {
                None => None,
                Some(v) => match parse_browser_engine_arg(v) {
                    Some(engine) => Some(engine),
                    None => {
                        return (
                            invalid_arg(
                                "engine must be one of \"builtin\", \"chrome\", \"aside\", or \"ego\"; nothing was sent.",
                                "Pass engine: \"chrome\" or engine: \"builtin\" (or omit engine).",
                            ),
                            false,
                        );
                    }
                },
            };
            let requested_profile = match args.get("profile") {
                None => None,
                Some(v) => match v.as_str().and_then(ScreenRelayShortText::new) {
                    Some(p) => Some(p),
                    None => {
                        return (
                            invalid_arg(
                                "profile must be a non-empty short string without control characters; nothing was sent.",
                                "Pass profile: \"Work\" matching a connected Chrome profile label.",
                            ),
                            false,
                        );
                    }
                },
            };
            match requested_engine {
                Some(engine) => (
                    ScreenTabRequest::ListEngineTabs {
                        engine,
                        profile: requested_profile,
                    },
                    None,
                ),
                None => (ScreenTabRequest::ListTabs {}, None),
            }
        }
        TabMethod::ClaimExternalTab => {
            let raw_tab_id = args.get("tabId").and_then(|v| {
                v.as_str()
                    .map(str::to_owned)
                    .or_else(|| v.as_i64().map(|n| n.to_string()))
            });
            let Some(tab_id) = raw_tab_id.as_deref().and_then(ScreenRelayTabId::new) else {
                return (
                    invalid_arg(
                        "claimTab requires a valid tabId (string or positive integer); nothing was sent.",
                        "Pass a tabId from screen.listTabs(), or from screen.listTabs({ engine: \"chrome\" }) for Chrome.",
                    ),
                    false,
                );
            };
            // Without an engine the id says where the tab is: only Chrome's ids are "chrome:..." or a number.
            let engine = match args.get("engine") {
                None if super::engines::chrome::parse_external_tab_id(tab_id.as_str())
                    .is_some() =>
                {
                    goat2_contracts::BrowserEngine::Chrome
                }
                None => goat2_contracts::BrowserEngine::Builtin,
                Some(v) => match parse_browser_engine_arg(v) {
                    Some(engine) => engine,
                    None => {
                        return (
                            invalid_arg(
                                "claimTab engine must be \"builtin\" or \"chrome\"; nothing was sent.",
                                "Pass the engine and tabId of an entry from screen.listTabs() or screen.listTabs({ engine: \"chrome\" }).",
                            ),
                            false,
                        );
                    }
                },
            };
            let mention_id = (engine == goat2_contracts::BrowserEngine::Builtin)
                .then(|| ctx.binding_hints.consented_tab(tab_id.as_str()))
                .flatten()
                .and_then(|hint| ScreenRelayTabId::new(&hint.mention_id));
            let profile = match args.get("profile") {
                None => None,
                Some(v) => match v.as_str().and_then(ScreenRelayShortText::new) {
                    Some(p) => Some(p),
                    None => {
                        return (
                            invalid_arg(
                                "profile must be a non-empty short string without control characters; nothing was sent.",
                                "Pass profile: \"Work\" matching a connected Chrome profile label.",
                            ),
                            false,
                        );
                    }
                },
            };
            let expected_origin = match args.get("expectedOrigin") {
                None => None,
                Some(v) => match v.as_str().and_then(ScreenRelayUrl::new) {
                    Some(u) => Some(u),
                    None => return (bad_url(), false),
                },
            };
            let expected_url = match args.get("expectedUrl") {
                None => None,
                Some(v) => match v.as_str().and_then(ScreenRelayUrl::new) {
                    Some(u) => Some(u),
                    None => return (bad_url(), false),
                },
            };
            (
                ScreenTabRequest::ClaimExternalTab {
                    engine,
                    tab_id,
                    profile,
                    expected_origin,
                    expected_url,
                    mention_id,
                },
                None,
            )
        }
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
            let mut mention_id = match args.get("mentionId") {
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
                if ctx.binding_hints.is_clashing(mention.as_str()) {
                    return (
                        refused(
                            "unsupported",
                            "Two messages of this turn use this mentionId for different targets; nothing was sent.",
                            "Pass the mentioned tab's tabId instead of the mentionId.",
                        ),
                        false,
                    );
                }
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
            // The host alone says whether this answers the person's own mention, which lets the browser bind a tab
            // they opened. It holds however the agent named the tab, and never for a mention an agent wrote.
            mention_id = tab_id
                .as_ref()
                .and_then(|id| ctx.binding_hints.consented_tab(id.as_str()))
                .and_then(|hint| ScreenRelayTabId::new(&hint.mention_id));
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
                TabMethod::Navigate
                | TabMethod::Back
                | TabMethod::Forward
                | TabMethod::Close
                | TabMethod::Observe
                | TabMethod::Logs
                | TabMethod::Click
                | TabMethod::RightClick
                | TabMethod::Hover
                | TabMethod::TypeText
                | TabMethod::PressKey
                | TabMethod::Scroll
                | TabMethod::SetValue
                | TabMethod::Drag
                | TabMethod::SelectText
                | TabMethod::VerifyState
                | TabMethod::WaitFor => match input_request(
                    method,
                    args,
                    ctx,
                    &tab_ref,
                    &url,
                    &bad_url,
                    wants_observe_screenshot,
                    &mut annotate_marks,
                    &mut observe_meta,
                ) {
                    Ok(request) => request,
                    Err(reply) => return reply,
                },
                TabMethod::Screenshot
                | TabMethod::Claim
                | TabMethod::Keep
                | TabMethod::Reload
                | TabMethod::Status
                | TabMethod::ReadPage
                | TabMethod::Fetch
                | TabMethod::Select
                | TabMethod::Emulate
                | TabMethod::Network
                | TabMethod::WsFrames
                | TabMethod::Analyze
                | TabMethod::WaitForFunction
                | TabMethod::DomSettle
                | TabMethod::Pdf
                | TabMethod::ExportHar
                | TabMethod::Route
                | TabMethod::Unroute
                | TabMethod::ClearStorage
                | TabMethod::ExportState
                | TabMethod::ImportState
                | TabMethod::Evaluate
                | TabMethod::Dialog
                | TabMethod::Upload => match page_request(
                    method,
                    args,
                    ctx,
                    &tab_ref,
                    &bad_url,
                    tabs,
                    &mut staged_upload_roots,
                    &mut staged_upload_dirs,
                ) {
                    Ok(request) => request,
                    Err(reply) => return reply,
                },
                TabMethod::Open
                | TabMethod::ListTabs
                | TabMethod::SelectTab
                | TabMethod::ClaimExternalTab
                | TabMethod::FillSecret
                | TabMethod::FillLogin
                | TabMethod::FillCard
                | TabMethod::FillOneTimeCode
                | TabMethod::ReadSiteNote
                | TabMethod::WriteSiteNote
                | TabMethod::Batch => {
                    unreachable!("handled above")
                }
            };
            (request, Some((minted, tab_ref)))
        }
    };
    // Track 6A-2: a URL this call would load, or the page the tab was last seen on, is blocked.
    let mut tab_url = target
        .as_ref()
        .and_then(|_| resolve())
        .and_then(|(_, _, url)| url);
    // Part 4-2: a call that could act on the page, or any call on a tab last seen on a tier A page, first learns the
    // current page when a navigation left it unknown.
    if let Some((minted, tab_ref)) = target.as_ref()
        && auth_wall::needs_current_page(method, tab_url.as_deref())
    {
        match auth_wall::current_page_url(port, &thread, ctx.deadline, tabs, minted, tab_ref).await
        {
            Ok(Some(current)) => tab_url = Some(current),
            Ok(None) => {}
            Err(reply) => return reply,
        }
    }
    if let Some(refusal) =
        blocked_host::refusal(&policy.blocked_hosts, &request, tab_url.as_deref())
    {
        return (refusal, false);
    }
    if let Some(refusal) = blocked_host::protected_storage_refusal(&request, tab_url.as_deref()) {
        return (refusal, false);
    }
    // Part 4-2: a URL out of its plain form, a tier A page (extension store, password vault), or input on a page only
    // the person acts on (sign-in, bot challenge, payment).
    if let Some(refusal) = agent_url::refusal(&request, tab_url.as_deref(), &policy.blocked_hosts)
        .or_else(|| auth_wall::refusal(method, tab_url.as_deref()))
    {
        return (refusal, false);
    }
    let navigate_target = match &request {
        ScreenTabRequest::Navigate { url, .. } => Some(agent_url::normalized(url.as_str())),
        _ => None,
    };

    let minted_id = target
        .as_ref()
        .and_then(|(minted, _)| minted.get("id").and_then(Value::as_str).map(str::to_owned));
    if let Some(id) = minted_id.as_deref()
        && let Err(error) =
            ref_guard::verify(tabs, id, method, args, port, &thread, ctx.deadline).await
    {
        return (error, false);
    }
    let observation_request = (method == TabMethod::Observe).then(|| request.clone());
    let cursor_target = target
        .as_ref()
        .map(|(_, tab_ref)| tab_cursor_ref(ctx, tab_ref));
    let _cursor_guard = match (ctx.cursor_phases, cursor_target.as_ref()) {
        (Some(phases), Some(cursor_ref)) => {
            tabs.lock()
                .unwrap()
                .record_cursor_target(cursor_ref.clone());
            let guard =
                phases.track_with_action(cursor_ref, tab_call_key(ctx), tab_call_action(method));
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

    if let TabClipboardPaste::Paste(engine) = delivery.clipboard_paste {
        let still_owned = match engine {
            Some(app) => app.cell_owns_clipboard(&thread, ctx.cell_id).await,
            None => false,
        };
        if !still_owned {
            return (
                json!({"error": super::child::tab_call::clipboard_paste_blocked_error()}),
                false,
            );
        }
    }
    let effecting = method.effecting();
    let effective_upload_roots = staged_upload_roots.as_deref().unwrap_or(ctx.upload_roots);
    let mut sent_capture = target
        .as_ref()
        .filter(|_| method == TabMethod::Screenshot)
        .map(|(_, tab_ref)| SentCapture::begin(tabs, tab_ref));
    // At the dispatch boundary, remember a possible script override even on
    // cancellation. A definitive refusal below can retire only this new one.
    let added_override = match &request {
        ScreenTabRequest::Emulate { emulation, tab_ref } if !emulation.is_reset() => {
            note_emulated(tabs, tab_ref, emulation)
        }
        _ => false,
    };
    if effecting && let Some((_, tab)) = target.as_ref() {
        delivery.mutation.arm(tab);
    }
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
            if added_override
                && !err.1
                && let Some((_, tab)) = target.as_ref()
            {
                tabs.lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .script_overrides
                    .remove(tab.tab_id.as_str());
            }
            if let Some(capture) = sent_capture.take() {
                capture.failed(tabs, &err.0);
            }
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

    if method == TabMethod::Emulate
        && args["reset"] == true
        && ok.value["clearPending"] != true
        && let Some((_, tab)) = target.as_ref()
    {
        note_reset(tabs, tab);
    }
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
            phases.pointed_with_meta(
                cursor_ref,
                reply_point,
                method != TabMethod::Hover,
                crate::cursor::CursorPointMeta {
                    action: tab_call_action(method),
                    target_bounds: None,
                    swipe_trail: None,
                },
            );
        }
    }

    if !matches!(
        method,
        TabMethod::Open | TabMethod::SelectTab | TabMethod::ClaimExternalTab | TabMethod::Fetch
    ) && let Some(verified_url) = verified_url_of(&ok.value).map(str::to_owned)
    {
        if let Some(id) = minted_id.as_deref()
            && let Some(stored) = tabs.lock().unwrap().tabs.get_mut(id)
        {
            stored.last_url = Some(verified_url.clone());
            stored.url_stale = false;
        }
        if let Some(store) = ctx.site_notes {
            store.record_visit(ctx.thread, &verified_url);
        }
    } else if auth_wall::may_navigate(method)
        && let Some(id) = minted_id.as_deref()
        && let Some(stored) = tabs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .tabs
            .get_mut(id)
    {
        // The desktop's navigate, history and click replies carry no URL: keep where a navigate was headed, and ask
        // the browser before the next call that could act on the page.
        if let Some(target) = navigate_target {
            stored.last_url = Some(target);
        }
        stored.url_stale = true;
    }
    if let Some(withheld) = agent_url::withheld_read(method, &ok.value) {
        return (withheld, false);
    }

    let mut pending_site_note: Option<ReservedSiteNote<'_>> = None;
    let effecting = effecting || output.as_ref().is_some_and(|out| out.destination.is_some());
    let mut value = match method {
        TabMethod::Open | TabMethod::SelectTab | TabMethod::ClaimExternalTab => {
            let mut reply_value = ok.value;
            // The desktop's open verdict sits beside the tab fields; keep it out of the bound tab and hand it to the
            // verdict below, so a cleanly opened tab reads confirmed.
            let open_verification = reply_value
                .as_object_mut()
                .and_then(|obj| obj.remove("_verification"));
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
                Ok((mut bound, tab_ref, pending)) => {
                    pending_site_note = pending;
                    if let Some(phases) = ctx.cursor_phases {
                        let cursor_ref = tab_cursor_ref(ctx, &tab_ref);
                        tabs.lock()
                            .unwrap()
                            .record_cursor_target(cursor_ref.clone());
                        let _open_guard = phases.track_with_action(
                            &cursor_ref,
                            tab_call_key(ctx),
                            tab_call_action(method),
                        );
                    }
                    if let (Some(verification), Some(obj)) =
                        (open_verification, bound.as_object_mut())
                    {
                        obj.insert("_verification".into(), verification);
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
                full_page: true,
                scope: None,
                want_diff: false,
                base_observation_id: None,
                delta_capable: false,
            });
            let mut built = build_observation(
                &ok.value,
                &minted,
                tab.generation,
                ok.truncated,
                &meta,
                prev_obs.as_ref(),
            );
            let mut obs = built.shown.take();
            // Before the picture: an annotated one numbers only the rows that fit beside the note.
            let obs_url = obs
                .get("url")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            pending_site_note =
                attach_site_note(ctx, &mut obs, ok.value.get("siteNote"), obs_url.as_deref());
            if wants_observe_screenshot {
                let region = shot_options.region;
                if annotate_marks && region.is_some() {
                    return (
                        invalid_arg(
                            "An annotated screenshot shows the whole viewport; no picture was taken.",
                            "Call tab.annotatedScreenshot() without crop.",
                        ),
                        false,
                    );
                }
                let capture = SentCapture::begin(tabs, &tab);
                let shot_reply = match send_and_unwrap(
                    port,
                    &thread,
                    ScreenTabRequest::Screenshot {
                        full_page: None,
                        native_pixels: (shot_options.detail
                            == super::image_ingest::ImageDetail::High)
                            .then_some(true),
                        tab_ref: tab.clone(),
                        region,
                        format: shot_options.format,
                        quality: shot_options.quality,
                    },
                    ctx.deadline,
                    false,
                )
                .await
                {
                    Ok(reply) => reply,
                    Err(err) => {
                        capture.failed(tabs, &err.0);
                        return err;
                    }
                };
                capture.replied(tabs, &shot_reply.value, region.as_ref());
                if region.is_none()
                    && let Some(id) = minted_id.as_deref()
                {
                    update_stored_tab_geometry(
                        tabs,
                        id,
                        &shot_reply.value,
                        TabGeometrySource::FullScreenshot,
                    );
                }
                let obs_id = obs["observationId"].as_str().unwrap_or_default().to_owned();
                let shot_value = if annotate_marks {
                    let annotation = annotate::Annotation::new(&shot_reply.value, &ok.value);
                    let Some((annotated, marks)) = annotation.and_then(|mut annotation| {
                        let room = ctx.return_bytes.saturating_sub(RESULT_WRAPPER_BYTES);
                        let marked = annotation.numbers();
                        annotation.keep(&rows_for_marks(&mut obs, &mut built, &marked, room));
                        annotation.draw(&shot_reply.value)
                    }) else {
                        return (
                            refused(
                                "invalid_image",
                                "The capture could not be annotated: the image could not be read, or the page is scrolled and its element positions do not match the picture. No picture is passed off as marked.",
                                "Scroll to the top and take tab.annotatedScreenshot() again, or use tab.observe() with tab.screenshot().",
                            ),
                            false,
                        );
                    };
                    obs["marks"] = marks;
                    annotated
                } else {
                    shot_reply.value
                };
                match store_screenshot_image(
                    &shot_value,
                    images,
                    ctx.image_bytes,
                    obs_id,
                    tab.generation,
                    &shot_options,
                ) {
                    Ok(shot) => {
                        obs["image"] = shot.meta;
                        keep_delivered(tabs, minted_id.as_deref(), shot.map);
                    }
                    Err(err) => return (err, false),
                }
            }
            let max_obs_bytes = ctx.return_bytes.saturating_sub(RESULT_WRAPPER_BYTES);
            if fit_built_observation(&mut obs, &mut built, max_obs_bytes)
                && let Some(id) = obs["observationId"].as_str()
            {
                keep_long_read(
                    &mut tabs.lock().unwrap_or_else(|e| e.into_inner()).long_reads,
                    id,
                    built.text.as_ref().clone(),
                );
            }
            built.snapshot.guard = Some(ref_guard::RefGuard::issued(
                observation_request.expect("observe request"),
                &ok.value,
                &obs,
                &built.snapshot,
                prev_obs
                    .as_ref()
                    .and_then(|previous| previous.guard.as_ref()),
            ));
            let mut table = tabs.lock().unwrap();

            if let Some(id) = minted_id.as_deref()
                && let Some(stored) = table.tabs.get_mut(id)
            {
                stored.last_observation = Some(built.snapshot);
            }
            obs
        }
        TabMethod::Screenshot => {
            let (_, tab) = target.expect("screenshot resolved a tab");
            let output = output.expect("screenshot options");
            if !output.full_page {
                if let Some(capture) = sent_capture.take() {
                    capture.replied(tabs, &ok.value, shot_options.region.as_ref());
                }
                if shot_options.region.is_none()
                    && let Some(id) = minted_id.as_deref()
                {
                    update_stored_tab_geometry(
                        tabs,
                        id,
                        &ok.value,
                        TabGeometrySource::FullScreenshot,
                    );
                }
            }
            let mut options = shot_options;
            if ok.value["emulatedViewport"] == true
                && !args.as_object().is_some_and(|a| a.contains_key("detail"))
            {
                options.detail = super::image_ingest::ImageDetail::High;
            }
            match deliver(&ok.value, images, ctx, tab.generation, &options, output).await {
                Ok((meta, map)) => {
                    if let Some(map) = map {
                        keep_delivered(tabs, minted_id.as_deref(), map);
                    } else {
                        forget_pictures(&mut tabs.lock().unwrap_or_else(|e| e.into_inner()), &tab);
                    }
                    meta
                }
                Err(error) => return error,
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
    auth_wall::annotate(method, &mut value);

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
    if size > ctx.return_bytes
        && let Some(obj) = result_payload.get_mut("v").and_then(Value::as_object_mut)
        && obj.remove("authWall").is_some()
    {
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
    if let Some(mut pending) = pending_site_note.take()
        && result_payload["v"]
            .get("siteNote")
            .is_some_and(Value::is_string)
    {
        delivery.delivered_site_note_origins.push(pending.disarm());
    }
    // A dispatch receipt proves only that the desktop sent the input, never that the page
    // observably changed; omit `c` so the prelude honestly reports `verdict: "unverifiable"`.
    (json!({"result": result_payload}), effecting)
}

#[cfg(test)]
mod live_retro_tests;
#[cfg(test)]
mod shot_browser_tests;
#[cfg(test)]
mod tests;
