use super::super::ops::race_with_dialog;
use super::super::ops_keys::{editing_command, key_def, modifier_key, modifier_mask};
use super::super::tab::{OpError, TabHandle};
use super::hold::{Held, Hold};
use super::landing::Element;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::time::Instant;
use unicode_normalization::UnicodeNormalization;

pub(super) const MAX_TEXT_UNITS: usize = 65_536;
pub(super) const MAX_KEY_CHARS: usize = 64;

/// The code and rich text editors of js/set_value_by_id.js, which keep their own document.
pub(super) const RICH_EDITORS: &str = ".ProseMirror,.monaco-editor,.cm-editor,.ace_editor,.CodeMirror,[data-lexical-editor],[data-slate-editor],.DraftEditor-root,.ql-editor";

/// Read the keyboard destination and its text handling together so classification cannot outlive the focus check.
pub(crate) const ACTIVE_INPUT_KIND_FN: &str =
    include_str!("../../../../../packages/browser-core/src/page-scripts/active_input_kind.js");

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

/// The event of a key. None: no such key.
pub(super) fn key_params(kind: &str, key: &str, mask: i64) -> Option<Value> {
    let def = key_def(key)?;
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
        params["text"] = json!(text);
        params["unmodifiedText"] = params["text"].clone();
    } else if kind == "keyDown" {
        params["type"] = json!("rawKeyDown");
        if let Some(command) = editing_command(key, mask) {
            params["commands"] = json!([command]);
        }
    }
    Some(params)
}

pub(super) async fn press_combo(
    handle: &TabHandle,
    key: &str,
    modifiers: &[String],
    element: Option<Element>,
    hold: Option<Duration>,
) -> Result<(), OpError> {
    let mut held = Held::new(handle);
    let pressed = async {
        let mut mask = 0;
        for m in modifiers {
            let name = modifier_key(m).ok_or(OpError::Failed)?;
            let before = mask;
            mask |= modifier_mask(std::slice::from_ref(m));
            held.key_down(name, mask, before).await?;
        }
        if !modifiers.is_empty() {
            check_focus(handle, element).await?;
        }
        held.key_down(key, mask, mask).await?;
        held.release_after(hold).await
    }
    .await;
    held.end(pressed).await
}

/// Where and how a click lands.
pub(super) struct Press<'a> {
    pub(super) at: (f64, f64),
    pub(super) button: &'a str,
    pub(super) count: u64,
    pub(super) modifiers: &'a [String],
    pub(super) hold: Option<Duration>,
}

pub(super) async fn click_at(handle: &TabHandle, press: Press<'_>) -> Result<(), OpError> {
    let Press {
        at: (x, y),
        button,
        count,
        modifiers,
        hold,
    } = press;
    let mask = modifier_mask(modifiers);
    let mut held = Held::new(handle);
    let pressed = async {
        for name in modifiers.iter().filter_map(|m| modifier_key(m)) {
            held.key_down(name, mask, 0).await?;
        }
        mouse(handle, "mouseMoved", x, y, json!({"modifiers": mask})).await?;
        for n in 1..=count {
            // Resolve and scroll the trigger before accepting its chooser.
            // A page may have opened another one during either step or on hover.
            handle.with_tab(|tab| {
                if let Some(chooser) = &mut tab.pending_file_chooser {
                    chooser.accepting = true;
                }
            });
            let event = |kind: &str| json!({"type": kind, "x": x, "y": y, "button": button, "clickCount": n, "modifiers": mask});
            held.press("Input.dispatchMouseEvent", event("mousePressed"), event("mouseReleased")).await?;
            match held.release_after(hold).await? {
                Hold::Whole => {}
                ended => return Ok(ended),
            }
        }
        Ok(Hold::Whole)
    }
    .await;
    held.end(pressed).await
}

pub(super) async fn input_kind(
    handle: &TabHandle,
    target: Option<Element>,
    pin: bool,
) -> Option<Value> {
    let probe = async {
        match target {
            Some(element) => {
                element
                    .call(
                        handle,
                        ACTIVE_INPUT_KIND_FN,
                        json!({"key":handle.request_id, "pin":pin}),
                    )
                    .await
            }
            None => handle.call_world(ACTIVE_INPUT_KIND_FN, &[]).await,
        }
    };
    race_with_dialog(handle, probe).await.ok().flatten()
}

pub(super) async fn active_text_translation(
    handle: &TabHandle,
    target: Option<Element>,
) -> Option<(bool, bool)> {
    match input_kind(handle, target, false)
        .await
        .as_ref()
        .and_then(Value::as_str)
    {
        Some("rich") => Some((true, true)),
        Some("textarea") => Some((true, false)),
        Some("input") => Some((false, false)),
        _ => None,
    }
}

pub(super) async fn check_focus(on: &TabHandle, element: Option<Element>) -> Result<(), OpError> {
    if element.is_some() && active_text_translation(on, element).await.is_none() {
        return Err(OpError::Failed);
    }
    Ok(())
}

pub(super) struct Keyboard {
    pub(super) on: TabHandle,
    pub(super) element: Option<Element>,
    pub(super) translation: Option<(bool, bool)>,
}

impl Keyboard {
    /// A key handler or an input event may redirect the rest of a multiline edit to another field.
    pub(super) async fn insert(&self, raw: &str) -> Result<(), OpError> {
        let normalized: String = raw
            .replace("\r\n", "\n")
            .replace('\r', "\n")
            .nfc()
            .collect();
        if normalized.is_empty() {
            return Ok(());
        }
        let (enter, tab) = match self.translation {
            Some(kind) => kind,
            None => active_text_translation(&self.on, None)
                .await
                .ok_or(OpError::Failed)?,
        };
        let mut start = 0;
        for (at, ch) in normalized.char_indices() {
            let key = match ch {
                '\n' if enter => "Enter",
                '\t' if tab => "Tab",
                _ => continue,
            };
            if at > start {
                dispatch(
                    &self.on,
                    "Input.insertText",
                    json!({"text":&normalized[start..at]}),
                )
                .await?;
                check_focus(&self.on, self.element).await?;
            }
            press_combo(&self.on, key, &[], self.element, None).await?;
            start = at + ch.len_utf8();
            if start < normalized.len() {
                check_focus(&self.on, self.element).await?;
            }
        }
        if start < normalized.len() {
            dispatch(
                &self.on,
                "Input.insertText",
                json!({"text":&normalized[start..]}),
            )
            .await?;
        }
        Ok(())
    }

    pub(super) async fn clear_and_insert(&self, text: &str) -> Result<(), OpError> {
        for (key, command) in [("a", "selectAll"), ("Backspace", "deleteBackward")] {
            let down = dispatch(
                &self.on,
                "Input.dispatchKeyEvent",
                json!({"type": "rawKeyDown", "key": key, "commands": [command]}),
            )
            .await;
            // Always release the key, including when the down event lost its answer.
            let up = dispatch(
                &self.on,
                "Input.dispatchKeyEvent",
                json!({"type": "keyUp", "key": key}),
            )
            .await;
            down.and(up)?;
            if key == "a" || !text.is_empty() {
                check_focus(&self.on, self.element).await?;
            }
        }
        self.insert(text).await
    }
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
