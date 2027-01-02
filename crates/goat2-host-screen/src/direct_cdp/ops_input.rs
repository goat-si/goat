//! Input ops (parity with the retired Node helper's tabActions.ts and tabDrag.ts): click, hover,
//! type_text, press_key, scroll, set_value, drag, select, select_text, through CDP `Input.*` on
//! the tab session and the isolated-world element registry (element refs are ids assigned by the
//! observe walker in the same world).
//!
//! Effect semantics follow the TS: a refusal before anything touched the page, `unknown
//! lost_channel` once the effect may have started (scrolling an element into view counts).

use super::ops::race_with_dialog;
use super::outcome::{dispatched_ok, lost_channel, refused};
use super::tab::TabHandle;
use serde_json::{Map, Value, json};
use unicode_normalization::UnicodeNormalization;

mod actions;
mod checked;
mod dispatch;
mod drag;
mod hold;
mod landing;
mod set_value;
mod target;

pub(crate) use {
    checked::PROBE_CHECKED_FN,
    dispatch::{
        ACTIVE_INPUT_KIND_FN, ImeFocusState, ime_set_composition, insert_text_with_ime_recovery,
    },
    drag::DRAG_SOURCE_FN,
    landing::HOLDS_FOCUS_FN,
    target::FRAMES_OF_ELEMENT_FN,
};

use dispatch::{Press, check_focus, click_at, expired, mouse, press_combo};
use landing::{Element, HitTest, Landing, resolve_point};
#[cfg(test)]
pub(crate) use target::parse_role_selector;
pub(crate) use target::{
    RoleNameMatcher, Target, compile_role_regex, matches_role_name, parse_role_selector_spec,
    parse_target, resolve_node,
};
use target::{is_screenshot_point, resolve_clicked, resolve_element};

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

/// One click op on a target.
struct Click<'a> {
    button: &'a str,
    count: u64,
    modifiers: &'a [String],
    opens_chooser: bool,
    hold: Option<std::time::Duration>,
}

impl Click<'_> {
    fn hit(&self) -> HitTest<'_> {
        HitTest {
            button: self.button,
            file_input: self.opens_chooser,
        }
    }

    /// Clicks the target where it takes the click, or refuses.
    async fn press(
        &self,
        handle: &TabHandle,
        target: &Target,
        effect: &mut Effect,
        retry: Option<(&checked::Checkable, bool)>,
    ) -> Result<(), Value> {
        let landing = resolve_point(handle, target, Some(self.hit()), effect).await?;
        if let Some((check, want)) = retry
            && !check.still_needed(&landing.on, landing.element, want).await
        {
            return Err(effect.fail("field_mismatch"));
        }
        self.press_at(landing, effect).await
    }

    async fn press_at(&self, landing: Landing, effect: &mut Effect) -> Result<(), Value> {
        let Landing { on, x, y, .. } = landing;
        if expired(&on) || hold::too_long(&on, self.hold) {
            return Err(effect.fail("expired"));
        }
        effect.started = true;
        let press = Press {
            at: (x, y),
            button: self.button,
            count: self.count,
            modifiers: self.modifiers,
            hold: self.hold,
        };
        click_at(&on, press).await.map_err(|_| lost_channel())
    }
}

/// What a step of a field script said. A dialog the page opens ends a step without an answer, and no step follows it.
async fn field_step(on: &TabHandle, at: Option<Element>, script: &str, args: Value) -> String {
    let call = async {
        match at {
            Some(element) => element.call(on, script, args).await,
            None => on.call_world(script, &[args]).await,
        }
    };
    match race_with_dialog(on, call).await {
        Ok(Some(Value::String(said))) => said,
        _ => String::new(),
    }
}

