use super::*;
use std::path::Path;

#[cfg(unix)]
use axum::extract::Path as AxumPath;
use axum::http::Request;
use goat2_contracts::{BotProfile, MachineRef};
#[cfg(unix)]
use goat2_host_kit::auth::CreateClientTokenRequest;
#[cfg(unix)]
use tokio::net::TcpListener;
use tower_service::Service;

use crate::api::{Command, CommandReply, WsHost};
use crate::http_guard::{HttpGuard, HttpGuardConfig};

const DIAGNOSTICS: &str = "/api/providers/aside/diagnostics?instanceId=aside";

struct StubHost {
    data_dir: PathBuf,
    store: Arc<dyn goat2_host_store::ThreadStore>,
    tokens: ClientTokenStore,
}

impl StubHost {
    fn open(data_dir: &Path) -> Arc<dyn WsHost> {
        let (store, _) = goat2_host_store::LaneAStore::open(data_dir).expect("store");
        Arc::new(Self {
            data_dir: data_dir.to_path_buf(),
            store: Arc::new(store),
            tokens: ClientTokenStore::new(data_dir),
        })
    }
}

#[async_trait::async_trait]
impl WsHost for StubHost {
    crate::empty_status_feeds!();
    fn watch_settings(&self) -> tokio::sync::watch::Receiver<goat2_contracts::HostSettings> {
        tokio::sync::watch::channel(goat2_contracts::HostSettings::default()).1
    }
    fn client_tokens(&self) -> Option<&ClientTokenStore> {
        Some(&self.tokens)
    }
    fn ui_token(&self) -> String {
        "ui-tok".into()
    }
    fn store(&self) -> Arc<dyn goat2_host_store::ThreadStore> {
        self.store.clone()
    }
    fn bots(&self) -> Vec<BotProfile> {
        Vec::new()
    }
    crate::empty_thread_feeds!();
    crate::no_running_items!();
    fn files_internal_dir(&self) -> Option<PathBuf> {
        Some(self.data_dir.clone())
    }
    fn this_machine(&self) -> Option<MachineRef> {
        Some(MachineRef {
            node_id: "local-node".into(),
            name: "Local".into(),
        })
    }
    async fn command(&self, _: Command) -> CommandReply {
        unreachable!()
    }
}

#[cfg(unix)]
async fn serve_mock_aside(app: Router) -> (String, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}"), task)
}

#[cfg(unix)]
fn fake_aside_cli(dir: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join("fake-aside-http");
    std::fs::write(
        &path,
        r#"#!/bin/sh
case "$1 $2" in
  "account list")
    echo '{"currentAccountId":0,"accounts":[{"id":0,"name":"Team","email":"secret@example.com","subscriptionPlan":"pro","hasSession":true,"profileBindings":[{"profileId":"prof-a","profilePath":"/Users/secret/path"}]}]}'
    ;;
  "host list")
    echo '{"defaultHost":"local","hosts":[{"id":"local","deviceName":"My Mac","online":true,"remoteControlEnabled":true,"isLocal":true}]}'
    ;;
  "host profiles")
    echo '{"host":"local","profiles":[{"profileId":"prof-a","label":"Default","connected":true}]}'
    ;;
  *) exit 1 ;;
esac
"#,
    )
    .expect("write cli");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    path
}

fn request(method: &str, uri: &str, signed_in: bool, body: &'static str) -> Request<Body> {
    let mut request = Request::builder().method(method).uri(uri);
    if signed_in {
        request = request.header("authorization", "Bearer ui-tok");
    }
    let request = request.header("content-type", "application/json");
    request.body(Body::from(body)).expect("req")
}

async fn call_app(app: &mut Router, req: Request<Body>) -> (StatusCode, HeaderMap, Value) {
    let resp = app.call(req).await.expect("service");
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
        .await
        .expect("bytes");
    let json = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, headers, json)
}

fn window_router(dir: &Path) -> Router {
    let guard = HttpGuard::new(HttpGuardConfig::for_server(Some(4000)));
    router(
        StubHost::open(dir),
        dir.to_path_buf(),
        "ui-tok".to_owned(),
        guard,
    )
}

/// An entry that is listed says nothing about the key while the account is not known, as the page would call it connected.
#[test]
fn a_state_needs_the_account_and_a_revoked_key_asks_for_a_new_one_at_once() {
    let dir = tempfile::tempdir().expect("tempdir");
    let tokens = ClientTokenStore::new(dir.path());
    let state = |account| tools_state(json!("connected"), account, Some(&tokens));
    let key = tokens.create_aside_key(Some("u0")).expect("key");
    assert!(tokens.sign_in(&key.token).is_some());
    assert_eq!(
        (state(Some("u0")), state(None)),
        (json!("connected"), Value::Null)
    );
    assert!(tokens.revoke(&key.summary.id).expect("revoked"));
    assert_eq!(
        (state(Some("u0")), state(Some("u1"))),
        (json!("key_refused"), json!("connected"))
    );
    assert_eq!(state(None), Value::Null);
}

