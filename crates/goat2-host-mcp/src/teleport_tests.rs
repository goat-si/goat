use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use goat2_contracts::{ProjectId, RunId, RuntimeMode, ThreadId, ThreadKind, ThreadOrganizeInput};
use goat2_host_worktree::carry::teleport::{
    ReconciliationResolution, TeleportLedger, TeleportPhase,
};
use serde_json::{Value, json};

use super::*;
use crate::api::{
    Caller, ErrorCode, SurfaceResult, ThreadLaunchArgs, ThreadReadArgs, ThreadStatusArgs,
    ThreadStopArgs,
};

#[derive(Default)]
struct RecordedHostCalls {
    stopped: Vec<String>,
    organized: Vec<ThreadOrganizeInput>,
    launched: Vec<(Option<String>, Option<String>)>,
}

struct FakeTeleportHost {
    data_dir: PathBuf,
    status_seq: Mutex<Vec<Value>>,
    queue_reply: Mutex<Value>,
    launch_reply: Mutex<SurfaceResult>,
    calls: Arc<Mutex<RecordedHostCalls>>,
}

impl FakeTeleportHost {
    fn new(
        data_dir: PathBuf,
        status_seq: Vec<Value>,
        queue_reply: Value,
        launch_reply: SurfaceResult,
    ) -> Self {
        Self {
            data_dir,
            status_seq: Mutex::new(status_seq),
            queue_reply: Mutex::new(queue_reply),
            launch_reply: Mutex::new(launch_reply),
            calls: Arc::new(Mutex::new(RecordedHostCalls::default())),
        }
    }
}

#[async_trait]
impl TeleportHostOps for FakeTeleportHost {
    fn teleport_data_dir(&self) -> Option<PathBuf> {
        Some(self.data_dir.clone())
    }
    async fn teleport_thread_status(&self, _: &Caller, _: ThreadStatusArgs) -> SurfaceResult {
        let mut seq = self.status_seq.lock().expect("lock");
        let val = if seq.len() > 1 {
            seq.remove(0)
        } else {
            seq.first().cloned().unwrap_or_else(|| json!({}))
        };
        SurfaceResult::ok(val)
    }
    async fn teleport_thread_stop(&self, _: &Caller, a: ThreadStopArgs) -> SurfaceResult {
        self.calls
            .lock()
            .expect("lock")
            .stopped
            .push(a.thread_id.as_str().to_owned());
        SurfaceResult::ok(json!({ "stopped": true }))
    }
    async fn teleport_thread_read(&self, _: &Caller, _: ThreadReadArgs) -> SurfaceResult {
        SurfaceResult::ok(json!({ "summary": "Prior turn summary on source host." }))
    }
    async fn teleport_thread_organize(&self, _: &Caller, a: ThreadOrganizeInput) -> SurfaceResult {
        self.calls.lock().expect("lock").organized.push(a);
        SurfaceResult::ok(json!({ "sequence": 7 }))
    }
    async fn teleport_thread_launch(&self, _: &Caller, a: ThreadLaunchArgs) -> SurfaceResult {
        self.calls
            .lock()
            .expect("lock")
            .launched
            .push((a.host, a.message));
        self.launch_reply.lock().expect("lock").clone()
    }
    async fn teleport_queue_list(&self, _: &Caller, _: &str) -> Option<SurfaceResult> {
        Some(SurfaceResult::ok(
            self.queue_reply.lock().expect("lock").clone(),
        ))
    }
}

fn caller() -> Caller {
    Caller {
        thread_id: ThreadId::new("thr-agent-1"),
        run_id: RunId::new("run-1"),
        process_generation: 1,
        kind: ThreadKind::User,
    }
}

fn tp_args(confirm: bool, req_id: &str, note: &str) -> WorkspaceTeleportArgs {
    WorkspaceTeleportArgs {
        thread_id: None,
        target_host: "host-b".to_owned(),
        confirm,
        continue_with: Some(note.to_owned()),
        grace_shutdown_secs: Some(30),
        client_request_id: req_id.to_owned(),
    }
}

