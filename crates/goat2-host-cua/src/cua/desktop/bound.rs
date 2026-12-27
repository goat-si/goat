//! The per-target state of v1 DesktopTargetHost.ts BoundWindow @ 916b5ccc1b2 that the read path
//! keeps, and the pure helpers of v1 DesktopObserveLatency.ts: the driver read's arguments, a
//! read's timing, the driver's diff rows as the model reads them, whether a diff moved numbers,
//! pairing titles a diff keeps, the screenshot that keeps a tree's observation, and the read
//! receipt. The read itself (runDesktopObserve) is cua::desktop::observe.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value, json};

use super::frames::{ElementFrames, Rect};
use super::guards::GuardElement;
use super::observe_read::{DesktopPages, DesktopReadReason, DesktopRow};
use super::target_points::{PointsStale, ScreenshotBasis};
use super::tree_text::number;
use super::windows::WindowEntry;
use crate::cua::action_outcome::{
    ActionOutcomeInput, ActionOutcomeSafety, EffectKind, OutcomeStatus, classify_action_outcome,
};

/// v1 DesktopKeptTree: the latest whole read's raw tree, for observe({within}).
#[derive(Debug, Clone, PartialEq)]
pub struct KeptTree {
    pub base: String,
    pub state: Map<String, Value>,
    pub cut: bool,
    pub reason: Option<DesktopReadReason>,
}

/// v1 BoundWindow, the fields the read path uses. The input path's fields (sheet triggers, table
/// cell clicks, browser surface, cell window lists) come with the input slice.
#[derive(Debug, Clone)]
pub struct BoundWindow {
    /// The cell's targetRef as the host accepted it (ctx.target_ref); a followed sheet raises its
    /// generation.
    pub target_ref: Value,
    pub target_id: String,
    pub pid: u64,
    pub window_id: u64,
    /// True when the caller explicitly named `window_id`/`windowId` (or a window mention) at bind
    /// time; read-only ghost-window replacement rebind (`CUA-N1`) only runs when false.
    pub explicit_window_id: bool,
    pub app_id: String,
    pub bundle_id: Option<String>,
    /// Set from the person's strict-guards setting before each input; None means relaxed (default).
    pub strict_input_guards: Option<bool>,
    /// The computer use control the window was bound under (v1 controlId).
    pub control_id: String,
    pub epoch: u64,
    /// The driver instance the window was bound under; a driver restart retires its reads.
    pub connection_generation: u64,
    pub observation_id: Option<String>,
    pub pages: Option<DesktopPages>,
    pub rows: Option<Vec<DesktopRow>>,
    pub full_rows: Option<Vec<DesktopRow>>,
    /// The last whole tree returned to the cell, which a later diff read is compared with.
    pub shown_tree: Option<super::observe::host_diff::ShownTree>,
    pub last_tree: Option<KeptTree>,
    /// The rows of the last whole read, which a delta read is compared with.
    pub delta_base: Option<super::observe::delta::DeltaBase>,
    /// The helper's notification count at the last whole read, while nothing has retired it.
    pub ax_revision: Option<String>,
    /// ObserveCall::person_inputs at the last tree read.
    pub read_person_inputs: Option<u64>,
    pub within_pages: Option<(String, HashSet<String>)>,
    pub bound_windows: Option<Vec<WindowEntry>>,
    pub bound_in_cell_id: Option<String>,
    pub snapshot_id: Option<String>,
    pub browser_surface: super::browser_surface::Reads,
    pub diff_baseline: bool,
    pub full_observation_id: Option<String>,
    pub structural_diff: bool,
    pub last_read_cut: bool,
    /// Whether the kept rows are from an earlier read and only their tokens are current. Their texts and
    /// places then prove nothing about which control a token means.
    pub rows_carried: bool,
    pub points_stale: Option<PointsStale>,
    /// When the last read of the whole window began. None after a read of a part of it.
    pub tree_read_at: Option<std::time::Instant>,
    /// How many inputs any app had got when this window's tree was read, and each of its pictures
    /// taken (`engine/foreign_input.rs`).
    pub tree_seen_at: Option<u64>,
    pub pictures_seen_at: HashMap<String, u64>,
    pub needs_settle_before_capture: bool,
    pub input_driven_at: Option<i64>,
    /// Wall-clock timestamp (ms) of the last completed input on this window, preserved across
    /// `settle_capture_if_needed` solely for the bounded `GHOST_FADE_RECENT_INPUT_WINDOW_MS`
    /// (`v2.1 D11`) fade-poll check without keeping `input_driven_at` set indefinitely.
    pub last_input_at: Option<i64>,
    /// True after a completed input until the next screenshot checks for Chromium background
    /// paint-freeze, so `settle_capture_if_needed` clearing `input_driven_at` does not hide a
    /// frozen post-input screenshot and a later screenshot without fresh input does not repeat it.
    pub pending_paint_freeze_check: bool,
    pub frames: Option<ElementFrames>,
    /// An input went to this process since frames were read, so anything may sit elsewhere now.
    pub frames_outdated: bool,
    pub elements_by_token: Option<HashMap<String, GuardElement>>,
    /// The last read did not list the window: the driver filtered it, or it was a picture without a
    /// tree. elements_by_token then says nothing about what else is there.
    pub read_partial: bool,
    /// Set when the previous input on this window clicked a table cell (v1: number | string).
    pub last_clicked_table_cell: Option<Value>,
    pub sheet_trigger: Option<super::windows::SharedSheetTrigger>,
    pub sheet_origin_window_id: Option<u64>,
    pub frames_basis: Option<Rect>,
    pub screenshots: HashMap<String, ScreenshotBasis>,
    pub latest_screenshot: Option<ScreenshotBasis>,
    /// The last picture was a cached zoom: a point must name another one.
    pub latest_not_clickable: bool,
    pub window_bounds: Option<Rect>,
    /// True once a tree read on this window observed an `AXWebArea` (Chromium/Electron), used to
    /// surface background paint-freeze hints when screenshots stay identical while occluded.
    pub has_ax_web_area: bool,
    /// The last picture of this window handed to the cell: the fingerprint of its redacted bytes
    /// and its imageRef. Made only after the privacy verdict and redaction, kept in memory only,
    /// never logged, and forgotten on a refusal and when the run ends ([Self::forget_last_screenshot]).
    pub last_screenshot_hash: Option<(u64, String)>,
    /// How that picture was cut and sized. None when its pixels could not be read, and then
    /// skipUnchanged never matches it.
    pub last_screenshot_plan: Option<super::shot_delivery::ShotPlan>,
    /// The run that took that picture, whose end forgets it, and when.
    pub last_screenshot_by: Option<(String, std::time::Instant)>,
    /// Cached live macOS AX menubar shortcuts queried for this bound app, used synchronously by
    /// `prepare_desktop_input` alongside the static destructive shortcut floor.
    pub menubar_shortcuts: Option<super::menubar_shortcuts::MenubarShortcutCache>,
}

