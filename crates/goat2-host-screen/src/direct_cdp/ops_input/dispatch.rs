use super::super::ops::race_with_dialog;
use super::super::ops_keys::{editing_command, key_def, modifier_key, modifier_mask};
use super::super::tab::{OpError, TabHandle};
use super::hold::{Held, Hold};
use super::landing::Element;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::time::Instant;
use unicode_normalization::UnicodeNormalization;

/// Window after a popup/tab focus disturbance during which a prematurely committed Korean IME
/// composition is selected/replaced before the next `imeSetComposition` or `insertText`.
pub(crate) const IME_FOCUS_DISTURBANCE_WINDOW: Duration = Duration::from_secs(1);

/// Pins the current active element in the isolated world so focus-disturbance recovery only fires
/// if focus remains on the exact element where the Korean IME composition began.
const PIN_IME_TARGET_FN: &str =
    r#"(function() { window.__goatImeTarget = document.activeElement || null; return true; })"#;

/// Selects a prematurely committed composition suffix immediately before a collapsed caret on the
/// pinned IME target element so the next `Input.imeSetComposition` or `Input.insertText` replaces
/// it instead of duplicating it.
const SELECT_PREMATURE_IME_FN: &str = r#"(function(expected, richSelector) {
  var el = document.activeElement;
  if (!el || (window.__goatImeTarget && el !== window.__goatImeTarget)) return "none";
  var len = expected.length;
  if (!len) return "none";
  if ((el.tagName === "INPUT" || el.tagName === "TEXTAREA") && typeof el.selectionStart === "number") {
    if (el.selectionStart !== el.selectionEnd || el.selectionStart < len) return "none";
    var val = String(el.value || "");
    if (val.slice(el.selectionStart - len, el.selectionStart) !== expected) return "none";
    el.setSelectionRange(el.selectionStart - len, el.selectionStart);
    return "selected";
  }
  var sel = window.getSelection ? window.getSelection() : null;
  if (!sel || !sel.isCollapsed || sel.rangeCount === 0) return "none";
  var node = sel.anchorNode;
  var offset = sel.anchorOffset;
  if (!node || node.nodeType !== 3 || offset < len) return "none";
  var text = String(node.nodeValue || "");
  if (text.slice(offset - len, offset) !== expected) return "none";
  if (richSelector && el.closest && el.closest(richSelector)) return "backspace";
  var range = document.createRange();
  range.setStart(node, offset - len);
  range.setEnd(node, offset);
  sel.removeAllRanges();
  sel.addRange(range);
  return "selected";
})"#;

#[derive(Clone, Debug, PartialEq, Eq)]
struct PrematureImeCommit {
    text: String,
    frame_id: Option<String>,
    disturbed_at: Instant,
}

/// Per-tab Korean/CJK IME composition and focus-disturbance recovery state.
#[derive(Clone, Debug, Default)]
pub(crate) struct ImeFocusState {
    active_composition: Option<(String, Option<String>)>,
    premature_commit: Option<PrematureImeCommit>,
}

impl ImeFocusState {
    /// Updates the in-flight composition string and frame scope (`""` clears active composition).
    pub(crate) fn note_composition(&mut self, text: &str, frame_id: Option<String>) {
        if text.is_empty() {
            self.active_composition = None;
        } else {
            self.active_composition = Some((text.to_owned(), frame_id));
        }
    }

    /// Records a popup/tab focus disturbance; if a composition was active, arms the 1s recovery window.
    pub(crate) fn note_focus_disturbance(&mut self, now: Instant) {
        if let Some((text, frame_id)) = self.active_composition.take()
            && !text.is_empty()
        {
            self.premature_commit = Some(PrematureImeCommit {
                text,
                frame_id,
                disturbed_at: now,
            });
        }
    }

    /// Consumes a pending premature commit if still within [`IME_FOCUS_DISTURBANCE_WINDOW`] and on
    /// the same frame where the composition occurred.
    pub(crate) fn take_recovery_if_active(
        &mut self,
        now: Instant,
        frame_id: Option<&str>,
    ) -> Option<String> {
        let pending = self.premature_commit.take()?;
        (pending.frame_id.as_deref() == frame_id
            && now.saturating_duration_since(pending.disturbed_at) <= IME_FOCUS_DISTURBANCE_WINDOW)
            .then_some(pending.text)
    }

