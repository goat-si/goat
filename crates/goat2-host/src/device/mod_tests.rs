use super::*;

#[test]
fn wire_types_serialize_with_exact_v1_camel_case_names() {
    let action = DeviceActionInput::SetAppearance {
        host_id: Some("local".to_owned()),
        device_id: "SIM-1".to_owned(),
        value: DeviceAppearance::Dark,
    };
    let v = serde_json::to_value(&action).unwrap();
    assert_eq!(v["type"], "setAppearance");
    assert_eq!(v["hostId"], "local");
    assert_eq!(v["deviceId"], "SIM-1");
    assert_eq!(v["value"], "dark");
    assert_eq!(
        serde_json::from_value::<DeviceActionInput>(v).unwrap(),
        action
    );
}

#[tokio::test]
async fn config_defaults_false_and_persists_atomically() {
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::new(tmp.path().to_path_buf(), "tok".to_owned());
    let initial = svc.state().await;
    assert_eq!(initial.host_status, DeviceHostStatus::Disabled);
    assert!(!initial.onboarding_completed);
    assert!(!initial.agent_access_enabled);
    assert!(!svc.agent_access_allowed().await);

    let updated = svc
        .configure(DeviceConfigureInput {
            enabled: Some(false),
            agent_access_enabled: Some(true),
            onboarding_completed: Some(true),
            project_agent_access: None,
        })
        .await
        .unwrap();
    assert!(updated.onboarding_completed);
    assert!(updated.agent_access_enabled);
    assert!(!svc.agent_access_allowed().await);

    let reloaded = DeviceService::new(tmp.path().to_path_buf(), "tok".to_owned());
    let s = reloaded.state().await;
    assert!(s.onboarding_completed);
    assert!(s.agent_access_enabled);
}

#[tokio::test]
async fn erase_and_shutdown_reject_bulk_simctl_selectors_and_undiscovered_uuids() {
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::new(tmp.path().to_path_buf(), "tok".to_owned());
    for bad in ["all", "booted", "unavailable", "not-a-uuid", "-f"] {
        let err = svc.erase_device(None, bad).await.unwrap_err();
        assert_eq!(err.code, "invalid_input", "erase must reject {bad}");
        let err = svc.shutdown_device(None, bad).await.unwrap_err();
        assert_eq!(err.code, "invalid_input", "shutdown must reject {bad}");
    }
    let valid_unknown = "0A7ED22A-DD38-470E-8CAC-A0F706BDA4FB";
    let err = svc.erase_device(None, valid_unknown).await.unwrap_err();
    assert_ne!(err.code, "invalid_input");
}

#[tokio::test]
async fn revocation_blocks_agent_target_and_reconciles_per_project_configs() {
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::new(tmp.path().to_path_buf(), "tok".to_owned());
    let cfg_a = agent_device_config_path_for(tmp.path(), LOCAL_DEVICE_HOST_ID, Some("proj-a"));
    let cfg_b = agent_device_config_path_for(tmp.path(), LOCAL_DEVICE_HOST_ID, Some("proj-b"));
    write_agent_device_config_for(
        &cfg_a,
        "http://127.0.0.1:1234",
        "secret-tok",
        LOCAL_DEVICE_HOST_ID,
        Some("proj-a"),
    )
    .await
    .unwrap();
    write_agent_device_config_for(
        &cfg_b,
        "http://127.0.0.1:1234",
        "secret-tok",
        LOCAL_DEVICE_HOST_ID,
        Some("proj-b"),
    )
    .await
    .unwrap();
    assert!(cfg_a.exists() && cfg_b.exists());

    // Host default off, explicit allow on proj-b only -> proj-a config removed, proj-b preserved.
    let mut overrides = BTreeMap::new();
    overrides.insert("proj-b".to_owned(), Some(true));
    let state = svc
        .configure(DeviceConfigureInput {
            enabled: Some(true),
            agent_access_enabled: Some(false),
            onboarding_completed: Some(true),
            project_agent_access: Some(overrides),
        })
        .await
        .unwrap();
    assert!(!cfg_a.exists());
    assert!(cfg_b.exists());
    assert!(!svc.agent_access_allowed_for(Some("proj-a")).await);
    assert!(svc.agent_access_allowed_for(Some("proj-b")).await);
    assert_eq!(
        state
            .project_agent_access
            .as_ref()
            .and_then(|m| m.get("proj-b"))
            .copied(),
        Some(true)
    );

    let err = svc
        .agent_target(
            "t-1",
            LOCAL_DEVICE_HOST_ID,
            "0A7ED22A-DD38-470E-8CAC-A0F706BDA4FB",
            DevicePlatform::Ios,
            Some("proj-a"),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, "permission_denied");
    assert_eq!(err.reason, "device_access_disabled");

    // Removing the last explicit allow removes proj-b's config too and leaves zero allowed projects.
    let mut remove_b = BTreeMap::new();
    remove_b.insert("proj-b".to_owned(), None);
    let _ = svc
        .configure(DeviceConfigureInput {
            enabled: None,
            agent_access_enabled: None,
            onboarding_completed: None,
            project_agent_access: Some(remove_b),
        })
        .await;
    assert!(!cfg_b.exists());
    assert!(!svc.agent_access_allowed_for(Some("proj-b")).await);
}

