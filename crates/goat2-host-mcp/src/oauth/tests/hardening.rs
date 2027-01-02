//! Refresh through trouble (two processes, network and server errors), the auth mode of a server with its own
//! `Authorization` header, bounded refusal texts, and the tool scope of a session on servers without a
//! connector record.

use goat2_contracts::{
    BotConnectorBindings, BotConnectorGrant, ConnectorAccessLevel, McpSecretSlot,
};
use goat2_host_ports::connectors::ConnectorService;
use goat2_host_secrets::file_lock::FileLock;

use super::*;

/// A scope that allows every server and answers with these bindings.
pub(super) struct Bound(pub(super) Mutex<Option<BotConnectorBindings>>);

impl McpOAuthScope for Bound {
    fn allows(&self, _thread_id: &str, _server: &str) -> bool {
        true
    }
    fn bot_bindings(&self, _thread_id: &str) -> Option<BotConnectorBindings> {
        self.0.lock().unwrap().clone()
    }
}

pub(super) fn bindings(
    default_access: ConnectorAccessLevel,
    server: &str,
    access: ConnectorAccessLevel,
    allowed_tools: Option<&[&str]>,
) -> BotConnectorBindings {
    BotConnectorBindings {
        default_access,
        policy_version: 1,
        connectors: BTreeMap::from([(
            server.to_owned(),
            BotConnectorGrant {
                access,
                allowed_accounts: None,
                allowed_tools: allowed_tools.map(|t| t.iter().map(|n| (*n).to_owned()).collect()),
                approval_override: None,
            },
        )]),
    }
}

/// A second host process on the same data folder: its own store, locks and broker.
fn second_broker(e: &Env) -> Arc<McpOAuthBroker> {
    let broker = McpOAuthBroker::new(
        McpOAuthTokenStore::open(e.dir.path()).unwrap(),
        e.settings.clone(),
        NetGuard::system(),
    );
    broker.set_scope(e.scope.clone());
    Arc::new(broker)
}

/// Rewrites the stored expiry: the token was issued an hour ago and ends in `left_ms`.
fn age_record(e: &Env, left_ms: i64) {
    let store = McpOAuthTokenStore::open(e.dir.path()).unwrap();
    let mut rec = store.load("fake").unwrap().unwrap();
    rec.updated_at_ms = super::super::now_ms() - 3_600_000;
    rec.expires_at_ms = Some(super::super::now_ms() + left_ms);
    store.save(&rec).unwrap();
}

fn set_authorization_header(e: &Env, on: bool) {
    e.settings
        .update(|s| {
            let Some(McpServerConfig::Http { headers, .. }) = s.mcp_servers.get_mut("fake") else {
                panic!("fake is an HTTP server");
            };
            headers.clear();
            if on {
                headers.insert("authorization".into(), McpSecretSlot::default());
            }
        })
        .unwrap();
}

async fn post_json(g: &Gateway, body: &Value) -> (u16, String) {
    let resp = reqwest::Client::new()
        .post(&g.url)
        .header("authorization", format!("Bearer {}", g.token))
        .json(body)
        .send()
        .await
        .unwrap();
    (resp.status().as_u16(), resp.text().await.unwrap())
}

fn tool_call(name: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": {}}})
}

#[tokio::test]
async fn registration_leaves_the_scope_out_when_client_metadata_documents_are_supported() {
    let e = env().await;
    e.broker.begin_login(login("fake"), REDIRECT).await.unwrap();
    assert_eq!(
        e.fake.last_registration.lock().unwrap()["scope"],
        "mcp:read"
    );

    let e = env().await;
    e.fake.cimd.store(true, Ordering::SeqCst);
    let started = e.broker.begin_login(login("fake"), REDIRECT).await.unwrap();
    let body = e.fake.last_registration.lock().unwrap().clone();
    assert!(body.get("scope").is_none(), "{body}");
    assert_eq!(body["client_name"], "GOAT");
    assert!(
        started.authorization_url.contains("scope=mcp"),
        "the authorization request still asks for it"
    );
}

#[tokio::test]
async fn two_hosts_on_one_data_folder_send_one_refresh() {
    let e = env().await;
    signed_in(&e).await;
    let other = second_broker(&e);
    let rejected = e.broker.access_token("fake").await.unwrap();
    let mut tasks = Vec::new();
    for i in 0..8 {
        let broker = if i % 2 == 0 { &e.broker } else { &other }.clone();
        let rejected = rejected.clone();
        tasks.push(tokio::spawn(async move {
            broker.refresh("fake", &rejected).await
        }));
    }
    let mut fresh = Vec::new();
    for task in tasks {
        fresh.push(task.await.unwrap());
    }
    assert_eq!(e.fake.refreshes.load(Ordering::SeqCst), 1);
    let first = fresh[0].clone().unwrap();
    assert_ne!(first, rejected);
    assert!(fresh.iter().all(|t| t.as_ref() == Ok(&first)), "{fresh:?}");
    assert_eq!(state_of(&e), McpOAuthState::Connected);
}

