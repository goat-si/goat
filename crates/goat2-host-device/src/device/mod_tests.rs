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

fn physical_android(serial: &str) -> DeviceSummary {
    DeviceSummary {
        host_id: LOCAL_DEVICE_HOST_ID.into(),
        id: serial.into(),
        platform: DevicePlatform::Android,
        name: "Pixel".into(),
        version: "Android 16.0".into(),
        booted: true,
        physical: true,
        transport: Some("usb".into()),
        paused: None,
        allow_control: None,
        locked: None,
        wait_auth: None,
    }
}

/// Emergency stop pauses physical Android; the pause survives discovery refreshes (which
/// rebuild summaries without it) until the person resumes the device.
#[tokio::test]
async fn emergency_android_pause_survives_refresh_until_operator_resume() {
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::new(tmp.path().to_path_buf(), "tok".to_owned());
    svc.inner
        .lock()
        .unwrap()
        .state
        .devices
        .push(physical_android("R5CT1"));
    svc.emergency_stop_physical_sessions().await;
    let refresh = |svc: &DeviceService| {
        svc.publish(true, |cur, _| {
            let mut next = cur.clone();
            next.devices = vec![physical_android("R5CT1")];
            next
        })
    };
    let paused = |state: &DeviceServiceState| state.devices[0].paused;
    assert_eq!(paused(&refresh(&svc)), Some(true));

    let mut events = svc.subscribe();
    let resumed = svc.resume_physical_android(None, "R5CT1").await.unwrap();
    assert_eq!(paused(&resumed), None);
    assert_eq!(paused(&events.try_recv().unwrap()), None);
    assert_eq!(
        paused(&refresh(&svc)),
        None,
        "resume is not undone by the next refresh"
    );

    let err = svc
        .resume_physical_android(None, "NOPE1")
        .await
        .unwrap_err();
    assert_eq!(err.code, "device_not_found");
}

#[test]
fn session_protection_covers_only_open_physical_ios_sessions() {
    let tmp = tempfile::tempdir().unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let svc = rt.block_on(async { DeviceService::new(tmp.path().to_path_buf(), "tok".to_owned()) });
    let mut guard = svc.inner.lock().unwrap();
    let phone = DeviceSummary {
        host_id: LOCAL_DEVICE_HOST_ID.into(),
        id: "00008140-001a2b3c4d5e6f7a".into(),
        platform: DevicePlatform::Ios,
        name: "iPhone".into(),
        version: "27.1".into(),
        booted: true,
        physical: true,
        transport: Some("usb".into()),
        paused: Some(false),
        allow_control: Some(false),
        locked: None,
        wait_auth: None,
    };
    guard.physical_ios_devices.push(phone);
    let session = |device_id: &str, platform| DeviceSession {
        thread_id: "thr".into(),
        host_id: LOCAL_DEVICE_HOST_ID.into(),
        device_id: device_id.into(),
        platform,
        opened_at: "2026-12-07T00:00:00Z".into(),
    };
    assert!(session_protected_physical_ios(&guard).is_empty());
    guard
        .state
        .sessions
        .push(session("SIM-1", DevicePlatform::Ios));
    guard
        .state
        .sessions
        .push(session("R5CT1", DevicePlatform::Android));
    guard
        .state
        .sessions
        .push(session("00008140-001a2b3c4d5e6f7a", DevicePlatform::Ios));
    assert_eq!(
        session_protected_physical_ios(&guard),
        std::collections::HashSet::from(["00008140-001A2B3C4D5E6F7A".to_owned()])
    );
}