impl BoundWindow {
    pub fn new(target_ref: Value, pid: u64, window_id: u64, app_id: String) -> Self {
        let target_id = target_ref
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let epoch = target_ref
            .get("generation")
            .and_then(Value::as_u64)
            .unwrap_or(1);
        Self {
            target_ref,
            target_id,
            pid,
            window_id,
            explicit_window_id: false,
            app_id,
            bundle_id: None,
            strict_input_guards: None,
            control_id: String::new(),
            epoch,
            connection_generation: 0,
            observation_id: None,
            pages: None,
            rows: None,
            full_rows: None,
            shown_tree: None,
            last_tree: None,
            delta_base: None,
            ax_revision: None,
            read_person_inputs: None,
            within_pages: None,
            bound_windows: None,
            bound_in_cell_id: None,
            snapshot_id: None,
            browser_surface: Default::default(),
            diff_baseline: false,
            full_observation_id: None,
            structural_diff: false,
            last_read_cut: false,
            rows_carried: false,
            points_stale: None,
            tree_read_at: None,
            tree_seen_at: None,
            pictures_seen_at: HashMap::new(),
            needs_settle_before_capture: false,
            input_driven_at: None,
            last_input_at: None,
            pending_paint_freeze_check: false,
            frames: None,
            frames_outdated: false,
            read_partial: false,
            elements_by_token: None,
            last_clicked_table_cell: None,
            sheet_trigger: None,
            sheet_origin_window_id: None,
            frames_basis: None,
            screenshots: HashMap::new(),
            latest_screenshot: None,
            latest_not_clickable: false,
            window_bounds: None,
            has_ax_web_area: false,
            last_screenshot_hash: None,
            last_screenshot_plan: None,
            last_screenshot_by: None,
            menubar_shortcuts: None,
        }
    }

