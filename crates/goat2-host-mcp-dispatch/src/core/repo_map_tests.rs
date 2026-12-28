//! `repo.map` end to end on a whole host through the MCP router: `goat_describe` shows the on-demand
//! entry and its guide, `goat_call` and the direct path map the calling thread's workspace, and the
//! workspace guards refuse traversal, Git metadata and credentials without exposing them.

use std::path::Path;
use std::sync::Arc;

use goat2_contracts::RuntimeMode;
use serde_json::{Value, json};

use crate::api::{McpGrant, SurfaceResult};
use crate::mcp::extra_dispatch::test_support::{make_host, start_thread_with_mode};

fn test_tempdir() -> tempfile::TempDir {
    #[cfg(unix)]
    if goat2_host_ports::mcp::repo_map_policy::is_goat_home_data_path(&std::env::temp_dir()) {
        return tempfile::tempdir_in("/tmp").unwrap();
    }
    tempfile::tempdir().unwrap()
}

#[cfg(unix)]
fn platform_blocked_cases(outer: &Path, fake_ssh: &Path) -> Vec<(Value, &'static str)> {
    let link_ssh = outer.join("safe-link-to-ssh");
    std::os::unix::fs::symlink(fake_ssh, &link_ssh).unwrap();
    vec![
        (json!({"path": "/etc"}), "sensitive_path_blocked"),
        (json!({"path": "/proc"}), "sensitive_path_blocked"),
        (json!({"path": "/sys"}), "sensitive_path_blocked"),
        (json!({"path": "/"}), "workspace_path_outside_root"),
        (json!({"path": "/tmp"}), "workspace_path_outside_root"),
        (
            json!({"path": link_ssh.display().to_string()}),
            "sensitive_path_blocked",
        ),
    ]
}

#[cfg(not(unix))]
fn platform_blocked_cases(_outer: &Path, _fake_ssh: &Path) -> Vec<(Value, &'static str)> {
    vec![
        (json!({"path": r"C:\Windows"}), "sensitive_path_blocked"),
        (
            json!({"path": r"\\attacker\share\repo"}),
            "workspace_path_outside_root",
        ),
    ]
}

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
    let outer = test_tempdir();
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
        aside_turn: None,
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

    // Refusals: parent traversal, Git metadata and keys, a budget out of range.
    for (args, reason) in [
        (json!({"path": ".."}), "workspace_path_outside_root"),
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

    // Outside-cwd mapping in full-access personal mode: sibling repo succeeds (without leaking
    // secrets), while sensitive/system/broad/symlink-escape targets are strictly refused.
    let external = outer.path().join("external-repo");
    write(
        &external,
        "src/lib.rs",
        "pub struct ExternalHub;\npub fn connect(h: &ExternalHub) -> usize { 1 }\n",
    );
    write(&external, ".env", "SECRET=external-env-secret\n");
    write(&external, ".git/config", "[core]\n");
    let ext_mapped = ok(&call(
        "repo.map",
        json!({"path": external.display().to_string(), "budgetTokens": 512}),
    )
    .await);
    let ext_text = ext_mapped["map"].as_str().unwrap();
    assert!(ext_text.contains("src/lib.rs:"), "{ext_text}");
    assert!(ext_text.contains("pub struct ExternalHub"), "{ext_text}");
    assert!(!ext_text.contains("external-env-secret"), "{ext_text}");
    assert!(!ext_text.contains(".git"), "{ext_text}");

    // Single file outside cwd maps that file cleanly.
    let single = ok(&call(
        "repo.map",
        json!({"path": external.join("src/lib.rs").display().to_string()}),
    )
    .await);
    assert!(
        single["map"].as_str().unwrap().contains("ExternalHub"),
        "{single}"
    );

    // Denied outside-cwd targets in full-access: system dirs, secret dirs, raw temp/root,
    // host data dir, and symlink escapes into denied dirs.
    let fake_ssh = outer.path().join(".ssh");
    write(&fake_ssh, "id_rsa", "-----BEGIN PRIVATE KEY-----\n");
    let blocked_cases: Vec<(Value, &str)> = [
        (
            json!({"path": fake_ssh.display().to_string()}),
            "sensitive_path_blocked",
        ),
        (
            json!({"path": external.join(".git").display().to_string()}),
            "sensitive_path_blocked",
        ),
        (
            json!({"path": external.join(".env").display().to_string()}),
            "sensitive_path_blocked",
        ),
        (
            json!({"path": _data.path().display().to_string()}),
            if goat2_host_ports::mcp::repo_map_policy::is_goat_home_data_path(_data.path()) {
                "sensitive_path_blocked"
            } else {
                "workspace_contains_host_data"
            },
        ),
    ]
    .into_iter()
    .chain(platform_blocked_cases(outer.path(), &fake_ssh))
    .collect();
    for (args, reason) in blocked_cases {
        assert_eq!(
            refusal(&call("repo.map", args.clone()).await),
            reason,
            "{args}"
        );
    }
    host.shutdown().await;
}

