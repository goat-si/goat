use super::super::ops::race_with_dialog;
use super::super::ops_keys::key_def;
use super::super::outcome::{dispatched_ok, lost_channel, refused};
use super::super::scripts;
use super::super::tab::TabHandle;
use super::checked;
use super::dispatch::{
    Keyboard, MAX_KEY_CHARS, MAX_TEXT_UNITS, active_text_translation, check_focus, click_at,
    expired, input_kind, mouse, parse_modifiers, press_combo, viewport_center,
};
use super::landing::{Element, Landing, resolve_point, resolve_typed};
use super::target::{Target, parse_target, resolve_element};
use super::{Click, Effect};
use serde_json::{Map, Value, json};
use tokio::time::Instant;
use unicode_normalization::UnicodeNormalization;

/// Refusals that waiting may turn around: the target is not there yet, or a layer still covers it.
fn is_not_yet_actionable(outcome: &Value) -> bool {
    outcome.get("kind").and_then(Value::as_str) == Some("refused")
        && matches!(
            outcome.get("reason").and_then(Value::as_str),
            Some("field_mismatch" | "occluded")
        )
}

pub(super) fn text_param(request: &Map<String, Value>) -> Option<String> {
    let text = request.get("text")?.as_str()?;
    (text.encode_utf16().count() <= MAX_TEXT_UNITS).then(|| text.to_owned())
}

fn parse_timeout_ms(request: &Map<String, Value>) -> Option<Option<u64>> {
    match request.get("timeoutMs") {
        None | Some(Value::Null) => Some(None),
        Some(v) => v
            .as_u64()
            .filter(|&ms| (1..=60_000).contains(&ms))
            .map(Some),
    }
}

fn deadline_with_timeout(handle: &TabHandle, timeout_ms: Option<u64>) -> Instant {
    timeout_ms
        .map(|ms| (Instant::now() + std::time::Duration::from_millis(ms)).min(handle.deadline))
        .unwrap_or(handle.deadline)
}

pub(super) async fn run_click(
    handle: &TabHandle,
    request: &Map<String, Value>,
    effect: &mut Effect,
) -> Value {
    let target = parse_target(request.get("target"));
    let button = request.get("button").map_or(Some("left"), Value::as_str);
    let count = request.get("count").map_or(Some(1), Value::as_u64);
    let modifiers = parse_modifiers(request.get("modifiers"));
    let want_checked = match request.get("checked") {
        None | Some(Value::Null) => Some(None),
        Some(Value::Bool(b)) => Some(Some(*b)),
        Some(_) => None,
    };
    let timeout_ms = parse_timeout_ms(request);
    let (
        Some(target),
        Some(button @ ("left" | "right")),
        Some(count @ 1..=3),
        Some(modifiers),
        Some(want_checked),
        Some(timeout_ms),
    ) = (target, button, count, modifiers, want_checked, timeout_ms)
    else {
        return refused("params_not_allowed");
    };
    let wait_until = deadline_with_timeout(handle, timeout_ms);
    let mut retry = super::super::ops::ActionabilityRetry::default();
    // Once a timed click found its node, a replacement matching the selector must not take its click.
    let aimed = if timeout_ms.is_some() && matches!(target, Target::Selector(_)) {
        loop {
            match super::resolve_node(handle, &target).await {
                Ok(id) => break Target::Ref(id),
                Err(o) if is_not_yet_actionable(&o) && Instant::now() < wait_until => {
                    retry.pause(wait_until).await;
                }
                Err(o) => return o,
            }
        }
    } else {
        target.clone()
    };
    let document = handle.with_tab(|tab| tab.doc_generation);
    let checkable = if let Some(want) = want_checked {
        let (on, id) = match resolve_element(handle, &aimed).await {
            Ok(found) => found,
            Err(o) => return o,
        };
        match checked::find(handle, on, id, want).await {
            Ok(found) => Some((found, want)),
            Err(answer) => return answer,
        }
    } else {
        None
    };
    let click = Click {
        button,
        count,
        modifiers: &modifiers,
        opens_chooser: false,
    };
    let landing = loop {
        if handle.with_tab(|tab| tab.doc_generation) != document {
            return effect.fail("stale_reference");
        }
        match resolve_point(handle, &aimed, Some(click.hit()), effect).await {
            Ok(landing) => break landing,
            Err(o)
                if !effect.started
                    && timeout_ms.is_some()
                    && o["reason"] == "field_mismatch"
                    && Instant::now() < wait_until =>
            {
                retry.pause(wait_until).await;
            }
            Err(o) if o["reason"] == "occluded" || o["reason"] == "scrolled_occluded" => {
                if timeout_ms.is_none() || Instant::now() >= wait_until {
                    return if effect.started {
                        refused("scrolled_occluded")
                    } else {
                        o
                    };
                }
                retry.pause(wait_until).await;
            }
            Err(o) => return o,
        }
    };
    super::super::witness::measure(handle, "click", async {
        if let Err(o) = click.press_at(landing, effect).await {
            return o;
        }
        match checkable {
            Some((found, want)) => found.settle(handle, &target, &click, want).await,
            None => dispatched_ok(&handle.request_id, None),
        }
    })
    .await
}

