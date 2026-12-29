//! How Aside's one registered goat2 MCP server acts as the Aside thread that calls (on by default): whole host, real
//! HTTP /mcp, a client token as Aside has it. Each call names its turn with the id GOAT gave that turn.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

#[path = "mcp_aside_thread_bridge/concurrent.rs"]
mod concurrent;
#[path = "mcp_aside_thread_bridge/listing.rs"]
mod listing;
#[path = "mcp_aside_thread_bridge/rig.rs"]
mod rig;
#[path = "mcp_aside_thread_bridge/turns.rs"]
mod turns;

use goat2_contracts::{ClientFrame, ContentStreamKind, InputMode, ItemId, ThreadId};
use goat2_host::api::{AsideTurnMatch, McpGrant, McpHost, WsHost};
use goat2_host::auth::{
    ClientTokenGrant, ClientTokenMode, SCOPE_ORCHESTRATION_OPERATE, SCOPE_ORCHESTRATION_READ,
};
use goat2_host_mcp_dispatch::McpSurface;
use rig::{Rig, agent_token, eventually, report};
use serde_json::{Value, json};

fn grant_of(surface: &McpSurface, client: &ClientTokenGrant, goat_turn: &str) -> McpGrant {
    match surface.aside_turn_grant(client, goat_turn) {
        AsideTurnMatch::Thread(grant) => *grant,
        other => panic!("not the thread's grant: {other:?}"),
    }
}

#[tokio::test]
async fn on_by_default_and_turning_off_persists_false_until_re_enabled() {
    let rig = Rig::new().await;
    let (token, _) = rig.token(ClientTokenMode::FullAccess, None);
    let saved_value = || {
        rig.host
            .provider_registry()
            .instance("aside")
            .unwrap()
            .config
            .get("shareActiveThreadMcp")
            .cloned()
    };
    assert_eq!(saved_value(), None, "key starts unset");

    // What Settings shows before the key is ever saved.
    let _list = rig.host.watch_providers();
    let shown = |on: bool| {
        let entry = rig
            .host
            .current_providers()
            .and_then(|list| list.into_iter().find(|e| e.driver == "aside"));
        entry.is_some_and(|entry| {
            let named = entry.config.iter().any(|key| key == "shareActiveThreadMcp");
            (entry.share_active_thread_mcp, named) == (on, on)
        })
    };
    eventually("unset is shown as on", || shown(true)).await;

    // Default-on issues a goatTurn id and lets calls carrying that goatTurn act as the thread.
    let worker = rig.worker("default-on").await;
    let id = rig.goat_turn(&worker);
    let ok = rig
        .call_in(&token, &id, "thread.report_result", report("default-on"))
        .await;
    assert_eq!(ok["status"], "ok", "{ok}");
    assert_eq!(rig.reported(&worker).as_deref(), Some("default-on"));

    // Turning off via Settings persists "false", stops sharing immediately, and new turns get no goatTurn.
    rig.share(Some("false")).await;
    assert_eq!(saved_value().as_deref(), Some("false"));
    eventually("false is shown as off", || shown(false)).await;
    rig.is_outside_with(&token, Some(&id), &[], "saved as false")
        .await;
    let second = rig.start("aside", "saved-off").await;
    assert_eq!(rig.aside.goat_turn(&second), None);
    rig.is_outside(&token, "saved as false without goatTurn")
        .await;

    // Turning back on via Settings persists "true" and re-enables sharing for calls carrying goatTurn.
    rig.share(Some("true")).await;
    assert_eq!(saved_value().as_deref(), Some("true"));
    eventually("true is shown as on", || shown(true)).await;
    let ok = rig
        .call_in(&token, &id, "thread.report_result", report("re-enabled"))
        .await;
    assert_eq!(ok["status"], "ok", "{ok}");
    assert_eq!(rig.reported(&worker).as_deref(), Some("re-enabled"));
    rig.finish(&second).await;
    rig.finish(&worker).await;
}