#[tokio::test]
async fn a_token_and_a_word_are_no_account_of_the_cli() {
    let mut cfg = AsideAcpConfig::from_env();
    (cfg.api_token, cfg.account) = (Some("token".into()), Some("work".into()));
    let (one, two) = (
        key_account(&cfg, "one").await,
        key_account(&cfg, "two").await,
    );
    assert!(one.is_some() && one != two && !goat_tools::has_wrong_account(&cfg));
    cfg.api_token = None;
    assert!(goat_tools::has_wrong_account(&cfg) && key_account(&cfg, "one").await.is_none());
    // The number is known without the CLI, which is not there.
    cfg.aside_bin = "no-such-aside".into();
    for (name, sent) in [("u1:profile", "u1:profile"), ("U1", "1"), (" 1 ", "1")] {
        cfg.account = Some(name.into());
        assert!(!goat_tools::has_wrong_account(&cfg));
        assert_eq!(cfg.account_selector(), Some(sent));
        assert_eq!(goat_tools::account_id(&cfg).await.as_deref(), Some("u1"));
    }
}

#[tokio::test]
async fn rejects_unauthenticated_requests_and_sets_no_store_headers() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut app = window_router(dir.path());
    let req = request("GET", DIAGNOSTICS, false, "");
    let (status, headers, body) = call_app(&mut app, req).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(headers["cache-control"], "no-store");
    assert_eq!(body["error"]["code"], "unauthorized");

    let revoke_req = request(
        "POST",
        PATH_REVOKE_GRANT,
        false,
        r#"{"path":"/Users/a/repo"}"#,
    );
    let (status, _, _) = call_app(&mut app, revoke_req).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let revoke_app_req = request(
        "POST",
        PATH_REVOKE_APP_GRANT,
        false,
        r#"{"grantId":"app-grant-1"}"#,
    );
    let (status, headers, _) = call_app(&mut app, revoke_app_req).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(headers["cache-control"], "no-store");
}

