use super::*;

/// v1 compareSemverVersions over parseSemver (@goat/shared/semver): None when either is not
/// MAJOR.MINOR.PATCH with an optional -prerelease; a release outranks its prereleases, which
/// compare by dot-separated identifiers (numeric ones as numbers, below text ones).
pub(crate) fn semver_cmp(a: &str, b: &str) -> Option<std::cmp::Ordering> {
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

/// True when `version` parses as a valid semver `>= min`. Returns `false` fail-closed on empty
/// or malformed versions.
pub(crate) fn driver_version_at_least(version: &str, min: &str) -> bool {
    semver_cmp(version.trim(), min).is_some_and(|order| order != std::cmp::Ordering::Less)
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
    prepare_with_path_return(method, args, bound, resolve_token, tracker, driver, None)
}

/// [prepare_desktop_input] for an input that may be a Return in Go to Folder. `path_return` is the
/// path field it was proven to belong to (`panels::go_to_folder_return`): the key is addressed to
/// it, and the chat guard, which would ask for `send: true`, lets it through.
pub fn prepare_with_path_return(
    method: &str,
    args: &Map<String, Value>,
    bound: &mut BoundWindow,
    resolve_token: &ResolveToken<'_>,
    tracker: Option<&mut CellWindowTracker>,
    driver: DriverVersions<'_>,
    path_return: Option<&str>,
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
    let mut guard_args = std::borrow::Cow::Borrowed(args);
    if let Some(field) = path_return {
        element_token = Some(field.to_owned());
        guard_args.to_mut().insert("send".into(), Value::Bool(true));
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
    if let Some(action) = &action {
        // The guard judges the action that is sent, however the caller spelled it.
        let name = crate::cua::desktop::tree_text::action_name(action);
        guard_args
            .to_mut()
            .insert("action".into(), Value::String(name));
    }
    let admission = {
        let view = GuardBound {
            clipboard_owned_by_cell,
            ..guard_bound(bound)
        };
        let input = build_guard_input(method, &guard_args, &view, element_token.as_deref(), |el| {
            resolve_token(el, bound)
        })
        .map_err(guard_error)?;
        admit_desktop_input(&input)
    };
    if let Some(refused) = admission.refused.clone() {
        return Err(Box::new(refused));
    }
    if let Some(refused) = crate::cua::desktop::guards::shortcuts::menubar_refusal(
        method,
        args,
        bound.menubar_shortcuts.as_ref(),
    ) {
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