#[tokio::test]
async fn default_on_without_goat_turn_stays_outside_client() {
    let rig = Rig::new().await;
    let (token, _) = rig.token(ClientTokenMode::FullAccess, None);
    assert_eq!(
        rig.host
            .provider_registry()
            .instance("aside")
            .unwrap()
            .config
            .get("shareActiveThreadMcp"),
        None,
        "key starts unset (default-on)"
    );

    let worker = rig.worker("default-on-no-id").await;
    let id = rig.goat_turn(&worker);
    // Even with shareActiveThreadMcp ON by default, omitting goatTurn never gets thread permissions.
    rig.is_outside(&token, "default-on call omitting goatTurn")
        .await;
    assert_eq!(rig.reported(&worker), None);

    // Passing the running turn's goatTurn acts as that thread.
    let ok = rig
        .call_in(
            &token,
            &id,
            "thread.report_result",
            report("with-goat-turn"),
        )
        .await;
    assert_eq!(ok["status"], "ok", "{ok}");
    assert_eq!(rig.reported(&worker).as_deref(), Some("with-goat-turn"));
    rig.finish(&worker).await;
}

#[tokio::test]
async fn legacy_null_toggle_off_persists_false_and_stops_sharing() {
    let rig = Rig::new().await;
    let (token, _) = rig.token(ClientTokenMode::FullAccess, None);
    let saved_value = || {
        rig.host
            .provider_registry()
            .instance("aside")
            .unwrap()
            .config
            .get("shareActiveThreadMcp")
            .cloned()
    };
    let _list = rig.host.watch_providers();
    let shown = |on: bool| {
        let entry = rig
            .host
            .current_providers()
            .and_then(|list| list.into_iter().find(|e| e.driver == "aside"));
        entry.is_some_and(|entry| {
            let named = entry.config.iter().any(|key| key == "shareActiveThreadMcp");
            (entry.share_active_thread_mcp, named) == (on, on)
        })
    };

    let worker = rig.worker("legacy-null").await;
    let id = rig.goat_turn(&worker);
    let ok = rig
        .call_in(&token, &id, "thread.report_result", report("before-null"))
        .await;
    assert_eq!(ok["status"], "ok", "{ok}");
    assert_eq!(rig.reported(&worker).as_deref(), Some("before-null"));

    // Older Web/Home clients (e.g. v0.1.2-nightly.20261229.1) send null when toggling off.
    rig.share(None).await;
    assert_eq!(saved_value().as_deref(), Some("false"));
    eventually("legacy null is shown as off", || shown(false)).await;
    rig.is_outside_with(&token, Some(&id), &[], "legacy null toggle-off")
        .await;
    let while_off = rig.start("aside", "after-legacy-null").await;
    assert_eq!(rig.aside.goat_turn(&while_off), None);

    // Turning back on with "true" re-enables sharing.
    rig.share(Some("true")).await;
    assert_eq!(saved_value().as_deref(), Some("true"));
    eventually("re-enabled after legacy null", || shown(true)).await;
    let ok = rig
        .call_in(
            &token,
            &id,
            "thread.report_result",
            report("after-re-enable"),
        )
        .await;
    assert_eq!(ok["status"], "ok", "{ok}");
    assert_eq!(rig.reported(&worker).as_deref(), Some("after-re-enable"));
    rig.finish(&while_off).await;
    rig.finish(&worker).await;
}

#[tokio::test]
async fn a_call_that_names_its_turn_is_the_thread_until_the_turn_ends() {
    let rig = Rig::new().await;
    let (token, _) = rig.token(ClientTokenMode::FullAccess, None);
    rig.is_outside(&token, "no turn runs").await;
    let thread = rig.start("aside", "on").await;
    let id = rig.goat_turn(&thread);
    let listed = rig.call_in(&token, &id, "provider.list", json!({})).await;
    assert_eq!(listed["status"], "ok", "{listed}");
    let task = json!({
        "task": "look",
        "target": { "providerInstanceId": "codex", "model": "test-model" },
        "clientRequestId": "child-1",
    });
    let child = rig.call_in(&token, &id, "task.create", task).await;
    assert_eq!(child["status"], "ok", "{child}");
    let child = ThreadId::from(child["value"]["childThreadId"].as_str().unwrap());
    let card = rig.host.store().card(&child).unwrap();
    assert_eq!(card.parent.expect("a child").thread_id, thread);
    let read = json!({ "taskId": child });
    let read = rig.call_in(&token, &id, "task.read", read).await;
    assert_eq!(read["status"], "ok", "{read}");

    rig.finish(&thread).await;
    rig.is_no_turn(&token, json!(id), "the turn ended").await;
    rig.is_outside(&token, "names no turn").await;
}

#[tokio::test]
async fn an_aside_worker_reports_its_own_result() {
    let rig = Rig::new().await;
    let (token, _) = rig.token(ClientTokenMode::FullAccess, None);
    rig.share(Some("true")).await;
    let worker = rig.worker("reports").await;
    let id = rig.goat_turn(&worker);
    let args = report("from Aside");
    let ok = rig.call_in(&token, &id, "thread.report_result", args).await;
    assert_eq!(ok["status"], "ok", "{ok}");
    assert_eq!(rig.reported(&worker).as_deref(), Some("from Aside"));
}

