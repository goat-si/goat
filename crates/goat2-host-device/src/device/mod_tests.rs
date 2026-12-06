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
    assert!(!initial.block_sensitive_apps);
    assert!(!svc.block_sensitive_apps());
    assert!(!svc.agent_access_allowed().await);

    let updated = svc
        .configure(DeviceConfigureInput {
            enabled: Some(false),
            agent_access_enabled: Some(true),
            onboarding_completed: Some(true),
            block_sensitive_apps: Some(true),
            project_agent_access: None,
        })
        .await
        .unwrap();
    assert!(updated.onboarding_completed);
    assert!(updated.agent_access_enabled);
    assert!(updated.block_sensitive_apps);
    assert!(svc.block_sensitive_apps());
    assert!(!svc.agent_access_allowed().await);

    let reloaded = DeviceService::new(tmp.path().to_path_buf(), "tok".to_owned());
    let s = reloaded.state().await;
    assert!(s.onboarding_completed);
    assert!(s.agent_access_enabled);
    assert!(s.block_sensitive_apps);
    assert!(reloaded.block_sensitive_apps());

    let turned_off = reloaded
        .configure(DeviceConfigureInput {
            block_sensitive_apps: Some(false),
            ..DeviceConfigureInput::default()
        })
        .await
        .unwrap();
    assert!(!turned_off.block_sensitive_apps);
    assert!(!reloaded.block_sensitive_apps());

    let reloaded_again = DeviceService::new(tmp.path().to_path_buf(), "tok".to_owned());
    assert!(!reloaded_again.state().await.block_sensitive_apps);
    assert!(!reloaded_again.block_sensitive_apps());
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
            block_sensitive_apps: None,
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
            block_sensitive_apps: None,
            project_agent_access: Some(remove_b),
        })
        .await;
    assert!(!cfg_b.exists());
    assert!(!svc.agent_access_allowed_for(Some("proj-b")).await);
}

#[tokio::test]
async fn bearer_media_stop_watch_stays_open_until_shutdown() {
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::new(tmp.path().to_path_buf(), "tok".to_owned());
    let rx = svc.media_stop_watch();
    assert!(!*rx.borrow());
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
        transport: None,
        paused: None,
        allow_control: None,
        locked: None,
        wait_auth: None,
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
    use axum::http::StatusCode;

    use super::host::DeviceHost as _;
    use super::test_support::{FakeDeviceHost, FakeHubDevice};

    let udid = "0A7ED22A-DD38-470E-8CAC-A0F706BDA4FB";
    let fake = FakeDeviceHost::new(vec![FakeHubDevice::ios(udid, "iPhone 16").booted()]);
    let upstream_secret = fake.agent().token().to_owned();
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(tmp.path().to_path_buf(), "ui-tok".to_owned(), fake.clone());

    let mut overrides = BTreeMap::new();
    overrides.insert("proj-a".to_owned(), Some(true));
    overrides.insert("proj-b".to_owned(), Some(true));
    svc.configure(DeviceConfigureInput {
        enabled: Some(true),
        agent_access_enabled: Some(false),
        onboarding_completed: Some(true),
        block_sensitive_apps: None,
        project_agent_access: Some(overrides),
    })
    .await
    .unwrap();

    for thread in ["t-a", "t-b"] {
        svc.open(DeviceOpenInput {
            thread_id: thread.to_owned(),
            host_id: None,
            device_id: udid.to_owned(),
            platform: DevicePlatform::Ios,
            boot: Some(true),
        })
        .await
        .unwrap();
    }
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
    let daemon_url = fake.current_agent_endpoint().await.unwrap().base_url;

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
    assert_ne!(tok_a, upstream_secret);
    assert_ne!(tok_b, upstream_secret);
    assert_ne!(tok_a, tok_b);
    assert_ne!(url_a, daemon_url);
    assert_eq!(url_a, url_b);

    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let rpc_call = |url: &str, tok: &str, thread: &str| {
        let client = http.clone();
        let target = format!("{url}/rpc");
        let token = tok.to_owned();
        let session = agent::agent_device_session(thread, LOCAL_DEVICE_HOST_ID, udid);
        async move {
            client
                .post(target)
                .header("authorization", format!("Bearer {token}"))
                .header("x-agent-device-token", &token)
                .json(&serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "agent_device.command",
                    "params": { "token": token, "session": session, "command": "snapshot" }
                }))
                .send()
                .await
                .unwrap()
        }
    };

    // Before revocation: both projects succeed through the host proxy.
    assert_eq!(
        rpc_call(&url_a, &tok_a, "t-a").await.status(),
        StatusCode::OK
    );
    assert_eq!(
        rpc_call(&url_b, &tok_b, "t-b").await.status(),
        StatusCode::OK
    );

    // Revoke proj-a while keeping proj-b allowed.
    let mut revoke_a = BTreeMap::new();
    revoke_a.insert("proj-a".to_owned(), Some(false));
    svc.configure(DeviceConfigureInput {
        enabled: None,
        agent_access_enabled: None,
        onboarding_completed: None,
        block_sensitive_apps: None,
        project_agent_access: Some(revoke_a),
    })
    .await
    .unwrap();

    // Previously captured proj-a credential MUST be rejected immediately at the host daemon proxy,
    // even when calling HTTP directly (bypassing the shim).
    assert_eq!(
        rpc_call(&url_a, &tok_a, "t-a").await.status(),
        StatusCode::UNAUTHORIZED
    );
    // proj-b MUST remain authorized against the still-running daemon.
    assert_eq!(
        rpc_call(&url_b, &tok_b, "t-b").await.status(),
        StatusCode::OK
    );
    // The daemon saw exactly the three authorized calls, each rewritten to its own token.
    assert_eq!(fake.agent().commands().len(), 3);

    svc.shutdown_all().await;
    assert!(!fake.agent_running().await);
}

