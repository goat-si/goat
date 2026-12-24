//! Which steps may join a batch, and how each one is checked and prepared before any is sent.

use super::super::stale_relocation::anchor_of;
use super::*;
use crate::cua::desktop::ax_text::is_secure_ax_role_or_subrole;
use crate::cua::desktop::element_recovery::ElementFingerprint;
use crate::cua::desktop::guards::shortcuts::{HostOs, destructive_action_on};
use crate::cua::desktop::guards::{GuardElement, is_copy_action, is_paste_action};
use crate::cua::desktop::input_plan::is_modifier_click;
use crate::cua::desktop::selection_extras::select_text_args;

/// Arguments a mouse, text or menu step may carry. Any other one sends the group one by one.
const STEP_ARGS: &[(&str, &[&str])] = &[
    (
        "click",
        &["elementRef", "count", "modifiers", "action", "send"],
    ),
    (
        "right_click",
        &["elementRef", "count", "modifiers", "action", "send"],
    ),
    ("type_text", &["elementRef", "text", "replace", "send"]),
    ("set_value", &["elementRef", "value"]),
    (
        "scroll",
        &["elementRef", "direction", "amount", "scrollCenter"],
    ),
    ("invoke_menu", &["path", "send"]),
    (
        "select_text",
        &[
            "elementRef",
            "text",
            "occurrence",
            "prefix",
            "suffix",
            "selection",
        ],
    ),
];

/// Arguments that keep a key press out of a batch.
const KEY_ARGS_ALONE: &[&str] = &[
    "selector",
    "x",
    "y",
    "point",
    "holdMs",
    "hold_ms",
    "duration_ms",
];

/// The driver tool of a method on the closed batch list.
pub(in crate::cua::engine) fn batch_tool(method: AppMethod) -> Option<&'static str> {
    Some(match method {
        AppMethod::Click => "click",
        AppMethod::RightClick => "right_click",
        AppMethod::TypeText => "type_text",
        AppMethod::SetValue => "set_value",
        AppMethod::PressKey => "press_key",
        AppMethod::Scroll => "scroll",
        AppMethod::InvokeMenu => "invoke_menu",
        AppMethod::SelectText => "select_text",
        _ => return None,
    })
}

/// Why a step stays out of a batch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::cua::engine) enum Exclusion {
    /// A security rule: app.batch refuses the whole batch, and a Promise.all group goes one by one,
    /// where the call's own guards decide.
    Unsafe(UnsafeStep),
    /// The step needs what only a call of its own does.
    OneByOne,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::cua::engine) enum UnsafeStep {
    Method,
    Foreground,
    Destructive,
    Clipboard,
    SecureField,
}

impl UnsafeStep {
    pub(in crate::cua::engine) fn refusal(self) -> AppError {
        match self {
            Self::Method => not_sent(
                "invalid_argument",
                "app.batch takes click, right_click, type, setValue, press, scroll, menu and selectText steps only; nothing was sent.",
                "Run this step as a call of its own.",
            ),
            Self::Foreground => not_sent(
                "invalid_argument",
                "app.batch steps stay in the background; nothing was sent.",
                "Call app.bringToFront(), act with single calls, then app.endForeground().",
            ),
            Self::Destructive => not_sent(
                "permission_denied",
                "A shortcut that can quit or switch apps, log out, lock or shut down never runs in a batch; nothing was sent.",
                "Run it alone with app.press(key, target, { destructive: true }), only if the person asked for that action.",
            ),
            Self::Clipboard => not_sent(
                "permission_denied",
                "Copy, cut and paste never run in a batch; nothing was sent.",
                "Put text in with a type or setValue step, or copy and paste with single calls.",
            ),
            Self::SecureField => not_sent(
                "secure_field",
                "A batch step targets a password or other secure field; nothing was sent.",
                "Fill an agreed secret with app.fillSecret, or ask the person to finish that field.",
            ),
        }
    }
}

