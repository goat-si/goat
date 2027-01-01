//! Dismissal and field replacement can remove the original control before readback (live field
//! retro 20261211.1). Resolve `partial` or `unverifiable` only from a complete post-input
//! process listing proving window closure or the driver's end-of-edit commit for this write.
//! Other rows may show suggestions or search results. Transport loss, timeout and host refusals
//! remain ambiguous.

use serde_json::{Map, Value};

use super::driver_replies::{DispatchCategory, DispatchResult};
use super::observe_read::DesktopRow;
use super::window_intent::{WindowIntent, window_intent_of};
use crate::cua::action_outcome::{
    ActionOutcomeInput, EffectKind, OutcomeStatus, classify_action_outcome,
};
use crate::cua::js::js_trim;
use crate::cua::screen_error::ScreenRunError;

/// The change an input is expected to make that hides its own target from the driver.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExpectedChange {
    /// The input closes the bound window (its close button, a Close/Done/OK/Cancel button, cmd+w).
    Dismissal,
    /// A typed or set value the control reshapes (rename field, token field).
    Reconfiguration,
}

/// Evidence lines a confirmed expected change adds to the receipt.
pub const DISMISSAL_EVIDENCE: &str = "observed:expected_dismissal";
pub const RECONFIGURATION_EVIDENCE: &str = "observed:expected_reconfiguration";
pub const WINDOW_CLOSED_EVIDENCE: &str = "observed:window_closed";
pub const COMMITTED_EVIDENCE: &str = "driver:committed=committed";

/// Only `committed: "committed"` proves the edit ended successfully (ActionCommit::Committed).
pub fn driver_committed_the_edit(reply: &Value) -> bool {
    reply
        .get("result")
        .and_then(|r| r.get("structuredContent"))
        .and_then(|s| s.get("committed"))
        .and_then(Value::as_str)
        == Some("committed")
}

/// Button names whose press is meant to close the window that holds them.
const DISMISS_LABELS: [&str; 14] = [
    "close button",
    "닫기 버튼",
    "close",
    "닫기",
    "close tab",
    "탭 닫기",
    "close window",
    "창 닫기",
    "done",
    "완료",
    "ok",
    "확인",
    "cancel",
    "취소",
];

/// WinUI3 / WPF / Win32 AutomationIds for close controls (ASCII lowercased).
const DISMISS_IDS: [&str; 5] = [
    "closebutton",
    "close",
    "part_closebutton",
    "closetabbutton",
    "closewindowbutton",
];

fn is_button(role: &str) -> bool {
    let lower = role.to_ascii_lowercase();
    lower.strip_prefix("ax").unwrap_or(&lower) == "button"
}

fn is_dismiss_button(row: &DesktopRow) -> bool {
    is_button(&row.role)
        && (DISMISS_LABELS.contains(&js_trim(&row.name).to_lowercase().as_str())
            || row
                .id
                .as_deref()
                .is_some_and(|id| DISMISS_IDS.contains(&js_trim(id).to_ascii_lowercase().as_str())))
}

fn is_windows_close_chord(forwarded: &Map<String, Value>) -> bool {
    let raw = forwarded
        .get("key")
        .and_then(Value::as_str)
        .map(str::to_lowercase)
        .unwrap_or_default();
    let parts: Vec<String> = if crate::cua::js::utf16_len(&raw) > 1 && raw.contains('+') {
        raw.split('+')
            .filter(|p| !p.is_empty())
            .map(str::to_owned)
            .collect()
    } else {
        vec![raw]
    };
    let key = parts.last().map(String::as_str).unwrap_or_default();
    let mut mods: Vec<String> = parts[..parts.len().saturating_sub(1)].to_vec();
    if let Some(extra) = forwarded.get("modifiers").and_then(Value::as_array) {
        mods.extend(
            extra
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_lowercase),
        );
    }
    if mods.is_empty() {
        return false;
    }
    let only_alt = mods.iter().all(|m| matches!(m.as_str(), "alt" | "option"));
    let only_ctrl = mods
        .iter()
        .all(|m| matches!(m.as_str(), "ctrl" | "control"));
    (key == "f4" && only_alt) || (key == "w" && only_ctrl)
}

/// The value a write leaves in its control: the typed text without the trailing line break that
/// commits it (a token field's "Work\n" shows as "Work").
pub fn committed_value(written: &str) -> &str {
    written.trim_end_matches(['\n', '\r'])
}

