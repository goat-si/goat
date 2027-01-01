//! click({ checked }): what state the target is in, and whether the click left it in the wanted one
//! (the desktop's ScreenTabCheckedClick.ts). Nothing here waits on the call's deadline.

use super::super::ops::{ActionabilityRetry, challenge, race_with_dialog};
use super::super::outcome::{dispatched_ok, refused};
use super::super::tab::{Controller, OpError, TabHandle};
use super::landing::Element;
use super::{Click, Effect, Target, resolve_element};
use serde_json::{Map, Value, json};
use std::time::Duration;
use tokio::time::Instant;

/// What a checked click may spend after its first click: state reads, one retry and its reads.
const VERIFY_BUDGET: Duration = Duration::from_millis(2_500);
/// How long the page has to show a click's effect before the click counts as not taken.
const SETTLE: Duration = Duration::from_millis(400);

/// Read-only isolated-world probe: { checked: boolean | "mixed", disabled }, "not_checkable" or "not_found".
pub(crate) const PROBE_CHECKED_FN: &str = "(function(args, node) { var el = node || null; if (!el) { var reg = globalThis.__goat2_isolated_reg__; if (!reg || !(reg.idToEl instanceof Map)) return 'not_found'; var ref = reg.idToEl.get(args.backendNodeId); el = ref && typeof WeakRef === 'function' && ref instanceof WeakRef ? ref.deref() : ref; } if (!el || !el.isConnected || el.nodeType !== 1) return 'not_found'; var tag = (el.tagName || '').toUpperCase(); var type = tag === 'INPUT' ? (el.type || '').toLowerCase() : ''; var role = (el.getAttribute('role') || '').toLowerCase(); var disabled = Element.prototype.matches.call(el, ':disabled') || el.getAttribute('aria-disabled') === 'true'; if (type === 'checkbox' || type === 'radio') return { checked: el.indeterminate ? 'mixed' : Boolean(el.checked), disabled: disabled }; var ac = el.getAttribute('aria-checked'); if (ac === 'true') return { checked: true, disabled: disabled }; if (ac === 'false') return { checked: false, disabled: disabled }; if (ac === 'mixed') return { checked: 'mixed', disabled: disabled }; if (role === 'checkbox' || role === 'radio' || role === 'switch') return { checked: false, disabled: disabled }; return 'not_checkable'; })";

/// The checkable element of a checked click, on the document it was found in.
pub(super) struct Checkable {
    on: TabHandle,
    element: Element,
    document: Option<u64>,
    replaced: bool,
}

fn document_of(handle: &TabHandle) -> Option<u64> {
    handle.with_tab(|t| t.doc_generation)
}

async fn probe(on: &TabHandle, element: Element) -> Result<Value, OpError> {
    element.call(on, PROBE_CHECKED_FN, json!({})).await
}

fn already(handle: &TabHandle, want: bool) -> Value {
    let verification = json!({"verdict": "confirmed", "evidence": ["observed:already_in_state"]});
    let value = json!({"pressed": false, "checked": want, "_verification": verification});
    dispatched_ok(&handle.request_id, Some(value))
}

/// Checks that the target can be brought to want. Err holds the answer when no click is needed or possible.
pub(super) async fn find(
    handle: &TabHandle,
    on: TabHandle,
    id: u64,
    want: bool,
) -> Result<Checkable, Value> {
    let element = Element::admitted(&on, id)?;
    let state = match probe(&on, element).await {
        Ok(state) => state,
        Err(OpError::Expired) => return Err(refused("expired")),
        Err(_) => return Err(refused("unavailable")),
    };
    match &state["checked"] {
        Value::Bool(now) if *now == want => Err(already(handle, want)),
        Value::Bool(_) | Value::String(_) if state["disabled"] != true => Ok(Checkable {
            on,
            element,
            document: document_of(handle),
            replaced: false,
        }),
        _ => Err(refused("field_mismatch")),
    }
}

impl Checkable {
    /// The answer when the page itself brought the element to want while its click waited.
    pub(super) async fn came_by_itself(&self, handle: &TabHandle, want: bool) -> Option<Value> {
        let state = race_with_dialog(handle, probe(&self.on, self.element)).await;
        let is_there = matches!(state, Ok(Some(state)) if state["checked"] == want);
        (is_there && document_of(handle) == self.document).then(|| already(handle, want))
    }