/// Wave-2 P2: the presence watcher does nothing while disabled or unwatched, records a
/// baseline when a client starts listening, and refreshes only when attached phones change.
#[tokio::test]
async fn presence_watch_probes_only_when_watched_and_refreshes_on_change() {
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(
        tmp.path().to_path_buf(),
        "tok".to_owned(),
        test_support::FakeDeviceHost::new(vec![]),
    );
    let probes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let current = Arc::new(StdMutex::new(DevicePresence::default()));
    svc.set_presence_probe_for_test({
        let probes = probes.clone();
        let current = current.clone();
        Arc::new(move || {
            probes.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let now = current.lock().unwrap().clone();
            Box::pin(async move { now })
        })
    });
    let mut last = None;
    let probe_count = || probes.load(std::sync::atomic::Ordering::SeqCst);

    let _early = svc.subscribe();
    assert!(!svc.presence_tick(&mut last).await, "device support off");
    drop(_early);
    test_support::enable_device_support(&svc, false).await;
    assert!(!svc.presence_tick(&mut last).await, "no subscribers");
    assert_eq!(probe_count(), 0);

    let _sse = svc.subscribe();
    assert!(
        !svc.presence_tick(&mut last).await,
        "first tick is a baseline"
    );
    assert!(!svc.presence_tick(&mut last).await, "unchanged");
    assert_eq!(probe_count(), 2);
    let revision = svc.state().await.revision;
    current
        .lock()
        .unwrap()
        .ios
        .insert("00008140-001A2B3C4D5E6F7A".into());
    assert!(svc.presence_tick(&mut last).await, "plugged in -> refresh");
    assert!(svc.state().await.revision > revision);
    current
        .lock()
        .unwrap()
        .adb
        .insert("R5CT1:Unauthorized".into());
    assert!(
        svc.presence_tick(&mut last).await,
        "adb state change -> refresh"
    );
    drop(_sse);
    assert!(!svc.presence_tick(&mut last).await);
    assert_eq!(probe_count(), 4, "no probe once the last client left");
}

#[test]
fn presence_parsers_read_usbmuxd_serials_and_adb_states() {
    let xml = "<plist><dict><key>DeviceList</key><array><dict><key>Properties</key><dict><key>SerialNumber</key><string>00008140-001A2B3C4D5E6F7A</string></dict></dict><dict><key>Properties</key><dict><key>SerialNumber</key>\n <string>00008110-AAAA</string></dict></dict></array></dict></plist>";
    assert_eq!(
        parse_usbmuxd_serials(xml).into_iter().collect::<Vec<_>>(),
        vec![
            "00008110-AAAA".to_owned(),
            "00008140-001A2B3C4D5E6F7A".to_owned()
        ]
    );
    assert_eq!(
        parse_adb_presence("R5CT1\tdevice\nemulator-5554\toffline\n")
            .into_iter()
            .collect::<Vec<_>>(),
        vec![
            "R5CT1:Device".to_owned(),
            "emulator-5554:Offline".to_owned()
        ]
    );
}

