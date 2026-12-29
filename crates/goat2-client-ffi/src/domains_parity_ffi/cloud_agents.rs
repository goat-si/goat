//! Cloud agents for Swift and Kotlin: text in, one JSON envelope out. The functions hold no state.

use std::panic::catch_unwind;

use goat2_client_core::domains::cloud_agents::{
    CLOUD_AGENTS_SCHEMA_VERSION, CloudAgentsError, CloudSessionAction, CloudStartRetry,
    CloudStepOutcome, CloudThread, CloudThreadStatus, cloud_agent_request, cloud_agents_available,
    cloud_cost_limit_cents, cloud_refresh_settles, cloud_start_form, cloud_start_request,
    cloud_start_retry, cloud_step_outcome, cloud_threads, project_cloud_agents,
    project_cloud_preflight,
};
use goat2_client_wire::priority::{
    PriorityThreadCandidate, ThreadRequestKind, ThreadRuntimeStatus,
};
use goat2_client_wire::time::parse_rfc3339_ms;
use serde::Serialize;
use serde_json::{Value, json};

fn error(kind: &str, code: &str, message: &str) -> String {
    json!({ "schemaVersion": CLOUD_AGENTS_SCHEMA_VERSION, "ok": false, "kind": kind,
        "error": { "code": code, "message": message } })
    .to_string()
}

/// A panic never crosses into the app. It becomes an `internal` error.
fn envelope<T: Serialize>(
    kind: &str,
    run: impl FnOnce() -> Result<T, CloudAgentsError> + std::panic::UnwindSafe,
) -> String {
    match catch_unwind(run) {
        Ok(Ok(data)) => match serde_json::to_value(data) {
            Ok(data) => json!({ "schemaVersion": CLOUD_AGENTS_SCHEMA_VERSION, "ok": true,
                "kind": kind, "data": data })
            .to_string(),
            Err(_) => error(kind, "internal", "the answer could not be written"),
        },
        Ok(Err(refused)) => error(kind, refused.code(), &refused.to_string()),
        Err(_) => error(kind, "internal", "the call failed"),
    }
}

/// Whether the machine that sent this `host_status` JSON runs cloud agents.
#[uniffi::export]
pub fn cloud_agents_available_json(host_status_json: String) -> bool {
    catch_unwind(|| cloud_agents_available(&host_status_json)).unwrap_or(false)
}

/// The view of a `sessions` or `session` answer. `overview_json` is the machine's `overview` answer, or empty before it is loaded.
///
/// Returns `{ schemaVersion, ok: true, kind, data }`, or `{ schemaVersion, ok: false, kind, error: { code, message } }`. The message is
/// for logs and never repeats the input.
#[uniffi::export]
pub fn project_cloud_agents_json(result_json: String, overview_json: String) -> String {
    envelope("cloud_agents_projection", || {
        project_cloud_agents(&result_json, &overview_json)
    })
}

/// A session's row and what the thread list sorts it by.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CloudThreadRow {
    thread: CloudThread,
    candidate: PriorityThreadCandidate,
}

/// The candidate that [goat2_client_wire::priority] ranks as [CloudThread::rank] says.
fn candidate(thread: &CloudThread, node_id: Option<&str>) -> PriorityThreadCandidate {
    let prompted_at_ms = parse_rfc3339_ms(&thread.prompted_at).unwrap_or(0);
    let asks = thread.status == CloudThreadStatus::NeedsYou;
    PriorityThreadCandidate {
        environment_id: node_id.unwrap_or("local").to_owned(),
        thread_id: thread.key.clone(),
        created_at_ms: prompted_at_ms,
        updated_at_ms: prompted_at_ms,
        latest_user_message_at_ms: Some(prompted_at_ms),
        has_pending_user_input: asks,
        request_kind: asks.then_some(ThreadRequestKind::Question),
        runtime_status: match thread.status {
            CloudThreadStatus::Queued => Some(ThreadRuntimeStatus::Queued),
            CloudThreadStatus::Running => Some(ThreadRuntimeStatus::Running),
            CloudThreadStatus::Failed => Some(ThreadRuntimeStatus::Failed),
            CloudThreadStatus::NeedsYou | CloudThreadStatus::Idle => None,
        },
        // Whether it is unread is decided already.
        notification_completed_at_ms: Some(thread.unread.then_some(prompted_at_ms + 1)),
        server_last_visited_at_ms: Some(Some(prompted_at_ms)),
        ..PriorityThreadCandidate::default()
    }
}

/// The sessions of a `sessions` or `session` answer as rows of the thread list, in the envelope of [project_cloud_agents_json]: each a
/// `thread` and the `candidate` that the Priority sort takes. `node_id` is the machine that answered, or absent for the one the app is
/// connected to. `marks_json` maps a row's key to `{ visitedAt?, unread? }`, or is empty.
#[uniffi::export]
pub fn cloud_threads_json(
    result_json: String,
    node_id: Option<String>,
    marks_json: String,
) -> String {
    envelope("cloud_threads", || {
        let threads = cloud_threads(&result_json, node_id.as_deref(), &marks_json)?;
        let rows = threads.into_iter().map(|thread| CloudThreadRow {
            candidate: candidate(&thread, node_id.as_deref()),
            thread,
        });
        Ok(rows.collect::<Vec<_>>())
    })
}

