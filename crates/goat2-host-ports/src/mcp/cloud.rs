//! The `cloud.*` tools: their arguments, and the one place that turns them into a `cloud_agent` request. The router checks a call with
//! it, the approval gate reads it and the handler sends it, so the three never disagree about what a call does.

use goat2_contracts::{
    CloudAgentControl, CloudAgentPreflightRequest, CloudAgentProviderIdKnown, CloudAgentRepoTarget,
    CloudAgentRequest, CloudAgentSpawnRequest,
};
use serde::de::Error as _;
use serde::{Deserialize, Serialize};
use serde_json::{Error, Value};

/// Sessions `cloud.status` lists when the caller names no number.
pub const CLOUD_STATUS_PAGE: u32 = 20;

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CloudCapabilitiesArgs {}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CloudStatusArgs {
    /// Absent: the newest sessions.
    pub session_id: Option<String>,
    /// Ask the provider. Never wakes a machine.
    #[serde(default)]
    pub refresh: bool,
    pub limit: Option<u32>,
    pub cursor: Option<String>,
}

/// The fields of [CloudAgentSpawnRequest], which checks them, and the key.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CloudStartArgs {
    pub provider_id: CloudAgentProviderIdKnown,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_instance_id: Option<String>,
    pub prompt: String,
    #[serde(default)]
    pub repos: Vec<CloudAgentRepoTarget>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vm_preset: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub operating_system: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_cost_cents: Option<u32>,
    pub client_request_id: String,
}

