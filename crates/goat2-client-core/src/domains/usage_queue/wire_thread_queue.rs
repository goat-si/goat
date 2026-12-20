//! Closed-schema wire builders for Thread Worktree, Goal & Queue Control (`PAR-07`).
//!
//! Every emitted frame conforms to `goat2_contracts::ClientFrame` with strict unknown-field
//! rejection (`deny_unknown_fields`) and field-level validation.

use std::collections::HashSet;

use serde_json::{Map, Value, json};

use super::UsageQueueError;
use super::wire_common::{
    MAX_STOP_AGENTS_TARGETS, WireFrameOutput, WireMachineRef, build_frame_output,
    parse_closed_params, validate_absolute_worktree_path, validate_frame_id,
    validate_lowercase_sha256, validate_optional_frame_id, validate_optional_machine,
    validate_safe_nonneg_i64, validate_trimmed_bounded,
};
use super::wire_thread_queue_types::*;

/// All 17 `PAR-07` Thread Worktree, Goal & Queue Control frame discriminants.
pub const SUPPORTED_THREAD_QUEUE_FRAME_TYPES: &[&str] = &[
    "goal_control",
    "persistence_control",
    "merge_back",
    "restore_thread_workspace",
    "change_thread_workspace",
    "reorder_queued",
    "promote_to_steer",
    "stop_held_turn",
    "revert_checkpoint",
    "approve_worktree_script",
    "resync_item",
    "retry_thread",
    "edit_queued",
    "resume_queue",
    "stop_agents",
    "get_turn_item",
    "set_machine_interest",
];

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

