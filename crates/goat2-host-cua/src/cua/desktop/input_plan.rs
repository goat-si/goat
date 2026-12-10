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
    let input = build_guard_input("invoke_menu", args, &guard, None, |_| None)
        .expect("menu input has no drag endpoints");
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
mod tests {
    use super::*;

    fn bound() -> BoundWindow {
        BoundWindow::new(json!({"id":"target"}), 42, 7, "org.example.Editor".into())
    }

    #[test]
    fn menu_path_validation() {
        for path in [
            json!([]),
            json!([""]),
            json!(["  "]),
            json!([12]),
            json!(vec!["x"; 17]),
        ] {
            let args = json!({"path":path}).as_object().unwrap().clone();
            let error = validate_menu_input(&args, &mut bound(), None).unwrap_err();
            assert_eq!(error.code, "invalid_argument");
            assert_eq!(
                error.next_step,
                "Name the menu path, such as ['File', 'Open…']."
            );
        }
        let args = json!({"path":["File", "Open…"]})
            .as_object()
            .unwrap()
            .clone();
        assert_eq!(
            validate_menu_input(&args, &mut bound(), None).unwrap(),
            ["File", "Open…"]
        );
    }

    #[test]
    fn menu_goto_sheet_trigger_is_recorded_only_with_tracker() {
        let args = json!({"path":["Go", "Go to Folder…"]})
            .as_object()
            .unwrap()
            .clone();
        let mut bound = bound();
        let mut tracker = CellWindowTracker::default();
        validate_menu_input(&args, &mut bound, Some(&mut tracker)).unwrap();
        assert_eq!(
            bound
                .sheet_trigger
                .as_ref()
                .unwrap()
                .lock()
                .unwrap()
                .target_id,
            "target"
        );
        let other = json!({"path":["File", "Open"]})
            .as_object()
            .unwrap()
            .clone();
        validate_menu_input(&other, &mut bound, Some(&mut tracker)).unwrap();
        assert!(bound.sheet_trigger.is_none());
    }
}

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

/// Apply foreground delivery only after host authorization.
pub fn apply_foreground_delivery(
    method: &str,
    forwarded: &mut Map<String, Value>,
    args: &Map<String, Value>,
    foreground_granted: bool,
    active_foreground_lease: bool,
) {
    let set_value_supports_delivery = !cfg!(target_os = "macos");
    let promote_modifier_click = active_foreground_lease && is_modifier_click(method, args);
    if foreground_granted
        && INPUT_METHODS.contains(&method)
        && method != "move_cursor"
        && (forwarded.contains_key("delivery_mode")
            || (method == "set_value" && set_value_supports_delivery))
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

/// v1 compareSemverVersions over parseSemver (@goat/shared/semver): None when either is not
/// MAJOR.MINOR.PATCH with an optional -prerelease; a release outranks its prereleases, which
/// compare by dot-separated identifiers (numeric ones as numbers, below text ones).
fn semver_cmp(a: &str, b: &str) -> Option<std::cmp::Ordering> {
    use std::cmp::Ordering;
    fn parse(v: &str) -> Option<([u64; 3], Option<Vec<String>>)> {
        let v = v.split('+').next()?;
        let (core, pre) = match v.split_once('-') {
            Some((core, pre)) => (core, Some(pre.split('.').map(str::to_owned).collect())),
            None => (v, None),
        };
        let mut parts = core.split('.');
        let mut out = [0u64; 3];
        for slot in &mut out {
            let part = parts.next()?;
            if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            *slot = part.parse().ok()?;
        }
        parts.next().is_none().then_some((out, pre))
    }
    let (a_core, a_pre) = parse(a)?;
    let (b_core, b_pre) = parse(b)?;
    Some(a_core.cmp(&b_core).then_with(|| match (a_pre, b_pre) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(a), Some(b)) => {
            for (x, y) in a.iter().zip(b.iter()) {
                let order = match (x.parse::<u64>(), y.parse::<u64>()) {
                    (Ok(x), Ok(y)) => x.cmp(&y),
                    (Ok(_), Err(_)) => Ordering::Less,
                    (Err(_), Ok(_)) => Ordering::Greater,
                    (Err(_), Err(_)) => x.cmp(y),
                };
                if order != Ordering::Equal {
                    return order;
                }
            }
            a.len().cmp(&b.len())
        }
    }))
}

