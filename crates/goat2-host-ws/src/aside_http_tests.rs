use super::*;
use std::collections::HashSet;
use std::path::Path;

#[cfg(unix)]
use axum::extract::Path as AxumPath;
use axum::http::Request;
use goat2_contracts::{BotProfile, MachineRef, ThreadId};
use serde_json::Value;
#[cfg(unix)]
use tokio::net::TcpListener;
use tower_service::Service;

use crate::api::{CardUpdate, Command, CommandReply, StreamingItem, ThreadLive, WsHost};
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
    fn watch_attention(&self) -> tokio::sync::watch::Receiver<u64> {
        tokio::sync::watch::channel(0).1
    }
    fn watch_host_status(&self) -> tokio::sync::watch::Receiver<u64> {
        tokio::sync::watch::channel(0).1
    }
    fn watch_settings(&self) -> tokio::sync::watch::Receiver<goat2_contracts::HostSettings> {
        tokio::sync::watch::channel(goat2_contracts::HostSettings::default()).1
    }
    fn watch_project_clones(
        &self,
    ) -> tokio::sync::watch::Receiver<Vec<goat2_contracts::ProjectCloneSnapshot>> {
        tokio::sync::watch::channel(Vec::new()).1
    }
    fn watch_projects(
        &self,
    ) -> Result<tokio::sync::watch::Receiver<Vec<goat2_contracts::Project>>, String> {
        Ok(tokio::sync::watch::channel(Vec::new()).1)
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
    fn watch_cards(&self) -> tokio::sync::broadcast::Receiver<CardUpdate> {
        tokio::sync::broadcast::channel(1).1
    }
    fn watch_thread(
        &self,
        _: &ThreadId,
    ) -> (
        tokio::sync::broadcast::Receiver<ThreadLive>,
        Vec<StreamingItem>,
    ) {
        (tokio::sync::broadcast::channel(1).1, Vec::new())
    }
    fn live_streams(&self, _: &ThreadId, _: &[u64]) -> HashSet<u64> {
        HashSet::new()
    }
    fn running_items(&self, _: &ThreadId) -> Vec<Arc<goat2_contracts::TurnItem>> {
        Vec::new()
    }
    fn item_is_running(&self, _: &ThreadId, _: &Arc<goat2_contracts::TurnItem>) -> bool {
        false
    }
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
    let req = Request::builder()
        .method("GET")
        .uri("/api/providers/aside/diagnostics?instanceId=aside")
        .body(Body::empty())
        .expect("req");
    let (status, headers, body) = call_app(&mut app, req).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(headers["cache-control"], "no-store");
    assert_eq!(body["error"]["code"], "unauthorized");

    let revoke_req = Request::builder()
        .method("POST")
        .uri("/api/providers/aside/folder-grants/revoke")
        .header("content-type", "application/json")
        .body(Body::from(r#"{"path":"/Users/a/repo"}"#))
        .expect("req");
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

    let diag_req = Request::builder()
        .method("GET")
        .uri("/api/providers/aside/diagnostics?instanceId=aside")
        .header("authorization", "Bearer ui-tok")
        .body(Body::empty())
        .expect("req");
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

    // Traversal must be rejected with 400.
    let bad_revoke = Request::builder()
        .method("POST")
        .uri("/api/providers/aside/folder-grants/revoke")
        .header("authorization", "Bearer ui-tok")
        .header("content-type", "application/json")
        .body(Body::from(
            r#"{"instanceId":"aside","path":"/Users/dev/../etc/passwd"}"#,
        ))
        .expect("req");
    let (status, _, _) = call_app(&mut app, bad_revoke).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Valid revoke succeeds.
    let ok_revoke = Request::builder()
        .method("POST")
        .uri("/api/providers/aside/folder-grants/revoke")
        .header("authorization", "Bearer ui-tok")
        .header("content-type", "application/json")
        .body(Body::from(
            r#"{"instanceId":"aside","path":"/Users/dev/project","grantId":"g1"}"#,
        ))
        .expect("req");
    let (status, _, body) = call_app(&mut app, ok_revoke).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["revoked"], true);
    assert_eq!(*revoked_paths.lock().await, vec!["/Users/dev/project"]);
    server.abort();
}
