//! `repo.map` end to end on a whole host through the MCP router: `goat_describe` shows the on-demand
//! entry and its guide, `goat_call` and the direct path map the calling thread's workspace, and the
//! workspace guards refuse traversal, Git metadata and credentials without exposing them.

use std::path::Path;
use std::sync::Arc;

use goat2_contracts::RuntimeMode;
use serde_json::{Value, json};

use crate::api::{McpGrant, SurfaceResult};
use crate::mcp::extra_dispatch::test_support::{make_host, start_thread_with_mode};

fn write(root: &Path, rel: &str, content: &str) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

fn workspace(root: &Path) {
    write(
        root,
        "src/engine.rs",
        "pub struct Engine;\nimpl Engine {\n    pub fn start(&self) -> bool {\n        true\n    }\n}\n",
    );
    for user in ["a", "b", "c"] {
        write(
            root,
            &format!("src/user_{user}.rs"),
            &format!("pub fn run_{user}(engine: &Engine) -> bool {{\n    engine.start()\n}}\n"),
        );
    }
    write(
        root,
        "web/app.ts",
        "export function mount(el: string): void {}\n",
    );
    write(root, "config.py", "API_KEY = \"sk-live-repo-map\"\n");
    write(root, ".env", "TOKEN=env-secret-repo-map\n");
    write(root, ".git/config", "[core]\n");
    write(root, "keys/id_rsa", "-----BEGIN PRIVATE KEY-----\n");
}

/// The answer's value; `goat_call` wraps it as `{status: "ok", value}`.
fn ok(result: &SurfaceResult) -> Value {
    let SurfaceResult::Ok { value, .. } = result else {
        panic!("expected ok: {result:?}");
    };
    if value["status"] == "ok" && value.get("value").is_some() {
        value["value"].clone()
    } else {
        value.clone()
    }
}

/// The refusal reason, direct or wrapped by `goat_call`.
fn refusal(result: &SurfaceResult) -> String {
    match result {
        SurfaceResult::Ok { value, .. } => value["reason"]
            .as_str()
            .or_else(|| value["error"]["reason"].as_str())
            .unwrap_or_else(|| panic!("expected a refusal: {value}"))
            .to_owned(),
        SurfaceResult::Error { error } => error.reason.clone(),
        other => panic!("expected a refusal: {other:?}"),
    }
}

#[tokio::test]
async fn repo_map_is_described_on_demand_and_maps_the_callers_workspace() {
    let (host, codex, _data) = make_host().await;
    let outer = tempfile::tempdir().unwrap();
    let root = outer.path().join("ws");
    workspace(&root);
    let (thread_id, caller) = start_thread_with_mode(
        &host,
        &codex,
        "repo-map-e2e",
        &root.display().to_string(),
        RuntimeMode::FullAccess,
    )
    .await;
    let service = goat2_host_mcp::Service::for_test(Arc::new(crate::McpSurface(host.clone())));
    let breaker = goat2_host_mcp::circuit_breaker::McpCircuitBreaker::new(
        goat2_host_mcp::circuit_breaker::CircuitBreakerConfig::default(),
    )
    .unwrap();
    let grant = McpGrant {
        thread_id,
        process_generation: caller.process_generation,
        host_generation: 1,
        model_id: None,
        screen_capable: true,
        driver_kind: Some("codex".into()),
        provider_instance_id: Some("codex".into()),
        code_mode_setting: goat2_contracts::ProviderCodeMode::Auto,
        agent_tool_listing: goat2_contracts::AgentToolListing::Core,
        client: None,
    };
    let call = |path: &'static str, args: Value| {
        let (service, breaker, grant) = (&service, &breaker, grant.clone());
        async move { service.call(breaker, grant, path, args).await }
    };

    // On demand: in the catalog, never in the listing every session gets.
    let entry = goat2_host_mcp_catalog::entry("repo.map").expect("repo.map is in the catalog");
    assert!(entry.get("listing").is_none(), "{entry}");
    let described = call(
        "surface.describe",
        json!({"path": "repo.map", "detail": "full"}),
    )
    .await;
    let text = ok(&described).to_string();
    for needle in [
        "repo.map",
        "budgetTokens",
        "focusFiles",
        "focusIdents",
        "excludeUnranked",
        "maxFiles",
        "When to call",
        "When not to",
    ] {
        assert!(text.contains(needle), "{needle} missing from {text}");
    }

    // goat_call: the focus symbol's file leads, the budget holds, nothing private shows.
    let mapped = call(
        "surface.call",
        json!({"path": "repo.map", "args": {"budgetTokens": 512, "focusIdents": ["Engine"]}}),
    )
    .await;
    let map = ok(&mapped);
    assert_eq!(
        map["map"].as_str().unwrap().lines().next(),
        Some("src/engine.rs:"),
        "{map}"
    );
    assert!(map["tokens"].as_u64().unwrap() <= 512, "{map}");
    assert_eq!(map["budgetTokens"], 512);
    assert_eq!(map["scope"], ".");
    let shown = map["map"].as_str().unwrap();
    assert!(shown.contains("pub fn start(&self) -> bool"), "{shown}");
    for hidden in [
        "sk-live-repo-map",
        "env-secret-repo-map",
        ".env",
        "id_rsa",
        ".git",
    ] {
        assert!(!shown.contains(hidden), "{hidden} exposed: {shown}");
    }

    // The direct path, the default budget and a narrower scope.
    let direct = ok(&call("repo.map", json!({})).await);
    assert_eq!(direct["budgetTokens"], 2048);
    let scoped = ok(&call("repo.map", json!({"path": "web", "maxFiles": 1})).await);
    assert_eq!(scoped["scope"], "web");
    assert!(
        scoped["map"].as_str().unwrap().starts_with("web/app.ts:"),
        "{scoped}"
    );

    // Refusals: outside the workspace, Git metadata and keys, a budget out of range.
    for (args, reason) in [
        (json!({"path": ".."}), "workspace_path_outside_root"),
        (
            json!({"path": outer.path().display().to_string()}),
            "workspace_path_outside_root",
        ),
        (json!({"path": ".git"}), "sensitive_path_blocked"),
        (json!({"path": "keys/id_rsa"}), "sensitive_path_blocked"),
        (json!({"path": "missing"}), "not_found"),
        (json!({"budgetTokens": 100}), "invalid_params"),
        (json!({"budgetTokens": 9000}), "invalid_params"),
        (json!({"unknownArg": true}), "invalid_params"),
    ] {
        assert_eq!(
            refusal(&call("repo.map", args.clone()).await),
            reason,
            "{args}"
        );
    }
    host.shutdown().await;
}