#[tokio::test]
async fn pause_and_resume_simulator_and_android_preserve_session_and_block_agent_proxy() {
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::new(tmp.path().to_path_buf(), "tok".to_owned());
    let ios_sim = DeviceSummary {
        host_id: LOCAL_DEVICE_HOST_ID.into(),
        id: "SIM-IOS-1".into(),
        platform: DevicePlatform::Ios,
        name: "iPhone 18 Sim".into(),
        version: "iOS 27.0".into(),
        booted: true,
        physical: false,
        transport: None,
        paused: None,
        allow_control: None,
        locked: None,
        wait_auth: None,
    };
    let android_emu = DeviceSummary {
        host_id: LOCAL_DEVICE_HOST_ID.into(),
        id: "emulator-5554".into(),
        platform: DevicePlatform::Android,
        name: "Pixel Emu".into(),
        version: "Android 16.0".into(),
        booted: true,
        physical: false,
        transport: None,
        paused: None,
        allow_control: None,
        locked: None,
        wait_auth: None,
    };
    {
        let mut guard = svc.inner.lock().unwrap();
        guard.state.devices = vec![
            ios_sim.clone(),
            android_emu.clone(),
            physical_android("R5CT1"),
        ];
        guard.state.sessions = vec![
            DeviceSession {
                thread_id: "thr-1".into(),
                host_id: LOCAL_DEVICE_HOST_ID.into(),
                device_id: "SIM-IOS-1".into(),
                platform: DevicePlatform::Ios,
                opened_at: "2026-12-07T00:00:00Z".into(),
            },
            DeviceSession {
                thread_id: "thr-1".into(),
                host_id: LOCAL_DEVICE_HOST_ID.into(),
                device_id: "emulator-5554".into(),
                platform: DevicePlatform::Android,
                opened_at: "2026-12-07T00:00:01Z".into(),
            },
            DeviceSession {
                thread_id: "thr-1".into(),
                host_id: LOCAL_DEVICE_HOST_ID.into(),
                device_id: "R5CT1".into(),
                platform: DevicePlatform::Android,
                opened_at: "2026-12-07T00:00:02Z".into(),
            },
        ];
    }

    for id in ["SIM-IOS-1", "emulator-5554", "R5CT1"] {
        let paused = svc.pause_device(None, id).await.unwrap();
        assert_eq!(
            paused.sessions.len(),
            3,
            "pause must preserve active session card"
        );
        let dev = paused.devices.iter().find(|d| d.id == id).unwrap();
        assert_eq!(dev.paused, Some(true));
        assert!(svc.agent_proxy.is_device_paused(LOCAL_DEVICE_HOST_ID, id));
    }

    // Discovery refresh rebuilds summaries without paused flag; overlay keeps all 3 paused.
    let refreshed = svc.publish(true, |cur, _| {
        let mut next = cur.clone();
        next.devices = vec![
            ios_sim.clone(),
            android_emu.clone(),
            physical_android("R5CT1"),
        ];
        next
    });
    for id in ["SIM-IOS-1", "emulator-5554", "R5CT1"] {
        let dev = refreshed.devices.iter().find(|d| d.id == id).unwrap();
        assert_eq!(dev.paused, Some(true));
    }

    // Resume clears paused flag and proxy block cleanly.
    for id in ["SIM-IOS-1", "emulator-5554"] {
        let resumed = svc.resume_device(None, id).await.unwrap();
        let dev = resumed.devices.iter().find(|d| d.id == id).unwrap();
        assert_eq!(dev.paused, None);
        assert!(!svc.agent_proxy.is_device_paused(LOCAL_DEVICE_HOST_ID, id));
    }
    let resumed_android = svc.resume_physical_android(None, "R5CT1").await.unwrap();
    assert_eq!(
        resumed_android
            .devices
            .iter()
            .find(|d| d.id == "R5CT1")
            .unwrap()
            .paused,
        None
    );
    assert!(
        !svc.agent_proxy
            .is_device_paused(LOCAL_DEVICE_HOST_ID, "R5CT1")
    );

    assert_eq!(
        svc.pause_device(None, "MISSING").await.unwrap_err().code,
        "device_not_found"
    );
    assert_eq!(
        svc.resume_device(None, "MISSING").await.unwrap_err().code,
        "device_not_found"
    );
}

