use super::super::ops_keys::{editing_command, key_def, modifier_key, modifier_mask};
use super::super::tab::{OpError, TabHandle};
use serde_json::{Value, json};
use tokio::time::Instant;
use unicode_normalization::UnicodeNormalization;

pub(super) const MAX_TEXT_UNITS: usize = 65_536;
pub(super) const MAX_KEY_CHARS: usize = 64;

/// The code and rich text editors of js/set_value_by_id.js, which keep their own document.
pub(super) const RICH_EDITORS: &str = ".ProseMirror,.monaco-editor,.cm-editor,.ace_editor,.CodeMirror,[data-lexical-editor],[data-slate-editor],.DraftEditor-root,.ql-editor";

/// Read-only isolated-world classifier distinguishing rich editors, textareas, and standard inputs. The editor
/// list is the one of js/set_value_by_id.js.
pub(crate) const ACTIVE_INPUT_KIND_FN: &str = "(function() { var e = document.activeElement; for (var d = 0; e && d < 32; d += 1) { var inner = null; try { inner = e.shadowRoot ? e.shadowRoot.activeElement : e.contentDocument ? e.contentDocument.activeElement : null; } catch (_) { inner = null; } if (!inner) break; e = inner; } if (!e || e.nodeType !== 1) return 'input'; if (e.isContentEditable) return 'rich'; if (typeof e.closest === 'function' && e.closest('.ProseMirror,.monaco-editor,.cm-editor,.ace_editor,.CodeMirror,[data-lexical-editor],[data-slate-editor],.DraftEditor-root,.ql-editor')) return 'rich'; return (e.tagName || '').toUpperCase() === 'TEXTAREA' ? 'textarea' : 'input'; })";

pub(super) fn parse_modifiers(raw: Option<&Value>) -> Option<Vec<String>> {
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

pub(super) fn expired(handle: &TabHandle) -> bool {
    Instant::now() >= handle.deadline
}

/// Sends one input event. A JavaScript dialog the input opens blocks the page, and with it the
/// event's answer, until the dialog is answered: a dialog opening counts as the input having landed,
/// and once a dialog is open further events are not sent (pageAdapter.ts raceWithDialog).
pub(super) async fn dispatch(
    handle: &TabHandle,
    method: &str,
    params: Value,
) -> Result<(), OpError> {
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

pub(super) async fn mouse(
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

pub(super) async fn key_event(
    handle: &TabHandle,
    kind: &str,
    key: &str,
    mask: i64,
) -> Result<(), OpError> {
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

pub(super) async fn press_combo(
    handle: &TabHandle,
    key: &str,
    modifiers: &[String],
) -> Result<(), OpError> {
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

pub(super) async fn click_at(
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
            // Resolve and scroll the trigger before accepting its chooser.
            // A page may have opened another one during either step or on hover.
            handle.with_tab(|tab| {
                if let Some(chooser) = &mut tab.pending_file_chooser {
                    chooser.accepting = true;
                }
            });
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

/// Returns `(translate_enter, translate_tab)` for the currently focused element.
pub(super) async fn active_text_translation(handle: &TabHandle) -> (bool, bool) {
    let active_kind = handle
        .call_world(ACTIVE_INPUT_KIND_FN, &[])
        .await
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_else(|| "input".to_owned());
    (
        active_kind == "rich" || active_kind == "textarea",
        active_kind == "rich",
    )
}

/// Dispatches Unicode NFC-normalized text. Only translates `\n` into real `Enter` and `\t` into
/// real `Tab` when requested (rich editors vs textareas vs native single-line inputs).
pub(super) async fn insert_rich_text(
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
pub(super) async fn clear_focused_input(handle: &TabHandle) -> Result<(), OpError> {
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

/// Clears the focused editor and inserts `text` if non-empty. When `translation` is `None`, classifies the
/// focused element after clearing.
pub(super) async fn clear_and_insert(
    handle: &TabHandle,
    text: &str,
    translation: Option<(bool, bool)>,
) -> Result<(), OpError> {
    clear_focused_input(handle).await?;
    if !text.is_empty() {
        let (translate_enter, translate_tab) = match translation {
            Some(pair) => pair,
            None => active_text_translation(handle).await,
        };
        insert_rich_text(handle, text, translate_enter, translate_tab).await?;
    }
    Ok(())
}

/// The viewport center in CSS pixels.
pub(super) async fn viewport_center(handle: &TabHandle) -> (f64, f64) {
    let metrics = handle.cdp("Page.getLayoutMetrics", json!({})).await.ok();
    let size = |key: &str| {
        metrics
            .as_ref()
            .and_then(|m| m.pointer(&format!("/cssVisualViewport/{key}")))
            .and_then(Value::as_f64)
    };
    let (w, h) = (
        size("clientWidth").unwrap_or(f64::from(super::super::tab::DEFAULT_VIEWPORT.0)),
        size("clientHeight").unwrap_or(f64::from(super::super::tab::DEFAULT_VIEWPORT.1)),
    );
    ((w / 2.0).round(), (h / 2.0).round())
}
