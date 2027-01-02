//! What a browser command does to the page, as the host declares it to the Chrome extension.
//!
//! The extension refuses changes on sign-in, one-time-code and payment pages and after a person hands a tab back. A
//! script call looks the same whether it reads or writes, so the host names its own reading scripts here. Everything
//! else, above all code an agent wrote, is an act.

use super::{oopif, ops, ops_input, ops_nav, paint_guard, scripts};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Effect {
    /// May change the page. Never sent: a command without an effect is one.
    Act,
    /// Reads only, or changes nothing the page or a person could keep.
    Read,
    /// The agent's own look at the page, which ends the wait after a hand-back.
    Observe,
    /// Scrolls a target into view and tests what a click there would hit.
    HitTest,
}

impl Effect {
    /// The wire name, None for an act.
    pub(crate) fn wire(self) -> Option<&'static str> {
        match self {
            Self::Act => None,
            Self::Read => Some("read"),
            Self::Observe => Some("observe"),
            Self::HitTest => Some("hit_test"),
        }
    }
}

pub(crate) const ORIGIN_FN: &str = "(function () { return String(window.origin); })";
/// Stops every animation the page's document, open shadow roots and readable frames run. chrome.debugger has no
/// Animation domain, so an attached Chrome tab is stilled from inside. The rates come back with MOVE_FN, or by the
/// timer when nobody can send it any more (it repeats, because the browser skips it while scripts are off).
pub(crate) const STILL_FN: &str = "(function () { var held = globalThis.__goat2_stilled__; if (!(held instanceof Map)) held = globalThis.__goat2_stilled__ = new Map(); function still(root) { root.getAnimations().forEach(function (a) { if (a.playState === 'finished') return; if (!held.has(a)) held.set(a, a.playbackRate); a.playbackRate = 0; }); root.querySelectorAll('*').forEach(function (el) { if (el.shadowRoot) still(el.shadowRoot); if (el.tagName === 'IFRAME' || el.tagName === 'FRAME') { var inner = null; try { inner = el.contentDocument; } catch (e) { inner = null; } if (inner) still(inner); } }); } still(document); clearInterval(held.timer); held.timer = setInterval(function () { held.forEach(function (rate, a) { a.playbackRate = rate; }); held.clear(); clearInterval(held.timer); }, 15000); return true; })";
pub(crate) const MOVE_FN: &str = "(function () { var held = globalThis.__goat2_stilled__; if (held instanceof Map) { held.forEach(function (rate, a) { a.playbackRate = rate; }); held.clear(); clearInterval(held.timer); } return true; })";

tokio::task_local! { static LOOKING: (); }
tokio::task_local! { static WATCHING: (); }
tokio::task_local! { static LOCAL_OWNER_VIEW: (); }

/// Runs a capture for a person's live view. It is no look of the agent's: the agent still has to observe the page after a
/// hand-back, and GOAT's control bar stays where the person can press it.
pub(crate) async fn watching<F: Future>(operation: F) -> F::Output {
    WATCHING.scope((), operation).await
}

/// Runs a capture for an authenticated local-owner self-view (sidebar preview on this machine).
/// Never set for remote viewers, paired phones, or agents.
pub(crate) async fn local_owner_view<F: Future>(operation: F) -> F::Output {
    LOCAL_OWNER_VIEW.scope((), operation).await
}

pub(crate) fn is_local_owner_view() -> bool {
    LOCAL_OWNER_VIEW.try_with(|()| ()).is_ok()
}

/// Runs the agent's own observe or read. The same page script also resolves selectors and waits, and those are no look.
pub(crate) async fn looking<F: Future>(operation: F) -> F::Output {
    LOOKING.scope((), operation).await
}

const READS: &[&str] = &[
    scripts::SENSITIVE_VALUES_FN,
    scripts::PRINT_TEXT_FN,
    scripts::SITE_PROBE_FN,
    scripts::CHALLENGE_PROBE_FN,
    scripts::FILE_INPUT_BY_ID_FN,
    scripts::QUERY_SELECTOR_FN,
    scripts::COLLECT_REDACTION_FN,
    scripts::MATCH_VALUE_BY_ID_FN,
    scripts::PAGE_WAIT_FN,
    scripts::DOM_SETTLE_FN,
    scripts::PAGE_WITNESS_FN,
    paint_guard::PAINT_READINESS_FN,
    ops_nav::TITLE_FN,
    ORIGIN_FN,
    ops::WATCH_START_FN,
    ops::WATCH_STOP_FN,
    ops::REPAINT_SETTLE_FN,
    ops::FILTER_IDS_IN_SCOPE_FN,
    STILL_FN,
    MOVE_FN,
    oopif::FRAME_BOX_FN,
    oopif::ELEMENT_ADDRESSES_FN,
    ops_input::PROBE_CHECKED_FN,
    ops_input::ACTIVE_INPUT_KIND_FN,
    ops_input::FRAMES_OF_ELEMENT_FN,
    ops_input::DRAG_SOURCE_FN,
    ops_input::HOLDS_FOCUS_FN,
];

/// The effect of one command. Only a call of a script listed here, unchanged, is anything but an act.
pub(crate) fn effect_of(method: &str, params: &Value) -> Effect {
    let function = params.get("functionDeclaration").and_then(Value::as_str);
    match function {
        Some(function) if method == "Runtime.callFunctionOn" => {
            if function == scripts::OBSERVE_FN {
                LOOKING
                    .try_with(|()| Effect::Observe)
                    .unwrap_or(Effect::Read)
            } else if function == scripts::CENTER_BY_ID_FN {
                Effect::HitTest
            } else if READS.contains(&function) {
                Effect::Read
            } else {
                Effect::Act
            }
        }
        _ if matches!(
            method,
            "Page.captureScreenshot"
                | "Page.startScreencast"
                | "Page.stopScreencast"
                | "Page.screencastFrameAck"
                | "Page.getLayoutMetrics"
                | "Page.getFrameTree"
        ) && WATCHING.try_with(|()| ()).is_ok() =>
        {
            Effect::Read
        }
        _ => Effect::Act,
    }
}