    /// True when bound to a real window (`window_id > 0`); false for a macOS windowless app handle
    /// (`window_id == 0`, C2).
    pub fn has_window(&self) -> bool {
        self.window_id > 0
    }

    /// True for a macOS windowless app handle (`window_id == 0`, C2).
    pub fn is_windowless(&self) -> bool {
        self.window_id == 0
    }

    /// Forgets the last delivered picture, so no later screenshot is compared with it.
    pub fn forget_last_screenshot(&mut self) {
        self.last_screenshot_hash = None;
        self.last_screenshot_plan = None;
        self.last_screenshot_by = None;
    }

    /// Updates this bound window's `strict_input_guards` policy (`Some(true)` = strict, else relaxed).
    pub fn set_strict_input_guards(&mut self, strict: Option<bool>) {
        self.strict_input_guards = strict;
    }

    /// Whether strict input guards (paste, chat send, table-cell edit) are active on this window.
    pub fn strict_input_guards_enabled(&self) -> bool {
        self.strict_input_guards == Some(true)
    }

    /// Keeps what was read of the window usable after the driver gave its elements new tokens.
    pub fn carry_tokens(&mut self, carried: &HashMap<String, String>) {
        self.rows_carried = true;
        for row in [&mut self.rows, &mut self.full_rows]
            .into_iter()
            .flatten()
            .flatten()
        {
            if let Some(now) = carried.get(&row.driver_token) {
                row.driver_token.clone_from(now);
            }
        }
        let renamed = |token: String| carried.get(&token).cloned().unwrap_or(token);
        self.elements_by_token = self.elements_by_token.take().map(|all| {
            all.into_iter()
                .map(|(token, e)| (renamed(token), e))
                .collect()
        });
        self.frames = self.frames.take().map(|all| {
            let mut moved = ElementFrames::default();
            for (token, placed) in all.iter() {
                moved.insert(renamed(token.to_owned()), *placed);
            }
            moved
        });
    }

    /// Applies the host's strict-input-guards setting before planning an input (`DF-411`).
    pub fn apply_input_guard_policy(&mut self, strict: Option<bool>) {
        self.strict_input_guards = strict;
    }
}

/// Minimum pinned driver version supporting `press_key` `duration_ms` (`holdMs`) and `type_text`
/// `replace` forwarding (`DF-307`).
pub const INPUT_OPTIONS_MIN_DRIVER_VERSION: &str = "0.73.1-goat.1";

/// Returns the `DriverVersions` descriptor enabling `holdMs` -> `duration_ms` forwarding on
/// `0.73.1-goat.1+` drivers (`DF-307`).
pub fn driver_versions_for_input(driver_version: &str) -> super::input_plan::DriverVersions<'_> {
    super::input_plan::DriverVersions {
        version: driver_version,
        minimum_version: Some(INPUT_OPTIONS_MIN_DRIVER_VERSION),
    }
}

/// Validated `holdMs` / `replace` forwarding options extracted before `prepare_desktop_input`
/// (`DF-307`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InputForwardingOptions {
    pub duration_ms: Option<u64>,
    pub replace: Option<bool>,
}

/// Normalizes and validates `holdMs`/`hold_ms` on `press_key` and `replace` on `type_text` before
/// `prepare_desktop_input` runs, returning the sanitized args copy plus options to attach to the
/// forwarded driver payload (`DF-307`).
pub fn normalize_input_forwarding(
    method: &str,
    args: &Map<String, Value>,
) -> Result<
    (Map<String, Value>, InputForwardingOptions),
    Box<crate::cua::screen_error::ScreenRunError>,
