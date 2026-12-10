//! Port of v1 apps/server/src/screenCode/DesktopObserveLatency.ts @ 916b5ccc1b2 (runDesktopObserve,
//! observePage, observeWithin) with the sheet reads of DesktopInputPlan.ts (beginObservedSheet,
//! sheetReturnTarget, resolveObservedSheet, commitObservedSheet) and DesktopEvidence.ts
//! settleCaptureIfNeeded: a desktop read with its host time. The driver is behind ObserveDriver so
//! the engine owns the process and tests drive a fake. A Go to Folder input's sheet trigger comes
//! with the input slice; until then no read starts from one.

use std::collections::HashSet;

use async_trait::async_trait;
use serde_json::{Map, Value, json};

use super::bound::{
    BoundWindow, DesktopReadExtras, KeptTree, ReadReceipt, apply_desktop_read_extras,
    build_desktop_read_args, build_observe_timing, kept_elements, kept_screenshot_observation_id,
    model_diff_rows, read_receipt, retain_pairing_titles, structural_diff, with_timing,
};
use super::driver_replies::{WarningSource, driver_value, driver_warnings};
use super::frames::{bounds_of, element_frames, same_rect, window_origin};
use super::guards::inspect_tree_elements;
use super::observations::{Mode, RenderInput, ScreenObservations};
use super::observe_depth::{
    can_slice_structured, numbers_in, public_structure_reason, strip_partial_note,
    structure_problem, structured_tree_to_depth, structured_tree_within, tree_to_depth,
    tree_within, with_child_counts,
};
use super::observe_read::{
    DesktopPages, DesktopReadReason, ObservedDraftInput, READ_BOUNDS, bare_role,
    bounded_read_detail, build_observed_draft, desktop_query_arg, driver_query, frames_omission,
    listed_of, observe_scope, place_in_window, query_omission, render_failure,
    render_page_observation, screen_placement,
};
use super::sheets::normalize_sheet_state;
use super::target_points::{
    ImagePart, PointsStale, ScreenshotInput, build_screenshot_capture, tree_window_basis,
};
use super::tree_state::{
    NAMED_BY_TEXT_ROLES, parse_desktop_tree_state, parse_desktop_tree_state_structured,
};
use super::window_replace::{
    GHOST_FADE_POLL_STEPS_MS, GhostWindowResolution, WindowReplacedNotice, ghost_window_gone_error,
    is_ghost_empty_state, resolve_ghost_window, should_poll_fading_ghost,
};
use super::windows::{
    PRIMITIVE_RESULT_TOO_LARGE, WindowEntry, check_window_reply_state, other_windows_of,
    parse_window_list, sheet_parent_id,
};
use crate::cua::driver::{EnvelopeReply, SizedImage};
use crate::cua::screen_error::{OBSERVE_AND_RETRY, ScreenRunError, fail};

/// v1 CELL_RESERVE_MS and MIN_CALL_MS (ComputerUseCallCaps.ts).
pub const CELL_RESERVE_MS: i64 = 1_500;
pub const MIN_CALL_MS: i64 = 250;
/// v1 DesktopEvidence.ts SETTLE_MS.
const SETTLE_MS: i64 = 60;

/// The driver as a read uses it. read and list_windows answer as v1's request did: a driver
/// failure comes back classified (cua::desktop::driver_replies::driver_error), with its safety.
#[async_trait]
pub trait ObserveDriver: Send + Sync {
    /// get_window_state on the bound window (v1 boundRequest(bound, "nothing", ...)).
    async fn read(
        &self,
        bound: &mut BoundWindow,
        args: Value,
        deadline_ms: i64,
    ) -> Result<EnvelopeReply, Box<ScreenRunError>>;
    /// list_windows for the bound process.
    async fn list_windows(
        &self,
        pid: u64,
        deadline_ms: i64,
    ) -> Result<EnvelopeReply, Box<ScreenRunError>>;
    fn now_ms(&self) -> i64;
    async fn sleep_ms(&self, ms: i64);
}

/// What the call brings to a read.
#[derive(Debug, Clone)]
pub struct ObserveCall {
    pub capture: bool,
    pub call_id: u64,
    pub cell_id: String,
    pub deadline_ms: i64,
    pub tree_bytes: usize,
    pub return_bytes: usize,
    /// The macOS driver's JPEG is under half the PNG's bytes and takes a pixel click all the same.
    pub jpeg: bool,
    pub model_fit: bool,
}

/// What a read keeps besides the bound window.
pub struct ObserveDeps<'a> {
    pub observations: &'a mut ScreenObservations,
    /// The bound process's windows as this cell last listed them.
    pub known_windows: Option<&'a [WindowEntry]>,
    /// The host's latest target generation; a followed sheet raises it.
    pub epoch: &'a mut u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ObserveOutcome {
    pub value: Value,
    pub receipt: ReadReceipt,
    /// A screenshot's picture and its metadata (v1 reply.image / imageMetadata).
    pub image: Option<(SizedImage, Value)>,
    /// Observed window title carried alongside screenshot metadata for privacy gating.
    pub window_title: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ObserveError {
    pub error: Box<ScreenRunError>,
    /// The read named another window: the binding is stale and goes.
    pub evict_target: bool,
}

impl From<Box<ScreenRunError>> for ObserveError {
    fn from(error: Box<ScreenRunError>) -> Self {
        Self {
            error,
            evict_target: false,
        }
    }
}

fn err(code: &'static str, next_step: impl Into<String>) -> ObserveError {
    Box::new(fail(code, next_step)).into()
}

fn string(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str).filter(|s| !s.is_empty())
}

/// v1 observationReplyBudget: room left for an observation once the reply envelope and the
/// reserve are paid for, measured against GOAT 2's reply frame.
pub fn observation_reply_budget(call: &ObserveCall, reserve: usize) -> usize {
    let envelope = json!({"t": "reply", "cellId": call.cell_id, "callId": call.call_id, "result": {"v": null}});
    let envelope = serde_json::to_vec(&envelope).map_or(0, |b| b.len());
    call.tree_bytes.min(
        call.return_bytes
            .saturating_sub(envelope.saturating_sub(4))
            .saturating_sub(reserve),
    )
}

/// Retire the bound window's reads: the driver's earlier tokens are gone.
fn retire(bound: &mut BoundWindow, observations: &mut ScreenObservations) {
    observations.evict_target(&bound.target_id);
    bound.observation_id = None;
    bound.snapshot_id = None;
    bound.diff_baseline = false;
    bound.full_observation_id = None;
    bound.structural_diff = false;
    bound.last_read_cut = false;
    bound.pages = None;
    bound.elements_by_token = None;
    bound.rows = None;
    bound.full_rows = None;
    bound.last_tree = None;
}