/// Judges one step by its tool, arguments and target, without looking at the other steps.
pub(in crate::cua::engine) fn exclusion_of(
    method: AppMethod,
    args: &Map<String, Value>,
    element: Option<&GuardElement>,
    foreground_lease: bool,
) -> Option<Exclusion> {
    let Some(tool) = batch_tool(method) else {
        return Some(Exclusion::Unsafe(UnsafeStep::Method));
    };
    if requests_foreground_delivery(args) || (foreground_lease && is_modifier_click(tool, args)) {
        return Some(Exclusion::Unsafe(UnsafeStep::Foreground));
    }
    if tool == "press_key"
        && (args.get("destructive") == Some(&Value::Bool(true))
            || destructive_action_on(HostOs::current(), args).is_some())
    {
        return Some(Exclusion::Unsafe(UnsafeStep::Destructive));
    }
    if is_paste_action(tool, args, element, None) || is_copy_action(tool, args, element) {
        return Some(Exclusion::Unsafe(UnsafeStep::Clipboard));
    }
    if element.is_some_and(|e| is_secure_ax_role_or_subrole(&e.role, Some(&e.subrole))) {
        return Some(Exclusion::Unsafe(UnsafeStep::SecureField));
    }
    let given = |key: &str| args.get(key).is_some_and(|v| !v.is_null());
    let asks_for_more = args.get("verify") == Some(&Value::Bool(true))
        || args.get("settle") == Some(&Value::Bool(true))
        || (given("waitForSettle") && args.get("waitForSettle") != Some(&Value::Bool(false)));
    let known = if tool == "press_key" {
        !KEY_ARGS_ALONE.iter().any(|key| args.contains_key(*key))
            && !args
                .get("key")
                .and_then(Value::as_str)
                .is_some_and(is_run_steps_rewritten_press_key)
    } else {
        STEP_ARGS
            .iter()
            .find(|(name, _)| *name == tool)
            .is_some_and(|(_, allowed)| args.keys().all(|key| allowed.contains(&key.as_str())))
    };
    (asks_for_more || !known).then_some(Exclusion::OneByOne)
}

/// A batch member's own arguments, without the cell's group marker.
pub(in crate::cua::engine) fn step_args(raw: &Value) -> Map<String, Value> {
    let mut args = raw.as_object().cloned().unwrap_or_default();
    args.remove("batch");
    args.remove("targetRef");
    args
}

/// Resolves a cell's element reference against the read it came from.
pub(in crate::cua::engine) fn resolve_ref(
    index: Option<&crate::cua::desktop::observations::ObservationIndex>,
    element: &Map<String, Value>,
    bound: &BoundWindow,
) -> Option<String> {
    let text = |key: &str| {
        element
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned()
    };
    let element = crate::cua::desktop::observations::ElementRef {
        id: text("id"),
        target_id: text("targetId"),
        observation_id: text("observationId"),
        surface_generation: element.get("surfaceGeneration").and_then(Value::as_u64)?,
    };
    if element.target_id != bound.target_id || element.surface_generation != bound.epoch {
        return None;
    }
    index?.resolve_element(&element).map(str::to_owned)
}

/// One checked step, ready to send.
pub(in crate::cua::engine) struct PlannedStep {
    pub(super) method: AppMethod,
    pub(super) tool: &'static str,
    /// The arguments as a run_steps step carries them: flat pid and window_id, no typed target.
    pub(super) step_args: Map<String, Value>,
    /// The arguments as a call of its own carries them.
    pub(super) call_args: Map<String, Value>,
    pub(super) window_point: Option<(f64, f64)>,
    /// Whether the table cell clicked before is no longer the target once this step has the focus.
    pub(super) clears_clicked_cell: bool,
    /// Whether the step may ride in run_steps.
    pub(super) joins_run_steps: bool,
    pub(super) element: Option<(String, Option<ElementFingerprint>)>,
}

/// Whether the driver may look this element up again by role and name on its own. Inside run_steps
/// it does so for a stale token when one element matches, and with a repeated or missing name the one
/// that is left can be another row's control.
fn named_once(bound: &BoundWindow, token: &str) -> bool {
    let Some(rows) = bound.full_rows.as_deref() else {
        return false;
    };
    let current = bound.rows.as_deref().unwrap_or(rows);
    let Some(row) = current.iter().find(|row| row.driver_token == token) else {
        return false;
    };
    let name = row.name.trim();
    !name.is_empty()
        && rows
            .iter()
            .filter(|other| {
                other.role.eq_ignore_ascii_case(&row.role)
                    && other.name.trim().eq_ignore_ascii_case(name)
            })
            .count()
            == 1
}

/// How a step's element can be found again. A read that left rows out cannot say that the element was
/// the only one of its kind, so an element of such a read is never looked for.
fn batch_fingerprint(
    bound: &BoundWindow,
    token: &str,
    anchor: Option<crate::cua::desktop::element_recovery::SpatialAnchor>,
) -> Option<ElementFingerprint> {
    bound.full_rows.as_ref()?;
    CuaAppEngine::capture_element_fingerprint(bound, Some(token), anchor)
}