/// The real chain on a real iOS Simulator: the pinned agent-device CLI through the shim and the host proxy to the
/// local daemon. Project A's screenshot artifact downloads to disk; A's config naming B's session is refused.
/// Opt-in: `GOAT2_DEVICE_SIM_UDID=<udid> cargo test -p goat2-host-device real_agent_cli -- --ignored`.
#[tokio::test]
#[ignore = "needs a real iOS Simulator (GOAT2_DEVICE_SIM_UDID), Node.js and network for the agent-device install"]
async fn real_agent_cli_drives_only_its_own_session_through_the_proxy() {
    let udid = std::env::var("GOAT2_DEVICE_SIM_UDID").expect("set GOAT2_DEVICE_SIM_UDID");
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::new(tmp.path().to_path_buf(), "ui".to_owned());
    svc.configure(DeviceConfigureInput {
        enabled: Some(true),
        agent_access_enabled: Some(false),
        onboarding_completed: Some(true),
        block_sensitive_apps: None,
        project_agent_access: Some(BTreeMap::from([
            ("proj-a".to_owned(), Some(true)),
            ("proj-b".to_owned(), Some(true)),
        ])),
    })
    .await
    .unwrap();
    let mut infos = Vec::new();
    for (thread, project) in [("t-a", "proj-a"), ("t-b", "proj-b")] {
        svc.open(DeviceOpenInput {
            thread_id: thread.to_owned(),
            host_id: None,
            device_id: udid.clone(),
            platform: DevicePlatform::Ios,
            boot: Some(true),
        })
        .await
        .unwrap();
        infos.push(
            svc.agent_target(
                thread,
                LOCAL_DEVICE_HOST_ID,
                &udid,
                DevicePlatform::Ios,
                Some(project),
            )
            .await
            .unwrap(),
        );
    }
    let run = |args: Vec<String>| {
        tokio::process::Command::new(&infos[0].command)
            .args(args)
            .env("AGENT_DEVICE_NO_UPDATE_NOTIFIER", "1")
            .output()
    };
    // An agent's first command opens an app in its session (agent-device help: "open <app>").
    let mut open = vec!["open".to_owned(), "com.apple.Preferences".to_owned()];
    open.extend(infos[0].target_args.iter().cloned());
    open.push("--json".to_owned());
    let out = run(open).await.unwrap();
    assert!(
        out.status.success(),
        "open failed: {}",
        String::from_utf8_lossy(&out.stdout)
    );
    let shot = tmp.path().join("shot.png");
    let mut args = vec!["screenshot".to_owned(), shot.to_string_lossy().into_owned()];
    args.extend(infos[0].target_args.iter().cloned());
    args.push("--json".to_owned());
    let out = run(args.clone()).await.unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "screenshot failed: {stdout}");
    let png = std::fs::read(&shot).unwrap();
    assert_eq!(&png[..4], b"\x89PNG");

    let session_b = agent::agent_device_session("t-b", LOCAL_DEVICE_HOST_ID, &udid);
    let at = args.iter().position(|a| a == "--session").unwrap() + 1;
    args[at] = session_b;
    let out = run(args).await.unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        !out.status.success(),
        "project A drove project B's session: {stdout}"
    );
    assert!(stdout.contains("not open for this project"), "{stdout}");
    svc.shutdown_all().await;
}

#[tokio::test]
async fn physical_android_shutdown_is_rejected_before_hub_access() {
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::new(tmp.path().to_path_buf(), "tok".to_owned());
    svc.inner.lock().unwrap().state.devices.push(DeviceSummary {
        host_id: "local".into(),
        id: "physical-serial".into(),
        platform: DevicePlatform::Android,
        name: "phone".into(),
        version: String::new(),
        booted: true,
        physical: true,
        transport: Some("usb".into()),
        paused: Some(false),
        allow_control: Some(true),
        locked: Some(false),
        wait_auth: None,
    });
    let a = svc
        .shutdown_device(None, "physical-serial")
        .await
        .unwrap_err();
    let b = svc
        .shutdown_device_explicit(None, "physical-serial")
        .await
        .unwrap_err();
    assert_eq!(a.code, b.code);
    assert_ne!(a.code, "invalid_input");
}

#[tokio::test]
async fn emergency_stop_physical_sessions_revokes_tokens_pauses_and_returns_threads() {
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::new(tmp.path().to_path_buf(), "tok".to_owned());
    {
        let mut guard = svc.inner.lock().unwrap();
        guard
            .physical_ios_agent_tokens
            .insert("agent-tok-1".into(), Some("proj-1".into()));
        guard.state.devices.push(DeviceSummary {
            host_id: LOCAL_DEVICE_HOST_ID.into(),
            id: "iphone-phys-1".into(),
            platform: DevicePlatform::Ios,
            name: "Jun's iPhone".into(),
            version: "27.0".into(),
            booted: true,
            physical: true,
            transport: Some("usb".into()),
            paused: Some(false),
            allow_control: Some(true),
            locked: Some(false),
            wait_auth: None,
        });
        guard.state.sessions.push(DeviceSession {
            thread_id: "thread-phone-1".into(),
            host_id: LOCAL_DEVICE_HOST_ID.into(),
            device_id: "iphone-phys-1".into(),
            platform: DevicePlatform::Ios,
            opened_at: "2026-12-06T00:00:00Z".into(),
        });
    }
    let halted = svc.emergency_stop_physical_sessions().await;
    assert_eq!(halted, vec!["thread-phone-1".to_owned()]);
    let guard = svc.inner.lock().unwrap();
    assert!(guard.physical_ios_agent_tokens.is_empty());
    assert_eq!(guard.state.devices[0].paused, Some(true));
}
