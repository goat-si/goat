//! Input argument planning from DesktopInputPlan.ts @ 916b5ccc1b2.

use super::bound::BoundWindow;
use super::frames::{Placed, Rect};
use super::guards::{
    Admission, GuardBound, GuardElement, GuardInputError, admit_desktop_input, build_guard_input,
    resolve_key_press,
};
use super::observe_read::DesktopRow;
use super::selection_extras::select_text_args;
use super::target_points::{PointResolutionState, apply_desktop_pointer_args};
use super::tree_text::action_name;
use super::windows::{CellWindowTracker, SheetTrigger};
use crate::cua::js::js_trim;
use crate::cua::screen_error::{OBSERVE_AND_RETRY, ScreenRunError, fail};
use serde_json::{Map, Value, json};

mod prepare;
#[allow(unused_imports, reason = "the parent re-exports what prepare defines")]
pub use prepare::*;

fn note_admitted_input(
    bound: &mut BoundWindow,
    method: &str,
    args: &Map<String, Value>,
    tracker: Option<&mut CellWindowTracker>,
) {
    let Some(tracker) = tracker else { return };
    tracker.note_input(bound.pid, &bound.target_id);
    let opens = if method == "invoke_menu" {
        args.get("path")
            .and_then(Value::as_array)
            .and_then(|p| p.last())
            .and_then(Value::as_str)
            .is_some_and(|s| {
                let s = js_trim(s);
                let s = s
                    .strip_suffix('…')
                    .or_else(|| s.strip_suffix("..."))
                    .unwrap_or(s);
                s.eq_ignore_ascii_case("go to folder") || s == "폴더로 이동"
            })
    } else if (method == "press_key" || method == "hotkey")
        && !["elementRef", "x", "y", "point"]
            .iter()
            .any(|k| args.contains_key(*k))
    {
        let (key, modifiers) = resolve_key_press(args);
        key == "g"
            && modifiers.len() == 2
            && modifiers.contains("cmd")
            && modifiers.contains("shift")
    } else {
        false
    };
    if !opens {
        bound.sheet_trigger = None;
        return;
    }
    let trigger = std::sync::Arc::new(std::sync::Mutex::new(SheetTrigger {
        target_id: bound.target_id.clone(),
        ..Default::default()
    }));
    bound.sheet_trigger = Some(trigger.clone());
    tracker.arm_sheet_trigger(bound.pid, trigger);
}

/// v1 DesktopInputPlan.ts:264: validate and admit a menu path.
pub fn validate_menu_input(
    args: &Map<String, Value>,
    bound: &mut BoundWindow,
    tracker: Option<&mut CellWindowTracker>,
) -> Result<Vec<String>, Box<ScreenRunError>> {
    let clipboard_owned_by_cell = tracker.as_ref().is_some_and(|t| t.clipboard.grants_paste());
    let path = args
        .get("path")
        .and_then(Value::as_array)
        .filter(|p| {
            !p.is_empty()
                && p.len() <= 16
                && p.iter()
                    .all(|v| v.as_str().is_some_and(|s| !js_trim(s).is_empty()))
        })
        .ok_or_else(|| {
            let mut err = fail(
                "invalid_argument",
                "Name the menu path, such as ['File', 'Open…'].",
            );
            err.detail = Some("menu_path_invalid".into());
            err.public_message = Some("Name the menu path, such as ['File', 'Open…'].");
            Box::new(err)
        })?;
    let path: Vec<String> = path
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    let guard = GuardBound {
        app_id: &bound.app_id,
        bundle_id: bound.bundle_id.as_deref(),
        elements_by_token: None,
        frames: None,
        frames_basis: None,
        window_bounds: None,
        last_clicked_table_cell: None,
        strict_input_guards: bound.strict_input_guards,
        clipboard_owned_by_cell,
    };
    let input =
        build_guard_input("invoke_menu", args, &guard, None, |_| None).map_err(guard_error)?;
    if let Some(error) = admit_desktop_input(&input).refused {
        return Err(Box::new(error));
    }
    note_admitted_input(bound, "invoke_menu", args, tracker);
    Ok(path)
}