#[tokio::test]
async fn and01_android_avd_alias_resolves_open_screenshot_warm_reopen_and_close() {
    use super::test_support::{FakeDeviceHost, FakeHubDevice, enable_device_support};

    let fake = FakeDeviceHost::with_android(vec![FakeHubDevice::android("goat-dev", "goat-dev")]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(tmp.path().to_path_buf(), "ui-tok".to_owned(), fake.clone());
    enable_device_support(&svc, true).await;

    // 1. Cold boot by AVD name 'goat-dev' opens running serial 'emulator-5554'.
    let session = svc
        .open(DeviceOpenInput {
            thread_id: "t-and01".to_owned(),
            host_id: None,
            device_id: "goat-dev".to_owned(),
            platform: DevicePlatform::Android,
            boot: Some(true),
        })
        .await
        .expect("cold open by AVD name succeeds");
    assert_eq!(session.device_id, "emulator-5554");

    // 2. Screenshot by AVD name 'goat-dev' AND by running serial 'emulator-5554' both work.
    let shot_avd = svc
        .screenshot(None, "goat-dev")
        .await
        .expect("screenshot by AVD alias 'goat-dev' must resolve to 'emulator-5554'");
    assert!(!shot_avd.bytes.is_empty());
    let shot_serial = svc
        .screenshot(None, "emulator-5554")
        .await
        .expect("screenshot by running serial 'emulator-5554' must work");
    assert!(!shot_serial.bytes.is_empty());

    // 3. Close (detach, shutdown=false) by AVD name 'goat-dev' closes the 'emulator-5554' session.
    svc.close(DeviceCloseInput {
        thread_id: "t-and01".to_owned(),
        host_id: None,
        device_id: Some("goat-dev".to_owned()),
        shutdown: Some(false),
    })
    .await
    .expect("detach close by AVD alias must succeed");
    assert!(
        svc.sessions_for_thread("t-and01").await.is_empty(),
        "close by AVD alias 'goat-dev' must actually close 'emulator-5554' (not silent no-op)"
    );
    assert!(
        svc.inner.lock().unwrap().android_avd_aliases.is_empty(),
        "close must clean up the AVD alias once no sessions remain for emulator-5554"
    );

    // 4. Warm reopen by AVD name 'goat-dev' while 'emulator-5554' is still booted succeeds.
    let warm = svc
        .open(DeviceOpenInput {
            thread_id: "t-and01".to_owned(),
            host_id: None,
            device_id: "goat-dev".to_owned(),
            platform: DevicePlatform::Android,
            boot: Some(true),
        })
        .await
        .expect("warm open by AVD alias 'goat-dev' must resolve to booted 'emulator-5554'");
    assert_eq!(warm.device_id, "emulator-5554");

    // 5. Close with shutdown=true by AVD name 'goat-dev' shuts down 'emulator-5554' and cleans up.
    svc.close(DeviceCloseInput {
        thread_id: "t-and01".to_owned(),
        host_id: None,
        device_id: Some("goat-dev".to_owned()),
        shutdown: Some(true),
    })
    .await
    .expect("shutdown close by AVD alias 'goat-dev' must succeed");
    assert!(svc.sessions_for_thread("t-and01").await.is_empty());
    assert!(
        svc.inner.lock().unwrap().android_avd_aliases.is_empty(),
        "shutdown close must clean up the AVD alias"
    );
    assert_eq!(
        fake.hub().log().shutdowns,
        vec!["emulator-5554".to_owned()],
        "close(shutdown: true) by AVD alias must actually shut down emulator-5554"
    );
}

#[tokio::test]
async fn and01_alias_resolves_pause_resume_agent_target_and_refuses_ambiguous_names() {
    use super::test_support::{FakeDeviceHost, FakeHubDevice, enable_device_support};

    let fake = FakeDeviceHost::with_android(vec![FakeHubDevice::android("goat-dev", "goat-dev")]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(tmp.path().to_path_buf(), "ui-tok".to_owned(), fake.clone());
    enable_device_support(&svc, true).await;

    svc.open(DeviceOpenInput {
        thread_id: "t-a1".to_owned(),
        host_id: None,
        device_id: "goat-dev".to_owned(),
        platform: DevicePlatform::Android,
        boot: Some(true),
    })
    .await
    .unwrap();

    // pause_device & resume_device accept the AVD alias 'goat-dev'.
    let paused = svc.pause_device(None, "goat-dev").await.unwrap();
    assert_eq!(
        paused
            .devices
            .iter()
            .find(|d| d.id == "emulator-5554")
            .unwrap()
            .paused,
        Some(true)
    );
    let resumed = svc.resume_device(None, "goat-dev").await.unwrap();
    assert_eq!(
        resumed
            .devices
            .iter()
            .find(|d| d.id == "emulator-5554")
            .unwrap()
            .paused,
        None
    );

    // agent_target resolves 'goat-dev' -> canonical serial 'emulator-5554'.
    let target_info = svc
        .agent_target(
            "t-a1",
            LOCAL_DEVICE_HOST_ID,
            "goat-dev",
            DevicePlatform::Android,
            None,
        )
        .await
        .expect("agent_target must resolve AVD alias 'goat-dev' to 'emulator-5554'");
    assert!(
        target_info.target_args.iter().any(|a| a == "emulator-5554"),
        "agent_target target_args must use canonical serial: {:?}",
        target_info.target_args
    );

    // Ambiguity guard: when two booted emulators share the name 'goat-dev', alias resolution
    // refuses to silently route to one emulator.
    svc.publish(true, |cur, _| {
        let mut next = cur.clone();
        next.devices.push(DeviceSummary {
            host_id: LOCAL_DEVICE_HOST_ID.to_owned(),
            id: "emulator-5556".to_owned(),
            platform: DevicePlatform::Android,
            name: "goat-dev".to_owned(),
            version: "Android 15".to_owned(),
            booted: true,
            physical: false,
            transport: None,
            paused: None,
            allow_control: None,
            locked: None,
            wait_auth: None,
        });
        next
    });
    assert_eq!(
        svc.resolve_device_alias(LOCAL_DEVICE_HOST_ID, "goat-dev"),
        "goat-dev",
        "ambiguous AVD name across two booted emulators must not silently resolve to one"
    );
}
