//! Arguments and replies for the browser test calls: tab.emulate, tab.network, tab.wsFrames and
//! tab.analyze, plus the end-of-cell emulation reset.
//!
//! Options parse straight into the checked contract types, so a value outside their bounds is
//! refused here and nothing is sent. Emulation is cell-scoped: every tab a cell emulated gets
//! `emulate {reset: true}` once the cell ends, whatever way it ends, so a person never inherits
//! an agent's viewport, theme or offline override.

use super::*;
use goat2_contracts::screen_relay::{ScreenTabEmulation, ScreenTabNetworkQuery, ScreenTabWsQuery};

/// How long the end-of-cell reset waits for each tab's answer.
const EMULATION_RESET_BUDGET: std::time::Duration = std::time::Duration::from_secs(3);

/// The call's options without the target the cell added.
fn options(args: &Value) -> Value {
    let mut object = args.as_object().cloned().unwrap_or_default();
    object.remove("targetRef");
    Value::Object(object)
}

pub(super) fn emulate_request(
    args: &Value,
    tab_ref: &ScreenTabRef,
) -> Result<ScreenTabRequest, Value> {
    serde_json::from_value::<ScreenTabEmulation>(options(args))
        .map(|emulation| ScreenTabRequest::Emulate {
            tab_ref: tab_ref.clone(),
            emulation,
        })
        .map_err(|_| {
            invalid_arg(
                "emulate takes viewport {width, height: 100..4096, deviceScaleFactor?: 0.5..4, isMobile?, hasTouch?}, colorScheme (light | dark | no-preference), reducedMotion (reduce | no-preference), javaScriptEnabled, offline, latencyMs (0..10000), or reset: true alone; nothing was sent.",
                "Pass at least one of those options, for example tab.emulate({ viewport: { width: 390, height: 844, isMobile: true }, colorScheme: \"dark\" }).",
            )
        })
}

pub(super) fn network_request(
    args: &Value,
    tab_ref: &ScreenTabRef,
) -> Result<ScreenTabRequest, Value> {
    serde_json::from_value::<ScreenTabNetworkQuery>(options(args))
        .map(|query| ScreenTabRequest::Network {
            tab_ref: tab_ref.clone(),
            query,
        })
        .map_err(|_| {
            invalid_arg(
                "network takes url (substring), method (letters), status (100..599), resourceType, failedOnly and limit (1..200); nothing was sent.",
                "Pass only those filters, for example tab.network({ failedOnly: true }).",
            )
        })
}

pub(super) fn ws_frames_request(
    args: &Value,
    tab_ref: &ScreenTabRef,
) -> Result<ScreenTabRequest, Value> {
    serde_json::from_value::<ScreenTabWsQuery>(options(args))
        .map(|query| ScreenTabRequest::WsFrames {
            tab_ref: tab_ref.clone(),
            query,
        })
        .map_err(|_| {
            invalid_arg(
                "wsFrames takes url (substring), direction (sent | received) and limit (1..200); nothing was sent.",
                "Pass only those filters, for example tab.wsFrames({ direction: \"received\", limit: 20 }).",
            )
        })
}

pub(super) fn analyze_request(
    args: &Value,
    tab_ref: &ScreenTabRef,
) -> Result<ScreenTabRequest, Value> {
    if options(args).as_object().is_some_and(|o| !o.is_empty()) {
        return Err(invalid_arg(
            "analyze takes no options; nothing was sent.",
            "Call tab.analyze() with no arguments.",
        ));
    }
    Ok(ScreenTabRequest::Analyze {
        tab_ref: tab_ref.clone(),
    })
}

/// Forgets every picture of a tab whose page is about to be laid out again, whichever binding it
/// was delivered to. Its pixels are then refused until the next screenshot.
pub(super) fn forget_pictures(table: &mut super::super::child::Bindings, tab_ref: &ScreenTabRef) {
    for stored in table.tabs.values_mut() {
        if stored.tab.tab_id == tab_ref.tab_id {
            stored.shots.clear();
        }
    }
}