    /// Clears active composition and any armed recovery (on navigation, click, or explicit commit).
    pub(crate) fn clear(&mut self) {
        self.active_composition = None;
        self.premature_commit = None;
    }
}

/// Synthesizes one `Input.dispatchDragEvent` (`dragEnter`, `dragOver`, `drop`, or `dragCancel`).
pub(crate) async fn dispatch_drag_event(
    handle: &TabHandle,
    kind: &str,
    x: f64,
    y: f64,
    data: &Value,
) -> Result<(), OpError> {
    let event = json!({"type": kind, "x": x, "y": y, "data": data});
    dispatch(handle, "Input.dispatchDragEvent", event).await
}

/// Selects or deletes a prematurely committed Korean IME composition if a focus disturbance
/// occurred within the last 1s window on the same frame and active element.
pub(crate) async fn recover_premature_ime_commit(
    handle: &TabHandle,
    now: Instant,
) -> Result<bool, OpError> {
    let frame_id = handle.frame.as_ref().map(|f| f.frame_id.as_str());
    let Some(premature) = handle
        .with_tab(|t| t.ime.take_recovery_if_active(now, frame_id))
        .flatten()
    else {
        return Ok(false);
    };
    let action = handle
        .call_world(
            SELECT_PREMATURE_IME_FN,
            &[json!(premature), json!(RICH_EDITORS)],
        )
        .await
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned));
    match action.as_deref() {
        Some("selected") => Ok(true),
        Some("backspace") => {
            for _ in 0..premature.chars().count() {
                dispatch(
                    handle,
                    "Input.dispatchKeyEvent",
                    json!({"type": "rawKeyDown", "key": "Backspace", "commands": ["deleteBackward"]}),
                )
                .await?;
                dispatch(
                    handle,
                    "Input.dispatchKeyEvent",
                    json!({"type": "keyUp", "key": "Backspace"}),
                )
                .await?;
            }
            Ok(true)
        }
        _ => Ok(false),
    }
}

/// Dispatches `Input.imeSetComposition`, first recovering any prematurely committed composition
/// caused by a popup/tab focus disturbance within the 1s window and clamping selection offsets
/// to the UTF-16 code-unit length of `text`.
pub(crate) async fn ime_set_composition(
    handle: &TabHandle,
    text: &str,
    selection_start: i64,
    selection_end: i64,
) -> Result<(), OpError> {
    let _ = recover_premature_ime_commit(handle, Instant::now()).await?;
    let utf16_len = i64::try_from(text.encode_utf16().count()).unwrap_or(i64::MAX);
    let clamped_start = selection_start.clamp(0, utf16_len);
    let clamped_end = selection_end.clamp(clamped_start, utf16_len);
    if !text.is_empty() {
        let _ = handle.call_world(PIN_IME_TARGET_FN, &[]).await;
    }
    dispatch(
        handle,
        "Input.imeSetComposition",
        json!({
            "text": text,
            "selectionStart": clamped_start,
            "selectionEnd": clamped_end,
        }),
    )
    .await?;
    let frame_id = handle.frame.as_ref().map(|f| f.frame_id.clone());
    handle.with_tab(|t| t.ime.note_composition(text, frame_id));
    Ok(())
}

