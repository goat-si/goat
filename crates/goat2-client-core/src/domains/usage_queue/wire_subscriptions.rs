//! Closed-schema wire builders for Live Subscriptions (`PAR-11`).

use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::UsageQueueError;
use super::wire_common::{
    WireFrameOutput, WireMachineRef, build_frame_output, deserialize_present_nonnull,
    parse_closed_params, validate_frame_id, validate_optional_frame_id, validate_optional_machine,
    validate_project_text,
};
use super::wire_vcs_memory_types::WirePullRequestRef;

/// All 8 `PAR-11` live subscription frame discriminants.
pub const SUPPORTED_SUBSCRIPTION_FRAME_TYPES: &[&str] = &[
    "subscribe_pull_request",
    "subscribe_pull_request_refreshes",
    "subscribe_vcs_branch",
    "subscribe_vcs_status",
    "subscribe_workspace",
    "subscribe_usage",
    "subscribe_fleet_usage",
    "subscribe_project_clones",
];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SimpleSubParams {
    sub_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SubscribePullRequestParams {
    sub_id: String,
    cwd: String,
    pull_request: WirePullRequestRef,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    thread_id: Option<String>,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    machine: Option<WireMachineRef>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SubscribeVcsBranchParams {
    sub_id: String,
    cwd: String,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    thread_id: Option<String>,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    machine: Option<WireMachineRef>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SubscribeVcsStatusParams {
    sub_id: String,
    cwd: String,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    thread_id: Option<String>,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    include_pr: Option<bool>,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    include_branch_changes: Option<bool>,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    machine: Option<WireMachineRef>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SubscribeWorkspaceParams {
    sub_id: String,
    cwd: String,
    directories: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    thread_id: Option<String>,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    machine: Option<WireMachineRef>,
}

fn insert_opt_machine(
    obj: &mut Map<String, Value>,
    machine: Option<WireMachineRef>,
) -> Result<(), UsageQueueError> {
    if let Some(m) = validate_optional_machine(machine)? {
        let v = serde_json::to_value(m)
            .map_err(|err| UsageQueueError::invalid_json(err.to_string()))?;
        obj.insert("machine".to_owned(), v);
    }
    Ok(())
}

/// Builds a closed-schema wire frame for any of the 8 `PAR-11` live subscription types.
pub fn build_subscription_frame(
    frame_type: &str,
    params_json: &str,
) -> Result<WireFrameOutput, UsageQueueError> {
    match frame_type.trim() {
        "subscribe_pull_request" => {
            let p: SubscribePullRequestParams = parse_closed_params(params_json)?;
            let mut obj = Map::new();
            obj.insert("type".to_owned(), json!("subscribe_pull_request"));
            obj.insert(
                "subId".to_owned(),
                json!(validate_frame_id(&p.sub_id, "subId")?),
            );
            obj.insert(
                "cwd".to_owned(),
                json!(validate_project_text(&p.cwd, "cwd")?),
            );
            obj.insert(
                "pullRequest".to_owned(),
                p.pull_request.validated("pullRequest")?,
            );
            if let Some(tid) = validate_optional_frame_id(p.thread_id, "threadId")? {
                obj.insert("threadId".to_owned(), json!(tid));
            }
            insert_opt_machine(&mut obj, p.machine)?;
            build_frame_output("subscribe_pull_request", &Value::Object(obj))
        }
        kind @ ("subscribe_pull_request_refreshes"
        | "subscribe_usage"
        | "subscribe_fleet_usage"
        | "subscribe_project_clones") => {
            let p: SimpleSubParams = parse_closed_params(params_json)?;
            let obj = json!({
                "type": kind,
                "subId": validate_frame_id(&p.sub_id, "subId")?,
            });
            build_frame_output(kind, &obj)
        }
        "subscribe_vcs_branch" => {
            let p: SubscribeVcsBranchParams = parse_closed_params(params_json)?;
            let mut obj = Map::new();
            obj.insert("type".to_owned(), json!("subscribe_vcs_branch"));
            obj.insert(
                "subId".to_owned(),
                json!(validate_frame_id(&p.sub_id, "subId")?),
            );
            obj.insert(
                "cwd".to_owned(),
                json!(validate_project_text(&p.cwd, "cwd")?),
            );
            if let Some(tid) = validate_optional_frame_id(p.thread_id, "threadId")? {
                obj.insert("threadId".to_owned(), json!(tid));
            }
            insert_opt_machine(&mut obj, p.machine)?;
            build_frame_output("subscribe_vcs_branch", &Value::Object(obj))
        }
        "subscribe_vcs_status" => {
            let p: SubscribeVcsStatusParams = parse_closed_params(params_json)?;
            let mut obj = Map::new();
            obj.insert("type".to_owned(), json!("subscribe_vcs_status"));
            obj.insert(
                "subId".to_owned(),
                json!(validate_frame_id(&p.sub_id, "subId")?),
            );
            obj.insert(
                "cwd".to_owned(),
                json!(validate_project_text(&p.cwd, "cwd")?),
            );
            if let Some(tid) = validate_optional_frame_id(p.thread_id, "threadId")? {
                obj.insert("threadId".to_owned(), json!(tid));
            }
            if let Some(v) = p.include_pr {
                obj.insert("includePr".to_owned(), json!(v));
            }
            if let Some(v) = p.include_branch_changes {
                obj.insert("includeBranchChanges".to_owned(), json!(v));
            }
            insert_opt_machine(&mut obj, p.machine)?;
            build_frame_output("subscribe_vcs_status", &Value::Object(obj))
        }
        "subscribe_workspace" => {
            let p: SubscribeWorkspaceParams = parse_closed_params(params_json)?;
            let cwd = validate_project_text(&p.cwd, "cwd")?;
            for dir in &p.directories {
                if dir.contains('\0') {
                    return Err(UsageQueueError::invalid_input(
                        "directories",
                        "directory entries must not contain NUL",
                    ));
                }
            }
            let mut obj = Map::new();
            obj.insert("type".to_owned(), json!("subscribe_workspace"));
            obj.insert(
                "subId".to_owned(),
                json!(validate_frame_id(&p.sub_id, "subId")?),
            );
            obj.insert("cwd".to_owned(), json!(cwd));
            obj.insert("directories".to_owned(), json!(p.directories));
            if let Some(tid) = validate_optional_frame_id(p.thread_id, "threadId")? {
                obj.insert("threadId".to_owned(), json!(tid));
            }
            insert_opt_machine(&mut obj, p.machine)?;
            build_frame_output("subscribe_workspace", &Value::Object(obj))
        }
        other => Err(UsageQueueError::UnsupportedFrameType {
            frame_type: other.to_owned(),
        }),
    }
}