/// The view of a `preflight` answer, in the envelope of [project_cloud_agents_json].
#[uniffi::export]
pub fn project_cloud_preflight_json(result_json: String) -> String {
    envelope("cloud_preflight_projection", || {
        project_cloud_preflight(&result_json)
    })
}

/// The `request` of a `cloud_agent` command, in the envelope of [project_cloud_agents_json]. The step is `overview`, `list`, `open`,
/// `preflight` or `act`. An act that can wake a machine is refused as `would_wake` without `allowWake`.
#[uniffi::export]
pub fn cloud_agent_request_json(step_json: String) -> String {
    envelope("cloud_agent_request", || {
        let request = cloud_agent_request(&step_json)?;
        serde_json::from_str::<Value>(&request)
            .map_err(|_| CloudAgentsError::InvalidRequest("the step has an invalid value".into()))
    })
}

/// What a failed step means, from the `code` of its error, as `refused`, `repeatable`, `unknown` or `lost`. `held` is the outcome of an
/// earlier try with the same request id. A refused or repeatable step gives its id up. The others keep it until
/// [cloud_agents_refresh_settles].
#[uniffi::export]
pub fn cloud_agents_step_outcome(
    action: String,
    code: Option<String>,
    held: Option<String>,
) -> String {
    let action = CloudSessionAction::from_code(&action);
    let held = held.as_deref().map(CloudStepOutcome::from_code);
    catch_unwind(|| cloud_step_outcome(action, code.as_deref(), held))
        .unwrap_or(CloudStepOutcome::Lost)
        .as_str()
        .to_owned()
}

/// Whether a good refresh of the session settles a step. `waited_ms` is the time from its last send to the start of the refresh.
#[uniffi::export]
pub fn cloud_agents_refresh_settles(outcome: String, waited_ms: u64) -> bool {
    catch_unwind(|| cloud_refresh_settles(CloudStepOutcome::from_code(&outcome), waited_ms))
        .unwrap_or(false)
}

/// The cents of a cost limit a person typed in US dollars. Nothing when it is not an amount above `current_cents`.
#[uniffi::export]
pub fn cloud_agents_cost_limit_cents(typed: String, current_cents: Option<u32>) -> Option<u32> {
    catch_unwind(|| cloud_cost_limit_cents(&typed, current_cents)).unwrap_or(None)
}

/// The choices of a start: the accounts, the models of the chosen one and the efforts of the chosen model, in the envelope of
/// [project_cloud_agents_json]. `overview_json` is the machine's newest `overview` answer. `input_json` is `{ choice?, change? }` with the
/// `choice` of the form before, handed back as it came. A choice that is gone stays, with a `problem`.
#[uniffi::export]
pub fn cloud_start_form_json(overview_json: String, input_json: String) -> String {
    envelope("cloud_start_form", || {
        cloud_start_form(&overview_json, &input_json)
    })
}

/// The `request` of a `check` or a `start`, in the envelope of [project_cloud_agents_json]. The code of a refusal says why nothing may be
/// sent, for example `model_gone`.
#[uniffi::export]
pub fn cloud_start_request_json(overview_json: String, step_json: String) -> String {
    envelope("cloud_start_request", || {
        let request = cloud_start_request(&overview_json, &step_json)?;
        serde_json::from_str::<Value>(&request)
            .map_err(|_| CloudAgentsError::InvalidRequest("the step has an invalid value".into()))
    })
}