/// Builds a closed-schema wire frame for any of the 17 `PAR-07` thread/queue operations.
pub fn build_thread_queue_frame(
    frame_type: &str,
    params_json: &str,
) -> Result<WireFrameOutput, UsageQueueError> {
    match frame_type.trim() {
        "goal_control" => {
            let p: GoalControlParams = parse_closed_params(params_json)?;
            let mut obj = Map::new();
            obj.insert("type".to_owned(), json!("goal_control"));
            obj.insert(
                "reqId".to_owned(),
                json!(validate_frame_id(&p.req_id, "reqId")?),
            );
            obj.insert(
                "clientRequestId".to_owned(),
                json!(validate_frame_id(&p.client_request_id, "clientRequestId")?),
            );
            obj.insert(
                "threadId".to_owned(),
                json!(validate_frame_id(&p.thread_id, "threadId")?),
            );
            obj.insert("action".to_owned(), json!(p.action));
            insert_opt_machine(&mut obj, p.machine)?;
            build_frame_output("goal_control", &Value::Object(obj))
        }
        "persistence_control" => {
            let p: PersistenceControlParams = parse_closed_params(params_json)?;
            let mut obj = Map::new();
            obj.insert("type".to_owned(), json!("persistence_control"));
            obj.insert(
                "reqId".to_owned(),
                json!(validate_frame_id(&p.req_id, "reqId")?),
            );
            obj.insert(
                "clientRequestId".to_owned(),
                json!(validate_frame_id(&p.client_request_id, "clientRequestId")?),
            );
            obj.insert(
                "threadId".to_owned(),
                json!(validate_frame_id(&p.thread_id, "threadId")?),
            );
            obj.insert("action".to_owned(), json!(p.action));
            obj.insert(
                "expectedRunId".to_owned(),
                json!(validate_frame_id(&p.expected_run_id, "expectedRunId")?),
            );
            insert_opt_machine(&mut obj, p.machine)?;
            build_frame_output("persistence_control", &Value::Object(obj))
        }
        "merge_back" => {
            let p: MergeBackParams = parse_closed_params(params_json)?;
            let mut obj = Map::new();
            obj.insert("type".to_owned(), json!("merge_back"));
            obj.insert(
                "reqId".to_owned(),
                json!(validate_frame_id(&p.req_id, "reqId")?),
            );
            obj.insert(
                "clientRequestId".to_owned(),
                json!(validate_frame_id(&p.client_request_id, "clientRequestId")?),
            );
            obj.insert(
                "threadId".to_owned(),
                json!(validate_frame_id(&p.thread_id, "threadId")?),
            );
            obj.insert(
                "targetThreadId".to_owned(),
                json!(validate_frame_id(&p.target_thread_id, "targetThreadId")?),
            );
            if let Some(run_id) = validate_optional_frame_id(p.run_id, "runId")? {
                obj.insert("runId".to_owned(), json!(run_id));
            }
            insert_opt_machine(&mut obj, p.machine)?;
            build_frame_output("merge_back", &Value::Object(obj))
        }
        "restore_thread_workspace" => {
            let p: RestoreThreadWorkspaceParams = parse_closed_params(params_json)?;
            let mut obj = Map::new();
            obj.insert("type".to_owned(), json!("restore_thread_workspace"));
            obj.insert(
                "reqId".to_owned(),
                json!(validate_frame_id(&p.req_id, "reqId")?),
            );
            obj.insert(
                "clientRequestId".to_owned(),
                json!(validate_frame_id(&p.client_request_id, "clientRequestId")?),
            );
            obj.insert(
                "threadId".to_owned(),
                json!(validate_frame_id(&p.thread_id, "threadId")?),
            );
            obj.insert("mode".to_owned(), json!(p.mode));
            insert_opt_machine(&mut obj, p.machine)?;
            build_frame_output("restore_thread_workspace", &Value::Object(obj))
        }
        "change_thread_workspace" => {
            let p: ChangeThreadWorkspaceParams = parse_closed_params(params_json)?;
            let strategy = p.workspace_strategy.validated()?;
            let mut obj = Map::new();
            obj.insert("type".to_owned(), json!("change_thread_workspace"));
            obj.insert(
                "reqId".to_owned(),
                json!(validate_frame_id(&p.req_id, "reqId")?),
            );
            obj.insert(
                "clientRequestId".to_owned(),
                json!(validate_frame_id(&p.client_request_id, "clientRequestId")?),
            );
            obj.insert(
                "threadId".to_owned(),
                json!(validate_frame_id(&p.thread_id, "threadId")?),
            );
            obj.insert(
                "workspaceStrategy".to_owned(),
                serde_json::to_value(strategy)
                    .map_err(|err| UsageQueueError::invalid_json(err.to_string()))?,
            );
            match p.expected_worktree_path {
                None => {}
                Some(None) => {
                    obj.insert("expectedWorktreePath".to_owned(), Value::Null);
                }
                Some(Some(path)) => {
                    obj.insert(
                        "expectedWorktreePath".to_owned(),
                        json!(validate_absolute_worktree_path(
                            &path,
                            "expectedWorktreePath"
                        )?),
                    );
                }
            }
            match p.expected_branch {
                None => {}
                Some(None) => {
                    obj.insert("expectedBranch".to_owned(), Value::Null);
                }
                Some(Some(branch)) => {
                    obj.insert(
                        "expectedBranch".to_owned(),
                        json!(validate_trimmed_bounded(
                            &branch,
                            "expectedBranch",
                            1,
                            256,
                            false
                        )?),
                    );
                }
            }
            insert_opt_machine(&mut obj, p.machine)?;
            build_frame_output("change_thread_workspace", &Value::Object(obj))
        }
        "reorder_queued" => {
            let p: ReorderQueuedParams = parse_closed_params(params_json)?;
            let mut validated_ids = Vec::with_capacity(p.input_ids.len());
            for id in &p.input_ids {
                validated_ids.push(validate_frame_id(id, "inputIds")?);
            }
            let mut obj = Map::new();
            obj.insert("type".to_owned(), json!("reorder_queued"));
            obj.insert(
                "reqId".to_owned(),
                json!(validate_frame_id(&p.req_id, "reqId")?),
            );
            obj.insert(
                "clientRequestId".to_owned(),
                json!(validate_frame_id(&p.client_request_id, "clientRequestId")?),
            );
            obj.insert(
                "threadId".to_owned(),
                json!(validate_frame_id(&p.thread_id, "threadId")?),
            );
            obj.insert("inputIds".to_owned(), json!(validated_ids));
            if let Some(rev) = p.expected_queue_revision {
                let valid_rev = validate_safe_nonneg_i64(rev, "expectedQueueRevision")?;
                obj.insert("expectedQueueRevision".to_owned(), json!(valid_rev));
            }
            insert_opt_machine(&mut obj, p.machine)?;
            build_frame_output("reorder_queued", &Value::Object(obj))
        }
        "promote_to_steer" => {
            let p: PromoteToSteerParams = parse_closed_params(params_json)?;
            let mut obj = Map::new();
            obj.insert("type".to_owned(), json!("promote_to_steer"));
            obj.insert(
                "reqId".to_owned(),
                json!(validate_frame_id(&p.req_id, "reqId")?),
            );
            obj.insert(
                "clientRequestId".to_owned(),
                json!(validate_frame_id(&p.client_request_id, "clientRequestId")?),
            );
            obj.insert(
                "threadId".to_owned(),
                json!(validate_frame_id(&p.thread_id, "threadId")?),
            );
            obj.insert(
                "inputId".to_owned(),
                json!(validate_frame_id(&p.input_id, "inputId")?),
            );
            insert_opt_machine(&mut obj, p.machine)?;
            build_frame_output("promote_to_steer", &Value::Object(obj))
        }
        "stop_held_turn" => {
            let p: StopHeldTurnParams = parse_closed_params(params_json)?;
            let mut obj = Map::new();
            obj.insert("type".to_owned(), json!("stop_held_turn"));
            obj.insert(
                "reqId".to_owned(),
                json!(validate_frame_id(&p.req_id, "reqId")?),
            );
            obj.insert(
                "clientRequestId".to_owned(),
                json!(validate_frame_id(&p.client_request_id, "clientRequestId")?),
            );
            obj.insert(
                "threadId".to_owned(),
                json!(validate_frame_id(&p.thread_id, "threadId")?),
            );
            obj.insert(
                "nativeTurnId".to_owned(),
                json!(validate_frame_id(&p.native_turn_id, "nativeTurnId")?),
            );
            insert_opt_machine(&mut obj, p.machine)?;
            build_frame_output("stop_held_turn", &Value::Object(obj))
        }
        "revert_checkpoint" => {
            let p: RevertCheckpointParams = parse_closed_params(params_json)?;
            let mut obj = Map::new();
            obj.insert("type".to_owned(), json!("revert_checkpoint"));
            obj.insert(
                "reqId".to_owned(),
                json!(validate_frame_id(&p.req_id, "reqId")?),
            );
            obj.insert(
                "clientRequestId".to_owned(),
                json!(validate_frame_id(&p.client_request_id, "clientRequestId")?),
            );
            obj.insert(
                "threadId".to_owned(),
                json!(validate_frame_id(&p.thread_id, "threadId")?),
            );
            if let Some(turn) = p.turn {
                if turn < 0 {
                    return Err(UsageQueueError::invalid_input(
                        "turn",
                        "must be non-negative",
                    ));
                }
                obj.insert("turn".to_owned(), json!(turn));
            }
            obj.insert("restoreFiles".to_owned(), json!(p.restore_files));
            if let Some(undo) = p.undo {
                obj.insert("undo".to_owned(), json!(undo));
            }
            insert_opt_machine(&mut obj, p.machine)?;
            build_frame_output("revert_checkpoint", &Value::Object(obj))
        }
        "approve_worktree_script" => {
            let p: ApproveWorktreeScriptParams = parse_closed_params(params_json)?;
            let mut obj = Map::new();
            obj.insert("type".to_owned(), json!("approve_worktree_script"));
            obj.insert(
                "reqId".to_owned(),
                json!(validate_frame_id(&p.req_id, "reqId")?),
            );
            obj.insert(
                "clientRequestId".to_owned(),
                json!(validate_frame_id(&p.client_request_id, "clientRequestId")?),
            );
            obj.insert(
                "threadId".to_owned(),
                json!(validate_frame_id(&p.thread_id, "threadId")?),
            );
            obj.insert(
                "expectedRunId".to_owned(),
                json!(validate_frame_id(&p.expected_run_id, "expectedRunId")?),
            );
            obj.insert(
                "expectedDigest".to_owned(),
                json!(validate_lowercase_sha256(
                    &p.expected_digest,
                    "expectedDigest"
                )?),
            );
            insert_opt_machine(&mut obj, p.machine)?;
            build_frame_output("approve_worktree_script", &Value::Object(obj))
        }
        "resync_item" => {
            let p: ResyncItemParams = parse_closed_params(params_json)?;
            let obj = json!({
                "type": "resync_item",
                "subId": validate_frame_id(&p.sub_id, "subId")?,
                "itemId": validate_frame_id(&p.item_id, "itemId")?,
            });
            build_frame_output("resync_item", &obj)
        }
        "retry_thread" => {
            let p: RetryThreadParams = parse_closed_params(params_json)?;
            let mut obj = Map::new();
            obj.insert("type".to_owned(), json!("retry_thread"));
            obj.insert(
                "reqId".to_owned(),
                json!(validate_frame_id(&p.req_id, "reqId")?),
            );
            obj.insert(
                "clientRequestId".to_owned(),
                json!(validate_frame_id(&p.client_request_id, "clientRequestId")?),
            );
            obj.insert(
                "threadId".to_owned(),
                json!(validate_frame_id(&p.thread_id, "threadId")?),
            );
            if let Some(skip) = p.skip_setup {
                obj.insert("skipSetup".to_owned(), json!(skip));
            }
            if let Some(run_id) = validate_optional_frame_id(p.expected_run_id, "expectedRunId")? {
                obj.insert("expectedRunId".to_owned(), json!(run_id));
            }
            insert_opt_machine(&mut obj, p.machine)?;
            build_frame_output("retry_thread", &Value::Object(obj))
        }
        "edit_queued" => {
            let p: EditQueuedParams = parse_closed_params(params_json)?;
            let mut obj = Map::new();
            obj.insert("type".to_owned(), json!("edit_queued"));
            obj.insert(
                "reqId".to_owned(),
                json!(validate_frame_id(&p.req_id, "reqId")?),
            );
            obj.insert(
                "clientRequestId".to_owned(),
                json!(validate_frame_id(&p.client_request_id, "clientRequestId")?),
            );
            obj.insert(
                "threadId".to_owned(),
                json!(validate_frame_id(&p.thread_id, "threadId")?),
            );
            obj.insert(
                "inputId".to_owned(),
                json!(validate_frame_id(&p.input_id, "inputId")?),
            );
            obj.insert("text".to_owned(), json!(p.text));
            if let Some(rev) = p.expected_queue_revision {
                let valid_rev = validate_safe_nonneg_i64(rev, "expectedQueueRevision")?;
                obj.insert("expectedQueueRevision".to_owned(), json!(valid_rev));
            }
            insert_opt_machine(&mut obj, p.machine)?;
            build_frame_output("edit_queued", &Value::Object(obj))
        }
        "resume_queue" => {
            let p: ResumeQueueParams = parse_closed_params(params_json)?;
            let mut obj = Map::new();
            obj.insert("type".to_owned(), json!("resume_queue"));
            obj.insert(
                "reqId".to_owned(),
                json!(validate_frame_id(&p.req_id, "reqId")?),
            );
            obj.insert(
                "clientRequestId".to_owned(),
                json!(validate_frame_id(&p.client_request_id, "clientRequestId")?),
            );
            obj.insert(
                "threadId".to_owned(),
                json!(validate_frame_id(&p.thread_id, "threadId")?),
            );
            if let Some(rev) = p.expected_queue_revision {
                let valid_rev = validate_safe_nonneg_i64(rev, "expectedQueueRevision")?;
                obj.insert("expectedQueueRevision".to_owned(), json!(valid_rev));
            }
            insert_opt_machine(&mut obj, p.machine)?;
            build_frame_output("resume_queue", &Value::Object(obj))
        }
        "stop_agents" => {
            let p: StopAgentsParams = parse_closed_params(params_json)?;
            if p.targets.is_empty() || p.targets.len() > MAX_STOP_AGENTS_TARGETS {
                return Err(UsageQueueError::invalid_input(
                    "targets",
                    format!("must contain 1..={MAX_STOP_AGENTS_TARGETS} unique targets"),
                ));
            }
            let mut seen_thread: HashSet<String> = HashSet::new();
            let mut seen_native: HashSet<(WireEngineDriver, String)> = HashSet::new();
            let mut validated_targets = Vec::with_capacity(p.targets.len());
            for target in p.targets {
                match target {
                    WireStopAgentTarget::Thread {
                        thread_id,
                        expected_run_id,
                    } => {
                        let tid = validate_frame_id(&thread_id, "targets.threadId")?;
                        let rid = validate_frame_id(&expected_run_id, "targets.expectedRunId")?;
                        if !seen_thread.insert(tid.clone()) {
                            return Err(UsageQueueError::invalid_input(
                                "targets",
                                "duplicate thread stop target",
                            ));
                        }
                        validated_targets.push(WireStopAgentTarget::Thread {
                            thread_id: tid,
                            expected_run_id: rid,
                        });
                    }
                    WireStopAgentTarget::Native {
                        driver,
                        subagent_id,
                        expected_run_id,
                    } => {
                        let sid = validate_frame_id(&subagent_id, "targets.subagentId")?;
                        let rid = validate_frame_id(&expected_run_id, "targets.expectedRunId")?;
                        if !seen_native.insert((driver.clone(), sid.clone())) {
                            return Err(UsageQueueError::invalid_input(
                                "targets",
                                "duplicate native stop target",
                            ));
                        }
                        validated_targets.push(WireStopAgentTarget::Native {
                            driver,
                            subagent_id: sid,
                            expected_run_id: rid,
                        });
                    }
                }
            }
            let mut obj = Map::new();
            obj.insert("type".to_owned(), json!("stop_agents"));
            obj.insert(
                "reqId".to_owned(),
                json!(validate_frame_id(&p.req_id, "reqId")?),
            );
            obj.insert(
                "clientRequestId".to_owned(),
                json!(validate_frame_id(&p.client_request_id, "clientRequestId")?),
            );
            obj.insert(
                "threadId".to_owned(),
                json!(validate_frame_id(&p.thread_id, "threadId")?),
            );
            obj.insert(
                "targets".to_owned(),
                serde_json::to_value(validated_targets)
                    .map_err(|err| UsageQueueError::invalid_json(err.to_string()))?,
            );
            insert_opt_machine(&mut obj, p.machine)?;
            build_frame_output("stop_agents", &Value::Object(obj))
        }
        "get_turn_item" => {
            let p: GetTurnItemParams = parse_closed_params(params_json)?;
            let mut obj = Map::new();
            obj.insert("type".to_owned(), json!("get_turn_item"));
            obj.insert(
                "reqId".to_owned(),
                json!(validate_frame_id(&p.req_id, "reqId")?),
            );
            obj.insert(
                "clientRequestId".to_owned(),
                json!(validate_frame_id(&p.client_request_id, "clientRequestId")?),
            );
            obj.insert(
                "threadId".to_owned(),
                json!(validate_frame_id(&p.thread_id, "threadId")?),
            );
            obj.insert(
                "itemId".to_owned(),
                json!(validate_frame_id(&p.item_id, "itemId")?),
            );
            if let Some(run_id) = validate_optional_frame_id(p.run_id, "runId")? {
                obj.insert("runId".to_owned(), json!(run_id));
            }
            insert_opt_machine(&mut obj, p.machine)?;
            build_frame_output("get_turn_item", &Value::Object(obj))
        }
        "set_machine_interest" => {
            let p: SetMachineInterestParams = parse_closed_params(params_json)?;
            let machine = p.machine.validated("machine")?;
            let obj = json!({
                "type": "set_machine_interest",
                "reqId": validate_frame_id(&p.req_id, "reqId")?,
                "clientRequestId": validate_frame_id(&p.client_request_id, "clientRequestId")?,
                "machine": machine,
                "level": p.level,
            });
            build_frame_output("set_machine_interest", &obj)
        }
        other => Err(UsageQueueError::UnsupportedFrameType {
            frame_type: other.to_owned(),
        }),
    }
}