pub const INPUT_METHODS: &[&str] = &[
    "move_cursor",
    "click",
    "right_click",
    "drag",
    "scroll",
    "type_text",
    "press_key",
    "set_value",
    "bring_to_front",
    "launch_app",
];
const NO_WINDOW_WATCH: &[&str] = &[
    "click",
    "right_click",
    "drag",
    "scroll",
    "type_text",
    "press_key",
    "set_value",
];

pub fn desktop_call_args(args: &Value) -> Map<String, Value> {
    let args = args.as_array().map_or(Some(args), |a| a.first());
    let mut result = args.and_then(Value::as_object).cloned().unwrap_or_default();
    result.remove("targetRef");
    result.remove("batch");
    result
}

pub fn without_window_watch(
    method: &str,
    forwarded: &Map<String, Value>,
    args: &Map<String, Value>,
) -> Map<String, Value> {
    let mut result = forwarded.clone();
    if let Some(value @ ("none" | "default")) = args.get("post_action_wait").and_then(Value::as_str)
    {
        if method != "move_cursor" {
            result.insert("post_action_wait".into(), json!(value));
        }
    } else if NO_WINDOW_WATCH.contains(&method)
        && args.get("verify") != Some(&Value::Bool(true))
        && args.get("settle") != Some(&Value::Bool(true))
        && !args
            .get("waitForSettle")
            .is_some_and(|v| *v != Value::Bool(false) && !v.is_null())
    {
        result.insert("post_action_wait".into(), json!("none"));
    }
    result
}

pub fn build_wait_expectation(args: &Map<String, Value>) -> Result<Value, Box<ScreenRunError>> {
    let window = args
        .get("window")
        .and_then(Value::as_str)
        .filter(|v| *v == "exists" || *v == "gone");
    let role = args
        .get("role")
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty());
    let name = args
        .get("name")
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty());
    let value = args.get("value").and_then(Value::as_str);
    let enabled = args.get("enabled").and_then(Value::as_bool);
    let selected = args.get("selected").and_then(Value::as_bool);
    if window.is_none()
        && role.is_none()
        && name.is_none()
        && value.is_none_or(|v| js_trim(v).is_empty())
        && enabled.is_none()
        && selected.is_none()
    {
        return Err(Box::new(fail(
            "invalid_argument",
            "Wait for {role?, name?, value?, enabled?, selected?} or {window}.",
        )));
    }
    if let Some(window) = window {
        return Ok(json!({"window": {"exists": window == "exists"}}));
    }
    let mut selector = Map::new();
    if let Some(v) = role {
        selector.insert("role".into(), json!(v));
    }
    if let Some(v) = name {
        selector.insert("label_contains".into(), json!(v));
    }
    let mut element = Map::new();
    element.insert("selector".into(), Value::Object(selector));
    element.insert("exists".into(), json!(true));
    if let Some(v) = value {
        element.insert("value_equals".into(), json!(v));
    }
    if let Some(v) = enabled {
        element.insert("enabled".into(), json!(v));
    }
    if let Some(v) = selected {
        element.insert("selected".into(), json!(v));
    }
    Ok(json!({"element": element}))
}

pub fn availability_from_control_state(state: &Map<String, Value>) -> Value {
    let tag = state.get("_tag").and_then(Value::as_str);
    if tag == Some("active") && state.get("idle") != Some(&Value::Bool(true)) {
        return json!([{"kind":"app", "available":true}]);
    }
    let reason = if tag == Some("paused") {
        if state.get("reason").and_then(Value::as_str) == Some("private") {
            "private"
        } else {
            "paused"
        }
    } else {
        "no_lease"
    };
    json!([{"kind":"app", "available":false, "reason":reason}])
}

#[cfg(test)]
mod tests;

