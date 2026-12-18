//! `pending_request.list` / `pending_request.read` / `pending_request.respond` through the MCP
//! router on a live host (GOAT 1 `entries/pending_request.ts` @916b5ccc1b2). The paths answer
//! with the host's decision rules: a parent agent lists, reads and answers its worker's question;
//! the asking worker cannot answer itself and cannot see its parent's thread; an approval needs
//! the person, both when the parent answers it and when it sends `decision`.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_mcp_dispatch::HostMcp as _;
use goat2_host_testkit as _;

use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{RuntimeMode, ThreadId, ThreadStartMcpInput};
use goat2_host::api::{Caller, ErrorCode, McpGrant, McpHost, SurfaceResult};
use goat2_host::core::Host;
use goat2_host::engine::fake::{FakeCall, FakeEngine};
use goat2_host::grants::Grant;
use goat2_host::mcp::Service;
use goat2_host::mcp::circuit_breaker::{CircuitBreakerConfig, McpCircuitBreaker};
use goat2_host_mcp_dispatch::mcp::extra_dispatch::test_support::*;
use serde_json::{Value, json};

/// The MCP grant and caller of the latest engine session of `id`.
async fn session(host: &Host, codex: &FakeEngine, id: &ThreadId) -> (McpGrant, Caller) {
    let start = Instant::now();
    let token = loop {
        let token = codex.calls().into_iter().rev().find_map(|c| match c {
            FakeCall::Start {
                thread_id,
                mcp_token,
                ..
            } if thread_id == *id => Some(mcp_token),
            _ => None,
        });
        if let Some(token) = token {
            break token;
        }
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "engine never started"
        );
        // discipline-allow: test-fixed-sleep bounded poll (30 s) for the fake engine's start record, no deadline armed
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    let grant = host.mcp().grant(&token).expect("token valid");
    let start = Instant::now();
    loop {
        match host.mcp().caller(&grant).await {
            Ok(caller) => return (grant, caller),
            Err(_) if start.elapsed() < Duration::from_secs(30) => {
                // discipline-allow: test-fixed-sleep bounded poll (30 s) until the session's caller is active
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            Err(e) => panic!("caller never became active: {e:?}"),
        }
    }
}

struct Rig {
    host: Host,
    _data: tempfile::TempDir,
    _workspace: tempfile::TempDir,
    service: Service,
    breaker: McpCircuitBreaker,
    parent: ThreadId,
    parent_grant: McpGrant,
    worker: ThreadId,
    worker_grant: McpGrant,
    worker_caller: Caller,
}

async fn rig() -> Rig {
    let (host, codex, data) = make_host().await;
    let workspace = tempfile::tempdir().unwrap();
    let cwd = workspace.path().display().to_string();
    let (parent, parent_caller) = start_thread_with_options(
        &host,
        &codex,
        "parent",
        &cwd,
        RuntimeMode::FullAccess,
        None,
        None,
    )
    .await;
    let (parent_grant, _) = session(&host, &codex, &parent).await;
    let start: ThreadStartMcpInput = serde_json::from_value(json!({
        "clientRequestId": "worker-1",
        "title": "worker",
        "task": "pick a database",
        // Auto: a full-access worker's terminal grants run without a person's approval card.
        "runtimeMode": "auto",
        "cwd": cwd,
    }))
    .unwrap();
    let worker = match host.mcp().thread_start(&parent_caller, start).await {
        SurfaceResult::Ok { value, .. } => {
            ThreadId::new(value["started"]["childThreadId"].as_str().unwrap())
        }
        other => panic!("thread_start failed: {other:?}"),
    };
    let (worker_grant, worker_caller) = session(&host, &codex, &worker).await;
    let service = Service::for_test(Arc::new(goat2_host_mcp_dispatch::McpSurface(host.clone())));
    let breaker = McpCircuitBreaker::new(CircuitBreakerConfig::default()).unwrap();
    Rig {
        host,
        _data: data,
        _workspace: workspace,
        service,
        breaker,
        parent,
        parent_grant,
        worker,
        worker_grant,
        worker_caller,
    }
}

impl Rig {
    async fn call(&self, grant: &McpGrant, path: &str, args: Value) -> SurfaceResult {
        self.service
            .call(&self.breaker, grant.clone(), path, args)
            .await
    }

    async fn ok(&self, grant: &McpGrant, path: &str, args: Value) -> Value {
        match self.call(grant, path, args.clone()).await {
            SurfaceResult::Ok { value, .. } => value,
            other => panic!("{path} {args}: {other:?}"),
        }
    }

    async fn refused(&self, grant: &McpGrant, path: &str, args: Value) -> (ErrorCode, String) {
        match self.call(grant, path, args.clone()).await {
            SurfaceResult::Error { error } => (error.code, error.reason),
            other => panic!("{path} {args} should be refused: {other:?}"),
        }
    }

    /// The worker asks one question with two choices; answers its request id.
    async fn worker_asks(&self) -> String {
        let args: goat2_host::api::RequestAskArgs = serde_json::from_value(json!({
            "kind": "question",
            "summary": "Pick a database",
            "questions": [{
                "id": "database",
                "header": "Database",
                "question": "Which database?",
                "options": [
                    {"label": "Postgres", "description": "a server"},
                    {"label": "SQLite", "description": "a file"},
                ],
            }],
        }))
        .unwrap();
        let asked = self.host.mcp().request_ask(&self.worker_caller, args).await;
        assert!(
            matches!(asked, SurfaceResult::NeedsHuman { .. }),
            "{asked:?}"
        );
        let listed = self
            .ok(
                &self.parent_grant,
                "pending_request.list",
                json!({"threadId": self.worker.as_str()}),
            )
            .await;
        let ids = listed["requestIds"].as_array().unwrap();
        assert_eq!(ids.len(), 1, "{listed}");
        ids[0].as_str().unwrap().to_owned()
    }
}

#[tokio::test]
async fn a_parent_lists_reads_and_answers_its_workers_question() {
    let r = rig().await;
    let request = r.worker_asks().await;

    let launched = r
        .ok(
            &r.parent_grant,
            "pending_request.list",
            json!({"scope": "launched"}),
        )
        .await;
    assert_eq!(launched["truncated"], false, "{launched}");
    let questions = launched["questions"].as_array().unwrap();
    assert_eq!(questions.len(), 1, "{launched}");
    assert_eq!(questions[0]["threadId"], r.worker.as_str());
    assert_eq!(questions[0]["requestId"], request.as_str());
    assert_eq!(questions[0]["humanRequired"], false);
    assert_eq!(questions[0]["questions"][0]["id"], "database");

    let read = r
        .ok(
            &r.parent_grant,
            "pending_request.read",
            json!({"threadId": r.worker.as_str(), "requestId": request}),
        )
        .await;
    assert_eq!(read["requestId"], request.as_str(), "{read}");
    assert_eq!(read["threadId"], r.worker.as_str());
    assert_eq!(read["status"], "open");
    assert_eq!(read["humanRequired"], false);
    assert_eq!(read["questions"][0]["question"], "Which database?");
    assert!(read.get("approval").is_none(), "{read}");

    // An empty or blank reason is refused before anything is answered (v1: 1-2000 characters
    // with some non-whitespace text).
    for reason in ["", "   "] {
        let (code, why) = r
            .refused(
                &r.parent_grant,
                "pending_request.respond",
                json!({
                    "threadId": r.worker.as_str(),
                    "requestId": request,
                    "answers": {"database": "SQLite"},
                    "reason": reason,
                }),
            )
            .await;
        assert_eq!(
            (code, why.as_str()),
            (ErrorCode::InvalidRequest, "invalid_params")
        );
    }

    let answered = r
        .ok(
            &r.parent_grant,
            "pending_request.respond",
            json!({
                "threadId": r.worker.as_str(),
                "requestId": request,
                "answers": {"database": "SQLite"},
                "reason": "The task says no new servers.",
            }),
        )
        .await;
    assert_eq!(
        answered,
        json!({"threadId": r.worker.as_str(), "requestId": request, "status": "answered"})
    );

    // It is no longer open: listed nowhere, read back as answered, and a second answer is refused.
    let listed = r
        .ok(
            &r.parent_grant,
            "pending_request.list",
            json!({"threadId": r.worker.as_str()}),
        )
        .await;
    assert_eq!(listed["requestIds"], json!([]), "{listed}");
    let read = r
        .ok(
            &r.parent_grant,
            "pending_request.read",
            json!({"threadId": r.worker.as_str(), "requestId": request}),
        )
        .await;
    assert_eq!(read["status"], "answered", "{read}");
    assert!(read["resolvedAt"].is_string(), "{read}");
    let (code, _) = r
        .refused(
            &r.parent_grant,
            "pending_request.respond",
            json!({
                "threadId": r.worker.as_str(),
                "requestId": request,
                "answers": {"database": "Postgres"},
                "reason": "Changed my mind.",
            }),
        )
        .await;
    assert_eq!(code, ErrorCode::NotFound);
}

#[tokio::test]
async fn the_asking_worker_cannot_answer_itself_or_see_its_parent() {
    let r = rig().await;
    let request = r.worker_asks().await;

    // The worker sees its own question (omitting threadId means this thread) ...
    let own = r
        .ok(&r.worker_grant, "pending_request.list", json!({}))
        .await;
    assert_eq!(own["requestIds"], json!([request]), "{own}");
    // ... but cannot answer it.
    let (code, why) = r
        .refused(
            &r.worker_grant,
            "pending_request.respond",
            json!({
                "requestId": request,
                "answers": {"database": "Postgres"},
                "reason": "I prefer Postgres.",
            }),
        )
        .await;
    assert_eq!(
        (code, why.as_str()),
        (ErrorCode::PermissionDenied, "not_allowed")
    );

    // The parent's thread is not the worker's to read or answer.
    let parent = r
        .ok(
            &r.worker_grant,
            "pending_request.list",
            json!({"threadId": r.parent.as_str()}),
        )
        .await;
    assert_eq!(parent["requestIds"], json!([]), "{parent}");
    let (code, _) = r
        .refused(
            &r.worker_grant,
            "pending_request.read",
            json!({"threadId": r.parent.as_str(), "requestId": request}),
        )
        .await;
    assert_eq!(code, ErrorCode::NotFound);

    // Ids that could address another item are refused before the host is asked.
    for (thread, req) in [
        (format!("{}:x", r.worker), request.clone()),
        (r.worker.to_string(), format!("x:{request}")),
    ] {
        let (code, why) = r
            .refused(
                &r.parent_grant,
                "pending_request.read",
                json!({"threadId": thread, "requestId": req}),
            )
            .await;
        assert_eq!(
            (code, why.as_str()),
            (ErrorCode::InvalidRequest, "invalid_params")
        );
    }
}

#[tokio::test]
async fn an_approval_needs_the_person() {
    let r = rig().await;
    let refused = r
        .host
        .require_grant_with_timeout(
            &r.worker_caller,
            Grant::TerminalRead,
            "terminal.read",
            Duration::ZERO,
        )
        .await;
    let approval = match refused {
        Err(SurfaceResult::NeedsHuman { handoff, .. }) => handoff.handoff_id,
        other => panic!("{other:?}"),
    };

    // Not listed as a question, for the parent or for the worker itself.
    for grant in [&r.parent_grant, &r.worker_grant] {
        let listed = r
            .ok(
                grant,
                "pending_request.list",
                json!({"threadId": r.worker.as_str()}),
            )
            .await;
        assert_eq!(listed["requestIds"], json!([]), "{listed}");
    }
    let launched = r
        .ok(
            &r.parent_grant,
            "pending_request.list",
            json!({"scope": "launched"}),
        )
        .await;
    assert_eq!(launched["questions"], json!([]), "{launched}");

    // Readable as needing the person ...
    let read = r
        .ok(
            &r.parent_grant,
            "pending_request.read",
            json!({"threadId": r.worker.as_str(), "requestId": approval}),
        )
        .await;
    assert_eq!(read["humanRequired"], true, "{read}");
    assert!(read["approval"]["kind"].is_string(), "{read}");

    // ... never answered by an agent: not with answers, not with decision, and not by the worker.
    for (grant, body) in [
        (&r.parent_grant, json!({"answers": {"ok": "yes"}})),
        (&r.parent_grant, json!({"decision": "accept"})),
        (&r.worker_grant, json!({"answers": {"ok": "yes"}})),
        (&r.worker_grant, json!({"decision": "accept"})),
    ] {
        let mut args = body.clone();
        args["threadId"] = json!(r.worker.as_str());
        args["requestId"] = json!(approval);
        args["reason"] = json!("Looks safe.");
        let (code, why) = r.refused(grant, "pending_request.respond", args).await;
        assert_eq!(
            (code, why.as_str()),
            (ErrorCode::PermissionDenied, "human_required"),
            "{body}"
        );
    }
    let fold = r.host.store().fold(&r.worker).unwrap();
    assert_eq!(
        fold.open_requests.len(),
        1,
        "the approval stays open for the person"
    );
}