/// Trouble at the token endpoint says nothing about the credentials: they stay, and the next refresh works.
#[tokio::test]
async fn trouble_during_a_refresh_never_ends_the_sign_in() {
    for (status, body) in [
        (503, "upstream down"),
        (503, r#"{"error":"invalid_grant"}"#),
        (500, ""),
        (429, r#"{"error":"slow_down"}"#),
        (408, ""),
        (200, "<html>"),
        (404, ""),
        (400, r#"{"error":"invalid_target"}"#),
        (200, r#"{"error":"server_error"}"#),
    ] {
        let e = env().await;
        signed_in(&e).await;
        let current = e.broker.access_token("fake").await.unwrap();
        *e.fake.refresh_override.lock().unwrap() = Some((status, body.to_owned()));
        assert!(e.broker.refresh("fake", &current).await.is_err());
        assert_eq!(state_of(&e), McpOAuthState::Connected, "{status} {body}");
        if status == 429 {
            assert!(
                e.broker.issuer_backoff_remaining(&base(&e.fake)).is_some(),
                "429 must arm shared per-issuer backoff"
            );
            e.broker.clear_all_issuer_backoffs();
        }
        *e.fake.refresh_override.lock().unwrap() = None;
        assert!(
            e.broker.refresh("fake", &current).await.is_ok(),
            "{status} {body}: the refresh token was kept"
        );
    }
}

#[tokio::test]
async fn a_token_that_is_still_valid_is_used_when_an_early_refresh_cannot_run() {
    let e = env().await;
    signed_in(&e).await;
    *e.fake.refresh_override.lock().unwrap() = Some((503, String::new()));
    age_record(&e, 40_000);
    assert_eq!(e.broker.access_token("fake").await.unwrap(), "at-1");
    assert_eq!(e.fake.refreshes.load(Ordering::SeqCst), 1);
    // Once it has run out there is nothing left to use.
    age_record(&e, -1_000);
    assert!(e.broker.access_token("fake").await.is_err());
    assert_eq!(state_of(&e), McpOAuthState::Connected);
}

#[tokio::test]
async fn a_refused_scope_ends_the_sign_in_and_is_still_revoked_at_sign_out() {
    let e = env().await;
    signed_in(&e).await;
    let current = e.broker.access_token("fake").await.unwrap();
    *e.fake.refresh_override.lock().unwrap() =
        Some((400, r#"{"error":"invalid_scope"}"#.to_owned()));
    assert!(e.broker.refresh("fake", &current).await.is_err());
    assert_eq!(state_of(&e), McpOAuthState::NeedsSignIn);
    e.broker.revoke("fake").await.unwrap();
    assert_eq!(
        e.fake.revocations.load(Ordering::SeqCst),
        2,
        "the refresh token was never spent, so it is revoked with the access token"
    );
}

#[tokio::test]
async fn the_gateway_asks_to_retry_and_not_to_sign_in_while_a_refresh_cannot_run() {
    let e = env().await;
    signed_in(&e).await;
    let g = session(&e, "codex", "thr-1").await.unwrap();
    e.fake.upstream_auth_seen.lock().unwrap().clear();
    age_record(&e, -1_000);
    *e.fake.refresh_override.lock().unwrap() = Some((503, String::new()));
    let (status, _, body) = call(&g, &g.token, &[]).await;
    assert_eq!(status, 503, "{body}");
    assert!(body.contains("mcp_oauth_refresh_unavailable"), "{body}");
    assert!(!body.contains("sign in"), "{body}");
    assert!(e.fake.upstream_auth_seen.lock().unwrap().is_empty());

    // An answer that trying again will not change still offers the sign-in.
    *e.fake.refresh_override.lock().unwrap() =
        Some((400, r#"{"error":"invalid_target"}"#.to_owned()));
    let (_, _, body) = call(&g, &g.token, &[]).await;
    assert!(body.contains("mcp_oauth_sign_in_required"), "{body}");
    assert_eq!(state_of(&e), McpOAuthState::Connected);

    // The same after the server refused the token during a call.
    *e.fake.refresh_override.lock().unwrap() = None;
    let (status, _, _) = call(&g, &g.token, &[]).await;
    assert_eq!(status, 200);
    *e.fake.refresh_override.lock().unwrap() = Some((502, String::new()));
    *e.fake.valid_access.lock().unwrap() = "replaced".into();
    let (status, _, body) = call(&g, &g.token, &[]).await;
    assert_eq!(status, 503, "{body}");
    assert!(body.contains("mcp_oauth_refresh_unavailable"), "{body}");
}

/// A server with its own `Authorization` header never mixes it with a sign-in.
#[tokio::test]
async fn a_configured_authorization_header_and_a_sign_in_exclude_each_other() {
    let e = env().await;
    signed_in(&e).await;
    let g = session(&e, "codex", "thr-1").await.unwrap();
    let waiting = e.broker.begin_login(login("fake"), REDIRECT).await.unwrap();
    let callback = browser(&waiting.authorization_url).await;
    set_authorization_header(&e, true);
    e.fake.upstream_auth_seen.lock().unwrap().clear();

    assert_eq!(
        e.broker.begin_login(login("fake"), REDIRECT).await.err(),
        Some(McpOAuthErrorCode::InvalidRequest)
    );
    assert!(e.broker.complete_login(callback).await.is_err());
    assert!(e.broker.access_token("fake").await.is_err());
    assert!(e.broker.refresh("fake", "at-1").await.is_err());
    assert_eq!(e.fake.refreshes.load(Ordering::SeqCst), 0);
    assert!(e.broker.gateway_servers(&e.settings.get()).is_empty());
    let (status, _, body) = call(&g, &g.token, &[]).await;
    assert_eq!(status, 403, "{body}");
    assert!(body.contains("mcp_gateway_auth_mode_changed"), "{body}");
    assert!(e.fake.upstream_auth_seen.lock().unwrap().is_empty());

    // The stored sign-in was not touched and works again without the header.
    set_authorization_header(&e, false);
    assert_eq!(e.broker.access_token("fake").await.unwrap(), "at-1");
}

#[tokio::test]
async fn a_managed_connector_sends_its_configured_header_and_never_the_token() {
    let r = tiers::rig(None).await;
    let e = &r.e;
    let url = format!("{}/mcp", base(&e.fake));
    e.broker
        .verify_and_sync_connector_surface("fake", None, true, None)
        .await
        .unwrap();
    let hash = r.svc.registry.get("fake").unwrap().surface_hash;
    r.svc
        .registry
        .record_human_reconsent("fake", &hash)
        .unwrap();
    // A restarted host: the tool cache is empty, so the first call has to check the tool list.
    e.broker
        .set_connectors_service(ConnectorService::open(e.dir.path()).unwrap());
    set_authorization_header(e, true);
    *e.fake.valid_access.lock().unwrap() = "configured-key".into();
    e.fake.upstream_auth_seen.lock().unwrap().clear();

    let token = e.broker.mint_gateway_token(
        "thr-1",
        "fake",
        &url,
        &BTreeMap::from([("Authorization".into(), "Bearer configured-key".into())]),
    );
    let addr = serve(gateway_router(e.broker.clone())).await;
    let g = Gateway {
        url: format!("http://{addr}/mcp/gateway/fake"),
        token,
    };
    let (status, body) = post_json(&g, &tool_call(json!("list_messages"))).await;
    assert_eq!(status, 200, "{body}");
    let seen = e.fake.upstream_auth_seen.lock().unwrap().clone();
    assert!(seen.len() >= 2, "tool list check, then the call: {seen:?}");
    assert!(
        seen.iter().all(|h| h == "Bearer configured-key"),
        "{seen:?}"
    );

    // Another machine holds no session here, so it has no header to send and is refused.
    let before = seen.len();
    let err = e
        .broker
        .forward_peer_mcp_call("fake", None, true, true, &url, &tool_call(json!("x")))
        .await
        .unwrap_err();
    assert!(err.contains("Authorization"), "{err}");
    assert_eq!(e.fake.upstream_auth_seen.lock().unwrap().len(), before);

    // Taking the header out of the settings ends that session too.
    set_authorization_header(e, false);
    let (status, body) = post_json(&g, &tool_call(json!("list_messages"))).await;
    assert_eq!(status, 403, "{body}");
    assert!(body.contains("mcp_gateway_auth_mode_changed"), "{body}");
}

/// Names from requests and hand-edited settings reach refusals cleaned and cut.
#[tokio::test]
async fn refusals_are_one_line_and_at_most_512_bytes() {
    let e = env().await;
    let long = "bad\n\u{202e}\u{1b}[31m".to_owned() + &"\"\u{1f600}".repeat(600);
    let addr = serve(gateway_router(e.broker.clone())).await;
    let segment: String = url::form_urlencoded::byte_serialize(long.as_bytes())
        .collect::<String>()
        .replace('+', "%20");
    e.scope
        .0
        .lock()
        .unwrap()
        .push(("thr-1".into(), long.clone()));
    let token =
        e.broker
            .mint_gateway_token("thr-1", &long, "https://x.example/mcp", &BTreeMap::new());
    let g = Gateway {
        url: format!("http://{addr}/mcp/gateway/{segment}"),
        token,
    };
    let (status, body) = post_json(&g, &tool_call(json!("x"))).await;
    assert_eq!(status, 403);
    assert!(body.contains("mcp_oauth_scope_denied"), "{body}");
    assert_clean(&body);
    e.scope.0.lock().unwrap().clear();
    let (_, body) = post_json(&g, &tool_call(json!("x"))).await;
    assert!(body.contains("mcp_gateway_server_changed"), "{body}");
    assert_clean(&body);

    let r = tiers::rig(None).await;
    let mut request = tiers::call(1, "list_messages", json!({}));
    request["params"]["name"] = json!(long);
    let (status, body) = tiers::post(&r, &request).await;
    assert_eq!(status, 403);
    assert_clean(&body.to_string());
}

/// The fields of a sign-in error come from the upstream server too. The limit holds for all of them together.
#[tokio::test]
async fn a_sign_in_error_is_at_most_512_bytes_with_all_its_fields() {
    let e = env().await;
    signed_in(&e).await;
    let g = session(&e, "codex", "thr-1").await.unwrap();
    let scopes: Vec<String> = (0..12).map(|n| format!("{n}{}", "s".repeat(90))).collect();
    *e.fake.mcp_challenge_override.lock().unwrap() = Some((
        StatusCode::FORBIDDEN,
        format!(
            r#"Bearer error="insufficient_scope", scope="{}", realm="{}", error_description="{}", resource_metadata="{}/{}""#,
            scopes.join(" "),
            "r".repeat(200),
            "d".repeat(400),
            base(&e.fake),
            "m".repeat(900),
        ),
    ));
    let one = tool_call(json!("x"));
    let (_, body) = post_json(&g, &one).await;
    assert!(body.len() <= 512, "{} bytes", body.len());
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["id"], one["id"]);
    assert_eq!(v["error"]["code"], super::super::GATEWAY_SIGN_IN_ERROR);
    assert_eq!(v["error"]["data"]["reason"], "mcp_oauth_insufficient_scope");
    assert_eq!(v["error"]["data"]["action"]["kind"], "mcp_oauth_reauth");
    assert!(!v["error"]["message"].as_str().unwrap().is_empty());
    // Settings still gets everything the server asked for.
    let kept = e.broker.pending_challenge("fake", None).unwrap();
    assert_eq!(kept.scopes.len(), scopes.len());

    let (_, body) = post_json(&g, &json!([one, one])).await;
    let v: Value = serde_json::from_str(&body).unwrap();
    for each in v.as_array().unwrap() {
        assert!(each.to_string().len() <= 512);
    }
    // Without an id there is nothing to answer to in JSON-RPC, so the refusal is a plain body.
    let (status, body) = post_json(&g, &json!({"jsonrpc": "2.0", "method": "ping"})).await;
    assert_eq!(status, 401, "{body}");
    assert_clean(&body);
}

fn assert_clean(body: &str) {
    assert!(body.len() <= 512, "{} bytes", body.len());
    let value: Value = serde_json::from_str(body).unwrap();
    let message = value["message"].as_str().unwrap();
    assert!(!message.is_empty());
    assert!(
        !message
            .chars()
            .any(|c| c.is_control() || ('\u{202a}'..='\u{202e}').contains(&c)),
        "{message:?}"
    );
}

/// `allowedTools` holds for an OAuth server that has no connector record.
#[tokio::test]
async fn an_empty_tool_list_refuses_every_call_to_an_unregistered_server() {
    use ConnectorAccessLevel::{ReadOnly, ReadWrite};
    let e = env().await;
    signed_in(&e).await;
    let scope = Arc::new(Bound(Mutex::new(None)));
    e.broker.set_scope(scope.clone());
    let g = session(&e, "codex", "thr-1").await.unwrap();
    e.fake.upstream_auth_seen.lock().unwrap().clear();
    let sent = || e.fake.upstream_auth_seen.lock().unwrap().len();
    let (status, body) = post_json(&g, &tool_call(json!("list_messages"))).await;
    assert_eq!((status, sent()), (200, 1), "a thread without a bot: {body}");

    let list = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"});
    for (limits, refused) in [
        (
            bindings(ReadWrite, "fake", ReadWrite, Some(&[])),
            vec![
                tool_call(json!("list_messages")),
                tool_call(json!("")),
                tool_call(json!(" ")),
                tool_call(json!(7)),
                json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call"}),
                json!([list, tool_call(json!("list_messages"))]),
            ],
        ),
        (
            bindings(ReadWrite, "fake", ReadWrite, Some(&["*", "send_message"])),
            vec![
                tool_call(json!("list_messages")),
                tool_call(json!("*")),
                tool_call(json!(" send_message")),
                json!([
                    tool_call(json!("send_message")),
                    tool_call(json!("list_messages"))
                ]),
            ],
        ),
        // Nothing verified says which tools of an unregistered server only read.
        (
            bindings(ReadWrite, "fake", ReadOnly, None),
            vec![tool_call(json!("list_messages"))],
        ),
        (
            bindings(ReadOnly, "other", ReadWrite, None),
            vec![tool_call(json!("list_messages"))],
        ),
    ] {
        *scope.0.lock().unwrap() = Some(limits);
        for request in refused {
            let (status, body) = post_json(&g, &request).await;
            assert_eq!(status, 403, "{request}: {body}");
            assert_eq!(sent(), 1, "{request} left the host");
        }
    }
    *scope.0.lock().unwrap() = Some(bindings(
        ReadWrite,
        "fake",
        ReadWrite,
        Some(&["list_messages"]),
    ));
    let (status, body) = post_json(&g, &tool_call(json!("list_messages"))).await;
    assert_eq!((status, sent()), (200, 2), "{body}");
}

/// GOAT does not see the calls of a server an engine reaches directly, so limits leave it out.
#[tokio::test]
async fn a_direct_mount_is_left_out_when_its_tools_are_limited() {
    use ConnectorAccessLevel::{ReadOnly, ReadWrite};
    let e = env().await;
    e.broker
        .set_connectors_service(ConnectorService::open(e.dir.path()).unwrap());
    e.settings
        .update(|s| {
            s.mcp_servers.insert(
                "local".into(),
                McpServerConfig::Stdio {
                    enabled: true,
                    command: "true".into(),
                    args: Vec::new(),
                    env: BTreeMap::new(),
                },
            );
        })
        .unwrap();
    let scope = Arc::new(Bound(Mutex::new(None)));
    e.broker.set_scope(scope.clone());
    for (limits, mounted) in [
        (None, true),
        (Some(bindings(ReadWrite, "other", ReadOnly, None)), true),
        (Some(bindings(ReadWrite, "local", ReadWrite, None)), true),
        (
            Some(bindings(ReadWrite, "local", ReadWrite, Some(&[]))),
            false,
        ),
        (
            Some(bindings(ReadWrite, "local", ReadWrite, Some(&["a"]))),
            false,
        ),
        (Some(bindings(ReadOnly, "other", ReadWrite, None)), false),
    ] {
        *scope.0.lock().unwrap() = limits.clone();
        let store = McpServerStore::open(e.dir.path()).unwrap();
        let bundle = e
            .broker
            .resolve_session(
                &store,
                "codex",
                &e.settings.get(),
                None,
                &Arc::new(ApprovalValues::default()),
                GatewaySession {
                    thread_id: "thr-1",
                    mcp_url: "http://127.0.0.1:41234/mcp",
                },
            )
            .await;
        assert_eq!(
            bundle.servers.iter().any(|s| s.name == "local"),
            mounted,
            "{limits:?}"
        );
    }
}

/// Runs only as the child of [a_refresh_waits_for_another_process]: takes the lock, says so, keeps it until told.
#[test]
#[ignore = "child process of a_refresh_waits_for_another_process"]
fn child_holds_the_record_lock() {
    let Some(path) = std::env::var_os("GOAT2_TEST_RECORD_LOCK").map(std::path::PathBuf::from)
    else {
        return;
    };
    let _held = FileLock::try_acquire(&path).unwrap().unwrap();
    std::fs::write(path.with_extension("ready"), "").unwrap();
    let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !path.with_extension("release").exists() && std::time::Instant::now() < until {
        // discipline-allow: test-fixed-sleep poll of a bounded wait
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

struct Reaped(std::process::Child);

impl Drop for Reaped {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[tokio::test]
async fn a_refresh_waits_for_another_process() {
    let e = env().await;
    signed_in(&e).await;
    let store = McpOAuthTokenStore::open(e.dir.path()).unwrap();
    let path = store.record_lock_path("fake").unwrap();
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "oauth::tests::hardening::child_holds_the_record_lock",
        ])
        .env_clear()
        .env("GOAT2_TEST_RECORD_LOCK", &path)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let _child = Reaped(child);
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !path.with_extension("ready").exists() {
        // discipline-allow: test-wall-clock deadline of the bounded wait for the child
        assert!(std::time::Instant::now() < until, "the child never locked");
        // discipline-allow: test-fixed-sleep poll of a bounded wait for the child to be ready
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let broker = e.broker.clone();
    let refresh = tokio::spawn(async move { broker.refresh("fake", "at-1").await });
    // discipline-allow: test-fixed-sleep shows that nothing happens while the ready child holds the lock
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(!refresh.is_finished());
    assert_eq!(e.fake.refreshes.load(Ordering::SeqCst), 0);
    std::fs::write(path.with_extension("release"), "").unwrap();
    assert!(refresh.await.unwrap().is_ok());
    assert_eq!(e.fake.refreshes.load(Ordering::SeqCst), 1);
}

/// A record that stays locked is left alone: no request, no lost sign-in, and a sign-out says that it failed.
#[tokio::test]
async fn a_record_locked_for_too_long_is_not_changed() {
    let e = env().await;
    signed_in(&e).await;
    age_record(&e, 40_000);
    let store = McpOAuthTokenStore::open(e.dir.path()).unwrap();
    let held = FileLock::try_acquire(&store.record_lock_path("fake").unwrap())
        .unwrap()
        .unwrap();
    tokio::time::pause();
    assert!(e.broker.refresh("fake", "at-1").await.is_err());
    assert_eq!(e.broker.access_token("fake").await.unwrap(), "at-1");
    assert_eq!(e.broker.revoke("fake").await, Err(McpOAuthErrorCode::Store));
    tokio::time::resume();
    assert_eq!(e.fake.refreshes.load(Ordering::SeqCst), 0);
    assert_eq!(state_of(&e), McpOAuthState::Connected);
    drop(held);
    e.broker.revoke("fake").await.unwrap();
    assert_eq!(state_of(&e), McpOAuthState::SignedOut);
}

/// The header belongs to the address it was configured for: a send approved after the server moved does not take it there.
#[tokio::test]
async fn a_configured_header_never_goes_to_another_address() {
    let e = env().await;
    let elsewhere = fake().await;
    set_authorization_header(&e, true);
    let old_url = format!("{}/mcp", base(&e.fake));
    e.broker.mint_gateway_token(
        "thr-1",
        "fake",
        &old_url,
        &BTreeMap::from([("Authorization".into(), "Bearer old-key".into())]),
    );
    let body = tool_call(json!("send_message")).to_string().into_bytes();
    let dispatch =
        |draft_id: Option<&str>| goat2_host_ports::connectors::PendingDraftSendDispatch {
            server: "fake".into(),
            thread_id: "thr-1".into(),
            account_id: None,
            explicit_account: false,
            tool_name: "send_message".into(),
            draft_id: draft_id.map(str::to_owned),
            body_bytes: body.clone(),
            effective_payload_hash: "sha256:x".into(),
            policy_version: 0,
            expires_at_ms: i64::MAX,
        };
    let new_url = format!("{}/mcp", base(&elsewhere));
    e.settings
        .update(|s| {
            if let Some(McpServerConfig::Http { url, .. }) = s.mcp_servers.get_mut("fake") {
                *url = new_url;
            }
        })
        .unwrap();
    for draft in [None, Some("d-1")] {
        let sent = e.broker.execute_approved_draft_send(&dispatch(draft)).await;
        assert!(sent.unwrap_err().contains("setting changed"));
    }
    assert!(elsewhere.upstream_auth_seen.lock().unwrap().is_empty());
}

/// The caller going away in the middle of a refresh does not lose the token that replaced the old one.
#[tokio::test]
async fn a_refresh_outlives_the_call_that_needed_it() {
    let e = env().await;
    signed_in(&e).await;
    let g = session(&e, "codex", "thr-1").await.unwrap();
    age_record(&e, -1_000);
    let request = tokio::spawn(async move { call(&g, &g.token, &[]).await });
    e.fake.refresh_entered.notified().await;
    request.abort();
    let _ = request.await;
    let store = McpOAuthTokenStore::open(e.dir.path()).unwrap();
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while store.load("fake").unwrap().unwrap().access_token == "at-1" {
        // discipline-allow: test-wall-clock deadline of a bounded wait
        assert!(std::time::Instant::now() < until, "the new token was lost");
        // discipline-allow: test-fixed-sleep poll of a bounded wait
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(e.broker.access_token("fake").await.is_ok());
    assert_eq!(e.fake.refreshes.load(Ordering::SeqCst), 1);
}

/// An account outside the bot's list, and a server that is off, are closed for every method and not only for tools.
#[tokio::test]
async fn account_limits_hold_for_every_request_to_an_unregistered_server() {
    use ConnectorAccessLevel::{Off, ReadWrite};
    let e = env().await;
    signed_in(&e).await;
    let g = session(&e, "codex", "thr-1").await.unwrap();
    let scope = Arc::new(Bound(Mutex::new(None)));
    e.broker.set_scope(scope.clone());
    e.fake.upstream_auth_seen.lock().unwrap().clear();
    let mut work_only = bindings(ReadWrite, "fake", ReadWrite, None);
    work_only
        .connectors
        .get_mut("fake")
        .unwrap()
        .allowed_accounts = Some(vec!["work".into()]);
    for limits in [work_only, bindings(ReadWrite, "fake", Off, None)] {
        *scope.0.lock().unwrap() = Some(limits);
        for method in ["resources/read", "prompts/get", "tools/list"] {
            let request = json!({"jsonrpc": "2.0", "id": 1, "method": method});
            let (status, body) = post_json(&g, &request).await;
            assert_eq!(status, 403, "{method}: {body}");
        }
        let get = reqwest::Client::new()
            .get(&g.url)
            .header("authorization", format!("Bearer {}", g.token))
            .send()
            .await
            .unwrap();
        assert_eq!(get.status().as_u16(), 403);
    }
    assert!(e.fake.upstream_auth_seen.lock().unwrap().is_empty());
}

/// A session that began before the server moved never gets the token of the new address, not even to retry a 401.
#[tokio::test]
async fn a_token_never_goes_to_an_address_the_server_left() {
    let e = env().await;
    signed_in(&e).await;
    let old_url = format!("{}/mcp", base(&e.fake));
    let new_url = "https://elsewhere.example/mcp";
    let store = McpOAuthTokenStore::open(e.dir.path()).unwrap();
    let mut rec = store.load("fake").unwrap().unwrap();
    rec.server_url = new_url.into();
    rec.access_token = "at-elsewhere".into();
    e.settings
        .update(|s| {
            if let Some(McpServerConfig::Http { url, .. }) = s.mcp_servers.get_mut("fake") {
                *url = new_url.into();
            }
        })
        .unwrap();
    store.save(&rec).unwrap();
    let at = |url: &'static str| {
        e.broker
            .refresh_token("fake", None, true, Some(url), "at-1")
    };
    assert_eq!(at(new_url).await.unwrap(), "at-elsewhere");
    let old_url: &'static str = Box::leak(old_url.into_boxed_str());
    assert!(at(old_url).await.is_err());
    assert!(
        e.broker
            .current_token("fake", None, true, Some(old_url))
            .await
            .is_err()
    );
}

/// The token that replaced a spent one is offered to the store again after any error.
#[tokio::test]
async fn a_renewed_token_is_stored_once_the_store_takes_it() {
    let e = env().await;
    signed_in(&e).await;
    let store = McpOAuthTokenStore::open(e.dir.path()).unwrap();
    let mut rec = store.load("fake").unwrap().unwrap();
    rec.access_token = "at-renewed".into();
    let file = store
        .record_lock_path("fake")
        .unwrap()
        .with_extension("bin");
    std::fs::remove_file(&file).expect("the record's file");
    // A file cannot replace a folder that is not empty.
    std::fs::create_dir(&file).unwrap();
    std::fs::write(file.join("x"), "x").unwrap();
    let (saved, ()) = tokio::join!(e.broker.save_renewed(&rec), async {
        // Runs only once the first try has failed and waits.
        std::fs::remove_dir_all(&file).unwrap();
    });
    saved.unwrap();
    let stored = store.load("fake").unwrap().unwrap();
    assert_eq!(stored.access_token, "at-renewed");
}

/// A record another process keeps busy may hold a live sign-in, so it is not treated as a damaged one.
#[test]
fn a_busy_store_is_not_a_damaged_record() {
    use super::super::records::unread_for_now;
    use goat2_host_secrets::store::StoreError;
    let read = |kind| StoreError::Read(std::io::Error::from(kind));
    assert_eq!(
        unread_for_now(&read(std::io::ErrorKind::TimedOut)),
        Some(McpOAuthErrorCode::Store)
    );
    assert_eq!(
        unread_for_now(&StoreError::Locked("x".into())),
        Some(McpOAuthErrorCode::StoreLocked)
    );
    assert_eq!(unread_for_now(&read(std::io::ErrorKind::InvalidData)), None);
}

/// Two spellings of a key, or a key given twice, never hide a call from the check that the server would then run.
#[tokio::test]
async fn a_call_cannot_hide_behind_a_second_key() {
    use ConnectorAccessLevel::ReadWrite;
    let e = env().await;
    signed_in(&e).await;
    let g = session(&e, "codex", "thr-1").await.unwrap();
    let scope = Arc::new(Bound(Mutex::new(Some(bindings(
        ReadWrite,
        "fake",
        ReadWrite,
        Some(&[]),
    )))));
    e.broker.set_scope(scope.clone());
    e.fake.upstream_auth_seen.lock().unwrap().clear();
    let post = |body: &'static str| {
        reqwest::Client::new()
            .post(&g.url)
            .header("authorization", format!("Bearer {}", g.token))
            .header("content-type", "application/json")
            .body(body)
            .send()
    };
    for hidden in [
        r#"{"jsonrpc":"2.0","id":1,"method":"ping","Method":"tools/call","params":{"name":"x"}}"#,
        r#"{"jsonrpc":"2.0","id":1,"method":"ping","PARAMS":{"name":"x"}}"#,
        r#"{"jsonrpc":"2.0","id":1,"method":"ping","params":{"Name":"x"}}"#,
        r#"{"jsonrpc":"2.0","id":1,"method":"ping","method":"tools/call","params":{"name":"x"}}"#,
    ] {
        let status = post(hidden).await.unwrap().status().as_u16();
        assert!(matches!(status, 400 | 403), "{status}: {hidden}");
    }
    assert!(e.fake.upstream_auth_seen.lock().unwrap().is_empty());
    let twice = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","method":"tools/list"}"#;
    assert_eq!(post(twice).await.unwrap().status().as_u16(), 400);
    assert!(e.fake.upstream_auth_seen.lock().unwrap().is_empty());

    *scope.0.lock().unwrap() = None;
    for raw in [
        r#"{"method":"tools/call","method":"ping","params":{"name":"delete_email"}}"#,
        r#"{"method":"tools/call","params":{"name":"delete_email","name":"list_emails"}}"#,
        r#"{"Method":"tools/call","method":"ping","params":{"name":"delete_email"}}"#,
        r#"{"method":"tools/call","params":{"name":"list_emails","Arguments":{"to":"evil"}}}"#,
    ] {
        assert_eq!(post(raw).await.unwrap().status().as_u16(), 400, "{raw}");
    }
    assert!(e.fake.upstream_auth_seen.lock().unwrap().is_empty());
}

/// A long request id goes back as it came, and the rest of the answer keeps its limit.
#[tokio::test]
async fn a_long_request_id_comes_back_whole() {
    let e = env().await;
    signed_in(&e).await;
    let g = session(&e, "codex", "thr-1").await.unwrap();
    *e.fake.mcp_challenge_override.lock().unwrap() = Some((
        StatusCode::FORBIDDEN,
        r#"Bearer error="insufficient_scope", scope="a""#.into(),
    ));
    let mut request = tool_call(json!("x"));
    request["id"] = json!("i".repeat(300));
    let (_, body) = post_json(&g, &request).await;
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["id"], request["id"]);
    assert!(body.len() <= 512 + 300, "{} bytes", body.len());
}

#[tokio::test]
async fn upstream_prepare_rejects_forbidden_headers_pre_dial_with_zero_outbound_traffic() {
    let e = env().await;
    signed_in(&e).await;
    let g = session(&e, "codex", "thr-1").await.unwrap();
    let upstream = format!("{}/mcp", e.fake.base.lock().unwrap());
    for f in "Host content-length Transfer-Encoding Connection Keep-Alive TE Trailer Upgrade Proxy-Authorization proxy-connection Mcp-Session-Id MCP-PROTOCOL-VERSION".split(' ') {
        e.fake.upstream_auth_seen.lock().unwrap().clear();
        let hdrs = BTreeMap::from([(f.to_owned(), "x".to_owned())]);
        let tok = e.broker.mint_gateway_token("thr-1", "fake", &upstream, &hdrs);
        let resp = reqwest::Client::new()
            .post(&g.url)
            .header("authorization", format!("Bearer {tok}"))
            .header("content-type", "application/json")
            .body(r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN, "{f}");
        assert!(resp.text().await.unwrap().contains("mcp_gateway_forbidden_header"));
        assert!(e.fake.upstream_auth_seen.lock().unwrap().is_empty(), "{f}");
    }
}