/// v1 KEY_HOLD_DRIVER_VERSION: no pinned driver supports held keys yet.
const KEY_HOLD_DRIVER_VERSION: Option<&str> = None;

/// v1 ACTION_TO_AX.
const ACTION_TO_AX: &[(&str, &str)] = &[
    ("press", "AXPress"),
    ("show_menu", "AXShowMenu"),
    ("pick", "AXPick"),
    ("confirm", "AXConfirm"),
    ("cancel", "AXCancel"),
    ("open", "AXOpen"),
    ("show_alternate_ui", "AXShowAlternateUI"),
    ("show_default_ui", "AXShowDefaultUI"),
];

/// v1 actionKey: without _ and -, lower case, without a leading "ax".
fn action_key(action: &str) -> String {
    let lower: String = action
        .chars()
        .filter(|c| *c != '_' && *c != '-')
        .collect::<String>()
        .to_lowercase();
    lower.strip_prefix("ax").map(str::to_owned).unwrap_or(lower)
}

/// v1 displayedAction.
fn displayed_action(action: &str) -> String {
    let name = action_name(action);
    name.strip_prefix("AX").unwrap_or(&name).to_lowercase()
}

/// v1 validateNamedAction: a click's named action, matched against what the element offers.
fn validate_named_action(
    requested: Option<&Value>,
    row: Option<&DesktopRow>,
) -> Result<Option<String>, Box<ScreenRunError>> {
    let Some(requested) = requested else {
        return Ok(None);
    };
    let name = requested.as_str().unwrap_or("");
    let offered: Vec<String> = row
        .and_then(|r| r.raw_actions.clone().or_else(|| r.actions.clone()))
        .unwrap_or_default();
    let alias = ACTION_TO_AX
        .iter()
        .find(|(key, _)| action_key(key) == action_key(name))
        .map(|(_, ax)| *ax);
    let levels: [Vec<&String>; 4] = [
        offered.iter().filter(|raw| raw.as_str() == name).collect(),
        match alias {
            None => Vec::new(),
            Some(ax) => offered
                .iter()
                .filter(|raw| raw.to_lowercase() == ax.to_lowercase())
                .collect(),
        },
        offered
            .iter()
            .filter(|raw| displayed_action(raw) == name.to_lowercase())
            .collect(),
        offered
            .iter()
            .filter(|raw| action_key(&action_name(raw)) == action_key(name))
            .collect(),
    ];
    let matches: Vec<&String> = levels
        .into_iter()
        .find(|level| !level.is_empty())
        .unwrap_or_default();
    if matches.len() == 1 {
        let found = matches[0];
        let builtin = ACTION_TO_AX
            .iter()
            .find(|(_, ax)| ax.to_lowercase() == found.to_lowercase())
            .map(|(key, _)| (*key).to_owned());
        return Ok(Some(builtin.unwrap_or_else(|| found.clone())));
    }
    let candidates: Vec<&String> = if matches.len() > 1 {
        matches.clone()
    } else {
        offered.iter().collect()
    };
    let list = candidates
        .iter()
        .map(|a| Value::String((*a).clone()).to_string())
        .collect::<Vec<_>>()
        .join(", ");
    let list = if list.is_empty() {
        "none".to_owned()
    } else {
        list
    };
    Err(Box::new(fail(
        "invalid_argument",
        format!(
            "Action {} {} (available actions: {list}).",
            requested,
            if matches.len() > 1 {
                "is ambiguous"
            } else {
                "is not offered"
            }
        ),
    )))
}