#[tokio::test]
async fn agent_teleport_refuses_unconfirmed_and_queued_and_delivers_continue_with() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let ok_launch = SurfaceResult::ok(json!({ "threadId": "thr-dst-77" }));

    let h1 = FakeTeleportHost::new(
        tmp.path().to_path_buf(),
        vec![json!({})],
        json!({ "queuedInputs": [] }),
        ok_launch.clone(),
    );
    let unconfirmed = execute_agent_teleport_on_host(
        &h1,
        &caller(),
        &RuntimeMode::FullAccess,
        "host-a",
        "Task",
        tp_args(false, "tp-1", "continue work"),
        1_700_000_000_000,
    )
    .await;
    assert!(matches!(
        unconfirmed,
        SurfaceResult::Error { ref error } if error.reason == "teleport_unconfirmed"
    ));

    let h2 = FakeTeleportHost::new(
        tmp.path().to_path_buf(),
        vec![json!({})],
        json!({ "held": false, "queuedInputs": [{ "inputId": "in-1" }] }),
        ok_launch.clone(),
    );
    let queued = execute_agent_teleport_on_host(
        &h2,
        &caller(),
        &RuntimeMode::FullAccess,
        "host-a",
        "Task",
        tp_args(true, "tp-2", "continue work"),
        1_700_000_000_001,
    )
    .await;
    assert!(matches!(
        queued,
        SurfaceResult::Error { ref error } if error.reason == "queued_messages_pending"
    ));

    let h3 = FakeTeleportHost::new(
        tmp.path().to_path_buf(),
        vec![
            json!({ "activeRunId": "run-live", "runningSubagents": 1 }),
            json!({ "activeRunId": "run-live", "runningSubagents": 1 }),
            json!({}),
            json!({}),
            json!({}),
        ],
        json!({ "held": false, "queuedInputs": [] }),
        ok_launch,
    );
    let SurfaceResult::Ok { value, .. } = execute_agent_teleport_on_host(
        &h3,
        &caller(),
        &RuntimeMode::FullAccess,
        "host-a",
        "Task",
        tp_args(true, "tp-3", "Run smoke suite on host-b"),
        1_700_000_000_002,
    )
    .await
    else {
        panic!("expected teleport to complete");
    };
    assert_eq!(value["status"], "completed");
    assert_eq!(value["destinationThreadId"], "thr-dst-77");
    let calls = h3.calls.lock().expect("calls");
    assert_eq!(calls.stopped, vec!["thr-agent-1"]);
    assert_eq!(calls.launched.len(), 1);
    assert_eq!(calls.launched[0].0.as_deref(), Some("host-b"));
    assert!(
        calls.launched[0]
            .1
            .as_deref()
            .unwrap_or_default()
            .contains("Run smoke suite on host-b")
    );
}

#[tokio::test]
async fn unknown_outcome_blocks_production_mcp_writes_until_reconciled() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let host = FakeTeleportHost::new(
        tmp.path().to_path_buf(),
        vec![json!({})],
        json!({ "held": false, "queuedInputs": [] }),
        SurfaceResult::err(
            ErrorCode::Timeout,
            "timeout",
            "peer link dropped after send",
            true,
        ),
    );

    let SurfaceResult::Ok { value, .. } = execute_agent_teleport_on_host(
        &host,
        &caller(),
        &RuntimeMode::FullAccess,
        "host-a",
        "Task",
        tp_args(true, "tp-unknown", "Verify remote"),
        1_700_000_000_010,
    )
    .await
    else {
        panic!("expected reconciliation_required");
    };
    assert_eq!(value["status"], "reconciliation_required");
    assert_eq!(value["autoResumeProhibited"], true);

    // Production MCP router guard blocks send, queue resume, queued_run.start, and unarchive.
    for (path, args) in [
        (
            "thread.send",
            json!({ "threadId": "thr-agent-1", "text": "resume" }),
        ),
        ("queued_run.start", json!({ "threadId": "thr-agent-1" })),
        ("queue.resume", json!({ "threadId": "thr-agent-1" })),
        (
            "thread.organize",
            json!({ "threadId": "thr-agent-1", "action": "unarchive" }),
        ),
    ] {
        let blocked = guard_mcp_write_in_dir(Some(tmp.path()), &caller(), path, &args)
            .expect("split-brain guard must block local write");
        assert!(
            matches!(blocked, SurfaceResult::Error { ref error } if error.reason == "split_brain_guard_active"),
            "{path}"
        );
    }

    // Cross-project move is also blocked while split-brain guard is active.
    let blocked_move = move_thread_across_projects(
        &host,
        &caller(),
        ThreadMoveProjectArgs {
            thread_id: ThreadId::new("thr-agent-1"),
            target_project_id: Some(ProjectId::new("proj-b")),
            client_request_id: "mv-blocked".to_owned(),
        },
    )
    .await;
    assert!(matches!(
        blocked_move,
        SurfaceResult::Error { ref error } if error.reason == "split_brain_guard_active"
    ));

    // Explicit reconciliation clears the guard and allows set_project via Host::set_thread_project.
    let ledger = TeleportLedger::open(tmp.path());
    let rec = reconcile_workspace_teleport(
        &ledger,
        &caller().thread_id,
        ReconciliationResolution::VerifiedAbsentAtDestination {
            operator_note: "Verified absent on host-b after closing host offload.".to_owned(),
        },
        1_700_000_000_020,
    );
    assert!(matches!(rec, SurfaceResult::Ok { .. }));
    assert_eq!(
        ledger
            .load("thr-agent-1")
            .expect("load")
            .expect("rec")
            .phase,
        TeleportPhase::AbortedBeforeDispatch
    );
    assert!(
        guard_mcp_write_in_dir(
            Some(tmp.path()),
            &caller(),
            "thread.send",
            &json!({ "threadId": "thr-agent-1" }),
        )
        .is_none()
    );

    let moved = move_thread_across_projects(
        &host,
        &caller(),
        ThreadMoveProjectArgs {
            thread_id: ThreadId::new("thr-agent-1"),
            target_project_id: Some(ProjectId::new("proj-b")),
            client_request_id: "mv-ok".to_owned(),
        },
    )
    .await;
    assert!(matches!(moved, SurfaceResult::Ok { .. }));
    assert!(host.calls.lock().expect("lock").organized.iter().any(|op| {
        matches!(
            op,
            ThreadOrganizeInput::SetProject { project_id: Some(p), .. } if p.as_str() == "proj-b"
        )
    }));
}
