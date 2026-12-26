//! Validation of remote UI control frames.

use super::*;

pub(super) fn hub_version<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u8, D::Error> {
    match u8::deserialize(d)? {
        1 => Ok(1),
        _ => Err(serde::de::Error::custom("unsupported Hub version")),
    }
}

pub(super) fn hub_scope<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let scope = String::deserialize(d)?;
    if scope.len() == 64
        && scope
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        Ok(scope)
    } else {
        Err(serde::de::Error::custom("invalid Hub scope"))
    }
}

pub(super) fn hub_request<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Value, D::Error> {
    let request = Value::deserialize(d)?;
    if valid_hub_request(&request) {
        Ok(request)
    } else {
        Err(serde::de::Error::custom("invalid Hub request"))
    }
}

// The UI operation is closed independently of ClientFrame, whose other variants are not
// authorized on the peer surface. The target is always local at the receiving host.
pub(super) fn deserialize_ui_thread_control<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<goat2_contracts::ClientFrame, D::Error> {
    use serde::de::Error;
    let value = Value::deserialize(d)?;
    let object = value
        .as_object()
        .ok_or_else(|| D::Error::custom("expected UI command"))?;
    let allowed: &[&str] = match object.get("type").and_then(Value::as_str) {
        Some("artifact_list") => &[
            "type",
            "reqId",
            "clientRequestId",
            "projectId",
            "threadId",
            "kind",
            "limit",
            "cursor",
        ],
        Some("artifact_query") => &[
            "type",
            "reqId",
            "clientRequestId",
            "view",
            "query",
            "in",
            "kind",
            "purpose",
            "projectId",
            "threadId",
            "sourceKind",
            "sort",
            "limit",
            "cursor",
        ],
        Some("artifact_facets") => &[
            "type",
            "reqId",
            "clientRequestId",
            "view",
            "query",
            "in",
            "kind",
            "purpose",
            "projectId",
            "threadId",
            "sourceKind",
        ],
        Some("artifact_previews") => &["type", "reqId", "clientRequestId", "versionIds"],
        Some("artifact_set_archived") => {
            &["type", "reqId", "clientRequestId", "artifactId", "archived"]
        }
        Some("artifact_set_purpose") => {
            &["type", "reqId", "clientRequestId", "artifactId", "purpose"]
        }
        Some("artifact_mark_opened") => &["type", "reqId", "clientRequestId", "artifactId"],
        Some("artifact_get") => &["type", "reqId", "clientRequestId", "artifactId"],
        Some("artifact_read_text") => {
            &["type", "reqId", "clientRequestId", "artifactId", "version"]
        }
        Some("artifact_create") => &[
            "type",
            "reqId",
            "clientRequestId",
            "title",
            "kind",
            "text",
            "projectId",
            "threadId",
        ],
        Some("artifact_promote") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "path",
            "title",
            "kind",
        ],
        Some("artifact_restore") => &[
            "type",
            "reqId",
            "clientRequestId",
            "artifactId",
            "version",
            "expectedVersion",
        ],
        Some("artifact_delete") => &[
            "type",
            "reqId",
            "clientRequestId",
            "artifactId",
            "expectedVersion",
        ],
        Some("artifact_rename") => &["type", "reqId", "clientRequestId", "artifactId", "title"],
        Some("artifact_update") => &[
            "type",
            "reqId",
            "clientRequestId",
            "artifactId",
            "expectedVersion",
            "text",
        ],
        Some("artifact_set_starred") => {
            &["type", "reqId", "clientRequestId", "artifactId", "starred"]
        }
        Some("artifact_save_to_workspace") => &[
            "type",
            "reqId",
            "clientRequestId",
            "artifactId",
            "version",
            "threadId",
            "path",
            "overwrite",
        ],
        Some("artifact_set_pinned") => &[
            "type",
            "reqId",
            "clientRequestId",
            "artifactId",
            "version",
            "pinned",
        ],
        Some("send_input") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "text",
            "mode",
            "attachments",
            "workspaceStrategy",
            "contextRecords",
            "modelOverride",
            "quotedMessage",
            "expectedPoolOwner",
        ],
        Some("stop_thread") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "expectedRunId",
        ],
        Some("merge_back") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "targetThreadId",
            "runId",
        ],
        Some("memory_turn_receipt") => &["type", "reqId", "clientRequestId", "threadId", "turnId"],
        Some("get_thread_workspace_status") => &["type", "reqId", "clientRequestId", "threadId"],
        Some("restore_thread_workspace") => {
            &["type", "reqId", "clientRequestId", "threadId", "mode"]
        }
        Some("change_thread_workspace") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "workspaceStrategy",
            "expectedWorktreePath",
            "expectedBranch",
        ],
        Some("handoff_worktree") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "branch",
            "baseRef",
            "startFromOrigin",
            "runSetupScript",
            "continuationPrompt",
        ],
        Some("delete_finished_threads") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "cursor",
            "threads",
            "includeUnsaved",
        ],
        Some("offload_thread") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "sourceNodeId",
            "targetNodeId",
            "abandon",
        ],
        Some("remove_worktree") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "force",
            "deleteBranch",
            "deleteUnsavedBranch",
        ],
        Some("mark_read") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "seq",
            "attended",
        ],
        Some("mark_read_many") => &["type", "reqId", "clientRequestId", "entries", "attended"],
        // ui_thread_control.worktree_scripts/1: the refusal's run and the digest the person saw;
        // the owner's actor checks both against its own refusal and the file on disk.
        Some("approve_worktree_script") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "expectedRunId",
            "expectedDigest",
        ],
        Some("delete_thread") => &["type", "reqId", "clientRequestId", "threadId"],
        Some("archive_thread") => &["type", "reqId", "clientRequestId", "threadId", "archived"],
        Some("resolve_request") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "requestId",
            "outcome",
            "text",
            "answers",
            "optionId",
        ],
        // ui_thread_control.commands/1 (crate::thread_commands): the sending host cleared `machine`.
        Some("change_thread") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "followUpMode",
            "interactionMode",
            "modelSelection",
            "runtimeMode",
        ],
        Some("edit_queued") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "inputId",
            "text",
            "expectedQueueRevision",
        ],
        Some("cancel_queued") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "inputId",
            "expectedQueueRevision",
        ],
        Some("reorder_queued") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "inputIds",
            "expectedQueueRevision",
        ],
        Some("promote_to_steer") => &["type", "reqId", "clientRequestId", "threadId", "inputId"],
        Some("resume_queue") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "expectedQueueRevision",
        ],
        Some("hold_queue") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "held",
            "expectedQueueRevision",
        ],
        Some("list_queued") => &["type", "reqId", "clientRequestId", "threadId"],
        Some("retry_thread") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "expectedRunId",
            "skipSetup",
        ],
        Some("clear_session") => &["type", "reqId", "clientRequestId", "threadId", "reason"],
        Some("stop_agents") => &["type", "reqId", "clientRequestId", "threadId", "targets"],
        Some("rename_thread") => &["type", "reqId", "clientRequestId", "threadId", "title"],
        Some("regenerate_thread_title") => &["type", "reqId", "clientRequestId", "threadId"],
        Some("settle_thread") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "expectedLatestRunId",
        ],
        Some("unsettle_thread") => &["type", "reqId", "clientRequestId", "threadId"],
        Some("set_auto_settle") => &["type", "reqId", "clientRequestId", "threadId", "enabled"],
        Some("snooze_thread") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "snoozedUntil",
        ],
        Some("unsnooze_thread") => &["type", "reqId", "clientRequestId", "threadId"],
        Some("set_thread_parent") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "parentThreadId",
            "detach",
        ],
        Some("set_thread_project") => {
            &["type", "reqId", "clientRequestId", "threadId", "projectId"]
        }
        Some("pin_thread") => &["type", "reqId", "clientRequestId", "threadId", "orderKey"],
        Some("unpin_thread") => &["type", "reqId", "clientRequestId", "threadId"],
        Some("get_turn_item") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "itemId",
            "runId",
        ],
        Some("revert_checkpoint") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "restoreFiles",
            "turn",
            "undo",
        ],
        Some("handoff_take_over") => &["type", "reqId", "clientRequestId", "threadId", "requestId"],
        Some("stop_computer_use") => &["type", "reqId", "clientRequestId", "reason"],
        Some("resume_computer_use") => &["type", "reqId", "clientRequestId"],
        // ui_thread_control.secret_answers/1: the value stays out of every error text below.
        Some("answer_secret_request") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "requestId",
            "answer",
        ],
        // ui_thread_control.secret_envelopes/1.
        Some("open_secret_intake") => {
            &["type", "reqId", "clientRequestId", "threadId", "requestId"]
        }
        Some("answer_secret_envelope") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "requestId",
            "envelope",
        ],
        // remote_vault/1: never `machine` (no second hop).
        Some("remote_vault") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "requestId",
            "action",
        ],
        // ui_thread_control.side_chat_fork/1: a person's side chat of, or fork of, one of this
        // host's threads. No `parent` (an agent's child fork), no `capabilities` (bot session
        // ceiling), and no launch fields: a start must be a user side chat (checked below), which
        // inherits its parent's model, mode and folder.
        Some("start_thread") => &[
            "type",
            "reqId",
            "clientRequestId",
            "kind",
            "title",
            "sideChatOf",
        ],
        // ui_thread_control.more_commands/1.
        // ui_thread_control.bot_exchanges/1: never `machine` (no second hop).
        Some("bot_exchange_list") => &["type", "reqId", "clientRequestId", "threadId"],
        Some("bot_exchange_read") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "exchangeId",
            "after",
        ],
        Some("bot_exchange_action") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "exchangeId",
            "action",
            "revision",
            "legId",
        ],
        Some("reorder_pinned_thread") => {
            &["type", "reqId", "clientRequestId", "threadId", "orderKey"]
        }
        Some("stop_held_turn") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "nativeTurnId",
        ],
        Some("goal_control") => &["type", "reqId", "clientRequestId", "threadId", "action"],
        Some("persistence_control") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "action",
            "expectedRunId",
        ],
        // ui_thread_control.branch/1: the owner's actor checks the turn, the plan hash and its worktree.
        Some("rewind_branch") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "targetRunId",
            "newText",
            "attachments",
            "contextRecords",
            "restoreCheckpointTurn",
            "expectedPlanHash",
            "editedInputId",
        ],
        Some("switch_branch") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "targetRunId",
        ],
        // ui_thread_control.mcp_apps/1: never `machine` (no second hop).
        Some("mcp_app_request") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "itemId",
            "request",
        ],
        Some("fork_thread") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "runId",
            "title",
            "worktree",
        ],
        Some("create_side_chat") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "title",
            "prompt",
            "modelSelection",
            "contextRecords",
        ],
        Some("pre_compact_fork") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "force",
            "title",
        ],
        _ => return Err(D::Error::custom("unsupported UI command")),
    };
    if object.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err(D::Error::custom("unknown UI command field"));
    }
    if object.get("type").and_then(Value::as_str) == Some("remove_worktree")
        && !object.get("threadId").is_some_and(Value::is_string)
    {
        return Err(D::Error::custom("remove_worktree requires threadId"));
    }
    if object.get("type").and_then(Value::as_str) == Some("start_thread")
        && (object.get("kind").and_then(Value::as_str) != Some("user")
            || !object.get("sideChatOf").is_some_and(Value::is_string))
    {
        return Err(D::Error::custom("only a side chat start is a UI command"));
    }
    if object.get("type").and_then(Value::as_str) == Some("answer_secret_request") {
        // A serde type error quotes the offending value, which may be the secret itself.
        return serde_json::from_value(value)
            .map_err(|_| D::Error::custom("invalid answer_secret_request"));
    }
    if object.get("type").and_then(Value::as_str) == Some("mcp_app_request") {
        // Never quote the app's tool arguments or model context in an error.
        return serde_json::from_value(value)
            .map_err(|_| D::Error::custom("invalid mcp_app_request"));
    }
    serde_json::from_value(value).map_err(D::Error::custom)
}