/// v1 buildForwardedInput: the driver's arguments for an admitted input.
fn build_forwarded_input(
    method: &str,
    args: &Map<String, Value>,
    bound: &BoundWindow,
    element_token: Option<&str>,
    action: Option<&str>,
) -> Map<String, Value> {
    let target = json!({"kind": "window", "pid": bound.pid, "window_id": bound.window_id});
    // Only a key press may take the driver's foreground escalation, which skips its menu-equivalent
    // lookup and claims nothing about menus; background refusals stay refusals.
    let delivery = if method == "press_key"
        && args.get("delivery_mode").and_then(Value::as_str) == Some("foreground")
        && args.get("send") != Some(&Value::Bool(true))
    {
        "foreground"
    } else {
        "background"
    };
    let mut forwarded = args.clone();
    forwarded.insert("target".into(), target);
    forwarded.insert("delivery_mode".into(), json!(delivery));
    for key in [
        // Only the live-control provider can attest to an active owner lease.
        "owner_input",
        "ownerInput",
        "_input_origin",
        "settle",
        "waitForSettle",
        "fast",
        "foreground",
        "elementRef",
        "send",
        "destructive",
        "verify",
        "replace",
        "targetRef",
        "element_token",
        "pid",
        "window_id",
    ] {
        forwarded.remove(key);
    }
    if (method == "click" || method == "right_click")
        && let Some(Value::Array(modifiers)) = args.get("modifiers")
    {
        let names = |m: &str| match m {
            "cmd" => Some("command"),
            "shift" => Some("shift"),
            "alt" => Some("option"),
            "ctrl" => Some("control"),
            _ => None,
        };
        forwarded.insert(
            "modifier".into(),
            Value::Array(
                modifiers
                    .iter()
                    .map(|m| m.as_str().and_then(names).map_or(Value::Null, |n| json!(n)))
                    .collect(),
            ),
        );
        forwarded.remove("modifiers");
    }
    if method == "press_key"
        && let Some(hold) = args.get("holdMs")
    {
        forwarded.insert("duration_ms".into(), hold.clone());
        forwarded.remove("holdMs");
    }
    if let Some(action) = action {
        forwarded.insert("action".into(), json!(action));
    }
    if let Some(token) = element_token.filter(|t| !t.is_empty()) {
        forwarded.insert("element_token".into(), json!(token));
    }
    if method == "move_cursor" {
        // Window scope is the driver's default when `target: {kind: "window", ...}` is set;
        // sending both `target` and `scope` is rejected by cua-driver with invalid_action_target.
        forwarded.remove("scope");
        forwarded.remove("delivery_mode");
        forwarded.remove("post_action_wait");
        forwarded.remove("element_token");
    }
    if method == "bring_to_front" {
        forwarded.remove("delivery_mode");
        forwarded.remove("target");
        forwarded.insert("pid".into(), json!(bound.pid));
        forwarded.insert("window_id".into(), json!(bound.window_id));
    }
    if method == "launch_app" {
        forwarded.remove("delivery_mode");
        forwarded.remove("target");
        forwarded.insert("bundle_id".into(), json!(bound.app_id));
    }
    if method == "set_value" || method == "right_click" {
        forwarded.remove("target");
        // macOS `cua-driver` `set_value` declares `additionalProperties: false` without
        // `delivery_mode`; Windows/Linux accept `delivery_mode` on `set_value`.
        if method == "set_value"
            && (cfg!(target_os = "macos") || !requests_foreground_delivery(args))
        {
            forwarded.remove("delivery_mode");
        }
        forwarded.insert("pid".into(), json!(bound.pid));
        // DF-201-R1: always forward `bound.window_id` alongside `element_token` so cua-driver's
        // cross-window guard (`conflicting_element_target`) fires instead of silently targeting
        // another window of the same PID.
        forwarded.insert("window_id".into(), json!(bound.window_id));
    }
    forwarded
}

/// Validates opt-in `return_compact_summary` for batch tools (`run_steps` / `run_script`).
pub fn validate_return_compact_summary(
    args: &Map<String, Value>,
) -> Result<Option<bool>, Box<ScreenRunError>> {
    match args.get("return_compact_summary") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(v)) => Ok(Some(*v)),
        Some(_) => Err(Box::new(fail(
            "invalid_argument",
            "return_compact_summary must be a boolean.",
        ))),
    }
}