/// Remembers that this cell emulated the tab (the latest ref wins), so the cell end resets it.
pub(super) fn note_emulated(
    tabs: &Mutex<super::super::child::Bindings>,
    tab_ref: &ScreenTabRef,
    emulation: &ScreenTabEmulation,
) -> bool {
    // offline and latencyMs leave the page where it is.
    let lays_out = emulation.java_script_enabled.is_some()
        || emulation.viewport.is_some()
        || emulation.color_scheme.is_some()
        || emulation.reduced_motion.is_some();
    let mut table = tabs
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let added = emulation.java_script_enabled == Some(false)
        && table
            .script_overrides
            .insert(tab_ref.tab_id.as_str().to_owned());
    if lays_out {
        forget_pictures(&mut table, tab_ref);
    }
    let before = table
        .emulated_tabs
        .iter()
        .any(|(known, lays_out)| known.tab_id == tab_ref.tab_id && *lays_out);
    table
        .emulated_tabs
        .retain(|(known, _)| known.tab_id != tab_ref.tab_id);
    table
        .emulated_tabs
        .push((tab_ref.clone(), lays_out || before));
    added
}

/// Forgets a tab whose emulation was just cleared by the cell itself.
pub(super) fn note_reset(tabs: &Mutex<super::super::child::Bindings>, tab_ref: &ScreenTabRef) {
    let mut table = tabs
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    forget_pictures(&mut table, tab_ref);
    table.script_overrides.remove(tab_ref.tab_id.as_str());
    table
        .emulated_tabs
        .retain(|(known, _)| known.tab_id != tab_ref.tab_id);
}

/// A network or ws_frames reply cut to the cell's return budget: the oldest entries go first and
/// `truncated` says so.
pub(super) fn fit_entries(mut value: Value, truncated: bool, max_bytes: usize) -> Value {
    if !value.is_object() {
        value = json!({});
    }
    let mut cut = truncated || value["truncated"] == true;
    while serde_json::to_vec(&value).map_or(0, |b| b.len()) > max_bytes {
        let Some(entries) = value.get_mut("entries").and_then(Value::as_array_mut) else {
            break;
        };
        if entries.is_empty() {
            break;
        }
        let drop = entries.len().div_ceil(8);
        entries.drain(..drop);
        cut = true;
    }
    value["truncated"] = json!(cut);
    value
}

/// Clears emulation on every tab the cell emulated. The supervisor calls it after every cell,
/// stopped cells included. A refusal (closed tab, replaced guest, person in control) needs no
/// retry here: the desktop then owns the clear and retries it until it lands (a JS dialog
/// defers it until the dialog closes). A picture taken under an emulated layout does not outlive
/// it: the agent sees it only after this, when its pixels lie elsewhere on the page.
pub(in crate::screen) async fn reset_cell_emulation(
    port: Option<&dyn TabPort>,
    thread: &str,
    bindings: &Mutex<super::super::child::Bindings>,
) -> usize {
    let tabs = {
        let mut table = bindings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let tabs = table.emulated_tabs.clone();
        for (tab_ref, _) in tabs.iter().filter(|(_, lays_out)| *lays_out) {
            forget_pictures(&mut table, tab_ref);
        }
        tabs
    };
    let Some(port) = port else {
        return 0;
    };
    let thread = goat2_contracts::ThreadId::new(thread);
    let mut sent = 0;
    for (tab_ref, _) in tabs {
        let reset = ScreenTabEmulation {
            reset: Some(true),
            ..ScreenTabEmulation::default()
        };
        let request = ScreenTabRequest::Emulate {
            tab_ref: tab_ref.clone(),
            emulation: reset,
        };
        use goat2_contracts::screen_relay::ScreenTabRefusalReason::{
            NotInControl, StaleGeneration, TabClosed, UserInControl,
        };
        let cleared = match port
            .send(&thread, request, Instant::now() + EMULATION_RESET_BUDGET)
            .await
        {
            TabSend::Answered(ScreenTabOutcome::Ok { value, .. }) => {
                !value.is_some_and(|v| v.as_value()["clearPending"] == true)
            }
            TabSend::Answered(ScreenTabOutcome::Refused {
                // Explicit takeover transfers cleanup to the desktop emulation
                // keeper. Waiting here for another agent reset prevents claim().
                reason: TabClosed | StaleGeneration | UserInControl | NotInControl,
                ..
            }) => true,
            _ => false,
        };
        let mut table = bindings.lock().unwrap_or_else(|e| e.into_inner());
        if cleared || !table.script_overrides.contains(tab_ref.tab_id.as_str()) {
            table.script_overrides.remove(tab_ref.tab_id.as_str());
            table
                .emulated_tabs
                .retain(|(known, _)| known.tab_id != tab_ref.tab_id);
        }
        sent += 1;
    }
    sent
}