#[tokio::test]
async fn bearer_media_stop_watch_stays_open_until_shutdown_and_android_is_fenced() {
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::new(tmp.path().to_path_buf(), "tok".to_owned());
    let rx = svc.media_stop_watch();
    assert!(!*rx.borrow());
    assert!(!toolchain::platform_availability(DevicePlatform::Android).available);
    svc.shutdown_all().await;
    assert!(*rx.borrow());
}

#[test]
fn with_boot_records_tracks_and_prunes_stopped_devices() {
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::new(tmp.path().to_path_buf(), "tok".to_owned());
    let base = svc.inner.lock().unwrap().state.clone();
    let dev = DeviceSummary {
        host_id: "local".to_owned(),
        id: "SIM-1".to_owned(),
        platform: DevicePlatform::Ios,
        name: "iPhone 16".to_owned(),
        version: "iOS 26.0".to_owned(),
        booted: false,
        physical: false,
    };
    let mut with_booting = base.clone();
    with_booting.booting_devices = Some(vec![BootingDevice {
        device: dev.clone(),
        thread_id: "t-1".to_owned(),
    }]);
    let s1 = with_boot_records(&base, with_booting, false);
    assert_eq!(s1.booted_by.as_ref().unwrap().len(), 1);
    assert_eq!(s1.booted_by.as_ref().unwrap()[0].thread_id, "t-1");

    let mut stopped = s1.clone();
    stopped.booting_devices = Some(Vec::new());
    stopped.devices = vec![dev];
    let s2 = with_boot_records(&s1, stopped, true);
    assert!(s2.booted_by.as_ref().unwrap().is_empty());
}