pub(super) async fn run_hover(
    handle: &TabHandle,
    request: &Map<String, Value>,
    effect: &mut Effect,
) -> Value {
    let (Some(target), Some(timeout_ms)) = (
        parse_target(request.get("target")),
        parse_timeout_ms(request),
    ) else {
        return refused("params_not_allowed");
    };
    let wait_until = deadline_with_timeout(handle, timeout_ms);
    let mut retry = super::super::ops::ActionabilityRetry::default();
    let Landing { on, x, y, .. } = loop {
        match resolve_point(handle, &target, None, effect).await {
            Ok(p) => break p,
            Err(o)
                if timeout_ms.is_some()
                    && !effect.started
                    && is_not_yet_actionable(&o)
                    && Instant::now() < wait_until =>
            {
                retry.pause(wait_until).await;
            }
            Err(o) => return o,
        }
    };
    if expired(handle) {
        return effect.fail("expired");
    }
    match mouse(&on, "mouseMoved", x, y, json!({})).await {
        Ok(()) => dispatched_ok(&handle.request_id, None),
        Err(_) => lost_channel(),
    }
}

/// Puts the caret into a target with a click that lands on it. Refused when something else holds the focus
/// afterwards: the keys that follow would go there.
pub(super) async fn focus_by_click(
    handle: &TabHandle,
    target: &Target,
    effect: &mut Effect,
) -> Result<Keyboard, Value> {
    let landing = resolve_typed(handle, target, effect).await?;
    if landing.element.is_some()
        && input_kind(&landing.on, landing.element, true).await != Some(json!("pinned"))
    {
        return Err(effect.fail("field_mismatch"));
    }
    if expired(handle) {
        return Err(effect.fail("expired"));
    }
    effect.started = true;
    if click_at(&landing.on, landing.x, landing.y, "left", 1, &[])
        .await
        .is_err()
    {
        return Err(lost_channel());
    }
    // A native field may take the focus on a later frame. A wrapper must also prove which control took it.
    let until = (Instant::now() + std::time::Duration::from_millis(100)).min(handle.deadline);
    loop {
        if handle.with_tab(|t| t.dialog.is_some()) == Some(true) {
            return Err(lost_channel());
        }
        // Coordinates name no node. A key or a clear at a point needs no text classification.
        let translation = match landing.element {
            Some(element) => active_text_translation(&landing.on, Some(element)).await,
            None => None,
        };
        if landing.element.is_none() || translation.is_some() {
            return Ok(Keyboard {
                on: landing.on,
                element: landing.element,
                translation,
            });
        }
        if Instant::now() >= until
            || !matches!(
                race_with_dialog(handle, async { Ok(landing.holds_focus().await) }).await,
                Ok(Some(true))
            )
        {
            return Err(if expired(handle) {
                lost_channel()
            } else {
                refused("focus_mismatch")
            });
        }
        tokio::time::sleep_until(
            (Instant::now() + std::time::Duration::from_millis(25)).min(until),
        )
        .await;
    }
}

