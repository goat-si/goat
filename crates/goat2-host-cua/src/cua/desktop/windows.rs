//! Port of the window-listing half of v1 apps/server/src/screenCode/DesktopWindows.ts @ 916b5ccc1b2:
//! a pid's windows as list_windows reports them (with sheet and panel hints), a sheet's parent,
//! a hidden window's status, the app's other windows, and the check that a read describes the
//! bound window, input window diffs, cell tracking and bind matching. Holder marking lives in host.rs.

use serde_json::{Map, Value, json};

use super::frames::{Rect, bounds_of};
use super::observe_read::too_large_step;
use crate::cua::js::{js_trim, utf16_prefix};
use crate::cua::screen_error::{OBSERVE_AND_RETRY, ScreenRunError, fail};

/// v1 COMPUTER_USE_PRIMITIVE_RESULT_TOO_LARGE: a driver answer larger than GOAT carries.
pub const PRIMITIVE_RESULT_TOO_LARGE: &str = "primitive_reply_too_large";

fn natural(value: Option<&Value>) -> Option<u64> {
    let n = value?.as_f64()?;
    (n.fract() == 0.0 && (0.0..=9_007_199_254_740_991.0).contains(&n)).then_some(n as u64)
}
fn finite(value: Option<&Value>) -> Option<f64> {
    value?.as_f64().filter(|n| n.is_finite())
}

