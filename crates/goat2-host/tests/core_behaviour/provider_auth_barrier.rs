//! Provider sign-in and sign-out barriers: an Antigravity sign-out holds session admission while
//! the agent signs out, a sign-out whose probe does not say whether it can sign out still stops the
//! instance's live sessions, and two sign-in starts of one instance reach the driver once.

use super::*;
use goat2_host_engines::ProvidersHost as _;

fn logout(key: &str, instance: &str) -> ClientFrame {
    ClientFrame::ProviderAuthLogout {
        machine: None,
        req_id: format!("r-{key}"),
        client_request_id: key.into(),
        instance_id: instance.into(),
    }
}

#[tokio::test]
async fn an_antigravity_sign_out_holds_admission_until_the_agent_answers() {
    let dir = tempfile::tempdir().unwrap();
    let agy = FakeEngine::new(manual());
    let mut factories: std::collections::BTreeMap<
        String,
        Arc<dyn goat2_host::engine::EngineFactory>,
    > = std::collections::BTreeMap::new();
    factories.insert("codex".into(), Arc::new(FakeEngine::new(manual())));
    factories.insert("antigravity".into(), Arc::new(agy.clone()));
    let (store, report) = LaneAStore::open(dir.path()).unwrap();
    let settled: Vec<ThreadId> = report
        .settled
        .iter()
        .map(|s| ThreadId::new(s.thread_id.clone()))
        .collect();
    let stall = StallRecorder::open(dir.path()).unwrap();
    let host =
        Host::open_with_factories(opts(dir.path(), 1), Arc::new(store), factories, stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&settled).await.unwrap();
    agy.set_probe(Ok(ready_probe("1.5.28")));
    host.command(refresh("agy-logout-0", Some("antigravity")))
        .await
        .unwrap();

    let hold = agy.hold_logout();
    let signing_out = {
        let host = host.clone();
        tokio::spawn(async move { host.command(logout("agy-logout", "antigravity")).await })
    };
    eventually("the sign-out reached the agent", || agy.logouts() == 1).await;
    assert!(
        host.providers().is_auth_transition_active("antigravity"),
        "no session may be admitted while the agent signs out"
    );
    hold.release();
    let _ = signing_out.await.unwrap();
    assert!(!host.providers().is_auth_transition_active("antigravity"));

    // A caller that goes away while the agent signs out never leaves the barrier held.
    let hold = agy.hold_logout();
    let caller = {
        let host = host.clone();
        tokio::spawn(async move {
            let _ = host.providers().auth_logout(&host, "antigravity").await;
        })
    };
    eventually("the second sign-out reached the agent", || {
        agy.logouts() == 2
    })
    .await;
    caller.abort();
    let _ = caller.await;
    // The abandoned sign-out still runs: a new sign-in waits for it, so the old sign-out can never
    // remove credentials the new sign-in saved or overwrite its state.
    let method: goat2_contracts::ProviderAuthMethod = serde_json::from_value(serde_json::json!({
        "id": "oauth-personal", "name": "Log in with Google", "description": null, "type": "agent"
    }))
    .unwrap();
    agy.set_provider_setup(
        Some((vec![method], auth_state("antigravity", "waiting", None))),
        None,
    );
    let signing_in = {
        let host = host.clone();
        tokio::spawn(async move {
            host.providers()
                .auth_start(&host, "antigravity", Some("oauth-personal".into()))
                .await
        })
    };
    // discipline-allow: test-fixed-sleep negative assertion: the new sign-in gets time to reach the driver while the old sign-out is still held
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(agy.auth_starts(), 0, "a sign-in ran during a sign-out");
    hold.release();
    eventually("the barrier is released after the caller went away", || {
        !host.providers().is_auth_transition_active("antigravity")
    })
    .await;
    signing_in.await.unwrap().unwrap();
    assert_eq!(agy.auth_starts(), 1);
}

#[tokio::test]
async fn a_sign_out_without_a_known_can_logout_stops_live_sessions() {
    let t = setup(manual()).await;
    // The probe says nothing about signing out (canLogout absent).
    t.fake.set_probe(Ok(ready_probe("0.167.0")));
    t.host
        .command(refresh("logout-unknown-0", None))
        .await
        .unwrap();
    eventually_provider(&t, |_| true).await;
    let id = start_user_thread(&t, "logout-unknown-thread", Some("keep running")).await;
    eventually("turn active", || t.fake.active_turn(&id).is_some()).await;

    let _ = t.host.command(logout("logout-unknown", "codex")).await;
    assert!(
        shutdowns_of(&t, &id) >= 1,
        "the live session must stop before the credentials go"
    );
}

