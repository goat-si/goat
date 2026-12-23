use super::*;
use crate::slack::{SlackConfigureRequest, SlackCredentialsUpdate};
use crate::slack_native::web_api::SlackHttp;
use axum::{body::Bytes, http::StatusCode, response::IntoResponse};

async fn serve(router: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    base
}

fn owner() -> SlackCaller {
    SlackCaller {
        owner: true,
        search_ok: true,
        ..Default::default()
    }
}

#[tokio::test]
async fn managed_slack_owner_uses_only_the_chosen_live_grant() {
    let dir = tempfile::tempdir().unwrap();
    let calls = Calls::default();
    let log = calls.clone();
    let base = serve(
        Router::new().fallback(move |uri: Uri, headers: HeaderMap, body: Bytes| {
            let log = log.clone();
            async move {
                let api = uri.path();
                let auth = match api {
                    "/auth.test" | "/search.messages" => "Bearer xoxp-test-beta",
                    _ => "Bearer xoxb-test-T0000BETA",
                };
                let correct = headers
                    .get("authorization")
                    .is_some_and(|value| value == auth);
                log.lock().unwrap().push((api.into(), correct));
                let data: Value = serde_json::from_slice(&body).unwrap_or_default();
                Json(match api {
                    "/conversations.join" if data["channel"] == "C0000BETA" => json!({"ok":true}),
                    "/conversations.open" if data["users"] == "U0000BETA" => {
                        json!({"ok":true,"channel":{"id":"D0000BETA"}})
                    }
                    "/chat.postMessage"
                        if data["channel"] == "D0000BETA" && data["text"] == "hello" =>
                    {
                        json!({"ok":true,"ts":"1700000001.000200"})
                    }
                    "/users.info" => json!({"ok":true,"user":{"id":"U0000BETA","name":"beta"}}),
                    "/conversations.list" => {
                        json!({"ok":true,"channels":[{"id":"C0000BETA","name":"beta"}]})
                    }
                    "/conversations.history" | "/conversations.replies"
                        if uri
                            .query()
                            .unwrap_or_default()
                            .contains("channel=C0000BETA") =>
                    {
                        json!({"ok":true,"messages":[{"text":"beta"}]})
                    }
                    "/auth.test" => json!({"ok":true,"team_id":TEAM_B}),
                    "/search.messages" => {
                        json!({"ok":true,"messages":{"matches":[{"text":"beta"}]}})
                    }
                    _ => json!({"ok":false,"error":"unexpected_request"}),
                })
            }
        }),
    )
    .await;
    let mgr = manager(dir.path()).with_slack_api_base(base);
    let deps = &mgr.supervisor().deps;
    mgr.slack()
        .configure_connection(
            SlackConfigureRequest {
                connection_id: B.into(),
                enabled: true,
                team_id: Some(TEAM_B.into()),
                credentials: Some(SlackCredentialsUpdate {
                    user_token: Some("xoxp-test-beta".into()),
                    ..Default::default()
                }),
                tool_opt_ins: Some(SlackToolOptIns {
                    search: true,
                    ..Default::default()
                }),
                ..Default::default()
            },
            now_ms(),
        )
        .unwrap();
    let caller = owner();
    let run = |path, args| mgr.managed_slack_run_owner(B, &caller, path, args);
    let join = json!({"channelId":"C0000BETA"});
    ensure_slack_lease(deps, A).unwrap();
    assert!(run("slack.join", join.clone()).await.is_err());
    let seq = ensure_slack_lease(deps, B).unwrap();
    assert_eq!(mgr.managed_slack_running().len(), 2);
    assert!(mgr.managed_slack_gate().search);
    assert!(!mgr.managed_slack_gate_for(&target()).search);
    assert!(
        !mgr.managed_slack_gate_for(&Target {
            team_id: TEAM_B.into(),
            ..target()
        })
        .connected
    );
    for denied in [
        SlackCaller::default(),
        SlackCaller {
            lineage_connections: vec![A.into()],
            ..owner()
        },
    ] {
        assert!(
            mgr.managed_slack_run_owner(B, &denied, "slack.join", join.clone())
                .await
                .is_err()
        );
    }
    assert!(
        run(
            "slack.join",
            json!({"connectionId":A,"channelId":"C0000BETA"})
        )
        .await
        .is_err()
    );
    assert!(calls.lock().unwrap().is_empty());
    assert_eq!(run("slack.join", join).await.unwrap()["joined"], true);
    assert_eq!(
        run("slack.send", json!({"userId":"U0000BETA","text":"hello"}))
            .await
            .unwrap()["channelId"],
        "D0000BETA"
    );
    for (path, args) in [
        ("slack.user_lookup", json!({"userId":"U0000BETA"})),
        ("slack.channels_list", json!({})),
        ("slack.history", json!({"channelId":"C0000BETA"})),
        (
            "slack.thread_read",
            json!({"channelId":"C0000BETA","threadTs":"1700000001.000200"}),
        ),
        ("slack.search", json!({"query":"beta"})),
    ] {
        let result = run(path, args).await.unwrap();
        assert!(
            result["untrustedData"].as_str().unwrap().contains("beta"),
            "{path}"
        );
    }
    deps.slack
        .leases()
        .release(B, &deps.holder_id, seq, now_ms())
        .unwrap();
    assert!(run("slack.channels_list", json!({})).await.is_err());
    assert_eq!(
        *calls.lock().unwrap(),
        [
            "/conversations.join",
            "/conversations.open",
            "/chat.postMessage",
            "/users.info",
            "/conversations.list",
            "/conversations.history",
            "/conversations.replies",
            "/auth.test",
            "/search.messages"
        ]
        .map(|p| (p.to_owned(), true))
    );
}

