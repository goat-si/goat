use super::*;

/// Answers the pinned driver gave on a private X display, shortened.
fn settled(structured: Value, is_error: bool) -> Result<Value, AppError> {
    Ok(json!({
        "status": "settled",
        "result": {"isError": is_error, "structuredContent": structured},
    }))
}

fn told(outcomes: &[Result<AppReply, AppError>]) -> Vec<(String, Effect)> {
    outcomes
        .iter()
        .map(|outcome| match outcome {
            Ok(reply) => (
                reply.value["category"].as_str().unwrap_or("?").to_owned(),
                reply.effect,
            ),
            Err(error) => (error.code().to_owned(), error.effect()),
        })
        .collect()
}

fn read(structured: Value, is_error: bool, tools: &[&'static str]) -> Vec<(String, Effect)> {
    let payload = json!({"steps": []});
    told(&run_steps_outcomes(
        settled(structured, is_error),
        &payload,
        tools,
        0,
    ))
}

fn line(category: &str, effect: Effect) -> (String, Effect) {
    (category.to_owned(), effect)
}

#[test]
fn a_batch_refused_before_it_ran_sent_nothing() {
    // invoke_menu as the second step: the answer names step 1 and ran none.
    let outcomes = read(
        json!({
            "code": "invalid_batch",
            "disposition": {"delivery": "not_delivered", "retry": "safe"},
            "executed": 0,
            "failed_step": 1,
            "ok": false,
        }),
        true,
        &["press_key", "invoke_menu", "press_key"],
    );
    assert!(
        outcomes
            .iter()
            .all(|(_, effect)| *effect == Effect::NotSent),
        "{outcomes:?}"
    );
    assert_eq!(outcomes[0].0, "not_run");
    assert_eq!(outcomes[2].0, "not_run");
}

#[test]
fn a_step_that_ran_keeps_its_effect_when_the_next_is_refused() {
    let outcomes = read(
        json!({
            "code": "background_unavailable",
            "disposition": {"delivery": "delivered_unverified", "retry": "unsafe"},
            "effect": "partial",
            "safety": {"possibleCommit": true},
            "executed": 2,
            "failed_step": 1,
            "ok": false,
            "steps": [
                {"effect": "confirmed", "index": 0, "ms": 233, "ok": true, "tool": "click"},
                {"code": "background_unavailable", "effect": "refused", "index": 1, "ms": 46, "ok": false, "phase": "action", "tool": "scroll"},
            ],
        }),
        true,
        &["click", "scroll", "press_key"],
    );
    assert_eq!(
        outcomes,
        [
            line("confirmed", Effect::Started),
            line("refused", Effect::NotSent),
            line("not_run", Effect::NotSent),
        ]
    );
}

#[test]
fn a_stale_first_step_is_a_refusal_the_engine_can_recover() {
    let payload = json!({"steps": []});
    let outcomes = run_steps_outcomes(
        settled(
            json!({
                "code": "stale_element_token",
                "disposition": {"delivery": "delivered_unverified", "retry": "unsafe"},
                "executed": 1,
                "failed_step": 0,
                "ok": false,
                "steps": [{"code": "stale_element_token", "index": 0, "ms": 1, "ok": false, "phase": "action", "tool": "click"}],
            }),
            true,
        ),
        &payload,
        &["click", "press_key"],
        0,
    );
    let first = outcomes[0].as_ref().expect("a refusal, not an error");
    assert!(crate::cua::engine::stale_relocation::is_unsent_stale_refusal(first));
    assert_eq!(told(&outcomes)[1], line("not_run", Effect::NotSent));
}

#[test]
fn contradictions_and_missing_reports_are_unknown() {
    let ran = |at: usize| json!({"effect": "confirmed", "index": at, "ok": true, "tool": "click"});
    let tools = ["click", "click", "click"];
    // The batch failed without naming a step, but two ran.
    let unnamed = read(
        json!({"ok": false, "code": "step_timeout", "executed": 2, "steps": [ran(0), ran(1)]}),
        true,
        &tools,
    );
    assert_eq!(unnamed[1], line("confirmed", Effect::Started));
    assert_eq!(unnamed[2], line("unknown_outcome", Effect::Unknown));
    // A step before the failure has no report.
    let missing = read(
        json!({"ok": false, "effect": "partial", "executed": 2, "failed_step": 1, "steps": []}),
        true,
        &tools,
    );
    assert_eq!(missing[0], line("unknown_outcome", Effect::Unknown));
    assert_eq!(missing[1].1, Effect::Unknown);
    // More ran than the named failure allows.
    let past = read(
        json!({"ok": false, "executed": 3, "failed_step": 0, "steps": [
            {"code": "stale_element_token", "index": 0, "ok": false, "tool": "click"}
        ]}),
        true,
        &tools,
    );
    assert_eq!(past[2], line("unknown_outcome", Effect::Unknown));
    // A success that leaves a step out does not vouch for it.
    let short = read(
        json!({"ok": true, "executed": 1, "steps": [ran(0)]}),
        false,
        &tools,
    );
    assert_eq!(short[0], line("confirmed", Effect::Started));
    assert_eq!(short[1], line("unknown_outcome", Effect::Unknown));
}

#[test]
fn a_verdict_is_the_steps_own_effect() {
    let step = |tool: &str, effect: Value| {
        let mut step = json!({"index": 0, "ok": true, "tool": tool, "message": "typed hunter2"});
        if !effect.is_null() {
            step["effect"] = effect;
        }
        step
    };
    let outcomes = run_steps_outcomes(
        settled(
            json!({"ok": true, "executed": 4, "steps": [
                step("click", json!("confirmed")),
                step("press_key", json!("unverifiable")),
                step("press_key", json!(null)),
                step("scroll", json!("suspected_noop")),
            ]}),
            false,
        ),
        &json!({}),
        &["click", "press_key", "press_key", "scroll"],
        3,
    );
    let categories: Vec<String> = told(&outcomes).into_iter().map(|(c, _)| c).collect();
    assert_eq!(
        categories,
        [
            "confirmed",
            "unverifiable",
            "unverifiable",
            "suspected_noop"
        ]
    );
    assert!(stops_batch(&outcomes[3]) && !stops_batch(&outcomes[1]));
    let reply = outcomes[1].as_ref().unwrap();
    assert_eq!(reply.value["result"], json!({"stepIndex": 4}));
    assert!(!format!("{outcomes:?}").contains("hunter2"));
}

#[test]
fn a_ran_step_keeps_goat7_metadata_flat_in_the_step_result() {
    let reply = ran_step(
        "click",
        json!({
            "effect": "confirmed",
            "active_sheet": {"pid": 50, "window_id": 99, "parent_window_id": 7},
            "attached_sheet": {"pid": 50, "window_id": 99, "parent_window_id": 7},
            "acts_on_window_id": 7
        }),
        0,
    );
    assert_eq!(reply.value["result"]["active_sheet"]["window_id"], 99);
    assert_eq!(reply.value["result"]["attached_sheet"]["window_id"], 99);
    assert_eq!(reply.value["result"]["acts_on_window_id"], 7);
    assert!(reply.value["result"].get("structuredContent").is_none());
}