/// The expected change of an input, from what it targeted: None for every other input.
pub fn expected_change_of(
    tool: &str,
    forwarded: &Map<String, Value>,
    acted: Option<&DesktopRow>,
    hit_close: bool,
    written: Option<&str>,
) -> Option<ExpectedChange> {
    match tool {
        "click" => {
            (hit_close || acted.is_some_and(is_dismiss_button)).then_some(ExpectedChange::Dismissal)
        }
        "press_key" => (window_intent_of(tool, forwarded, None) == Some(WindowIntent::Close)
            || is_windows_close_chord(forwarded))
        .then_some(ExpectedChange::Dismissal),
        "type_text" | "type_text_chars" | "set_value" => written
            .map(committed_value)
            .is_some_and(|value| !js_trim(value).is_empty())
            .then_some(ExpectedChange::Reconfiguration),
        _ => None,
    }
}

/// Whether the driver itself answered and said its check was inconclusive: an `unverifiable` or
/// `partial` effect in a tool result. A lost or timed-out call (`unknown_outcome` status), a call GOAT
/// refused (`not_started`), a JSON-RPC error or a terminal stop never qualify.
pub fn driver_reported_ambiguous_effect(reply: &Value, error: &ScreenRunError) -> bool {
    let effect = reply
        .get("result")
        .and_then(|r| r.get("structuredContent"))
        .and_then(|s| s.get("effect"))
        .and_then(Value::as_str);
    matches!(error.code, "unknown_outcome" | "downstream_failure")
        && reply.get("error").is_none()
        && !matches!(
            reply.get("status").and_then(Value::as_str),
            Some("unknown_outcome" | "not_started")
        )
        && matches!(effect, Some("unverifiable" | "partial"))
}