/// v1 prepareDesktopInput (DesktopInputPlan.ts:290-372): check, admit and record one input and
/// build its driver arguments.
pub fn prepare_desktop_input(
    method: &str,
    args: &Map<String, Value>,
    bound: &mut BoundWindow,
    resolve_token: &ResolveToken<'_>,
    tracker: Option<&mut CellWindowTracker>,
    driver: DriverVersions<'_>,
) -> Result<PreparedInput, Box<ScreenRunError>> {
    let clipboard_owned_by_cell = tracker.as_ref().is_some_and(|t| t.clipboard.grants_paste());
    if !INPUT_METHODS.contains(&method) {
        return Err(Box::new(fail("unsupported", OBSERVE_AND_RETRY)));
    }
    if (method == "click" || method == "right_click")
        && let Some(modifiers) = args.get("modifiers")
        && !modifiers.as_array().is_some_and(|m| {
            m.iter().all(|m| {
                m.as_str()
                    .is_some_and(|m| ["cmd", "shift", "alt", "ctrl"].contains(&m))
            })
        })
    {
        return Err(Box::new(fail(
            "invalid_argument",
            "modifiers must contain only cmd, shift, alt or ctrl.",
        )));
    }
    if method == "type_text"
        && let Some(budget) = args.get("type_budget_ms")
        && !budget.is_null()
    {
        let valid = budget.as_u64().is_some_and(|ms| ms >= 1);
        if !valid {
            return Err(Box::new(fail(
                "invalid_argument",
                "type_budget_ms must be a positive integer (>= 1).",
            )));
        }
    }
    if matches!(method, "press_key" | "type_text")
        && let Some(guard) = args.get("guard_affirmative_submit")
        && !guard.is_null()
        && !guard.is_boolean()
    {
        return Err(Box::new(fail(
            "invalid_argument",
            "guard_affirmative_submit must be a boolean.",
        )));
    }
    if method == "press_key"
        && let Some(hold) = args.get("holdMs")
    {
        let valid = hold
            .as_f64()
            .is_some_and(|h| h.fract() == 0.0 && (0.0..=30000.0).contains(&h));
        if !valid {
            return Err(Box::new(fail(
                "invalid_argument",
                "holdMs must be an integer from 0 to 30000.",
            )));
        }
        let supported = driver
            .minimum_version
            .and_then(|min| semver_cmp(driver.version, min))
            .is_some_and(|order| order != std::cmp::Ordering::Less);
        if !supported {
            return Err(Box::new(fail(
                "unsupported",
                format!(
                    "Held keys require a driver with duration_ms support; the pinned driver is {}.",
                    driver.version
                ),
            )));
        }
    }
    let element = args.get("elementRef").and_then(Value::as_object);
    if method == "set_value" && element.is_none() {
        return Err(Box::new(fail("invalid_argument", OBSERVE_AND_RETRY)));
    }
    let mut element_token = None;
    if let Some(element) = element {
        element_token = resolve_token(element, bound).filter(|t| !t.is_empty());
        if element_token.is_none() {
            return Err(Box::new(fail("stale_reference", OBSERVE_AND_RETRY)));
        }
    }
    let acted_row = element_token.as_deref().and_then(|token| {
        bound
            .rows
            .as_ref()?
            .iter()
            .find(|r| r.driver_token == token)
            .cloned()
    });
    let action = if method == "click" || method == "right_click" {
        validate_named_action(args.get("action"), acted_row.as_ref())?
    } else {
        None
    };
    let admission = {
        let view = GuardBound {
            clipboard_owned_by_cell,
            ..guard_bound(bound)
        };
        let input = build_guard_input(method, args, &view, element_token.as_deref(), |el| {
            resolve_token(el, bound)
        })
        .map_err(guard_error)?;
        admit_desktop_input(&input)
    };
    if let Some(refused) = admission.refused.clone() {
        return Err(Box::new(refused));
    }
    note_admitted_input(bound, method, args, tracker);
    Ok(PreparedInput {
        forwarded: build_forwarded_input(
            method,
            args,
            bound,
            element_token.as_deref(),
            action.as_deref(),
        ),
        element_token,
        acted_row,
        admission,
    })
}