> {
    use crate::cua::screen_error::fail;
    let mut normalized = args.clone();
    let mut opts = InputForwardingOptions::default();

    if method == "press_key" {
        let raw_hold = normalized
            .get("holdMs")
            .or_else(|| normalized.get("hold_ms"))
            .cloned();
        if let Some(hold) = raw_hold
            && !hold.is_null()
        {
            let valid = hold
                .as_f64()
                .filter(|h| h.fract() == 0.0 && (0.0..=30_000.0).contains(h))
                .map(|h| h as u64);
            let Some(ms) = valid else {
                return Err(Box::new(fail(
                    "invalid_argument",
                    "holdMs must be an integer from 0 to 30000.",
                )));
            };
            normalized.remove("hold_ms");
            normalized.insert("holdMs".into(), json!(ms));
            opts.duration_ms = Some(ms);
        }
    }

    if method == "type_text"
        && let Some(raw_replace) = normalized.get("replace").cloned()
        && !raw_replace.is_null()
    {
        let Some(replace) = raw_replace.as_bool() else {
            return Err(Box::new(fail(
                "invalid_argument",
                "replace must be a boolean.",
            )));
        };
        // Remove before `prepare_desktop_input` so the driver-supported `replace` option is
        // forwarded cleanly via `apply_input_forwarding` without breaking legacy guard unit tests.
        normalized.remove("replace");
        if replace {
            opts.replace = Some(true);
        }
    }

    Ok((normalized, opts))
}

/// Applies validated `holdMs` (`duration_ms`) and `replace` options onto the forwarded driver
/// payload (`DF-307`).
pub fn apply_input_forwarding(
    method: &str,
    opts: &InputForwardingOptions,
    forwarded: &mut Map<String, Value>,
) {
    if method == "press_key"
        && let Some(ms) = opts.duration_ms
    {
        forwarded.remove("holdMs");
        forwarded.remove("hold_ms");
        forwarded.insert("duration_ms".into(), json!(ms));
    }
    if method == "type_text" && opts.replace == Some(true) {
        forwarded.insert("replace".into(), json!(true));
    }
}

/// v1 ObserveTiming: ms is the host's elapsed time; bridgeMs is what it spent outside the steps.
pub fn build_observe_timing(
    started_at: i64,
    ended_at: i64,
    driver_ms: i64,
    parse_ms: i64,
    render_ms: i64,
) -> Value {
    let ms = (ended_at - started_at).max(0);
    let (driver_ms, parse_ms, render_ms) = (driver_ms.max(0), parse_ms.max(0), render_ms.max(0));
    json!({
        "ms": ms,
        "phases": {
            "driverMs": driver_ms,
            "parseMs": parse_ms,
            "renderMs": render_ms,
            "bridgeMs": (ms - driver_ms - parse_ms - render_ms).max(0),
        },
    })
}

fn json_len(value: &Value) -> usize {
    serde_json::to_vec(value).map_or(usize::MAX, |b| b.len())
}

/// The value with its timing when that still fits the given bytes; otherwise unchanged (v1
/// withObserveTiming with min(rawBudget, 128 KiB), withScreenshotTiming with returnBytes).
pub fn with_timing(value: Value, timing: &Value, budget: usize) -> Value {
    let Value::Object(map) = &value else {
        return value;
    };
    let mut timed = map.clone();
    timed.insert("ms".into(), timing["ms"].clone());
    timed.insert("phases".into(), timing["phases"].clone());
    let timed = Value::Object(timed);
    if json_len(&timed) <= budget {
        timed
    } else {
        value
    }
}

/// Opt-in read parameters supported by `get_window_state`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DesktopReadExtras {
    pub diff_from_snapshot_id: Option<String>,
    pub compact_tree: bool,
    pub settle_before_read_ms: Option<u64>,
    pub query_role: Option<String>,
    pub include_ocr: Option<bool>,
}

/// Applies validated opt-in read parameters onto a `get_window_state` payload.
pub fn apply_desktop_read_extras(args: &mut Value, extras: &DesktopReadExtras) {
    let Some(map) = args.as_object_mut() else {
        return;
    };
    if let Some(base) = extras
        .diff_from_snapshot_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        map.insert("diff_from_snapshot_id".into(), json!(base));
    }
    if extras.compact_tree {
        map.insert("compact_tree".into(), json!(true));
    }
    if let Some(ms) = extras.settle_before_read_ms {
        map.insert("settle_before_read_ms".into(), json!(ms));
    }
    if let Some(role) = extras
        .query_role
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        map.insert("query_role".into(), json!(role));
    }
    if let Some(include_ocr) = extras.include_ocr {
        map.insert("include_ocr".into(), json!(include_ocr));
    }
}

/// Strip only encoding options unknown to older drivers. Keep the target, read limits,
/// session and diff settings identical to the admitted request.
pub(super) fn strip_screenshot_options(args: &mut Value) -> bool {
    let Some(map) = args.as_object_mut() else {
        return false;
    };
    let mut removed = false;
    for key in ["screenshot_format", "screenshot_fit", "screenshot_quality"] {
        removed |= map.remove(key).is_some();
    }
    removed
}