/// Pastes text at the caret: the page gets a paste event first, and only what it leaves alone is inserted as text.
async fn paste(handle: &TabHandle, request: &Map<String, Value>, effect: &mut Effect) -> Value {
    let raw = request.get("target");
    let target = raw.and_then(|raw| parse_target(Some(raw)));
    let html = request.get("html").map_or(Some(false), Value::as_bool);
    let known = target.is_some() == raw.is_some()
        && !matches!(
            target,
            Some(Target::Point(..) | Target::ScreenshotPoint(..))
        );
    let text = actions::text_param(request).filter(|text| !text.is_empty());
    let (Some(text), Some(html), true) = (text, html, known) else {
        return refused("params_not_allowed");
    };
    let (on, id, element) = match &target {
        None => (handle.clone(), None, None),
        Some(target) => match actions::admitted_element(handle, target).await {
            Ok((on, id, element)) => (on, Some(id), Some(element)),
            Err(o) => return o,
        },
    };
    let step = async |phase: &str| {
        let args = json!({
            "key": &handle.request_id, "phase": phase, "text": text, "html": html, "focused": id.is_none(),
        });
        field_step(&on, element, super::scripts::PASTE_VIRTUAL_FN, args).await
    };
    match step("looks").await.as_str() {
        "ok" => {}
        why @ ("field_mismatch" | "redaction_refused") => return refused(why),
        _ => return refused("unavailable"),
    }
    if let Some(id) = id
        && let Err(o) = actions::focus_by_click(&on, &Target::Ref(id), effect).await
    {
        return o;
    }
    if expired(&on) {
        return effect.fail("expired");
    }
    let said = step("paste").await;
    match said.as_str() {
        "handled" => {}
        // Without a target nothing was clicked.
        "focus_mismatch" if id.is_none() => return refused("field_mismatch"),
        "focus_mismatch" => return refused("focus_mismatch"),
        "redaction_refused" => return json!({"kind": "unknown", "reason": "redaction_refused"}),
        _ => {
            let Some(plain) = said.strip_prefix("insert\n").filter(|_| !expired(&on)) else {
                return lost_channel();
            };
            let plain_norm = one_newline(plain);
            let insert = insert_text_with_ime_recovery(&on, &plain_norm);
            if !matches!(race_with_dialog(&on, insert).await, Ok(Some(_))) {
                return lost_channel();
            }
        }
    }
    took(handle, &step("took").await)
}

/// The outcome of what a field holds after a write. A page may format or cut what it is given.
fn took(handle: &TabHandle, said: &str) -> Value {
    match said {
        "ok" => dispatched_ok(&handle.request_id, None),
        "differs" => dispatched_ok(&handle.request_id, Some(json!({"matches": false}))),
        _ => lost_channel(),
    }
}

/// Text as the insert takes it: composed, with one kind of line break.
fn one_newline(text: &str) -> String {
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .nfc()
        .collect()
}

