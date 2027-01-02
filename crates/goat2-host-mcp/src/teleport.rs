//! Production MCP router split-brain guard for workspace teleport.
//!
//! Invoked directly from `mcp::handlers::run_handler` before local thread-resuming,
//! message-sending, queue-resuming, workspace-mutating, or unarchiving MCP calls.

use std::path::Path;

use goat2_host_worktree::carry::teleport::{TeleportError, TeleportLedger, TeleportRefusal};
use serde_json::Value;

use crate::api::{Caller, ErrorCode, McpHost, SurfaceResult};

fn map_teleport_error(err: TeleportError) -> SurfaceResult {
    let (code, retryable) = match err.refusal {
        TeleportRefusal::Unconfirmed
        | TeleportRefusal::QueuedMessagesPending
        | TeleportRefusal::SplitBrainGuardActive => (ErrorCode::FailedPrecondition, false),
        TeleportRefusal::InvalidContinueWith | TeleportRefusal::InvalidRequest => {
            (ErrorCode::InvalidRequest, false)
        }
        TeleportRefusal::PersistenceFailed => (ErrorCode::Internal, false),
    };
    SurfaceResult::err(code, err.refusal.code(), err.detail, retryable)
}

/// Production MCP router guard invoked from `mcp::handlers::run_handler` BEFORE executing
/// thread-resuming, message-sending, queue-resuming, workspace-mutating, or unarchiving writes.
///
/// Never skips when `args.host` is present: a caller naming this local machine in `host` cannot
/// bypass the split-brain guard, while destination threads on remote peers have distinct thread
/// IDs and are never present in this machine's source [`TeleportLedger`].
pub fn guard_mcp_write_for_split_brain(
    host: &dyn McpHost,
    caller: &Caller,
    path: &str,
    args: &Value,
) -> Option<SurfaceResult> {
    guard_mcp_write_in_dir(host.data_dir().as_deref(), caller, path, args)
}

pub(crate) fn guard_mcp_write_in_dir(
    data_dir: Option<&Path>,
    caller: &Caller,
    path: &str,
    args: &Value,
) -> Option<SurfaceResult> {
    let guards_path = match path {
        "thread.send"
        | "thread.send_attachments"
        | "thread.resend"
        | "thread.set_model"
        | "thread.fork"
        | "thread.merge_back"
        | "queued_run.start"
        | "queue.resume"
        | "queue.promote_to_steer"
        | "worktree.handoff"
        | "worktree.restore" => true,
        // Only block reopening or structural/project-moving organize actions; allow archiving
        // and harmless inbox triage (settle, snooze, pin, mark_unread).
        "thread.organize" => matches!(
            args.get("action").and_then(Value::as_str),
            Some("unarchive" | "reparent" | "unparent" | "detach" | "set_project")
        ),
        _ => false,
    };
    if !guards_path {
        return None;
    }
    let data_dir = data_dir?;
    let ledger = TeleportLedger::open(data_dir);
    let mut targets: Vec<&str> = Vec::with_capacity(2);
    if path == "thread.merge_back" {
        for key in ["sourceThreadId", "targetThreadId", "threadId"] {
            if let Some(id) = args
                .get(key)
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
            {
                targets.push(id);
            }
        }
    } else if let Some(id) = args
        .get("threadId")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        targets.push(id);
    }
    if targets.is_empty() {
        targets.push(caller.thread_id.as_str());
    }
    for target_thread in targets {
        if let Err(err) = ledger.guard_source_execution(target_thread) {
            return Some(map_teleport_error(err));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use goat2_contracts::{RunId, ThreadId, ThreadKind};
    use goat2_host_worktree::carry::teleport::{
        ReconciliationResolution, TeleportLedger, TeleportRecord,
    };
    use serde_json::json;

    use super::*;

    #[test]
    fn split_brain_guard_blocks_all_local_writes_even_when_host_names_local_machine() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let ledger = TeleportLedger::open(tmp.path());
        let caller = Caller {
            thread_id: ThreadId::new("thr-src-1"),
            run_id: RunId::new("run-1"),
            process_generation: 1,
            kind: ThreadKind::User,
        };
        let rec: TeleportRecord = serde_json::from_value(json!({
            "teleportId": "tp-1", "threadId": "thr-src-1",
            "sourceNodeId": "host-a", "targetNodeId": "host-b",
            "dispatchRequestId": "disp-1", "phase": "unknown_outcome_reconciliation_required",
            "sourceArchived": true, "autoResumeProhibited": true, "updatedAtMs": 1
        }))
        .expect("record");
        ledger.save(&rec).expect("save");

        let check = |p: &str, a: Value| guard_mcp_write_in_dir(Some(tmp.path()), &caller, p, &a);
        for (p, a) in [
            ("thread.send", json!({"threadId": "thr-src-1"})),
            (
                "thread.send",
                json!({"threadId": "thr-src-1", "host": "host-a"}),
            ),
            (
                "thread.send_attachments",
                json!({"threadId": "thr-src-1", "host": "local"}),
            ),
            ("thread.resend", json!({"threadId": "thr-src-1"})),
            (
                "thread.merge_back",
                json!({"sourceThreadId": "thr-src-1", "targetThreadId": "thr-ok"}),
            ),
            (
                "thread.merge_back",
                json!({"sourceThreadId": "thr-ok", "targetThreadId": "thr-src-1"}),
            ),
            ("queued_run.start", json!({"threadId": "thr-src-1"})),
            ("queue.resume", json!({"threadId": "thr-src-1"})),
            ("worktree.handoff", json!({"threadId": "thr-src-1"})),
            (
                "thread.organize",
                json!({"threadId": "thr-src-1", "action": "unarchive", "host": "host-a"}),
            ),
            (
                "thread.organize",
                json!({"threadId": "thr-src-1", "action": "set_project"}),
            ),
        ] {
            let blocked = check(p, a).expect("blocked");
            assert!(
                matches!(blocked, SurfaceResult::Error { ref error } if error.reason == "split_brain_guard_active"),
                "{p}"
            );
        }
        for (p, a) in [
            ("thread.read", json!({"threadId": "thr-src-1"})),
            (
                "thread.organize",
                json!({"threadId": "thr-src-1", "action": "archive"}),
            ),
            (
                "thread.organize",
                json!({"threadId": "thr-src-1", "action": "settle"}),
            ),
            (
                "thread.organize",
                json!({"threadId": "thr-src-1", "action": "snooze"}),
            ),
            (
                "thread.send",
                json!({"threadId": "thr-dst-99", "host": "host-b"}),
            ),
        ] {
            assert!(check(p, a).is_none(), "{p}");
        }

        let res = ReconciliationResolution::VerifiedAbsentAtDestination {
            operator_note: "verified absent".to_owned(),
        };
        ledger.reconcile("thr-src-1", res, 2).expect("reconcile");
        assert!(check("thread.send", json!({"threadId": "thr-src-1"})).is_none());
    }
}