/// v1 buildDesktopReadArgs.
#[allow(clippy::too_many_arguments)]
pub fn build_desktop_read_args(
    pid: u64,
    window_id: u64,
    capture: bool,
    jpeg: bool,
    model_fit: bool,
    limit: usize,
    filter: Option<&str>,
    since: Option<&str>,
) -> Value {
    let mut args = Map::new();
    args.insert("pid".into(), json!(pid));
    args.insert("window_id".into(), json!(window_id));
    args.insert("include_accessibility_tree".into(), json!(!capture));
    args.insert("include_screenshot".into(), json!(capture));
    if capture && jpeg && !model_fit {
        args.insert("screenshot_format".into(), json!("jpeg"));
    }
    if capture && model_fit {
        args.insert("screenshot_fit".into(), json!("model"));
    }
    args.insert("max_elements".into(), json!(limit));
    if !capture {
        args.insert("tree_format".into(), json!("both"));
    }
    if let Some(filter) = filter {
        args.insert("query".into(), json!(filter));
    }
    if let Some(since) = since {
        args.insert("since".into(), json!(since));
    }
    Value::Object(args)
}

/// The tree's observation a screenshot keeps: one that kept the tree's driver snapshot keeps its
/// tokens, so the tree's refs stay and the screenshot only adds its region.
pub fn kept_screenshot_observation_id(
    capture: bool,
    bound: &BoundWindow,
    state: &Map<String, Value>,
) -> Option<String> {
    let snapshot = bound.snapshot_id.as_deref()?;
    let same = state.get("snapshot_id").and_then(Value::as_str) == Some(snapshot);
    let invalidated = state
        .get("invalidated_snapshot_ids")
        .and_then(Value::as_array)
        .is_some_and(|ids| ids.iter().any(|id| id.as_str() == Some(snapshot)));
    (capture && same && !invalidated)
        .then(|| bound.observation_id.clone())
        .flatten()
}

/// The read's elements whose index the shown numbers name.
pub fn kept_elements(state: &Map<String, Value>, numbers: &[usize]) -> Vec<Value> {
    state
        .get("elements")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
        .iter()
        .filter(|entry| {
            entry
                .get("element_index")
                .and_then(Value::as_f64)
                .filter(|n| n.fract() == 0.0 && *n >= 0.0)
                .is_some_and(|n| numbers.contains(&(n as usize)))
        })
        .cloned()
        .collect()
}

/// A read's receipt: confirmed, or unverifiable with why the read was partial.
#[derive(Debug, Clone, PartialEq)]
pub struct ReadReceipt {
    pub confirmed: bool,
    pub safety: ActionOutcomeSafety,
    pub evidence: Vec<String>,
}

pub fn read_receipt(reason: Option<DesktopReadReason>) -> ReadReceipt {
    let status = if reason.is_some() {
        OutcomeStatus::Partial
    } else {
        OutcomeStatus::Completed
    };
    ReadReceipt {
        confirmed: reason.is_none(),
        // v1 screenActionSafety(call, ..., true) for a read method.
        safety: classify_action_outcome(
            ActionOutcomeInput::new(EffectKind::Read, status).dispatched(true),
        ),
        evidence: vec![match reason {
            None => "read:completed".to_owned(),
            Some(reason) => format!(
                "read:{}",
                match reason {
                    DesktopReadReason::Cut => "cut",
                    DesktopReadReason::Filtered => "filtered",
                    DesktopReadReason::IncompleteSearch => "incomplete_search",
                    DesktopReadReason::Degraded => "degraded",
                }
            ),
        }],
    }
}

#[allow(
    clippy::expect_used,
    reason = "literal pattern; literal_pattern_tests forces it to compile"
)]
static DIFF_HEADER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^since \S+: [0-9]+ added").expect("valid regex"));

fn line_starts(text: &str) -> impl Iterator<Item = usize> + '_ {
    std::iter::once(0).chain(
        text.char_indices()
            .filter(|(_, c)| matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}'))
            .map(|(at, c)| at + c.len_utf8()),
    )
}

