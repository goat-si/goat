//! Reads a run_steps answer as one outcome per step, the way a single call's answer is read.

use super::*;

/// A step that never ran because an earlier one failed.
pub(super) fn not_run_step() -> AppError {
    not_sent(
        "not_run",
        "An earlier step in this batch failed, so this step did not run.",
        "Observe in a new cell before acting again.",
    )
}

/// A step whose own report is missing after the batch may have reached the app.
fn unknown_step() -> AppError {
    AppError::new(
        "unknown_outcome",
        "The batched input may have partially or fully landed; observe before acting.",
        Effect::Unknown,
    )
}

/// A step of a run_steps call the driver turned down as a whole, before its first step.
fn batch_not_taken() -> AppError {
    not_sent(
        "unsupported",
        "The desktop driver did not take this batch; none of its steps ran.",
        "Run the steps as calls of their own.",
    )
}

/// Whether the steps after this outcome must not run, by the same rule a one-by-one group uses.
pub(super) fn stops_batch(outcome: &Result<AppReply, AppError>) -> bool {
    match outcome {
        Err(_) => true,
        Ok(reply) => reply
            .value
            .get("category")
            .and_then(Value::as_str)
            .is_none_or(|category| {
                crate::cua::desktop::guards::BATCH_FAILED_CATEGORIES.contains(&category)
            }),
    }
}

/// Puts the step's place and time on its reply.
pub(super) fn mark_step(reply: &mut AppReply, index: usize, ms: Option<u64>) {
    let Some(body) = reply.value.as_object_mut() else {
        return;
    };
    let result = body.entry("result").or_insert_with(|| json!({}));
    if result.is_null() {
        *result = json!({});
    }
    if let Some(result) = result.as_object_mut() {
        result.insert("stepIndex".into(), json!(index));
        if let Some(ms) = ms {
            result.insert("stepDurationMs".into(), json!(ms));
        }
    }
}

fn step_ms(report: &Value) -> Option<u64> {
    report
        .get("ms")
        .or_else(|| report.get("duration_ms"))
        .and_then(Value::as_u64)
}

fn envelope_of(report: Value, is_error: bool) -> Value {
    json!({
        "status": "settled",
        "result": {"isError": is_error, "structuredContent": report},
    })
}

/// A step the driver ran: its own effect decides the verdict, as for a single call.
fn ran_step(tool: &str, report: Value, index: usize) -> AppReply {
    let ms = step_ms(&report);
    let mut envelope = envelope_of(report, false);
    if let Some(structured) = envelope
        .pointer_mut("/result/structuredContent")
        .filter(|value| value.is_object())
    {
        crate::cua::driver_outcome::normalize_driver_effect(structured);
    }
    let result = without_unproven_close(tool, driver_result(tool, &envelope));
    let mut reply = input_reply_from_result(tool, &envelope, result, None);
    if let Some(body) = reply.value.as_object_mut() {
        // The driver's own words can hold typed text; the verdict and evidence carry what counts.
        let metadata = [
            "active_sheet",
            "acts_on_window_id",
            "attached_sheet",
            "opened_surfaces",
        ]
        .into_iter()
        .filter_map(|key| {
            envelope
                .pointer(&format!("/result/structuredContent/{key}"))
                .cloned()
                .map(|value| (key.to_owned(), value))
        })
        .collect::<serde_json::Map<_, _>>();
        body.insert("result".into(), Value::Object(metadata));
        if let Some(evidence) = body.get_mut("evidence").and_then(Value::as_array_mut) {
            evidence.push(json!("run_steps:action_batch"));
        }
    }
    mark_step(&mut reply, index, ms);
    reply
}

/// Gives a failed step's report what the batch says about it. The driver often leaves effect and
/// status off a step. A possible commit is never lost, and "refused" is taken over only for a step
/// whose code fires before input leaves (B6). What the batch says about earlier steps that did land is
/// not said about this one when its own report shows it was refused.
fn with_batch_context(step: &Value, batch: Option<&Map<String, Value>>, first: bool) -> Value {
    let mut enriched = step.clone();
    let (Some(step), Some(batch)) = (enriched.as_object_mut(), batch) else {
        return enriched;
    };
    let pre_dispatch = step
        .get("code")
        .and_then(Value::as_str)
        .is_some_and(is_pre_dispatch_step_refusal_code);
    let step_possible = obj_has_possible_commit_signal(step);
    let effect = step.get("effect").and_then(Value::as_str);
    let refused_itself =
        !step_possible && (effect == Some("refused") || (effect.is_none() && pre_dispatch));
    if !first && refused_itself {
        step.insert("effect".into(), json!("refused"));
        return enriched;
    }
    let not_refused = effect.is_some_and(|effect| effect != "refused");
    let any_possible = step_possible || obj_has_possible_commit_signal(batch);
    if any_possible && !step.contains_key("safety") {
        let safety = batch
            .get("safety")
            .filter(|s| s.get("possibleCommit") == Some(&Value::Bool(true)))
            .cloned()
            .unwrap_or_else(|| json!({"possibleCommit": true}));
        step.insert("safety".into(), safety);
    }
    for key in ["effect", "status"] {
        if step.contains_key(key) {
            continue;
        }
        let Some(said) = batch.get(key).and_then(Value::as_str) else {
            continue;
        };
        if said != "refused" || (!any_possible && !not_refused && pre_dispatch) {
            step.insert(key.into(), json!(said));
        }
    }
    enriched
}