#[cfg(unix)]
#[tokio::test]
async fn diagnostics_and_revoke_flow_strips_secrets_and_validates_traversal() {
    const AGENT_UUID: &str = "550e8400-e29b-41d4-a716-446655440000";
    let dir = tempfile::tempdir().expect("tempdir");
    let cli = fake_aside_cli(dir.path());
    let revoked_calls: Arc<tokio::sync::Mutex<Vec<(String, Value)>>> = Arc::default();
    let state_calls = Arc::clone(&revoked_calls);

    let mock_aside = Router::new()
        .route(
            "/remote/hosts",
            get(|| async {
                axum::Json(json!({
                    "hosts": [{ "id": "host-1", "deviceName": "Studio", "online": true, "remoteControlEnabled": true }]
                }))
            }),
        )
        .route(
            "/remote/hosts/{host_id}/trpc/{procedure}",
            post(
                move |AxumPath((_host, proc_name)): AxumPath<(String, String)>,
                      axum::Json(payload): axum::Json<Value>| {
                    let state_calls = Arc::clone(&state_calls);
                    async move {
                        match proc_name.as_str() {
                            "agents.list" => axum::Json(json!({
                                "result": [{ "id": AGENT_UUID, "isActive": true }]
                            })),
                            "settings.listFolderGrants" => {
                                state_calls.lock().await.push((proc_name, payload));
                                axum::Json(json!({
                                    "result": [{ "id": "g1", "path": "/Users/dev/project", "scope": "read-write" }]
                                }))
                            }
                            "settings.listAppGrants" => {
                                state_calls.lock().await.push((proc_name, payload));
                                axum::Json(json!({
                                    "result": [{ "id": "ag1", "appName": "Terminal", "bundleId": "com.apple.Terminal", "scope": "control" }]
                                }))
                            }
                            "settings.revokeFolderGrant" | "settings.revokeAppGrant" => {
                                state_calls.lock().await.push((proc_name, payload));
                                axum::Json(json!({ "result": { "removed": true } }))
                            }
                            _ => axum::Json(json!({ "error": "unexpected" })),
                        }
                    }
                },
            ),
        );
    let (api_url, server) = serve_mock_aside(mock_aside).await;

    let token = "aside_live_secret_token_554433";
    std::fs::write(
        dir.path().join("provider-instances.json"),
        serde_json::to_vec(&json!([{
            "instanceId": "aside",
            "driver": "aside",
            "enabled": true,
            "config": { "apiUrl": api_url, "asideAccount": "u0", "asideProfile": "prof-a", "asideHost": "host-1" },
            "secretConfig": ["apiToken"],
            "environment": ["ASIDE_BIN"]
        },
        { "instanceId": "here", "driver": "aside", "enabled": true, "config": {}, "environment": ["ASIDE_BIN"] },
        { "instanceId": "second", "driver": "aside", "enabled": true, "config": { "asideAccount": "u1" }, "environment": ["ASIDE_BIN"] }]))
        .expect("json"),
    )
    .expect("write instances");
    std::fs::write(
        dir.path().join("provider-secrets.json"),
        serde_json::to_vec(&json!({
            "aside": { "__config__:apiToken": token, "ASIDE_BIN": cli.to_string_lossy() },
            "here": { "ASIDE_BIN": cli.to_string_lossy() },
            "second": { "ASIDE_BIN": cli.to_string_lossy() }
        }))
        .expect("json"),
    )
    .expect("write secrets");

    let mut app = window_router(dir.path());

    let diag_req = request("GET", DIAGNOSTICS, true, "");
    let (status, headers, body) = call_app(&mut app, diag_req).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["cache-control"], "no-store");
    let body_text = body.to_string();
    for secret in [token, "secret@example.com", "/Users/secret/path"] {
        assert!(!body_text.contains(secret), "{secret} leaked: {body_text}");
    }
    assert_eq!(body["diagnostics"]["config"]["hasApiToken"], true);
    assert_eq!(body["diagnostics"]["config"]["account"], "u0");
    assert_eq!(body["diagnostics"]["grantsAvailable"], true);
    assert_eq!(body["diagnostics"]["remoteAgentId"], AGENT_UUID);
    assert_eq!(
        body["diagnostics"]["folderGrants"][0]["path"],
        "/Users/dev/project"
    );
    assert_eq!(body["diagnostics"]["appGrants"][0]["grantId"], "ag1");
    assert_eq!(body["diagnostics"]["appGrants"][0]["appName"], "Terminal");
    assert_eq!(body["diagnostics"]["accounts"][0]["selector"], "u0");

    // This fake CLI does not say what Aside has.
    let tools = "/api/providers/aside/goat-tools?instanceId=aside";
    let (status, _, body) = call_app(&mut app, request("GET", tools, true, "")).await;
    assert_eq!((status, &body["state"]), (StatusCode::OK, &Value::Null));
    // Only the window of the computer with GOAT and Aside gets a key, and only a key of Aside can be named.
    let key = "/api/providers/aside/goat-tools/key?instanceId=";
    let elsewhere = request("POST", &format!("{key}aside"), true, "");
    let (status, _, body) = call_app(&mut app, elsewhere).await;
    assert_eq!(
        (status, &body["error"]["code"]),
        (StatusCode::FORBIDDEN, &json!("not_this_computer"))
    );
    let peer_dir = tempfile::tempdir().expect("tempdir");
    let mut peer = peer_router(StubHost::open(peer_dir.path()), dir.path().to_path_buf());
    let (status, _, _) =
        call_app(&mut peer, request("POST", &format!("{key}here"), true, "")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _, _) =
        call_app(&mut app, request("POST", &format!("{key}here"), false, "")).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let tokens = ClientTokenStore::new(dir.path());
    let other = CreateClientTokenRequest {
        label: "other".into(),
        mode: None,
        scopes: None,
        ttl_secs: None,
    };
    let other = tokens.create(other).expect("token");
    let revoke = async |app: &mut Router, id: &str| {
        let revoke = request("DELETE", &format!("{key}here&id={id}"), true, "");
        call_app(app, revoke).await.2
    };
    assert_eq!(
        revoke(&mut app, &other.summary.id).await,
        json!({ "revoked": false, "used": false })
    );
    let (status, headers, made) =
        call_app(&mut app, request("POST", &format!("{key}here"), true, "")).await;
    if status == StatusCode::OK {
        assert_eq!(headers["cache-control"], "no-store");
        let grant = tokens
            .verify(made["key"].as_str().expect("key"))
            .expect("grant");
        assert!(grant.is_aside_connection());
        // The key of another account ends none of this one.
        let second = request("POST", &format!("{key}second"), true, "");
        assert_eq!(call_app(&mut app, second).await.0, StatusCode::OK);
        assert!(tokens.is_active(&grant.token_id));
        let accounts: Vec<_> = tokens
            .aside_keys()
            .into_iter()
            .map(|key| key.account)
            .collect();
        assert_eq!(accounts, [Some("u1".to_owned()), Some("u0".to_owned())]);
        let here = "/api/providers/aside/goat-tools?instanceId=here";
        let listed = call_app(&mut app, request("GET", here, true, "")).await.2;
        assert_eq!(listed["account"], "Team (u0)");
        assert_eq!(listed["keys"][0]["id"], grant.token_id);
        assert!(!listed.to_string().contains("goat_mcp_"));
        // A page lists its own keys, and those of an account that no provider here has.
        tokens.create_aside_key(Some("u7")).expect("key");
        for (page, own) in [("here", "u0"), ("second", "u1")] {
            let page = tools.replace("=aside", &format!("={page}"));
            let listed = call_app(&mut app, request("GET", &page, true, "")).await.2;
            let keys = listed["keys"].as_array().expect("keys").iter();
            let keys: Vec<_> = keys.map(|key| (&key["account"], &key["isOwn"])).collect();
            assert_eq!(
                keys,
                [(&json!("u7"), &json!(false)), (&json!(own), &json!(true))]
            );
        }
        assert_eq!(revoke(&mut app, &grant.token_id).await["revoked"], true);
        assert!(!tokens.is_active(&grant.token_id));
        let (_, _, made) =
            call_app(&mut app, request("POST", &format!("{key}here"), true, "")).await;
        let used = tokens
            .sign_in(made["key"].as_str().expect("key"))
            .expect("grant");
        assert_eq!(
            revoke(&mut app, &used.token_id).await,
            json!({ "revoked": false, "used": true })
        );
        assert!(tokens.is_active(&used.token_id));
        let even_used = |id: &str| format!("{id}&evenUsed=true");
        assert_eq!(
            revoke(&mut app, &even_used(&other.summary.id)).await["revoked"],
            false
        );
        assert_eq!(
            revoke(&mut app, &even_used(&used.token_id)).await["revoked"],
            true
        );
    } else {
        // macOS and Windows look whether the Aside of this computer is open.
        assert!(
            cfg!(not(target_os = "linux")) && made["error"]["code"] == "aside_offline",
            "{made}"
        );
    }
    let (status, _, _) = call_app(&mut app, request("GET", tools, false, "")).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // Traversal must be rejected with 400.
    let body = r#"{"instanceId":"aside","path":"/Users/dev/../etc/passwd"}"#;
    let bad_revoke = request("POST", PATH_REVOKE_GRANT, true, body);
    let (status, _, _) = call_app(&mut app, bad_revoke).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Valid folder revoke succeeds with `{ agentId, grantId }` and `{ removed: true }`.
    let body = r#"{"instanceId":"aside","path":"/Users/dev/project","grantId":"g1"}"#;
    let ok_revoke = request("POST", PATH_REVOKE_GRANT, true, body);
    let (status, _, body) = call_app(&mut app, ok_revoke).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["removed"], true);
    assert_eq!(body["revoked"], true);

    // Invalid app grant id rejected with 400 before network call.
    let bad_app_revoke = request(
        "POST",
        PATH_REVOKE_APP_GRANT,
        true,
        r#"{"instanceId":"aside","grantId":"../escape"}"#,
    );
    let (status, _, _) = call_app(&mut app, bad_app_revoke).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Valid app revoke succeeds with `{ agentId, grantId }` and `{ removed: true }`.
    let ok_app_revoke = request(
        "POST",
        PATH_REVOKE_APP_GRANT,
        true,
        r#"{"instanceId":"aside","grantId":"ag1"}"#,
    );
    let (status, headers, body) = call_app(&mut app, ok_app_revoke).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["cache-control"], "no-store");
    assert_eq!(body["removed"], true);
    assert_eq!(body["revoked"], true);
    assert_eq!(body["grantId"], "ag1");

    let calls = revoked_calls.lock().await;
    assert!(calls.contains(&(
        "settings.listFolderGrants".to_owned(),
        json!({ "agentId": AGENT_UUID })
    )));
    assert!(calls.contains(&(
        "settings.listAppGrants".to_owned(),
        json!({ "agentId": AGENT_UUID })
    )));
    assert!(calls.contains(&(
        "settings.revokeFolderGrant".to_owned(),
        json!({ "agentId": AGENT_UUID, "grantId": "g1" })
    )));
    assert!(calls.contains(&(
        "settings.revokeAppGrant".to_owned(),
        json!({ "agentId": AGENT_UUID, "grantId": "ag1" })
    )));
    server.abort();
}