pub(super) async fn run_type_text(
    handle: &TabHandle,
    request: &Map<String, Value>,
    effect: &mut Effect,
) -> Value {
    let Some(text) = text_param(request) else {
        return refused("params_not_allowed");
    };
    let raw = request.get("target");
    let target = raw.and_then(|raw| parse_target(Some(raw)));
    let replace = request.get("replace").map_or(Some(false), Value::as_bool);
    let (Some(replace), true) = (replace, target.is_some() == raw.is_some()) else {
        return refused("params_not_allowed");
    };
    if replace {
        return super::replace_field(handle, target, &text, None, effect).await;
    }
    let keyboard = match target {
        Some(target) => match focus_by_click(handle, &target, effect).await {
            Ok(focused) => {
                // The click lands in the middle of a field, so a long text would be typed into itself.
                if let Some(element) = focused.element {
                    let args = json!({"key": &handle.request_id, "phase": "ends"});
                    let script = scripts::REPLACE_FIELD_FN;
                    if super::field_step(&focused.on, Some(element), script, args).await != "ok" {
                        return effect.fail("unavailable");
                    }
                }
                focused
            }
            Err(o) => return o,
        },
        None => match active_text_translation(handle, None).await {
            Some(translation) => Keyboard {
                on: handle.clone(),
                element: None,
                translation: Some(translation),
            },
            None => return refused("unavailable"),
        },
    };
    if expired(handle) {
        return effect.fail("expired");
    }
    if check_focus(&keyboard.on, keyboard.element).await.is_err() {
        return refused("focus_mismatch");
    }
    match keyboard.insert(&text).await {
        Ok(()) => dispatched_ok(&handle.request_id, None),
        Err(_) => lost_channel(),
    }
}

pub(super) async fn run_press_key(
    handle: &TabHandle,
    request: &Map<String, Value>,
    effect: &mut Effect,
) -> Value {
    let key = request.get("key").and_then(Value::as_str);
    let modifiers = parse_modifiers(request.get("modifiers"));
    let (Some(key), Some(modifiers)) = (key, modifiers) else {
        return refused("params_not_allowed");
    };
    if key.is_empty() || key.chars().count() > MAX_KEY_CHARS || key_def(key).is_none() {
        return refused("params_not_allowed");
    }
    let page = || handle.with_tab(|tab| tab.doc_generation);
    let document = page();
    let (on, element) = match request.get("target") {
        None => (handle.clone(), None),
        Some(raw) => {
            let Some(target) = parse_target(Some(raw)) else {
                return refused("params_not_allowed");
            };
            let focused = match focus_by_click(handle, &target, effect).await {
                Ok(focused) => focused,
                Err(outcome) => return outcome,
            };
            // What the click changes on the page is no evidence of the key.
            let settle = std::time::Duration::from_millis(scripts::ACTION_SETTLE_MS);
            tokio::time::sleep(settle).await;
            (focused.on, focused.element)
        }
    };
    super::super::witness::measure(handle, "press_key", async {
        // The page went on while it was looked at.
        if expired(handle) {
            return effect.fail("expired");
        }
        if handle.with_tab(|tab| tab.dialog.is_some()) == Some(true) {
            return effect.fail("dialog_open");
        }
        // A point names no element whose focus would tell. Without a target the key goes to whatever is there.
        if element.is_none() && effect.started && page() != document {
            return effect.fail("stale_reference");
        }
        if check_focus(&on, element).await.is_err() {
            return refused("focus_mismatch");
        }
        match press_combo(&on, key, &modifiers, element).await {
            Ok(()) => dispatched_ok(&handle.request_id, None),
            Err(_) => lost_channel(),
        }
    })
    .await
}

pub(super) async fn run_scroll(
    handle: &TabHandle,
    request: &Map<String, Value>,
    effect: &mut Effect,
) -> Value {
    let delta = |k: &str| {
        request
            .get(k)
            .map_or(Some(0.0), Value::as_f64)
            .filter(|d| d.is_finite())
    };
    let target = match request.get("target") {
        None => None,
        Some(raw) => match parse_target(Some(raw)) {
            Some(t) => Some(t),
            None => return refused("params_not_allowed"),
        },
    };
    let (Some(dx), Some(dy)) = (delta("deltaX"), delta("deltaY")) else {
        return refused("params_not_allowed");
    };
    let (on, x, y) = match &target {
        Some(t) => match resolve_point(handle, t, None, effect).await {
            Ok(p) => (p.on, p.x, p.y),
            Err(o) => return o,
        },
        None => {
            let (x, y) = viewport_center(handle).await;
            (handle.clone(), x, y)
        }
    };
    if expired(handle) {
        return effect.fail("expired");
    }
    match mouse(&on, "mouseWheel", x, y, json!({"deltaX": dx, "deltaY": dy})).await {
        Ok(()) => dispatched_ok(&handle.request_id, None),
        Err(_) => lost_channel(),
    }
}

