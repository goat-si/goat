//! Connect Apps view model for Swift and Kotlin: one snapshot and one query in, one JSON envelope out.

use goat2_client_core::domains::connectors::{
    CONNECT_APPS_SCHEMA_VERSION, ConnectAppsProjection, project_connect_apps,
};
use serde::Serialize;

const KIND: &str = "connect_apps_projection";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OkEnvelope {
    schema_version: i32,
    ok: bool,
    kind: &'static str,
    data: ConnectAppsProjection,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ErrorEnvelope<'a> {
    schema_version: i32,
    ok: bool,
    kind: &'static str,
    error: ErrorBody<'a>,
}

#[derive(Serialize)]
struct ErrorBody<'a> {
    code: &'a str,
    message: &'a str,
}

fn error_json(code: &str, message: &str) -> String {
    serde_json::json!(ErrorEnvelope {
        schema_version: CONNECT_APPS_SCHEMA_VERSION,
        ok: false,
        kind: KIND,
        error: ErrorBody { code, message },
    })
    .to_string()
}

/// Projects the body of `GET /api/connectors/snapshot` into the Connect Apps view model.
///
/// `snapshot_json` may be empty when nothing was loaded. `query_json` may be empty for the whole list. Its fields are
/// `view`, `category`, `search`, `offline`, `botId`, `localStates` and `clientConfiguredKeys`.
///
/// Returns `{ schemaVersion, ok: true, kind, data }`, or `{ schemaVersion, ok: false, kind, error: { code, message } }` with
/// the code `invalid_snapshot` or `invalid_query`. The message is for logs and never repeats the input.
#[uniffi::export]
pub fn project_connect_apps_json(snapshot_json: String, query_json: String) -> String {
    match project_connect_apps(&snapshot_json, &query_json) {
        Ok(data) => serde_json::to_string(&OkEnvelope {
            schema_version: CONNECT_APPS_SCHEMA_VERSION,
            ok: true,
            kind: KIND,
            data,
        })
        .unwrap_or_else(|_| error_json("serialization_failed", "the list could not be written")),
        Err(error) => error_json(error.code(), &error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    const FIXTURE: &str =
        include_str!("../../../goat2-client-core/tests/fixtures/connect_apps_projection.json");

    fn call(snapshot: &str, query: &str) -> Value {
        serde_json::from_str(&project_connect_apps_json(
            snapshot.to_owned(),
            query.to_owned(),
        ))
        .expect("envelope is JSON")
    }

    #[test]
    fn every_shared_case_crosses_the_boundary_unchanged() {
        let fixture: Value = serde_json::from_str(FIXTURE).expect("fixture");
        let cases = fixture["cases"].as_array().expect("cases");
        assert!(!cases.is_empty());
        let mut exact = 0;
        for case in cases {
            let name = case["name"].as_str().expect("name");
            let snapshot = case["snapshot"]
                .as_str()
                .map(|key| fixture["snapshots"][key].to_string())
                .unwrap_or_default();
            let query = case["query"].to_string();
            let envelope = call(&snapshot, &query);
            assert_eq!(envelope["schemaVersion"], 1, "{name}");
            assert_eq!(envelope["ok"], true, "{name}");
            assert_eq!(envelope["kind"], "connect_apps_projection", "{name}");
            let core = project_connect_apps(&snapshot, &query).expect("projects");
            assert_eq!(
                envelope["data"],
                serde_json::to_value(core).expect("serializes"),
                "{name}"
            );
            if case["exact"] == json!(true) {
                exact += 1;
                assert_eq!(envelope["data"], case["expect"], "{name}");
            }
        }
        assert!(exact > 0, "one case pins the complete output");
    }

    #[test]
    fn refused_input_returns_a_code() {
        for (snapshot, query, code) in [
            ("{", "", "invalid_snapshot"),
            (r#"{"code":"remote_unavailable"}"#, "", "invalid_snapshot"),
            ("", r#"{"category":"passwords"}"#, "invalid_query"),
        ] {
            let envelope = call(snapshot, query);
            assert_eq!(envelope["schemaVersion"], 1);
            assert_eq!(envelope["ok"], false);
            assert_eq!(envelope["error"]["code"], code);
            assert!(envelope.get("data").is_none());
        }
    }
}
