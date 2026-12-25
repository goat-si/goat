//! What the account tools answer to an agent while the Vault fence is on.

use goat2_contracts::RuntimeMode;
use goat2_engine_api::vault_fence::{FenceDecision, FixedFence, fence_for_this_thread};

use super::approval_scope_tests::make_test_host;
use super::*;
use crate::mcp::extra_dispatch::test_support::start_thread_with_mode;

fn accounts(dir: &std::path::Path) -> Vec<u8> {
    std::fs::read(dir.join("provider-instances.json")).unwrap_or_default()
}

#[tokio::test]
async fn an_agent_changes_no_account_while_the_fence_is_on() {
    let (host, codex, dir) = make_test_host().await;
    let cwd = dir.path().display().to_string();
    let (_, caller) =
        start_thread_with_mode(&host, &codex, "fence", &cwd, RuntimeMode::FullAccess).await;
    let ask = async |path: &str, mut args: Value| {
        args["clientRequestId"] = json!(uuid::Uuid::new_v4().to_string());
        handle_host(&host, &caller, path, args).await.unwrap()
    };
    let reason = |answer: &SurfaceResult| match answer {
        SurfaceResult::Error { error } => {
            (error.reason.clone(), error.message.clone(), error.retryable)
        }
        other => (String::new(), format!("{other:?}"), false),
    };
    let add = json!({"instanceId": "codex-2", "driver": "codex"});
    let id = json!({"instanceId": "codex"});
    let with = |more: Value| {
        let mut args = id.clone();
        for (key, value) in more.as_object().unwrap() {
            args[key] = value.clone();
        }
        args
    };
    let respond = json!({"flowId": "f", "responseKind": "code"});
    let there = json!({"host": "elsewhere"});
    let refused = [
        (
            "provider.add",
            json!({"instanceId": "own", "driver": "acpRegistry", "acpAgentId": "goose"}),
        ),
        ("provider.remove", id.clone()),
        ("provider.install", id.clone()),
        ("provider.install", with(json!({"action": "update"}))),
        (
            "provider.install",
            with(json!({"action": "cancel", "operationId": "op"})),
        ),
        ("provider.install", with(json!({"action": "remove"}))),
        ("provider.login", id.clone()),
        ("provider.auth_respond", with(respond)),
        ("provider.logout", id.clone()),
        // The other machine is not even asked.
        ("provider.remove", with(there.clone())),
        ("provider.install", with(there.clone())),
        ("provider.login", with(there.clone())),
        ("provider.logout", with(there)),
    ];
    // Without a fence none of them says anything about one.
    let answer = ask("provider.logout", json!({"instanceId": "opencode"})).await;
    assert_ne!(reason(&answer).0, "vault_fence");

    let before = accounts(dir.path());
    let on = fence_for_this_thread(FixedFence::new(FenceDecision::Plain).shared());
    for (path, args) in refused {
        let (reason, message, retryable) = reason(&ask(path, args.clone()).await);
        assert_eq!(reason, "vault_fence", "{path} {args}: {message}");
        assert!(message.contains("own window") && !retryable, "{message}");
    }
    assert_eq!(accounts(dir.path()), before);
    // An empty account and looking at an install stay open.
    let status = with(json!({"action": "status"}));
    for (path, args) in [("provider.add", add), ("provider.install", status)] {
        let answer = ask(path, args).await;
        assert!(matches!(answer, SurfaceResult::Ok { .. }), "{answer:?}");
    }
    drop(on);
    host.shutdown().await;
}
