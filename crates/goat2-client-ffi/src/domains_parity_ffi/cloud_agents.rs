//! Cloud agents for Swift and Kotlin: text in, one JSON envelope out. The functions hold no state.

use std::panic::catch_unwind;

use goat2_client_core::domains::cloud_agents::{
    CLOUD_AGENTS_SCHEMA_VERSION, CloudAgentsError, cloud_agent_request, cloud_agents_available,
    cloud_cost_limit_cents, cloud_refusal_is_definite, project_cloud_agents,
    project_cloud_preflight,
};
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

/// Whether the computer said that a step did not happen, from the `code` of its error. Only then does a new try get a new request id.
#[uniffi::export]
pub fn cloud_agents_refusal_is_definite(code: Option<String>) -> bool {
    catch_unwind(|| cloud_refusal_is_definite(code.as_deref())).unwrap_or(false)
}

/// The cents of a cost limit a person typed in US dollars. Nothing when it is not an amount above `current_cents`.
#[uniffi::export]
pub fn cloud_agents_cost_limit_cents(typed: String, current_cents: Option<u32>) -> Option<u32> {
    catch_unwind(|| cloud_cost_limit_cents(&typed, current_cents)).unwrap_or(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str =
        include_str!("../../../goat2-client-core/tests/fixtures/cloud-agents.json");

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
        for case in fixture["refusals"].as_array().expect("cases") {
            let code = case["code"].as_str().map(str::to_owned);
            assert_eq!(
                json!(cloud_agents_refusal_is_definite(code)),
                case["expect"]
            );
        }
        for case in fixture["limits"].as_array().expect("cases") {
            let typed = case["typed"].as_str().expect("typed").to_owned();
            let current = case["current"].as_u64().map(|cents| cents as u32);
            let cents = cloud_agents_cost_limit_cents(typed, current);
            assert_eq!(json!(cents), case["expect"]);
        }
    }

    #[test]
    fn a_panic_becomes_an_error() {
        let answer = envelope::<Value>("test", || panic!("planted"));
        assert_eq!(outcome(&answer, "test"), json!({ "error": "internal" }));
        assert!(!answer.contains("planted"));
    }
}