fn failed_step(
    tool: &str,
    envelope: &Value,
    fallback: ScreenRunError,
    index: usize,
    ms: Option<u64>,
) -> Result<AppReply, AppError> {
    let mut error = driver_error(envelope, Some(tool), None).unwrap_or(fallback);
    if can_pass_through_refusal(tool, envelope, &json!({}), &error) {
        let mut reply = refused_app_reply(envelope, &error);
        mark_step(&mut reply, index, ms);
        return Ok(reply);
    }
    if driver_outcome_safety(Some(tool), envelope, None).possible_commit {
        error.effect_started = true;
    }
    Err(app_error(&error))
}

/// One outcome per step of a run_steps call, in order. first_index is where these steps start in the
/// whole batch.
pub(super) fn run_steps_outcomes(
    sent: Result<Value, AppError>,
    payload: &Value,
    tools: &[&'static str],
    first_index: usize,
) -> Vec<Result<AppReply, AppError>> {
    let count = tools.len();
    let siblings = |first: Result<AppReply, AppError>, landed: bool| {
        let mut out = Vec::with_capacity(count);
        out.push(first);
        out.extend((1..count).map(|_| {
            Err(if landed {
                unknown_step()
            } else {
                not_run_step()
            })
        }));
        out
    };
    let envelope = match sent {
        Ok(envelope) => envelope,
        Err(error) => {
            let landed = error.effect().may_have_landed();
            return siblings(Err(error), landed);
        }
    };
    let batch = driver_value(&envelope).and_then(Value::as_object);
    let field = |key: &str| batch.and_then(|b| b.get(key));
    let reports = field("steps").and_then(Value::as_array);
    let report = |at: usize| reports.and_then(|all| all.get(at));
    let ran = |at: usize| match report(at) {
        Some(step) if step.get("ok") == Some(&Value::Bool(true)) => {
            Ok(ran_step(tools[at], step.clone(), first_index + at))
        }
        _ => Err(unknown_step()),
    };
    let Some(mut top) = driver_error(&envelope, Some("run_steps"), Some(payload)) else {
        return (0..count).map(ran).collect();
    };
    let failed = field("failed_step")
        .and_then(Value::as_u64)
        .and_then(|at| usize::try_from(at).ok())
        .filter(|at| *at < count);
    let executed = field("executed")
        .and_then(Value::as_u64)
        .map(|n| usize::try_from(n).unwrap_or(usize::MAX));
    let Some(failed) = failed else {
        // The batch failed without naming a step, but says that some ran.
        if executed.is_some_and(|n| n > 0) {
            return (0..count).map(ran).collect();
        }
        let landed = driver_outcome_safety(Some("run_steps"), &envelope, Some(payload));
        if can_pass_through_refusal("run_steps", &envelope, payload, &top) {
            let mut refused = refused_app_reply(&envelope, &top);
            mark_step(&mut refused, first_index, None);
            let landed = refused.effect.may_have_landed();
            return siblings(Ok(refused), landed);
        }
        if landed.possible_commit {
            top.effect_started = true;
        }
        let error = app_error(&top);
        let landed = error.effect().may_have_landed();
        return siblings(Err(error), landed);
    };
    // A batch refused before it ran names a step too, and reports none (invalid_batch, executed 0).
    let refused_whole = report(failed).is_none()
        && executed == Some(0)
        && !batch.is_some_and(obj_has_possible_commit_signal);
    (0..count)
        .map(|at| match at.cmp(&failed) {
            std::cmp::Ordering::Less if refused_whole => Err(not_run_step()),
            std::cmp::Ordering::Less => ran(at),
            // The driver stops at the first failure. An answer that says otherwise proves nothing.
            std::cmp::Ordering::Greater if executed.is_some_and(|n| n > at) => ran(at),
            std::cmp::Ordering::Greater => Err(not_run_step()),
            std::cmp::Ordering::Equal if refused_whole => Err(batch_not_taken()),
            std::cmp::Ordering::Equal => {
                let own = report(at)
                    .map(|step| envelope_of(with_batch_context(step, batch, at == 0), true));
                failed_step(
                    tools[at],
                    own.as_ref().unwrap_or(&envelope),
                    top.clone(),
                    first_index + at,
                    report(at).and_then(step_ms),
                )
            }
        })
        .collect()
}

#[cfg(test)]
mod tests;