/// Forget every read the bound window keeps (observation, pages, kept tree, element tokens),
/// for a read the host refused: nothing it produced may be paged, searched or acted on later.
pub fn forget_reads(bound: &mut BoundWindow, observations: &mut ScreenObservations) {
    retire(bound, observations);
    bound.within_pages = None;
}

/// v1 settleCaptureIfNeeded.
async fn settle_capture_if_needed(
    driver: &dyn ObserveDriver,
    capture: bool,
    bound: &mut BoundWindow,
    deadline_ms: i64,
) {
    if !bound.needs_settle_before_capture {
        return;
    }
    let now = driver.now_ms();
    let wait = match bound.input_driven_at {
        None => SETTLE_MS,
        Some(at) => (SETTLE_MS - (now - at)).clamp(0, SETTLE_MS),
    };
    let floor = if capture { 7_000 } else { MIN_CALL_MS } + wait;
    if deadline_ms - now - CELL_RESERVE_MS >= floor {
        if wait > 0 {
            driver.sleep_ms(wait).await;
        }
        bound.needs_settle_before_capture = false;
        bound.input_driven_at = None;
    }
}

/// v1 listedWindows: the bound process's windows, or none when the listing fails other than by a
/// person's input, a lock or a Stop, which end the read.
async fn listed_windows(
    driver: &dyn ObserveDriver,
    pid: u64,
    deadline_ms: i64,
) -> Result<Option<Vec<WindowEntry>>, Box<ScreenRunError>> {
    match driver.list_windows(pid, deadline_ms).await {
        Ok(reply) => Ok(parse_window_list(driver_value(&reply.envelope), pid, None)),
        Err(error)
            if matches!(
                error.code,
                "user_interacting" | "screen_locked" | "stopped_by_person"
            ) =>
        {
            Err(error)
        }
        Err(_) => Ok(None),
    }
}

/// v1 sheetReturnTarget: the window a followed sheet came from, when a fresh window list shows
/// the sheet gone and that window on screen.
async fn sheet_return_target(
    driver: &dyn ObserveDriver,
    bound: &BoundWindow,
    deadline_ms: i64,
) -> Result<Option<u64>, Box<ScreenRunError>> {
    let Some(origin) = bound
        .sheet_origin_window_id
        .filter(|o| *o != bound.window_id)
    else {
        return Ok(None);
    };
    if driver.now_ms() >= deadline_ms {
        return Ok(None);
    }
    let windows = listed_windows(driver, bound.pid, deadline_ms).await?;
    let current_on_screen = windows
        .as_ref()
        .and_then(|w| w.iter().find(|w| w.window_id == bound.window_id))
        .is_some_and(|w| w.is_on_screen);
    let origin_on_screen = windows
        .as_ref()
        .is_some_and(|w| w.iter().any(|w| w.window_id == origin && w.is_on_screen));
    Ok((origin_on_screen && !current_on_screen).then_some(origin))
}

/// v1 commitObservedSheet: moves the binding onto the window observe rendered.
fn commit_observed_sheet(
    bound: &mut BoundWindow,
    parent_id: Option<u64>,
    origin: Option<u64>,
    next_ref: &Value,
    next_bounds: Option<super::frames::Rect>,
) {
    if let Some(parent) = parent_id {
        bound.window_id = parent;
        bound.epoch = next_ref
            .get("generation")
            .and_then(Value::as_u64)
            .unwrap_or(bound.epoch);
        bound.target_ref = next_ref.clone();
        bound.points_stale = Some(PointsStale::Restart);
        bound.window_bounds = next_bounds;
        bound.screenshots.clear();
        bound.latest_screenshot = None;
    }
    bound.sheet_origin_window_id = origin.filter(|o| *o != bound.window_id);
}

fn timing(
    driver: &dyn ObserveDriver,
    started_at: i64,
    driver_ms: i64,
    parse_ms: i64,
    render_ms: i64,
) -> Value {
    build_observe_timing(started_at, driver.now_ms(), driver_ms, parse_ms, render_ms)
}

fn entries_of(state: &Map<String, Value>) -> Vec<Map<String, Value>> {
    state
        .get("elements")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
        .iter()
        .filter_map(Value::as_object)
        .cloned()
        .collect()
}

/// v1 observePage: the next part of a read its budget cut, from the elements it already holds.
fn observe_page(
    driver: &dyn ObserveDriver,
    deps: &mut ObserveDeps<'_>,
    bound: &mut BoundWindow,
    call: &ObserveCall,
    args: &Map<String, Value>,
) -> Result<ObserveOutcome, ObserveError> {
    let started_at = driver.now_ms();
    let raw_budget = observation_reply_budget(call, 0);
    let basis = bound.frames_basis;
    // The page is judged by the window its rows were read from, not by a later listing.
    let window_title = bound.pages.as_ref().and_then(|p| p.window_title.clone());
    let observation = render_page_observation(
        deps.observations,
        bound.pages.as_mut(),
        bound.observation_id.as_deref(),
        &bound.target_ref,
        bound.epoch,
        basis,
        args,
        raw_budget,
    )?;
    let render_ms = driver.now_ms() - started_at;
    let timing = timing(driver, started_at, 0, 0, render_ms);
    let reason = bound.pages.as_ref().and_then(|p| p.reason).or_else(|| {
        (observation.get("truncated") == Some(&Value::Bool(true))).then_some(DesktopReadReason::Cut)
    });
    Ok(ObserveOutcome {
        value: with_timing(observation, &timing, raw_budget.min(128 * 1024)),
        receipt: read_receipt(reason),
        image: None,
        window_title,
    })
}