/// v1 WindowEntry with SheetWindowEntry's hints.
#[derive(Debug, Clone, PartialEq)]
pub struct WindowEntry {
    pub window_id: u64,
    pub pid: u64,
    pub title: String,
    pub width: Option<f64>,
    pub height: Option<f64>,
    pub bounds: Option<Rect>,
    pub sheet_of: Option<u64>,
    pub is_on_screen: bool,
    /// Some(None) when the driver said null.
    pub on_current_space: Option<Option<bool>>,
    /// The window server layer; menus and menu bar items list above 0.
    pub layer: Option<u64>,
    /// The driver's stacking order, higher in front; None when it cannot see the stacking (an
    /// off-screen window, or a driver that does not report it). Array order is not stacking order.
    pub z_index: Option<i64>,
    /// Finder's Go to Folder sheet, by its accessibility identifier or title.
    pub goto_sheet: bool,
    /// Another sheet: attached to a window, or with a sheet role.
    pub sheet: bool,
    /// A dialog, or an untitled window small enough to be a panel such as Go to Folder.
    pub panel_candidate: bool,
    /// Human-readable display/monitor label reported by the driver (for example
    /// `"Built-in Display"`, `"Display 1"`, or `"DP-1"`), when available.
    pub display_label: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WindowStabilitySignature {
    pub window_id: u64,
    pub title: String,
    pub bounds: Option<Rect>,
    pub is_on_screen: bool,
    pub sheet_of: Option<u64>,
}
pub fn window_stability_signature(
    windows: &[WindowEntry],
    window_id: u64,
) -> Option<WindowStabilitySignature> {
    windows
        .iter()
        .find(|w| w.window_id == window_id)
        .map(|w| WindowStabilitySignature {
            window_id: w.window_id,
            title: w.title.clone(),
            bounds: w.bounds,
            is_on_screen: w.is_on_screen,
            sheet_of: w.sheet_of,
        })
}

/// v1 ScreenWindowSummary.
pub fn to_summary(entry: &WindowEntry) -> Value {
    let mut out = Map::new();
    out.insert("window_id".into(), json!(entry.window_id));
    out.insert("title".into(), json!(entry.title));
    if let Some(w) = entry.width {
        out.insert("width".into(), json!(w));
    }
    if let Some(h) = entry.height {
        out.insert("height".into(), json!(h));
    }
    if let Some(s) = entry.sheet_of {
        out.insert("sheetOf".into(), json!(s));
    }
    if let Some(label) = entry.display_label.as_deref() {
        out.insert("displayLabel".into(), json!(label));
    }
    Value::Object(out)
}

fn bare_kind(value: Option<&Value>) -> String {
    let lower = value
        .and_then(Value::as_str)
        .map(|s| js_trim(s).to_lowercase())
        .unwrap_or_default();
    lower.strip_prefix("ax").map(str::to_owned).unwrap_or(lower)
}

/// /^(go to folder|폴더로 이동)$/i, ASCII case folding as without the u flag.
fn goto_title(title: &str) -> bool {
    let lower = title.to_ascii_lowercase();
    lower == "go to folder" || lower == "폴더로 이동"
}

#[derive(Default)]
struct SheetKind {
    goto_sheet: bool,
    sheet: bool,
    panel_candidate: bool,
}

fn sheet_kind(
    rec: &Map<String, Value>,
    title: &str,
    width: Option<f64>,
    height: Option<f64>,
    sheet_of: Option<u64>,
) -> SheetKind {
    let kinds = [bare_kind(rec.get("role")), bare_kind(rec.get("subrole"))];
    if rec.get("identifier").and_then(Value::as_str) == Some("GoToWindow")
        || goto_title(js_trim(title))
    {
        return SheetKind {
            goto_sheet: true,
            ..SheetKind::default()
        };
    }
    if sheet_of.is_some_and(|s| s > 0) || kinds.iter().any(|k| k == "sheet") {
        return SheetKind {
            sheet: true,
            ..SheetKind::default()
        };
    }
    let small = matches!((width, height), (Some(w), Some(h)) if w <= 700.0 && h <= 500.0);
    SheetKind {
        panel_candidate: kinds.iter().any(|k| k == "dialog" || k == "systemdialog")
            || (title.is_empty() && small && rec.get("is_on_screen") != Some(&Value::Bool(false))),
        ..SheetKind::default()
    }
}

/// A pid's windows in a list_windows reply (and, with include_sheet_of, another process's sheet of
/// that window); None when the reply has no window list.
pub fn parse_window_list(
    value: Option<&Value>,
    pid: u64,
    include_sheet_of: Option<u64>,
) -> Option<Vec<WindowEntry>> {
    let raw = value?.as_object()?.get("windows")?.as_array()?;
    let mut entries = Vec::new();
    for item in raw {
        let Some(rec) = item.as_object() else {
            continue;
        };
        let wid = natural(rec.get("window_id"));
        let wpid = natural(rec.get("pid")).unwrap_or(pid);
        let sheet_parent =
            natural(rec.get("sheet_of_window_id")).or_else(|| natural(rec.get("sheetOf")));
        let Some(wid) = wid.filter(|w| *w > 0) else {
            continue;
        };
        if wpid != pid && (include_sheet_of.is_none() || sheet_parent != include_sheet_of) {
            continue;
        }
        let bounds = rec.get("bounds").filter(|b| b.is_object());
        let rect = bounds.and_then(bounds_of);
        let width =
            finite(bounds.and_then(|b| b.get("width"))).or_else(|| finite(rec.get("width")));
        let height =
            finite(bounds.and_then(|b| b.get("height"))).or_else(|| finite(rec.get("height")));
        let sheet_of = sheet_parent;
        let title = rec
            .get("title")
            .and_then(Value::as_str)
            .map(|t| utf16_prefix(t, 80).to_owned())
            .unwrap_or_default();
        let kind = sheet_kind(rec, &title, width, height, sheet_of);
        let display_label = rec
            .get("display_label")
            .or_else(|| rec.get("displayLabel"))
            .and_then(Value::as_str)
            .map(js_trim)
            .filter(|s| !s.is_empty())
            .map(|s| utf16_prefix(s, 80).to_owned());
        entries.push(WindowEntry {
            window_id: wid,
            pid: wpid,
            title,
            width,
            height,
            bounds: rect,
            sheet_of: sheet_of.filter(|s| *s > 0),
            is_on_screen: rec.get("is_on_screen") != Some(&Value::Bool(false)),
            on_current_space: match rec.get("on_current_space") {
                Some(Value::Bool(b)) => Some(Some(*b)),
                Some(Value::Null) => Some(None),
                _ => None,
            },
            layer: natural(rec.get("layer")),
            z_index: rec.get("z_index").and_then(Value::as_i64),
            goto_sheet: kind.goto_sheet,
            sheet: kind.sheet,
            panel_candidate: kind.panel_candidate,
            display_label,
        });
    }
    Some(entries)
}

/// The parent of a sheet a read reports itself as, when it does.
pub fn sheet_parent_id(state: &Map<String, Value>) -> Option<u64> {
    let reason = state
        .get("degraded_reason")
        .and_then(Value::as_str)
        .unwrap_or("");
    if state.get("degraded") != Some(&Value::Bool(true)) && !reason.contains("window_is_sheet") {
        return None;
    }
    natural(state.get("sheet_of_window_id"))
        .or_else(|| {
            natural(
                state
                    .get("next_call")
                    .and_then(|n| n.get("arguments"))
                    .filter(|a| a.is_object())
                    .and_then(|a| a.get("window_id")),
            )
        })
        .filter(|p| *p > 0)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HiddenStatus {
    pub met: bool,
    pub on_current_space: Option<bool>,
}

pub fn hidden_window_status(list: Option<&Value>, pid: u64, window_id: u64) -> HiddenStatus {
    let windows = parse_window_list(list, pid, None).unwrap_or_default();
    let found = windows.iter().find(|w| w.window_id == window_id);
    HiddenStatus {
        met: found.is_some_and(|w| !w.is_on_screen),
        on_current_space: found.and_then(|w| w.on_current_space.flatten()),
    }
}

/// `kCGFloatingWindowLevel`: the layer macOS assigns to an app's floating panels, inspectors, and
/// utility palettes.
pub const FLOATING_PANEL_LAYER: u64 = 3;
/// `kCGModalPanelWindowLevel`: the layer the pinned macOS driver lists an app's alerts, open and
/// save panels and other app-modal dialogs at. Such a panel holds its app's key focus.
pub const MODAL_PANEL_LAYER: u64 = 8;
/// The driver's smallest edge for a floating (layer-3) or modal (layer-8) panel to count as an
/// app panel; the system keeps invisible few-point helper windows on these layers too.
const MIN_MODAL_PANEL_EDGE: f64 = 40.0;

/// Whether a window server layer and size describe one of an app's own windows: a normal window
/// (layer 0), a floating panel (layer 3), or a modal panel (layer 8). Menus, menu bar items and
/// other accessory layers are not.
pub fn app_window_layer(layer: Option<u64>, width: Option<f64>, height: Option<f64>) -> bool {
    match layer.unwrap_or(0) {
        0 => true,
        FLOATING_PANEL_LAYER | MODAL_PANEL_LAYER => {
            width.unwrap_or(0.0) >= MIN_MODAL_PANEL_EDGE
                && height.unwrap_or(0.0) >= MIN_MODAL_PANEL_EDGE
        }
        _ => false,
    }
}

/// An app window on screen that is more than a sliver.
pub fn is_live_app_window(w: &WindowEntry) -> bool {
    w.is_on_screen
        && app_window_layer(w.layer, w.width, w.height)
        && w.width.unwrap_or(2.0) > 1.0
        && w.height.unwrap_or(2.0) > 1.0
}

/// Orders windows front to back by the driver's `z_index`; windows without one keep their
/// order after the stacked ones (array order is not stacking order).
pub fn sort_front_first(windows: &mut [WindowEntry]) {
    windows.sort_by_key(|w| std::cmp::Reverse(w.z_index));
}

/// A process's other top-level windows on screen in a listing (modal panels included), front
/// first, by id and title, at most eight.
pub fn other_windows_of(windows: Option<&[WindowEntry]>, exclude: &[u64]) -> Vec<(u64, String)> {
    let mut shown: Vec<WindowEntry> = windows
        .unwrap_or(&[])
        .iter()
        .filter(|w| !exclude.contains(&w.window_id) && is_live_app_window(w))
        .cloned()
        .collect();
    sort_front_first(&mut shown);
    shown
        .into_iter()
        .take(8)
        .map(|w| (w.window_id, w.title))
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
pub struct WindowReplyError {
    /// The read named another window: the binding is stale.
    pub evict_target: bool,
    pub error: ScreenRunError,
}

/// Whether a read's state describes the bound window (and is not a locked screen's).
pub fn check_window_reply_state(
    state: Option<&Map<String, Value>>,
    expected_pid: u64,
    expected_window_id: u64,
    capture: bool,
    query: bool,
) -> Result<(), Box<WindowReplyError>> {
    let error = |evict_target, error| {
        Err(Box::new(WindowReplyError {
            evict_target,
            error,
        }))
    };
    if state.and_then(|s| s.get("code")).and_then(Value::as_str) == Some(PRIMITIVE_RESULT_TOO_LARGE)
    {
        return error(false, fail("tree_limit", too_large_step(capture, query)));
    }
    let pid = state.and_then(|s| natural(s.get("pid"))).filter(|p| *p > 0);
    let wid = state
        .and_then(|s| natural(s.get("window_id")))
        .filter(|w| *w > 0);
    let (Some(state), Some(pid), Some(wid)) = (state, pid, wid) else {
        return error(
            false,
            fail(
                "downstream_failure",
                "The driver's answer did not describe the window. Observe again.",
            ),
        );
    };
    if pid != expected_pid || wid != expected_window_id {
        return error(true, fail("stale_reference", OBSERVE_AND_RETRY));
    }
    if !capture
        && state.get("degraded") == Some(&Value::Bool(true))
        && state
            .get("degraded_reason")
            .and_then(Value::as_str)
            .is_some_and(|r| r.starts_with("screen_locked:"))
    {
        return error(
            false,
            fail(
                "screen_locked",
                "The screen is locked; stop until the person unlocks it.",
            ),
        );
    }
    Ok(())
}

/// v1 DesktopWindows.ts:211: whether the listing establishes absence.
pub fn listing_proves_absent(value: Option<&Value>, window_id: u64) -> bool {
    if value.and_then(|v| v.get("enumeration_complete")) == Some(&Value::Bool(false)) {
        return false;
    }
    !value
        .and_then(|v| v.get("authoritative_window_ids"))
        .and_then(Value::as_array)
        .is_some_and(|ids| ids.contains(&json!(window_id)))
}

/// v1 DesktopWindows.ts:183: difference between the lists around an input.
pub fn diff_input_windows(
    before: Option<&[WindowEntry]>,
    after: Option<&[WindowEntry]>,
    bound_window_id: u64,
    closure: Option<&str>,
) -> (Value, Vec<String>) {
    let (Some(before), Some(after)) = (before, after) else {
        return (
            json!({"opened": [], "notListed": [], "bound": "unverified"}),
            vec!["observed:window_list_unverified".into()],
        );
    };
    let before_id = |id| before.iter().find(|w| w.window_id == id);
    let after_id = |id| after.iter().find(|w| w.window_id == id);
    let opened: Vec<_> = after
        .iter()
        .filter(|w| before_id(w.window_id).is_none())
        .collect();
    let missing: Vec<_> = before
        .iter()
        .filter(|w| after_id(w.window_id).is_none())
        .collect();
    let bound_before = before_id(bound_window_id);
    let bound_after = after_id(bound_window_id);
    let mut evidence = Vec::new();
    let bound = if bound_after.is_none() && bound_before.is_some() && closure == Some("closed") {
        evidence.push("observed:window_closed".into());
        "closed"
    } else if bound_after.is_none() {
        if before
            .iter()
            .any(|w| w.window_id != bound_window_id && after_id(w.window_id).is_some())
        {
            evidence.push("observed:window_not_listed".into());
            "not_listed"
        } else {
            evidence.push("observed:window_list_unverified".into());
            "unverified"
        }
    } else if bound_after.is_some_and(|w| !w.is_on_screen) {
        let space = bound_after
            .and_then(|w| w.on_current_space.flatten())
            .map(|b| format!(":on_current_space={b}"))
            .unwrap_or_default();
        evidence.push(format!("observed:window_offscreen{space}"));
        "offscreen"
    } else {
        "present"
    };
    if let (Some(a), Some(b)) = (bound_before, bound_after)
        && a.title != b.title
    {
        evidence.push(format!(
            "observed:window_title:{}→{}",
            json!(utf16_prefix(&a.title, 40)),
            json!(utf16_prefix(&b.title, 40))
        ));
    }
    for w in opened.iter().take(4) {
        evidence.push(format!("observed:window_opened:{}", w.window_id));
    }
    let onscreen: Vec<_> = opened.iter().filter(|w| w.is_on_screen).collect();
    for w in onscreen.iter().take(2) {
        let hint = if w.goto_sheet {
            Some(format!(
                "observed:sheet_window:{} (GoToWindow sheet; bind window_id {} for its PathTextField)",
                w.window_id, w.window_id
            ))
        } else if w.sheet {
            Some(format!(
                "observed:sheet_window:{} (sheet; bind window_id {} to read it)",
                w.window_id, w.window_id
            ))
        } else if w.panel_candidate
            && (!w.title.is_empty()
                || (onscreen.len() == 1 && bound_after.is_some_and(|b| b.is_on_screen)))
        {
            Some(format!(
                "observed:sheet_candidate:{} (dialog or panel; bind window_id {} to read it)",
                w.window_id, w.window_id
            ))
        } else {
            None
        };
        if let Some(hint) = hint {
            evidence.push(hint);
        }
    }
    let mut report = json!({"opened": opened.iter().take(8).map(|w| to_summary(w)).collect::<Vec<_>>(), "notListed": missing.iter().take(8).map(|w| to_summary(w)).collect::<Vec<_>>(), "bound": bound});
    if opened.len() > 8 || missing.len() > 8 {
        report["truncated"] = json!(true);
    }
    (report, evidence)
}

/// v1 DesktopWindows.ts CellWindowsOutcome, serialized with v1 field names.
#[derive(Debug, Default, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CellWindowsOutcome {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub windows_opened: Option<Vec<Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub windows_opened_truncated: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub windows_opened_unverified: Option<bool>,
}

/// A sheet trigger shared between the bound window and the cell's tracker (v1 kept one object in
/// both); Arc + Mutex so the engine's futures stay Send.
pub type SharedSheetTrigger = std::sync::Arc<std::sync::Mutex<SheetTrigger>>;

/// v1 DesktopWindows.ts SheetTrigger.
#[derive(Debug, Clone, Default)]
pub struct SheetTrigger {
    pub target_id: String,
    pub diff: Option<(Vec<WindowEntry>, Vec<WindowEntry>)>,
    pub void: bool,
}

/// v1 DesktopWindows.ts: the largest input result that fits both host and guest budgets.
pub fn fit_input_windows(
    driver_val: Option<&Value>,
    report: Option<&Value>,
    return_bytes: usize,
    observed: Option<&[String]>,
    timing: Option<&Value>,
) -> Option<Value> {
    let base = driver_val
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let no_result = driver_val.is_none() && report.is_none();
    let mut candidates = Vec::new();
    if let Some(report) = report {
        let mut windows = base.clone();
        windows.insert("windows".into(), report.clone());
        let mut flag = base.clone();
        flag.insert("windowsTruncated".into(), json!(true));
        candidates.extend([
            (windows.clone(), observed),
            (windows, None),
            (flag.clone(), observed),
            (flag, None),
        ]);
    }
    candidates.push((base, observed));
    for t in [timing, None]
        .into_iter()
        .take(if timing.is_some() { 2 } else { 1 })
    {
        for (candidate, rows) in &candidates {
            let rows = rows.filter(|r| !r.is_empty());
            if no_result && t.is_none() && rows.is_none() {
                return None;
            }
            let mut payload = candidate.clone();
            if let Some(r) = rows {
                payload.insert("_observed".into(), json!(r));
            }
            if let Some(t) = t {
                payload.insert("_timing".into(), t.clone());
            }
            if no_result {
                payload.insert("_noResult".into(), json!(true));
            }
            let mut done = Map::new();
            done.insert("verdict".into(), json!("unverifiable"));
            if let Some(t) = t.and_then(Value::as_object) {
                done.extend(t.clone());
            }
            if let Some(r) = rows {
                done.insert("observed".into(), json!(r));
            }
            for key in ["point", "hit"] {
                if let Some(v) = candidate.get(key) {
                    done.insert(key.into(), v.clone());
                }
            }
            if !no_result {
                done.insert("result".into(), Value::Object(candidate.clone()));
            }
            if serde_json::to_vec(&payload).is_ok_and(|v| v.len() <= return_bytes)
                && serde_json::to_vec(&done).is_ok_and(|v| v.len() <= return_bytes)
            {
                return Some(Value::Object(payload));
            }
        }
    }
    driver_val.cloned()
}

/// v1 DesktopWindows.ts CellWindowTracker. Maps preserve insertion order where results depend on it.
#[derive(Default)]
pub struct CellWindowTracker {
    starts: Vec<(u64, Option<Vec<WindowEntry>>)>,
    latest: std::collections::HashMap<u64, Vec<WindowEntry>>,
    hints: std::collections::HashMap<u64, Vec<WindowEntry>>,
    seen: std::collections::HashMap<u64, Vec<(u64, Value)>>,
    targets: std::collections::HashMap<u64, std::collections::HashSet<String>>,
    armed: std::collections::HashMap<u64, SharedSheetTrigger>,
    /// The cell's clipboard ownership: a paste is admitted only on this cell's own copy.
    pub clipboard: super::clipboard_owner::CellClipboard,
}
impl CellWindowTracker {
    pub fn note_input(&mut self, pid: u64, target_id: &str) {
        self.targets
            .entry(pid)
            .or_default()
            .insert(target_id.into());
    }
    pub fn arm_sheet_trigger(&mut self, pid: u64, trigger: SharedSheetTrigger) {
        self.armed.insert(pid, trigger);
    }
    pub fn has_pid(&self, pid: u64) -> bool {
        self.starts.iter().any(|(p, _)| *p == pid)
    }
    pub fn pids(&self) -> Vec<u64> {
        self.starts.iter().map(|(p, _)| *p).collect()
    }
    pub fn latest(&self, pid: u64) -> Option<&[WindowEntry]> {
        self.latest.get(&pid).map(Vec::as_slice)
    }
    pub fn record_hints(&mut self, pid: u64, windows: Option<&[WindowEntry]>) {
        if let Some(w) = windows {
            self.hints.insert(pid, w.to_vec());
        }
    }
    pub fn hints(&self, pid: u64) -> Option<&[WindowEntry]> {
        self.hints
            .get(&pid)
            .map(Vec::as_slice)
            .or_else(|| self.latest(pid))
    }
    pub fn record_before(&mut self, pid: u64, list: Option<&[WindowEntry]>) {
        if !self.has_pid(pid) {
            self.starts.push((
                pid,
                list.filter(|w| !w.is_empty()).map(<[WindowEntry]>::to_vec),
            ));
        }
    }
    pub fn record_after(
        &mut self,
        pid: u64,
        before: Option<&[WindowEntry]>,
        after: Option<&[WindowEntry]>,
    ) {
        if let Some(after) = after.filter(|w| !w.is_empty()) {
            self.latest.insert(pid, after.to_vec());
        }
        let trigger = self.armed.remove(&pid);
        let (Some(before), Some(after)) = (before, after) else {
            if let Some(t) = trigger {
                t.lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .void = true;
            }
            return;
        };
        if let Some(t) = trigger {
            let mut t = t.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let alone = self
                .targets
                .get(&pid)
                .is_some_and(|targets| targets.len() == 1 && targets.contains(&t.target_id));
            if alone
                && before
                    .iter()
                    .any(|w| after.iter().any(|a| a.window_id == w.window_id))
            {
                t.diff = Some((before.to_vec(), after.to_vec()));
            } else {
                t.void = true;
            }
        }
        let seen = self.seen.entry(pid).or_default();
        for w in after
            .iter()
            .filter(|w| !before.iter().any(|b| b.window_id == w.window_id))
        {
            if let Some(entry) = seen.iter_mut().find(|(id, _)| *id == w.window_id) {
                entry.1 = to_summary(w);
            } else {
                seen.push((w.window_id, to_summary(w)));
            }
        }
        seen.retain(|(id, _)| after.iter().any(|w| w.window_id == *id));
    }
    pub fn finish(
        &self,
        ends: Option<&std::collections::HashMap<u64, Option<Vec<WindowEntry>>>>,
    ) -> CellWindowsOutcome {
        let mut out = CellWindowsOutcome::default();
        if self.starts.is_empty() {
            return out;
        }
        let mut opened: Vec<(u64, Value)> = Vec::new();
        let mut unverified = false;
        for (pid, start) in &self.starts {
            let end = ends.and_then(|e| e.get(pid)).and_then(Option::as_ref);
            let witness = start.as_ref().zip(end).is_some_and(|(s, e)| {
                s.iter()
                    .any(|w| e.iter().any(|v| v.window_id == w.window_id))
            });
            if !witness {
                unverified = true;
            }
            if let (Some(start), Some(end)) = (start, end) {
                for w in end
                    .iter()
                    .filter(|w| !start.iter().any(|s| s.window_id == w.window_id))
                {
                    if !opened.iter().any(|(id, _)| *id == w.window_id) {
                        opened.push((w.window_id, to_summary(w)));
                    }
                }
            }
            if !witness {
                for (id, value) in self.seen.get(pid).into_iter().flatten() {
                    if !opened.iter().any(|(wid, _)| wid == id) {
                        opened.push((*id, value.clone()));
                    }
                }
            }
        }
        if opened.len() > 16 {
            out.windows_opened_truncated = Some(true);
        }
        if !opened.is_empty() {
            out.windows_opened = Some(opened.into_iter().take(16).map(|(_, v)| v).collect());
        }
        if unverified {
            out.windows_opened_unverified = Some(true);
        }
        out
    }
}

/// v1 withInputTiming: preserve non-object values and enforce both return budgets.
pub fn with_input_timing(
    value: Option<&Value>,
    timing: &Value,
    return_bytes: usize,
) -> Option<Value> {
    if value.is_some_and(|v| !v.is_object()) {
        return value.cloned();
    }
    fit_input_windows(value, None, return_bytes, None, Some(timing))
}

/// Match a requested window against the driver's app and window lists.
pub fn match_bind_window(
    listed_apps: Option<&Value>,
    listed_windows: Option<&Value>,
    bundle_id: Option<&str>,
    name: Option<&str>,
    requested_window: u64,
    bundle_filtered: bool,
) -> Result<(u64, Option<Value>, Value), Box<ScreenRunError>> {
    let windows = listed_windows
        .and_then(Value::as_array)
        .ok_or_else(|| Box::new(fail("downstream_failure", OBSERVE_AND_RETRY)))?;
    let rows = listed_apps
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_object).collect::<Vec<_>>());
    let asked = |a: &&Map<String, Value>| {
        if let Some(b) = bundle_id {
            crate::cua::windows_identity::row_matches_app_id(a, b)
        } else {
            a.get("name").and_then(Value::as_str) == name
        }
    };
    let found: Vec<_> = windows
        .iter()
        .filter_map(Value::as_object)
        .filter(|w| w.get("window_id") == Some(&json!(requested_window)))
        .collect();
    if found.is_empty() {
        let mut e = fail(
            "target_missing",
            "That window is closed; pick one from screen.discover().",
        );
        e.detail = Some("window_gone".into());
        return Err(Box::new(e));
    }
    let describe = |w: &Map<String, Value>| {
        format!(
            "{}(pid {})",
            w.get("app_name")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(|s| format!("{s} "))
                .unwrap_or_default(),
            w.get("pid")
                .map(|v| if let Some(s) = v.as_str() {
                    s.to_owned()
                } else {
                    v.to_string()
                })
                .unwrap_or_else(|| "unknown".into())
        )
    };
    if found.len() > 1 {
        return Err(Box::new(fail(
            "target_ambiguous",
            format!(
                "The driver lists window {} {} times ({}); call screen.discover() and bind again.",
                requested_window,
                found.len(),
                found
                    .iter()
                    .map(|w| describe(w))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        )));
    }
    let first = found[0];
    let pid = natural(first.get("pid"));
    let of_pid: Vec<_> = rows
        .as_ref()
        .map(|r| {
            r.iter()
                .copied()
                .filter(|a| pid.is_some() && natural(a.get("pid")) == pid)
                .collect()
        })
        .unwrap_or_default();
    let holds = |a: &&Map<String, Value>| {
        a.get("windows")
            .and_then(Value::as_array)
            .is_some_and(|ws| {
                ws.iter()
                    .any(|w| w.get("window_id") == Some(&json!(requested_window)))
            })
    };
    let owner = !of_pid.iter().any(|a| asked(a) && holds(a))
        && of_pid.iter().any(|a| !asked(a) && holds(a));
    let app_name = first.get("app_name").and_then(Value::as_str);
    let agrees = if bundle_id.is_none() && name.is_none() {
        true
    } else if rows.is_some() {
        (pid.is_some_and(|p| p > 0) && of_pid.iter().any(asked) && !owner)
            || (bundle_id.is_none() && app_name == name)
            || (cfg!(windows)
                && of_pid.is_empty()
                && pid.is_some_and(|p| {
                    p > 0
                        && bundle_id.is_some_and(|b| {
                            crate::cua::windows_identity::pid_matches_windows_app_id(p, b)
                        })
                }))
    } else if let Some(b) = bundle_id {
        first.get("bundle_id").and_then(Value::as_str) == Some(b)
            || app_name.is_some_and(|n| n.to_lowercase() == b.to_lowercase())
            || (bundle_filtered
                && !app_name
                    .unwrap_or("")
                    .to_lowercase()
                    .contains(&b.to_lowercase()))
    } else {
        app_name == name
    };
    if !agrees {
        return Err(Box::new(fail(
            "target_missing",
            format!(
                "Window {} belongs to {}, not {}{}. Pass window_id alone, or with the name screen.discover() lists for it.",
                requested_window,
                describe(first),
                bundle_id.or(name).unwrap_or("undefined"),
                if rows.is_none() {
                    " as far as the window itself says; the app list came back incomplete"
                } else {
                    ""
                }
            ),
        )));
    }
    let pid = pid.filter(|p| *p > 0).ok_or_else(|| Box::new(fail("target_missing", format!("Window {requested_window} has no process the driver can name, so it cannot be bound."))))?;
    let app = of_pid
        .iter()
        .find(|a| (bundle_id.is_some() || name.is_some()) && asked(a) && holds(a))
        .or_else(|| {
            of_pid
                .iter()
                .find(|a| (bundle_id.is_some() || name.is_some()) && asked(a))
        })
        .or_else(|| of_pid.iter().find(|a| holds(a)))
        .or_else(|| of_pid.first())
        .map(|a| Value::Object((*a).clone()));
    Ok((pid, app, Value::Object(first.clone())))
}

#[cfg(test)]
mod input_window_tests {
    use super::*;
    fn list(ids: &[u64]) -> Vec<WindowEntry> {
        parse_window_list(Some(&json!({"windows": ids.iter().map(|id| json!({"pid":42,"window_id":id,"title":if *id == 7 {"Doc"} else {"Other"}})).collect::<Vec<_>>() })), 42, None).unwrap()
    }
    // v1 DesktopWindowClosure.test.ts:104
    #[test]
    fn complete_ids_prove_closed() {
        let (report, evidence) =
            diff_input_windows(Some(&list(&[7, 9])), Some(&list(&[9])), 7, Some("closed"));
        assert_eq!(report["bound"], "closed");
        assert!(evidence.contains(&"observed:window_closed".to_owned()));
        assert!(!evidence.contains(&"observed:window_not_listed".to_owned()));
    }
    // v1 DesktopWindowClosure.test.ts:111
    #[test]
    fn no_closure_proof_keeps_listing_answer() {
        assert_eq!(
            diff_input_windows(Some(&list(&[7, 9])), Some(&list(&[9])), 7, None).0["bound"],
            "not_listed"
        );
        assert_eq!(
            diff_input_windows(Some(&list(&[7, 9])), Some(&list(&[9])), 7, Some("unproven")).0["bound"],
            "not_listed"
        );
        assert_eq!(
            diff_input_windows(Some(&list(&[7, 9])), Some(&list(&[])), 7, Some("closed")).0["bound"],
            "closed"
        );
        assert_eq!(
            diff_input_windows(Some(&list(&[9])), Some(&list(&[9])), 7, Some("closed")).0["bound"],
            "not_listed"
        );
    }
}

#[cfg(test)]
mod stability_tests {
    use super::*;
    #[test]
    fn signature_tracks_window_properties() {
        let raw = json!({"windows":[{"pid":42,"window_id":7,"title":"first","is_on_screen":true,"sheet_of_window_id":9,"bounds":{"x":1,"y":2,"width":30,"height":40}}]});
        let windows = parse_window_list(Some(&raw), 42, None).unwrap();
        let first = window_stability_signature(&windows, 7).unwrap();
        assert_eq!(first.title, "first");
        assert_eq!(first.sheet_of, Some(9));
        assert!(first.bounds.is_some());
        assert!(window_stability_signature(&windows, 8).is_none());
        let mut changed = windows.clone();
        changed[0].is_on_screen = false;
        assert_ne!(Some(first), window_stability_signature(&changed, 7));
    }
}

#[cfg(test)]
mod front_window_tests {
    use super::*;

