//! Input ops (parity with the retired Node helper's tabActions.ts and tabDrag.ts): click, hover,
//! type_text, press_key, scroll, set_value, drag, select, select_text, through CDP `Input.*` on
//! the tab session and the isolated-world element registry (element refs are ids assigned by the
//! observe walker in the same world).
//!
//! Effect semantics follow the TS: a refusal before anything touched the page, `unknown
//! lost_channel` once the effect may have started (scrolling an element into view counts).

use super::ops_keys::{editing_command, key_def, modifier_key, modifier_mask};
use super::outcome::{dispatched_ok, lost_channel, refused};
use super::scripts;
use super::tab::{OpError, TabHandle};
use serde_json::{Map, Value, json};
use tokio::time::Instant;
use unicode_normalization::UnicodeNormalization;

const MAX_TEXT_UNITS: usize = 65_536;
const MAX_KEY_CHARS: usize = 64;
const MAX_DRAG_POINTS: usize = 64;

/// Whether the op already touched the page (tabActions.ts EffectState).
#[derive(Default)]
struct Effect {
    started: bool,
}

impl Effect {
    fn fail(&self, reason: &str) -> Value {
        if self.started {
            lost_channel()
        } else {
            refused(reason)
        }
    }
}

/// A parsed request target (conditions.ts parseTarget).
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Target {
    Ref(u64),
    Selector(String),
    Point(f64, f64),
    ScreenshotPoint(f64, f64),
}

/// Whether a point is a pixel of the last screenshot rather than a CSS viewport point.
fn is_screenshot_point(p: &Value) -> bool {
    let named = |key: &str| {
        p.get(key)
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty())
    };
    p.get("coordinateSpace").and_then(Value::as_str) == Some("screenshot")
        || (named("observationId") && named("regionId"))
}

