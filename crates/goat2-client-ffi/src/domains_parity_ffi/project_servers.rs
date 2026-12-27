//! Project servers for Swift and Kotlin: text in, one JSON envelope out. The functions hold no state.

use std::panic::{UnwindSafe, catch_unwind};

use goat2_client_core::domains::project_servers::{
    PROJECT_SERVERS_SCHEMA_VERSION, ProjectServersAccess, ProjectServersError,
    project_server_failure, project_server_logs, project_server_request, project_servers,
    project_servers_available,
};
use serde::Serialize;
use serde_json::json;

fn error(kind: &str, code: &str, message: &str) -> String {
    json!({ "schemaVersion": PROJECT_SERVERS_SCHEMA_VERSION, "ok": false, "kind": kind,
        "error": { "code": code, "message": message } })
    .to_string()
}

/// A panic never crosses into the app. It becomes an `internal` error.
fn envelope<T: Serialize>(
    kind: &str,
    run: impl FnOnce() -> Result<T, ProjectServersError> + UnwindSafe,
) -> String {
    match catch_unwind(run) {
        Ok(Ok(data)) => json!({ "schemaVersion": PROJECT_SERVERS_SCHEMA_VERSION, "ok": true,
            "kind": kind, "data": data })
        .to_string(),
        Ok(Err(refused)) => error(kind, refused.code(), &refused.to_string()),
        Err(_) => error(kind, "internal", "the call failed"),
    }
}

/// Whether the computer that sent this `host_status` JSON keeps local servers for projects.
#[uniffi::export]
pub fn project_servers_available_json(host_status_json: String) -> bool {
    catch_unwind(|| project_servers_available(&host_status_json)).unwrap_or(false)
}

/// The `method` and `params` of a `project_server_*` command. The step is `list`, `logs`, `act`, `keep` or `stop_all`.
///
/// Returns `{ schemaVersion, ok: true, kind, data }`, or `{ schemaVersion, ok: false, kind, error: { code, message } }`. The message is
/// for logs and never repeats the input.
#[uniffi::export]
pub fn project_server_request_json(step_json: String) -> String {
    envelope("project_server_request", || {
        project_server_request(&step_json)
    })
}

/// The view of a `projectServers` answer, in the envelope of [project_server_request_json]. The two flags are the phone's
/// `orchestration:operate` and `settings:write` on that computer.
#[uniffi::export]
pub fn project_servers_json(
    reply_json: String,
    can_operate: bool,
    can_write_settings: bool,
) -> String {
    let access = ProjectServersAccess {
        can_operate,
        can_write_settings,
    };
    envelope("project_servers", || project_servers(&reply_json, access))
}

/// The output in a `project_server_logs` answer as plain text, in the envelope of [project_server_request_json].
#[uniffi::export]
pub fn project_server_logs_json(reply_json: String) -> String {
    envelope("project_server_logs", || project_server_logs(&reply_json))
}

/// What the `code` of a failed step means: `not_allowed`, `gone`, `refused` or `unsure`.
#[uniffi::export]
pub fn project_server_failure_kind(code: Option<String>) -> String {
    catch_unwind(|| project_server_failure(code.as_deref()))
        .unwrap_or("unsure")
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    const FIXTURE: &str =
        include_str!("../../../goat2-client-core/tests/fixtures/project-servers.json");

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
        let cases = |key: &str| fixture[key].as_array().expect("cases").clone();
        for case in cases("available") {
            let shown = project_servers_available_json(case["status"].to_string());
            assert_eq!(json!(shown), case["expect"], "{case}");
        }
        for case in cases("requests") {
            let built = project_server_request_json(case["step"].to_string());
            assert_eq!(outcome(&built, "project_server_request"), case["expect"]);
        }
        for case in cases("projections") {
            let access = |key: &str| case["access"][key].as_bool().expect("access");
            let shown = project_servers_json(
                case["reply"].to_string(),
                access("canOperate"),
                access("canWriteSettings"),
            );
            assert_eq!(outcome(&shown, "project_servers"), case["expect"]);
        }
        for case in cases("logs") {
            let shown = project_server_logs_json(case["reply"].to_string());
            assert_eq!(outcome(&shown, "project_server_logs"), case["expect"]);
        }
        for case in cases("failures") {
            let kind = project_server_failure_kind(case["code"].as_str().map(str::to_owned));
            assert_eq!(json!(kind), case["expect"], "{case}");
        }
    }

    #[test]
    fn a_panic_becomes_an_error() {
        let answer = envelope::<Value>("test", || panic!("planted"));
        assert_eq!(outcome(&answer, "test"), json!({ "error": "internal" }));
        assert!(!answer.contains("planted"));
    }
}