/// `cloud.sleep` and `cloud.stop`.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CloudSessionArgs {
    pub session_id: String,
    pub client_request_id: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CloudWakeArgs {
    pub session_id: String,
    #[serde(default)]
    pub allow_wake: bool,
    pub client_request_id: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CloudKeepAwakeArgs {
    pub session_id: String,
    pub enabled: bool,
    pub client_request_id: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CloudRaiseBudgetArgs {
    pub session_id: String,
    pub max_cost_cents: u32,
    #[serde(default)]
    pub allow_wake: bool,
    pub client_request_id: String,
}

/// What one tool call asks for.
#[derive(Debug, Clone, PartialEq)]
pub struct CloudStep {
    pub request: CloudAgentRequest,
    /// Set for every write.
    pub client_request_id: Option<String>,
    /// The step can start a sleeping machine, and the caller did not say `allowWake`.
    pub lacks_allow_wake: bool,
}

pub fn handles(path: &str) -> bool {
    matches!(
        path,
        "cloud.capabilities" | "cloud.preflight" | "cloud.status"
    ) || is_write(path)
}

pub fn is_write(path: &str) -> bool {
    matches!(
        path,
        "cloud.start"
            | "cloud.sleep"
            | "cloud.wake"
            | "cloud.keep_awake"
            | "cloud.raise_budget"
            | "cloud.stop"
    )
}

/// Reads the arguments of one `cloud.*` call. `None` for another path.
pub fn step(path: &str, args: &Value) -> Option<Result<CloudStep, Error>> {
    let args = args.clone();
    Some(match path {
        "cloud.capabilities" => serde_json::from_value::<CloudCapabilitiesArgs>(args)
            .map(|_| read(CloudAgentRequest::Overview {})),
        "cloud.preflight" => serde_json::from_value::<CloudAgentPreflightRequest>(args)
            .map(|input| read(CloudAgentRequest::Preflight { input })),
        "cloud.status" => status(args),
        "cloud.start" => start(args),
        "cloud.sleep" => serde_json::from_value::<CloudSessionArgs>(args).and_then(|a| {
            control(
                a.session_id,
                CloudAgentControl::Sleep {},
                a.client_request_id,
            )
        }),
        "cloud.stop" => serde_json::from_value::<CloudSessionArgs>(args).and_then(|a| {
            control(
                a.session_id,
                CloudAgentControl::Stop {},
                a.client_request_id,
            )
        }),
        "cloud.keep_awake" => serde_json::from_value::<CloudKeepAwakeArgs>(args).and_then(|a| {
            let step = if a.enabled {
                CloudAgentControl::KeepAwake {}
            } else {
                CloudAgentControl::CancelKeepAwake {}
            };
            control(a.session_id, step, a.client_request_id)
        }),
        "cloud.wake" => serde_json::from_value::<CloudWakeArgs>(args).and_then(|a| {
            let step = control(
                a.session_id,
                CloudAgentControl::Wake {},
                a.client_request_id,
            )?;
            Ok(waking(step, a.allow_wake))
        }),
        "cloud.raise_budget" => {
            serde_json::from_value::<CloudRaiseBudgetArgs>(args).and_then(|a| {
                let raise = CloudAgentControl::RaiseBudgetAndResume {
                    max_cost_cents: a.max_cost_cents,
                };
                let step = control(a.session_id, raise, a.client_request_id)?;
                Ok(waking(step, a.allow_wake))
            })
        }
        _ => return None,
    })
}

fn read(request: CloudAgentRequest) -> CloudStep {
    CloudStep {
        request,
        client_request_id: None,
        lacks_allow_wake: false,
    }
}

fn waking(step: CloudStep, allow_wake: bool) -> CloudStep {
    CloudStep {
        lacks_allow_wake: !allow_wake,
        ..step
    }
}

fn write(request: CloudAgentRequest, key: String) -> Result<CloudStep, Error> {
    if key.trim().is_empty() || key.encode_utf16().count() > 256 {
        return Err(Error::custom(
            "clientRequestId must be 1 to 256 non-blank characters",
        ));
    }
    Ok(CloudStep {
        request: checked(&request)?,
        client_request_id: Some(key),
        lacks_allow_wake: false,
    })
}

/// The contract's own limits apply while a request is read, so a built one is read once.
fn checked(request: &CloudAgentRequest) -> Result<CloudAgentRequest, Error> {
    serde_json::from_value(serde_json::to_value(request)?)
}

fn control(id: String, control: CloudAgentControl, key: String) -> Result<CloudStep, Error> {
    write(CloudAgentRequest::Control { id, control }, key)
}

fn start(args: Value) -> Result<CloudStep, Error> {
    let args: CloudStartArgs = serde_json::from_value(args)?;
    let mut fields = serde_json::to_value(&args)?;
    if let Some(fields) = fields.as_object_mut() {
        fields.remove("clientRequestId");
    }
    let input: CloudAgentSpawnRequest = serde_json::from_value(fields)?;
    write(CloudAgentRequest::Spawn { input }, args.client_request_id)
}

fn status(args: Value) -> Result<CloudStep, Error> {
    let args: CloudStatusArgs = serde_json::from_value(args)?;
    let request = match args.session_id {
        Some(_) if args.limit.is_some() || args.cursor.is_some() => {
            return Err(Error::custom(
                "limit and cursor list sessions, so leave out sessionId",
            ));
        }
        Some(id) => CloudAgentRequest::Session {
            id,
            refresh: args.refresh,
        },
        None if args.refresh => {
            return Err(Error::custom(
                "refresh asks about one session, so pass sessionId",
            ));
        }
        None => CloudAgentRequest::Sessions {
            limit: Some(args.limit.unwrap_or(CLOUD_STATUS_PAGE)),
            cursor: args.cursor,
        },
    };
    Ok(read(checked(&request)?))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn built(path: &str, args: Value) -> CloudStep {
        step(path, &args).expect("a cloud path").expect("valid")
    }

    #[test]
    fn each_tool_builds_its_own_request() {
        let on = |extra: Value| {
            let mut args = json!({ "sessionId": "s", "clientRequestId": "k" });
            let extra = extra.as_object().unwrap().clone();
            args.as_object_mut().unwrap().extend(extra);
            args
        };
        let control = |control: Value| json!({ "kind": "control", "id": "s", "control": control });
        let repos = json!([{ "remoteUrl": "https://github.com/acme/app" }]);
        for (path, args, request) in [
            (
                "cloud.capabilities",
                json!({}),
                json!({ "kind": "overview" }),
            ),
            (
                "cloud.status",
                json!({}),
                json!({ "kind": "sessions", "limit": 20 }),
            ),
            (
                "cloud.status",
                json!({ "sessionId": "s" }),
                json!({ "kind": "session", "id": "s" }),
            ),
            (
                "cloud.status",
                json!({ "sessionId": "s", "refresh": true }),
                json!({ "kind": "session", "id": "s", "refresh": true }),
            ),
            (
                "cloud.preflight",
                json!({ "providerId": "devinCloud", "repos": repos }),
                json!({ "kind": "preflight", "input": { "providerId": "devinCloud", "repos": repos } }),
            ),
            (
                "cloud.start",
                json!({ "providerId": "devinCloud", "prompt": "Fix it", "repos": repos, "maxCostCents": 500, "clientRequestId": "k" }),
                json!({ "kind": "spawn", "input": { "providerId": "devinCloud", "prompt": "Fix it", "repos": repos, "maxCostCents": 500 } }),
            ),
            (
                "cloud.sleep",
                on(json!({})),
                control(json!({ "kind": "sleep" })),
            ),
            (
                "cloud.stop",
                on(json!({})),
                control(json!({ "kind": "stop" })),
            ),
            (
                "cloud.wake",
                on(json!({ "allowWake": true })),
                control(json!({ "kind": "wake" })),
            ),
            (
                "cloud.keep_awake",
                on(json!({ "enabled": true })),
                control(json!({ "kind": "keepAwake" })),
            ),
            (
                "cloud.keep_awake",
                on(json!({ "enabled": false })),
                control(json!({ "kind": "cancelKeepAwake" })),
            ),
            (
                "cloud.raise_budget",
                on(json!({ "maxCostCents": 900, "allowWake": true })),
                control(json!({ "kind": "raiseBudgetAndResume", "maxCostCents": 900 })),
            ),
        ] {
            let step = built(path, args);
            assert_eq!(
                serde_json::to_value(&step.request).unwrap(),
                request,
                "{path}"
            );
            assert_eq!(step.request.is_write(), is_write(path), "{path}");
            assert_eq!(step.client_request_id.is_some(), is_write(path), "{path}");
            assert!(!step.lacks_allow_wake, "{path}");
            assert!(handles(path));
        }
        assert!(step("cloud.other", &json!({})).is_none());
    }

    #[test]
    fn a_waking_step_says_when_nobody_agreed() {
        for args in [json!({}), json!({ "allowWake": false })] {
            for (path, more) in [
                ("cloud.wake", json!({})),
                ("cloud.raise_budget", json!({ "maxCostCents": 5 })),
            ] {
                let mut call = json!({ "sessionId": "s", "clientRequestId": "k" });
                for extra in [&args, &more] {
                    let extra = extra.as_object().unwrap().clone();
                    call.as_object_mut().unwrap().extend(extra);
                }
                assert!(built(path, call).lacks_allow_wake, "{path}");
            }
        }
    }

    #[test]
    fn wrong_arguments_are_refused() {
        let many = vec![json!({ "remoteUrl": "https://github.com/acme/app" }); 17];
        for (path, args) in [
            ("cloud.capabilities", json!({ "host": "other" })),
            ("cloud.status", json!({ "allowWake": true })),
            ("cloud.status", json!({ "refresh": true })),
            ("cloud.status", json!({ "sessionId": "s", "limit": 5 })),
            ("cloud.status", json!({ "sessionId": " " })),
            ("cloud.status", json!({ "limit": 101 })),
            (
                "cloud.preflight",
                json!({ "providerId": "devinCloud", "repos": [] }),
            ),
            (
                "cloud.preflight",
                json!({ "providerId": "devinCloud", "repos": many }),
            ),
            (
                "cloud.start",
                json!({ "providerId": "devinCloud", "prompt": "x" }),
            ),
            (
                "cloud.start",
                json!({ "providerId": "devinCloud", "prompt": "x", "clientRequestId": " " }),
            ),
            (
                "cloud.start",
                json!({ "providerId": "devinCloud", "prompt": " ", "clientRequestId": "k" }),
            ),
            (
                "cloud.start",
                json!({ "providerId": "other", "prompt": "x", "clientRequestId": "k" }),
            ),
            (
                "cloud.start",
                json!({ "providerId": "devinCloud", "prompt": "x", "maxCostCents": 0, "clientRequestId": "k" }),
            ),
            ("cloud.sleep", json!({ "sessionId": "s" })),
            (
                "cloud.sleep",
                json!({ "sessionId": "s", "allowWake": true, "clientRequestId": "k" }),
            ),
            (
                "cloud.keep_awake",
                json!({ "sessionId": "s", "clientRequestId": "k" }),
            ),
            (
                "cloud.raise_budget",
                json!({ "sessionId": "s", "maxCostCents": 0, "allowWake": true, "clientRequestId": "k" }),
            ),
        ] {
            assert!(
                step(path, &args).expect("a cloud path").is_err(),
                "{path} {args}"
            );
        }
    }
}