#[tokio::test]
async fn managed_slack_retry_rechecks_the_lease_and_exact_grant_after_rate_limiting() {
    for lose_lease in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let mgr = manager(dir.path());
        let deps = &mgr.supervisor().deps;
        let seq = ensure_slack_lease(deps, A).unwrap();
        let (oauth, slack, holder) = (
            deps.slack_oauth.clone(),
            deps.slack.clone(),
            deps.holder_id.clone(),
        );
        let calls = Arc::new(Mutex::new(0));
        let seen = calls.clone();
        let base = serve(Router::new().fallback(move || {
            let (oauth, seen) = (oauth.clone(), seen.clone());
            let (slack, holder) = (slack.clone(), holder.clone());
            async move {
                let mut n = seen.lock().unwrap();
                *n += 1;
                if *n == 1 {
                    if lose_lease {
                        slack.leases().release(A, &holder, seq, now_ms()).unwrap();
                        slack.leases().acquire(A, &holder, now_ms()).unwrap();
                    } else {
                        let mut bundle = oauth.load(A).unwrap().unwrap();
                        bundle.bot_token = "xoxb-replacement".into();
                        oauth.save(&bundle).unwrap();
                    }
                    return (
                        StatusCode::TOO_MANY_REQUESTS,
                        [("retry-after", "0.001")],
                        Json(json!({"ok":false,"error":"ratelimited"})),
                    )
                        .into_response();
                }
                Json(json!({"ok":true,"channels":[]})).into_response()
            }
        }))
        .await;
        let mgr = mgr.with_slack_api_base(base);
        let err = mgr
            .managed_slack_run_owner(A, &owner(), "slack.channels_list", json!({}))
            .await
            .unwrap_err();
        assert!(err.message.contains("grant"), "{err:?}");
        assert_eq!(*calls.lock().unwrap(), 1);
    }
}

#[tokio::test]
async fn managed_slack_api_checks_the_fence_without_a_limiter() {
    use crate::slack_native::{error::SlackError, token::SecretToken, web_api::ApiCtx};
    let mut ctx = ApiCtx::new(
        Arc::new(SlackHttp::new("http://127.0.0.1").unwrap()),
        Arc::new(SecretToken::new("xoxb-test".into())),
    );
    ctx.fence = Some(Arc::new(|| Err(SlackError::fence("lost lease"))));
    let result = ctx.schedule("auth.test", None, || async { Ok(()) }).await;
    assert!(matches!(result, Err(SlackError::LeaseFence { .. })));
}