#[tokio::test]
#[cfg_attr(not(target_os = "macos"), ignore = "needs an iOS Simulator host")]
async fn revoking_project_invalidates_captured_daemon_credential_while_other_project_stays_authorized()
 {
    use axum::extract::State;
    use axum::http::{HeaderMap, StatusCode};
    use axum::routing::{get, post};
    use axum::{Json, Router};

    const UPSTREAM_SECRET: &str = "upstream-daemon-secret-xyz";

    async fn mock_health() -> Json<serde_json::Value> {
        Json(serde_json::json!({
            "ok": true,
            "service": "agent-device",
            "version": "0.21.36",
            "rpcProtocolVersion": 2,
        }))
    }

    async fn mock_rpc(
        State(expected): State<&'static str>,
        headers: HeaderMap,
        Json(body): Json<serde_json::Value>,
    ) -> (StatusCode, Json<serde_json::Value>) {
        let auth_ok = headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v == format!("Bearer {expected}"));
        let hdr_ok = headers
            .get("x-agent-device-token")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v == expected);
        let body_ok = body
            .get("params")
            .and_then(|p| p.get("token"))
            .and_then(|t| t.as_str())
            .is_some_and(|t| t == expected);
        if auth_ok && hdr_ok && body_ok {
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": body.get("id").cloned().unwrap_or(serde_json::Value::Null),
                    "result": { "ok": true }
                })),
            )
        } else {
            (
                StatusCode::UNAUTHORIZED,
                Json(serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": body.get("id").cloned().unwrap_or(serde_json::Value::Null),
                    "error": { "code": -32001, "message": "Invalid upstream token" }
                })),
            )
        }
    }

    let app = Router::new()
        .route("/health", get(mock_health))
        .route("/rpc", post(mock_rpc))
        .with_state(UPSTREAM_SECRET);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::new(tmp.path().to_path_buf(), "ui-tok".to_owned());
    svc.local_host
        .set_test_origin(Some(format!("http://{upstream_addr}")))
        .await;
    svc.local_host
        .set_test_agent(Some(local_host::AgentDaemonEndpoint {
            base_url: format!("http://{upstream_addr}"),
            token: UPSTREAM_SECRET.to_owned(),
            entry_path: tmp.path().join("fake-agent-device.mjs"),
            node_path: PathBuf::from("/usr/bin/env"),
            version: Some("0.21.36".to_owned()),
            pid: Some(std::process::id()),
        }))
        .await;

    let mut overrides = BTreeMap::new();
    overrides.insert("proj-a".to_owned(), Some(true));
    overrides.insert("proj-b".to_owned(), Some(true));
    svc.configure(DeviceConfigureInput {
        enabled: Some(true),
        agent_access_enabled: Some(false),
        onboarding_completed: Some(true),
        project_agent_access: Some(overrides),
    })
    .await
    .unwrap();

    let udid = "0A7ED22A-DD38-470E-8CAC-A0F706BDA4FB";
    let _info_a = svc
        .agent_target(
            "t-a",
            LOCAL_DEVICE_HOST_ID,
            udid,
            DevicePlatform::Ios,
            Some("proj-a"),
        )
        .await
        .unwrap();
    let _info_b = svc
        .agent_target(
            "t-b",
            LOCAL_DEVICE_HOST_ID,
            udid,
            DevicePlatform::Ios,
            Some("proj-b"),
        )
        .await
        .unwrap();

    let cfg_a_path = agent_device_config_path_for(tmp.path(), LOCAL_DEVICE_HOST_ID, Some("proj-a"));
    let cfg_b_path = agent_device_config_path_for(tmp.path(), LOCAL_DEVICE_HOST_ID, Some("proj-b"));
    let cfg_a: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&cfg_a_path).unwrap()).unwrap();
    let cfg_b: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&cfg_b_path).unwrap()).unwrap();

    let url_a = cfg_a["daemonBaseUrl"].as_str().unwrap().to_owned();
    let tok_a = cfg_a["daemonAuthToken"].as_str().unwrap().to_owned();
    let url_b = cfg_b["daemonBaseUrl"].as_str().unwrap().to_owned();
    let tok_b = cfg_b["daemonAuthToken"].as_str().unwrap().to_owned();

    // Real daemon token must never be handed out to project configs; each project gets its own token.
    assert_ne!(tok_a, UPSTREAM_SECRET);
    assert_ne!(tok_b, UPSTREAM_SECRET);
    assert_ne!(tok_a, tok_b);
    assert_ne!(url_a, format!("http://{upstream_addr}"));
    assert_eq!(url_a, url_b);

    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let rpc_call = |url: &str, tok: &str| {
        let client = http.clone();
        let target = format!("{url}/rpc");
        let token = tok.to_owned();
        async move {
            client
                .post(target)
                .header("authorization", format!("Bearer {token}"))
                .header("x-agent-device-token", &token)
                .json(&serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "agent_device.command",
                    "params": { "token": token, "command": "snapshot" }
                }))
                .send()
                .await
                .unwrap()
        }
    };

    // Before revocation: both projects succeed through the host proxy.
    assert_eq!(rpc_call(&url_a, &tok_a).await.status(), StatusCode::OK);
    assert_eq!(rpc_call(&url_b, &tok_b).await.status(), StatusCode::OK);

    // Revoke proj-a while keeping proj-b allowed.
    let mut revoke_a = BTreeMap::new();
    revoke_a.insert("proj-a".to_owned(), Some(false));
    svc.configure(DeviceConfigureInput {
        enabled: None,
        agent_access_enabled: None,
        onboarding_completed: None,
        project_agent_access: Some(revoke_a),
    })
    .await
    .unwrap();

    // Previously captured proj-a credential MUST be rejected immediately at the host daemon proxy,
    // even when calling HTTP directly (bypassing the shim).
    assert_eq!(
        rpc_call(&url_a, &tok_a).await.status(),
        StatusCode::UNAUTHORIZED
    );
    // proj-b MUST remain authorized against the still-running daemon.
    assert_eq!(rpc_call(&url_b, &tok_b).await.status(), StatusCode::OK);

    svc.shutdown_all().await;
    server.abort();
}
