use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

#[test]
fn device_quick_start_guides_screen_phone_without_retired_cli() {
    for (platform, physical, id, name, version) in [
        (
            DevicePlatform::Ios,
            false,
            "SIM-UDID-1",
            "iPhone 18 Pro",
            "iOS 26.0",
        ),
        (
            DevicePlatform::Android,
            false,
            "emulator-5554",
            "Pixel 9",
            "Android 15",
        ),
        (
            DevicePlatform::Android,
            true,
            "192.168.1.42:40123",
            "Pixel 9 Pro",
            "Android 15",
        ),
    ] {
        let device = DeviceSummary {
            host_id: "local".to_owned(),
            id: id.to_owned(),
            platform,
            name: name.to_owned(),
            version: version.to_owned(),
            booted: true,
            physical,
            transport: None,
            paused: None,
            allow_control: None,
            locked: None,
            wait_auth: None,
        };
        let text = device_quick_start(&device);
        assert!(
            text.contains("screen.phone("),
            "missing screen.phone: {text}"
        );
        assert!(
            text.contains("goat_screen_run"),
            "missing goat_screen_run: {text}"
        );
        assert!(
            text.contains("agent-iphone"),
            "missing agent-iphone: {text}"
        );
        assert!(
            text.contains("claimControl()"),
            "missing claimControl: {text}"
        );
        assert!(text.contains(id), "missing device id {id}: {text}");
        assert!(
            text.contains("simctl, adb, and xcrun remain available only as fallbacks"),
            "missing fallback note: {text}"
        );
        assert!(
            text.contains("Tier 1 (Default — Hands-Free Execution)"),
            "missing hands-free contract: {text}"
        );
        assert!(
            text.contains("Sensitive-app blocking is opt-in") && text.contains("off by default"),
            "quickStart must state the opt-in hard_denied_app policy: {text}"
        );
        assert!(
            !text.contains("agent-device"),
            "retired external CLI must not appear in quickStart: {text}"
        );
        if platform == DevicePlatform::Ios && !physical {
            assert!(
                text.contains("Simulator.app")
                    && text.contains("DeviceHub.app")
                    && text.contains("background_hid_unavailable"),
                "iOS Simulator quickStart should document headless background operation: {text}"
            );
        }
    }

    for code in [
        "background_hid_unavailable",
        "partial_touch_injection_refused",
        "client_disconnected",
        "secret_handle_required",
    ] {
        assert!(
            physical_ios_recovery_hint(code).is_some(),
            "missing recovery hint for {code}"
        );
    }
}

#[test]
fn session_id_is_deterministic_and_scoped() {
    let s1 = agent_device_session("thread-1", "local", "UDID-123");
    let s2 = agent_device_session("thread-1", "local", "UDID-123");
    let s3 = agent_device_session("thread-2", "local", "UDID-123");
    assert_eq!(s1, s2);
    assert_ne!(s1, s3);
    assert!(s1.starts_with("goat2-"));
    assert_eq!(s1.len(), 6 + 24);
}

#[test]
fn cleanup_legacy_artifacts_removes_stale_shims_and_configs_but_preserves_unrelated_files() {
    let tmp = tempfile::tempdir().unwrap();
    let bin_dir = tmp.path().join("device").join("bin");
    let hosts_dir = tmp.path().join("device").join("hosts");
    std::fs::create_dir_all(&bin_dir).unwrap();
    std::fs::create_dir_all(&hosts_dir).unwrap();

    std::fs::write(bin_dir.join("agent-device"), "#!/bin/sh\n").unwrap();
    std::fs::write(bin_dir.join("agent-device.cmd"), "@echo off\r\n").unwrap();
    std::fs::write(bin_dir.join("agent-device-launcher.mjs"), "// launcher").unwrap();
    std::fs::write(bin_dir.join("unrelated-tool"), "keep me").unwrap();

    std::fs::write(hosts_dir.join("abc123.json"), "{}").unwrap();
    std::fs::write(hosts_dir.join("abc123.meta.json"), "{}").unwrap();
    std::fs::write(tmp.path().join("device").join("config.json"), "{}").unwrap();

    cleanup_legacy_agent_device_artifacts(tmp.path());

    assert!(!bin_dir.join("agent-device").exists());
    assert!(!bin_dir.join("agent-device.cmd").exists());
    assert!(!bin_dir.join("agent-device-launcher.mjs").exists());
    assert!(bin_dir.join("unrelated-tool").is_file());
    assert!(!hosts_dir.join("abc123.json").exists());
    assert!(!hosts_dir.join("abc123.meta.json").exists());
    assert!(!hosts_dir.exists());
    assert!(tmp.path().join("device").join("config.json").is_file());
}