/// /^~ \[(\d+)\]/gm: tried at each JavaScript line start.
fn changed_indexes(diff: &str) -> Vec<usize> {
    line_starts(diff)
        .filter_map(|at| {
            let rest = diff[at..].strip_prefix("~ [")?;
            let end = rest.find(|c: char| !c.is_ascii_digit())?;
            (end > 0 && rest[end..].starts_with(']')).then(|| number(&rest[..end]))
        })
        .collect()
}

/// /^(?:[+-] |reindexed:)/m.
fn has_structural_line(diff: &str) -> bool {
    line_starts(diff).any(|at| {
        let rest = &diff[at..];
        rest.starts_with("+ ") || rest.starts_with("- ") || rest.starts_with("reindexed:")
    })
}

/// The driver's diff rows as the model reads them: its header and hints name tokens it never sees.
pub fn model_diff_rows(diff_text: &str) -> String {
    let mut lines: Vec<&str> = diff_text.split('\n').collect();
    if lines.first().is_some_and(|l| DIFF_HEADER.is_match(l)) {
        lines.remove(0);
    }
    if lines
        .last()
        .is_some_and(|l| l.starts_with("Rows and indices are as before; use snapshot_id"))
    {
        lines.pop();
    }
    lines.join("\n")
}

fn identity(row: &DesktopRow) -> Option<String> {
    if let Some(id) = row.id.as_deref().filter(|i| !i.is_empty()) {
        return Some(json!([row.role, "id", id]).to_string());
    }
    row.pairing_title
        .as_deref()
        .filter(|t| !t.is_empty())
        .map(|title| json!([row.role, "title", title]).to_string())
}

/// Whether a diff moved numbers: rows added, removed or reindexed, or a changed row the earlier
/// read cannot name the same way.
pub fn structural_diff(
    diff: &str,
    previous: Option<&[DesktopRow]>,
    current: &[DesktopRow],
) -> bool {
    if has_structural_line(diff) {
        return true;
    }
    for index in changed_indexes(diff) {
        let at_index: Vec<&DesktopRow> =
            current.iter().filter(|r| r.index == Some(index)).collect();
        let key = if at_index.len() == 1 {
            identity(at_index[0])
        } else {
            None
        };
        let (Some(key), Some(previous)) = (key, previous) else {
            return true;
        };
        let old: Vec<&DesktopRow> = previous
            .iter()
            .filter(|r| identity(r).as_deref() == Some(key.as_str()))
            .collect();
        if old.len() != 1 || old[0].index != Some(index) {
            return true;
        }
        if current
            .iter()
            .filter(|r| identity(r).as_deref() == Some(key.as_str()))
            .count()
            != 1
        {
            return true;
        }
        let selected = at_index[0];
        if selected.id.as_deref().is_none_or(str::is_empty)
            && [previous, current].iter().any(|rows| {
                rows.iter()
                    .filter(|r| {
                        r.id.as_deref().is_none_or(str::is_empty)
                            && r.role == selected.role
                            && r.name == selected.name
                    })
                    .count()
                    != 1
            })
        {
            return true;
        }
    }
    false
}

