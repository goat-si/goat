//! Cloud agents for Swift and Kotlin: text in, one JSON envelope out. The functions hold no state.

use std::panic::catch_unwind;

use goat2_client_core::domains::cloud_agents::{
    CLOUD_AGENTS_SCHEMA_VERSION, CloudAgentsError, cloud_agent_request, cloud_agents_available,
    project_cloud_agents, project_cloud_preflight,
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