#[tokio::test]
async fn weaker_tokens_proxied_requests_and_other_engines_are_never_upgraded() {
    let rig = Rig::new().await;
    rig.share(Some("true")).await;
    let (full, _) = rig.token(ClientTokenMode::FullAccess, None);
    let codex = rig.start("codex", "codex").await;
    assert_eq!(rig.codex.goat_turn(&codex), None, "only Aside gets an id");

    let worker = rig.worker("aside").await;
    let id = rig.goat_turn(&worker);
    for mode in [
        ClientTokenMode::ReadOnly,
        ClientTokenMode::ApprovalRequired,
        ClientTokenMode::Auto,
    ] {
        let (token, _) = rig.token(mode, None);
        rig.is_outside_with(&token, Some(&id), &[], mode.as_str())
            .await;
    }
    let narrow = Some(vec![
        SCOPE_ORCHESTRATION_READ.to_owned(),
        SCOPE_ORCHESTRATION_OPERATE.to_owned(),
    ]);
    let (narrow, _) = rig.token(ClientTokenMode::FullAccess, narrow);
    rig.is_outside_with(&narrow, Some(&id), &[], "narrowed by scope")
        .await;
    for header in [
        ("x-forwarded-for", "203.0.113.9"),
        ("forwarded", "for=203.0.113.9"),
        ("via", "1.1 proxy"),
    ] {
        rig.is_outside_with(&full, Some(&id), &[header], header.0)
            .await;
    }
    assert_eq!(rig.reported(&worker), None);
    // A request that names another host never gets as far as a tool.
    let elsewhere = rig
        .http
        .post(&rig.url)
        .bearer_auth(&full)
        .header("accept", "application/json, text/event-stream")
        .header("host", "goat.example.com")
        .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }))
        .send()
        .await
        .unwrap();
    assert_eq!(elsewhere.status().as_u16(), 403);
    let local = rig
        .call_in(&full, &id, "thread.report_result", report("local"))
        .await;
    assert_eq!(local["status"], "ok", "{local}");
}