#[tokio::test]
async fn managed_slack_upload_checks_the_lease_before_bytes_and_completion() {
    const TICKET: &str = "/files.getUploadURLExternal";
    const BYTES: &str = "/ticket";
    const FINISH: &str = "/files.completeUploadExternal";
    for release_after in [None, Some(TICKET), Some(BYTES)] {
        let dir = tempfile::tempdir().unwrap();
        let mgr = manager(dir.path());
        let deps = &mgr.supervisor().deps;
        let seq = ensure_slack_lease(deps, A).unwrap();
        let calls = Calls::default();
        let (slack, holder, log) = (deps.slack.clone(), deps.holder_id.clone(), calls.clone());
        let handler = move |uri: Uri, headers: HeaderMap, body: Bytes| {
            let (slack, holder, log) = (slack.clone(), holder.clone(), log.clone());
            async move {
                let api = uri.path();
                let correct = if api == BYTES {
                    !headers.contains_key("authorization") && body == "notes"
                } else {
                    headers
                        .get("authorization")
                        .is_some_and(|v| v == "Bearer xoxb-test-T000ALPHA")
                };
                log.lock().unwrap().push((api.into(), correct));
                if release_after == Some(api) {
                    slack.leases().release(A, &holder, seq, now_ms()).unwrap();
                }
                Json(match api {
                    TICKET => json!({
                        "ok": true, "file_id": "F000ALPHA",
                        "upload_url": "https://files.slack.com/ticket"
                    }),
                    BYTES => json!({"ok":true}),
                    FINISH => {
                        let sent: Value = serde_json::from_slice(&body).unwrap();
                        let matches = sent["channel_id"] == "C000ALPHA"
                            && sent["thread_ts"] == "1700000000.000100"
                            && sent["files"][0]["id"] == "F000ALPHA";
                        json!({"ok": matches})
                    }
                    _ => json!({"ok":false,"error":"unexpected_request"}),
                })
            }
        };
        let base = serve(Router::new().fallback(handler)).await;
        let mut http = SlackHttp::new(&base).unwrap();
        http.host_rewrite = Some(base);
        assert!(mgr.supervisor().deps.slack_http.set(Arc::new(http)).is_ok());
        let caller = SlackCaller {
            lineage_connections: vec![A.into()],
            ..Default::default()
        };
        let path = dir.path().join("notes.md");
        std::fs::write(&path, "notes").unwrap();
        let result = mgr
            .managed_slack_run(&target(), &caller, "slack.upload", json!({"path":path}))
            .await;
        let mut expected = vec![(TICKET.into(), true)];
        if release_after != Some(TICKET) {
            expected.push((BYTES.into(), true));
        }
        if release_after.is_some() {
            assert!(result.is_err());
        } else {
            assert_eq!(result.unwrap()["fileId"], "F000ALPHA");
            expected.push((FINISH.into(), true));
        }
        assert_eq!(*calls.lock().unwrap(), expected);
    }
}

#[tokio::test]
async fn managed_slack_linked_installer_cannot_disclose_into_a_public_channel() {
    let dir = tempfile::tempdir().unwrap();
    let router = Router::new().fallback(|uri: Uri| async move {
        Json(match uri.path() {
            "/conversations.members" => json!({"ok":true,"members":["U000ALICE"]}),
            "/conversations.info" => {
                json!({"ok":true,"channel":{"id":"C000ALPHA","name":"general","is_private":false}})
            }
            _ => panic!("unexpected Slack disclosure call"),
        })
    });
    let mgr = manager(dir.path()).with_slack_api_base(serve(router).await);
    ensure_slack_lease(&mgr.supervisor().deps, A).unwrap();
    mgr.slack()
        .save_tool_opt_ins(
            A,
            SlackToolOptIns {
                members: true,
                history: true,
                history_channel_ids: vec!["G0PRIVATE".into()],
                search: false,
            },
            now_ms(),
        )
        .unwrap();
    let caller = owner();
    let t = target();
    let listed = mgr
        .managed_slack_run(&t, &caller, "slack.channels_list", json!({}))
        .await
        .unwrap();
    assert!(
        listed["untrustedData"]
            .as_str()
            .unwrap()
            .contains("general")
    );
    for path in ["slack.history", "slack.members_list", "slack.thread_read"] {
        let err = mgr
            .managed_slack_run(&t, &caller, path, json!({"channelId":"G0PRIVATE"}))
            .await
            .unwrap_err();
        assert_eq!(
            err.code,
            if path == "slack.thread_read" {
                "slack_owner_only"
            } else {
                "slack_disclosure_refused"
            }
        );
    }
}