#[tokio::test]
async fn repo_map_outside_cwd_enforces_mode_project_and_worker_boundaries() {
    let (host, codex, _data) = make_host().await;
    let outer = test_tempdir();
    let ws = outer.path().join("ws");
    let proj_dir = outer.path().join("registered-proj");
    let ext_dir = outer.path().join("unregistered-ext");
    workspace(&ws);
    write(&proj_dir, "src/proj.rs", "pub struct RegisteredProject;\n");
    write(&ext_dir, "src/ext.rs", "pub struct UnregisteredExternal;\n");

    let proj_id = goat2_contracts::ProjectId::new("proj_registered");
    host.forge_state()
        .projects()
        .as_ref()
        .unwrap()
        .create(crate::projects::ProjectCreate {
            project_id: proj_id.clone(),
            title: goat2_contracts::ProjectText::parse("Registered").unwrap(),
            workspace_root: proj_dir.display().to_string(),
            create_workspace_root_if_missing: false,
            scripts: None,
            key: None,
        })
        .unwrap();

    let service = goat2_host_mcp::Service::for_test(Arc::new(crate::McpSurface(host.clone())));
    let breaker = goat2_host_mcp::circuit_breaker::McpCircuitBreaker::new(
        goat2_host_mcp::circuit_breaker::CircuitBreakerConfig::default(),
    )
    .unwrap();
    let grant_for = |thread_id, process_gen| McpGrant {
        thread_id,
        process_generation: process_gen,
        host_generation: 1,
        model_id: None,
        screen_capable: true,
        driver_kind: Some("codex".into()),
        provider_instance_id: Some("codex".into()),
        code_mode_setting: goat2_contracts::ProviderCodeMode::Auto,
        agent_tool_listing: goat2_contracts::AgentToolListing::Core,
        client: None,
        aside_turn: None,
    };

    // 1. ApprovalRequired User thread: CAN map registered project (by projectId or abs path),
    //    STRICTLY REFUSED on unregistered outside-cwd path.
    let (approval_tid, approval_caller) = start_thread_with_mode(
        &host,
        &codex,
        "repo-map-approval",
        &ws.display().to_string(),
        RuntimeMode::ApprovalRequired,
    )
    .await;
    let approval_grant = grant_for(approval_tid, approval_caller.process_generation);
    let mapped_proj = ok(&service
        .call(
            &breaker,
            approval_grant.clone(),
            "repo.map",
            json!({"projectId": proj_id}),
        )
        .await);
    assert!(
        mapped_proj["map"]
            .as_str()
            .unwrap()
            .contains("RegisteredProject"),
        "{mapped_proj}"
    );
    let mapped_proj_abs = ok(&service
        .call(
            &breaker,
            approval_grant.clone(),
            "repo.map",
            json!({"path": proj_dir.display().to_string()}),
        )
        .await);
    assert!(
        mapped_proj_abs["map"]
            .as_str()
            .unwrap()
            .contains("RegisteredProject"),
        "{mapped_proj_abs}"
    );
    assert_eq!(
        refusal(
            &service
                .call(
                    &breaker,
                    approval_grant,
                    "repo.map",
                    json!({"path": ext_dir.display().to_string()}),
                )
                .await
        ),
        "workspace_path_outside_root"
    );

    // 2. Auto User thread: STRICTLY REFUSED on unregistered outside-cwd path.
    let (auto_tid, auto_caller) = start_thread_with_mode(
        &host,
        &codex,
        "repo-map-auto",
        &ws.display().to_string(),
        RuntimeMode::Auto,
    )
    .await;
    assert_eq!(
        refusal(
            &service
                .call(
                    &breaker,
                    grant_for(auto_tid, auto_caller.process_generation),
                    "repo.map",
                    json!({"path": ext_dir.display().to_string()}),
                )
                .await
        ),
        "workspace_path_outside_root"
    );

    // 3. Plan mode (even with FullAccess runtime_mode!): STRICTLY REFUSED on unregistered outside-cwd path.
    let mut plan_engine = crate::core::commands::engine_config(
        &goat2_contracts::ModelSelection {
            instance_id: "codex".into(),
            model: "gpt-6.1-terra".into(),
            options: None,
        },
        RuntimeMode::FullAccess,
        ws.display().to_string(),
    );
    plan_engine.interaction_mode = Some(goat2_contracts::ProviderInteractionMode::Plan);
    let plan_card = crate::core::commands::create_thread(
        &host,
        Some(goat2_contracts::ThreadId::new("thr_plan_mode")),
        crate::core::commands::NewThread {
            kind: goat2_contracts::ThreadKind::User,
            title: "plan".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            bot_work_kind: None,
            side_chat_of: None,
            engine: plan_engine,
            project_id: None,
        },
    )
    .unwrap();
    let plan_caller = crate::api::Caller {
        thread_id: plan_card.id.clone(),
        run_id: goat2_contracts::RunId::new("run_plan"),
        process_generation: 0,
        kind: goat2_contracts::ThreadKind::User,
    };
    let surface = crate::McpSurface(host.clone());
    use goat2_host_ports::api::McpHost;
    assert_eq!(
        refusal(
            &surface
                .dispatch_extra(
                    &plan_caller,
                    "repo.map",
                    json!({"path": ext_dir.display().to_string()}),
                )
                .await
                .unwrap()
        ),
        "workspace_path_outside_root"
    );

    // 4. Restricted Worker (ApprovalRequired): STRICTLY REFUSED on BOTH other registered projectId
    //    AND external absolute path (even inside a registered project!).
    let worker_card = crate::core::commands::create_thread(
        &host,
        Some(goat2_contracts::ThreadId::new("thr_restricted_worker")),
        crate::core::commands::NewThread {
            kind: goat2_contracts::ThreadKind::Worker,
            title: "worker".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            bot_work_kind: None,
            side_chat_of: None,
            engine: crate::core::commands::engine_config(
                &goat2_contracts::ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-6.1-terra".into(),
                    options: None,
                },
                RuntimeMode::ApprovalRequired,
                ws.display().to_string(),
            ),
            project_id: None,
        },
    )
    .unwrap();
    let worker_caller = crate::api::Caller {
        thread_id: worker_card.id.clone(),
        run_id: goat2_contracts::RunId::new("run_worker"),
        process_generation: 0,
        kind: goat2_contracts::ThreadKind::Worker,
    };
    assert_eq!(
        refusal(
            &surface
                .dispatch_extra(&worker_caller, "repo.map", json!({"projectId": proj_id}))
                .await
                .unwrap()
        ),
        "not_your_project"
    );
    assert_eq!(
        refusal(
            &surface
                .dispatch_extra(
                    &worker_caller,
                    "repo.map",
                    json!({"path": proj_dir.display().to_string()}),
                )
                .await
                .unwrap()
        ),
        "workspace_path_outside_root"
    );

    // 5. External trust-partition thread (untrusted channel, EVEN in FullAccess!): STRICTLY REFUSED
    //    on BOTH other registered projectId AND external absolute path.
    let ext_channel_card = crate::core::commands::create_thread(
        &host,
        Some(goat2_contracts::ThreadId::new("thr_discord_chan_1")),
        crate::core::commands::NewThread {
            kind: goat2_contracts::ThreadKind::User,
            title: "discord".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            bot_work_kind: None,
            side_chat_of: None,
            engine: crate::core::commands::engine_config(
                &goat2_contracts::ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-6.1-terra".into(),
                    options: None,
                },
                RuntimeMode::FullAccess,
                ws.display().to_string(),
            ),
            project_id: None,
        },
    )
    .unwrap();
    let ext_caller = crate::api::Caller {
        thread_id: ext_channel_card.id.clone(),
        run_id: goat2_contracts::RunId::new("run_discord"),
        process_generation: 0,
        kind: goat2_contracts::ThreadKind::User,
    };
    assert_eq!(
        refusal(
            &surface
                .dispatch_extra(&ext_caller, "repo.map", json!({"projectId": proj_id}))
                .await
                .unwrap()
        ),
        "not_your_project"
    );
    assert_eq!(
        refusal(
            &surface
                .dispatch_extra(
                    &ext_caller,
                    "repo.map",
                    json!({"path": ext_dir.display().to_string()}),
                )
                .await
                .unwrap()
        ),
        "workspace_path_outside_root"
    );

    host.shutdown().await;
}