/// Dispatches `Input.insertText`, first recovering any prematurely committed composition caused by
/// a popup/tab focus disturbance within the 1s window.
pub(crate) async fn insert_text_with_ime_recovery(
    handle: &TabHandle,
    text: &str,
) -> Result<(), OpError> {
    let _ = recover_premature_ime_commit(handle, Instant::now()).await?;
    dispatch(handle, "Input.insertText", json!({"text": text})).await?;
    handle.with_tab(|t| t.ime.clear());
    Ok(())
}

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
    handle.with_tab(|t| t.ime.clear());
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
    handle.with_tab(|t| t.ime.clear());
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
                insert_text_with_ime_recovery(&self.on, &normalized[start..at]).await?;
                check_focus(&self.on, self.element).await?;
            }
            press_combo(&self.on, key, &[], self.element, None).await?;
            start = at + ch.len_utf8();
            if start < normalized.len() {
                check_focus(&self.on, self.element).await?;
            }
        }
        if start < normalized.len() {
            insert_text_with_ime_recovery(&self.on, &normalized[start..]).await?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::direct_cdp::security_fetch_webauthn_tests::{insert_tab, make_test_browser};
    use crate::direct_cdp::test_support::soon;
    use crate::direct_cdp::transport::{CdpError, CdpTarget, CdpTransport};
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct ImeRecorder {
        calls: Mutex<Vec<(String, Value)>>,
        select_result: Mutex<String>,
    }

    #[async_trait::async_trait]
    impl CdpTransport for ImeRecorder {
        async fn call(
            &self,
            _target: &CdpTarget,
            method: &str,
            params: Value,
            _deadline: Instant,
        ) -> Result<Value, CdpError> {
            self.calls
                .lock()
                .unwrap()
                .push((method.to_owned(), params.clone()));
            Ok(match method {
                "Page.createIsolatedWorld" => json!({"executionContextId": 7}),
                "Runtime.evaluate" => json!({"result": {"objectId": "fn-1"}}),
                "Runtime.callFunctionOn" => {
                    let out = self.select_result.lock().unwrap().clone();
                    json!({"result": {"value": out}})
                }
                _ => json!({}),
            })
        }

        fn is_closed(&self) -> bool {
            false
        }

        async fn close(&self) {}
    }

    #[test]
    fn ime_focus_disturbance_arms_for_1s_and_expires() {
        let base = soon();
        let mut state = ImeFocusState::default();
        // No active composition: disturbance must not arm recovery.
        state.note_focus_disturbance(base);
        assert_eq!(state.take_recovery_if_active(base, None), None);

        // Active Hangul composition disturbed -> recoverable within 1s on matching frame only.
        state.note_composition("하", None);
        state.note_focus_disturbance(base);
        assert_eq!(
            state.take_recovery_if_active(base + Duration::from_millis(200), Some("other-frame")),
            None
        );

        state.note_composition("하", None);
        state.note_focus_disturbance(base);
        assert_eq!(
            state.take_recovery_if_active(base + Duration::from_millis(500), None),
            Some("하".to_owned())
        );
        assert_eq!(
            state.take_recovery_if_active(base + Duration::from_millis(600), None),
            None
        );

        // Expired past 1s -> does not delete subsequent text.
        state.note_composition("한", None);
        state.note_focus_disturbance(base);
        assert_eq!(
            state.take_recovery_if_active(base + Duration::from_millis(1_001), None),
            None
        );
    }

    #[tokio::test]
    async fn korean_ime_recovers_premature_commit_before_composition_and_insert() {
        let recorder = Arc::new(ImeRecorder {
            calls: Mutex::default(),
            select_result: Mutex::new("selected".to_owned()),
        });
        let (browser, context, _events) = make_test_browser(recorder.clone(), Vec::new()).await;
        insert_tab(&browser, &context, "https://app.example/");
        let handle = TabHandle {
            browser: browser.clone(),
            tab_id: "tab-1".to_owned(),
            session_id: "sess-1".to_owned(),
            external_tab_id: None,
            request_id: "req-1".to_owned(),
            deadline: soon(),
            frame: None,
        };

        ime_set_composition(&handle, "하", 1, 1).await.unwrap();
        browser.note_focus_disturbance(None);
        ime_set_composition(&handle, "한", 1, 1).await.unwrap();
        browser.note_focus_disturbance(None);
        *recorder.select_result.lock().unwrap() = "backspace".to_owned();
        insert_text_with_ime_recovery(&handle, "한글")
            .await
            .unwrap();

        let methods: Vec<String> = recorder
            .calls
            .lock()
            .unwrap()
            .iter()
            .map(|(m, _)| m.clone())
            .collect();
        let ime_calls: Vec<usize> = methods
            .iter()
            .enumerate()
            .filter_map(|(i, m)| (m == "Input.imeSetComposition").then_some(i))
            .collect();
        assert_eq!(ime_calls.len(), 2);
        // Recovery call runs between the first composition (disturbed) and the second composition.
        assert!(
            methods[ime_calls[0]..ime_calls[1]]
                .iter()
                .any(|m| m == "Runtime.callFunctionOn")
        );
        // Rich-editor backspace recovery runs before Input.insertText.
        let insert_idx = methods
            .iter()
            .position(|m| m == "Input.insertText")
            .unwrap();
        assert!(
            methods[ime_calls[1]..insert_idx]
                .iter()
                .any(|m| m == "Input.dispatchKeyEvent")
        );
    }
}