pub(crate) fn parse_target(raw: Option<&Value>) -> Option<Target> {
    let raw = raw?.as_object()?;
    match raw.get("kind")?.as_str()? {
        "ref" => {
            let id = raw.get("elementRef")?.get("backendNodeId")?.as_u64()?;
            (id > 0).then_some(Target::Ref(id))
        }
        "selector" => {
            let s = raw.get("selector")?.as_str()?;
            (!s.is_empty() && s.len() <= 2048).then(|| Target::Selector(s.to_owned()))
        }
        "point" => {
            let p = raw.get("point")?;
            let is_screenshot = is_screenshot_point(p);
            let (x, y) = (p.get("x")?.as_f64()?, p.get("y")?.as_f64()?);
            if !(x.is_finite() && y.is_finite()) {
                return None;
            }
            Some(if is_screenshot {
                Target::ScreenshotPoint(x, y)
            } else {
                Target::Point(x, y)
            })
        }
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RoleNameMatcher {
    Substring(String),
    Exact(String),
    Regex { source: String, flags: String },
}

fn norm_role_text(s: &str) -> String {
    let nfc: String = s.nfc().collect();
    nfc.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn parse_role_selector_spec(
    selector: &str,
) -> Option<(String, Option<RoleNameMatcher>)> {
    let rest = selector.trim().strip_prefix("role=")?;
    let (role, tail) = match rest.find('[') {
        Some(i) => (&rest[..i], Some(&rest[i..])),
        None => (rest, None),
    };
    if role.is_empty()
        || !role
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return None;
    }
    let role = role.to_ascii_lowercase();
    let Some(tail) = tail else {
        return Some((role, None));
    };
    let inner = tail.strip_prefix("[name=")?.strip_suffix(']')?.trim();
    if let Some(after_slash) = inner.strip_prefix('/') {
        let last_slash = after_slash.rfind('/')?;
        let source = &after_slash[..last_slash];
        let flags = &after_slash[last_slash + 1..];
        if source.is_empty()
            || source.len() > 256
            || !flags.chars().all(|c| matches!(c, 'i' | 'm' | 's' | 'u'))
        {
            return None;
        }
        return Some((
            role,
            Some(RoleNameMatcher::Regex {
                source: source.to_owned(),
                flags: flags.to_owned(),
            }),
        ));
    }
    let (quoted, exact) = if let Some(s) = inner.strip_suffix(" s") {
        (s.trim_end(), true)
    } else if let Some(s) = inner.strip_suffix(" exact") {
        (s.trim_end(), true)
    } else if let Some(s) = inner.strip_suffix(" i") {
        (s.trim_end(), false)
    } else {
        (inner, false)
    };
    let name: String = serde_json::from_str(quoted).ok()?;
    let matcher = if exact {
        RoleNameMatcher::Exact(name)
    } else {
        RoleNameMatcher::Substring(name)
    };
    Some((role, Some(matcher)))
}

/// `role=button[name="Go"]` (compatibility helper returning string name when non-regex).
#[cfg(test)]
pub(crate) fn parse_role_selector(selector: &str) -> Option<(String, Option<String>)> {
    let (role, matcher) = parse_role_selector_spec(selector)?;
    let name = match matcher {
        None => None,
        Some(RoleNameMatcher::Substring(s) | RoleNameMatcher::Exact(s)) => Some(s),
        Some(RoleNameMatcher::Regex { .. }) => return None,
    };
    Some((role, name))
}

pub(crate) fn compile_role_regex(source: &str, flags: &str) -> Option<regex::Regex> {
    regex::RegexBuilder::new(source)
        .case_insensitive(flags.contains('i'))
        .multi_line(flags.contains('m'))
        .dot_matches_new_line(flags.contains('s'))
        .size_limit(1 << 18)
        .build()
        .ok()
}

pub(crate) fn matches_role_name(
    matcher: &RoleNameMatcher,
    compiled: Option<&regex::Regex>,
    candidate: &str,
) -> bool {
    let got = norm_role_text(candidate);
    match matcher {
        RoleNameMatcher::Exact(wanted) => got == norm_role_text(wanted),
        RoleNameMatcher::Substring(wanted) => got
            .to_lowercase()
            .contains(&norm_role_text(wanted).to_lowercase()),
        RoleNameMatcher::Regex { .. } => compiled.is_some_and(|re| re.is_match(&got)),
    }
}

fn parse_modifiers(raw: Option<&Value>) -> Option<Vec<String>> {
    let Some(raw) = raw else {
        return Some(Vec::new());
    };
    raw.as_array()?
        .iter()
        .map(|m| {
            let m = m.as_str()?;
            modifier_key(m).map(|_| m.to_owned())
        })
        .collect()
}

fn expired(handle: &TabHandle) -> bool {
    Instant::now() >= handle.deadline
}

/// The observe-walker id of a ref, role selector or CSS selector target.
pub(crate) async fn resolve_node(handle: &TabHandle, target: &Target) -> Result<u64, Value> {
    match target {
        Target::Ref(id) => Ok(*id),
        Target::Selector(selector) => {
            if let Some((role, matcher)) = parse_role_selector_spec(selector) {
                let compiled = match &matcher {
                    Some(RoleNameMatcher::Regex { source, flags }) => Some(
                        compile_role_regex(source, flags)
                            .ok_or_else(|| refused("params_not_allowed"))?,
                    ),
                    _ => None,
                };
                let limits = super::redact::lower_limits(None);
                let (observation, _) = super::ops::observe_value(handle, &limits, None)
                    .await
                    .map_err(|_| refused("field_mismatch"))?;
                return observation["elements"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|e| {
                        e["role"].as_str().map(str::to_ascii_lowercase).as_deref()
                            == Some(role.as_str())
                            && matcher.as_ref().is_none_or(|m| {
                                e["name"]
                                    .as_str()
                                    .is_some_and(|s| matches_role_name(m, compiled.as_ref(), s))
                                    || e["text"]
                                        .as_str()
                                        .is_some_and(|s| matches_role_name(m, compiled.as_ref(), s))
                            })
                    })
                    .and_then(|e| e["backendNodeId"].as_u64())
                    .ok_or_else(|| refused("field_mismatch"));
            }
            match handle
                .call_world(scripts::QUERY_SELECTOR_FN, &[json!(selector)])
                .await
            {
                Ok(Value::Number(n)) => n.as_u64().ok_or_else(|| refused("field_mismatch")),
                Ok(_) | Err(OpError::Failed) => Err(refused("field_mismatch")),
                Err(OpError::Expired) => Err(refused("expired")),
                Err(OpError::Closed) => Err(refused("tab_closed")),
            }
        }
        Target::Point(..) | Target::ScreenshotPoint(..) => Err(refused("params_not_allowed")),
    }
}

/// Where an input lands: a CSS viewport point and the handle that takes it. An element inside a
/// child frame of another process is reached through that frame's own session, in its own viewport.
struct Landing {
    on: TabHandle,
    x: f64,
    y: f64,
}

/// The element an op works on: its walker id and the handle its document answers on.
async fn resolve_element(handle: &TabHandle, target: &Target) -> Result<(TabHandle, u64), Value> {
    let id = resolve_node(handle, target).await?;
    super::oopif::localize(handle, id).await
}

/// The landing point of a target; scrolling an element into view starts the effect.
async fn resolve_point(
    handle: &TabHandle,
    target: &Target,
    effect: &mut Effect,
) -> Result<Landing, Value> {
    let found = resolve_element(handle, target);
    resolve_point_of(handle, target, effect, found).await
}

/// [resolve_point] of a click, which may also put the focus on a sensitive field in a child frame.
async fn resolve_click(
    handle: &TabHandle,
    target: &Target,
    effect: &mut Effect,
) -> Result<Landing, Value> {
    let found = async {
        let id = resolve_node(handle, target).await?;
        super::oopif::localize_field(handle, id).await
    };
    resolve_point_of(handle, target, effect, found).await
}

async fn resolve_point_of(
    handle: &TabHandle,
    target: &Target,
    effect: &mut Effect,
    element: impl std::future::Future<Output = Result<(TabHandle, u64), Value>>,
) -> Result<Landing, Value> {
    let here = |x: f64, y: f64| Landing {
        on: handle.clone(),
        x,
        y,
    };
    match target {
        Target::Point(x, y) => return Ok(here(*x, *y)),
        Target::ScreenshotPoint(x, y) => {
            // Input.dispatchMouseEvent expects visual-viewport CSS coords (Chromium applies offsetX/Y internally).
            // Without a screenshot of the current page its pixels name nothing: a guess would click elsewhere.
            let Some((sx, sy, _, _)) = handle.with_tab(|t| t.screenshot_scale).flatten() else {
                return Err(effect.fail("stale_reference"));
            };
            return Ok(here((*x * sx).round(), (*y * sy).round()));
        }
        _ => {}
    }
    let (on, id) = match element.await {
        Ok(found) => found,
        Err(refusal) => {
            return Err(if effect.started {
                lost_channel()
            } else {
                refusal
            });
        }
    };
    if expired(handle) {
        return Err(effect.fail("expired"));
    }
    if let Some(raw_bid) = id.checked_sub(super::pierce::CLOSED_SHADOW_ID_OFFSET) {
        let admitted = raw_bid > 0
            && handle.with_tab(|t| t.pierced_closed_nodes.contains(&raw_bid)) == Some(true);
        if !admitted {
            return Err(refused("field_mismatch"));
        }
        effect.started = true;
        return match super::pierce::closed_shadow_node_center(handle, raw_bid).await {
            Ok((x, y)) => Ok(here(x, y)),
            Err(OpError::Expired) => Err(effect.fail("expired")),
            Err(_) => Err(refused("field_mismatch")),
        };
    }
    let center = on.call_world(scripts::CENTER_BY_ID_FN, &[json!(id)]).await;
    match center {
        Ok(Value::Null) => Err(refused("field_mismatch")),
        Ok(v) => {
            effect.started = true;
            match (
                v.get("x").and_then(Value::as_f64),
                v.get("y").and_then(Value::as_f64),
            ) {
                (Some(x), Some(y)) => match super::oopif::session_point(&on, x, y).await {
                    Some((x, y)) => Ok(Landing { on, x, y }),
                    None => Err(effect.fail("field_mismatch")),
                },
                _ => Err(lost_channel()),
            }
        }
        Err(_) => {
            effect.started = true;
            Err(lost_channel())
        }
    }
}

/// Sends one input event. A JavaScript dialog the input opens blocks the page, and with it the
/// event's answer, until the dialog is answered: a dialog opening counts as the input having landed,
/// and once a dialog is open further events are not sent (pageAdapter.ts raceWithDialog).
async fn dispatch(handle: &TabHandle, method: &str, params: Value) -> Result<(), OpError> {
    let Some((open, changed)) = handle.with_tab(|t| (t.dialog.is_some(), t.changed.clone())) else {
        return Err(OpError::Closed);
    };
    if open {
        return Ok(());
    }
    let call = handle.cdp(method, params);
    tokio::pin!(call);
    loop {
        let notified = changed.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if handle.with_tab(|t| t.dialog.is_some()) == Some(true) {
            return Ok(());
        }
        tokio::select! {
            result = &mut call => return result.map(|_| ()),
            () = &mut notified => {}
        }
    }
}

async fn mouse(
    handle: &TabHandle,
    kind: &str,
    x: f64,
    y: f64,
    extra: Value,
) -> Result<(), OpError> {
    let mut params = json!({"type": kind, "x": x, "y": y});
    if let (Value::Object(p), Value::Object(e)) = (&mut params, extra) {
        p.extend(e);
    }
    dispatch(handle, "Input.dispatchMouseEvent", params).await
}

async fn key_event(handle: &TabHandle, kind: &str, key: &str, mask: i64) -> Result<(), OpError> {
    let def = key_def(key).ok_or(OpError::Failed)?;
    let mut params = json!({
        "type": kind,
        "key": def.key,
        "code": def.code,
        "windowsVirtualKeyCode": def.key_code,
        "nativeVirtualKeyCode": def.key_code,
        "modifiers": mask,
    });
    // Typed text only without Ctrl/Meta (those are shortcuts, not text).
    if kind == "keyDown"
        && mask & (2 | 4) == 0
        && let Some(text) = def.text
    {
        params["type"] = json!("keyDown");
        params["text"] = json!(text);
        params["unmodifiedText"] = params["text"].clone();
    } else if kind == "keyDown" {
        params["type"] = json!("rawKeyDown");
        if let Some(command) = editing_command(key, mask) {
            params["commands"] = json!([command]);
        }
    }
    dispatch(handle, "Input.dispatchKeyEvent", params).await
}

async fn press_combo(handle: &TabHandle, key: &str, modifiers: &[String]) -> Result<(), OpError> {
    let mut mask = 0;
    for m in modifiers {
        let name = modifier_key(m).ok_or(OpError::Failed)?;
        mask |= modifier_mask(std::slice::from_ref(m));
        key_event(handle, "keyDown", name, mask).await?;
    }
    let pressed = async {
        key_event(handle, "keyDown", key, mask).await?;
        key_event(handle, "keyUp", key, mask).await
    }
    .await;
    for m in modifiers.iter().rev() {
        if let Some(name) = modifier_key(m) {
            mask &= !modifier_mask(std::slice::from_ref(m));
            let _ = key_event(handle, "keyUp", name, mask).await;
        }
    }
    pressed
}

async fn click_at(
    handle: &TabHandle,
    x: f64,
    y: f64,
    button: &str,
    count: u64,
    modifiers: &[String],
) -> Result<(), OpError> {
    let mask = modifier_mask(modifiers);
    for m in modifiers {
        if let Some(name) = modifier_key(m) {
            key_event(handle, "keyDown", name, mask).await?;
        }
    }
    let clicked = async {
        mouse(handle, "mouseMoved", x, y, json!({"modifiers": mask})).await?;
        for n in 1..=count {
            let e = json!({"button": button, "clickCount": n, "modifiers": mask});
            mouse(handle, "mousePressed", x, y, e.clone()).await?;
            mouse(handle, "mouseReleased", x, y, e).await?;
        }
        Ok(())
    }
    .await;
    for m in modifiers.iter().rev() {
        if let Some(name) = modifier_key(m) {
            let _ = key_event(handle, "keyUp", name, 0).await;
        }
    }
    clicked
}

/// Read-only isolated-world classifier distinguishing rich editors, textareas, and standard inputs.
const ACTIVE_INPUT_KIND_FN: &str = "(function() { var e = document.activeElement; for (var d = 0; e && d < 32; d += 1) { var inner = null; try { inner = e.shadowRoot ? e.shadowRoot.activeElement : e.contentDocument ? e.contentDocument.activeElement : null; } catch (_) { inner = null; } if (!inner) break; e = inner; } if (!e || e.nodeType !== 1) return 'input'; if (e.isContentEditable) return 'rich'; if (typeof e.closest === 'function' && e.closest('.ProseMirror,.monaco-editor,.cm-editor')) return 'rich'; return (e.tagName || '').toUpperCase() === 'TEXTAREA' ? 'textarea' : 'input'; })";

/// Read-only isolated-world probe for `click({ checked })`: returns `{ checked: boolean | "mixed", disabled }` or `"not_checkable"`.
const PROBE_CHECKED_BY_ID_FN: &str = "(function(id) { var reg = globalThis.__goat2_isolated_reg__; if (!reg || !(reg.idToEl instanceof Map)) return 'not_found'; var ref = reg.idToEl.get(id); var el = ref && typeof WeakRef === 'function' && ref instanceof WeakRef ? ref.deref() : ref; if (!el || !el.isConnected || el.nodeType !== 1) return 'not_found'; var tag = (el.tagName || '').toUpperCase(); var type = tag === 'INPUT' ? (el.type || '').toLowerCase() : ''; var role = (el.getAttribute('role') || '').toLowerCase(); var disabled = Boolean(el.disabled) || el.getAttribute('aria-disabled') === 'true'; if (type === 'checkbox' || type === 'radio') return { checked: el.indeterminate ? 'mixed' : Boolean(el.checked), disabled: disabled }; var ac = el.getAttribute('aria-checked'); if (ac === 'true') return { checked: true, disabled: disabled }; if (ac === 'false') return { checked: false, disabled: disabled }; if (ac === 'mixed') return { checked: 'mixed', disabled: disabled }; if (role === 'checkbox' || role === 'radio' || role === 'switch') return { checked: false, disabled: disabled }; return 'not_checkable'; })";

fn is_field_mismatch(outcome: &Value) -> bool {
    outcome.get("kind").and_then(Value::as_str) == Some("refused")
        && outcome.get("reason").and_then(Value::as_str) == Some("field_mismatch")
}

/// Dispatches Unicode NFC-normalized text. Only translates `\n` into real `Enter` and `\t` into
/// real `Tab` when requested (rich editors vs textareas vs native single-line inputs).
async fn insert_rich_text(
    handle: &TabHandle,
    raw_text: &str,
    translate_enter: bool,
    translate_tab: bool,
) -> Result<(), OpError> {
    let normalized: String = raw_text
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .nfc()
        .collect();
    if !translate_enter && !translate_tab {
        if !normalized.is_empty() {
            dispatch(handle, "Input.insertText", json!({"text": &normalized})).await?;
        }
        return Ok(());
    }
    let mut buf = String::new();
    for ch in normalized.chars() {
        if ch == '\n' && translate_enter {
            if !buf.is_empty() {
                dispatch(handle, "Input.insertText", json!({"text": &buf})).await?;
                buf.clear();
            }
            press_combo(handle, "Enter", &[]).await?;
        } else if ch == '\t' && translate_tab {
            if !buf.is_empty() {
                dispatch(handle, "Input.insertText", json!({"text": &buf})).await?;
                buf.clear();
            }
            press_combo(handle, "Tab", &[]).await?;
        } else {
            buf.push(ch);
        }
    }
    if !buf.is_empty() {
        dispatch(handle, "Input.insertText", json!({"text": &buf})).await?;
    }
    Ok(())
}

/// Clears the currently focused editor/input reliably across macOS/Linux/Windows using explicit
/// CDP editing commands (`selectAll` + `deleteBackward`). Each key goes up again, also after a key down that
/// failed, so the page never keeps one held.
async fn clear_focused_input(handle: &TabHandle) -> Result<(), OpError> {
    for (key, command) in [("a", "selectAll"), ("Backspace", "deleteBackward")] {
        let down = dispatch(
            handle,
            "Input.dispatchKeyEvent",
            json!({"type": "rawKeyDown", "key": key, "commands": [command]}),
        )
        .await;
        let up = dispatch(
            handle,
            "Input.dispatchKeyEvent",
            json!({"type": "keyUp", "key": key}),
        )
        .await;
        down.and(up)?;
    }
    Ok(())
}

/// Resolves and clicks a trigger target for `Page.fileChooserOpened` interception.
pub(crate) async fn click_target_for_chooser(
    handle: &TabHandle,
    target: &Target,
) -> Result<(), Value> {
    let mut effect = Effect::default();
    let Landing { on, x, y } = resolve_point(handle, target, &mut effect).await?;
    if expired(handle) {
        return Err(effect.fail("expired"));
    }
    click_at(&on, x, y, "left", 1, &[])
        .await
        .map_err(|_| lost_channel())
}

fn text_param(request: &Map<String, Value>) -> Option<String> {
    let text = request.get("text")?.as_str()?;
    (text.encode_utf16().count() <= MAX_TEXT_UNITS).then(|| text.to_owned())
}

/// The viewport center in CSS pixels.
async fn viewport_center(handle: &TabHandle) -> (f64, f64) {
    let metrics = handle.cdp("Page.getLayoutMetrics", json!({})).await.ok();
    let size = |key: &str| {
        metrics
            .as_ref()
            .and_then(|m| m.pointer(&format!("/cssVisualViewport/{key}")))
            .and_then(Value::as_f64)
    };
    let (w, h) = (
        size("clientWidth").unwrap_or(f64::from(super::tab::DEFAULT_VIEWPORT.0)),
        size("clientHeight").unwrap_or(f64::from(super::tab::DEFAULT_VIEWPORT.1)),
    );
    ((w / 2.0).round(), (h / 2.0).round())
}

fn parse_points(
    raw: &Value,
    screenshot_scale: Option<(f64, f64, f64, f64)>,
) -> Result<Vec<(f64, f64)>, &'static str> {
    const MALFORMED: &str = "params_not_allowed";
    let items = raw.as_array().ok_or(MALFORMED)?;
    if items.len() < 2 || items.len() > MAX_DRAG_POINTS {
        return Err(MALFORMED);
    }
    items
        .iter()
        .map(|p| {
            let at = |key: &str| {
                p.get(key)
                    .and_then(Value::as_f64)
                    .filter(|n| n.is_finite())
                    .ok_or(MALFORMED)
            };
            let (x, y) = (at("x")?, at("y")?);
            if !is_screenshot_point(p) {
                return Ok((x.round(), y.round()));
            }
            let (sx, sy, _, _) = screenshot_scale.ok_or("stale_reference")?;
            Ok(((x * sx).round(), (y * sy).round()))
        })
        .collect()
}

async fn drag(handle: &TabHandle, request: &Map<String, Value>) -> Value {
    let steps = match request.get("steps") {
        None => None,
        Some(v) => match v.as_u64() {
            Some(n) if (1..=MAX_DRAG_POINTS as u64).contains(&n) => Some(n),
            _ => return refused("params_not_allowed"),
        },
    };
    let shot_scale = handle.with_tab(|t| t.screenshot_scale).flatten();
    let explicit = match request.get("path") {
        None => None,
        Some(raw) => match parse_points(raw, shot_scale) {
            Ok(points) => Some(points),
            Err(reason) => return refused(reason),
        },
    };
    let mut effect = Effect::default();
    let mut on = handle.clone();
    let points = match &explicit {
        Some(points) => points.clone(),
        None => {
            let (Some(from), Some(to)) = (
                parse_target(request.get("from")),
                parse_target(request.get("to")),
            ) else {
                return refused("params_not_allowed");
            };
            // Both ends are checked before either is scrolled into view.
            if shot_scale.is_none()
                && [&from, &to]
                    .iter()
                    .any(|t| matches!(t, Target::ScreenshotPoint(..)))
            {
                return refused("stale_reference");
            }
            let start = match resolve_point(handle, &from, &mut effect).await {
                Ok(p) => p,
                Err(o) => return o,
            };
            if expired(handle) {
                return effect.fail("expired");
            }
            let end = match resolve_point(handle, &to, &mut effect).await {
                Ok(p) => p,
                Err(o) => return o,
            };
            // The two ends must share one viewport; a drag across a frame border has none.
            if start.on.frame != end.on.frame {
                return effect.fail("unsupported_op");
            }
            on = start.on;
            vec![(start.x, start.y), (end.x, end.y)]
        }
    };
    let steps = steps.unwrap_or(if points.len() > 2 { 1 } else { 4 });
    if expired(handle) {
        return effect.fail("expired");
    }
    effect.started = true;
    let handle = &on;
    let result = async {
        let (fx, fy) = points[0];
        mouse(handle, "mouseMoved", fx, fy, json!({})).await?;
        mouse(
            handle,
            "mousePressed",
            fx,
            fy,
            json!({"button": "left", "clickCount": 1}),
        )
        .await?;
        let mut last = points[0];
        for &next in &points[1..] {
            for s in 1..=steps {
                let t = s as f64 / steps as f64;
                let (x, y) = (
                    last.0 + (next.0 - last.0) * t,
                    last.1 + (next.1 - last.1) * t,
                );
                mouse(
                    handle,
                    "mouseMoved",
                    x,
                    y,
                    json!({"button": "left", "buttons": 1}),
                )
                .await?;
            }
            last = next;
        }
        mouse(
            handle,
            "mouseReleased",
            last.0,
            last.1,
            json!({"button": "left", "clickCount": 1}),
        )
        .await
    }
    .await;
    match result {
        Ok(()) => dispatched_ok(&handle.request_id, None),
        Err(OpError::Expired) => effect.fail("expired"),
        Err(_) => lost_channel(),
    }
}

/// Runs one input op.
pub(crate) async fn run(
    handle: &TabHandle,
    op: &str,
    request: &Map<String, Value>,
    _upload_roots: &[std::path::PathBuf],
) -> Value {
    let mut effect = Effect::default();
    match op {
        "click" => {
            let target = parse_target(request.get("target"));
            let button = request.get("button").map_or(Some("left"), Value::as_str);
            let count = request.get("count").map_or(Some(1), Value::as_u64);
            let modifiers = parse_modifiers(request.get("modifiers"));
            let want_checked = match request.get("checked") {
                None | Some(Value::Null) => Some(None),
                Some(Value::Bool(b)) => Some(Some(*b)),
                Some(_) => None,
            };
            let timeout_ms = match request.get("timeoutMs") {
                None | Some(Value::Null) => Some(None),
                Some(v) => v
                    .as_u64()
                    .filter(|&ms| (1..=60_000).contains(&ms))
                    .map(Some),
            };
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
            let wait_until = timeout_ms
                .map(|ms| {
                    (Instant::now() + std::time::Duration::from_millis(ms)).min(handle.deadline)
                })
                .unwrap_or(handle.deadline);
            let mut retry = super::ops::ActionabilityRetry::default();
            // If `checked` is requested, verify checkable state (and skip click if already matching).
            if let Some(want) = want_checked {
                if matches!(target, Target::Point(..) | Target::ScreenshotPoint(..)) {
                    return refused("params_not_allowed");
                }
                let (on, node_id) = loop {
                    match resolve_element(handle, &target).await {
                        Ok(found) => break found,
                        Err(o)
                            if timeout_ms.is_some()
                                && is_field_mismatch(&o)
                                && Instant::now() < wait_until =>
                        {
                            retry.pause(wait_until).await;
                        }
                        Err(o) => return o,
                    }
                };
                if node_id >= super::pierce::CLOSED_SHADOW_ID_OFFSET {
                    return refused("unsupported_op");
                }
                match on
                    .call_world(PROBE_CHECKED_BY_ID_FN, &[json!(node_id)])
                    .await
                {
                    Ok(v) if v.get("checked").and_then(Value::as_bool) == Some(want) => {
                        return dispatched_ok(&handle.request_id, None);
                    }
                    Ok(v)
                        if v.get("checked").is_some_and(Value::is_boolean)
                            || v.get("checked").and_then(Value::as_str) == Some("mixed") =>
                    {
                        if v.get("disabled").and_then(Value::as_bool) == Some(true) {
                            return refused("field_mismatch");
                        }
                    }
                    Ok(_) => return refused("field_mismatch"),
                    Err(OpError::Expired) => return refused("expired"),
                    Err(_) => return refused("unavailable"),
                }
            }
            let Landing { on, x, y } = loop {
                match resolve_click(handle, &target, &mut effect).await {
                    Ok(p) => break p,
                    Err(o)
                        if timeout_ms.is_some()
                            && !effect.started
                            && is_field_mismatch(&o)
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
            match click_at(&on, x, y, button, count, &modifiers).await {
                Ok(()) => dispatched_ok(&handle.request_id, None),
                Err(_) => lost_channel(),
            }
        }
        "hover" => {
            let timeout_ms = match request.get("timeoutMs") {
                None | Some(Value::Null) => Some(None),
                Some(v) => v
                    .as_u64()
                    .filter(|&ms| (1..=60_000).contains(&ms))
                    .map(Some),
            };
            let (Some(target), Some(timeout_ms)) =
                (parse_target(request.get("target")), timeout_ms)
            else {
                return refused("params_not_allowed");
            };
            let wait_until = timeout_ms
                .map(|ms| {
                    (Instant::now() + std::time::Duration::from_millis(ms)).min(handle.deadline)
                })
                .unwrap_or(handle.deadline);
            let mut retry = super::ops::ActionabilityRetry::default();
            let Landing { on, x, y } = loop {
                match resolve_point(handle, &target, &mut effect).await {
                    Ok(p) => break p,
                    Err(o)
                        if timeout_ms.is_some()
                            && !effect.started
                            && is_field_mismatch(&o)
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
        "type_text" => {
            let Some(text) = text_param(request) else {
                return refused("params_not_allowed");
            };
            let target = match request.get("target") {
                None => None,
                Some(raw) => match parse_target(Some(raw)) {
                    Some(t) => Some(t),
                    None => return refused("params_not_allowed"),
                },
            };
            let mut on = handle.clone();
            if let Some(target) = target {
                let landing = match resolve_point(handle, &target, &mut effect).await {
                    Ok(p) => p,
                    Err(o) => return o,
                };
                if expired(handle) {
                    return effect.fail("expired");
                }
                effect.started = true;
                on = landing.on;
                if click_at(&on, landing.x, landing.y, "left", 1, &[])
                    .await
                    .is_err()
                {
                    return lost_channel();
                }
            }
            if expired(handle) {
                return effect.fail("expired");
            }
            let active_kind = on
                .call_world(ACTIVE_INPUT_KIND_FN, &[])
                .await
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_else(|| "input".to_owned());
            let translate_enter = active_kind == "rich" || active_kind == "textarea";
            let translate_tab = active_kind == "rich";
            match insert_rich_text(&on, &text, translate_enter, translate_tab).await {
                Ok(()) => dispatched_ok(&handle.request_id, None),
                Err(_) => lost_channel(),
            }
        }
        "press_key" => {
            let key = request.get("key").and_then(Value::as_str);
            let modifiers = parse_modifiers(request.get("modifiers"));
            let (Some(key), Some(modifiers)) = (key, modifiers) else {
                return refused("params_not_allowed");
            };
            if key.is_empty() || key.chars().count() > MAX_KEY_CHARS || key_def(key).is_none() {
                return refused("params_not_allowed");
            }
            if expired(handle) {
                return refused("expired");
            }
            match press_combo(handle, key, &modifiers).await {
                Ok(()) => dispatched_ok(&handle.request_id, None),
                Err(_) => lost_channel(),
            }
        }
        "scroll" => {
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
            let Landing { on, x, y } = match &target {
                Some(t) => match resolve_point(handle, t, &mut effect).await {
                    Ok(p) => p,
                    Err(o) => return o,
                },
                None => {
                    let (x, y) = viewport_center(handle).await;
                    Landing {
                        on: handle.clone(),
                        x,
                        y,
                    }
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
        "set_value" => {
            let (Some(target), Some(text)) =
                (parse_target(request.get("target")), text_param(request))
            else {
                return refused("params_not_allowed");
            };
            if matches!(target, Target::Point(..) | Target::ScreenshotPoint(..)) {
                let Landing { x, y, .. } = match resolve_point(handle, &target, &mut effect).await {
                    Ok(p) => p,
                    Err(o) => return o,
                };
                if expired(handle) {
                    return refused("expired");
                }
                let typed = async {
                    click_at(handle, x, y, "left", 1, &[]).await?;
                    clear_focused_input(handle).await?;
                    if !text.is_empty() {
                        let active_kind = handle
                            .call_world(ACTIVE_INPUT_KIND_FN, &[])
                            .await
                            .ok()
                            .and_then(|v| v.as_str().map(str::to_owned))
                            .unwrap_or_else(|| "input".to_owned());
                        let translate_enter = active_kind == "rich" || active_kind == "textarea";
                        let translate_tab = active_kind == "rich";
                        insert_rich_text(handle, &text, translate_enter, translate_tab).await?;
                    }
                    Ok::<(), OpError>(())
                }
                .await;
                return match typed {
                    Ok(()) => dispatched_ok(&handle.request_id, None),
                    Err(_) => lost_channel(),
                };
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
            let (direct, translate_enter, translate_tab) = if let Some(raw_bid) =
                id.checked_sub(super::pierce::CLOSED_SHADOW_ID_OFFSET)
            {
                let admitted = raw_bid > 0
                    && handle.with_tab(|t| t.pierced_closed_nodes.contains(&raw_bid)) == Some(true);
                if !admitted {
                    return refused("field_mismatch");
                }
                let Ok(meta) = super::pierce::describe_closed_shadow_node(handle, raw_bid).await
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
                            &[json!({"backendNodeId": id, "text": normalized})],
                        )
                        .await,
                    true,
                    true,
                )
            };
            match direct {
                Ok(Value::String(s)) if s == "ok" => dispatched_ok(&handle.request_id, None),
                Ok(Value::String(s)) if s == "rich_editor" => {
                    let Landing { x, y, .. } =
                        match resolve_point(handle, &Target::Ref(id), &mut effect).await {
                            Ok(p) => p,
                            Err(o) => return o,
                        };
                    if expired(handle) {
                        return effect.fail("expired");
                    }
                    let typed = async {
                        click_at(handle, x, y, "left", 1, &[]).await?;
                        clear_focused_input(handle).await?;
                        if !text.is_empty() {
                            insert_rich_text(handle, &text, translate_enter, translate_tab).await?;
                        }
                        Ok::<(), OpError>(())
                    }
                    .await;
                    match typed {
                        Ok(()) => dispatched_ok(&handle.request_id, None),
                        Err(_) => lost_channel(),
                    }
                }
                Ok(_) => refused("field_mismatch"),
                Err(_) => lost_channel(),
            }
        }
        "select" => {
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
            let valid = |v: Option<&Value>| v.is_none_or(Value::is_string);
            let (Some(target), Some(values)) =
                (target.filter(|_| valid(value) && valid(label)), values)
            else {
                return refused("params_not_allowed");
            };
            if value.is_none() && label.is_none() && values.is_none() {
                return refused("params_not_allowed");
            }
            let (on, id) = match resolve_element(handle, &target).await {
                Ok(found) => found,
                Err(o) => return o,
            };
            let handle = &on;
            if expired(handle) {
                return refused("expired");
            }
            let args = json!({
                "backendNodeId": id,
                "value": value.cloned().unwrap_or(Value::Null),
                "label": label.cloned().unwrap_or(Value::Null),
                "values": values.map(Value::from).unwrap_or(Value::Null),
            });
            match handle
                .call_world(scripts::SELECT_OPTION_BY_ID_FN, &[args])
                .await
            {
                Ok(Value::String(s)) if s == "ok" => dispatched_ok(&handle.request_id, None),
                Ok(Value::String(s)) if s == "field_mismatch" => refused("field_mismatch"),
                Ok(_) => refused("params_not_allowed"),
                Err(_) => lost_channel(),
            }
        }
        "select_text" => {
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
            let (on, id) = match resolve_element(handle, &target).await {
                Ok(found) => found,
                Err(o) => return o,
            };
            let handle = &on;
            if expired(handle) {
                return refused("expired");
            }
            let args = json!({"backendNodeId": id, "text": text, "occurrence": occurrence, "prefix": prefix, "suffix": suffix, "selection": selection});
            match handle
                .call_world(scripts::SELECT_TEXT_BY_ID_FN, &[args])
                .await
            {
                Ok(Value::String(s)) if s == "ok" => dispatched_ok(&handle.request_id, None),
                Ok(_) => refused("params_not_allowed"),
                Err(_) => lost_channel(),
            }
        }
        "drag" => drag(handle, request).await,
        _ => refused("unsupported_op"),
    }
}

#[cfg(test)]
#[path = "ops_input_tests.rs"]
mod tests;
