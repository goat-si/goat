//! Port of the window-listing half of v1 apps/server/src/screenCode/DesktopWindows.ts @ 916b5ccc1b2:
//! a pid's windows as list_windows reports them (with sheet and panel hints), a sheet's parent,
//! a hidden window's status, the app's other windows, and the check that a read describes the
//! bound window. The per-input window diffs, the cell window tracker, bind matching and app
//! holders come with the input and bind slices.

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
    /// Finder's Go to Folder sheet, by its accessibility identifier or title.
    pub goto_sheet: bool,
    /// Another sheet: attached to a window, or with a sheet role.
    pub sheet: bool,
    /// A dialog, or an untitled window small enough to be a panel such as Go to Folder.
    pub panel_candidate: bool,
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
            goto_sheet: kind.goto_sheet,
            sheet: kind.sheet,
            panel_candidate: kind.panel_candidate,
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

/// A process's other top-level windows on screen in a listing, by id and title, at most eight.
pub fn other_windows_of(windows: Option<&[WindowEntry]>, exclude: &[u64]) -> Vec<(u64, String)> {
    windows
        .unwrap_or(&[])
        .iter()
        .filter(|w| {
            !exclude.contains(&w.window_id)
                && w.is_on_screen
                && w.layer.unwrap_or(0) == 0
                && w.width.unwrap_or(2.0) > 1.0
                && w.height.unwrap_or(2.0) > 1.0
        })
        .take(8)
        .map(|w| (w.window_id, w.title.clone()))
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