/// Checks one step on bound (a scratch copy while planning, the live window when it is about to be
/// sent) and builds its driver arguments, or says why a call of its own would be refused too.
pub(in crate::cua::engine) fn prepare_step(
    method: AppMethod,
    raw: &Value,
    bound: &mut BoundWindow,
    index: Option<&crate::cua::desktop::observations::ObservationIndex>,
    tracker: Option<&mut CellWindowTracker>,
    driver_version: &str,
) -> Result<PlannedStep, AppError> {
    let tool = batch_tool(method).ok_or_else(|| UnsafeStep::Method.refusal())?;
    let refused = |error: Box<ScreenRunError>| app_error(&error);
    let args = step_args(raw);
    let resolve = |el: &Map<String, Value>, b: &BoundWindow| resolve_ref(index, el, b);
    let flat = |mut args: Map<String, Value>, bound: &BoundWindow| {
        args.remove("target");
        args.remove("scope");
        args.insert("pid".into(), json!(bound.pid));
        args.insert("window_id".into(), json!(bound.window_id));
        args
    };
    match tool {
        "invoke_menu" => {
            let path = validate_menu_input(&args, bound, tracker).map_err(refused)?;
            let call_args = flat(Map::from_iter([("path".to_owned(), json!(path))]), bound);
            Ok(PlannedStep {
                method,
                tool,
                step_args: Map::new(),
                call_args,
                window_point: None,
                clears_clicked_cell: false,
                joins_run_steps: false,
                element: None,
            })
        }
        "select_text" => {
            let call_args = select_text_args(&args, bound, resolve).map_err(|e| app_error(&e))?;
            let token = call_args
                .get("element_token")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    app_error(&fail(
                        "stale_reference",
                        crate::cua::screen_error::OBSERVE_AND_RETRY,
                    ))
                })?
                .to_owned();
            let fingerprint = batch_fingerprint(bound, &token, anchor_of(&args));
            Ok(PlannedStep {
                method,
                tool,
                step_args: Map::new(),
                call_args,
                window_point: None,
                clears_clicked_cell: false,
                joins_run_steps: false,
                element: Some((token, fingerprint)),
            })
        }
        _ => {
            let (normalized, forwarding) =
                normalize_input_forwarding(tool, &args).map_err(refused)?;
            let prepared = prepare_desktop_input(
                tool,
                &normalized,
                bound,
                &resolve,
                tracker,
                driver_versions_for_input(driver_version),
            )
            .map_err(refused)?;
            if prepared.admission.copies_clipboard || prepared.admission.pastes_cell_clipboard {
                return Err(UnsafeStep::Clipboard.refusal());
            }
            let mut call_args = if cfg!(target_os = "macos") {
                without_window_watch(tool, &prepared.forwarded, &args)
            } else {
                prepared.forwarded
            };
            apply_input_forwarding(tool, &forwarding, &mut call_args);
            let window_point = {
                let bound: &BoundWindow = bound;
                let token_of = |el: &Map<String, Value>| resolve(el, bound);
                let state = pointer_state_for(bound, cfg!(target_os = "macos"), &token_of);
                apply_desktop_pointer_args(tool, &args, &mut call_args, &state)
                    .map_err(refused)?
                    .window_point
            };
            if let Some(cell) = prepared.admission.clicked_table_cell {
                bound.last_clicked_table_cell = Some(cell);
            }
            let anchor = anchor_of(&args);
            let named = prepared
                .element_token
                .as_deref()
                .is_none_or(|token| anchor.is_none() && named_once(bound, token));
            let element = prepared.element_token.map(|token| {
                let fingerprint = batch_fingerprint(bound, &token, anchor);
                (token, fingerprint)
            });
            Ok(PlannedStep {
                method,
                tool,
                step_args: flat(call_args.clone(), bound),
                call_args,
                window_point,
                clears_clicked_cell: prepared.admission.clear_clicked_table_cell,
                joins_run_steps: tool == "press_key" && named,
                element,
            })
        }
    }
}

/// How a step may share a run_steps call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Ride {
    /// Never: it goes out as a call of its own.
    Alone,
    /// A key for an element it names.
    AimedKey,
    /// A key that goes wherever the focus is.
    FocusKey,
}

impl PlannedStep {
    pub(super) fn ride(&self) -> Ride {
        match (self.joins_run_steps, &self.element) {
            (false, _) => Ride::Alone,
            (true, Some(_)) => Ride::AimedKey,
            (true, None) => Ride::FocusKey,
        }
    }
}