    /// Reads the state until it is want or until passes; answers the last one read. None when a dialog, a
    /// navigation or a removed element leaves nothing to read.
    async fn read_until(
        &mut self,
        handle: &TabHandle,
        target: &Target,
        want: bool,
        until: Instant,
    ) -> Option<Value> {
        let mut pace = ActionabilityRetry::default();
        let mut last = None;
        loop {
            let read = tokio::time::timeout_at(
                until,
                race_with_dialog(handle, probe(&self.on, self.element)),
            )
            .await;
            // Another document gives out the same ids for other elements.
            if document_of(handle) != self.document {
                return None;
            }
            match read {
                Ok(Ok(Some(state))) if state["checked"] == json!(want) => return Some(json!(want)),
                Ok(Ok(Some(Value::Object(state)))) => last = state.get("checked").cloned(),
                // The page drew the control anew: a selector finds the new one.
                Ok(Ok(Some(_))) if matches!(target, Target::Selector(_)) => {
                    self.replaced = true;
                    last = None;
                    let found =
                        tokio::time::timeout_at(until, resolve_element(handle, target)).await;
                    if let Ok(Ok((on, id))) = found
                        && let Ok(element) = Element::admitted(&on, id)
                    {
                        (self.on, self.element) = (on, element);
                    }
                }
                Err(_) => return last,
                Ok(_) => return None,
            }
            if Instant::now() >= until {
                return last;
            }
            pace.pause(until).await;
        }
    }

    /// The same document, still driven by the agent, with no dialog in the way.
    fn may_click_again(&self, handle: &TabHandle) -> bool {
        let free = handle.with_tab(|t| t.dialog.is_none() && t.controller == Controller::Agent);
        !self.replaced && free == Some(true) && document_of(handle) == self.document
    }

    // Resolving a selector and scrolling it into view can outlast a delayed
    // first click. Check the actual landing node again before sending input.
    pub(super) async fn still_needed(
        &self,
        on: &TabHandle,
        element: Option<Element>,
        want: bool,
    ) -> bool {
        if element != Some(self.element) || on.frame != self.on.frame || !self.may_click_again(on) {
            return false;
        }
        matches!(race_with_dialog(on, probe(on, self.element)).await,
            Ok(Some(state)) if state["checked"] == json!(!want) && state["disabled"] == false)
            && self.may_click_again(on)
    }

    /// The answer after the first click went out: the state read back, after one more click when the first did
    /// not take.
    pub(super) async fn settle(
        mut self,
        handle: &TabHandle,
        target: &Target,
        click: &Click<'_>,
        want: bool,
    ) -> Value {
        let until = (Instant::now() + VERIFY_BUDGET).min(handle.deadline);
        let first_by = (Instant::now() + SETTLE).min(until);
        let mut state = self.read_until(handle, target, want, first_by).await;
        let unchanged = state == Some(json!(!want));
        let bounded = TabHandle {
            deadline: until,
            ..handle.clone()
        };
        // The first click may have brought up a challenge, and only a person clicks then.
        if unchanged
            && Instant::now() < until
            && challenge::refusal(&bounded, "click", &Map::new())
                .await
                .is_none()
            && self.may_click_again(handle)
        {
            let mut effect = Effect::default();
            match click
                .press(&bounded, target, &mut effect, Some((&self, want)))
                .await
            {
                Ok(()) => {
                    let again = self.read_until(handle, target, want, until).await;
                    state = again.or(state.filter(|_| self.may_click_again(handle)));
                }
                // Nothing of the retry was clicked. It may have waited, so the state is read once more.
                Err(outcome) if outcome["kind"] == "refused" => {
                    let soon = Instant::now() + std::time::Duration::from_millis(200);
                    let again = self.read_until(handle, target, want, soon.min(until)).await;
                    state = again.or(state.filter(|_| self.may_click_again(handle)));
                }
                Err(outcome) => return outcome,
            }
        }
        let mut value = json!({"pressed": true});
        if let Some(state) = state {
            if state != json!(want) {
                value["suspected_noop"] = json!(true);
                value["_verification"] = json!({"verdict": "suspected_noop", "evidence": ["observed:checked_unchanged"]});
            }
            value["checked"] = state;
        }
        dispatched_ok(&handle.request_id, Some(value))
    }
}
