//! Two arguments a coordinator writes by hand, on a whole host through the MCP router: a partial capability
//! ceiling on thread.launch grants nothing it does not name and nothing the launcher lacks, and
//! thread.status over several threads refuses each thread its caller may not read.

use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::bot::BotSessionCapabilities as Caps;
use goat2_contracts::{RuntimeMode, ThreadId};
use goat2_host_mcp::circuit_breaker::{CircuitBreakerConfig, McpCircuitBreaker};
use serde_json::{Value, json};

use crate::api::{McpGrant, SurfaceResult};
use crate::bot::capabilities::effective_thread_capabilities;
use crate::core::Host;
use crate::mcp::extra_dispatch::test_support::{make_host, start_thread_with_mode};

struct Router {
    host: Host,
    service: goat2_host_mcp::Service,
    breaker: McpCircuitBreaker,
}

impl Router {
    async fn call(&self, thread: &ThreadId, path: &str, args: Value) -> SurfaceResult {
        let grant = McpGrant {
            thread_id: thread.clone(),
            process_generation: self.host.runtime_of(thread).unwrap().process_generation,
            host_generation: 1,
            model_id: None,
            screen_capable: false,
            driver_kind: Some("codex".into()),
            provider_instance_id: Some("codex".into()),
            code_mode_setting: goat2_contracts::ProviderCodeMode::Auto,
            agent_tool_listing: goat2_contracts::AgentToolListing::Core,
            client: None,
            aside_turn: None,
        };
        self.service.call(&self.breaker, grant, path, args).await
    }

