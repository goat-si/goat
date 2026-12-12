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