/// v1 inspectBatchMember (DesktopInputPlan.ts:390-430): one batch member checked as its call would
/// be, without recording anything; Ok holds the guard facts the batch preflight reads.
pub fn inspect_batch_member(
    method: &str,
    args: &Map<String, Value>,
    bound: Option<&BoundWindow>,
    is_mac: bool,
    resolve_token: &ResolveToken<'_>,
) -> Result<BatchMember, Box<ScreenRunError>> {
    let Some(bound) = bound else {
        return Err(Box::new(fail("stale_reference", OBSERVE_AND_RETRY)));
    };
    // v1 ran the member's own checks on the live window but threw away what they recorded;
    // a copy keeps the bound window as it was.
    let mut scratch = bound.clone();
    if method == "invoke_menu" {
        validate_menu_input(args, &mut scratch, None)?;
    } else if method == "select_text" {
        select_text_args(args, &scratch, |el, b| resolve_token(el, b)).map_err(Box::new)?;
    } else if INPUT_METHODS.contains(&method) {
        prepare_desktop_input(
            method,
            args,
            &mut scratch,
            resolve_token,
            None,
            DriverVersions::default(),
        )?;
    }
    let element = args.get("elementRef").and_then(Value::as_object);
    let element_token = element.and_then(|el| resolve_token(el, bound).filter(|t| !t.is_empty()));
    if element.is_some() && element_token.is_none() {
        return Err(Box::new(fail("stale_reference", OBSERVE_AND_RETRY)));
    }
    let view = guard_bound(bound);
    let input = build_guard_input(method, args, &view, element_token.as_deref(), |el| {
        resolve_token(el, bound)
    })
    .map_err(guard_error)?;
    let (guard_element, placed, window_bounds) =
        (input.element.cloned(), input.placed, input.window_bounds);
    let mut forwarded = Map::new();
    if let Some(token) = &element_token {
        forwarded.insert("element_token".into(), json!(token));
    }
    let resolve = |el: &Map<String, Value>| resolve_token(el, bound);
    let state = pointer_state_for(bound, is_mac, &resolve);
    apply_desktop_pointer_args(method, args, &mut forwarded, &state)?;
    Ok(BatchMember {
        method: method.to_owned(),
        args: args.clone(),
        element_token,
        element: guard_element,
        placed,
        window_bounds,
    })
}

/// The guard facts of one admitted batch member (v1 returned guardInput.input).
#[derive(Debug, Clone)]
pub struct BatchMember {
    pub method: String,
    pub args: Map<String, Value>,
    pub element_token: Option<String>,
    pub element: Option<GuardElement>,
    pub placed: Option<Placed>,
    pub window_bounds: Option<Rect>,
}

/// v1 pointerStateFor (DesktopTargetPoints.ts:142-162).
pub fn pointer_state_for<'a>(
    bound: &'a BoundWindow,
    is_mac: bool,
    resolve_token: &'a dyn Fn(&Map<String, Value>) -> Option<String>,
) -> PointResolutionState<'a> {
    PointResolutionState {
        is_mac,
        points_stale: bound.points_stale,
        frames: bound.frames.as_ref(),
        frames_basis: bound.frames_basis,
        window_bounds: bound.window_bounds,
        screenshots: Some(&bound.screenshots),
        latest_screenshot: bound.latest_screenshot.as_ref(),
        resolve_token,
    }
}

#[cfg(test)]
mod prepare_tests {
    use super::*;

    fn bound() -> BoundWindow {
        let mut b = BoundWindow::new(
            json!({"id": "target", "kind": "app", "environmentId": "env", "runId": "r", "turnId": "t", "generation": 0}),
            42,
            7,
            "org.example.Editor".into(),
        );
        b.control_id = "control".into();
        b
    }

    fn plan(
        method: &str,
        args: Value,
        version: &str,
    ) -> Result<PreparedInput, Box<ScreenRunError>> {
        let mut b = bound();
        prepare_desktop_input(
            method,
            args.as_object().unwrap(),
            &mut b,
            &|_, _| None,
            None,
            DriverVersions {
                version,
                minimum_version: Some("0.38.0-goat.16"),
            },
        )
    }