/// The result once the host proved the expected change: confirmed, with the proof as evidence.
pub fn confirmed_by_expected_change(
    mut result: DispatchResult,
    change: ExpectedChange,
    proof: Vec<String>,
) -> DispatchResult {
    result.category = DispatchCategory::Confirmed;
    result.safety = classify_action_outcome(
        ActionOutcomeInput::new(EffectKind::Write, OutcomeStatus::Completed).dispatched(true),
    );
    result.recovery_action = None;
    let marker = match change {
        ExpectedChange::Dismissal => DISMISSAL_EVIDENCE,
        ExpectedChange::Reconfiguration => RECONFIGURATION_EVIDENCE,
    };
    for line in proof.into_iter().chain(std::iter::once(marker.to_owned())) {
        if !result.evidence.contains(&line) {
            result.evidence.push(line);
        }
    }
    result.evidence.truncate(16);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cua::desktop::driver_replies::driver_result;
    use crate::cua::screen_error::fail;
    use serde_json::json;

    fn map(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap_or_default()
    }

    #[test]
    fn only_dismissing_and_value_writing_inputs_expect_a_change() {
        let none = Map::new();
        let row = |role: &str, name: &str, id: Option<&str>| DesktopRow {
            role: role.into(),
            name: name.into(),
            id: id.map(str::to_owned),
            driver_token: "t".into(),
            ..DesktopRow::default()
        };
        let dismiss = Some(ExpectedChange::Dismissal);
        for (role, name, id, want) in [
            ("AXButton", "close button", None, dismiss),
            ("AXButton", "Close", None, dismiss),
            ("AXButton", "Close Tab", None, dismiss),
            ("AXButton", "탭 닫기", None, dismiss),
            ("AXButton", "Close Window", None, dismiss),
            ("AXButton", "창 닫기", None, dismiss),
            ("AXButton", " Done ", None, dismiss),
            ("AXButton", "OK", None, dismiss),
            ("AXButton", "취소", None, dismiss),
            ("AXButton", "닫기 버튼", None, dismiss),
            ("Button", "", Some("CloseButton"), dismiss),
            ("Button", "", Some("Close"), dismiss),
            ("Button", "", Some("PART_CloseButton"), dismiss),
            ("Button", "", Some("CloseTabButton"), dismiss),
            ("Button", "", Some("CloseWindowButton"), dismiss),
            ("Text", "Close", Some("CloseButton"), None),
            ("AXButton", "Apply", None, None),
            ("AXButton", "Close Tab Group", None, None),
            ("AXButton", "Save", None, None),
            ("AXButton", "Delete", None, None),
            ("AXStaticText", "Close", None, None),
        ] {
            let target = row(role, name, id);
            assert_eq!(
                expected_change_of("click", &none, Some(&target), false, None),
                want,
                "{role}:{name}:{id:?}"
            );
        }
        assert_eq!(
            expected_change_of("click", &none, None, true, None),
            dismiss
        );
        for (chord, want) in [
            (json!({"key": "cmd+w"}), dismiss),
            (json!({"key": "alt+f4"}), dismiss),
            (json!({"key": "f4", "modifiers": ["option"]}), dismiss),
            (json!({"key": "ctrl+w"}), dismiss),
            (json!({"key": "w", "modifiers": ["control"]}), dismiss),
            (json!({"key": "Return"}), None),
            (json!({"key": "ctrl+q"}), None),
            (json!({"key": "ctrl+shift+w"}), None),
            (json!({"key": "w", "modifiers": ["control", "shift"]}), None),
            (json!({"key": "ctrl+alt+f4"}), None),
            (
                json!({"key": "f4", "modifiers": ["control", "option"]}),
                None,
            ),
        ] {
            assert_eq!(
                expected_change_of("press_key", &map(chord.clone()), None, false, None),
                want,
                "{chord}"
            );
        }
        assert_eq!(
            expected_change_of("type_text", &none, None, false, Some("Work\n")),
            Some(ExpectedChange::Reconfiguration)
        );
        for empty in ["", "\n", " \r\n"] {
            assert_eq!(
                expected_change_of("type_text", &none, None, false, Some(empty)),
                None,
                "{empty:?}"
            );
        }
        assert_eq!(
            expected_change_of("drag", &none, None, true, Some("x")),
            None
        );
        assert_eq!(committed_value("Work\r\n"), "Work");
    }

    #[test]
    fn only_the_drivers_own_inconclusive_answer_qualifies() {
        let unknown = || {
            let mut error = fail("unknown_outcome", "x");
            error.effect_started = true;
            error
        };
        let answered = |effect: &str| json!({"status":"settled","result":{"isError":true,"structuredContent":{"effect":effect,"code":"ax_action_failed"}}});
        assert!(driver_reported_ambiguous_effect(
            &answered("unverifiable"),
            &unknown()
        ));
        assert!(driver_reported_ambiguous_effect(
            &answered("partial"),
            &unknown()
        ));
        assert!(!driver_reported_ambiguous_effect(
            &answered("refused"),
            &unknown()
        ));
        // A call that left and never came back, one GOAT refused, and an RPC error.
        for reply in [
            json!({"status":"unknown_outcome","result":{"isError":true,"structuredContent":{"effect":"unverifiable"}}}),
            json!({"status":"not_started","result":{"isError":true,"structuredContent":{"effect":"unverifiable"}}}),
            json!({"error":{"code":-32000,"message":"boom","data":{"effect":"unverifiable"}}}),
        ] {
            assert!(
                !driver_reported_ambiguous_effect(&reply, &unknown()),
                "{reply}"
            );
        }
        let stopped = fail("stopped_by_person", "x");
        assert!(!driver_reported_ambiguous_effect(
            &answered("unverifiable"),
            &stopped
        ));
    }

    #[test]
    fn a_proven_change_confirms_with_its_proof() {
        let committed = |value: Value| json!({"result":{"isError":false,"structuredContent":{"effect":"partial","committed":value}}});
        assert!(driver_committed_the_edit(&committed(json!("committed"))));
        for no in [
            json!("unproven"),
            json!("not_committed"),
            json!(true),
            Value::Null,
        ] {
            assert!(!driver_committed_the_edit(&committed(no.clone())), "{no}");
        }
        assert!(!driver_committed_the_edit(
            &json!({"result":{"structuredContent":{"effect":"partial"}}})
        ));
        let reply = json!({"result":{"structuredContent":{"effect":"partial"}}});
        let result = driver_result("click", &reply);
        assert_eq!(result.category, DispatchCategory::Partial);
        let confirmed = confirmed_by_expected_change(
            result,
            ExpectedChange::Dismissal,
            vec![WINDOW_CLOSED_EVIDENCE.to_owned()],
        );
        assert_eq!(confirmed.category, DispatchCategory::Confirmed);
        assert!(
            !confirmed.safety.possible_commit || confirmed.safety.code != "write_indeterminate"
        );
        assert_eq!(confirmed.recovery_action, None);
        assert!(
            confirmed
                .evidence
                .contains(&WINDOW_CLOSED_EVIDENCE.to_owned())
        );
        assert!(confirmed.evidence.contains(&DISMISSAL_EVIDENCE.to_owned()));
    }
}
