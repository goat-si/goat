use super::*;
use std::collections::HashSet;

use axum::http::{Method, header};
use goat2_contracts::{BotProfile, MachineRef, ThreadId};
use goat2_host_screen::chrome_bridge::installer::TargetOs;
use tokio::net::TcpListener;

use crate::api::{CardUpdate, Command, CommandReply, StreamingItem, ThreadLive, WsHost};
use crate::http_guard::{HttpGuard, HttpGuardConfig};

const EXT_ID_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const EXT_ID_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

struct StubWsHost {
    data_dir: PathBuf,
    store: Arc<dyn goat2_host_store::ThreadStore>,
    machine: MachineRef,
}

#[async_trait::async_trait]
impl WsHost for StubWsHost {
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
        "test-token".into()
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
        Some(self.machine.clone())
    }
    async fn command(&self, _: Command) -> CommandReply {
        unreachable!()
    }
}

async fn spawn_test_server(dir: &Path) -> (String, InstallEnv, tokio::task::JoinHandle<()>) {
    let home_dir = dir.join("home");
    let data_dir = home_dir.join(".goat2");
    std::fs::create_dir_all(&data_dir).unwrap();
    let chrome_dir = home_dir
        .join("Library")
        .join("Application Support")
        .join("Google")
        .join("Chrome");
    std::fs::create_dir_all(&chrome_dir).unwrap();
    let fake_bin = dir.join("goat2-host");
    std::fs::write(&fake_bin, b"#!/bin/sh\n").unwrap();

    let env = InstallEnv {
        os: TargetOs::MacOs,
        home_dir: home_dir.clone(),
        xdg_config_home: None,
        local_app_data: None,
        data_dir: data_dir.clone(),
        host_binary: fake_bin,
    };

    let (store, _) = goat2_host_store::LaneAStore::open(&data_dir).unwrap();
    let host: Arc<dyn WsHost> = Arc::new(StubWsHost {
        data_dir: data_dir.clone(),
        store: Arc::new(store),
        machine: MachineRef {
            node_id: "local-node".into(),
            name: "Local".into(),
        },
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let guard = HttpGuard::new(HttpGuardConfig::for_server(Some(addr.port())));
    let env_clone = env.clone();
    let router = router_with_env(host, data_dir, "secret-ui-token".into(), guard, move |_| {
        Ok(env_clone.clone())
    });
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    (format!("http://{addr}"), env, task)
}

async fn send_json(
    base: &str,
    method: Method,
    path: &str,
    token: Option<&str>,
    body: Option<serde_json::Value>,
) -> (StatusCode, HeaderMap, serde_json::Value) {
    let client = reqwest::Client::new();
    let mut req = client.request(method, format!("{base}{path}"));
    if let Some(tok) = token {
        req = req.header(header::AUTHORIZATION, format!("Bearer {tok}"));
    }
    if let Some(v) = body {
        req = req.json(&v);
    }
    let resp = req.send().await.unwrap();
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = resp.bytes().await.unwrap();
    let json = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
    (status, headers, json)
}

#[tokio::test]
async fn rejects_missing_or_wrong_auth_with_no_store_before_body_read() {
    let tmp = tempfile::tempdir().unwrap();
    let (base, _, server) = spawn_test_server(tmp.path()).await;

    let (status, headers, body) = send_json(
        &base,
        Method::GET,
        "/api/browser/chrome-bridge/status",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        headers
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("no-store")
    );
    assert_eq!(body["error"]["code"], "unauthorized");

    let (status2, _, _) = send_json(
        &base,
        Method::POST,
        "/api/browser/chrome-bridge/install",
        Some("wrong-token"),
        Some(json!({"extensionId": "bad"})),
    )
    .await;
    assert_eq!(status2, StatusCode::UNAUTHORIZED);
    server.abort();
}

#[tokio::test]
async fn status_install_merge_origins_and_uninstall_lifecycle_with_path_redaction() {
    let tmp = tempfile::tempdir().unwrap();
    let (base, env, server) = spawn_test_server(tmp.path()).await;

    // Initial status: Chrome detected, not installed, paths redacted to ~/...
    let (status, headers, initial) = send_json(
        &base,
        Method::GET,
        "/api/browser/chrome-bridge/status",
        Some("secret-ui-token"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("no-store")
    );
    assert_eq!(initial["channel"], "stable");
    assert!(initial["wrapperPath"].as_str().unwrap().starts_with("~/"));
    assert!(
        !initial["wrapperPath"]
            .as_str()
            .unwrap()
            .contains(&env.home_dir.display().to_string())
    );
    let chrome = initial["browsers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["browserId"] == "chrome")
        .unwrap();
    assert_eq!(chrome["detected"], true);
    assert_eq!(chrome["installed"], false);

    // Invalid explicit extensionId fails closed with 400.
    let (bad_status, _, bad_body) = send_json(
        &base,
        Method::POST,
        "/api/browser/chrome-bridge/install",
        Some("secret-ui-token"),
        Some(json!({"extensionId": "not-valid-id"})),
    )
    .await;
    assert_eq!(bad_status, StatusCode::BAD_REQUEST);
    assert_eq!(bad_body["error"]["code"], "invalid_extension_id");

    // Unknown browser ID fails closed with 400.
    let (bad_browser_status, _, bad_browser_body) = send_json(
        &base,
        Method::POST,
        "/api/browser/chrome-bridge/install",
        Some("secret-ui-token"),
        Some(json!({"extensionId": EXT_ID_A, "browsers": ["netscape"]})),
    )
    .await;
    assert_eq!(bad_browser_status, StatusCode::BAD_REQUEST);
    assert_eq!(bad_browser_body["error"]["code"], "invalid_browser");

    // Install with EXT_ID_A succeeds and registers Chrome.
    let (ok_status, _, installed) = send_json(
        &base,
        Method::POST,
        "/api/browser/chrome-bridge/install",
        Some("secret-ui-token"),
        Some(json!({"extensionId": EXT_ID_A})),
    )
    .await;
    assert_eq!(ok_status, StatusCode::OK);
    assert_eq!(installed["wrapperExists"], true);
    assert_eq!(installed["defaultExtensionId"], EXT_ID_A);

    // Adding EXT_ID_B preserves EXT_ID_A in allowed origins instead of dropping it.
    let (merge_status, _, merged) = send_json(
        &base,
        Method::POST,
        "/api/browser/chrome-bridge/install",
        Some("secret-ui-token"),
        Some(json!({"extensionId": EXT_ID_B})),
    )
    .await;
    assert_eq!(merge_status, StatusCode::OK);
    let ids: Vec<&str> = merged["allowedExtensionIds"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert!(ids.contains(&EXT_ID_A));
    assert!(ids.contains(&EXT_ID_B));

    // Uninstall removes THIS host's manifests and wrapper cleanly.
    let (un_status, _, after_un) = send_json(
        &base,
        Method::POST,
        "/api/browser/chrome-bridge/uninstall",
        Some("secret-ui-token"),
        Some(json!({})),
    )
    .await;
    assert_eq!(un_status, StatusCode::OK);
    assert_eq!(after_un["wrapperExists"], false);
    let chrome_after = after_un["browsers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["browserId"] == "chrome")
        .unwrap();
    assert_eq!(chrome_after["installed"], false);
    server.abort();
}

#[tokio::test]
async fn conflict_409_protects_other_goat_install_until_explicit_takeover_and_uninstall_preserves_it()
 {
    let tmp = tempfile::tempdir().unwrap();
    let (base, env, server) = spawn_test_server(tmp.path()).await;

    // Simulate another GOAT install owning Chrome's NativeMessaging manifest.
    let target = env
        .browser_targets(BridgeChannel::Stable)
        .into_iter()
        .find(|t| t.id == "chrome")
        .unwrap();
    std::fs::create_dir_all(&target.manifest_dir).unwrap();
    let manifest_path = target
        .manifest_dir
        .join(BridgeChannel::Stable.manifest_filename());
    let foreign_manifest = serde_json::json!({
        "name": BridgeChannel::Stable.host_name(),
        "description": "Other GOAT install",
        "path": "/other/goat/install/goat2-chrome-native-host",
        "type": "stdio",
        "allowed_origins": [format!("chrome-extension://{EXT_ID_A}/")]
    });
    std::fs::write(
        &manifest_path,
        serde_json::to_string_pretty(&foreign_manifest).unwrap(),
    )
    .unwrap();

    // Status marks it as ownedByOtherInstall and does NOT seed foreign extension IDs.
    let (st, _, status_body) = send_json(
        &base,
        Method::GET,
        "/api/browser/chrome-bridge/status",
        Some("secret-ui-token"),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let chrome = status_body["browsers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["browserId"] == "chrome")
        .unwrap();
    assert_eq!(chrome["ownedByOtherInstall"], true);
    assert_eq!(chrome["needsRepair"], false);
    assert!(chrome["extensionIds"].as_array().unwrap().is_empty());

    // Uninstall must NOT remove the foreign manifest.
    let (un_st, _, _) = send_json(
        &base,
        Method::POST,
        "/api/browser/chrome-bridge/uninstall",
        Some("secret-ui-token"),
        Some(json!({})),
    )
    .await;
    assert_eq!(un_st, StatusCode::OK);
    assert!(manifest_path.exists());

    // Install without takeOver refuses with 409 owned_by_other_install.
    let (conflict_st, _, conflict_body) = send_json(
        &base,
        Method::POST,
        "/api/browser/chrome-bridge/install",
        Some("secret-ui-token"),
        Some(json!({"extensionId": EXT_ID_B})),
    )
    .await;
    assert_eq!(conflict_st, StatusCode::CONFLICT);
    assert_eq!(conflict_body["error"]["code"], "owned_by_other_install");

    // Explicit takeOver: true overwrites cleanly.
    let (takeover_st, _, takeover_body) = send_json(
        &base,
        Method::POST,
        "/api/browser/chrome-bridge/install",
        Some("secret-ui-token"),
        Some(json!({"extensionId": EXT_ID_B, "takeOver": true})),
    )
    .await;
    assert_eq!(takeover_st, StatusCode::OK);
    let chrome_owned = takeover_body["browsers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["browserId"] == "chrome")
        .unwrap();
    assert_eq!(chrome_owned["wrapperMatches"], true);
    assert_eq!(chrome_owned["ownedByOtherInstall"], false);
    server.abort();
}

#[tokio::test]
async fn windows_shared_wrapper_uses_sidecar_for_ownership_409_and_safe_uninstall() {
    let tmp = tempfile::tempdir().unwrap();
    let home_dir = tmp.path().join("home");
    let local_app_data = home_dir.join("AppData").join("Local");
    let data_dir = home_dir.join(".goat2-nightly");
    let other_data_dir = home_dir.join(".goat2-release");
    std::fs::create_dir_all(&data_dir).unwrap();
    std::fs::create_dir_all(&other_data_dir).unwrap();
    let fake_bin = tmp.path().join("goat2-host.exe");
    std::fs::write(&fake_bin, b"MZ").unwrap();

    let env = InstallEnv {
        os: TargetOs::Windows,
        home_dir: home_dir.clone(),
        xdg_config_home: None,
        local_app_data: Some(local_app_data),
        data_dir: data_dir.clone(),
        host_binary: fake_bin,
    };

    // Simulate another Windows GOAT install writing the shared wrapper + foreign data-dir sidecar.
    let shared_wrapper = env.wrapper_path();
    std::fs::create_dir_all(shared_wrapper.parent().unwrap()).unwrap();
    std::fs::write(&shared_wrapper, b"MZ-foreign").unwrap();
    let sidecar = shared_wrapper
        .parent()
        .unwrap()
        .join(goat2_host_screen::chrome_bridge::shim::WRAPPER_DATA_DIR_SIDECAR);
    std::fs::write(&sidecar, other_data_dir.to_string_lossy().as_bytes()).unwrap();

    let target = env
        .browser_targets(BridgeChannel::Stable)
        .into_iter()
        .find(|t| t.id == "chrome")
        .unwrap();
    std::fs::create_dir_all(&target.manifest_dir).unwrap();
    let manifest_path = target
        .manifest_dir
        .join(BridgeChannel::Stable.manifest_filename());
    let manifest = serde_json::json!({
        "name": BridgeChannel::Stable.host_name(),
        "description": "Windows Release GOAT install",
        "path": shared_wrapper.to_string_lossy(),
        "type": "stdio",
        "allowed_origins": [format!("chrome-extension://{EXT_ID_A}/")]
    });
    std::fs::write(
        &manifest_path,
        serde_json::to_string_pretty(&manifest).unwrap(),
    )
    .unwrap();

    let (store, _) = goat2_host_store::LaneAStore::open(&data_dir).unwrap();
    let host: Arc<dyn WsHost> = Arc::new(StubWsHost {
        data_dir: data_dir.clone(),
        store: Arc::new(store),
        machine: MachineRef {
            node_id: "win-node".into(),
            name: "Win".into(),
        },
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let guard = HttpGuard::new(HttpGuardConfig::for_server(Some(addr.port())));
    let env_clone = env.clone();
    let router = router_with_env(
        host,
        data_dir.clone(),
        "secret-ui-token".into(),
        guard,
        move |_| Ok(env_clone.clone()),
    );
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let base = format!("http://{addr}");

    // Status sees foreign sidecar -> ownedByOtherInstall: true, no foreign extension IDs leaked.
    let (st, _, status_body) = send_json(
        &base,
        Method::GET,
        "/api/browser/chrome-bridge/status",
        Some("secret-ui-token"),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let chrome = status_body["browsers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["browserId"] == "chrome")
        .unwrap();
    assert_eq!(chrome["ownedByOtherInstall"], true);
    assert_eq!(chrome["wrapperMatches"], false);
    assert!(chrome["extensionIds"].as_array().unwrap().is_empty());

    // Uninstall preserves BOTH the foreign manifest AND the shared wrapper + foreign sidecar.
    let (un_st, _, _) = send_json(
        &base,
        Method::POST,
        "/api/browser/chrome-bridge/uninstall",
        Some("secret-ui-token"),
        Some(json!({})),
    )
    .await;
    assert_eq!(un_st, StatusCode::OK);
    assert!(manifest_path.exists());
    assert!(shared_wrapper.exists());
    assert_eq!(
        std::fs::read_to_string(&sidecar).unwrap().trim(),
        other_data_dir.to_string_lossy()
    );

    // Install without takeOver refuses with 409 owned_by_other_install.
    let (conflict_st, _, conflict_body) = send_json(
        &base,
        Method::POST,
        "/api/browser/chrome-bridge/install",
        Some("secret-ui-token"),
        Some(json!({"extensionId": EXT_ID_B})),
    )
    .await;
    assert_eq!(conflict_st, StatusCode::CONFLICT);
    assert_eq!(conflict_body["error"]["code"], "owned_by_other_install");

    // Explicit takeOver: true succeeds and updates the sidecar to THIS data_dir.
    let (takeover_st, _, takeover_body) = send_json(
        &base,
        Method::POST,
        "/api/browser/chrome-bridge/install",
        Some("secret-ui-token"),
        Some(json!({"extensionId": EXT_ID_B, "takeOver": true})),
    )
    .await;
    assert_eq!(takeover_st, StatusCode::OK);
    assert_eq!(
        std::fs::read_to_string(&sidecar).unwrap().trim(),
        data_dir.to_string_lossy()
    );
    let chrome_now = takeover_body["browsers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["browserId"] == "chrome")
        .unwrap();
    assert_eq!(chrome_now["wrapperMatches"], true);
    assert_eq!(chrome_now["ownedByOtherInstall"], false);
    server.abort();
}