/// Replaces the text of a field with one insert, and says ok only when the field then holds something new. Until the
/// click nothing is sent. After it, text goes out only while the same field has the focus and, but for a set_value, is
/// no secret.
async fn replace_field(
    handle: &TabHandle,
    target: Option<Target>,
    text: &str,
    set: Option<set_value::Write>,
    effect: &mut Effect,
) -> Value {
    let Some(target) =
        target.filter(|t| !matches!(t, Target::Point(..) | Target::ScreenshotPoint(..)))
    else {
        return refused("params_not_allowed");
    };
    let keys = set.is_some_and(|set| set.keys);
    let text = one_newline(text);
    // An editor takes the text up to its first line break or tab, or a delete, and then the rest as it is typed.
    let head = text.find(['\n', '\t']).filter(|_| keys);
    let (first, rest) = text.split_at(head.unwrap_or(text.len()));
    let (on, id, element) = match actions::admitted_element(handle, &target).await {
        Ok(found) => found,
        Err(o) => return o,
    };
    let step = async |phase: &str| {
        let args = json!({
            "key": &handle.request_id, "phase": phase, "text": text, "first": first, "set": set.is_some(),
        });
        field_step(&on, Some(element), super::scripts::REPLACE_FIELD_FN, args).await
    };
    match step("looks").await.as_str() {
        "ok" => {}
        why @ ("field_mismatch" | "redaction_refused") => return refused(why),
        // Judging the field changes nothing in the page.
        _ => return refused("unavailable"),
    }
    let documents = actions::documents_of(&on);
    let mut keyboard = match actions::focus_by_click(&on, &Target::Ref(id), effect).await {
        Ok(focused) => focused,
        Err(o) => return o,
    };
    match step("marks").await.as_str() {
        "ok" if !expired(&on) => {}
        "focus_mismatch" => return refused("focus_mismatch"),
        "redaction_refused" => return json!({"kind": "unknown", "reason": "redaction_refused"}),
        _ => return lost_channel(),
    }
    let hidden = || on.with_tab(|t| t.dialog.is_some()) == Some(true);
    if hidden() {
        return lost_channel();
    }
    let sent = async {
        // Some editors cancel an insert of nothing.
        if first.is_empty() {
            press_combo(&on, "Backspace", &[], Some(element), None).await
        } else {
            insert_text_with_ime_recovery(&on, first).await
        }
    };
    let sent = race_with_dialog(&on, sent).await;
    if set.is_none() {
        return match sent {
            Ok(Some(())) => took(handle, &step("took").await),
            _ => lost_channel(),
        };
    }
    if sent.is_err() {
        return lost_channel();
    }
    if !rest.is_empty() {
        keyboard.translation = Some((true, true));
        // A dialog that one of the lines opens keeps the ones after it out.
        if step("going").await != "ok"
            || check_focus(&on, Some(element)).await.is_err()
            || !matches!(
                race_with_dialog(&on, keyboard.insert(rest)).await,
                Ok(Some(()))
            )
            || hidden()
        {
            return lost_channel();
        }
    }
    set_value::outcome(handle, &on, element, &text, &documents).await
}

/// Resolves and clicks a trigger target for `Page.fileChooserOpened` interception.
pub(crate) async fn click_target_for_chooser(
    handle: &TabHandle,
    target: &Target,
) -> Result<(), Value> {
    let click = Click {
        button: "left",
        count: 1,
        modifiers: &[],
        opens_chooser: true,
        hold: None,
    };
    click
        .press(handle, target, &mut Effect::default(), None)
        .await
}

/// Whether `op` is handled by this input module.
pub(crate) fn handles_op(op: &str) -> bool {
    matches!(
        op,
        "click"
            | "hover"
            | "type_text"
            | "press_key"
            | "scroll"
            | "set_value"
            | "drag"
            | "select"
            | "select_text"
            | "paste"
            | "ime_set_composition"
    )
}

/// Runs one input op.
pub(crate) async fn run(
    handle: &TabHandle,
    op: &str,
    request: &Map<String, Value>,
    _upload_roots: &[std::path::PathBuf],
) -> Value {
    // An open dialog holds every input back until it is answered.
    if handle.with_tab(|t| t.dialog.is_some()) == Some(true) {
        return refused("dialog_open");
    }
    let mut effect = Effect::default();
    match op {
        "click" => actions::run_click(handle, request, &mut effect).await,
        "hover" => actions::run_hover(handle, request, &mut effect).await,
        "type_text" => actions::run_type_text(handle, request, &mut effect).await,
        "paste" => paste(handle, request, &mut effect).await,
        "press_key" => actions::run_press_key(handle, request, &mut effect).await,
        "scroll" => actions::run_scroll(handle, request, &mut effect).await,
        "set_value" => set_value::run(handle, request, &mut effect).await,
        "select" => actions::run_select(handle, request).await,
        "select_text" => actions::run_select_text(handle, request).await,
        "drag" => drag::run(handle, request).await,
        "ime_set_composition" => {
            let Some(text) = request.get("text").and_then(Value::as_str) else {
                return refused("params_not_allowed");
            };
            let sel_start = request
                .get("selectionStart")
                .and_then(Value::as_i64)
                .unwrap_or(text.encode_utf16().count() as i64);
            let sel_end = request
                .get("selectionEnd")
                .and_then(Value::as_i64)
                .unwrap_or(sel_start);
            match ime_set_composition(handle, text, sel_start, sel_end).await {
                Ok(()) => dispatched_ok(&handle.request_id, None),
                Err(_) => lost_channel(),
            }
        }
        _ => refused("unsupported_op"),
    }
}