/// What to do about an earlier start without a definite answer: `new` sends with a new id, `repeat` with the id of that start, and `ask`
/// needs a person who says that this one is meant as another. `held` is its outcome from [cloud_agents_step_outcome].
#[uniffi::export]
pub fn cloud_agents_start_retry(held: Option<String>, is_same: bool) -> String {
    let held = held.as_deref().map(CloudStepOutcome::from_code);
    catch_unwind(|| cloud_start_retry(held, is_same))
        .unwrap_or(CloudStartRetry::Ask)
        .as_str()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str =
        include_str!("../../../goat2-client-core/tests/fixtures/cloud-agents.json");
    const START_FIXTURE: &str =
        include_str!("../../../goat2-client-core/tests/fixtures/cloud-agent-start.json");

    /// The envelope of a call, as the shared cases write an outcome.
    fn outcome(envelope: &str, kind: &str) -> Value {
        let envelope: Value = serde_json::from_str(envelope).expect("envelope is JSON");
        assert_eq!(envelope["schemaVersion"], 1);
        assert_eq!(envelope["kind"], kind);
        match envelope["ok"].as_bool().expect("ok") {
            true => json!({ "data": envelope["data"] }),
            false => json!({ "error": envelope["error"]["code"] }),
        }
    }

    /// The rank a session's row says is the one the thread list gives it.
    #[test]
    fn a_session_ranks_among_the_threads_as_its_row_says() {
        use goat2_client_wire::priority::{
            priority_rank_for_card_status, resolve_thread_card_status,
        };
        let fixture = include_str!("../../../goat2-client-core/tests/fixtures/cloud-threads.json");
        let fixture: Value = serde_json::from_str(fixture).expect("fixture");
        for case in fixture["cases"].as_array().expect("cases") {
            let marks = json!({ case["expect"]["key"].as_str().expect("key"): case["marks"] });
            let answer = json!({ "kind": "sessions", "sessions": [case["session"]] });
            let node = case["nodeId"].as_str().map(str::to_owned);
            let rows = cloud_threads_json(answer.to_string(), node, marks.to_string());
            let rows = outcome(&rows, "cloud_threads");
            assert_eq!(
                rows["data"][0]["thread"], case["expect"],
                "{}",
                case["name"]
            );
            let candidate = rows["data"][0]["candidate"].clone();
            let candidate: PriorityThreadCandidate =
                serde_json::from_value(candidate).expect("candidate");
            let card = resolve_thread_card_status(&candidate, i64::MAX);
            let rank = priority_rank_for_card_status(&candidate, &card).map(|rank| rank as u8);
            assert_eq!(json!(rank), case["expect"]["rank"], "{}", case["name"]);
        }
    }

    #[test]
    fn every_shared_case_crosses_the_boundary_unchanged() {
        let fixture: Value = serde_json::from_str(FIXTURE).expect("fixture");
        for case in fixture["projections"].as_array().expect("cases") {
            let overview = match case["overview"].as_bool() {
                Some(true) => fixture["overview"].to_string(),
                _ => String::new(),
            };
            let shown = project_cloud_agents_json(case["result"].to_string(), overview);
            assert_eq!(outcome(&shown, "cloud_agents_projection"), case["expect"]);
        }
        for case in fixture["preflights"].as_array().expect("cases") {
            let shown = project_cloud_preflight_json(case["result"].to_string());
            assert_eq!(
                outcome(&shown, "cloud_preflight_projection"),
                case["expect"]
            );
        }
        for case in fixture["requests"].as_array().expect("cases") {
            let built = cloud_agent_request_json(case["step"].to_string());
            assert_eq!(outcome(&built, "cloud_agent_request"), case["expect"]);
        }
        for case in fixture["available"].as_array().expect("cases") {
            let runs = cloud_agents_available_json(case["status"].to_string());
            assert_eq!(json!(runs), case["expect"]);
        }
        for case in fixture["outcomes"].as_array().expect("cases") {
            let text = |key: &str| case[key].as_str().map(str::to_owned);
            let outcome = cloud_agents_step_outcome(
                text("action").expect("action"),
                text("code"),
                text("held"),
            );
            assert_eq!(json!(outcome), case["expect"], "{case}");
        }
        for case in fixture["settles"].as_array().expect("cases") {
            let outcome = case["outcome"].as_str().expect("outcome").to_owned();
            let waited = case["waitedMs"].as_u64().expect("ms");
            let settles = cloud_agents_refresh_settles(outcome, waited);
            assert_eq!(json!(settles), case["expect"], "{case}");
        }
        for case in fixture["limits"].as_array().expect("cases") {
            let typed = case["typed"].as_str().expect("typed").to_owned();
            let current = case["current"].as_u64().map(|cents| cents as u32);
            let cents = cloud_agents_cost_limit_cents(typed, current);
            assert_eq!(json!(cents), case["expect"]);
        }
    }

    #[test]
    fn every_shared_case_of_a_start_crosses_the_boundary_unchanged() {
        let fixture: Value = serde_json::from_str(START_FIXTURE).expect("fixture");
        let cases = |key: &str| fixture[key].as_array().expect("cases").clone();
        let overview = |case: &Value| {
            fixture["overviews"][case["overview"].as_str().expect("name")].to_string()
        };
        for case in cases("forms") {
            let form = cloud_start_form_json(overview(&case), case["input"].to_string());
            assert_eq!(
                outcome(&form, "cloud_start_form"),
                case["expect"],
                "{}",
                case["name"]
            );
        }
        for case in cases("starts") {
            let built = cloud_start_request_json(overview(&case), case["step"].to_string());
            assert_eq!(
                outcome(&built, "cloud_start_request"),
                case["expect"],
                "{}",
                case["name"]
            );
        }
        for case in cases("outcomes") {
            let text = |key: &str| case[key].as_str().map(str::to_owned);
            let outcome = cloud_agents_step_outcome("start".to_owned(), text("code"), text("held"));
            assert_eq!(json!(outcome), case["expect"], "{case}");
        }
        for case in cases("retries") {
            let held = case["held"].as_str().map(str::to_owned);
            let retry = cloud_agents_start_retry(held, case["isSame"].as_bool().expect("isSame"));
            assert_eq!(json!(retry), case["expect"], "{case}");
        }
    }

    #[test]
    fn a_panic_becomes_an_error() {
        let answer = envelope::<Value>("test", || panic!("planted"));
        assert_eq!(outcome(&answer, "test"), json!({ "error": "internal" }));
        assert!(!answer.contains("planted"));
    }
}
