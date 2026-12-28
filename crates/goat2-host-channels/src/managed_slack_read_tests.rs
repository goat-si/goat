use super::*;
use crate::slack::tools::SlackCaller;
use crate::slack_agent::Target;
use axum::{
    Json, Router,
    http::{HeaderMap, Uri},
};
use goat2_contracts::SlackToolOptIns;
use serde_json::json;

fn target() -> Target {
    Target {
        connection_id: A.into(),
        team_id: TEAM_A.into(),
        channel_id: "C000ALPHA".into(),
        user_id: "U000ALICE".into(),
        message_ts: "1700000000.000100".into(),
        is_dm: false,
        inbound_thread_ts: None,
        conversation_thread_ts: Some("1700000000.000100".into()),
    }
}

type Calls = Arc<Mutex<Vec<(String, bool)>>>;

async fn fake_slack(on_members: impl Fn() + Send + Sync + Clone + 'static) -> (String, Calls) {
    let calls = Calls::default();
    let log = calls.clone();
    let router = Router::new().fallback(
        move |uri: Uri, headers: HeaderMap, body: axum::body::Bytes| {
            let log = log.clone();
            let on_members = on_members.clone();
            async move {
                let correct = headers
                    .get("authorization")
                    .is_some_and(|h| h == "Bearer xoxb-test-T000ALPHA");
                log.lock().unwrap().push((uri.path().to_owned(), correct));
                let data: Value = if body.is_empty() {
                    Value::Null
                } else {
                    serde_json::from_slice(&body).unwrap()
                };
                Json(match uri.path() {
                    "/chat.postMessage"
                        if data["channel"] == "C000ALPHA"
                            && data["thread_ts"] == "1700000000.000100"
                            && data["text"] == "done" =>
                    {
                        json!({"ok":true,"ts":"1700000001.000200"})
                    }
                    "/reactions.add"
                        if data["channel"] == "C000ALPHA"
                            && data["timestamp"] == "1700000000.000100"
                            && data["name"] == "eyes" =>
                    {
                        json!({"ok":true})
                    }
                    "/conversations.replies"
                        if uri
                            .query()
                            .unwrap_or_default()
                            .contains("ts=1700000000.000100") =>
                    {
                        json!({"ok":true,"messages":[{"text":"only the root"}]})
                    }
                    "/conversations.members"
                        if uri.query().unwrap_or("").contains("channel=C000ALPHA") =>
                    {
                        on_members();
                        json!({"ok":true,"members":["U000ALICE"]})
                    }
                    "/users.list" => {
                        json!({"ok":true,"members":[{"id":"U000ALICE","name":"alice"}]})
                    }
                    _ => json!({"ok":false,"error":"unexpected_request"}),
                })
            }
        },
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (base, calls)
}

#[tokio::test]
async fn managed_slack_members_require_local_lease_opt_in_and_matching_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let (base, calls) = fake_slack(|| {}).await;
    let mgr = manager(dir.path()).with_slack_api_base(base);
    let deps = &mgr.supervisor().deps;
    let caller = SlackCaller {
        lineage_connections: vec![A.into()],
        ..Default::default()
    };
    let target = target();
    let read = |args| mgr.managed_slack_run(&target, &caller, "slack.members_list", args);
    assert!(!mgr.managed_slack_gate().connected);
    assert!(read(json!({})).await.is_err());
    let seq = ensure_slack_lease(deps, A).unwrap();
    ensure_slack_lease(deps, B).unwrap();
    assert!(mgr.managed_slack_gate().connected);
    let members = SlackToolOptIns {
        members: true,
        ..Default::default()
    };
    mgr.slack()
        .save_tool_opt_ins(B, members.clone(), now_ms())
        .unwrap();
    let off = read(json!({})).await.unwrap_err();
    assert_eq!(off.code, "slack_members_opt_in_required");
    assert!(off.message.contains("Settings"));
    mgr.slack().save_tool_opt_ins(A, members, now_ms()).unwrap();
    assert!(read(json!({"connectionId":B})).await.is_err());
    let wrong = Target {
        team_id: TEAM_B.into(),
        ..target.clone()
    };
    assert!(
        mgr.managed_slack_run(&wrong, &caller, "slack.members_list", json!({}))
            .await
            .is_err()
    );
    let mut bundle = mgr.slack_oauth().load(A).unwrap().unwrap();
    bundle.team_id = TEAM_B.into();
    mgr.slack_oauth().save(&bundle).unwrap();
    assert!(read(json!({})).await.is_err());
    bundle.team_id = TEAM_A.into();
    mgr.slack_oauth().save(&bundle).unwrap();
    assert!(calls.lock().unwrap().is_empty());
    let result = read(json!({"connectionId":A})).await.unwrap();
    assert!(result["untrustedData"].as_str().unwrap().contains("alice"));
    assert_eq!(
        *calls.lock().unwrap(),
        [
            ("/conversations.members".into(), true),
            ("/users.list".into(), true)
        ]
    );
    mgr.slack()
        .update_routing(A, Some(false), None, None, None, None, None, now_ms())
        .unwrap();
    assert!(read(json!({})).await.is_err());
    mgr.slack()
        .update_routing(A, Some(true), None, None, None, None, None, now_ms())
        .unwrap();
    mgr.slack()
        .leases()
        .release(A, &deps.holder_id, seq, now_ms())
        .unwrap();
    mgr.slack()
        .leases()
        .acquire(A, "other-host", now_ms())
        .unwrap();
    assert!(read(json!({})).await.is_err());
    assert_eq!(calls.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn managed_slack_fences_follow_up_requests_when_the_lease_is_lost() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = manager(dir.path());
    let deps = &mgr.supervisor().deps;
    let seq = ensure_slack_lease(deps, A).unwrap();
    let (slack, holder) = (deps.slack.clone(), deps.holder_id.clone());
    let (base, calls) = fake_slack(move || {
        slack.leases().release(A, &holder, seq, now_ms()).unwrap();
    })
    .await;
    let mgr = mgr.with_slack_api_base(base);
    mgr.slack()
        .save_tool_opt_ins(
            A,
            SlackToolOptIns {
                members: true,
                ..Default::default()
            },
            now_ms(),
        )
        .unwrap();
    let caller = SlackCaller {
        lineage_connections: vec![A.into()],
        ..Default::default()
    };
    let result = mgr
        .managed_slack_run(&target(), &caller, "slack.members_list", json!({}))
        .await;
    assert!(result.is_err());
    assert_eq!(
        *calls.lock().unwrap(),
        [("/conversations.members".into(), true)]
    );
}

#[tokio::test]
async fn managed_slack_shared_conversation_binds_actions_even_for_a_linked_installer() {
    let dir = tempfile::tempdir().unwrap();
    let (base, calls) = fake_slack(|| {}).await;
    let mgr = manager(dir.path()).with_slack_api_base(base);
    ensure_slack_lease(&mgr.supervisor().deps, A).unwrap();
    let caller = SlackCaller {
        owner: true,
        search_ok: true,
        lineage_connections: vec![A.into()],
        ..Default::default()
    };
    let deps = &mgr.supervisor().deps;
    let ev = crate::slack::SlackInboundEvent {
        connection_id: A.into(),
        holder_machine_id: deps.holder_id.clone(),
        lease_seq: ensure_slack_lease(deps, A).unwrap(),
        event_id: Some("EvRoot".into()),
        client_msg_id: None,
        team_id: TEAM_A.into(),
        team_name: None,
        channel_id: "C000ALPHA".into(),
        channel_name: None,
        user_id: "U000ALICE".into(),
        user_name: None,
        is_direct_message: false,
        bot_id: None,
        app_id: None,
        thread_ts: None,
        message_ts: "1700000000.000100".into(),
        reply_broadcast: false,
        text: "demo".into(),
        requested_runtime_mode: None,
    };
    mgr.slack()
        .auth()
        .link_user(A, TEAM_A, "U000ALICE", "owner", now_ms())
        .unwrap();
    let crate::slack::SlackIngestOutcome::Accepted(input) =
        mgr.slack().admit_event(ev, now_ms()).unwrap()
    else {
        panic!("missing root")
    };
    let target = crate::slack::tools::accepted_target(&input.input_source).unwrap();
    let run = |path, args| mgr.managed_slack_run(&target, &caller, path, args);
    for (path, args) in [
        ("slack.send", json!({"channelId":"C0000BETA","text":"no"})),
        ("slack.join", json!({"channelId":"C0000BETA"})),
        ("slack.reply", json!({"connectionId":B,"text":"no"})),
        ("slack.search", json!({"query":"no"})),
        ("slack.upload", json!({"path":"relative.txt"})),
    ] {
        assert!(run(path, args).await.is_err(), "{path}");
    }
    assert!(calls.lock().unwrap().is_empty());
    let thread = run("slack.thread_read", json!({})).await.unwrap();
    assert!(
        thread["untrustedData"]
            .as_str()
            .unwrap()
            .contains("only the root")
    );
    let reply = run("slack.reply", json!({"text":"done"})).await.unwrap();
    assert_eq!(reply["ts"], "1700000001.000200");
    let reaction = run("slack.react", json!({"name":"eyes"})).await.unwrap();
    assert_eq!(reaction["changed"], true);
    assert_eq!(
        *calls.lock().unwrap(),
        [
            ("/conversations.replies".into(), true),
            ("/chat.postMessage".into(), true),
            ("/reactions.add".into(), true)
        ]
    );
}

#[tokio::test]
async fn managed_slack_expired_local_lease_cannot_be_reacquired_by_a_read() {
    let dir = tempfile::tempdir().unwrap();
    let (base, calls) = fake_slack(|| {}).await;
    let mgr = manager(dir.path()).with_slack_api_base(base);
    let deps = &mgr.supervisor().deps;
    let expired = mgr
        .slack()
        .leases()
        .acquire_with_ttl(A, &deps.holder_id, 1, 1)
        .unwrap();
    deps.leases
        .lock()
        .unwrap()
        .slack
        .insert(A.to_owned(), expired.lease_seq);
    assert!(!mgr.managed_slack_gate().connected);
    let caller = SlackCaller {
        lineage_connections: vec![A.into()],
        ..Default::default()
    };
    assert!(
        mgr.managed_slack_run(&target(), &caller, "slack.thread_read", json!({}))
            .await
            .is_err()
    );
    assert!(calls.lock().unwrap().is_empty());
}

#[path = "managed_slack_action_tests.rs"]
mod actions;

#[tokio::test]
async fn managed_slack_rechecks_live_channel_and_sender_before_tool_requests() {
    use goat2_contracts::{SlackAuthMode, SlackChannelScope};
    let dir = tempfile::tempdir().unwrap();
    let (base, calls) = fake_slack(|| {}).await;
    let mgr = manager(dir.path()).with_slack_api_base(base);
    ensure_slack_lease(&mgr.supervisor().deps, A).unwrap();
    let t = target();
    for (auth, scope) in [
        (SlackAuthMode::Workspace, SlackChannelScope::Listed),
        (SlackAuthMode::Linked, SlackChannelScope::All),
    ] {
        mgr.slack()
            .update_routing(
                A,
                None,
                Some(auth),
                None,
                Some(scope),
                Some(vec!["COTHER001".into()]),
                None,
                now_ms(),
            )
            .unwrap();
        for (path, args) in [
            ("slack.reply", json!({"text":"done"})),
            ("slack.thread_read", json!({})),
            ("slack.upload", json!({"path":"relative.txt"})),
        ] {
            let err = mgr
                .managed_slack_run(&t, &SlackCaller::default(), path, args)
                .await
                .unwrap_err();
            assert_eq!(err.code, "slack_source_denied");
        }
        assert!(!mgr.managed_slack_gate_for(&t).connected);
    }
    assert!(calls.lock().unwrap().is_empty());
}