/// Whether the caller explicitly requested foreground delivery for this input.
pub fn requests_foreground_delivery(args: &Map<String, Value>) -> bool {
    args.get("foreground") == Some(&Value::Bool(true))
        || args.get("headed") == Some(&Value::Bool(true))
        || args.get("delivery_mode").and_then(Value::as_str) == Some("foreground")
}

/// Whether `method` is a pointer click carrying non-empty `modifiers` (e.g. Cmd+click /
/// Shift+click) eligible for automatic foreground promotion under an active window foreground
/// lease (`D017`).
pub fn is_modifier_click(method: &str, args: &Map<String, Value>) -> bool {
    matches!(method, "click" | "right_click")
        && args
            .get("modifiers")
            .and_then(Value::as_array)
            .is_some_and(|m| !m.is_empty())
}

/// Whether `method` accepts `delivery_mode` in the pinned driver schema on this OS.
///
/// Excludes `move_cursor`, `bring_to_front`, `launch_app`, and macOS `set_value` (whose driver
/// schema declares `additionalProperties: false` without `delivery_mode`).
pub fn supports_foreground_delivery_mode(method: &str) -> bool {
    matches!(
        method,
        "click" | "right_click" | "drag" | "scroll" | "type_text" | "press_key"
    ) || (method == "set_value" && !cfg!(target_os = "macos"))
}

/// Apply foreground delivery only after host authorization.
pub fn apply_foreground_delivery(
    method: &str,
    forwarded: &mut Map<String, Value>,
    args: &Map<String, Value>,
    foreground_granted: bool,
    active_foreground_lease: bool,
) {
    let promote_modifier_click = active_foreground_lease && is_modifier_click(method, args);
    if foreground_granted
        && supports_foreground_delivery_mode(method)
        && (forwarded.contains_key("delivery_mode") || method == "set_value")
        && args.get("send") != Some(&Value::Bool(true))
        && (requests_foreground_delivery(args) || promote_modifier_click)
    {
        forwarded.insert("delivery_mode".into(), json!("foreground"));
    }
}

/// The guard view of a bound window (v1 passed the BoundWindow itself).
pub fn guard_bound(bound: &BoundWindow) -> GuardBound<'_> {
    GuardBound {
        app_id: &bound.app_id,
        bundle_id: bound.bundle_id.as_deref(),
        elements_by_token: bound.elements_by_token.as_ref(),
        frames: bound.frames.as_ref(),
        frames_basis: bound.frames_basis,
        window_bounds: bound.window_bounds,
        last_clicked_table_cell: bound.last_clicked_table_cell.as_ref(),
        strict_input_guards: bound.strict_input_guards,
        clipboard_owned_by_cell: false,
    }
}

fn guard_error(error: GuardInputError) -> Box<ScreenRunError> {
    Box::new(match error {
        GuardInputError::InvalidArgument => fail("invalid_argument", OBSERVE_AND_RETRY),
        GuardInputError::StaleReference => fail("stale_reference", OBSERVE_AND_RETRY),
    })
}

/// v1's resolveToken(element, bound): the driver token behind an element ref of the bound
/// window's latest observation, or None.
pub type ResolveToken<'a> = dyn Fn(&Map<String, Value>, &BoundWindow) -> Option<String> + 'a;

/// What v1 prepareDesktopInput answers for an admitted input.
#[derive(Debug, Clone)]
pub struct PreparedInput {
    pub forwarded: Map<String, Value>,
    pub element_token: Option<String>,
    pub acted_row: Option<DesktopRow>,
    pub admission: Admission,
}

/// The pinned driver's version and the first that supports held keys (v1's driver argument).
#[derive(Debug, Clone, Copy)]
pub struct DriverVersions<'a> {
    pub version: &'a str,
    pub minimum_version: Option<&'a str>,
}

impl Default for DriverVersions<'_> {
    fn default() -> Self {
        Self {
            version: crate::cua::pin::DRIVER_VERSION,
            minimum_version: KEY_HOLD_DRIVER_VERSION,
        }
    }
}

#[cfg(test)]
mod prepare_tests;

#[cfg(test)]
mod settle_planning_tests;