/// Aside sends the same bytes for every conversation, so the output of one turn says nothing about who is calling.
#[tokio::test]
async fn a_silent_turn_never_gets_the_grant_of_the_turn_with_output() {
    let rig = Rig::new().await;
    let (token, _) = rig.token(ClientTokenMode::FullAccess, None);
    rig.share(Some("true")).await;
    let talking = rig.worker("talking").await;
    let silent = rig.worker("silent").await;
    let kind = ContentStreamKind::AssistantText;
    assert!(
        rig.aside
            .content_delta(&talking, ItemId::from("text-1"), kind, "Looking")
    );
    // Several calls that name no turn, because the output reaches the host a moment after the engine sent it.
    for _ in 0..50 {
        let args = report("from the silent turn");
        let answer = rig.call(&token, "thread.report_result", args).await;
        assert_eq!(rig.reported(&talking), None, "the talking turn got it");
        assert_eq!(
            answer["error"]["reason"], "thread_credential_required",
            "{answer}"
        );
        // discipline-allow: test-fixed-sleep spaces 50 negative checks; no fake child or deadline under test
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let args = report("named");
    let id = rig.goat_turn(&silent);
    let ok = rig.call_in(&token, &id, "thread.report_result", args).await;
    assert_eq!(ok["status"], "ok", "{ok}");
    assert_eq!(rig.reported(&silent).as_deref(), Some("named"));
    assert_eq!(rig.reported(&talking), None);
}

/// A person's own Aside conversation uses the same server and token as the turn GOAT runs.
#[tokio::test]
async fn an_aside_conversation_outside_goat_never_gets_the_grant_of_a_running_turn() {
    let rig = Rig::new().await;
    let (token, _) = rig.token(ClientTokenMode::FullAccess, None);
    rig.share(Some("true")).await;
    let worker = rig.worker("inside").await;
    rig.is_outside(&token, "one turn runs").await;
    assert_eq!(rig.reported(&worker), None);
}

/// A code cell holds its grant for longer than one request.
#[tokio::test]
async fn a_kept_grant_ends_with_the_turn_the_token_and_the_setting() {
    let rig = Rig::new().await;
    let (token, token_id) = rig.token(ClientTokenMode::FullAccess, None);
    rig.share(Some("true")).await;
    let surface = McpSurface(rig.host.clone());
    let client = rig.host.client_tokens().verify(&token).unwrap();
    let reason = async |grant| surface.caller(grant).await.map_err(|e| e.reason);

    let thread = rig.start("aside", "kept").await;
    let kept = grant_of(&surface, &client, &rig.goat_turn(&thread));
    assert_eq!(reason(&kept).await.unwrap().thread_id, thread);
    rig.share(Some("false")).await;
    assert_eq!(
        reason(&kept).await.unwrap_err(),
        "thread_credential_required"
    );
    rig.share(Some("true")).await;
    assert!(reason(&kept).await.is_ok());

    // The next turn of the same process is not the one the grant was for.
    rig.finish(&thread).await;
    rig.say(&thread, "again", InputMode::Followup).await;
    rig.runs(&thread).await;
    assert_eq!(reason(&kept).await.unwrap_err(), "no_active_run");

    let next = grant_of(&surface, &client, &rig.goat_turn(&thread));
    assert!(reason(&next).await.is_ok());
    assert!(rig.host.client_tokens().revoke(&token_id).unwrap());
    assert_eq!(reason(&next).await.unwrap_err(), "token_revoked");
}

#[tokio::test]
async fn only_a_person_turns_it_on() {
    let rig = Rig::new().await;
    let (token, _) = rig.token(ClientTokenMode::FullAccess, None);
    let set = |value: bool, key: &str| json!({ "instanceId": "aside", "shareActiveThreadMcp": value, "clientRequestId": key });
    let refused = rig.call(&token, "provider.update", set(true, "a")).await;
    assert_eq!(
        refused["error"]["reason"], "thread_credential_required",
        "{refused}"
    );

    let saved = || {
        rig.host
            .provider_registry()
            .instance("aside")
            .unwrap()
            .config
            .get("shareActiveThreadMcp")
            .cloned()
    };
    assert_eq!(saved(), None);

    // An agent in full access can turn it off; that persists "false" and stays off (does not revert to default-on).
    let thread = rig.start("codex", "agent").await;
    let agent = agent_token(&rig.codex, &thread);
    let off = rig.call(&agent, "provider.update", set(false, "c")).await;
    assert_eq!(off["value"]["shareActiveThreadMcp"], false, "{off}");
    assert_eq!(saved().as_deref(), Some("false"));

    // Confirm sharing actually stopped and stays off during an active Aside turn (no goatTurn issued).
    let aside_off = rig.start("aside", "after-off").await;
    assert_eq!(rig.aside.goat_turn(&aside_off), None);
    rig.is_outside(&token, "turned off via provider.update")
        .await;

    // Turning it back on through provider.update still asks a person, in full access too, and leaves "false" intact.
    let asked = rig.call(&agent, "provider.update", set(true, "b")).await;
    assert_eq!(asked["status"], "needs_human", "{asked}");
    assert_eq!(saved().as_deref(), Some("false"));
    rig.is_outside(&token, "still off while awaiting approval")
        .await;
    rig.finish(&aside_off).await;

    // Turning it back on via Settings persists "true" and re-enables goatTurn sharing for new turns.
    rig.share(Some("true")).await;
    assert_eq!(saved().as_deref(), Some("true"));
    let aside_on = rig.start("aside", "after-on").await;
    let id = rig.goat_turn(&aside_on);
    let listed = rig
        .call_in(
            &token,
            &id,
            "task.create",
            json!({
                "task": "after-re-enable",
                "target": { "providerInstanceId": "codex", "model": "test-model" },
                "clientRequestId": "re-enabled-child",
            }),
        )
        .await;
    assert_eq!(listed["status"], "ok", "{listed}");
    rig.finish(&aside_on).await;
}

#[tokio::test]
async fn a_stopped_or_crashed_turn_ends_it_too() {
    let rig = Rig::new().await;
    let (token, _) = rig.token(ClientTokenMode::FullAccess, None);
    rig.share(Some("true")).await;

    let crashed = rig.worker("crash").await;
    let id = rig.goat_turn(&crashed);
    assert!(rig.aside.crash(&crashed, "gone"));
    eventually("the run failed", || rig.active_run(&crashed).is_none()).await;
    rig.is_no_turn(&token, json!(id), "the engine crashed")
        .await;

    let stopped = rig.worker("stop").await;
    let id = rig.goat_turn(&stopped);
    rig.host
        .command(ClientFrame::StopThread {
            req_id: "r".into(),
            client_request_id: "stop".into(),
            thread_id: stopped.clone(),
            expected_run_id: None,
            machine: None,
        })
        .await
        .unwrap();
    eventually("the run stopped", || rig.active_run(&stopped).is_none()).await;
    rig.is_no_turn(&token, json!(id), "a late call after Stop")
        .await;
    assert_eq!(rig.reported(&stopped), None);
}

#[tokio::test]
async fn outside_client_provider_list_succeeds_while_preserving_thread_and_scope_boundaries() {
    let rig = Rig::new().await;
    let (full, _) = rig.token(ClientTokenMode::FullAccess, None);
    let (readonly, _) = rig.token(ClientTokenMode::ReadOnly, None);
    let (no_read_scope, _) = rig.token(
        ClientTokenMode::ReadOnly,
        Some(vec![goat2_host::auth::SCOPE_DIAGNOSTICS_READ.to_owned()]),
    );

    // Outside clients with orchestration.read succeed without an active thread (full + read-only + compact + search + allHosts).
    for (label, token, expected_mode) in [
        ("full-access", &full, json!("full-access")),
        ("read-only", &readonly, Value::Null),
    ] {
        let listed = rig.call(token, "provider.list", json!({})).await;
        assert_eq!(listed["status"], "ok", "{label}: {listed}");
        assert_eq!(
            listed["value"]["parentThreadId"],
            Value::Null,
            "{label}: {listed}"
        );
        assert_eq!(
            listed["value"]["inheritedProviderInstanceId"],
            Value::Null,
            "{label}: {listed}"
        );
        assert_eq!(
            listed["value"]["inheritedModel"],
            Value::Null,
            "{label}: {listed}"
        );
        assert_eq!(
            listed["value"]["runtimeMode"], expected_mode,
            "{label}: {listed}"
        );
        assert_eq!(
            listed["value"]["interactionMode"], "default",
            "{label}: {listed}"
        );
        let providers = listed["value"]["providers"]
            .as_array()
            .expect("providers array");
        assert!(
            providers.iter().any(|p| p["providerInstanceId"] == "codex"),
            "{label}: expected codex in {listed}"
        );

        let compact = rig
            .call(token, "provider.list", json!({ "compact": true }))
            .await;
        assert_eq!(compact["status"], "ok", "{label} compact: {compact}");
        assert_eq!(compact["value"]["compact"], true, "{label}: {compact}");
        assert!(
            compact["value"]
                .get("inheritedProviderInstanceId")
                .is_none(),
            "{label}: {compact}"
        );
    }

    let searched = rig
        .call(&full, "provider.list", json!({ "search": "codex" }))
        .await;
    assert_eq!(searched["status"], "ok", "{searched}");

    let all_hosts = rig
        .call(&full, "provider.list", json!({ "allHosts": true }))
        .await;
    assert_eq!(all_hosts["status"], "ok", "{all_hosts}");
    assert!(
        all_hosts["value"]["machines"]
            .as_array()
            .is_some_and(|m| !m.is_empty()),
        "{all_hosts}"
    );

    // Scope boundary preserved: a token lacking orchestration.read is still denied.
    let denied = rig.call(&no_read_scope, "provider.list", json!({})).await;
    assert_eq!(denied["status"], "error", "{denied}");
    assert_eq!(denied["error"]["reason"], "capability_denied", "{denied}");

    // Thread-scoped behavior preserved when a valid goatTurn IS present (and invalid goatTurn still rejected).
    let worker = rig.worker("aside-provider-list").await;
    let id = rig.goat_turn(&worker);
    let in_thread = rig.call_in(&full, &id, "provider.list", json!({})).await;
    assert_eq!(in_thread["status"], "ok", "{in_thread}");
    assert_eq!(
        in_thread["value"]["parentThreadId"],
        worker.as_str(),
        "{in_thread}"
    );
    assert_eq!(
        in_thread["value"]["inheritedProviderInstanceId"], "aside",
        "{in_thread}"
    );
    let codex_row = in_thread["value"]["providers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["providerInstanceId"] == "codex")
        .expect("codex row");
    assert_eq!(
        codex_row["canRunChildTask"], false,
        "worker thread must keep worker constraint: {codex_row}"
    );

    let bad = rig
        .call_in(
            &full,
            "goat-turn-00000000000000000000000000000000",
            "provider.list",
            json!({}),
        )
        .await;
    assert_eq!(bad["error"]["reason"], "goat_turn_invalid", "{bad}");

    rig.finish(&worker).await;
}