async fn replace_text(
    handle: &TabHandle,
    target: &Target,
    text: &str,
    translation: Option<(bool, bool)>,
    effect: &mut Effect,
) -> Value {
    let mut keyboard = match focus_by_click(handle, target, effect).await {
        Ok(focused) => focused,
        Err(o) => return o,
    };
    if check_focus(&keyboard.on, keyboard.element).await.is_err() {
        return refused("focus_mismatch");
    }
    keyboard.translation = translation.or(keyboard.translation);
    match keyboard.clear_and_insert(text).await {
        Ok(()) => dispatched_ok(&handle.request_id, None),
        Err(_) => lost_channel(),
    }
}

pub(super) async fn run_set_value(
    handle: &TabHandle,
    request: &Map<String, Value>,
    effect: &mut Effect,
) -> Value {
    let (Some(target), Some(text)) = (parse_target(request.get("target")), text_param(request))
    else {
        return refused("params_not_allowed");
    };
    if matches!(target, Target::Point(..) | Target::ScreenshotPoint(..)) {
        return replace_text(handle, &target, &text, None, effect).await;
    }
    let (on, id) = match resolve_element(handle, &target).await {
        Ok(found) => found,
        Err(o) => return o,
    };
    let handle = &on;
    if expired(handle) {
        return refused("expired");
    }
    let normalized: String = text.nfc().collect();
    let documents = documents_of(handle);
    let (direct, translate_enter, translate_tab) =
        if let Some(raw_bid) = id.checked_sub(super::super::pierce::CLOSED_SHADOW_ID_OFFSET) {
            let admitted = raw_bid > 0
                && handle.with_tab(|t| t.pierced_closed_nodes.contains(&raw_bid)) == Some(true);
            if !admitted {
                return refused("field_mismatch");
            }
            let Ok(meta) = super::super::pierce::describe_closed_shadow_node(handle, raw_bid).await
            else {
                return refused("field_mismatch");
            };
            let editable = meta.contenteditable
                || meta.tag_name == "TEXTAREA"
                || (meta.tag_name == "INPUT"
                    && !matches!(
                        meta.input_type.as_str(),
                        "button"
                            | "submit"
                            | "reset"
                            | "checkbox"
                            | "radio"
                            | "file"
                            | "image"
                            | "hidden"
                    ));
            if meta.disabled || meta.readonly || !editable {
                return refused("field_mismatch");
            }
            (
                Ok(Value::String("rich_editor".to_owned())),
                meta.contenteditable || meta.tag_name == "TEXTAREA",
                meta.contenteditable,
            )
        } else {
            (
            handle
                .call_world(
                    scripts::SET_VALUE_BY_ID_FN,
                    &[json!({"backendNodeId": id, "text": normalized, "key": &handle.request_id})],
                )
                .await,
            true,
            true,
        )
        };
    match direct {
        Ok(Value::String(s)) if s == "ok" => {
            super::set_outcome(handle, handle, Element::Walker(id), &normalized, &documents).await
        }
        Ok(Value::String(s)) if s == "rich_editor" => {
            let target = Target::Ref(id);
            let set = super::SetValue {
                keys: translate_tab,
            };
            let wrote =
                super::replace_field(handle, Some(target.clone()), &text, Some(set), effect).await;
            if effect.started || wrote != refused("field_mismatch") {
                return wrote;
            }
            // A code editor keeps its text to itself: it takes keys, and nothing says what it holds then.
            let translation = Some((translate_enter, translate_tab));
            replace_text(handle, &target, &text, translation, effect).await
        }
        Ok(_) => refused("field_mismatch"),
        Err(_) => lost_channel(),
    }
}

/// The element of a target with its id, and the handle its scripts run on. A dialog that opens meanwhile holds the page,
/// and nothing was sent then.
pub(super) async fn admitted_element(
    handle: &TabHandle,
    target: &Target,
) -> Result<(TabHandle, u64, Element), Value> {
    let finding = async { Ok(resolve_element(handle, target).await) };
    let (on, id) = match race_with_dialog(handle, finding).await {
        Ok(Some(found)) => found?,
        Ok(None) => return Err(refused("dialog_open")),
        Err(_) => return Err(refused("tab_closed")),
    };
    if expired(&on) {
        return Err(refused("expired"));
    }
    let element = Element::admitted(&on, id)?;
    Ok((on, id, element))
}

pub(super) type Documents = (Option<u64>, Option<String>);

/// The documents behind a handle: the page's, and that of the child frame it is scoped to.
pub(super) fn documents_of(on: &TabHandle) -> Documents {
    let page = on.with_tab(|t| t.doc_generation);
    let state = on.browser.state.lock().unwrap_or_else(|e| e.into_inner());
    let frame = on.frame.as_ref().map(|scope| &scope.frame_id);
    let loader = frame.and_then(|id| state.frames.loader.get(id));
    (page, loader.map(|(_, id)| id.clone()))
}