/// v1 observeWithin: one element's subtree from the latest whole read, as a page of it.
fn observe_within(
    driver: &dyn ObserveDriver,
    deps: &mut ObserveDeps<'_>,
    bound: &mut BoundWindow,
    call: &ObserveCall,
    args: &Map<String, Value>,
) -> Result<ObserveOutcome, ObserveError> {
    let started_at = driver.now_ms();
    let index = args
        .get("within")
        .and_then(Value::as_f64)
        .filter(|n| n.fract() == 0.0 && *n >= 0.0)
        .map(|n| n as usize)
        .ok_or_else(|| {
            err(
                "invalid_argument",
                "within takes an element number from the latest observe().",
            )
        })?;
    let Some(kept) = bound.last_tree.clone().filter(|k| {
        Some(k.base.as_str()) == bound.observation_id.as_deref()
            && string(args.get("withinBase")) == Some(k.base.as_str())
    }) else {
        return Err(err(
            "stale_reference",
            "within reads part of the latest whole read of this window; call observe() or observe({depth}) first.",
        ));
    };
    let tree = string(kept.state.get("tree_markdown"))
        .unwrap_or("")
        .to_owned();
    let kept_entries = entries_of(&kept.state);
    let (sub, kept_numbers, used_structured) = if let Some(problem) =
        structure_problem(&tree, &listed_of(&kept_entries))
    {
        if problem == "some text in this window spans lines"
            && let Some((sub, indices)) = structured_tree_within(&kept_entries, index)
        {
            (sub, indices, true)
        } else if problem == "some text in this window spans lines"
            && can_slice_structured(&kept_entries)
        {
            return Err(err(
                "stale_reference",
                format!("No [{index}] in the latest read; use a number from observe()."),
            ));
        } else {
            let mut error = err(
                "unsupported",
                format!(
                    "Part of this read cannot be shown on its own: {problem}. Use observe({{after}}) or observe({{query}})."
                ),
            );
            error.error.public_message = Some(public_structure_reason(problem));
            return Err(error);
        }
    } else {
        let Some(sub) = tree_within(&tree, index) else {
            return Err(err(
                "stale_reference",
                format!("No [{index}] in the latest read; use a number from observe()."),
            ));
        };
        let nums = numbers_in(&sub);
        (sub, nums, false)
    };
    let mut state = kept.state.clone();
    state.insert("tree_markdown".into(), json!(sub));
    state.insert(
        "elements".into(),
        Value::Array(kept_elements(&kept.state, &kept_numbers)),
    );
    state.insert(
        "elements_complete".into(),
        json!(kept.state.get("elements_complete") == Some(&Value::Bool(true)) && !kept.cut),
    );
    let tree = parse_desktop_tree_state_structured(&state, false, None, false, used_structured);
    let origin = window_origin(&kept_entries);
    // Frames stay only while the window is where the read measured it.
    let placed_origin = origin.filter(|o| bound.frames_basis.is_some_and(|b| same_rect(*o, b)));
    let frames = bound.frames.clone().unwrap_or_default();
    let (rows, dropped) = place_in_window(&tree.shown, &tree.elements, &frames, placed_origin);
    let raw_budget = observation_reply_budget(call, 0);
    let draft = build_observed_draft(ObservedDraftInput {
        target_ref: &bound.target_ref,
        generation: bound.epoch,
        state: &state,
        filtered: false,
        limit: READ_BOUNDS[0],
        shown: rows,
        shown_text: tree.shown_text.clone(),
        omitted: frames_omission(dropped),
        screen: screen_placement(&tree.shown, placed_origin),
        fallback_title: None,
    });
    let observation = deps
        .observations
        .render_observation(RenderInput {
            draft,
            mode: Mode::Query,
            base_observation_id: None,
            prediffed: false,
            reset_reason: None,
            scope: Some(format!("within [{index}]")),
            page: Some(kept.base.clone()),
            tree_bytes: raw_budget,
        })
        .map_err(|cause| ObserveError::from(Box::new(render_failure(cause))))?;
    let id = observation["observationId"]
        .as_str()
        .unwrap_or("")
        .to_owned();
    match &mut bound.within_pages {
        Some((base, ids)) if *base == kept.base => {
            ids.insert(id);
        }
        _ => bound.within_pages = Some((kept.base.clone(), HashSet::from([id]))),
    }
    let render_ms = driver.now_ms() - started_at;
    let timing = timing(driver, started_at, 0, 0, render_ms);
    let reason = kept.reason.or_else(|| {
        (observation.get("truncated") == Some(&Value::Bool(true))).then_some(DesktopReadReason::Cut)
    });
    let window_title = string(state.get("window_title"))
        .or_else(|| string(state.get("title")))
        .map(str::to_owned);
    Ok(ObserveOutcome {
        value: with_timing(observation, &timing, raw_budget.min(128 * 1024)),
        receipt: read_receipt(reason),
        image: None,
        window_title,
    })
}

/// The sheet a read resolved to (v1 resolveObservedSheet's result).
struct Sheet {
    reply: EnvelopeReply,
    state: Map<String, Value>,
    parent_id: Option<u64>,
    followed_sheet: bool,
    expected_window_id: u64,
    origin: Option<u64>,
    extra_omitted: Vec<Value>,
}

struct Reader<'a> {
    driver: &'a dyn ObserveDriver,
    call: &'a ObserveCall,
    since: Option<String>,
    extras: DesktopReadExtras,
    retired: bool,
    warnings: Vec<String>,
    driver_ms: i64,
}

impl Reader<'_> {
    async fn read(
        &mut self,
        bound: &mut BoundWindow,
        limit: usize,
        filter: Option<&str>,
        window_id: u64,
        allow_diff: bool,
    ) -> Result<EnvelopeReply, ObserveError> {
        let sent_at = self.driver.now_ms();
        let since = (allow_diff
            && !self.retired
            && window_id == bound.window_id
            && limit == READ_BOUNDS[0]
            && filter.is_none())
        .then(|| self.since.clone())
        .flatten();
        let mut args = build_desktop_read_args(
            bound.pid,
            window_id,
            self.call.capture,
            self.call.jpeg,
            self.call.model_fit,
            limit,
            filter,
            since.as_deref(),
        );
        let mut effective_extras = self.extras.clone();
        if !allow_diff
            || self.retired
            || window_id != bound.window_id
            || bound.snapshot_id.is_none()
        {
            effective_extras.diff_from_snapshot_id = None;
        }
        apply_desktop_read_extras(&mut args, &effective_extras);
        let reply = self
            .driver
            .read(bound, args.clone(), self.call.deadline_ms)
            .await?;
        super::browser_surface::record(bound, &args, driver_value(&reply.envelope));
        self.driver_ms += self.driver.now_ms() - sent_at;
        for warning in driver_warnings(&reply.envelope, WarningSource::Read) {
            if !self.warnings.contains(&warning) && self.warnings.len() < 4 {
                self.warnings.push(warning);
            }
        }
        Ok(reply)
    }
}

fn oversized(reply: &EnvelopeReply) -> bool {
    driver_value(&reply.envelope)
        .and_then(|v| v.get("code"))
        .and_then(Value::as_str)
        == Some(PRIMITIVE_RESULT_TOO_LARGE)
}

/// v1 verifyReply: the read describes the expected window, else its reads retire.
fn verify(
    bound: &mut BoundWindow,
    observations: &mut ScreenObservations,
    reader: &mut Reader<'_>,
    reply: &EnvelopeReply,
    expected_window_id: u64,
    query: bool,
) -> Result<Map<String, Value>, ObserveError> {
    let raw = driver_value(&reply.envelope).and_then(Value::as_object);
    match check_window_reply_state(
        raw,
        bound.pid,
        expected_window_id,
        reader.call.capture,
        query,
    ) {
        Ok(()) => Ok(raw.cloned().unwrap_or_default()),
        Err(checked) => {
            reader.retired = true;
            retire(bound, observations);
            Err(ObserveError {
                error: Box::new(checked.error),
                evict_target: checked.evict_target,
            })
        }
    }
}

