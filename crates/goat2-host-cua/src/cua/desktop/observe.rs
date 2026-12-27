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
use super::driver_replies::{WarningSource, driver_error, driver_value, driver_warnings};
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
    bounded_read_detail, build_observed_draft, desktop_query_arg, driver_query, driver_query_role,
    frames_omission, listed_of, observe_scope, place_in_window, query_omission, render_failure,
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
pub mod delta;
pub mod host_diff;
mod read_steps;
#[cfg(all(test, any(windows, target_os = "linux")))]
mod resilience;
use read_steps::*;

use crate::cua::screen_error::{OBSERVE_AND_RETRY, ScreenRunError, fail};

mod run;
mod within;
#[allow(unused_imports, reason = "the parent re-exports what run defines")]
pub use run::*;
#[allow(unused_imports, reason = "the parent re-exports what within defines")]
use within::*;

/// v1 CELL_RESERVE_MS and MIN_CALL_MS (ComputerUseCallCaps.ts).
pub const CELL_RESERVE_MS: i64 = 1_500;
pub const MIN_CALL_MS: i64 = 250;
/// v1 DesktopEvidence.ts SETTLE_MS: the wait after an input nothing else is known about.
pub(crate) const SETTLE_MS: i64 = 60;
/// Quiet shown by the window's own events that stands in for that wait.
const EVENT_QUIET_MS: u64 = 80;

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
    /// #5973. Whether the OS itself proves the window closed (on Windows its handle no longer
    /// names a window). None where the host cannot tell: a failed read then keeps the driver's
    /// own answer.
    fn window_gone(&self, _window_id: u64) -> Option<bool> {
        None
    }
    /// Whether a helper that watches accessibility notifications answers these reads.
    async fn reports_ax_revision(&self) -> bool {
        false
    }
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
    /// Whether a delta read may be answered without reading the window. False after a person used
    /// it: only a real read shows what they did.
    pub notifications_ok: bool,
    /// How many inputs by a person this host had seen when the call began.
    pub person_inputs: u64,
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
    bound.tree_read_at = None;
    bound.pages = None;
    bound.elements_by_token = None;
    bound.rows = None;
    bound.full_rows = None;
    bound.last_tree = None;
    bound.ax_revision = None;
    bound.delta_base = None;
}

/// Forget every read the bound window keeps (observation, pages, kept tree, element tokens),
/// for a read the host refused: nothing it produced may be paged, searched or acted on later.
pub fn forget_reads(bound: &mut BoundWindow, observations: &mut ScreenObservations) {
    retire(bound, observations);
    bound.shown_tree = None;
    bound.within_pages = None;
}

