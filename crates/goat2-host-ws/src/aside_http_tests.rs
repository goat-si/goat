use super::*;
use std::path::Path;

#[cfg(unix)]
use axum::extract::Path as AxumPath;
use axum::http::Request;
use goat2_contracts::{BotProfile, MachineRef};
use serde_json::Value;
#[cfg(unix)]
use tokio::net::TcpListener;
use tower_service::Service;

use crate::api::{Command, CommandReply, WsHost};
use crate::http_guard::{HttpGuard, HttpGuardConfig};

struct StubHost {
    data_dir: PathBuf,
    store: Arc<dyn goat2_host_store::ThreadStore>,
}

impl StubHost {
    fn open(data_dir: &Path) -> Arc<dyn WsHost> {
        let (store, _) = goat2_host_store::LaneAStore::open(data_dir).expect("store");
        Arc::new(Self {
            data_dir: data_dir.to_path_buf(),
            store: Arc::new(store),
        })
    }
}

#[async_trait::async_trait]
impl WsHost for StubHost {
    crate::empty_status_feeds!();
    fn watch_settings(&self) -> tokio::sync::watch::Receiver<goat2_contracts::HostSettings> {
        tokio::sync::watch::channel(goat2_contracts::HostSettings::default()).1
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

#[tokio::test]
async fn rejects_unauthenticated_requests_and_sets_no_store_headers() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut app = router(
        StubHost::open(dir.path()),
        dir.path().to_path_buf(),
        "ui-secret-token".to_owned(),
        HttpGuard::new(HttpGuardConfig::for_server(Some(4000))),
    );
    let req = request(
        "GET",
        "/api/providers/aside/diagnostics?instanceId=aside",
        false,
        "",
    );
    let (status, headers, body) = call_app(&mut app, req).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(headers["cache-control"], "no-store");
    assert_eq!(body["error"]["code"], "unauthorized");

    let revoke_req = request(
        "POST",
        "/api/providers/aside/folder-grants/revoke",
        false,
        r#"{"path":"/Users/a/repo"}"#,
    );
    let (status, _, _) = call_app(&mut app, revoke_req).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[cfg(unix)]
#[tokio::test]
async fn diagnostics_and_revoke_flow_strips_secrets_and_validates_traversal() {
    let dir = tempfile::tempdir().expect("tempdir");
    let cli = fake_aside_cli(dir.path());
    let revoked_paths: Arc<tokio::sync::Mutex<Vec<String>>> = Arc::default();
    let state_paths = Arc::clone(&revoked_paths);

    let mock_aside = Router::new()
        .route(
            "/remote/hosts",
            get(|| async {
                axum::Json(json!({
                    "hosts": [{
                        "id": "host-1",
                        "deviceName": "Studio",
                        "online": true,
                        "remoteControlEnabled": true
                    }]
                }))
            }),
        )
        .route(
            "/remote/hosts/{host_id}/trpc/{procedure}",
            post(
                move |AxumPath((_host, proc_name)): AxumPath<(String, String)>,
                      axum::Json(payload): axum::Json<Value>| {
                    let state_paths = Arc::clone(&state_paths);
                    async move {
                        if proc_name == "settings.listFolderGrants" {
                            axum::Json(json!({
                                "result": [{ "id": "g1", "path": "/Users/dev/project", "scope": "read-write" }]
                            }))
                        } else {
                            if let Some(p) = payload.get("path").and_then(Value::as_str) {
                                state_paths.lock().await.push(p.to_owned());
                            }
                            axum::Json(json!({ "result": { "revoked": true } }))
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
            "config": {
                "apiUrl": api_url,
                "asideAccount": "u0",
                "asideProfile": "prof-a",
                "asideHost": "host-1"
            },
            "secretConfig": ["apiToken"],
            "environment": ["ASIDE_BIN"]
        }]))
        .expect("json"),
    )
    .expect("write instances");
    std::fs::write(
        dir.path().join("provider-secrets.json"),
        serde_json::to_vec(&json!({
            "aside": {
                "__config__:apiToken": token,
                "ASIDE_BIN": cli.to_string_lossy()
            }
        }))
        .expect("json"),
    )
    .expect("write secrets");

    let mut app = router(
        StubHost::open(dir.path()),
        dir.path().to_path_buf(),
        "ui-tok".to_owned(),
        HttpGuard::new(HttpGuardConfig::for_server(Some(4000))),
    );

    let diag_req = request(
        "GET",
        "/api/providers/aside/diagnostics?instanceId=aside",
        true,
        "",
    );
    let (status, headers, body) = call_app(&mut app, diag_req).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["cache-control"], "no-store");
    let body_text = body.to_string();
    assert!(!body_text.contains(token), "token leaked: {body_text}");
    assert!(!body_text.contains("secret@example.com"), "email leaked");
    assert!(
        !body_text.contains("/Users/secret/path"),
        "profilePath leaked"
    );
    assert_eq!(body["diagnostics"]["config"]["hasApiToken"], true);
    assert_eq!(body["diagnostics"]["config"]["account"], "u0");
    assert_eq!(body["diagnostics"]["grantsAvailable"], true);
    assert_eq!(
        body["diagnostics"]["folderGrants"][0]["path"],
        "/Users/dev/project"
    );
    assert_eq!(body["diagnostics"]["accounts"][0]["selector"], "u0");

    // This fake CLI does not say what Aside has.
    let tools = "/api/providers/aside/goat-tools?instanceId=aside";
    let (status, _, body) = call_app(&mut app, request("GET", tools, true, "")).await;
    assert_eq!((status, &body["state"]), (StatusCode::OK, &Value::Null));
    // The key is made for this GOAT, whichever one the goat2 of the PATH belongs to.
    let command = body["keyCommand"].as_str().expect("command");
    let folder = format!("--data-dir '{}'", dir.path().display());
    assert!(command.ends_with(&folder), "{command}");
    for (windows, program, folder, expected) in [
        (false, "/A b/goat2", "/it's", r"'/A b/goat2' ... '/it'\''s'"),
        (
            true,
            r"\\?\C:\A b\goat2.exe",
            r"D:\it's\x’y",
            r"& 'C:\A b\goat2.exe' ... 'D:\it''s\x’’y'",
        ),
    ] {
        let create = "auth client create --label Aside --mode full-access --data-dir";
        let command = super::key_command(program.as_ref(), folder.as_ref(), windows);
        assert_eq!(command, expected.replace("...", create));
    }
    let (status, _, _) = call_app(&mut app, request("GET", tools, false, "")).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // Traversal must be rejected with 400.
    let bad_revoke = request(
        "POST",
        "/api/providers/aside/folder-grants/revoke",
        true,
        r#"{"instanceId":"aside","path":"/Users/dev/../etc/passwd"}"#,
    );
    let (status, _, _) = call_app(&mut app, bad_revoke).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Valid revoke succeeds.
    let ok_revoke = request(
        "POST",
        "/api/providers/aside/folder-grants/revoke",
        true,
        r#"{"instanceId":"aside","path":"/Users/dev/project","grantId":"g1"}"#,
    );
    let (status, _, body) = call_app(&mut app, ok_revoke).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["revoked"], true);
    assert_eq!(*revoked_paths.lock().await, vec!["/Users/dev/project"]);
    server.abort();
}
