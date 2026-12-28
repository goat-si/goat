//! The five control paths agents use for every change to GOAT itself: control.find, control.plan, control.run,
//! control.status and control.undo. Both halves use this file: the router (goat2-host-mcp) checks a call with it, and
//! the host (goat2-host-mcp-dispatch, mcp/control_plane.rs) decodes the same arguments. What may change, and how risky
//! that is, comes from [goat2_contracts::CONTROL_REGISTRY].

use goat2_contracts::{ActionPlan, ControlScope, is_valid_sha256_hex};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::control_extended::valid_client_request_id;

pub const PATHS: &[&str] = &[
    "control.find",
    "control.plan",
    "control.run",
    "control.status",
    "control.undo",
];

pub const MAX_FIND_LIMIT: u32 = 100;
pub const MAX_STATUS_LIMIT: u32 = 50;
const MAX_QUERY_CHARS: usize = 200;

pub fn handles(path: &str) -> bool {
    PATHS.contains(&path)
}

/// control.find arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ControlFindArgs {
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub ids: Option<Vec<String>>,
    #[serde(default)]
    pub scope: Option<ControlScope>,
    #[serde(default)]
    pub limit: Option<u32>,
    #[serde(default)]
    pub host: Option<String>,
}

/// control.plan arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ControlPlanArgs {
    pub plan: ActionPlan,
}

/// control.run arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ControlRunArgs {
    pub plan: ActionPlan,
    /// The hash control.plan returned. The call is refused when the plan is another one.
    #[serde(default)]
    pub plan_hash: Option<String>,
    pub client_request_id: String,
}

/// control.status arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ControlStatusArgs {
    #[serde(default)]
    pub run_id: Option<String>,
    #[serde(default)]
    pub limit: Option<u32>,
}

/// control.undo arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ControlUndoArgs {
    pub run_id: String,
}

fn decodes<T: DeserializeOwned>(args: &Value) -> Result<(), serde_json::Error> {
    serde_json::from_value::<T>(args.clone()).map(|_| ())
}

/// Decodes the arguments of a control path. None when path is not one.
pub fn validate(path: &str, args: &Value) -> Option<Result<(), serde_json::Error>> {
    match path {
        "control.find" => Some(decodes::<ControlFindArgs>(args)),
        "control.plan" => Some(decodes::<ControlPlanArgs>(args)),
        "control.run" => Some(decodes::<ControlRunArgs>(args)),
        "control.status" => Some(decodes::<ControlStatusArgs>(args)),
        "control.undo" => Some(decodes::<ControlUndoArgs>(args)),
        _ => None,
    }
}

fn valid_run_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// What is wrong with the arguments of a control path, checked before a caller is resolved or a key is reserved.
pub fn problem(path: &str, args: &Value) -> Option<String> {
    if let Some(Err(error)) = validate(path, args) {
        return Some(error.to_string());
    }
    let args = args.clone();
    match path {
        "control.find" => {
            let args: ControlFindArgs = serde_json::from_value(args).ok()?;
            let host_ok = args.host.as_deref().is_none_or(|host| {
                !host.trim().is_empty()
                    && host.encode_utf16().count() <= 256
                    && !host.chars().any(char::is_control)
            });
            if !host_ok {
                return Some("host must be a machine name or id".into());
            }
            if args
                .query
                .is_some_and(|q| q.chars().count() > MAX_QUERY_CHARS)
            {
                return Some(format!(
                    "query may have at most {MAX_QUERY_CHARS} characters"
                ));
            }
            if args
                .ids
                .is_some_and(|ids| ids.is_empty() || ids.len() > MAX_FIND_LIMIT as usize)
            {
                return Some(format!("ids must hold 1 to {MAX_FIND_LIMIT} control ids"));
            }
            bad_limit(args.limit, MAX_FIND_LIMIT)
        }
        "control.run" => {
            let args: ControlRunArgs = serde_json::from_value(args).ok()?;
            if !valid_client_request_id(&args.client_request_id) {
                return Some("clientRequestId is required".into());
            }
            args.plan_hash
                .is_some_and(|hash| !is_valid_sha256_hex(&hash))
                .then(|| {
                    "planHash must be the 64 lowercase hex characters control.plan returned".into()
                })
        }
        "control.status" => {
            let args: ControlStatusArgs = serde_json::from_value(args).ok()?;
            if args.run_id.is_some_and(|id| !valid_run_id(&id)) {
                return Some("runId must be one control.run returned".into());
            }
            bad_limit(args.limit, MAX_STATUS_LIMIT)
        }
        "control.undo" => {
            let args: ControlUndoArgs = serde_json::from_value(args).ok()?;
            (!valid_run_id(&args.run_id)).then(|| "runId must be one control.run returned".into())
        }
        _ => None,
    }
}

fn bad_limit(limit: Option<u32>, max: u32) -> Option<String> {
    limit
        .is_some_and(|limit| limit == 0 || limit > max)
        .then(|| format!("limit must be 1 to {max}"))
}

/// The machine the router asks a settings.write approval for: this one (None) when any step runs here, else the
/// machine of the first step. The host checks every machine of the plan before the router gets here.
pub fn run_gate_target(args: &Value) -> Option<String> {
    let args: ControlRunArgs = serde_json::from_value(args.clone()).ok()?;
    let steps = args.plan.steps();
    if steps.iter().any(|step| step.host.is_none()) {
        return None;
    }
    let host = steps.first()?.host.as_deref()?;
    Some(format!("mcp_host:{host}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn run(steps: Value) -> Value {
        json!({"plan": {"schema": 1, "steps": steps, "maxParallel": 1}, "clientRequestId": "r"})
    }

    #[test]
    fn a_bad_call_is_named_before_anything_runs() {
        let step = json!({"id": "a", "action": {"type": "update_setting", "key": "finalConfirm", "value": true}});
        let good = run(json!([step]));
        assert_eq!(problem("control.run", &good), None);
        for (field, value) in [
            ("clientRequestId", json!(" ")),
            ("planHash", json!("abc")),
            ("host", json!("mini")),
            (
                "plan",
                json!({"schema": 2, "steps": [step], "maxParallel": 1}),
            ),
        ] {
            let mut bad = good.clone();
            bad[field] = value;
            assert!(problem("control.run", &bad).is_some(), "{field}");
        }
        assert!(problem("control.find", &json!({"limit": 0})).is_some());
        assert!(problem("control.find", &json!({"scope": "setting"})).is_none());
        assert!(problem("control.status", &json!({"runId": "../x"})).is_some());
        assert!(problem("control.undo", &json!({})).is_some());
        assert_eq!(problem("bot.list", &json!({"x": 1})), None);
    }

    #[test]
    fn the_first_approval_names_this_machine_when_a_step_runs_here() {
        let step = |id: &str, host: Option<&str>| json!({"id": id, "host": host, "action": {"type": "update_setting", "key": "finalConfirm", "value": true}});
        assert_eq!(
            run_gate_target(&run(json!([step("a", Some("mini")), step("b", None)]))),
            None
        );
        assert_eq!(
            run_gate_target(&run(json!([
                step("a", Some("mini")),
                step("b", Some("studio"))
            ])))
            .as_deref(),
            Some("mcp_host:mini")
        );
    }
}