/// A settle after the last input watched the window's events for observed_quiet_ms without a
/// change, so the next read need not wait for the input to land.
pub fn note_event_quiet(bound: &mut BoundWindow, observed_quiet_ms: u64) {
    if observed_quiet_ms >= EVENT_QUIET_MS {
        bound.needs_settle_before_capture = false;
        bound.input_driven_at = None;
    }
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
        bound.forget_last_screenshot();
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
    /// The revision to offer with since, or delta::NO_REVISION. None when nobody would answer.
    ax_revision: Option<String>,
    extras: DesktopReadExtras,
    legacy_capture: bool,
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
        filter_role: Option<&str>,
        window_id: u64,
        allow_diff: bool,
    ) -> Result<EnvelopeReply, ObserveError> {
        let sent_at = self.driver.now_ms();
        let since = (allow_diff
            && !self.retired
            && window_id == bound.window_id
            && limit == READ_BOUNDS[0]
            && filter.is_none()
            && filter_role.is_none()
            && self.extras.query_role.is_none())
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
        if let Some(role) = filter_role.map(str::trim).filter(|r| !r.is_empty())
            && effective_extras.query_role.is_none()
        {
            effective_extras.query_role = Some(role.to_owned());
        }
        if !allow_diff
            || self.retired
            || window_id != bound.window_id
            || bound.snapshot_id.is_none()
        {
            effective_extras.diff_from_snapshot_id = None;
        }
        apply_desktop_read_extras(&mut args, &effective_extras);
        if let Some(revision) = self.ax_revision.as_deref()
            && limit == READ_BOUNDS[0]
            && filter.is_none()
            && effective_extras.query_role.is_none()
            && let Some(map) = args.as_object_mut()
        {
            let offered = if since.is_some() {
                revision
            } else {
                delta::NO_REVISION
            };
            map.insert(delta::AX_REVISION_PARAM.into(), json!(offered));
        }
        if self.legacy_capture {
            super::bound::strip_screenshot_options(&mut args);
        }
        let mut reply = self
            .driver
            .read(bound, args.clone(), self.call.deadline_ms)
            .await?;
        // #5972. Never retry a transport failure, a different refusal, or a possibly
        // delivered action. The downgrade lasts for this observe call only.
        if cfg!(any(windows, target_os = "linux"))
            && self.call.capture
            && !self.legacy_capture
            && matches!(
                super::driver_replies::driver_refusal_code(&reply.envelope),
                Some("invalid_argument" | "invalid_arguments")
            )
            && let Some(error) =
                driver_error(&reply.envelope, Some("get_window_state"), Some(&args))
            && matches!(error.code, "invalid_argument" | "driver_refused")
            && !error.effect_started
            && !error.safety.is_some_and(|s| s.possible_commit)
            && !crate::cua::driver_outcome::driver_reply_evidence(
                Some("get_window_state"),
                &reply.envelope,
                Some(&args),
            )
            .effect_started
            && self.driver.now_ms() < self.call.deadline_ms
            && super::bound::strip_screenshot_options(&mut args)
        {
            self.legacy_capture = true;
            reply = self
                .driver
                .read(bound, args.clone(), self.call.deadline_ms)
                .await?;
        }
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

/// #5973. The driver may echo the target IDs even when a tree read failed.
/// Keep typed causes (including ones lifted out of a background refusal) intact.
fn tree_refusal(envelope: &Value, window_id: u64) -> Option<ScreenRunError> {
    use crate::cua::refusal_routing::RecoveryAction;

    let code = super::driver_replies::driver_refusal_code(envelope)?;
    let mut error = driver_error(
        envelope,
        Some("get_window_state"),
        Some(&json!({"window_id":window_id})),
    )?;
    if error.effect_started || !matches!(error.code, "unsupported" | "driver_refused") {
        return Some(error);
    }
    let (detail, recovery) = match code {
        "background_unavailable"
            if matches!(
                error.detail.as_deref(),
                None | Some("background_unavailable")
            ) =>
        {
            (
                "background_tree_unavailable",
                RecoveryAction::UseDifferentTool,
            )
        }
        "unsupported" if cfg!(windows) => (
            "accessibility_tree_unsupported",
            RecoveryAction::UseDifferentTool,
        ),
        "bounded_resource_outside_manifest" if cfg!(windows) => {
            ("outside_manifest", RecoveryAction::AskUser)
        }
        _ => return Some(error),
    };
    error.code = "unsupported";
    error.detail = Some(detail.into());
    error.recovery_action = Some(recovery);
    Some(error)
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
    let checked = check_window_reply_state(
        raw,
        bound.pid,
        expected_window_id,
        reader.call.capture,
        query,
    );
    // A mismatched target or a locked window takes precedence over driver guidance.
    if !reader.call.capture
        && checked
            .as_ref()
            .err()
            .is_none_or(|e| e.error.code == "downstream_failure")
        && let Some(error) = tree_refusal(&reply.envelope, expected_window_id)
    {
        reader.retired = true;
        retire(bound, observations);
        if let Some(gone) = closed_window(reader, reply, bound, expected_window_id, &error) {
            return Err(gone);
        }
        return Err(Box::new(error).into());
    }
    match checked {
        Ok(()) => {
            // A failed capture can echo the bound IDs and still describe a closed window.
            if reader.call.capture
                && let Some(error) = driver_error(
                    &reply.envelope,
                    Some("get_window_state"),
                    Some(&json!({"window_id":expected_window_id})),
                )
                && let Some(gone) = closed_window(reader, reply, bound, expected_window_id, &error)
            {
                reader.retired = true;
                retire(bound, observations);
                return Err(gone);
            }
            Ok(raw.cloned().unwrap_or_default())
        }
        Err(checked) => {
            reader.retired = true;
            retire(bound, observations);
            // #5789. Preserve the driver's refusal when no window was returned.
            let error = match driver_error(
                &reply.envelope,
                Some("get_window_state"),
                Some(&json!({"window_id":expected_window_id})),
            ) {
                Some(driver) if checked.error.code == "downstream_failure" => driver,
                _ => checked.error,
            };
            if let Some(gone) = closed_window(reader, reply, bound, expected_window_id, &error) {
                return Err(gone);
            }
            Err(ObserveError {
                error: Box::new(error),
                evict_target: checked.evict_target,
            })
        }
    }
}

/// #5973. A failed read of a window the OS proves closed. The pinned Windows driver answers it
/// with a manifest denial (the window's process exited) or an untyped tool failure (the window
/// closed while its process stayed), which would send the agent to admission or to another
/// control. The closed window is the cause: say so and drop the binding. A lock, a person's stop
/// or an input that may have started keeps its own answer.
fn closed_window(
    reader: &Reader<'_>,
    reply: &EnvelopeReply,
    bound: &BoundWindow,
    window_id: u64,
    error: &ScreenRunError,
) -> Option<ObserveError> {
    let args = json!({"window_id": window_id});
    let tool = Some("get_window_state");
    if window_id != bound.window_id
        || error.effect_started
        || error.safety.as_ref().is_some_and(|s| s.possible_commit)
        || crate::cua::driver_outcome::driver_reply_evidence(tool, &reply.envelope, Some(&args))
            .effect_started
        || crate::cua::driver_outcome::driver_outcome_safety(tool, &reply.envelope, Some(&args))
            .possible_commit
        || !matches!(
            error.code,
            "unsupported" | "driver_refused" | "downstream_failure" | "target_missing"
        )
        || reader.driver.window_gone(window_id) != Some(true)
    {
        return None;
    }
    Some(ObserveError {
        error: Box::new(ghost_window_gone_error(bound, &[])),
        evict_target: true,
    })
}

/// Hint surfaced when a Chromium/Electron `AXWebArea` window appears occluded or produces an
/// identical screenshot after input due to background compositor paint throttling (`thr_2f1197e5`).
pub const CHROMIUM_BACKGROUND_PAINT_FREEZE_HINT: &str = "Chromium/Electron AXWebArea may pause background repainting while occluded; screenshots can look frozen until the window is uncovered or brought to front with app.bringToFront() (after foreground approval). Verify state with app.observe().";

fn tree_not_ready(state: &Map<String, Value>) -> bool {
    if state.get("degraded") != Some(&Value::Bool(true))
        || !state
            .get("elements")
            .and_then(Value::as_array)
            .is_some_and(Vec::is_empty)
    {
        return false;
    }
    let Some(reason) = string(state.get("degraded_reason")) else {
        return false;
    };
    let reason = reason.to_ascii_lowercase();
    reason.starts_with("ax_tree_empty")
        || ((reason.contains("chromium") || reason.contains("electron"))
            && (reason.contains("warmup")
                || reason.contains("warm-up")
                || reason.contains("not_ready")
                || reason.contains("not ready")))
}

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

fn push_warning_unique(warnings: &mut Vec<String>, warning: &str) {
    if !warnings.iter().any(|w| w == warning) && warnings.len() < 4 {
        warnings.push(warning.to_owned());
    }
}