    // v1 DesktopTargetHost.inputOptions.test.ts:125-162
    #[test]
    fn held_keys_forward_duration_only_at_or_above_the_minimum_driver_version() {
        for version in ["0.38.0-goat.15", "0.38.0-goat.9", "not-a-version"] {
            let error = plan("press_key", json!({"key": "a", "holdMs": 123}), version).unwrap_err();
            assert_eq!(error.code, "unsupported", "{version}");
            assert!(!error.effect_started, "{version}");
        }
        for version in [
            "0.38.0-goat.16",
            "0.38.0-goat.17",
            "0.38.0-goat.20",
            "0.38.0-goat.100",
        ] {
            let forwarded = plan("press_key", json!({"key": "a", "holdMs": 123}), version)
                .unwrap()
                .forwarded;
            assert_eq!(forwarded["key"], "a", "{version}");
            assert_eq!(forwarded["duration_ms"], 123, "{version}");
            assert!(!forwarded.contains_key("holdMs"), "{version}");
        }
    }

    // v1 DesktopTargetHost.inputOptions.test.ts:301-336
    #[test]
    fn only_press_key_forwards_an_explicit_foreground_delivery() {
        let forwarded =
            |method: &str, args: Value| plan(method, args, "0.38.0-goat.16").unwrap().forwarded;
        assert_eq!(
            forwarded(
                "press_key",
                json!({"key": "a", "delivery_mode": "foreground"})
            )["delivery_mode"],
            "foreground"
        );
        let held = forwarded(
            "press_key",
            json!({"key": "a", "holdMs": 50, "delivery_mode": "foreground"}),
        );
        assert_eq!(held["duration_ms"], 50);
        assert_eq!(held["delivery_mode"], "foreground");
        for (method, args) in [
            ("press_key", json!({"key": "a"})),
            ("press_key", json!({"key": "a", "delivery_mode": "bogus"})),
            (
                "press_key",
                json!({"key": "a", "send": true, "delivery_mode": "foreground"}),
            ),
            (
                "click",
                json!({"x": 1, "y": 1, "delivery_mode": "foreground"}),
            ),
        ] {
            assert_eq!(
                forwarded(method, args.clone())["delivery_mode"],
                "background",
                "{method} {args}"
            );
        }
    }

    // The pinned driver supports no held keys (v1 KEY_HOLD_DRIVER_VERSION undefined).
    #[test]
    fn the_pinned_driver_refuses_held_keys() {
        let mut b = bound();
        let error = prepare_desktop_input(
            "press_key",
            json!({"key": "a", "holdMs": 10}).as_object().unwrap(),
            &mut b,
            &|_, _| None,
            None,
            DriverVersions::default(),
        )
        .unwrap_err();
        assert_eq!(error.code, "unsupported");
    }

    #[test]
    fn named_actions_resolve_exact_alias_and_displayed_names() {
        let row = |actions: &[&str]| DesktopRow {
            raw_actions: Some(actions.iter().map(|a| (*a).to_owned()).collect()),
            ..DesktopRow::default()
        };
        let r = row(&[
            "AXPress",
            "Name:Move Next\nTarget:one",
            "Name:Move Next\nTarget:two",
        ]);
        assert_eq!(
            validate_named_action(Some(&json!("press")), Some(&r))
                .unwrap()
                .as_deref(),
            Some("press")
        );
        assert_eq!(
            validate_named_action(Some(&json!("AXPress")), Some(&r))
                .unwrap()
                .as_deref(),
            Some("press")
        );
        let ambiguous = validate_named_action(Some(&json!("move next")), Some(&r)).unwrap_err();
        assert!(ambiguous.next_step.is_empty() || !ambiguous.code.is_empty());
        assert_eq!(ambiguous.code, "invalid_argument");
        let missing = validate_named_action(Some(&json!("open")), Some(&r)).unwrap_err();
        assert_eq!(missing.code, "invalid_argument");
        assert_eq!(validate_named_action(None, Some(&r)).unwrap(), None);
    }
}