    /// Launches a thread that runs, with this `capabilities` argument.
    async fn launch(&self, from: &ThreadId, title: &str, capabilities: Value) -> ThreadId {
        let cwd = self.host.options().data_dir.display().to_string();
        let args = json!({
            "title": title, "cwd": cwd, "message": "Work", "capabilities": capabilities,
            "clientRequestId": format!("launch-{title}"),
        });
        let launched = match self.call(from, "thread.launch", args).await {
            SurfaceResult::Ok { value, .. } => value,
            other => panic!("{title}: {other:?}"),
        };
        let id = ThreadId::from(launched["threadId"].as_str().unwrap());
        tokio::time::timeout(Duration::from_secs(20), async {
            while !(self.host.runtime_of(&id))
                .is_some_and(|rt| rt.active_run.is_some() && rt.session_alive)
            {
                // discipline-allow: test-fixed-sleep the pause of a bounded poll, not a wait for a deadline
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the launched thread runs");
        id
    }
}

fn error(result: SurfaceResult) -> (String, String) {
    match result {
        SurfaceResult::Error { error } => (error.reason, error.message),
        other => panic!("expected a refusal: {other:?}"),
    }
}

#[tokio::test]
async fn partial_ceilings_never_grant_and_batches_never_leak() {
    let (host, codex, _data) = make_host().await;
    let cwd = host.options().data_dir.display().to_string();
    let (main, _) =
        start_thread_with_mode(&host, &codex, "main", &cwd, RuntimeMode::FullAccess).await;
    let router = Router {
        service: goat2_host_mcp::Service::for_test(Arc::new(crate::McpSurface(host.clone()))),
        breaker: McpCircuitBreaker::new(CircuitBreakerConfig::default()).unwrap(),
        host: host.clone(),
    };

    let narrow = router
        .launch(&main, "narrow", json!({"personalMemory": true}))
        .await;
    let only_memory = Caps {
        personal_memory: true,
        ..Caps::NO_PERSONAL_CAPABILITIES
    };
    assert_eq!(effective_thread_capabilities(&host, &narrow), only_memory);

    // A thread without history launches one that asks for it: it gets only what its launcher has.
    let below = router
        .launch(
            &narrow,
            "below",
            json!({"personalMemory": true, "history": true}),
        )
        .await;
    assert_eq!(effective_thread_capabilities(&host, &below), only_memory);

    for bad in [
        json!({"personalMemory": true, "root": true}),
        json!({"history": "yes"}),
    ] {
        let refused = router
            .call(
                &main,
                "thread.launch",
                json!({"title": "bad", "cwd": cwd, "capabilities": bad}),
            )
            .await;
        assert_eq!(error(refused).0, "invalid_params");
    }

    // The main thread may read both; the narrow one only itself, alone or in a batch.
    let batch = json!({"threadIds": [narrow, main, "thr_missing"]});
    let read = |result: SurfaceResult| match result {
        SurfaceResult::Ok { value, .. } => value,
        other => panic!("{other:?}"),
    };
    let seen = read(router.call(&main, "thread.status", batch.clone()).await);
    assert_eq!(
        (&seen["returned"], &seen["failed"]),
        (&json!(2), &json!(1)),
        "{seen}"
    );
    assert_eq!(seen["threads"][0]["title"], "narrow");
    assert_eq!(seen["threads"][2]["error"]["reason"], "thread_not_found");

    let title = host.store().card(&main).unwrap().title;
    let seen = read(router.call(&narrow, "thread.status", batch).await);
    assert_eq!(seen["threads"][0]["threadId"], json!(narrow), "{seen}");
    assert_eq!(seen["threads"][0]["title"], "narrow");
    let alone = router
        .call(&narrow, "thread.status", json!({"threadId": main}))
        .await;
    let (reason, message) = error(alone);
    assert_eq!(reason, "capability_denied");
    let code = seen["threads"][1]["error"]["code"].clone();
    assert_eq!(
        seen["threads"][1],
        json!({"threadId": main, "error": {
            "code": code, "reason": reason, "message": message, "retryable": false,
        }})
    );
    // What it may not read looks the same whether the thread exists or not.
    assert_eq!(seen["threads"][2]["error"]["reason"], "capability_denied");
    assert!(
        !seen.to_string().contains(&format!("\"title\":\"{title}\"")),
        "{seen}"
    );
    host.shutdown().await;
}

/// `compact` reaches both handlers through the router, and without it nothing changes shape.
#[tokio::test]
async fn compact_answers_are_asked_for_and_never_the_default() {
    let (host, codex, _data) = make_host().await;
    let cwd = host.options().data_dir.display().to_string();
    let (main, _) =
        start_thread_with_mode(&host, &codex, "main", &cwd, RuntimeMode::FullAccess).await;
    let router = Router {
        service: goat2_host_mcp::Service::for_test(Arc::new(crate::McpSurface(host.clone()))),
        breaker: McpCircuitBreaker::new(CircuitBreakerConfig::default()).unwrap(),
        host: host.clone(),
    };
    let ask = async |path: &str, args: Value| match router.call(&main, path, args).await {
        SurfaceResult::Ok { value, .. } => value,
        other => panic!("{path}: {other:?}"),
    };

    let short = ask("host.status", json!({"local": true, "compact": true})).await;
    assert_eq!(short["compact"], true, "{short}");
    assert_eq!(short["hosts"][0]["running"], 1, "{short}");
    assert!(short["hosts"][0].get("metrics").is_none(), "{short}");
    for args in [
        json!({"local": true}),
        json!({"local": true, "compact": false}),
    ] {
        let full = ask("host.status", args).await;
        assert!(full["hosts"][0]["metrics"].is_object(), "{full}");
        assert!(full.get("compact").is_none(), "{full}");
    }

    let full = ask("provider.list", json!({})).await;
    assert!(
        full["providers"][0]["capabilityManifest"].is_object(),
        "{full}"
    );
    for args in [
        json!({"compact": true}),
        json!({"compact": true, "allHosts": true}),
    ] {
        let short = ask("provider.list", args.clone()).await;
        assert_eq!(short["compact"], true, "{args}: {short}");
        assert_eq!(short["answeredHosts"], json!(["local"]), "{args}: {short}");
        assert!(!short.to_string().contains("capabilityManifest"), "{short}");
        // Every listed instance is either usable or named as not ready.
        for row in full["providers"].as_array().unwrap() {
            let id = row["providerInstanceId"].as_str().unwrap();
            let usable = short["providers"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p["providerInstanceId"] == id);
            assert!(
                usable != short["notReady"].get(id).is_some(),
                "{id}: {short}"
            );
        }
    }
    host.shutdown().await;
}