#[tokio::test]
async fn two_sign_in_starts_of_one_instance_reach_the_driver_once() {
    let t = setup(manual()).await;
    let method: goat2_contracts::ProviderAuthMethod = serde_json::from_value(serde_json::json!({
        "id": "chatgpt", "name": "Sign in with ChatGPT", "description": null, "type": "agent"
    }))
    .unwrap();
    t.fake.set_provider_setup(
        Some((vec![method], auth_state("codex", "waiting", None))),
        None,
    );
    // Providers::auth_start promises a running flow of the instance is returned as is; the
    // command path happens to serialize its callers, the provider API itself must too.
    let start = |host: Host| async move {
        host.providers()
            .auth_start(&host, "codex", Some("chatgpt".into()))
            .await
    };
    let hold = t.fake.hold_auth_start();
    let first = tokio::spawn(start(t.host.clone()));
    eventually("the first start reached the driver", || {
        t.fake.auth_starts() == 1
    })
    .await;
    let second = tokio::spawn(start(t.host.clone()));
    // discipline-allow: test-fixed-sleep negative assertion: the second start gets time to reach the driver while the first is still held
    tokio::time::sleep(Duration::from_millis(100)).await;
    hold.release();
    let (_, first_created) = first.await.unwrap().unwrap();
    let (_, second_created) = second.await.unwrap().unwrap();
    assert!(first_created, "first caller created the running flow");
    assert!(
        !second_created,
        "second caller joined an existing flow and must not claim flow creation"
    );
    // Unserialized, the second start reaches the driver whenever it runs, so the count is two
    // regardless of timing; serialized, it is given the first's running flow.
    assert_eq!(t.fake.auth_starts(), 1);
}

#[tokio::test]
async fn a_cursor_browser_account_switch_recycles_live_sessions_before_next_turn() {
    let dir = tempfile::tempdir().unwrap();
    let antigravity = FakeEngine::new(manual());
    let mut factories: std::collections::BTreeMap<
        String,
        Arc<dyn goat2_host::engine::EngineFactory>,
    > = std::collections::BTreeMap::new();
    factories.insert("codex".into(), Arc::new(FakeEngine::new(manual())));
    factories.insert("antigravity".into(), Arc::new(antigravity.clone()));
    let (store, report) = LaneAStore::open(dir.path()).unwrap();
    let settled: Vec<ThreadId> = report
        .settled
        .iter()
        .map(|s| ThreadId::new(s.thread_id.clone()))
        .collect();
    let stall = StallRecorder::open(dir.path()).unwrap();
    let host =
        Host::open_with_factories(opts(dir.path(), 1), Arc::new(store), factories, stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&settled).await.unwrap();

    let mut probe_a = ready_probe("2026.04.01");
    probe_a.auth.email = Some("account-a@example.com".into());
    antigravity.set_probe(Ok(probe_a));
    host.command(refresh("antigravity-switch-0", Some("antigravity")))
        .await
        .unwrap();

    // Start an Antigravity thread under Account A and complete turn 1 so the ACP session stays warm/idle.
    let id = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "r-cur-start".into(),
            client_request_id: "cur-start".into(),
            kind: ThreadKind::User,
            title: Some("Antigravity A to B".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(goat2_contracts::ModelSelection {
                instance_id: "antigravity".into(),
                model: "m1".into(),
                options: None,
            }),
            runtime_mode: None,
            cwd: Some(dir.path().to_string_lossy().into_owned()),
            text: Some("turn 1 as A".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();
    eventually("antigravity turn 1 active", || {
        antigravity.active_turn(&id).is_some()
    })
    .await;
    assert!(antigravity.finish_turn(&id, "reply as A"));
    eventually("antigravity turn 1 idle", || {
        host.store().fold(&id).unwrap().active_run_id.is_none()
    })
    .await;

    let antigravity_starts = || {
        antigravity
            .calls()
            .iter()
            .filter(|c| matches!(c, FakeCall::Start { thread_id, .. } if thread_id == &id))
            .count()
    };
    let antigravity_shutdowns = || {
        antigravity
            .calls()
            .iter()
            .filter(|c| matches!(c, FakeCall::Shutdown { thread_id } if thread_id == &id))
            .count()
    };
    assert_eq!(antigravity_starts(), 1);
    assert_eq!(antigravity_shutdowns(), 0);

    // User clicks Change account -> browser login completes asynchronously with Succeeded (Account B).
    let method: goat2_contracts::ProviderAuthMethod = serde_json::from_value(serde_json::json!({
        "id": "browser", "name": "Sign in in browser", "description": null, "type": "agent"
    }))
    .unwrap();
    antigravity.set_provider_setup(
        Some((vec![method], auth_state("antigravity", "waiting", None))),
        None,
    );
    host.providers()
        .auth_start(&host, "antigravity", Some("browser".into()))
        .await
        .unwrap();

    let mut probe_b = ready_probe("2026.04.01");
    probe_b.auth.email = Some("account-b@example.com".into());
    antigravity.set_probe(Ok(probe_b));
    antigravity
        .auth_updates()
        .unwrap()
        .send(auth_state("antigravity", "succeeded", None))
        .unwrap();

    // The warm Account A process must be shut down and the admission barrier released.
    eventually(
        "antigravity warm session from account A is recycled after account B sign-in",
        || {
            antigravity_shutdowns() == 1
                && !host.providers().is_auth_transition_active("antigravity")
        },
    )
    .await;

    // A follow-up turn on the SAME thread must spawn a fresh ACP process (never reusing A's session).
    host.command(ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "r-cur-2".into(),
        client_request_id: "cur-turn-2".into(),
        thread_id: id.clone(),
        text: "turn 2 as B".into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
    })
    .await
    .unwrap();
    eventually("antigravity turn 2 starts on fresh session", || {
        antigravity_starts() == 2 && antigravity.active_turn(&id).is_some()
    })
    .await;
}