    /// A list_windows({pid}) reply shaped like the pinned macOS driver's: every layer, `z_index`
    /// higher in front, and an array order that is not the stacking order.
    fn listing() -> Value {
        json!({"windows": [
            {"window_id": 7, "pid": 42, "title": "Maps", "layer": 0, "z_index": 1, "is_on_screen": true,
             "bounds": {"x": 0, "y": 0, "width": 1000, "height": 700}},
            {"window_id": 9, "pid": 42, "title": "Directions", "layer": 0, "z_index": 0, "is_on_screen": true,
             "bounds": {"x": 40, "y": 40, "width": 600, "height": 500}},
            {"window_id": 55, "pid": 42, "title": "", "layer": 8, "z_index": 2, "is_on_screen": true,
             "bounds": {"x": 300, "y": 200, "width": 420, "height": 180}},
            {"window_id": 60, "pid": 42, "title": "", "layer": 8, "z_index": 3, "is_on_screen": true,
             "bounds": {"x": 0, "y": 0, "width": 4, "height": 4}},
            {"window_id": 61, "pid": 42, "title": "", "layer": 101, "z_index": 4, "is_on_screen": true,
             "bounds": {"x": 10, "y": 10, "width": 200, "height": 300}},
            {"window_id": 62, "pid": 42, "title": "", "layer": 25, "z_index": 5, "is_on_screen": true,
             "bounds": {"x": 900, "y": 0, "width": 30, "height": 24}}
        ]})
    }

    #[test]
    fn parse_keeps_the_drivers_stacking_order() {
        let list = parse_window_list(Some(&listing()), 42, None).unwrap();
        let z: Vec<_> = list.iter().map(|w| (w.window_id, w.z_index)).collect();
        assert_eq!(z[..3], [(7, Some(1)), (9, Some(0)), (55, Some(2))]);
        let unknown = json!({"windows": [{"window_id": 7, "pid": 42, "z_index": null}]});
        assert_eq!(
            parse_window_list(Some(&unknown), 42, None).unwrap()[0].z_index,
            None
        );
    }

    #[test]
    fn other_windows_show_an_untitled_modal_panel_front_first() {
        let list = parse_window_list(Some(&listing()), 42, None).unwrap();
        // The layer-8 alert in front is listed first; the 4x4 layer-8 helper, the open menu
        // (layer 101) and the status item (layer 25) are not app windows.
        assert_eq!(
            other_windows_of(Some(&list), &[7]),
            vec![(55, String::new()), (9, "Directions".to_owned())]
        );
    }
}
