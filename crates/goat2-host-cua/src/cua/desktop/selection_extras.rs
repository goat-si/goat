//! Argument preparation from v1 DesktopSelectionExtras.ts @ 916b5ccc1b2.
use serde_json::{Map, Value, json};

use super::bound::BoundWindow;
use crate::cua::screen_error::{OBSERVE_AND_RETRY, ScreenRunError, fail};

/// v1 selectTextArgs. `token_of` validates the element against the bound window.
#[allow(clippy::result_large_err)]
pub fn select_text_args(
    args: &Map<String, Value>,
    bound: &BoundWindow,
    token_of: impl FnOnce(&Map<String, Value>, &BoundWindow) -> Option<String>,
) -> Result<Map<String, Value>, ScreenRunError> {
    const KEYS: &[&str] = &[
        "elementRef",
        "text",
        "occurrence",
        "prefix",
        "suffix",
        "selection",
    ];
    if let Some(key) = args.keys().find(|key| !KEYS.contains(&key.as_str())) {
        return Err(fail(
            "invalid_argument",
            format!(
                "selectText does not take {key}. It takes occurrence, prefix, suffix, selection; nothing was sent."
            ),
        ));
    }
    let element = args
        .get("elementRef")
        .and_then(Value::as_object)
        .ok_or_else(|| {
            fail(
                "invalid_argument",
                "Name the text field: selectText(target, text).",
            )
        })?;
    let token =
        token_of(element, bound).ok_or_else(|| fail("stale_reference", OBSERVE_AND_RETRY))?;
    let text = args
        .get("text")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            fail(
                "invalid_argument",
                "Pass the text to select: selectText(target, text).",
            )
        })?;
    let wrong_occurrence = args.get("occurrence").is_some_and(|v| {
        v.as_f64()
            .is_none_or(|n| !(0.0..=9_007_199_254_740_991.0).contains(&n) || n.fract() != 0.0)
    });
    let wrong = wrong_occurrence
        || ["prefix", "suffix"]
            .iter()
            .any(|k| args.get(*k).is_some_and(|v| !v.is_string()))
        || args.get("selection").is_some_and(|v| {
            !matches!(v.as_str(), Some("text" | "cursor_before" | "cursor_after"))
        });
    if wrong {
        return Err(fail(
            "invalid_argument",
            "Options are { occurrence: n >= 0, prefix, suffix, selection: \"text\" | \"cursor_before\" | \"cursor_after\" }.",
        ));
    }
    let mut forwarded = Map::new();
    forwarded.insert("pid".into(), json!(bound.pid));
    forwarded.insert("window_id".into(), json!(bound.window_id));
    forwarded.insert("element_token".into(), json!(token));
    forwarded.insert("text".into(), json!(text));
    for key in ["occurrence", "prefix", "suffix", "selection"] {
        if let Some(value) = args.get(key) {
            forwarded.insert(key.into(), value.clone());
        }
    }
    Ok(forwarded)
}

// GOAT 2 restricts menu_bar_extras in its manifest to read-only system/list queries; list_menu_bar_extras is NotSent.
// serde_json::Map uses sorted keys without preserve_order, so the first of multiple
// unknown options can differ from JavaScript insertion order.
use super::driver_replies::{
    DispatchResult, driver_error, driver_failure_next_step, driver_result,
};
use super::target_points::PointsStale;
use crate::cua::action_outcome::{
    ActionOutcomeInput, EffectKind, OutcomeStatus, classify_action_outcome,
};
use crate::cua::driver_outcome::driver_outcome_safety;

pub const SELECT_TEXT_UNSUPPORTED: &str = "select_text is unavailable here: only the macOS driver has it, and this computer's driver lacks it or was started without it; nothing was sent. To replace a field's whole value, use setValue(target, value).";