/// How many steps from the front of a plan the next driver call carries.
///
/// Only runs of keys share a run_steps call. The driver keeps going after a step that seemed to do
/// nothing, so a click behind a value that was not taken would still land, and its step reports leave
/// out the read-back that proves a written value. Every other step waits for the answer before it. A
/// key that goes to the focus does not follow one that had to move the focus first.
pub(super) fn next_call_len(rides: &[Ride]) -> usize {
    let joined = rides
        .windows(2)
        .take_while(|pair| {
            matches!(
                pair,
                [Ride::FocusKey, Ride::FocusKey | Ride::AimedKey]
                    | [Ride::AimedKey, Ride::AimedKey]
            )
        })
        .count();
    (joined + 1).min(rides.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap()
    }

    #[test]
    fn only_runs_of_keys_share_a_driver_call() {
        use Ride::{AimedKey, Alone, FocusKey};
        assert_eq!(next_call_len(&[FocusKey, FocusKey, AimedKey, Alone]), 3);
        assert_eq!(next_call_len(&[AimedKey, AimedKey]), 2);
        assert_eq!(next_call_len(&[Alone, Alone, FocusKey]), 1);
        assert_eq!(next_call_len(&[Alone, FocusKey, FocusKey]), 1);
        assert_eq!(next_call_len(&[FocusKey, Alone]), 1);
        // A key that goes to the focus waits for the answer of the one that moved it.
        assert_eq!(next_call_len(&[AimedKey, FocusKey]), 1);
        assert_eq!(next_call_len(&[]), 0);
    }

    #[test]
    fn the_batch_list_is_closed() {
        let on_list: Vec<_> = AppMethod::ALL.into_iter().filter_map(batch_tool).collect();
        assert_eq!(
            on_list,
            [
                "click",
                "right_click",
                "scroll",
                "type_text",
                "press_key",
                "set_value",
                "select_text",
                "invoke_menu"
            ]
        );
        for method in [
            AppMethod::FillSecret,
            AppMethod::FillLogin,
            AppMethod::Drag,
            AppMethod::BringToFront,
            AppMethod::LaunchApp,
        ] {
            assert_eq!(
                exclusion_of(method, &Map::new(), None, false),
                Some(Exclusion::Unsafe(UnsafeStep::Method))
            );
        }
    }

    #[test]
    fn unsafe_steps_are_named_and_plain_steps_pass() {
        use AppMethod::{Click, InvokeMenu, PressKey, SetValue, TypeText};
        let judge = |method, value, lease| exclusion_of(method, &args(value), None, lease);
        let is_unsafe = |why| Some(Exclusion::Unsafe(why));
        assert_eq!(judge(Click, json!({"count": 2}), false), None);
        assert_eq!(judge(PressKey, json!({"key": "Tab"}), false), None);
        assert_eq!(
            judge(InvokeMenu, json!({"path": ["File", "New"]}), false),
            None
        );
        for (method, value) in [
            (Click, json!({"foreground": true})),
            (PressKey, json!({"key": "a", "delivery_mode": "foreground"})),
        ] {
            assert_eq!(
                judge(method, value, false),
                is_unsafe(UnsafeStep::Foreground)
            );
        }
        let modified = json!({"modifiers": ["shift"]});
        assert_eq!(judge(Click, modified.clone(), false), None);
        assert_eq!(
            judge(Click, modified, true),
            is_unsafe(UnsafeStep::Foreground)
        );
        for value in [
            json!({"key": "q", "modifiers": ["command"]}),
            json!({"key": "a", "destructive": true}),
        ] {
            assert_eq!(
                judge(PressKey, value, false),
                is_unsafe(UnsafeStep::Destructive)
            );
        }
        for (method, value) in [
            (PressKey, json!({"key": "v", "modifiers": ["command"]})),
            (PressKey, json!({"key": "v", "modifiers": ["control"]})),
            (PressKey, json!({"key": "insert", "modifiers": ["shift"]})),
            (PressKey, json!({"key": "c", "modifiers": ["command"]})),
            (InvokeMenu, json!({"path": ["Edit", "Paste"]})),
            (InvokeMenu, json!({"path": ["Edit", "Copy"]})),
        ] {
            assert_eq!(
                judge(method, value, false),
                is_unsafe(UnsafeStep::Clipboard)
            );
        }
        for (method, value) in [
            (Click, json!({"x": 4, "y": 5})),
            (TypeText, json!({"text": "a", "verify": true})),
            (
                SetValue,
                json!({"value": "a", "waitForSettle": {"quietMs": 50}}),
            ),
            (PressKey, json!({"key": "a", "holdMs": 100})),
            (PressKey, json!({"key": "+"})),
        ] {
            assert_eq!(judge(method, value, false), Some(Exclusion::OneByOne));
        }
    }
}
