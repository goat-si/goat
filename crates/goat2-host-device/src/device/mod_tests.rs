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
async fn config_defaults_on_lazily_and_persists_atomically() {
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::new(tmp.path().to_path_buf(), "tok".to_owned());
    let initial = svc.state().await;
    // Fresh install (no config.json): Phone Use is on, agents may drive devices, nothing is started yet.
    assert!(!config::config_file_path(tmp.path()).exists());
    assert_eq!(initial.host_status, DeviceHostStatus::Idle);
    assert!(!initial.onboarding_completed);
    assert!(initial.agent_access_enabled);
    assert!(!initial.block_sensitive_apps);
    assert!(!svc.block_sensitive_apps());
    assert!(svc.agent_access_allowed().await);
    assert!(initial.devices.is_empty() && initial.sessions.is_empty());

    let updated = svc
        .configure(DeviceConfigureInput {
            enabled: Some(false),
            agent_access_enabled: Some(true),
            onboarding_completed: Some(true),
            block_sensitive_apps: Some(true),
            ..Default::default()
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
    assert_eq!(
        s.host_status,
        DeviceHostStatus::Disabled,
        "saved opt-out survives reload"
    );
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
    // A fake host that lists nothing: on the real one, a simulator with this id would be erased.
    let fake = super::test_support::FakeDeviceHost::new(Vec::new());
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(tmp.path().to_path_buf(), "tok".to_owned(), fake);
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
async fn revocation_blocks_agent_target_and_enforces_project_overrides() {
    use super::test_support::{FakeDeviceHost, FakeHubDevice};

    let udid = "0A7ED22A-DD38-470E-8CAC-A0F706BDA4FB";
    let fake = FakeDeviceHost::new(vec![FakeHubDevice::ios(udid, "iPhone 16").booted()]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(tmp.path().to_path_buf(), "tok".to_owned(), fake);

    // Host default off, explicit allow on proj-b only.
    let mut overrides = BTreeMap::new();
    overrides.insert("proj-b".to_owned(), Some(true));
    let state = svc
        .configure(DeviceConfigureInput {
            enabled: Some(true),
            agent_access_enabled: Some(false),
            onboarding_completed: Some(true),
            project_agent_access: Some(overrides),
            ..Default::default()
        })
        .await
        .unwrap();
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
            udid,
            DevicePlatform::Ios,
            Some("proj-a"),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, "permission_denied");
    assert_eq!(err.reason, "device_access_disabled");

    svc.open(DeviceOpenInput {
        thread_id: "t-2".to_owned(),
        host_id: None,
        device_id: udid.to_owned(),
        platform: DevicePlatform::Ios,
        boot: Some(true),
    })
    .await
    .unwrap();
    let target = svc
        .agent_target(
            "t-2",
            LOCAL_DEVICE_HOST_ID,
            udid,
            DevicePlatform::Ios,
            Some("proj-b"),
        )
        .await
        .unwrap();
    assert!(target.command.is_empty());
    assert!(target.target_args.is_empty());
    assert!(target.quick_start.contains("screen.phone("));
    assert!(!target.quick_start.contains("agent-device"));

    // Removing the last explicit allow leaves zero allowed projects.
    let mut remove_b = BTreeMap::new();
    remove_b.insert("proj-b".to_owned(), None);
    let _ = svc
        .configure(DeviceConfigureInput {
            project_agent_access: Some(remove_b),
            ..Default::default()
        })
        .await;
    assert!(!svc.agent_access_allowed_for(Some("proj-b")).await);
    svc.shutdown_all().await;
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

/// Two simulators may share a name: a stopped one prunes only its own UUID's record, never the
/// record of a running GOAT-booted simulator with the same name. A physical device that shows up
/// as booting never gets a record.
#[test]
fn with_boot_records_prunes_simulators_by_uuid_and_never_records_physical_devices() {
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::new(tmp.path().to_path_buf(), "tok".to_owned());
    let base = svc.inner.lock().unwrap().state.clone();
    let sim = |id: &str, booted: bool| DeviceSummary {
        host_id: "local".to_owned(),
        id: id.to_owned(),
        platform: DevicePlatform::Ios,
        name: "iPhone 17".to_owned(),
        version: "iOS 26.0".to_owned(),
        booted,
        physical: false,
        transport: None,
        paused: None,
        allow_control: None,
        locked: None,
        wait_auth: None,
    };
    let owned = "11111111-1111-4111-8111-111111111111";
    let other = "22222222-2222-4222-8222-222222222222";
    let mut booting = base.clone();
    booting.booting_devices = Some(vec![BootingDevice {
        device: sim(owned, false),
        thread_id: "t-1".to_owned(),
    }]);
    let s1 = with_boot_records(&base, booting, false);
    assert_eq!(s1.booted_by.as_ref().unwrap().len(), 1);

    // The boot ends: its in-flight record goes, and open records the booted simulator itself.
    let record = s1.booted_by.as_ref().unwrap()[0].clone();
    let mut ended = s1.clone();
    ended.booting_devices = Some(Vec::new());
    let mut confirmed = with_boot_records(&s1, ended, false);
    assert!(confirmed.booted_by.as_ref().unwrap().is_empty());
    confirmed.booted_by = Some(vec![record]);

    let mut listed = confirmed.clone();
    listed.devices = vec![sim(owned, true), sim(other, false)];
    let s2 = with_boot_records(&confirmed, listed, true);
    let records = s2.booted_by.as_ref().unwrap();
    assert_eq!(
        records.len(),
        1,
        "a same-name stopped simulator pruned the record"
    );
    assert_eq!(records[0].device_id, owned);

    let mut stopped = s2.clone();
    stopped.devices = vec![sim(owned, false), sim(other, false)];
    let s3 = with_boot_records(&s2, stopped, true);
    assert!(s3.booted_by.as_ref().unwrap().is_empty());

    let mut phone = sim("00008110-000A1B2C3D4E5F6G", false);
    phone.physical = true;
    let mut physical_booting = base.clone();
    physical_booting.booting_devices = Some(vec![BootingDevice {
        device: phone,
        thread_id: "t-2".to_owned(),
    }]);
    let s4 = with_boot_records(&base, physical_booting, false);
    assert!(s4.booted_by.as_ref().unwrap().is_empty());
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

/// One emergency stop halts every live phone session: physical, iOS Simulator, Android Emulator
/// and a device on another host, not only physical phones.
#[tokio::test]
async fn emergency_stop_halts_simulator_emulator_and_remote_sessions_too() {
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::new(tmp.path().to_path_buf(), "tok".to_owned());
    let summary = |host: &str, id: &str, platform: DevicePlatform, physical: bool| DeviceSummary {
        host_id: host.into(),
        id: id.into(),
        platform,
        name: id.into(),
        version: "1".into(),
        booted: true,
        physical,
        transport: None,
        paused: None,
        allow_control: None,
        locked: None,
        wait_auth: None,
    };
    let session = |thread: &str, host: &str, id: &str, platform: DevicePlatform| DeviceSession {
        thread_id: thread.into(),
        host_id: host.into(),
        device_id: id.into(),
        platform,
        opened_at: "2026-12-09T00:00:00Z".into(),
    };
    {
        let mut guard = svc.inner.lock().unwrap();
        guard.state.devices.push(summary(
            LOCAL_DEVICE_HOST_ID,
            "SIM-1",
            DevicePlatform::Ios,
            false,
        ));
        guard.state.devices.push(summary(
            LOCAL_DEVICE_HOST_ID,
            "emulator-5554",
            DevicePlatform::Android,
            false,
        ));
        guard.state.devices.push(summary(
            "mac-mini",
            "REMOTE-SIM",
            DevicePlatform::Ios,
            false,
        ));
        guard.state.devices.push(summary(
            LOCAL_DEVICE_HOST_ID,
            "IDLE-SIM",
            DevicePlatform::Ios,
            false,
        ));
        guard.state.sessions.push(session(
            "t-sim",
            LOCAL_DEVICE_HOST_ID,
            "SIM-1",
            DevicePlatform::Ios,
        ));
        guard.state.sessions.push(session(
            "t-emu",
            LOCAL_DEVICE_HOST_ID,
            "emulator-5554",
            DevicePlatform::Android,
        ));
        guard.state.sessions.push(session(
            "t-remote",
            "mac-mini",
            "REMOTE-SIM",
            DevicePlatform::Ios,
        ));
        guard.state.sessions.push(session(
            "t-gone",
            "mac-mini",
            "UNLISTED",
            DevicePlatform::Android,
        ));
    }
    let halted = svc.emergency_stop_physical_sessions().await;
    assert_eq!(halted, vec!["t-emu", "t-gone", "t-remote", "t-sim"]);
    let guard = svc.inner.lock().unwrap();
    let paused = |host: &str, id: &str| {
        guard
            .state
            .devices
            .iter()
            .find(|d| d.host_id == host && d.id == id)
            .and_then(|d| d.paused)
    };
    assert_eq!(paused(LOCAL_DEVICE_HOST_ID, "SIM-1"), Some(true));
    assert_eq!(paused(LOCAL_DEVICE_HOST_ID, "emulator-5554"), Some(true));
    assert_eq!(paused("mac-mini", "REMOTE-SIM"), Some(true));
    assert_eq!(
        paused(LOCAL_DEVICE_HOST_ID, "IDLE-SIM"),
        None,
        "no session, nothing to halt"
    );
    for key in [
        (LOCAL_DEVICE_HOST_ID, "SIM-1"),
        (LOCAL_DEVICE_HOST_ID, "emulator-5554"),
        ("mac-mini", "REMOTE-SIM"),
        ("mac-mini", "UNLISTED"),
    ] {
        assert!(
            guard
                .paused_devices
                .contains(&(key.0.to_owned(), key.1.to_owned())),
            "{key:?} stays paused across discovery refreshes"
        );
    }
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
    test_support::disable_device_support(&svc).await;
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

/// C4 review P1: device support is on by default, and the host's phone-policy watcher subscribes to device events at
/// startup. Until someone asks for devices, a subscriber and a changing set of attached phones must not probe
/// usbmuxd/adb, list devices or start the hub. Turning device support off clears the request again.
#[tokio::test]
async fn fresh_default_does_no_discovery_until_devices_are_requested() {
    let tmp = tempfile::tempdir().unwrap();
    let host = test_support::FakeDeviceHost::new(vec![
        test_support::FakeHubDevice::ios("SIM-1", "iPhone Sim").booted(),
    ]);
    let svc = DeviceService::with_host(tmp.path().to_path_buf(), "tok".to_owned(), host.clone());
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
    let probe_count = || probes.load(std::sync::atomic::Ordering::SeqCst);
    let mut last = None;

    let _internal_watcher = svc.subscribe();
    assert_eq!(svc.state().await.host_status, DeviceHostStatus::Idle);
    for serial in ["00008140-001A2B3C4D5E6F7A", "00008110-AAAA"] {
        current.lock().unwrap().ios.insert(serial.into());
        assert!(!svc.presence_tick(&mut last).await);
    }
    assert_eq!(
        probe_count(),
        0,
        "no usbmuxd/adb probe before a device request"
    );
    assert_eq!(host.hub_starts(), 0, "no hub before a device request");
    assert_eq!(svc.state().await.host_status, DeviceHostStatus::Idle);

    // The first full list is the request: the hub starts and presence watching begins.
    svc.list(false, None).await.unwrap();
    assert_eq!(host.hub_starts(), 1);
    assert!(!svc.presence_tick(&mut last).await, "baseline");
    assert_eq!(probe_count(), 1);

    // Device support off clears the request: no probe while it is off.
    test_support::disable_device_support(&svc).await;
    assert!(!svc.presence_tick(&mut last).await);
    assert_eq!(probe_count(), 1, "no probe while device support is off");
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
async fn pause_and_resume_simulator_and_android_preserve_session() {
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

    // Resume clears paused flag cleanly.
    for id in ["SIM-IOS-1", "emulator-5554"] {
        let resumed = svc.resume_device(None, id).await.unwrap();
        let dev = resumed.devices.iter().find(|d| d.id == id).unwrap();
        assert_eq!(dev.paused, None);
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

    assert_eq!(
        svc.pause_device(None, "MISSING").await.unwrap_err().code,
        "device_not_found"
    );
    assert_eq!(
        svc.resume_device(None, "MISSING").await.unwrap_err().code,
        "device_not_found"
    );
}

/// #6553: an emulator already running on a console port outside adb's default range (DESKTOP-7ITA50E: 5690, with
/// Windows excluding 5489-5688) is attached by its serial and by its AVD name, without a boot.
#[tokio::test]
async fn a_running_emulator_on_another_console_port_is_attached_by_serial_and_name() {
    use super::test_support::{FakeDeviceHost, FakeHubDevice, enable_device_support};

    let fake = FakeDeviceHost::with_android(vec![
        FakeHubDevice::android("emulator-5690", "goat-dev").booted(),
    ]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(tmp.path().to_path_buf(), "ui-tok".to_owned(), fake.clone());
    enable_device_support(&svc, true).await;

    for (thread, requested) in [("t-serial", "emulator-5690"), ("t-name", "goat-dev")] {
        let session = svc
            .open(DeviceOpenInput {
                thread_id: thread.to_owned(),
                host_id: None,
                device_id: requested.to_owned(),
                platform: DevicePlatform::Android,
                boot: Some(true),
            })
            .await
            .unwrap_or_else(|err| panic!("open {requested}: {err:?}"));
        assert_eq!(session.device_id, "emulator-5690", "{requested}");
    }
    assert!(
        fake.hub().log().boots.is_empty(),
        "a running emulator is never booted again"
    );
    let shot = svc
        .screenshot(None, "emulator-5690")
        .await
        .expect("screenshot by serial");
    assert!(!shot.bytes.is_empty());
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
    assert!(target_info.command.is_empty());
    assert!(target_info.target_args.is_empty());
    assert!(
        target_info.quick_start.contains("emulator-5554"),
        "agent_target quick_start must reference canonical serial: {}",
        target_info.quick_start
    );
    assert!(
        target_info.quick_start.contains("screen.phone("),
        "agent_target quick_start must guide screen.phone(): {}",
        target_info.quick_start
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

#[derive(Default)]
struct FakePhoneEngineBridge {
    emergency_stopped: std::sync::atomic::AtomicBool,
    stopped_devices: StdMutex<std::collections::HashSet<String>>,
    resumed_devices: StdMutex<Vec<String>>,
    resume_all_calls: std::sync::atomic::AtomicUsize,
}

impl FakePhoneEngineBridge {
    fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn set_emergency_stopped(&self, stopped: bool) {
        self.emergency_stopped
            .store(stopped, std::sync::atomic::Ordering::SeqCst);
    }

    fn stop_device(&self, device_id: &str) {
        self.stopped_devices
            .lock()
            .unwrap()
            .insert(device_id.to_owned());
    }

    fn resumed_devices(&self) -> Vec<String> {
        self.resumed_devices.lock().unwrap().clone()
    }

    fn resume_all_count(&self) -> usize {
        self.resume_all_calls
            .load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[async_trait::async_trait]
impl PhoneEngineBridge for FakePhoneEngineBridge {
    fn is_emergency_stopped(&self) -> bool {
        self.emergency_stopped
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    fn is_device_stopped(&self, device_id: &str) -> bool {
        self.stopped_devices.lock().unwrap().contains(device_id)
    }

    async fn resume_device(&self, device_id: &str) {
        self.stopped_devices.lock().unwrap().remove(device_id);
        self.resumed_devices
            .lock()
            .unwrap()
            .push(device_id.to_owned());
    }

    async fn resume_all(&self) {
        self.emergency_stopped
            .store(false, std::sync::atomic::Ordering::SeqCst);
        self.stopped_devices.lock().unwrap().clear();
        self.resume_all_calls
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
}

#[tokio::test]
async fn sim14_phone_engine_bridge_overlay_reflects_emergency_stop_in_state_list_and_sse() {
    use super::test_support::{FakeDeviceHost, FakeHubDevice, enable_device_support};

    let udid = "0A7ED22A-DD38-470E-8CAC-A0F706BDA4FB";
    let fake = FakeDeviceHost::new(vec![FakeHubDevice::ios(udid, "iPhone 16").booted()]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(tmp.path().to_path_buf(), "tok".to_owned(), fake);
    enable_device_support(&svc, true).await;

    let bridge = FakePhoneEngineBridge::new();
    svc.attach_phone_bridge(bridge.clone());

    assert_eq!(svc.state().await.devices[0].paused, None);
    let mut events = svc.subscribe();

    bridge.set_emergency_stopped(true);
    svc.notify_state_changed();

    let sse_stopped = events
        .try_recv()
        .expect("notify_state_changed must broadcast SSE with bridge overlay");
    assert_eq!(sse_stopped.devices[0].paused, Some(true));
    assert_eq!(svc.state().await.devices[0].paused, Some(true));
    assert_eq!(
        svc.list(false, None).await.unwrap().devices[0].paused,
        Some(true)
    );

    let mut events_after_list = svc.subscribe();
    svc.resume_all_devices().await;
    assert_eq!(bridge.resume_all_count(), 1);
    let sse_resumed = events_after_list
        .try_recv()
        .expect("resume_all_devices must broadcast SSE");
    assert_eq!(sse_resumed.devices[0].paused, None);
    assert_eq!(svc.state().await.devices[0].paused, None);
    assert_eq!(svc.list(false, None).await.unwrap().devices[0].paused, None);
}

#[tokio::test]
async fn sim14_resume_device_and_resume_physical_android_forward_to_phone_engine_bridge() {
    use super::test_support::{FakeDeviceHost, FakeHubDevice, enable_device_support};

    let fake = FakeDeviceHost::with_android(vec![FakeHubDevice::android("goat-dev", "goat-dev")]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(tmp.path().to_path_buf(), "tok".to_owned(), fake);
    enable_device_support(&svc, true).await;

    svc.open(DeviceOpenInput {
        thread_id: "t-sim14".to_owned(),
        host_id: None,
        device_id: "goat-dev".to_owned(),
        platform: DevicePlatform::Android,
        boot: Some(true),
    })
    .await
    .unwrap();

    let bridge = FakePhoneEngineBridge::new();
    svc.attach_phone_bridge(bridge.clone());

    bridge.stop_device("emulator-5554");
    assert_eq!(
        svc.state()
            .await
            .devices
            .iter()
            .find(|d| d.id == "emulator-5554")
            .unwrap()
            .paused,
        Some(true)
    );

    // Resuming by AVD alias must forward the canonical runtime device id to the bridge.
    let resumed_emu = svc.resume_device(None, "goat-dev").await.unwrap();
    assert_eq!(
        resumed_emu
            .devices
            .iter()
            .find(|d| d.id == "emulator-5554")
            .unwrap()
            .paused,
        None
    );
    assert_eq!(bridge.resumed_devices(), vec!["emulator-5554".to_owned()]);

    // Physical Android resume also forwards to the phone engine bridge.
    svc.inner
        .lock()
        .unwrap()
        .state
        .devices
        .push(physical_android("R5CT-BRIDGE"));
    bridge.stop_device("R5CT-BRIDGE");
    assert_eq!(
        svc.state()
            .await
            .devices
            .iter()
            .find(|d| d.id == "R5CT-BRIDGE")
            .unwrap()
            .paused,
        Some(true)
    );
    let resumed_phys = svc
        .resume_physical_android(None, "R5CT-BRIDGE")
        .await
        .unwrap();
    assert_eq!(
        resumed_phys
            .devices
            .iter()
            .find(|d| d.id == "R5CT-BRIDGE")
            .unwrap()
            .paused,
        None
    );
    assert_eq!(
        bridge.resumed_devices(),
        vec!["emulator-5554".to_owned(), "R5CT-BRIDGE".to_owned()]
    );
}

#[tokio::test]
async fn sim14_resume_all_devices_clears_all_device_pauses_and_notifies_bridge() {
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::new(tmp.path().to_path_buf(), "tok".to_owned());
    let bridge = FakePhoneEngineBridge::new();
    svc.attach_phone_bridge(bridge.clone());

    {
        let mut guard = svc.inner.lock().unwrap();
        guard.state.devices = vec![
            DeviceSummary {
                host_id: LOCAL_DEVICE_HOST_ID.into(),
                id: "iphone-phys-all".into(),
                platform: DevicePlatform::Ios,
                name: "iPhone".into(),
                version: "27.0".into(),
                booted: true,
                physical: true,
                transport: Some("usb".into()),
                paused: Some(true),
                allow_control: Some(true),
                locked: Some(false),
                wait_auth: None,
            },
            physical_android("R5CT-ALL"),
            DeviceSummary {
                host_id: LOCAL_DEVICE_HOST_ID.into(),
                id: "SIM-ALL".into(),
                platform: DevicePlatform::Ios,
                name: "Sim".into(),
                version: "iOS 27.0".into(),
                booted: true,
                physical: false,
                transport: None,
                paused: Some(true),
                allow_control: None,
                locked: None,
                wait_auth: None,
            },
            DeviceSummary {
                host_id: LOCAL_DEVICE_HOST_ID.into(),
                id: "emulator-5554".into(),
                platform: DevicePlatform::Android,
                name: "Pixel Emu".into(),
                version: "Android 16.0".into(),
                booted: true,
                physical: false,
                transport: None,
                paused: Some(true),
                allow_control: None,
                locked: None,
                wait_auth: None,
            },
        ];
        guard
            .paused_devices
            .insert((LOCAL_DEVICE_HOST_ID.into(), "R5CT-ALL".into()));
        guard
            .paused_devices
            .insert((LOCAL_DEVICE_HOST_ID.into(), "SIM-ALL".into()));
        guard
            .paused_devices
            .insert((LOCAL_DEVICE_HOST_ID.into(), "emulator-5554".into()));
    }
    bridge.set_emergency_stopped(true);
    let mut events = svc.subscribe();

    svc.resume_all_devices().await;
    assert_eq!(bridge.resume_all_count(), 1);
    assert!(svc.inner.lock().unwrap().paused_devices.is_empty());

    let evt = events
        .try_recv()
        .expect("resume_all_devices must broadcast SSE");
    let state = svc.state().await;
    for snapshot in [&evt, &state] {
        let ios = snapshot
            .devices
            .iter()
            .find(|d| d.id == "iphone-phys-all")
            .unwrap();
        assert_eq!(ios.paused, Some(false));
        for id in ["R5CT-ALL", "SIM-ALL", "emulator-5554"] {
            let dev = snapshot.devices.iter().find(|d| d.id == id).unwrap();
            assert_eq!(dev.paused, None, "{id} must be unpaused after resume_all");
        }
    }
}

#[tokio::test]
async fn h2_11_emergency_stop_physical_sessions_broadcasts_sse_for_physical_android_only() {
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::new(tmp.path().to_path_buf(), "tok".to_owned());
    svc.inner
        .lock()
        .unwrap()
        .state
        .devices
        .push(physical_android("R5CT-ONLY-ANDROID"));

    let rev_before = svc.state().await.revision;
    let mut events = svc.subscribe();

    let halted_threads = svc.emergency_stop_physical_sessions().await;
    assert!(halted_threads.is_empty());

    let evt = events
        .try_recv()
        .expect("H2-11: emergency stop must broadcast SSE when only physical Android is halted");
    assert!(evt.revision > rev_before);
    assert_eq!(evt.devices[0].paused, Some(true));
}

/// AND-16: `device.close({ shutdown: true })` from the only thread holding an Android emulator
/// shuts it down even when the emulator was started outside GOAT (a person's `emulator -avd`).
#[tokio::test]
async fn and16_close_shutdown_stops_externally_started_emulator_held_by_one_thread() {
    use super::test_support::{FakeDeviceHost, FakeHubDevice, enable_device_support};

    let fake = FakeDeviceHost::with_android(vec![
        FakeHubDevice::android("emulator-5554", "goat-dev").booted(),
    ]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(tmp.path().to_path_buf(), "ui-tok".to_owned(), fake.clone());
    enable_device_support(&svc, true).await;

    let session = svc
        .open(DeviceOpenInput {
            thread_id: "t-and16".to_owned(),
            host_id: None,
            device_id: "goat-dev".to_owned(),
            platform: DevicePlatform::Android,
            boot: Some(true),
        })
        .await
        .expect("open of a running external emulator by AVD name");
    assert_eq!(session.device_id, "emulator-5554");
    assert!(
        fake.hub().log().boots.is_empty(),
        "already running: no boot"
    );

    svc.close(DeviceCloseInput {
        thread_id: "t-and16".to_owned(),
        host_id: None,
        device_id: Some("goat-dev".to_owned()),
        shutdown: Some(true),
    })
    .await
    .expect("close(shutdown: true) by the only holder must shut the emulator down");
    assert_eq!(fake.hub().log().shutdowns, vec!["emulator-5554".to_owned()]);
    assert!(svc.sessions_for_thread("t-and16").await.is_empty());
}

/// AND-16: a thread may not shut down an emulator it did not boot while another thread still has
/// it open; nothing is closed or shut down and the refusal is `unsupported`.
#[tokio::test]
async fn and16_close_shutdown_refuses_external_emulator_shared_with_another_thread() {
    use super::test_support::{FakeDeviceHost, FakeHubDevice, enable_device_support};

    let fake = FakeDeviceHost::with_android(vec![
        FakeHubDevice::android("emulator-5554", "goat-dev").booted(),
    ]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(tmp.path().to_path_buf(), "ui-tok".to_owned(), fake.clone());
    enable_device_support(&svc, true).await;
    for thread in ["t-a", "t-b"] {
        svc.open(DeviceOpenInput {
            thread_id: thread.to_owned(),
            host_id: None,
            device_id: "emulator-5554".to_owned(),
            platform: DevicePlatform::Android,
            boot: Some(true),
        })
        .await
        .unwrap();
    }
    let err = svc
        .close(DeviceCloseInput {
            thread_id: "t-a".to_owned(),
            host_id: None,
            device_id: Some("emulator-5554".to_owned()),
            shutdown: Some(true),
        })
        .await
        .unwrap_err();
    assert_eq!(
        (err.code, err.reason.as_str()),
        ("device_action_unavailable", "unsupported")
    );
    assert!(fake.hub().log().shutdowns.is_empty());
    assert_eq!(svc.sessions_for_thread("t-a").await.len(), 1);
    assert_eq!(svc.sessions_for_thread("t-b").await.len(), 1);
}

/// AND-19: after the emulator is killed outside GOAT the AVD is listed again under its name;
/// closing by that AVD name must still close the session held on its old `emulator-*` serial
/// instead of leaving it in `open[]`.
#[tokio::test]
async fn and19_close_by_avd_name_after_external_kill_prunes_stale_serial_session() {
    use super::test_support::{FakeDeviceHost, FakeHubDevice, enable_device_support};

    for shutdown in [false, true] {
        let fake =
            FakeDeviceHost::with_android(vec![FakeHubDevice::android("goat-dev", "goat-dev")]);
        let tmp = tempfile::tempdir().unwrap();
        let svc =
            DeviceService::with_host(tmp.path().to_path_buf(), "ui-tok".to_owned(), fake.clone());
        enable_device_support(&svc, true).await;
        let session = svc
            .open(DeviceOpenInput {
                thread_id: "t-and19".to_owned(),
                host_id: None,
                device_id: "goat-dev".to_owned(),
                platform: DevicePlatform::Android,
                boot: Some(true),
            })
            .await
            .unwrap();
        assert_eq!(session.device_id, "emulator-5554");

        assert!(fake.hub().simulate_external_emulator_exit("emulator-5554"));
        let listed = svc.list(false, None).await.unwrap();
        assert!(
            listed
                .devices
                .iter()
                .any(|d| d.id == "goat-dev" && !d.booted),
            "the killed AVD is listed again by name"
        );
        assert_eq!(
            listed.sessions.len(),
            1,
            "the stale serial session is still open"
        );

        svc.close(DeviceCloseInput {
            thread_id: "t-and19".to_owned(),
            host_id: None,
            device_id: Some("goat-dev".to_owned()),
            shutdown: Some(shutdown),
        })
        .await
        .unwrap_or_else(|e| panic!("close by AVD name (shutdown={shutdown}) failed: {e:?}"));
        assert!(
            svc.sessions_for_thread("t-and19").await.is_empty(),
            "close by AVD name (shutdown={shutdown}) must prune the stale emulator-5554 session"
        );
        assert!(svc.inner.lock().unwrap().android_avd_aliases.is_empty());
        assert!(
            fake.hub().log().shutdowns.is_empty(),
            "an emulator that already exited is not shut down again"
        );
    }
}

/// An iPhone lock state that could not be confirmed, or a capture already in flight, reaches the
/// agent as a retryable error with a next step, never as a hard failure that reads like a lock.
#[test]
fn physical_ios_unconfirmed_lock_state_and_busy_are_retryable_with_hints() {
    use crate::physical_ios::PhysicalIosError;
    for (err, reason) in [
        (PhysicalIosError::LockStateUnknown, "lock_state_unknown"),
        (PhysicalIosError::DeviceBusy, "device_busy"),
    ] {
        let mapped = DeviceService::map_physical_ios_error("screenshot", "local", "UDID-1", err);
        assert_eq!(mapped.reason, reason);
        assert!(mapped.retryable, "{reason} must be retryable");
        assert!(
            super::agent::physical_ios_recovery_hint(reason).is_some(),
            "{reason} needs a next step for the agent"
        );
    }
    let locked = DeviceService::map_physical_ios_error(
        "screenshot",
        "local",
        "UDID-1",
        PhysicalIosError::DeviceLocked,
    );
    assert!(!locked.retryable, "a real lock waits for the person");
}

/// #6351: an upstream failure keeps the device side's error code and what it means in the message
/// the agent and the person read, instead of a bare "Device operation failed", and never the
/// device's own text.
#[test]
fn physical_ios_upstream_error_names_the_device_side_cause() {
    use crate::physical_ios::PhysicalIosError;
    let raw = "transport_error: iOS wire transport error: device socket io failed \
               (socket /var/run/usbmuxd, device 00008140-001A2B3C4D5E6F7A, token=Zm9vYmFyMTIzNDU2Nzg5MGFiY2Rl)";
    let mapped = DeviceService::map_physical_ios_error(
        "observe",
        "local",
        "UDID-1",
        PhysicalIosError::UpstreamError(raw.to_owned()),
    );
    assert_eq!(mapped.reason, "upstream_error");
    assert!(
        mapped.message.contains(
            "Device operation failed: transport_error: The connection to the device failed."
        ),
        "the sidecar's cause reaches the agent: {}",
        mapped.message
    );
    assert!(
        mapped.message.contains("transport_error"),
        "{}",
        mapped.message
    );
    for secret in [
        "/var/run/usbmuxd",
        "00008140-001A2B3C4D5E6F7A",
        "Zm9vYmFy",
        "device socket io failed",
    ] {
        assert!(
            !mapped.message.contains(secret),
            "{secret} must not leak: {}",
            mapped.message
        );
    }
}

/// #6351: pixels a privacy curtain holds back are a retryable `privacy_curtain_active` with a next
/// step, never `control_disabled` (which asks the person to switch on control that is already on).
#[test]
fn physical_ios_withheld_pixels_are_not_control_disabled() {
    use crate::physical_ios::PhysicalIosError;
    let curtain = DeviceService::map_physical_ios_error(
        "screenshot",
        "local",
        "UDID-1",
        PhysicalIosError::PrivacyCurtainActive,
    );
    assert_eq!(curtain.reason, "privacy_curtain_active");
    assert!(curtain.retryable);
    assert!(!curtain.message.to_ascii_lowercase().contains("control is"));
    assert!(curtain.message.contains("observe"), "{}", curtain.message);
}

/// #6351: Developer Mode off maps to structured `developer_mode_disabled` with clear Settings
/// remediation, and physical iOS recovery hints stay device-neutral (never calling an iPad an
/// "iPhone").
#[test]
fn physical_ios_developer_mode_disabled_maps_with_remediation_and_device_neutral_hints() {
    use crate::physical_ios::PhysicalIosError;
    let err = DeviceService::map_physical_ios_error(
        "open",
        "local",
        "00008140-IPAD166000000001",
        PhysicalIosError::DeveloperModeDisabled,
    );
    assert_eq!(err.reason, "developer_mode_disabled");
    assert!(!err.retryable);
    assert!(
        err.message
            .contains("Settings -> Privacy & Security -> Developer Mode"),
        "expected remediation steps, got: {}",
        err.message
    );
    assert!(
        !err.message.contains("iPhone"),
        "iPad error message must not hardcode iPhone: {}",
        err.message
    );

    for code in [
        "sensor_conflict_9022",
        "device_locked",
        "lock_state_unknown",
        "device_busy",
        "privacy_curtain_active",
        "developer_mode_disabled",
        "control_disabled",
    ] {
        let hint = super::agent::physical_ios_recovery_hint(code).expect("recovery hint");
        assert!(
            !hint.contains("iPhone"),
            "hint for {code} must be device-neutral (works for iPad too): {hint}"
        );
    }
}

/// Review P1: while a close is shutting a device down, a new open of that device is refused
/// (retryable) instead of registering a session on a device about to stop.
#[tokio::test]
async fn open_is_refused_while_the_device_is_being_shut_down() {
    use super::test_support::{FakeDeviceHost, FakeHubDevice, enable_device_support};

    let fake = FakeDeviceHost::with_android(vec![
        FakeHubDevice::android("emulator-5554", "goat-dev").booted(),
    ]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(tmp.path().to_path_buf(), "ui-tok".to_owned(), fake.clone());
    enable_device_support(&svc, true).await;
    svc.shutdown_gate
        .lock()
        .unwrap()
        .insert(("local".to_owned(), "emulator-5554".to_owned()));
    let err = svc
        .open(DeviceOpenInput {
            thread_id: "t-new".to_owned(),
            host_id: None,
            device_id: "emulator-5554".to_owned(),
            platform: DevicePlatform::Android,
            boot: Some(true),
        })
        .await
        .unwrap_err();
    assert_eq!(err.reason, "shutting_down");
    assert!(err.retryable);
    assert!(svc.sessions_for_thread("t-new").await.is_empty());
}

/// Review P1: a close cancelled while its shutdown is in flight (client gone, deadline, abort)
/// must not leave the device in the shutdown gate, or every later open is refused forever.
#[tokio::test]
async fn cancelled_close_shutdown_does_not_leave_the_device_gated() {
    use super::test_support::{FakeDeviceHost, FakeHubDevice, enable_device_support};

    let fake = FakeDeviceHost::with_android(vec![
        FakeHubDevice::android("emulator-5554", "goat-dev").booted(),
    ]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = Arc::new(DeviceService::with_host(
        tmp.path().to_path_buf(),
        "ui-tok".to_owned(),
        fake.clone(),
    ));
    enable_device_support(&svc, true).await;
    let open = |thread: &str| DeviceOpenInput {
        thread_id: thread.to_owned(),
        host_id: None,
        device_id: "emulator-5554".to_owned(),
        platform: DevicePlatform::Android,
        boot: Some(true),
    };
    svc.open(open("t-close")).await.unwrap();
    fake.hub().hold_android_shutdowns(30_000);
    let closing = tokio::spawn({
        let svc = Arc::clone(&svc);
        async move {
            svc.close(DeviceCloseInput {
                thread_id: "t-close".to_owned(),
                host_id: None,
                device_id: Some("emulator-5554".to_owned()),
                shutdown: Some(true),
            })
            .await
        }
    });
    // Wait until the shutdown request reached the hub before cancelling the close.
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    while fake.hub().log().shutdowns.is_empty() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "shutdown never started"
        );
        // discipline-allow: test-fixed-sleep poll interval of a bounded wait for the hub to log the shutdown
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    closing.abort();
    assert!(closing.await.unwrap_err().is_cancelled());

    assert!(
        svc.shutdown_gate.lock().unwrap().is_empty(),
        "a cancelled close must release the shutdown gate"
    );
    fake.hub().hold_android_shutdowns(0);
    svc.open(open("t-next"))
        .await
        .expect("the device opens again after a cancelled close");
    assert_eq!(
        svc.sessions_for_thread("t-close").await.len(),
        1,
        "the cancelled close kept its session for a retry"
    );
}

/// A physical iPhone is listed in `state.devices` next to simulators; typed actions (appearance,
/// text size, location, push, launch) are `xcrun simctl` commands that cannot drive it, so they
/// are refused as unsupported instead of reaching `simctl` with a device UDID.
#[tokio::test]
async fn run_action_refuses_physical_ios_instead_of_routing_to_simctl() {
    use super::test_support::{FakeDeviceHost, FakeHubDevice, enable_device_support};
    const LISTED: &str = "00008110-001A2B3C4D5E801E";
    const CACHED: &str = "00008140-001A2B3C4D5E6F7A";

    let fake = FakeDeviceHost::new(vec![
        FakeHubDevice::ios(LISTED, "iPhone").booted().physical(),
    ]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(tmp.path().to_path_buf(), "ui-tok".to_owned(), fake.clone());
    enable_device_support(&svc, true).await;
    {
        let mut guard = svc.inner.lock().unwrap();
        let phone = DeviceSummary {
            host_id: LOCAL_DEVICE_HOST_ID.into(),
            id: CACHED.into(),
            platform: DevicePlatform::Ios,
            name: "iPhone".into(),
            version: "27.1".into(),
            booted: true,
            physical: true,
            transport: Some("usb".into()),
            paused: Some(false),
            allow_control: Some(true),
            locked: None,
            wait_auth: None,
        };
        guard.physical_ios_devices.push(phone.clone());
        guard.state.devices.push(phone);
    }
    let state = svc.state().await;
    for id in [LISTED, CACHED] {
        assert!(
            state.devices.iter().any(|d| d.id == id && d.physical),
            "{id} is listed as a physical iPhone"
        );
        let err = svc
            .run_action(DeviceActionInput::SetAppearance {
                host_id: None,
                device_id: id.to_owned(),
                value: DeviceAppearance::Dark,
            })
            .await
            .expect_err("a physical iPhone has no simctl actions");
        assert_eq!(
            (err.code, err.reason.as_str()),
            ("device_action_unavailable", "unsupported"),
            "{id}: {}",
            err.message
        );
    }
}

/// Reading the settings, taking a picture and starting a device end in `xcrun simctl` for iOS. None of
/// them may get the id of a physical iPhone, also when CoreDevice does not know the phone.
#[tokio::test]
async fn a_physical_iphone_never_reaches_simctl_for_detail_screenshot_or_boot() {
    use super::test_support::{FakeDeviceHost, FakeHubDevice, enable_device_support};
    const LISTED: &str = "00008110-001A2B3C4D5E801E";
    const OFF: &str = "00008140-001A2B3C4D5E6F7A";
    const SIMULATOR: &str = "0A7ED22A-DD38-470E-8CAC-A0F706BDA4FB";

    let fake = FakeDeviceHost::new(vec![
        FakeHubDevice::ios(LISTED, "iPhone").booted().physical(),
        FakeHubDevice::ios(OFF, "iPhone").physical(),
        FakeHubDevice::ios(SIMULATOR, "simulator").booted(),
    ]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = Arc::new(DeviceService::with_host(
        tmp.path().to_path_buf(),
        "ui-tok".to_owned(),
        fake.clone(),
    ));
    enable_device_support(&svc, true).await;
    let refused = |what: &str, err: DeviceError| {
        assert_eq!(
            (err.code, err.reason.as_str()),
            ("device_action_unavailable", "unsupported"),
            "{what}: {}",
            err.message
        );
    };
    // The second round reads the phone from the state that the first one filled.
    for round in ["first", "again"] {
        refused(round, svc.detail(None, LISTED).await.expect_err("detail"));
        let picture = svc.screenshot(None, LISTED).await.map(|_| ());
        refused(round, picture.expect_err("screenshot"));
        let frame = svc.relay_phone_frame(None, LISTED).await.map(|_| ());
        refused(round, frame.expect_err("relay frame"));
        let opened = svc
            .open(DeviceOpenInput {
                thread_id: "t".into(),
                host_id: None,
                device_id: OFF.into(),
                platform: DevicePlatform::Ios,
                boot: Some(true),
            })
            .await;
        refused(round, opened.expect_err("boot"));
    }
    let log = fake.hub().log();
    assert!(log.screenshots.is_empty(), "{:?}", log.screenshots);
    assert!(log.boots.is_empty(), "{:?}", log.boots);

    // A simulator keeps all of it.
    svc.detail(None, SIMULATOR).await.expect("detail");
    svc.screenshot(None, SIMULATOR).await.expect("screenshot");
    assert_eq!(fake.hub().log().screenshots, [SIMULATOR]);
}

/// A phone that CoreDevice reported before is refused without starting the hub.
#[tokio::test]
async fn detail_of_a_known_physical_iphone_does_not_start_the_hub() {
    use super::test_support::FakeDeviceHost;
    const CACHED: &str = "00008140-001A2B3C4D5E6F7A";
    let fake = FakeDeviceHost::new(Vec::new());
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(tmp.path().to_path_buf(), "ui-tok".to_owned(), fake);
    svc.inner
        .lock()
        .unwrap()
        .physical_ios_devices
        .push(DeviceSummary {
            host_id: LOCAL_DEVICE_HOST_ID.into(),
            id: CACHED.into(),
            platform: DevicePlatform::Ios,
            name: "iPhone".into(),
            version: "27.1".into(),
            booted: true,
            physical: true,
            transport: Some("usb".into()),
            paused: Some(false),
            allow_control: Some(true),
            locked: None,
            wait_auth: None,
        });
    // Device support is off, so anything that needs the hub answers with another error.
    for id in [CACHED.to_owned(), CACHED.to_lowercase()] {
        let err = svc.detail(None, &id).await.expect_err("detail");
        assert_eq!(
            (err.code, err.reason.as_str()),
            ("device_action_unavailable", "unsupported"),
            "{}",
            err.message
        );
    }
}

#[tokio::test]
async fn simulator_ownership_records_only_goat_boots_and_guards_shutdown() {
    use super::test_support::{FakeDeviceHost, FakeHubDevice, enable_device_support};
    const OWNED: &str = "0A7ED22A-DD38-470E-8CAC-A0F706BDA4FB";
    const EXTERNAL: &str = "1A7ED22A-DD38-470E-8CAC-A0F706BDA4FB";
    let fake = FakeDeviceHost::new(vec![
        FakeHubDevice::ios(OWNED, "owned"),
        FakeHubDevice::ios(EXTERNAL, "owned").booted(),
    ]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(tmp.path().to_path_buf(), "tok".into(), fake.clone());
    enable_device_support(&svc, true).await;
    for (id, thread) in [(OWNED, "owner"), (EXTERNAL, "external")] {
        svc.open(DeviceOpenInput {
            thread_id: thread.into(),
            host_id: None,
            device_id: id.into(),
            platform: DevicePlatform::Ios,
            boot: Some(true),
        })
        .await
        .unwrap();
    }
    let records = svc.state().await.booted_by.unwrap_or_default();
    assert!(
        records
            .iter()
            .any(|r| r.device_id == OWNED && r.thread_id == "owner"),
        "GOAT boot must record simulator ownership"
    );
    assert!(!records.iter().any(|r| r.device_id == EXTERNAL));
    let err = svc.shutdown_device(None, EXTERNAL).await.unwrap_err();
    assert_eq!(
        (err.code, err.reason.as_str()),
        ("device_action_unavailable", "unsupported")
    );
    assert!(fake.hub().log().shutdowns.is_empty());
    svc.shutdown_device(None, OWNED).await.unwrap();
    assert_eq!(fake.hub().log().shutdowns, vec![OWNED]);
    assert!(
        !svc.state()
            .await
            .booted_by
            .unwrap_or_default()
            .iter()
            .any(|r| r.device_id == OWNED)
    );
    svc.shutdown_all().await;
}

#[tokio::test]
async fn simulator_ownership_shared_close_refuses_but_sole_close_stops() {
    use super::test_support::{FakeDeviceHost, FakeHubDevice, enable_device_support};
    const ID: &str = "0A7ED22A-DD38-470E-8CAC-A0F706BDA4FB";
    let fake = FakeDeviceHost::new(vec![FakeHubDevice::ios(ID, "external").booted()]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(tmp.path().to_path_buf(), "tok".into(), fake.clone());
    enable_device_support(&svc, true).await;
    for thread in ["a", "b"] {
        svc.open(DeviceOpenInput {
            thread_id: thread.into(),
            host_id: None,
            device_id: ID.into(),
            platform: DevicePlatform::Ios,
            boot: Some(true),
        })
        .await
        .unwrap();
    }
    let close = |thread: &str, shutdown| DeviceCloseInput {
        thread_id: thread.into(),
        host_id: None,
        device_id: Some(ID.into()),
        shutdown: Some(shutdown),
    };
    let err = svc.close(close("a", true)).await.unwrap_err();
    assert_eq!(
        (err.code, err.reason.as_str()),
        ("device_action_unavailable", "unsupported")
    );
    assert!(fake.hub().log().shutdowns.is_empty());
    assert_eq!(svc.sessions_for_thread("a").await.len(), 1);
    assert_eq!(svc.sessions_for_thread("b").await.len(), 1);
    svc.close(close("b", false)).await.unwrap();
    svc.close(close("a", true)).await.unwrap();
    assert_eq!(fake.hub().log().shutdowns, vec![ID]);
    svc.shutdown_all().await;
}

/// A boot that fails leaves no ownership record behind: if the person then boots that simulator
/// themselves, GOAT must not treat it as its own and stop it.
#[tokio::test]
async fn simulator_ownership_failed_boot_leaves_no_record() {
    use super::test_support::{FakeDeviceHost, FakeHubDevice, enable_device_support};
    const ID: &str = "0A7ED22A-DD38-470E-8CAC-A0F706BDA4FB";
    let fake = FakeDeviceHost::new(vec![FakeHubDevice::ios(ID, "iPhone 17")]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(tmp.path().to_path_buf(), "tok".into(), fake.clone());
    enable_device_support(&svc, true).await;
    fake.hub().fail_boots(true);
    let open = svc
        .open(DeviceOpenInput {
            thread_id: "t".into(),
            host_id: None,
            device_id: ID.into(),
            platform: DevicePlatform::Ios,
            boot: Some(true),
        })
        .await;
    assert!(open.is_err(), "the boot was refused");
    assert_eq!(fake.hub().log().boots, vec![ID]);
    assert!(
        !svc.state()
            .await
            .booted_by
            .unwrap_or_default()
            .iter()
            .any(|r| r.device_id == ID),
        "a failed boot must not leave an ownership record"
    );

    // The person boots it before GOAT lists it stopped again.
    assert!(fake.hub().remove_device(ID));
    fake.hub()
        .add_device(FakeHubDevice::ios(ID, "iPhone 17").booted());
    svc.list(false, None).await.unwrap();
    let err = svc.shutdown_device(None, ID).await.unwrap_err();
    assert_eq!(
        (err.code, err.reason.as_str()),
        ("device_action_unavailable", "unsupported")
    );
    assert!(fake.hub().log().shutdowns.is_empty());
    svc.shutdown_all().await;
}

/// Ownership is not settled while a boot is in flight: a simulator that is listed running while
/// GOAT's boot is still pending (the person booted it) is refused to an OwnedOnly shutdown.
#[tokio::test]
async fn simulator_ownership_is_not_claimed_while_the_boot_is_in_flight() {
    use super::test_support::{FakeDeviceHost, FakeHubDevice, enable_device_support};
    const ID: &str = "0A7ED22A-DD38-470E-8CAC-A0F706BDA4FB";
    let fake = FakeDeviceHost::new(vec![FakeHubDevice::ios(ID, "iPhone 17").booted()]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(tmp.path().to_path_buf(), "tok".into(), fake.clone());
    enable_device_support(&svc, true).await;
    svc.list(false, None).await.unwrap();
    let mut device = svc
        .state()
        .await
        .devices
        .into_iter()
        .find(|d| d.id == ID)
        .unwrap();
    device.booted = false;
    svc.set_booting_device(
        LOCAL_DEVICE_HOST_ID,
        ID,
        Some(BootingDevice {
            device,
            thread_id: "t".into(),
        }),
    );
    assert!(
        svc.state()
            .await
            .booted_by
            .unwrap_or_default()
            .iter()
            .any(|r| r.device_id == ID),
        "the in-flight boot is shown as GOAT's"
    );
    let err = svc.shutdown_device(None, ID).await.unwrap_err();
    assert_eq!(
        (err.code, err.reason.as_str()),
        ("device_action_unavailable", "unsupported")
    );
    assert!(fake.hub().log().shutdowns.is_empty());
    svc.set_booting_device(LOCAL_DEVICE_HOST_ID, ID, None);
    svc.shutdown_all().await;
}

/// A boot that answers ok while discovery then lists the simulator stopped (someone stopped it at
/// once) records no ownership, so a later boot by the person is not GOAT's to stop.
#[tokio::test]
async fn simulator_ownership_is_not_recorded_when_discovery_lists_it_stopped_after_boot() {
    use super::test_support::{FakeDeviceHost, FakeHubDevice, enable_device_support};
    const ID: &str = "0A7ED22A-DD38-470E-8CAC-A0F706BDA4FB";
    let fake = FakeDeviceHost::new(vec![FakeHubDevice::ios(ID, "iPhone 17")]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(tmp.path().to_path_buf(), "tok".into(), fake.clone());
    enable_device_support(&svc, true).await;
    fake.hub().boots_leave_stopped(true);
    let _ = svc
        .open(DeviceOpenInput {
            thread_id: "t".into(),
            host_id: None,
            device_id: ID.into(),
            platform: DevicePlatform::Ios,
            boot: Some(true),
        })
        .await;
    assert!(
        !svc.state()
            .await
            .booted_by
            .unwrap_or_default()
            .iter()
            .any(|r| r.device_id == ID),
        "a simulator listed stopped after the boot must not be recorded as GOAT's"
    );
    let _ = svc
        .close(DeviceCloseInput {
            thread_id: "t".into(),
            host_id: None,
            device_id: None,
            shutdown: Some(false),
        })
        .await;
    assert!(fake.hub().remove_device(ID));
    fake.hub()
        .add_device(FakeHubDevice::ios(ID, "iPhone 17").booted());
    svc.list(false, None).await.unwrap();
    let err = svc.shutdown_device(None, ID).await.unwrap_err();
    assert_eq!(
        (err.code, err.reason.as_str()),
        ("device_action_unavailable", "unsupported")
    );
    assert!(fake.hub().log().shutdowns.is_empty());
    svc.shutdown_all().await;
}