fn reply_text(reply: &Value) -> String {
    reply
        .pointer("/result/content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|part| {
            (part.get("type")?.as_str()? == "text")
                .then(|| part.get("text")?.as_str())
                .flatten()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn tool_unavailable(reply: &Value, tool: &str, args: &Value) -> bool {
    let result = &reply["result"];
    let structured = &result["structuredContent"];
    if reply.get("status").and_then(Value::as_str) != Some("settled")
        || result.get("isError") != Some(&Value::Bool(true))
        || reply.get("error").is_some()
    {
        return false;
    }
    if structured
        .get("effect")
        .is_some_and(|v| v.as_str() != Some("refused"))
        || structured.pointer("/safety/possibleCommit") == Some(&Value::Bool(true))
        || driver_outcome_safety(Some(tool), reply, Some(args)).possible_commit
    {
        return false;
    }
    if structured.get("code").and_then(Value::as_str) == Some("unknown_tool") {
        return true;
    }
    let said = reply_text(reply);
    [
        format!("Unknown tool: {tool}"),
        format!("tool '{tool}' is outside the capability manifest"),
        format!("tool '{tool}' has no reviewed risk classification"),
    ]
    .iter()
    .any(|s| said.contains(s))
}

pub fn driver_failure(reply: &Value, tool: &str, args: &Value) -> Option<ScreenRunError> {
    let mut error = driver_error(reply, Some(tool), Some(args))?;
    let structured = &reply["result"]["structuredContent"];
    let code = structured
        .get("code")
        .or_else(|| structured.pointer("/refusal/code"))
        .and_then(Value::as_str);
    let denied = error.code == "downstream_failure"
        && code == Some("permission_denied")
        && structured.get("effect").is_none();
    let computed = driver_outcome_safety(Some(tool), reply, Some(args));
    let may_have_run = error.effect_started
        || computed.possible_commit
        || structured.pointer("/safety/possibleCommit") == Some(&Value::Bool(true));
    let terminal = matches!(error.code, "stopped_by_person" | "screen_locked");
    let safety = if may_have_run && !terminal {
        classify_action_outcome(
            ActionOutcomeInput::new(EffectKind::Write, OutcomeStatus::Indeterminate)
                .dispatched(true),
        )
    } else {
        computed
    };
    if denied {
        error.code = "permission_denied";
        let said = reply_text(reply);
        let first = said.split('\n').next().unwrap_or("");
        if !first.is_empty() {
            error.next_step = crate::cua::js::utf16_prefix(first, 1000).to_owned();
        }
    }
    if safety.possible_commit && !terminal {
        error.code = "unknown_outcome";
    }
    error.next_step = driver_failure_next_step(reply, &error, safety.possible_commit);
    error.effect_started = safety.possible_commit;
    error.safety = Some(safety);
    Some(error)
}

/// Driver boundary for v1 makeSelectText. The generation guards against a restarted driver.
#[allow(async_fn_in_trait)]
pub trait SelectTextDriver {
    async fn send(
        &self,
        tool: &str,
        args: &Value,
        connection_generation: u64,
    ) -> Result<Value, ScreenRunError>;
}

#[allow(clippy::result_large_err)]
pub async fn make_select_text<D: SelectTextDriver>(
    driver: &D,
    bound: &mut BoundWindow,
    args: &Map<String, Value>,
    token_of: impl FnOnce(&Map<String, Value>, &BoundWindow) -> Option<String>,
) -> Result<DispatchResult, ScreenRunError> {
    let forwarded = Value::Object(select_text_args(args, bound, token_of)?);
    bound.points_stale.get_or_insert(PointsStale::Input);
    let reply = driver
        .send("select_text", &forwarded, bound.connection_generation)
        .await?;
    if tool_unavailable(&reply, "select_text", &forwarded) {
        let mut error = fail("unsupported", SELECT_TEXT_UNSUPPORTED);
        error.safety = Some(classify_action_outcome(ActionOutcomeInput::new(
            EffectKind::Write,
            OutcomeStatus::Refused,
        )));
        return Err(error);
    }
    if let Some(error) = driver_failure(&reply, "select_text", &forwarded) {
        return Err(error);
    }
    Ok(driver_result("select_text", &reply))
}

#[cfg(test)]
mod tests {
    use super::*;

    // DesktopSelectionExtras.test.ts:63, the forwarded arguments from the integration case.
    #[test]
    fn v1_selection_extras_test_63() {
        let bound = BoundWindow::new(json!({"id": "t"}), 42, 7, "app".into());
        let args = json!({"elementRef": {}, "text": "world", "occurrence": 0, "selection": "text"});
        let got = select_text_args(args.as_object().unwrap(), &bound, |_, _| {
            Some("s1:1".into())
        })
        .unwrap();
        assert_eq!(
            Value::Object(got),
            json!({"pid": 42, "window_id": 7, "element_token": "s1:1", "text": "world", "occurrence": 0, "selection": "text"})
        );
    }

    // DesktopSelectionExtras.test.ts:95, empty text is rejected.
    #[test]
    fn v1_selection_extras_test_95() {
        let bound = BoundWindow::new(json!({"id": "t"}), 42, 7, "app".into());
        let args = json!({"elementRef": {}, "text": ""});
        let err = select_text_args(args.as_object().unwrap(), &bound, |_, _| {
            Some("s1:1".into())
        })
        .unwrap_err();
        assert_eq!(err.code, "invalid_argument");
    }
    // DesktopSelectionExtras.test.ts:108-134: unknown options are refused before dispatch.
    #[test]
    fn v1_unknown_options() {
        let bound = BoundWindow::new(json!({"id":"t"}), 42, 7, "app".into());
        for key in ["selecton", "pid"] {
            let mut args = json!({"elementRef":{}, "text":"world"})
                .as_object()
                .unwrap()
                .clone();
            args.insert(key.into(), json!(999));
            let error = select_text_args(&args, &bound, |_, _| Some("s1:1".into())).unwrap_err();
            assert_eq!(error.code, "invalid_argument");
            assert!(error.next_step.contains(key));
        }
    }
    // DesktopSelectionExtras.test.ts:137-161: the three unsupported driver forms.
    #[test]
    fn v1_unavailable_forms() {
        for (code, message) in [
            (
                "permission_denied",
                "tool 'select_text' has no reviewed risk classification",
            ),
            (
                "permission_denied",
                "tool 'select_text' is outside the capability manifest",
            ),
            ("unknown_tool", "Unknown tool: select_text"),
        ] {
            let reply = json!({"status":"settled", "result":{"isError":true,"structuredContent":{"code":code},"content":[{"type":"text","text":message}]}});
            assert!(tool_unavailable(&reply, "select_text", &json!({})));
        }
    }
    // DesktopSelectionExtras.test.ts:190-230: possible commits never become unsupported.
    #[test]
    fn v1_possible_commit() {
        for structured in [
            json!({"code":"selection_readback_failed","effect":"unverifiable"}),
            json!({"code":"unknown_tool","safety":{"possibleCommit":true}}),
        ] {
            let reply = json!({"status":"settled","result":{"isError":true,"structuredContent":structured,"content":[{"type":"text","text":"Unknown tool: select_text"}]}});
            assert!(!tool_unavailable(&reply, "select_text", &json!({})));
            let error = driver_failure(&reply, "select_text", &json!({})).unwrap();
            assert_eq!(error.code, "unknown_outcome");
            assert!(error.effect_started);
        }
    }
    struct Fake(Value);
    impl SelectTextDriver for Fake {
        async fn send(
            &self,
            tool: &str,
            args: &Value,
            generation: u64,
        ) -> Result<Value, ScreenRunError> {
            assert_eq!(tool, "select_text");
            assert_eq!(args["element_token"], "s1:1");
            assert_eq!(generation, 0);
            Ok(self.0.clone())
        }
    }
    // DesktopSelectionExtras.test.ts:63: selection dispatch and result.
    #[tokio::test]
    async fn v1_dispatch_selection() {
        let mut bound = BoundWindow::new(json!({"id":"t"}), 42, 7, "app".into());
        let args = json!({"elementRef":{},"text":"world","occurrence":0,"selection":"text"});
        let driver = Fake(
            json!({"status":"settled","result":{"structuredContent":{"effect":"confirmed","selected_text":"world"}}}),
        );
        let result = make_select_text(&driver, &mut bound, args.as_object().unwrap(), |_, _| {
            Some("s1:1".into())
        })
        .await
        .unwrap();
        assert_eq!(result.value.unwrap()["selected_text"], "world");
        assert_eq!(bound.points_stale, Some(PointsStale::Input));
    }
    // DesktopSelectionExtras.test.ts:232-274: busy and busy with possible commit.
    #[test]
    fn v1_busy() {
        for possible in [false, true] {
            let reply = json!({"status":"settled","result":{"isError":true,"structuredContent":{"effect":"refused","code":"desktop_busy","status":"refused","refusal":{"code":"desktop_busy","message":"busy"},"safety":{"possibleCommit":possible}}}});
            let error = driver_failure(&reply, "select_text", &json!({})).unwrap();
            assert_eq!(error.effect_started, possible);
            if possible {
                assert!(!error.next_step.contains("nothing was sent"));
            } else {
                assert_eq!(error.code, "unavailable");
            }
        }
    }
    // DesktopSelectionExtras.test.ts:164: missing grant preserves the driver's words.
    #[test]
    fn v1_permission_denied() {
        let reply = json!({"status":"settled","result":{"isError":true,"structuredContent":{"code":"permission_denied"},"content":[{"type":"text","text":"Accessibility access is not granted."}]}});
        let error = driver_failure(&reply, "select_text", &json!({})).unwrap();
        assert_eq!(error.code, "permission_denied");
        assert_eq!(error.next_step, "Accessibility access is not granted.");
    }
    // DesktopSelectionExtras.test.ts:178: terminal outcomes are retained after dispatch.
    #[test]
    fn v1_terminal() {
        for code in ["stopped_by_person", "screen_locked"] {
            let reply = json!({"status":"unknown_outcome","result":{"isError":true,"structuredContent":{"code":code,"effect":"unverifiable"}}});
            let error = driver_failure(&reply, "select_text", &json!({})).unwrap();
            assert_eq!(error.code, code);
            assert!(error.effect_started);
        }
    }
}
