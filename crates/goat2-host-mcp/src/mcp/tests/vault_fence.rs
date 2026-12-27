use goat2_engine_api::vault_fence::{FenceDecision, FixedFence, fence_for_this_thread};

use super::*;

fn code(result: &SurfaceResult) -> Option<&str> {
    match result {
        SurfaceResult::Error { error } => Some(error.reason.as_ref()),
        _ => None,
    }
}

/// The agent of the thread `fenced` runs behind the Vault fence.
async fn caller(host: &Fake) -> api::Caller {
    let mut caller = host.caller(&host.grant("parent").unwrap()).await.unwrap();
    caller.thread_id = ThreadId::new("fenced");
    caller
}

async fn ask(host: &Fake, caller: &api::Caller, path: &str, args: Value) -> Option<String> {
    let entry = entry(path).unwrap();
    let answer = fence_rules::check(host, caller, path, entry, &args).await;
    answer.err().map(|refused| {
        assert_eq!(code(&refused), Some("vault_fence"), "{path}");
        serde_json::to_string(&refused).unwrap()
    })
}

/// Whoever adds a tool that changes something has to say what it may do for a fenced agent.
#[tokio::test]
async fn every_tool_that_changes_something_has_a_rule() {
    let _seen = fence_for_this_thread(FixedFence::new(FenceDecision::Plain).shared());
    let host = Fake::default();
    let caller = caller(&host).await;
    let mut open = Vec::new();
    for e in registry() {
        let path = e["path"].as_str().unwrap();
        let refused = ask(&host, &caller, path, json!({})).await;
        if refused
            .as_ref()
            .is_some_and(|text| text.contains("nobody has decided"))
        {
            open.push(path.to_owned());
        }
        if e["effect"].as_str() == Some("read") {
            assert_eq!(refused, None, "{path}");
        }
    }
    assert!(open.is_empty(), "no rule for {open:?}");
}

#[tokio::test]
async fn a_fenced_agent_gets_nothing_done_outside() {
    let host = Fake::default();
    let caller = caller(&host).await;
    let refused = [
        ("terminal.open", json!({})),
        ("server.start", json!({ "command": "npm run dev" })),
        ("server.restart", json!({ "serverId": "srv_1" })),
        ("provider.install", json!({})),
        ("connector.install", json!({})),
        ("environment.settings_update", json!({})),
        ("ssh.host_add", json!({})),
        ("schedule.create", json!({})),
        ("workflow.run", json!({})),
        ("device.open", json!({})),
        ("computer_use.request", json!({})),
        ("thread.set_model", json!({ "threadId": "fenced" })),
        ("thread.send", json!({ "threadId": "open" })),
        ("mailbox.send", json!({ "peerId": "open" })),
        ("queue.edit", json!({ "threadId": "open" })),
        ("project.clone", json!({ "targetDir": "/home/me/.goat2/x" })),
        ("process.run", json!({ "host": "other" })),
        ("task.create", json!({ "target": { "host": "other" } })),
        ("workspace.read", json!({ "host": "other", "path": "x" })),
        (
            "task.create",
            json!({ "task": "x", "continueFrom": "open", "role": "review" }),
        ),
        (
            "thread_group.spawn",
            json!({ "tasks": [{ "task": "x" }, { "task": "x", "target": { "host": "other" } }] }),
        ),
        (
            "thread_group.spawn",
            json!({ "tasks": [{ "task": "x", "continueFrom": "open" }] }),
        ),
        (
            "thread.organize",
            json!({ "threadId": "open", "action": "detach" }),
        ),
        ("thread.launch", json!({ "message": "x", "linked": false })),
        ("goal.resume", json!({ "threadId": "open" })),
        (
            "thread.merge_back",
            json!({ "targetThreadId": "open", "sourceThreadId": "fenced" }),
        ),
        (
            "decision.answer",
            json!({ "id": "decision:open:r1", "optionId": "a" }),
        ),
        (
            "pending_request.respond",
            json!({ "threadId": "open", "requestId": "r1" }),
        ),
        ("pending_request.respond", json!({ "requestId": "r1" })),
    ];
    let allowed = [
        ("process.run", json!({ "command": "ls", "host": "local" })),
        ("server.stop", json!({ "serverId": "srv_1" })),
        ("task.create", json!({ "task": "x" })),
        ("thread.send", json!({ "threadId": "behind" })),
        ("thread.send", json!({ "threadId": "fenced" })),
        ("secret.fetch", json!({})),
        ("project.clone", json!({})),
        ("workspace.write", json!({ "path": "x" })),
        ("thread.list", json!({ "host": "other" })),
        (
            "task.create",
            json!({ "task": "x", "continueFrom": "behind", "role": "review" }),
        ),
        ("thread_group.spawn", json!({ "tasks": [{ "task": "x" }] })),
        ("thread.launch", json!({ "message": "x" })),
        (
            "thread.merge_back",
            json!({ "targetThreadId": "fenced", "sourceThreadId": "open" }),
        ),
        (
            "decision.answer",
            json!({ "id": "decision:behind:r1", "optionId": "a" }),
        ),
        (
            "pending_request.respond",
            json!({ "threadId": "behind", "requestId": "r1" }),
        ),
        (
            "thread.organize",
            json!({ "threadId": "open", "action": "archive" }),
        ),
    ];
    {
        let _seen = fence_for_this_thread(FixedFence::new(FenceDecision::Plain).shared());
        for (path, args) in &refused {
            assert!(
                ask(&host, &caller, path, args.clone()).await.is_some(),
                "{path} {args}"
            );
        }
        for (path, args) in &allowed {
            assert_eq!(
                ask(&host, &caller, path, args.clone()).await,
                None,
                "{path} {args}"
            );
        }
        let mut other = caller.clone();
        other.thread_id = ThreadId::new("open");
        for (path, args) in &refused {
            assert_eq!(ask(&host, &other, path, args.clone()).await, None, "{path}");
        }
    }
    let _none = fence_for_this_thread(None);
    for (path, args) in &refused {
        assert_eq!(
            ask(&host, &caller, path, args.clone()).await,
            None,
            "{path}"
        );
    }
}

/// The rule is asked before anything else happens, also inside a wrapped call.
#[tokio::test]
async fn a_refused_call_never_reaches_the_host() {
    let _seen = fence_for_this_thread(FixedFence::new(FenceDecision::Plain).shared());
    let host = Arc::new(Fake::default());
    let svc = Service::for_test(host.clone());
    let breaker = circuit_breaker::McpCircuitBreaker::default();
    let mut grant = host.grant("parent").unwrap();
    grant.thread_id = ThreadId::new("fenced");
    let direct = ("terminal.open", json!({ "clientRequestId": "k1" }));
    let wrapped = json!({ "path": "terminal.open", "args": { "clientRequestId": "k2" } });
    for (path, args) in [direct, ("surface.call", wrapped)] {
        host.routes.lock().unwrap().clear();
        let result = svc.call(&breaker, grant.clone(), path, args).await;
        let text = serde_json::to_string(&result).unwrap();
        assert!(text.contains("vault_fence"), "{path}: {text}");
        assert!(host.routes.lock().unwrap().is_empty(), "{path}");
    }
}