#[cfg(test)]
mod settle_planning_tests {
    use super::*;
    #[test]
    fn wait_is_disabled_by_default_unless_verify_or_settle_requested() {
        for args in [
            json!({}),
            json!({"verify":false}),
            json!({"fast":true}),
            json!({"waitForSettle":false}),
        ] {
            assert_eq!(
                without_window_watch("click", &Map::new(), args.as_object().unwrap())["post_action_wait"],
                "none"
            );
        }
        for args in [
            json!({"verify":true,"fast":true}),
            json!({"settle":true,"fast":true}),
            json!({"waitForSettle":{},"fast":true}),
            json!({"waitForSettle":true}),
        ] {
            assert!(
                !without_window_watch("click", &Map::new(), args.as_object().unwrap())
                    .contains_key("post_action_wait")
            );
        }
        assert_eq!(
            without_window_watch(
                "click",
                &Map::new(),
                json!({"fast":true,"post_action_wait":"default"})
                    .as_object()
                    .unwrap()
            )["post_action_wait"],
            "default"
        );
        assert!(
            !without_window_watch("move_cursor", &Map::new(), &Map::new())
                .contains_key("post_action_wait")
        );
    }
    #[test]
    fn hover_scope_and_foreground_grant() {
        let bound = BoundWindow::new(json!({}), 42, 7, "app".into());
        let args = json!({"scope":"desktop","fast":true,"settle":true,"foreground":true,"waitForSettle":true});
        let mut f = build_forwarded_input(
            "move_cursor",
            args.as_object().unwrap(),
            &bound,
            Some("tok-1"),
            None,
        );
        assert_eq!(f["target"]["kind"], "window");
        assert_eq!(f["target"]["window_id"], 7);
        for key in [
            "scope",
            "fast",
            "settle",
            "foreground",
            "waitForSettle",
            "delivery_mode",
            "post_action_wait",
            "element_token",
        ] {
            assert!(!f.contains_key(key), "unexpected move_cursor key: {key}");
        }
        apply_foreground_delivery(
            "move_cursor",
            &mut f,
            args.as_object().unwrap(),
            true,
            false,
        );
        assert!(!f.contains_key("delivery_mode"));
        let mut f = build_forwarded_input("click", args.as_object().unwrap(), &bound, None, None);
        assert!(requests_foreground_delivery(args.as_object().unwrap()));
        apply_foreground_delivery("click", &mut f, args.as_object().unwrap(), false, false);
        assert_eq!(f["delivery_mode"], "background");
        apply_foreground_delivery("click", &mut f, args.as_object().unwrap(), true, false);
        assert_eq!(f["delivery_mode"], "foreground");
    }

    #[test]
    fn input_plan_promotes_modifier_click_under_active_foreground_lease() {
        let bound = BoundWindow::new(json!({}), 42, 7, "com.apple.finder".into());
        let mod_click = json!({"x": 10, "y": 20, "modifiers": ["cmd"]});
        let mod_obj = mod_click.as_object().unwrap();
        assert!(is_modifier_click("click", mod_obj));
        assert!(is_modifier_click("right_click", mod_obj));
        assert!(!is_modifier_click("press_key", mod_obj));

        // Without active foreground lease -> stays background.
        let mut f = build_forwarded_input("click", mod_obj, &bound, None, None);
        apply_foreground_delivery("click", &mut f, mod_obj, true, false);
        assert_eq!(f["delivery_mode"], "background");

        // With active lease but without foreground grant -> stays background.
        apply_foreground_delivery("click", &mut f, mod_obj, false, true);
        assert_eq!(f["delivery_mode"], "background");

        // With active lease + foreground grant -> promoted to foreground for click & right_click.
        apply_foreground_delivery("click", &mut f, mod_obj, true, true);
        assert_eq!(f["delivery_mode"], "foreground");

        let mut rc = build_forwarded_input("right_click", mod_obj, &bound, None, None);
        apply_foreground_delivery("right_click", &mut rc, mod_obj, true, true);
        assert_eq!(rc["delivery_mode"], "foreground");

        // Plain click (no modifiers or empty modifiers) stays background even under active lease.
        let plain = json!({"x": 10, "y": 20});
        let mut pf = build_forwarded_input("click", plain.as_object().unwrap(), &bound, None, None);
        apply_foreground_delivery("click", &mut pf, plain.as_object().unwrap(), true, true);
        assert_eq!(pf["delivery_mode"], "background");

        let empty_mods = json!({"x": 10, "y": 20, "modifiers": []});
        let mut ef =
            build_forwarded_input("click", empty_mods.as_object().unwrap(), &bound, None, None);
        apply_foreground_delivery(
            "click",
            &mut ef,
            empty_mods.as_object().unwrap(),
            true,
            true,
        );
        assert_eq!(ef["delivery_mode"], "background");

        // `send: true` is never promoted to foreground.
        let send_click = json!({"x": 10, "y": 20, "modifiers": ["cmd"], "send": true});
        let mut sf =
            build_forwarded_input("click", send_click.as_object().unwrap(), &bound, None, None);
        apply_foreground_delivery(
            "click",
            &mut sf,
            send_click.as_object().unwrap(),
            true,
            true,
        );
        assert_eq!(sf["delivery_mode"], "background");
    }