/// Pairing titles an unchanged row kept across a diff that did not move numbers.
pub fn retain_pairing_titles(
    previous: &[DesktopRow],
    current: &[DesktopRow],
    diff: &str,
) -> Vec<DesktopRow> {
    let changed: HashSet<usize> = changed_indexes(diff).into_iter().collect();
    let by_index = |rows: &[DesktopRow]| {
        let mut result: HashMap<usize, Option<usize>> = HashMap::new();
        for (at, row) in rows.iter().enumerate() {
            if let Some(index) = row.index {
                result
                    .entry(index)
                    .and_modify(|slot| *slot = None)
                    .or_insert(Some(at));
            }
        }
        result
    };
    let old = by_index(previous);
    let next = by_index(current);
    current
        .iter()
        .enumerate()
        .map(|(at, row)| {
            let Some(index) = row.index else {
                return row.clone();
            };
            if row.pairing_title.as_deref().is_some_and(|t| !t.is_empty())
                || changed.contains(&index)
                || next.get(&index).copied().flatten() != Some(at)
            {
                return row.clone();
            }
            let before = old.get(&index).copied().flatten().map(|i| &previous[i]);
            match before {
                Some(before)
                    if before
                        .pairing_title
                        .as_deref()
                        .is_some_and(|t| !t.is_empty())
                        && before.role == row.role
                        && before.name == row.name
                        && before.text == row.text
                        && before.id == row.id =>
                {
                    DesktopRow {
                        pairing_title: before.pairing_title.clone(),
                        ..row.clone()
                    }
                }
                _ => row.clone(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cua::desktop::input_plan::prepare_desktop_input;

    #[test]
    fn strict_input_guards_policy_toggles_paste_and_chat_guards() {
        let mut bound = BoundWindow::new(
            json!({"id": "t1", "generation": 1}),
            42,
            7,
            "com.apple.TextEdit".into(),
        );
        assert!(!bound.strict_input_guards_enabled(), "relaxed by default");
        // Opted in (`Some(true)`): strict refuses the paste shortcut.
        bound.apply_input_guard_policy(Some(true));
        let paste = json!({"key": "v", "modifiers": ["cmd"]});
        let err = prepare_desktop_input(
            "press_key",
            paste.as_object().unwrap(),
            &mut bound,
            &|_, _| None,
            None,
            driver_versions_for_input(crate::cua::pin::DRIVER_VERSION),
        )
        .unwrap_err();
        assert_eq!(err.code, "permission_denied");

        // Relaxed (`Some(false)`) allows the shortcut cleanly.
        bound.apply_input_guard_policy(Some(false));
        assert!(!bound.strict_input_guards_enabled());
        let ok = prepare_desktop_input(
            "press_key",
            paste.as_object().unwrap(),
            &mut bound,
            &|_, _| None,
            None,
            driver_versions_for_input(crate::cua::pin::DRIVER_VERSION),
        )
        .expect("relaxed strict_input_guards allows shortcut");
        assert_eq!(ok.forwarded["key"], "v");
    }

    #[test]
    fn hold_ms_and_replace_forward_cleanly_with_validation() {
        let mut bound = BoundWindow::new(
            json!({"id": "t1", "generation": 1}),
            42,
            7,
            "com.apple.TextEdit".into(),
        );

        // press_key holdMs / hold_ms -> duration_ms
        let press_args = json!({"key": "space", "hold_ms": 250});
        let (norm, opts) =
            normalize_input_forwarding("press_key", press_args.as_object().unwrap()).unwrap();
        assert_eq!(opts.duration_ms, Some(250));
        let mut prepared = prepare_desktop_input(
            "press_key",
            &norm,
            &mut bound,
            &|_, _| None,
            None,
            driver_versions_for_input(crate::cua::pin::DRIVER_VERSION),
        )
        .expect("pinned driver forwards holdMs");
        apply_input_forwarding("press_key", &opts, &mut prepared.forwarded);
        assert_eq!(prepared.forwarded["duration_ms"], 250);
        assert!(!prepared.forwarded.contains_key("holdMs"));
        assert!(!prepared.forwarded.contains_key("hold_ms"));

        // Out-of-range holdMs is rejected.
        let bad_hold = json!({"key": "a", "holdMs": 30_001});
        let err =
            normalize_input_forwarding("press_key", bad_hold.as_object().unwrap()).unwrap_err();
        assert_eq!(err.code, "invalid_argument");

        // type_text replace: true forwards cleanly.
        let type_args = json!({"text": "updated", "replace": true});
        let (norm, opts) =
            normalize_input_forwarding("type_text", type_args.as_object().unwrap()).unwrap();
        assert_eq!(opts.replace, Some(true));
        let mut prepared = prepare_desktop_input(
            "type_text",
            &norm,
            &mut bound,
            &|_, _| None,
            None,
            driver_versions_for_input(crate::cua::pin::DRIVER_VERSION),
        )
        .expect("type_text with replace forwards cleanly");
        apply_input_forwarding("type_text", &opts, &mut prepared.forwarded);
        assert_eq!(prepared.forwarded["text"], "updated");
        assert_eq!(prepared.forwarded["replace"], true);

        // Non-boolean replace is rejected.
        let bad_replace = json!({"text": "x", "replace": "yes"});
        let err =
            normalize_input_forwarding("type_text", bad_replace.as_object().unwrap()).unwrap_err();
        assert_eq!(err.code, "invalid_argument");
    }
}

#[cfg(test)]
mod literal_pattern_tests {
    #[test]
    fn literal_patterns_compile() {
        std::sync::LazyLock::force(&super::DIFF_HEADER);
    }
}