#[cfg(unix)]
#[test]
fn cleanup_legacy_artifacts_never_follows_directory_or_file_symlinks() {
    use std::os::unix::fs::symlink;

    let external = tempfile::tempdir().unwrap();
    let ext_shim = external.path().join("agent-device");
    let ext_json = external.path().join("keep.json");
    std::fs::write(&ext_shim, "external-shim").unwrap();
    std::fs::write(&ext_json, "{}").unwrap();

    // Case 1: `<dataDir>/device` itself is a symlink -> untouched.
    let tmp1 = tempfile::tempdir().unwrap();
    symlink(external.path(), tmp1.path().join("device")).unwrap();
    cleanup_legacy_agent_device_artifacts(tmp1.path());
    assert!(ext_shim.is_file());
    assert!(ext_json.is_file());

    // Case 2: `<dataDir>/device/bin` and `<dataDir>/device/hosts` are symlinks -> untouched.
    let tmp2 = tempfile::tempdir().unwrap();
    let dev2 = tmp2.path().join("device");
    std::fs::create_dir_all(&dev2).unwrap();
    symlink(external.path(), dev2.join("bin")).unwrap();
    symlink(external.path(), dev2.join("hosts")).unwrap();
    cleanup_legacy_agent_device_artifacts(tmp2.path());
    assert!(ext_shim.is_file());
    assert!(ext_json.is_file());
    assert!(
        dev2.join("bin")
            .symlink_metadata()
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert!(
        dev2.join("hosts")
            .symlink_metadata()
            .unwrap()
            .file_type()
            .is_symlink()
    );

    // Case 3: file symlinks inside real `bin`/`hosts` -> external targets untouched, symlinks skipped.
    let tmp3 = tempfile::tempdir().unwrap();
    let bin3 = tmp3.path().join("device").join("bin");
    let hosts3 = tmp3.path().join("device").join("hosts");
    std::fs::create_dir_all(&bin3).unwrap();
    std::fs::create_dir_all(&hosts3).unwrap();
    symlink(&ext_shim, bin3.join("agent-device")).unwrap();
    symlink(&ext_json, hosts3.join("linked.json")).unwrap();
    cleanup_legacy_agent_device_artifacts(tmp3.path());
    assert!(ext_shim.is_file());
    assert!(ext_json.is_file());
    assert!(
        bin3.join("agent-device")
            .symlink_metadata()
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert!(
        hosts3
            .join("linked.json")
            .symlink_metadata()
            .unwrap()
            .file_type()
            .is_symlink()
    );
}

#[tokio::test]
async fn pending_releaser_retries_failures_and_skips_reopened_sessions() {
    let releaser = AgentSessionReleaser::new();
    let session = DeviceSession {
        thread_id: "thr-1".to_owned(),
        host_id: "local".to_owned(),
        device_id: "UDID-A".to_owned(),
        platform: DevicePlatform::Ios,
        opened_at: "2026-12-03T00:00:00Z".to_owned(),
    };
    releaser.track(std::slice::from_ref(&session), &[]);
    assert_eq!(releaser.pending_count(), 1);

    // First flush fails -> stays queued.
    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_ref = attempts.clone();
    let first = releaser
        .flush(
            "thr-1",
            || async { Vec::new() },
            move |_target| {
                let c = attempts_ref.clone();
                async move {
                    c.fetch_add(1, Ordering::SeqCst);
                    Err(DeviceError::operation_failed(
                        "close",
                        "command_failed",
                        "transient",
                        true,
                    ))
                }
            },
        )
        .await;
    assert!(first.is_err());
    assert_eq!(releaser.pending_count(), 1);

    // Reopen before second flush -> retired without closing.
    let reopened = vec![session.clone()];
    let attempts_ref2 = attempts.clone();
    releaser
        .flush(
            "thr-1",
            move || {
                let cur = reopened.clone();
                async move { cur }
            },
            move |_target| {
                let c = attempts_ref2.clone();
                async move {
                    c.fetch_add(1, Ordering::SeqCst);
                    Ok(AgentCloseResult::Closed)
                }
            },
        )
        .await
        .unwrap();
    assert_eq!(releaser.pending_count(), 0);
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
}