/// Hint surfaced when a Chromium/Electron `AXWebArea` window appears occluded or produces an
/// identical screenshot after input due to background compositor paint throttling (`thr_2f1197e5`).
pub const CHROMIUM_BACKGROUND_PAINT_FREEZE_HINT: &str = "Chromium/Electron AXWebArea may pause background repainting while occluded; screenshots can look frozen until the window is uncovered or brought to front with app.bringToFront() (after foreground approval). Verify state with app.observe().";

fn state_has_ax_web_area(state: &Map<String, Value>) -> bool {
    if state
        .get("tree_markdown")
        .and_then(Value::as_str)
        .is_some_and(|tree| tree.contains("AXWebArea"))
    {
        return true;
    }
    state
        .get("elements")
        .and_then(Value::as_array)
        .is_some_and(|elements| {
            elements.iter().any(|el| {
                el.get("role")
                    .and_then(Value::as_str)
                    .is_some_and(|role| role == "AXWebArea" || role == "WebArea")
            })
        })
}

fn state_is_occluded(state: &Map<String, Value>) -> bool {
    state.get("is_occluded") == Some(&Value::Bool(true))
        || state.get("occluded") == Some(&Value::Bool(true))
}

fn bytes_fingerprint(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn push_warning_unique(warnings: &mut Vec<String>, warning: &str) {
    if !warnings.iter().any(|w| w == warning) && warnings.len() < 4 {
        warnings.push(warning.to_owned());
    }
}

/// v1 runDesktopObserve.
pub async fn run_observe(
    driver: &dyn ObserveDriver,
    deps: &mut ObserveDeps<'_>,
    bound: &mut BoundWindow,
    call: &ObserveCall,
    args: &Map<String, Value>,
) -> Result<ObserveOutcome, ObserveError> {
    let capture = call.capture;
    if !capture && args.contains_key("within") {
        return observe_within(driver, deps, bound, call, args);
    }
    let depth = if capture { None } else { args.get("depth") };
    let depth = match depth {
        None => None,
        Some(value) => Some(
            value
                .as_f64()
                .filter(|n| n.fract() == 0.0 && (1.0..=10.0).contains(n))
                .map(|n| n as usize)
                .ok_or_else(|| err("invalid_argument", "depth is a whole number from 1 to 10."))?,
        ),
    };
    // Any read starts the tree baseline over; only a whole read below sets it again.
    bound.full_rows = None;
    if !capture && args.contains_key("after") {
        return observe_page(driver, deps, bound, call, args);
    }
    let started_at = driver.now_ms();
    let mode = args.get("mode").and_then(Value::as_str);
    let has_query_arg = args.get("query").is_some_and(|v| !v.is_null());
    let query_mode = !capture && (mode == Some("query") || (mode.is_none() && has_query_arg));
    let query = if query_mode {
        desktop_query_arg(args.get("query"))
    } else {
        None
    };
    if query_mode && query.is_none() {
        return Err(err(
            "invalid_argument",
            "Query by {role, name, text, id}: name at least one.",
        ));
    }
    let search = query.as_ref().and_then(driver_query).map(str::to_owned);
    let base_observation_id = string(args.get("baseObservationId")).map(str::to_owned);
    let text_named_baseline = bound
        .rows
        .as_ref()
        .is_some_and(|rows| rows.iter().any(|r| r.lifted));
    let interactive_only = args.get("interactiveOnly") == Some(&Value::Bool(true));
    let since = (!capture
        && query.is_none()
        && !interactive_only
        && mode == Some("diff")
        && bound.diff_baseline
        && bound.full_observation_id.is_some()
        && base_observation_id.is_some()
        && base_observation_id == bound.observation_id)
        .then(|| bound.snapshot_id.clone())
        .flatten();
    let diff_from_snapshot_id = match args.get("diff_from_snapshot_id") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if !s.trim().is_empty() => Some(s.trim().to_owned()),
        Some(_) => {
            return Err(err(
                "invalid_argument",
                "diff_from_snapshot_id must be a non-empty string.",
            ));
        }
    };
    let compact_tree = match args.get("compact_tree") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(v)) => *v,
        Some(_) => {
            return Err(err("invalid_argument", "compact_tree must be a boolean."));
        }
    };
    let settle_before_read_ms = match args.get("settle_before_read_ms") {
        None | Some(Value::Null) => None,
        Some(v) => match v.as_u64().filter(|ms| *ms <= 500) {
            Some(ms) => Some(ms),
            None => {
                return Err(err(
                    "invalid_argument",
                    "settle_before_read_ms must be an integer from 0 to 500.",
                ));
            }
        },
    };
    let mut reader = Reader {
        driver,
        call,
        since: since.clone(),
        extras: DesktopReadExtras {
            diff_from_snapshot_id,
            compact_tree,
            settle_before_read_ms,
        },
        retired: false,
        warnings: Vec::new(),
        driver_ms: 0,
    };
    let mut parse_ms = 0;
    let mut render_ms = 0;
    let mut limit = READ_BOUNDS[0];
    settle_capture_if_needed(driver, capture, bound, call.deadline_ms).await;
    let read_window = if capture {
        bound.window_id
    } else {
        sheet_return_target(driver, bound, call.deadline_ms)
            .await?
            .unwrap_or(bound.window_id)
    };
    let mut reply = reader.read(bound, limit, None, read_window, true).await?;
    // Retire before any retry, which may fail after this read already retired the old tokens.
    if oversized(&reply) {
        reader.retired = true;
        retire(bound, deps.observations);
    }
    // A query reads the bounded window whole, where names from nearby text are known, and asks
    // the driver to filter only when that is too large.
    let filtered = query.is_some() && search.is_some() && oversized(&reply);
    if filtered {
        reply = reader
            .read(bound, limit, search.as_deref(), read_window, true)
            .await?;
    }
    // A whole tree too large to carry walks fewer elements, within the call's deadline.
    if !capture && query.is_none() {
        for smaller in &READ_BOUNDS[1..] {
            if !oversized(&reply) || driver.now_ms() >= call.deadline_ms {
                break;
            }
            limit = *smaller;
            reply = reader.read(bound, limit, None, read_window, true).await?;
        }
    }
    let retired_before_sheet = reader.retired;
    // v1 resolveObservedSheet (without a Go to Folder trigger).
    let from = bound.window_id;
    let has_query = query.is_some();
    let stay = |reply: EnvelopeReply, state: Map<String, Value>, bound: &BoundWindow| Sheet {
        reply,
        state: if capture {
            state
        } else {
            normalize_sheet_state(&state, filtered)
        },
        parent_id: None,
        followed_sheet: false,
        expected_window_id: from,
        origin: bound.sheet_origin_window_id,
        extra_omitted: Vec::new(),
    };
    let sheet = if read_window != from {
        let state = verify(
            bound,
            deps.observations,
            &mut reader,
            &reply,
            read_window,
            has_query,
        )?;
        Sheet {
            parent_id: Some(read_window),
            followed_sheet: true,
            expected_window_id: read_window,
            origin: None,
            ..stay(reply, state, bound)
        }
    } else {
        let state = verify(
            bound,
            deps.observations,
            &mut reader,
            &reply,
            from,
            has_query,
        )?;
        match sheet_parent_id(&state).filter(|p| !capture && *p != from) {
            Some(parent) if driver.now_ms() < call.deadline_ms => {
                reader.retired = true;
                retire(bound, deps.observations);
                let reply = reader
                    .read(
                        bound,
                        limit,
                        if filtered { search.as_deref() } else { None },
                        parent,
                        true,
                    )
                    .await?;
                let state = verify(
                    bound,
                    deps.observations,
                    &mut reader,
                    &reply,
                    parent,
                    has_query,
                )?;
                let origin = bound.sheet_origin_window_id.filter(|o| *o != parent);
                Sheet {
                    parent_id: Some(parent),
                    followed_sheet: true,
                    expected_window_id: parent,
                    origin,
                    ..stay(reply, state, bound)
                }
            }
            _ => stay(reply, state, bound),
        }
    };
    let Sheet {
        mut reply,
        mut state,
        mut parent_id,
        followed_sheet,
        mut expected_window_id,
        origin: mut sheet_origin,
        extra_omitted,
    } = sheet;
    // CUA-N1: detect hidden/closed ghost windows (`ax_window_unresolved` or empty unfiltered tree
    // on an off-screen/absent window). Implicit read-only handles safely rebind to a single live
    // replacement window; explicit windowId binds or ambiguous replacements fail closed.
    let allow_window_replace = args.get("noWindowReplace").and_then(Value::as_bool) != Some(true);
    let mut window_replaced: Option<WindowReplacedNotice> = None;
    if !capture
        && !followed_sheet
        && is_ghost_empty_state(&state, filtered, has_query)
        && driver.now_ms() < call.deadline_ms
    {
        let mut windows = listed_windows(driver, bound.pid, call.deadline_ms).await?;
        // NEW-P2-CUA-N1-RACE: during AppKit's ~500ms `orderOut:` fade, AX detaches before
        // `CGWindowListCopyWindowInfo` drops `is_on_screen`. Re-poll briefly (bounded by deadline)
        // for an authoritative `!is_on_screen` / absent closure signal; never rebind or evict
        // while `bound.window_id` remains live on-screen.
        for &step_ms in GHOST_FADE_POLL_STEPS_MS {
            if !should_poll_fading_ghost(bound, &state, windows.as_deref(), driver.now_ms()) {
                break;
            }
            let remaining = call.deadline_ms.saturating_sub(driver.now_ms());
            if remaining <= 0 {
                break;
            }
            driver.sleep_ms(step_ms.min(remaining)).await;
            if driver.now_ms() >= call.deadline_ms {
                break;
            }
            windows = listed_windows(driver, bound.pid, call.deadline_ms).await?;
        }
        match resolve_ghost_window(bound, &state, windows.as_deref(), allow_window_replace) {
            GhostWindowResolution::NotGhost => {}
            GhostWindowResolution::Rebind {
                replacement,
                windows,
            } => {
                let from_window_id = bound.window_id;
                let to_window_id = replacement.window_id;
                reader.retired = true;
                retire(bound, deps.observations);
                reply = reader
                    .read(
                        bound,
                        limit,
                        if filtered { search.as_deref() } else { None },
                        to_window_id,
                        false,
                    )
                    .await?;
                let verified = verify(
                    bound,
                    deps.observations,
                    &mut reader,
                    &reply,
                    to_window_id,
                    has_query,
                )?;
                state = normalize_sheet_state(&verified, filtered);
                bound.bound_windows = Some(windows);
                parent_id = Some(to_window_id);
                expected_window_id = to_window_id;
                sheet_origin = None;
                let title = string(state.get("window_title"))
                    .or_else(|| string(state.get("title")))
                    .filter(|t| !t.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| replacement.title.clone());
                let notice = WindowReplacedNotice {
                    from_window_id,
                    to_window_id,
                    title,
                };
                push_warning_unique(&mut reader.warnings, &notice.warning_text());
                window_replaced = Some(notice);
            }
            GhostWindowResolution::WindowGone { candidates } => {
                retire(bound, deps.observations);
                return Err(ObserveError {
                    evict_target: true,
                    error: Box::new(ghost_window_gone_error(bound, &candidates)),
                });
            }
        }
    }
    let window_switched = followed_sheet || window_replaced.is_some();
    let status = string(state.get("since_status")).map(str::to_owned);
    let diff_status = matches!(status.as_deref(), Some("diff" | "no_change"));
    let needs_full_for_names = since.is_some()
        && !window_switched
        && diff_status
        && entries_of(&state).iter().any(|entry| {
            NAMED_BY_TEXT_ROLES.contains(&string(entry.get("role")).unwrap_or(""))
                && string(entry.get("element_token")).is_some()
                && string(entry.get("label")).is_none()
        });
    let too_many_moved = string(state.get("tree_diff"))
        .unwrap_or("")
        .contains("reindexed: more shifted ranges not listed");
    let missing_diff_base = diff_status
        && (reader.retired || bound.full_observation_id.is_none() || base_observation_id.is_none());
    if needs_full_for_names || too_many_moved || missing_diff_base {
        reader.retired = true;
        retire(bound, deps.observations);
        reply = reader
            .read(bound, limit, None, expected_window_id, false)
            .await?;
        let verified = verify(
            bound,
            deps.observations,
            &mut reader,
            &reply,
            expected_window_id,
            has_query,
        )?;
        state = normalize_sheet_state(&verified, false);
        if matches!(
            string(state.get("since_status")),
            Some("diff" | "no_change")
        ) {
            return Err(err("downstream_failure", "The full read returned a diff."));
        }
    }
    let from_sheet_id = bound.window_id;
    let interactive = !capture && interactive_only;
    let next_bounds = if window_switched {
        state
            .get("window_bounds")
            .filter(|b| b.is_object())
            .and_then(bounds_of)
            .or_else(|| {
                bound
                    .bound_windows
                    .as_ref()
                    .and_then(|w| w.iter().find(|w| w.window_id == expected_window_id))
                    .and_then(|w| w.bounds)
            })
    } else {
        bound.window_bounds
    };
    // The app's other windows on screen, such as a chat an input opened or an alert in front, as
    // they stand at this read. The cell's own listing can be from before the window opened (a
    // bind in an earlier cell, an input's after-list) or absent (a launch binds without one), so
    // the read lists the app again while time allows and keeps the cell's listing as fallback.
    let other_windows: Vec<Value> = if capture {
        Vec::new()
    } else {
        // Optional: bounded so it never spends the reserve the rest of the cell needs.
        let list_deadline_ms = call.deadline_ms - CELL_RESERVE_MS;
        let fresh = if list_deadline_ms - driver.now_ms() >= MIN_CALL_MS {
            listed_windows(driver, bound.pid, list_deadline_ms).await?
        } else {
            None
        };
        // A listing without the window this read just described is not trusted over the cell's.
        let fresh = fresh.filter(|list| {
            list.iter()
                .any(|w| w.window_id == expected_window_id || w.window_id == bound.window_id)
        });
        other_windows_of(
            fresh.as_deref().or(deps.known_windows),
            &[bound.window_id, expected_window_id],
        )
        .into_iter()
        .map(|(id, title)| json!({"window_id": id, "title": title}))
        .collect()
    };
    let len = |v: &Value| serde_json::to_vec(v).map_or(0, |b| b.len());
    let warning_bytes = if reader.warnings.is_empty() {
        0
    } else {
        len(&json!({"warnings": reader.warnings}))
    } + if other_windows.is_empty() {
        0
    } else {
        len(&json!({"otherWindows": other_windows}))
    } + window_replaced
        .as_ref()
        .map_or(0, |r| len(&json!({"windowReplaced": r.to_json()})));
    let raw_budget = observation_reply_budget(call, warning_bytes);
    // A screenshot-only read that kept the tree's driver snapshot keeps its tokens, so the tree's
    // observation, rows and frames stay. Any other read retired them in the driver.
    let kept = kept_screenshot_observation_id(capture, bound, &state);
    let mut observation_id = kept.clone();
    if kept.is_none() {
        let parse_at = driver.now_ms();
        let current_status = status.clone();
        let diff_text = string(state.get("tree_diff")).map(str::to_owned);
        let is_diff = !needs_full_for_names
            && !too_many_moved
            && !missing_diff_base
            && !reader.retired
            && bound.full_observation_id.is_some()
            && base_observation_id.is_some()
            && since.is_some()
            && !window_switched
            && matches!(current_status.as_deref(), Some("diff" | "no_change"))
            && diff_text.is_some();
        let fallback_reason: Option<String> = if mode != Some("diff") || is_diff {
            None
        } else if too_many_moved {
            Some("full read: too many rows moved".into())
        } else if needs_full_for_names
            || (since.is_none()
                && base_observation_id.is_some()
                && base_observation_id == bound.observation_id
                && text_named_baseline)
        {
            Some("full read: rows named by their text".into())
        } else if window_switched {
            Some("full read: window changed".into())
        } else if reader.retired && !retired_before_sheet {
            Some("full read: sheet probe retired the previous observation".into())
        } else if since.is_none() {
            Some(
                if base_observation_id.is_some() && base_observation_id == bound.observation_id {
                    if bound.last_read_cut {
                        "full read: the last read was cut"
                    } else {
                        "full read: scope changed"
                    }
                } else {
                    "full read: observation expired"
                }
                .into(),
            )
        } else if current_status.as_deref() == Some("unknown_snapshot") {
            Some("full read: snapshot expired".into())
        } else {
            Some(format!(
                "full read: {}",
                current_status
                    .as_deref()
                    .unwrap_or("diff unavailable")
                    .replace('_', " ")
            ))
        };
        let rows = if is_diff {
            model_diff_rows(diff_text.as_deref().unwrap_or(""))
        } else {
            String::new()
        };
        let focus = if current_status.as_deref() == Some("no_change") {
            diff_text
                .as_deref()
                .and_then(|d| {
                    let at = d.find("; focused element is [")?;
                    let rest = &d[at + "; focused element is [".len()..];
                    let end = rest.find(|c: char| !c.is_ascii_digit())?;
                    (end > 0 && rest[end..].starts_with(']'))
                        .then(|| d[at..at + "; focused element is [".len() + end + 1].to_owned())
                })
                .unwrap_or_default()
        } else {
            String::new()
        };
        let raw = strip_partial_note(string(state.get("tree_markdown")).unwrap_or(""));
        let mut tree_state = state.clone();
        let mut depth_cut = None;
        let mut used_structured_depth = false;
        if let Some(depth) = depth {
            let state_entries = entries_of(&state);
            let problem = if is_diff {
                Some("it came back as a diff")
            } else {
                structure_problem(&raw.tree, &listed_of(&state_entries))
            };
            if let Some(problem) = problem {
                if problem == "some text in this window spans lines"
                    && let Some(cut) = structured_tree_to_depth(&state_entries, depth)
                {
                    tree_state.insert("tree_markdown".into(), json!(cut.text));
                    tree_state.insert(
                        "elements".into(),
                        Value::Array(kept_elements(&state, &cut.kept_indices)),
                    );
                    tree_state.insert(
                        "elements_complete".into(),
                        json!(
                            state.get("elements_complete") == Some(&Value::Bool(true))
                                && !cut.dropped
                                && !raw.cut
                        ),
                    );
                    depth_cut = Some(super::observe_depth::ToDepth {
                        text: cut.text,
                        counts: cut.counts,
                        dropped: cut.dropped,
                    });
                    used_structured_depth = true;
                } else {
                    reader.retired = true;
                    retire(bound, deps.observations);
                    let mut error = err(
                        "unsupported",
                        format!(
                            "This window was read, but {problem}, so it cannot be shown by depth. Use observe(), observe({{after}}) or observe({{query}})."
                        ),
                    );
                    error.error.public_message = Some(public_structure_reason(problem));
                    return Err(error);
                }
            } else {
                let cut = tree_to_depth(&raw.tree, depth);
                tree_state.insert("tree_markdown".into(), json!(cut.text));
                tree_state.insert(
                    "elements".into(),
                    Value::Array(kept_elements(&state, &numbers_in(&cut.text))),
                );
                tree_state.insert(
                    "elements_complete".into(),
                    json!(
                        state.get("elements_complete") == Some(&Value::Bool(true))
                            && !cut.dropped
                            && !raw.cut
                    ),
                );
                depth_cut = Some(cut);
            }
        }
        let tree = parse_desktop_tree_state_structured(
            &tree_state,
            filtered,
            query.as_ref(),
            interactive,
            used_structured_depth,
        );
        // A depth read shows part of the window, but guards, frames and named actions cover all
        // of it, so an element first shown by observe({within}) is checked like a whole read's.
        let whole = if depth_cut.is_some() {
            parse_desktop_tree_state(&state, filtered, query.as_ref(), interactive)
        } else {
            tree.clone()
        };
        let truncated_state = state.get("truncated") == Some(&Value::Bool(true));
        let tree_text = match &depth_cut {
            Some(cut) => {
                with_child_counts(&tree.shown_text, &cut.counts, raw.cut || truncated_state)
            }
            None => tree.shown_text.clone(),
        };
        let numbers_changed = is_diff
            && (bound.structural_diff || structural_diff(&rows, bound.rows.as_deref(), &tree.rows));
        let frames = element_frames(&whole.elements);
        // The agent reads frames in window points; internal geometry stays in screen points.
        let origin = window_origin(&whole.elements);
        let (placed_rows, dropped) = place_in_window(&tree.shown, &tree.elements, &frames, origin);
        let mut omitted = match &query {
            Some(q) => query_omission(&state, tree.shown.len(), filtered, tree.rows.len(), Some(q)),
            None if limit < READ_BOUNDS[0] => {
                vec![json!({"kind": "budget", "detail": bounded_read_detail(limit)})]
            }
            None => Vec::new(),
        };
        omitted.extend(extra_omitted.iter().cloned());
        omitted.extend(frames_omission(dropped));
        // The read's own window frame, when it has one, is where its elements were measured.
        let screen = screen_placement(&tree.shown, origin.or(next_bounds));
        deps.observations.evict_target(&bound.target_id);
        bound.observation_id = None;
        bound.snapshot_id = None;
        bound.rows = Some(match (&bound.rows, is_diff && !numbers_changed) {
            (Some(previous), true) => retain_pairing_titles(previous, &tree.shown, &rows),
            _ => whole.shown.clone(),
        });
        // Only a whole read compares: a cut, filtered or degraded one drops rows the window has.
        if !capture
            && query.is_none()
            && depth.is_none()
            && !interactive
            && !filtered
            && !truncated_state
            && state.get("degraded") != Some(&Value::Bool(true))
            && limit == READ_BOUNDS[0]
            && bound.rows.as_ref().is_some_and(|r| !r.is_empty())
        {
            bound.full_rows = bound.rows.clone();
        }
        bound.elements_by_token = Some(inspect_tree_elements(
            &whole.elements,
            &whole.rows,
            Some(&whole.markdown),
            state.get("tree_markdown").and_then(Value::as_str),
        ));
        let basis = tree_window_basis(&frames, next_bounds);
        bound.frames = Some(frames);
        bound.frames_basis = basis;
        let render_at = driver.now_ms();
        parse_ms = render_at - parse_at;
        let next_epoch = if window_switched {
            *deps.epoch + 1
        } else {
            bound.epoch
        };
        let mut next_ref = bound.target_ref.clone();
        if window_switched {
            next_ref["generation"] = json!(next_epoch);
        }
        let scope = match depth {
            Some(depth) => Some(format!(
                "{} depth {depth}",
                observe_scope(
                    followed_sheet,
                    from_sheet_id,
                    expected_window_id,
                    false,
                    false
                )
                .unwrap_or_else(|| "window".to_owned())
            )),
            None => observe_scope(
                followed_sheet,
                from_sheet_id,
                expected_window_id,
                query.is_some(),
                interactive,
            ),
        };
        let snapshot_id = string(state.get("snapshot_id")).map(str::to_owned);
        let snapshot_budget = snapshot_id.as_ref().map_or(0, |id| len(&json!(id)) + 12);
        let shown_text = if is_diff {
            let base = base_observation_id.as_deref().unwrap_or("");
            if current_status.as_deref() == Some("no_change") {
                if numbers_changed {
                    format!("no change since {base}; numbers as in that observation{focus}")
                } else {
                    format!("no change; numbers unchanged{focus}")
                }
            } else if numbers_changed {
                format!(
                    "{rows}\nother numbers unchanged since {base}; observe({{diff:false}}) lists every current number"
                )
            } else {
                format!(
                    "{rows}\nother numbers unchanged; latest full observation is {}",
                    bound.full_observation_id.as_deref().unwrap_or("")
                )
            }
        } else {
            tree_text.clone()
        };
        let fallback_title = bound
            .bound_windows
            .as_ref()
            .and_then(|w| w.iter().find(|w| w.window_id == expected_window_id))
            .map(|w| w.title.clone());
        let mut draft = build_observed_draft(ObservedDraftInput {
            target_ref: &next_ref,
            generation: next_epoch,
            state: &tree_state,
            filtered,
            limit,
            shown: placed_rows.clone(),
            shown_text,
            omitted,
            screen: screen.clone(),
            fallback_title: fallback_title.as_deref(),
        });
        if query.as_ref().is_some_and(|q| q.role.is_some()) && tree.shown.is_empty() {
            // A role is the driver's raw string; the contract bounds each item at 200.
            let mut roles: Vec<String> = tree
                .rows
                .iter()
                .map(|row| crate::cua::js::utf16_prefix(&bare_role(&row.role), 200).to_owned())
                .collect();
            roles.sort();
            roles.dedup();
            roles.truncate(32);
            draft.roles_present = Some(roles);
        }
        let observation = deps
            .observations
            .render_observation(RenderInput {
                draft,
                mode: if query.is_some() {
                    Mode::Query
                } else if is_diff {
                    Mode::Diff
                } else {
                    Mode::Full
                },
                base_observation_id: if is_diff {
                    base_observation_id.clone()
                } else {
                    None
                },
                prediffed: is_diff && base_observation_id.is_some(),
                reset_reason: fallback_reason,
                scope,
                page: None,
                tree_bytes: raw_budget.saturating_sub(snapshot_budget),
            })
            .map_err(|cause| ObserveError::from(Box::new(render_failure(cause))))?;
        render_ms = driver.now_ms() - render_at;
        let id = observation["observationId"]
            .as_str()
            .unwrap_or("")
            .to_owned();
        observation_id = Some(id.clone());
        bound.observation_id = Some(id.clone());
        if !capture {
            bound.needs_settle_before_capture = false;
            if window_switched {
                *deps.epoch = next_epoch;
            }
            commit_observed_sheet(bound, parent_id, sheet_origin, &next_ref, next_bounds);
            if let Some(snapshot) = &snapshot_id {
                bound.snapshot_id = Some(snapshot.clone());
            }
            let truncated = observation.get("truncated") == Some(&Value::Bool(true));
            bound.last_read_cut = query.is_none() && depth.is_none() && !interactive && truncated;
            bound.diff_baseline = query.is_none()
                && depth.is_none()
                && !interactive
                && !truncated
                && !tree.shown.iter().any(|r| r.lifted);
            if !bound.diff_baseline {
                bound.full_observation_id = None;
                bound.structural_diff = false;
            } else if !is_diff {
                bound.full_observation_id = Some(id.clone());
                bound.structural_diff = false;
            } else if numbers_changed {
                bound.structural_diff = true;
            }
            let reason = if state.get("degraded") == Some(&Value::Bool(true)) {
                Some(DesktopReadReason::Degraded)
            } else if filtered {
                Some(DesktopReadReason::Filtered)
            } else if observation.get("incompleteSearch") == Some(&Value::Bool(true)) {
                Some(DesktopReadReason::IncompleteSearch)
            } else if truncated || raw.cut {
                Some(DesktopReadReason::Cut)
            } else {
                None
            };
            let elements = observation["elements"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            // A read its budget cut keeps the rest for observe({after}) until the next read.
            bound.pages = (elements.len() < tree.shown.len()).then(|| DesktopPages {
                reason,
                base: id.clone(),
                rows: placed_rows,
                text: tree_text.clone(),
                given: elements
                    .iter()
                    .filter_map(|e| e.get("index").and_then(Value::as_u64).map(|i| i as usize))
                    .collect(),
                ids: HashSet::new(),
                origin,
                dropped,
                screen,
                window_title: string(state.get("window_title"))
                    .or_else(|| string(state.get("title")))
                    .map(str::to_owned),
            });
            // Preserve `last_tree` cleanly (`DF-603`): any unfiltered whole read (including
            // unfiltered query/interactive/depth reads whose driver response already carries the
            // full tree) keeps its raw tree for `observe({within})`, and a `no_change` diff
            // rebinds the existing kept tree to the new observation id instead of discarding it.
            let has_usable_raw = !crate::cua::js::js_trim(&raw.tree).is_empty()
                || can_slice_structured(&whole.elements);
            bound.last_tree = if !is_diff && !filtered && has_usable_raw {
                let mut kept_state = state.clone();
                kept_state.insert("tree_markdown".into(), json!(raw.tree));
                Some(KeptTree {
                    base: id.clone(),
                    reason,
                    state: kept_state,
                    cut: raw.cut || truncated_state,
                })
            } else if is_diff
                && current_status.as_deref() == Some("no_change")
                && let Some(mut previous) = bound.last_tree.take()
                && base_observation_id.as_deref() == Some(previous.base.as_str())
            {
                previous.base = id.clone();
                Some(previous)
            } else {
                None
            };
            if state_has_ax_web_area(&state) {
                bound.has_ax_web_area = true;
            }
            if bound.has_ax_web_area && state_is_occluded(&state) {
                push_warning_unique(&mut reader.warnings, CHROMIUM_BACKGROUND_PAINT_FREEZE_HINT);
            }
            let timing = timing(driver, started_at, reader.driver_ms, parse_ms, render_ms);
            let mut value = observation.as_object().cloned().unwrap_or_default();
            if let Some(snapshot) = snapshot_id {
                value.insert("snapshot".into(), json!(snapshot));
            }
            if !reader.warnings.is_empty() {
                value.insert("warnings".into(), json!(reader.warnings));
            }
            if !other_windows.is_empty() {
                value.insert("otherWindows".into(), Value::Array(other_windows));
            }
            if let Some(replaced) = &window_replaced {
                value.insert("windowReplaced".into(), replaced.to_json());
            }
            let window_title = string(state.get("window_title"))
                .or_else(|| string(state.get("title")))
                .map(str::to_owned);
            return Ok(ObserveOutcome {
                value: with_timing(Value::Object(value), &timing, raw_budget.min(128 * 1024)),
                receipt: read_receipt(reason),
                image: None,
                window_title,
            });
        }
    }
    if kept.is_none() {
        bound.diff_baseline = false;
        bound.full_observation_id = None;
        bound.structural_diff = false;
    }
    let Some(observation_id) = observation_id else {
        return Err(err("downstream_failure", OBSERVE_AND_RETRY));
    };
    let integer = |key: &str| {
        state
            .get(key)
            .and_then(Value::as_f64)
            .filter(|n| n.fract() == 0.0 && *n > 0.0 && *n <= 9_007_199_254_740_991.0)
    };
    let shot_bounds = state
        .get("window_bounds")
        .filter(|b| b.is_object())
        .and_then(bounds_of);
    if let Some(shot_bounds) = shot_bounds {
        bound.window_bounds = Some(shot_bounds);
        // Once shown wrong, the basis stays dropped until the next tree read.
        if bound
            .frames_basis
            .is_some_and(|b| !same_rect(b, shot_bounds))
        {
            bound.frames_basis = None;
        }
    }
    // A capture is built from the reply's picture; a reply without one fails like a capture
    // that could not be built.
    let Some(picture) = reply.images.first().cloned() else {
        return Err(err("downstream_failure", OBSERVE_AND_RETRY));
    };
    let part = ImagePart {
        width: f64::from(picture.width),
        height: f64::from(picture.height),
        mime_type: picture.mime_type.clone(),
        bytes: String::new(),
    };
    let mut next_id = || uuid::Uuid::new_v4().to_string();
    let Some(captured) = build_screenshot_capture(
        ScreenshotInput {
            call_id: call.call_id,
            target_id: &bound.target_id,
            observation_id: &observation_id,
            state: &state,
            image_part: Some(&part),
            width: integer("screenshot_width"),
            height: integer("screenshot_height"),
            window: i64::try_from(bound.pid)
                .ok()
                .map(|pid| (pid, bound.window_id)),
        },
        &mut next_id,
    ) else {
        return Err(err("downstream_failure", OBSERVE_AND_RETRY));
    };
    let mut metadata = captured.metadata;
    let region = &metadata["region"];
    deps.observations.index.put_region(
        &bound.target_id,
        &observation_id,
        metadata["regionId"].as_str().unwrap_or(""),
        super::observations::RegionBounds {
            kind: Some(super::observations::RegionKind::Window),
            x: region["x"].as_f64().unwrap_or(0.0),
            y: region["y"].as_f64().unwrap_or(0.0),
            width: region["width"].as_f64().unwrap_or(0.0),
            height: region["height"].as_f64().unwrap_or(0.0),
            pixel_width: metadata["pixelWidth"].as_f64(),
            pixel_height: metadata["pixelHeight"].as_f64(),
            scale: metadata["scale"].as_f64(),
        },
    );
    bound.screenshots.insert(
        captured.shot_basis.region_id.clone(),
        captured.shot_basis.clone(),
    );
    bound.latest_screenshot = Some(captured.shot_basis);
    bound.points_stale = None;
    let timing = timing(driver, started_at, reader.driver_ms, parse_ms, render_ms);
    let shot_hash = bytes_fingerprint(picture.data_base64.as_bytes());
    let prev_hash = bound.last_screenshot_hash.replace(shot_hash);
    if state_has_ax_web_area(&state) {
        bound.has_ax_web_area = true;
    }
    let had_unconsumed_input = std::mem::take(&mut bound.pending_paint_freeze_check)
        || bound.input_driven_at.take().is_some();
    if bound.has_ax_web_area
        && (state_is_occluded(&state) || (prev_hash == Some(shot_hash) && had_unconsumed_input))
        && let Some(obj) = metadata.as_object_mut()
    {
        obj.insert("hint".into(), json!(CHROMIUM_BACKGROUND_PAINT_FREEZE_HINT));
    }
    let window_title = string(state.get("window_title"))
        .or_else(|| string(state.get("title")))
        .map(str::to_owned);
    Ok(ObserveOutcome {
        value: with_timing(metadata.clone(), &timing, call.return_bytes),
        receipt: read_receipt(None),
        image: Some((picture, metadata)),
        window_title,
    })
}