#[cfg(test)]
use {dispatch::parse_modifiers, tokio::time::Instant};

#[cfg(test)]
#[path = "ops_input_tests.rs"]
mod tests;

#[cfg(test)]
#[tokio::test]
async fn keyboard_and_click_wait_for_the_named_control() {
    use super::test_support::*;
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(html(r#"<!doctype html><body style="margin:0">
        <button id="behind">Behind</button><div role="dialog" style="position:fixed;inset:0 0 auto;height:45px">Sign in</div>
        <div style="margin-top:80px"><input id="other" oninput="out.textContent='wrong'">
        <label id="reassign" for="leaves" onclick="this.htmlFor='other';other.focus()">Change field</label>
        <label id="redirect"><input onfocus="other.focus()"></label><span id="wrap"><input oninput="out.textContent+=this.value"></span></div>
        <textarea id="leaves" onkeydown="other.focus()"></textarea><textarea id="asks" onkeydown="confirm('Continue?')"></textarea><button id="confirms" onclick="requestAnimationFrame(() => confirm())">Delete</button><p id="out">got:</p>
        <div style="position:relative;margin-top:150vh"><button id="late" onclick="this.animate([], 450).finished.then(() => next.hidden=false)">Ready</button><button id="next" hidden>Next</button>
        <div id="cover" style="position:absolute;inset:0">Loading</div></div>
        <script>addEventListener('scroll', () => requestAnimationFrame(() => cover.remove()), {once:true})</script>"#)).await;
    let tab = open(&port, &server.url("/")).await;
    let act = async |op: &str, selector: &str| {
        let text = if matches!(selector, "#leaves" | "#asks") {
            "a\nsecond"
        } else {
            "x"
        };
        let args = json!({"tabRef":tab, "target":{"kind":"selector", "selector":selector}, "key":if selector == "#other" { "ArrowLeft" } else { "a" }, "text":text, "timeoutMs":1000});
        port.dispatch_for_test(
            thread().as_str(),
            op,
            selector,
            args.as_object().unwrap(),
            soon(),
        )
        .await
    };
    for op in ["type_text", "press_key"] {
        assert_eq!(
            act(op, "#redirect").await,
            refused("focus_mismatch"),
            "{op}"
        );
        assert_eq!(act(op, "#wrap").await["kind"], "ok", "{op}");
    }
    let idle = act("press_key", "#other").await;
    assert!(idle["kind"] == "ok" && idle["value"].is_null(), "{idle}");
    assert!(read_until(&port, &tab, "got:x").await);
    assert_eq!(
        act("type_text", "#reassign").await,
        refused("focus_mismatch")
    );
    assert_eq!(act("click", "#behind").await, refused("occluded"));
    let late = act("click", "#late").await;
    assert_eq!(late["kind"], "ok");
    assert!(!late.to_string().contains("observed:dom_mutated"));
    assert_eq!(act("click", "#next").await["kind"], "ok");
    assert_eq!(act("type_text", "#leaves").await, lost_channel());
    assert!(read_until(&port, &tab, "got:x").await);
    // An interrupted edit holds the tab until the agent observes it.
    let observe = || send(&port, json!({"op":"observe", "tabRef":tab}));
    ok_parts(observe().await);
    let interrupted =
        tokio::time::timeout(std::time::Duration::from_secs(5), act("type_text", "#asks")).await;
    assert_eq!(interrupted.unwrap(), lost_channel());
    assert_eq!(
        ok_parts(observe().await).1.unwrap()["dialog"]["type"],
        "confirm"
    );
    ok_parts(send(&port, json!({"op":"dialog", "tabRef":tab, "accept":false})).await);
    // The dialog that the click opened swallows the key.
    assert_eq!(act("press_key", "#confirms").await, lost_channel());
    port.shutdown().await;
}
