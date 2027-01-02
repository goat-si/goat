//! set_value: the new text in place of all that a field held, and an answer that says whether the field holds it.

use super::super::ops::{on_heap, race_with_dialog};
use super::super::outcome::{dispatched_ok, lost_channel, refused};
use super::super::{pierce, scripts, tab::TabHandle};
use super::actions::{Documents, documents_of, focus_by_click, text_param};
use super::dispatch::{check_focus, expired};
use super::landing::Element;
use super::target::{Pinned, Target, parse_target, resolve_element};
use super::{Effect, field_step};
use serde_json::{Map, Value, json};
use unicode_normalization::UnicodeNormalization;

/// The outcome of a set_value by what the field holds after it. Only the value that was asked for confirms it. A field
/// that left with its page, or that a dialog hides, took the value, and nothing says what it holds.
pub(super) async fn outcome(
    handle: &TabHandle,
    on: &TabHandle,
    element: Element,
    text: &str,
    documents: &Documents,
) -> Value {
    let hidden = || on.with_tab(|t| t.dialog.is_some()) == Some(true);
    let unknown = dispatched_ok(&handle.request_id, None);
    if hidden() {
        return unknown;
    }
    let args = json!({"key": &handle.request_id, "phase": "took", "text": text, "set": true});
    let said = field_step(on, Some(element), scripts::REPLACE_FIELD_FN, args).await;
    let matches = match said.as_str() {
        "ok" => true,
        "differs" => false,
        "gone" => return unknown,
        "" if hidden() || documents_of(on) != *documents => return unknown,
        _ => return lost_channel(),
    };
    let mut outcome = dispatched_ok(&handle.request_id, Some(json!({"matches": matches})));
    if matches {
        scripts::attach_evidence(&mut outcome, &["observed:value_matches".to_owned()]);
    }
    outcome
}

/// How set_value writes: into a secret field too, and into an editor with its lines and tabs as keys.
#[derive(Clone, Copy)]
pub(super) struct Write<'a> {
    pub(super) keys: bool,
    /// How the agent named the field, which is a ref by now.
    pub(super) pinned: Pinned<'a>,
}

/// Select all, delete and type, for what takes keys and keeps its text to itself: a code editor, or a point.
async fn replace_text(
    handle: &TabHandle,
    target: &Target,
    pinned: Pinned<'_>,
    text: &str,
    translation: Option<(bool, bool)>,
    effect: &mut Effect,
) -> Value {
    let mut keyboard = match focus_by_click(handle, target, pinned, effect).await {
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

pub(super) async fn run(
    handle: &TabHandle,
    request: &Map<String, Value>,
    effect: &mut Effect,
) -> Value {
    let (Some(target), Some(text)) = (parse_target(request.get("target")), text_param(request))
    else {
        return refused("params_not_allowed");
    };
    if let Err(err) = goat2_host_secrets::refuse_vault_fill_marker(&text) {
        return refused(err.code);
    }
    if matches!(target, Target::Point(..) | Target::ScreenshotPoint(..)) {
        return replace_text(handle, &target, Pinned::Nothing, &text, None, effect).await;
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
    let value = json!({"backendNodeId": id, "text": normalized, "key": &handle.request_id});
    let (direct, translate_enter, translate_tab) =
        if let Some(raw_bid) = id.checked_sub(pierce::CLOSED_SHADOW_ID_OFFSET) {
            let admitted = raw_bid > 0
                && handle.with_tab(|t| t.pierced_closed_nodes.contains(&raw_bid)) == Some(true);
            if !admitted {
                return refused("field_mismatch");
            }
            let Ok(meta) = pierce::describe_closed_shadow_node(handle, raw_bid).await else {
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
            let args = [value];
            if handle.with_tab(|t| t.dialog.is_some()) == Some(true) {
                return refused("dialog_open");
            }
            let write = handle.call_world(scripts::SET_VALUE_BY_ID_FN, &args);
            let wrote = match race_with_dialog(handle, write).await {
                // The page asks about the value it was just given.
                Ok(None) => return dispatched_ok(&handle.request_id, None),
                Ok(Some(said)) => Ok(said),
                Err(error) => Err(error),
            };
            (wrote, true, true)
        };
    match direct {
        Ok(Value::String(s)) if s == "ok" => {
            outcome(handle, handle, Element::Walker(id), &normalized, &documents).await
        }
        Ok(Value::String(s)) if s == "rich_editor" => {
            let pinned = target.pinned();
            let target = Target::Ref(id);
            let set = Write {
                keys: translate_tab,
                pinned,
            };
            let wrote = on_heap(|| {
                super::replace_field(handle, Some(target.clone()), &text, Some(set), effect)
            })
            .await;
            if effect.started || wrote != refused("field_mismatch") {
                return wrote;
            }
            // A code editor keeps its text to itself: it takes keys, and nothing says what it holds then.
            let translation = Some((translate_enter, translate_tab));
            on_heap(|| replace_text(handle, &target, pinned, &text, translation, effect)).await
        }
        Ok(_) => refused("field_mismatch"),
        Err(_) => lost_channel(),
    }
}

#[cfg(test)]
#[path = "set_value_tests.rs"]
mod tests;