    #[test]
    fn bring_to_front_omits_target_and_set_value_preserves_foreground_delivery_mode() {
        let bound = BoundWindow::new(json!({}), 42, 7, "com.apple.TextEdit".into());
        let front = build_forwarded_input("bring_to_front", &Map::new(), &bound, None, None);
        assert!(
            !front.contains_key("target"),
            "bring_to_front must omit target: {front:?}"
        );
        assert!(!front.contains_key("delivery_mode"));
        assert_eq!(front["pid"], 42);
        assert_eq!(front["window_id"], 7);

        // set_value without foreground keeps delivery_mode absent (respects driver schema)
        let plain_args = json!({"value": "hello"});
        let plain_sv = build_forwarded_input(
            "set_value",
            plain_args.as_object().unwrap(),
            &bound,
            Some("tok-1"),
            None,
        );
        assert!(!plain_sv.contains_key("target"));
        assert!(!plain_sv.contains_key("delivery_mode"));

        // set_value with foreground: true preserves delivery_mode: "foreground" on platforms whose
        // cua-driver schema accepts it (Windows/Linux), and omits it on macOS where set_value has
        // additionalProperties: false without delivery_mode (DF-207 / B4).
        let fg_args = json!({"value": "hello", "foreground": true});
        let mut fg_sv = build_forwarded_input(
            "set_value",
            fg_args.as_object().unwrap(),
            &bound,
            Some("tok-1"),
            None,
        );
        apply_foreground_delivery(
            "set_value",
            &mut fg_sv,
            fg_args.as_object().unwrap(),
            true,
            false,
        );
        if cfg!(target_os = "macos") {
            assert!(
                !fg_sv.contains_key("delivery_mode"),
                "macOS set_value schema rejects delivery_mode: {fg_sv:?}"
            );
        } else {
            assert_eq!(fg_sv["delivery_mode"], "foreground");
        }
    }

    #[test]
    fn set_value_and_right_click_always_forward_window_id_with_element_token() {
        let mut bound = BoundWindow::new(json!({}), 42, 7002, "com.apple.TextEdit".into());
        bound.target_id = "win-2".into();
        bound.control_id = "control".into();

        let sv_args = json!({"value": "hello win 2"});
        let sv = build_forwarded_input(
            "set_value",
            sv_args.as_object().unwrap(),
            &bound,
            Some("tok-win2-textarea"),
            None,
        );
        assert_eq!(sv["pid"], 42);
        assert_eq!(sv["element_token"], "tok-win2-textarea");
        assert_eq!(
            sv.get("window_id"),
            Some(&json!(7002)),
            "DF-201-R1: set_value must always forward bound.window_id alongside element_token: {sv:?}"
        );

        let rc_args = json!({});
        let rc = build_forwarded_input(
            "right_click",
            rc_args.as_object().unwrap(),
            &bound,
            Some("tok-win2-textarea"),
            None,
        );
        assert_eq!(rc["pid"], 42);
        assert_eq!(rc["element_token"], "tok-win2-textarea");
        assert_eq!(
            rc.get("window_id"),
            Some(&json!(7002)),
            "DF-201-R1: right_click must always forward bound.window_id alongside element_token: {rc:?}"
        );

        let prep_args = json!({"elementRef": {"id": 1}, "value": "hello win 2"});
        let prepared = prepare_desktop_input(
            "set_value",
            prep_args.as_object().unwrap(),
            &mut bound,
            &|_, _| Some("tok-win2-textarea".into()),
            None,
            DriverVersions::default(),
        )
        .expect("prepare_desktop_input for set_value");
        assert_eq!(prepared.forwarded["pid"], 42);
        assert_eq!(prepared.forwarded["element_token"], "tok-win2-textarea");
        assert_eq!(
            prepared.forwarded.get("window_id"),
            Some(&json!(7002)),
            "DF-201-R1: prepared set_value must always include window_id: {:?}",
            prepared.forwarded
        );
    }
}