pub(super) async fn run_select(handle: &TabHandle, request: &Map<String, Value>) -> Value {
    let target = parse_target(request.get("target"));
    let value = request.get("value");
    let label = request.get("label");
    let values: Option<Option<Vec<String>>> = match request.get("values") {
        None => Some(None),
        Some(raw) => raw
            .as_array()
            .filter(|a| !a.is_empty() && a.len() <= 64)
            .and_then(|a| {
                a.iter()
                    .map(|v| v.as_str().map(str::to_owned))
                    .collect::<Option<Vec<_>>>()
            })
            .map(Some),
    };
    let index = request.get("index");
    let valid = |v: Option<&Value>| v.is_none_or(Value::is_string);
    let (Some(target), Some(values)) = (target.filter(|_| valid(value) && valid(label)), values)
    else {
        return refused("params_not_allowed");
    };
    let named = value.is_some() || label.is_some() || values.is_some();
    if named == index.is_some() || index.is_some_and(|i| !i.is_u64()) {
        return refused("params_not_allowed");
    }
    let (on, _, element) = match admitted_element(handle, &target).await {
        Ok(found) => found,
        Err(o) => return o,
    };
    let args = json!({
        "key": &handle.request_id,
        "value": value,
        "label": label,
        "values": values,
        "index": index,
    });
    // A dialog the page opens ends a step without an answer, and no step follows it.
    let step = async |phase: &str| {
        let mut args = args.clone();
        args["phase"] = json!(phase);
        let call = element.call(&on, scripts::SELECT_OPTION_BY_ID_FN, args);
        match race_with_dialog(&on, call).await {
            Ok(Some(Value::String(said))) => said,
            _ => String::new(),
        }
    };
    let documents = documents_of(&on);
    let session = on.with_tab(|t| t.session_id.clone());
    let found = step("focus").await;
    if documents_of(&on) != documents {
        return lost_channel();
    }
    match found.as_str() {
        "ok" => {}
        "field_mismatch" | "ambiguous_option" => return refused(&found),
        "not_found" | "not_multiple" => return refused("params_not_allowed"),
        _ => return lost_channel(),
    }
    // The page has seen the focus: from here on nothing may be reported as not sent.
    if expired(&on) || step("choose").await != "ok" {
        return lost_channel();
    }
    let said = step("kept").await;
    let moved = documents_of(&on) != documents;
    // A tab that is gone, or crashed and was loaded again, says nothing about the choice.
    let (now, dialog) = on
        .with_tab(|t| (Some(t.session_id.clone()), t.dialog.is_some()))
        .unwrap_or_default();
    // "gone": the list or its page went away with the choice, as a menu that navigates does.
    let left = said == "gone" || (said.is_empty() && !dialog && moved);
    if now == session && (left || said == "ok") {
        dispatched_ok(&handle.request_id, None)
    } else {
        lost_channel()
    }
}

pub(super) async fn run_select_text(handle: &TabHandle, request: &Map<String, Value>) -> Value {
    let target = parse_target(request.get("target"));
    let text = request
        .get("text")
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty());
    let occurrence = request.get("occurrence").map_or(Some(0), Value::as_u64);
    let affix = |k: &str| request.get(k).map_or(Some(""), Value::as_str);
    let selection = request.get("selection").map_or(Some("text"), Value::as_str);
    let (
        Some(target),
        Some(text),
        Some(occurrence),
        Some(prefix),
        Some(suffix),
        Some(selection @ ("text" | "cursor_before" | "cursor_after")),
    ) = (
        target,
        text,
        occurrence,
        affix("prefix"),
        affix("suffix"),
        selection,
    )
    else {
        return refused("params_not_allowed");
    };
    let args = json!({
        "text": text,
        "occurrence": occurrence,
        "prefix": prefix,
        "suffix": suffix,
        "selection": selection,
    });
    let (on, _, element) = match admitted_element(handle, &target).await {
        Ok(found) => found,
        Err(o) => return o,
    };
    match element.call(&on, scripts::SELECT_TEXT_BY_ID_FN, args).await {
        Ok(Value::String(s)) if s == "ok" => dispatched_ok(&handle.request_id, None),
        Ok(Value::String(s)) if s == "field_mismatch" => refused("field_mismatch"),
        Ok(_) => refused("params_not_allowed"),
        Err(_) => lost_channel(),
    }
}
