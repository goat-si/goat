use super::*;
use serde_json::{Value, json};

fn goat(bundle: &str) -> HostTcc {
    let team_id = if super::super::permissions::is_release_or_nightly_goat_bundle_id(bundle) {
        Some(super::super::permissions::GOAT_DEVELOPER_ID_TEAM.into())
    } else {
        None
    };
    HostTcc::Responsible {
        pid: 500,
        bundle_id: Some(bundle.into()),
        team_id,
    }
}

#[test]
fn dev_and_nightly_apps_have_their_own_names() {
    assert_eq!(app_name(&goat("si.goat.goat2.dev")), "GOAT 2 (Dev)");
    assert_eq!(app_name(&goat("si.goat.goat2.nightly")), "GOAT 2 (Nightly)");
    assert_eq!(app_name(&goat("si.goat.goat2")), "GOAT 2");
}

/// The physical Esc tap lives in the helper, so a probe through the helper takes the Input
/// Monitoring permission from the helper's hello; the driver's check_permissions answer may
/// not report it. This is the permission only: the engine never reads it as a running tap.
#[test]
fn a_probe_through_the_helper_takes_input_monitoring_permission_from_its_hello() {
    let with_hello = |input_monitoring: Option<bool>| {
        let mut through = status(true, true, 4242);
        through.helper = Some(super::super::driver::HelperHello {
            pid: 4242,
            bundle_id: "si.goat.goat2.dev.computer-use".into(),
            features: Vec::new(),
            accessibility: None,
            screen_recording: None,
            input_monitoring,
        });
        Probe::Answered(through)
    };
    let host = goat("si.goat.goat2.dev");
    assert_eq!(
        probed_input_monitoring(&with_hello(Some(true)), &host),
        Some(true)
    );
    assert_eq!(
        probed_input_monitoring(&with_hello(Some(false)), &host),
        Some(false)
    );
    // The hello is the helper's own word: it counts even when the driver's answer is not
    // attributed to this host.
    assert_eq!(
        probed_input_monitoring(&with_hello(Some(true)), &HostTcc::Unknown),
        Some(true)
    );
    // An older helper that does not say keeps the attributed driver answer (none here).
    assert_eq!(probed_input_monitoring(&with_hello(None), &host), None);
    // Without a helper an unattributed driver answer still proves nothing.
    let mut direct = status(true, true, 4242);
    direct.input_monitoring = Some(true);
    assert_eq!(
        probed_input_monitoring(&Probe::Answered(direct), &HostTcc::Unknown),
        None
    );
    assert_eq!(probed_input_monitoring(&Probe::NoDriver, &host), None);
}

fn status(accessibility: bool, screen_recording: bool, responsible_pid: u64) -> PermissionStatus {
    serde_json::from_value(json!({
        "accessibility": accessibility,
        "screen_recording": screen_recording,
        "source": {"embedded": true, "attribution": "host", "pid": 900, "responsible_pid": responsible_pid}
    }))
    .unwrap()
}

/// Every answer goes through the contract's own write and read checks.
fn wire(p: &ComputerUsePermissions) -> Value {
    let value = serde_json::to_value(p).expect("contract accepts the answer");
    let back: ComputerUsePermissions = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(&back, p);
    value
}

#[test]
fn automation_denial_is_diagnostic_and_does_not_change_ready() {
    use super::super::permissions::{
        AutomationDiagnostics, AutomationGrantStatus, AutomationTargetStatus,
    };
    let mut s = status(true, true, 500);
    s.automation = Some(AutomationDiagnostics::from_targets(vec![
        AutomationTargetStatus {
            bundle_id: "com.example.target".into(),
            status: AutomationGrantStatus::Denied,
        },
    ]));
    let meta = StatusMeta {
        diagnostic_reason: Some("existing".into()),
        ..Default::default()
    };
    let v = wire(&answer_with_meta_for_os(
        &Probe::Answered(s),
        &goat("si.goat.goat2.dev"),
        1,
        &meta,
        "macos",
    ));
    assert_eq!(v["state"], "ready");
    let note = v["diagnosticReason"].as_str().unwrap();
    assert!(
        note.contains("existing; ")
            && note.contains("com.example.target")
            && note.contains("Automation")
    );
}

#[test]
fn granted_in_a_goat_app_is_ready_with_no_next_step() {
    let p = answer_with_meta_for_os(
        &Probe::Answered(status(true, true, 500)),
        &goat("si.goat.goat2.dev"),
        7,
        &StatusMeta::default(),
        "macos",
    );
    let v = wire(&p);
    assert_eq!(v["platform"], "macos");
    assert_eq!(v["state"], "ready");
    assert_eq!(v["accessibility"], "granted");
    assert_eq!(v["screenRecording"], "granted");
    assert_eq!(v["nextStep"], Value::Null);
    assert_eq!(v["checkedAt"], 7);
    // The control pane follows the running macOS (Part 90 G-08: renamed in 27.0, split in 27.3).
    let control = crate::cua::permissions::MacosTccPaneKind::current();
    assert_eq!(v["panes"]["accessibility"]["url"], control.settings_url());
    assert_eq!(v["panes"]["accessibility"]["name"], control.display_name());
    assert_eq!(
        v["panes"]["screenRecording"]["url"],
        "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"
    );
    assert_eq!(v["panes"]["screenRecording"]["name"], "Screen Recording");
}

#[test]
fn a_missing_grant_names_the_pane_the_app_and_the_restart() {
    let p = answer_with_meta_for_os(
        &Probe::Answered(status(true, false, 500)),
        &goat("si.goat.goat2.dev"),
        1,
        &StatusMeta::default(),
        "macos",
    );
    let v = wire(&p);
    assert_eq!(v["state"], "permission_missing");
    assert_eq!(v["accessibility"], "granted");
    assert_eq!(v["screenRecording"], "missing");
    let next = v["nextStep"].as_str().unwrap();
    assert!(
        next.contains("Screen & System Audio Recording and turn on GOAT 2 (Dev)."),
        "{next}"
    );
    assert!(next.contains("Quit and reopen GOAT 2 (Dev)"), "{next}");
    assert!(next.ends_with("Then check again."), "{next}");
    assert!(!next.contains("Accessibility"), "{next}");
}

#[test]
fn grants_of_another_responsible_process_are_never_shown() {
    // The driver reports grants, but they are not provably a GOAT app's: another responsible
    // pid, a host that could not read its own, or a responsible app that is not GOAT. Both
    // read unknown, never granted.
    let terminal = HostTcc::Responsible {
        pid: 500,
        bundle_id: Some("com.apple.Terminal".into()),
        team_id: None,
    };
    let ad_hoc_prod = HostTcc::Responsible {
        pid: 500,
        bundle_id: Some("si.goat.goat2".into()),
        team_id: None,
    };
    // A Nightly app signed by any team but the release team (a maintainer's own team is a Dev-only
    // allowance: docs/operations/computer-use-dev.md).
    let wrong_team_nightly = HostTcc::Responsible {
        pid: 500,
        bundle_id: Some("si.goat.goat2.nightly".into()),
        team_id: Some("OTHER67890".into()),
    };
    for (host, responsible) in [
        (goat("si.goat.goat2"), 77),
        (HostTcc::Unknown, 500),
        (terminal, 500),
        (ad_hoc_prod, 500),
        (wrong_team_nightly, 500),
    ] {
        let v = wire(&answer(
            &Probe::Answered(status(true, true, responsible)),
            &host,
            1,
        ));
        assert_eq!(v["state"], "identity_unverified", "{host:?}");
        assert_eq!(v["accessibility"], "unknown");
        assert_eq!(v["screenRecording"], "unknown");
        assert!(
            v["nextStep"]
                .as_str()
                .unwrap()
                .contains("not from a terminal")
        );
    }
}

/// G36: through the helper the answer names the helper as the grantee and asks for no
/// restart; for the host app it names the app.
#[test]
fn through_the_helper_the_grantee_is_the_helper() {
    let mut through = status(true, false, 4242);
    through.helper = Some(super::super::driver::HelperHello {
        pid: 4242,
        bundle_id: "si.goat.goat2.dev.computer-use".into(),
        features: Vec::new(),
        accessibility: None,
        screen_recording: None,
        input_monitoring: None,
    });
    let v = wire(&answer_with_meta_for_os(
        &Probe::Answered(through),
        &goat("si.goat.goat2.dev"),
        1,
        &StatusMeta::default(),
        "macos",
    ));
    assert_eq!(v["state"], "permission_missing");
    assert_eq!(v["grantee"]["bundleId"], "si.goat.goat2.dev.computer-use");
    assert_eq!(v["grantee"]["name"], "GOAT 2 Computer Use (Dev)");
    let next = v["nextStep"].as_str().unwrap();
    assert!(next.contains("turn on GOAT 2 Computer Use (Dev)"), "{next}");
    assert!(!next.contains("Quit and reopen"), "{next}");
    let direct = wire(&answer(
        &Probe::Answered(status(true, true, 500)),
        &goat("si.goat.goat2.dev"),
        1,
    ));
    assert_eq!(direct["grantee"]["bundleId"], "si.goat.goat2.dev");
    assert_eq!(direct["grantee"]["name"], "GOAT 2 (Dev)");
    let unknown = wire(&answer(&Probe::NoDriver, &HostTcc::Unknown, 1));
    assert!(unknown.get("grantee").is_none());
    // Through the helper but from a terminal: identity_unverified, no grantee.
    let mut from_terminal = status(true, true, 4242);
    from_terminal.helper = Some(super::super::driver::HelperHello {
        pid: 4242,
        bundle_id: "si.goat.goat2.dev.computer-use".into(),
        features: Vec::new(),
        accessibility: None,
        screen_recording: None,
        input_monitoring: None,
    });
    let terminal = wire(&answer(
        &Probe::Answered(from_terminal),
        &goat("com.apple.Terminal"),
        1,
    ));
    assert_eq!(terminal["state"], "identity_unverified");
    assert!(terminal.get("grantee").is_none());
}

#[test]
fn no_driver_or_a_failed_driver_is_driver_unavailable() {
    for probe in [Probe::NoDriver, Probe::Failed] {
        let v = wire(&answer(&probe, &goat("si.goat.goat2"), 1));
        assert_eq!(v["state"], "driver_unavailable");
        assert_eq!(v["accessibility"], "unknown");
        assert_eq!(v["screenRecording"], "unknown");
        assert!(v["nextStep"].as_str().unwrap().contains("GOAT 2"));
    }
}

#[test]
fn helper_unreachable_is_distinct_from_missing_permissions() {
    let helper_app = HelperApp {
        app: PathBuf::from("/Applications/GOAT 2.app/Contents/Helpers/GOAT Computer Use.app"),
        executable: PathBuf::from(
            "/Applications/GOAT 2.app/Contents/Helpers/GOAT Computer Use.app/Contents/MacOS/GOAT Computer Use",
        ),
        bundle_id: "si.goat.goat2.computer-use".into(),
        source: super::super::helper::HelperSource::Bundled,
    };
    let meta = StatusMeta {
        enabled: Some(true),
        helper: Some(helper_app),
        host_app_path: Some(PathBuf::from("/Applications/GOAT 2.app")),
        diagnostic_reason: None,
        platform_preflight: None,
        secure_desktop: false,
        driver_missing: None,
    };
    let p = answer_with_meta(
        &Probe::HelperUnreachable("helper exited before answering hello".into()),
        &goat("si.goat.goat2"),
        99,
        &meta,
    );
    let v = wire(&p);
    assert_eq!(v["state"], "helper_unreachable");
    assert_eq!(v["accessibility"], "unknown");
    assert_eq!(v["screenRecording"], "unknown");
    assert_eq!(v["needsRestart"], false);
    let next = v["nextStep"].as_str().unwrap();
    assert!(next.starts_with("Helper did not answer."), "{next}");
    assert!(
        !next.contains("Accessibility")
            && !next.contains("Screen Recording")
            && !next.contains("System Settings"),
        "helper unreachable must never tell the user to re-grant permissions: {next}"
    );
    assert_eq!(
        v["diagnosticReason"],
        "helper exited before answering hello"
    );
    // DF-507: meta.helper must populate grantee even when the helper is unreachable.
    assert_eq!(v["grantee"]["bundleId"], "si.goat.goat2.computer-use");
    assert_eq!(v["grantee"]["name"], "GOAT 2 Computer Use");
}

#[cfg(unix)]
#[tokio::test]
async fn broken_helper_process_reports_helper_unreachable_not_missing_permissions() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("broken-helper");
    std::fs::write(&exe, "#!/bin/sh\nexit 1\n").unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    let helper_app = HelperApp {
        app: dir.path().join("Broken.app"),
        executable: exe,
        bundle_id: "si.goat.goat2.dev.computer-use".into(),
        source: super::super::helper::HelperSource::Bundled,
    };
    let launch = DriverLaunch::through(helper_app, dir.path().join("probe"));
    let perms = read_with_meta(Some(launch), true, None).await;
    assert_eq!(perms.state, ComputerUseReadiness::HelperUnreachable);
    assert_eq!(perms.accessibility, ComputerUseGrant::Undetermined);
    assert_eq!(perms.screen_recording, ComputerUseGrant::Undetermined);
    assert!(
        perms
            .next_step
            .as_deref()
            .is_some_and(|s| s.starts_with("Helper did not answer.")),
        "{:?}",
        perms.next_step
    );
    assert!(perms.diagnostic_reason.is_some());
    wire(&perms);
}

#[test]
fn the_probe_manifest_allows_check_permissions_only() {
    let text = manifest::capability_manifest(&[], Some(PROBE_TOOLS));
    assert!(manifest::manifest_allows_tool(&text, "check_permissions"));
    for tool in [
        "click",
        "type_text",
        "launch_app",
        "get_window_state",
        "screenshot",
    ] {
        assert!(!manifest::manifest_allows_tool(&text, tool), "{tool}");
    }
    assert_eq!(
        manifest::manifest_applications(&text).unwrap(),
        Vec::<String>::new()
    );
}

#[test]
fn status_meta_populates_helper_source_path_toggle_restart_and_diagnostics() {
    let mut through = status(true, false, 4242);
    through.helper = Some(super::super::driver::HelperHello {
        pid: 4242,
        bundle_id: "si.goat.goat2.nightly.computer-use".into(),
        features: Vec::new(),
        accessibility: None,
        screen_recording: None,
        input_monitoring: None,
    });
    let helper_app = HelperApp {
        app: PathBuf::from("/Users/me/.goat2-nightly/computer-use-helper/GOAT Computer Use.app"),
        executable: PathBuf::from(
            "/Users/me/.goat2-nightly/computer-use-helper/GOAT Computer Use.app/Contents/MacOS/GOAT Computer Use",
        ),
        bundle_id: "si.goat.goat2.nightly.computer-use".into(),
        source: super::super::helper::HelperSource::Installed,
    };
    let meta = StatusMeta {
        enabled: Some(true),
        helper: Some(helper_app.clone()),
        host_app_path: Some(PathBuf::from("/Applications/GOAT 2 (Dev).app")),
        diagnostic_reason: Some("installed goat2 helper\nwith clean line".into()),
        platform_preflight: None,
        secure_desktop: false,
        driver_missing: None,
    };
    let v = wire(&answer_with_meta(
        &Probe::Answered(through),
        &goat("si.goat.goat2.dev"),
        42,
        &meta,
    ));
    assert_eq!(v["enabled"], true);
    assert_eq!(v["helperSource"], helper_app.source.to_contract().as_str());
    assert_eq!(
        v["helperPath"],
        "/Users/me/.goat2-nightly/computer-use-helper/GOAT Computer Use.app"
    );
    assert_eq!(v["showInFinderPath"], v["helperPath"]);
    assert_eq!(v["needsRestart"], false);
    assert_eq!(
        v["grantee"]["bundleId"],
        "si.goat.goat2.nightly.computer-use"
    );
    assert_eq!(v["grantee"]["name"], "GOAT 2 Computer Use (Nightly)");
    assert_eq!(
        v["diagnosticReason"],
        "installed goat2 helper with clean line"
    );

    // Legacy v1 helper bundle IDs are refused as identity_unverified (zero legacy fallback).
    let mut legacy = status(true, true, 4242);
    legacy.helper = Some(super::super::driver::HelperHello {
        pid: 4242,
        bundle_id: "si.goat.desktop.nightly.computer-use".into(),
        features: Vec::new(),
        accessibility: None,
        screen_recording: None,
        input_monitoring: None,
    });
    let lv = wire(&answer(
        &Probe::Answered(legacy),
        &goat("si.goat.goat2.dev"),
        42,
    ));
    assert_eq!(lv["state"], "identity_unverified");
    assert!(lv.get("grantee").is_none());

    // Direct app mode without helper + missing Screen Recording sets needsRestart=true and
    // showInFinderPath to the enclosing GOAT app bundle.
    let direct_meta = StatusMeta {
        enabled: Some(false),
        helper: None,
        host_app_path: Some(PathBuf::from("/Applications/GOAT 2 (Dev).app")),
        diagnostic_reason: None,
        platform_preflight: None,
        secure_desktop: false,
        driver_missing: None,
    };
    let dv = wire(&answer_with_meta_for_os(
        &Probe::Answered(status(true, false, 500)),
        &goat("si.goat.goat2.dev"),
        43,
        &direct_meta,
        "macos",
    ));
    assert_eq!(dv["enabled"], false);
    assert!(dv.get("helperSource").is_none());
    assert!(dv.get("helperPath").is_none());
    assert_eq!(dv["showInFinderPath"], "/Applications/GOAT 2 (Dev).app");
    assert_eq!(dv["needsRestart"], true);
}

#[test]
fn windows_and_linux_preflight_diagnostics_surface_in_status_answer() {
    use super::super::permissions::{
        LinuxPreflightSnapshot, WindowsPreflightSnapshot, evaluate_linux_preflight,
        evaluate_windows_preflight,
    };

    // Blocking Windows preflight (missing cua-driver-uia.exe) downgrades Ready -> DriverUnavailable.
    let win_blocking = evaluate_windows_preflight(&WindowsPreflightSnapshot {
        interactive_session: Some(true),
        session_name: Some("Console".into()),
        uipi_elevation_mismatch: true,
        uia_helper_present: Some(false),
        uia_helper_path: Some(PathBuf::from("/win/cua-driver-uia.exe")),
        ..Default::default()
    });
    let win_v = wire(&answer_with_meta(
        &Probe::Answered(status(true, true, 500)),
        &HostTcc::NotApplicable,
        100,
        &StatusMeta {
            enabled: Some(true),
            platform_preflight: Some(win_blocking),
            ..Default::default()
        },
    ));
    assert_eq!(win_v["state"], "driver_unavailable");
    assert!(
        win_v["nextStep"]
            .as_str()
            .unwrap()
            .contains("cua-driver-uia.exe")
    );
    let win_diag = win_v["diagnosticReason"].as_str().unwrap();
    assert!(win_diag.contains("cua-driver-uia.exe"), "{win_diag}");
    assert!(win_diag.contains("UIPI elevation mismatch"), "{win_diag}");

    // Non-blocking Linux GNOME Wayland extension advisory keeps Ready and surfaces install.sh guidance.
    let linux_advisory = evaluate_linux_preflight(&LinuxPreflightSnapshot {
        xdg_session_type: Some("wayland".into()),
        wayland_display: Some("wayland-0".into()),
        display: None,
        xdg_runtime_dir: Some(PathBuf::from("/run/user/1000")),
        xdg_runtime_dir_issue: None,
        xdg_current_desktop: Some("GNOME".into()),
        gnome_winrects_installed: Some(false),
        wayland_install_script: Some(PathBuf::from("/opt/goat2/wayland-helper/install.sh")),
        ..Default::default()
    });
    let linux_v = wire(&answer_with_meta(
        &Probe::Answered(status(true, true, 500)),
        &HostTcc::NotApplicable,
        101,
        &StatusMeta {
            enabled: Some(true),
            platform_preflight: Some(linux_advisory),
            ..Default::default()
        },
    ));
    assert_eq!(linux_v["state"], "ready");
    let linux_diag = linux_v["diagnosticReason"].as_str().unwrap();
    assert!(
        linux_diag.contains("winrects@cua/metadata.json"),
        "{linux_diag}"
    );
    assert!(
        linux_diag.contains("/opt/goat2/wayland-helper/install.sh"),
        "{linux_diag}"
    );
}

#[tokio::test]
async fn without_a_driver_the_host_answers_driver_unavailable() {
    let p = read(None).await;
    assert_eq!(p.state, ComputerUseReadiness::DriverUnavailable);
    assert!(p.checked_at > 0);
    wire(&p);
}

#[test]
fn missing_input_monitoring_is_non_blocking_and_surfaces_diagnostic_warning() {
    let mut s = status(true, true, 500);
    s.input_monitoring = Some(false);
    assert!(
        s.missing().is_empty(),
        "missing Input Monitoring must remain non-blocking"
    );
    let p = answer_with_meta_for_os(
        &Probe::Answered(s),
        &goat("si.goat.goat2.dev"),
        77,
        &StatusMeta::default(),
        "macos",
    );
    let v = wire(&p);
    assert_eq!(v["state"], "ready");
    assert_eq!(v["accessibility"], "granted");
    assert_eq!(v["screenRecording"], "granted");
    let diag = v["diagnosticReason"]
        .as_str()
        .expect("Input Monitoring warning surfaced in diagnosticReason");
    assert_eq!(
        diag,
        super::super::permissions::input_monitoring_warning("GOAT 2 (Dev)")
    );
}

#[tokio::test]
async fn helper_probe_skips_host_automation_tcc_probe() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    // DF-702: when launch.helper.is_some(), host-side probe_automation_tcc MUST NEVER run.
    assert!(!should_probe_host_automation_tcc(true, false, "macos"));
    assert!(!should_probe_host_automation_tcc(false, true, "macos"));
    assert!(!should_probe_host_automation_tcc(false, false, "linux"));
    assert!(!should_probe_host_automation_tcc(false, false, "windows"));
    assert!(should_probe_host_automation_tcc(false, false, "macos"));

    let calls = Arc::new(AtomicUsize::new(0));
    let calls_for_helper = Arc::clone(&calls);
    // Its own Automation slot: the process-wide one is shared with other tests.
    let slot = ProbeSlot::new();
    let helper_hello = super::super::driver::HelperHello {
        pid: 4242,
        bundle_id: "si.goat.goat2.dev.computer-use".into(),
        features: vec!["sessions".into(), "overlayAck".into()],
        accessibility: None,
        screen_recording: None,
        input_monitoring: None,
    };
    let finalized_helper = finalize_probe_status_in(
        &slot,
        AUTOMATION_DEADLINES,
        status(true, true, 4242),
        Some(helper_hello),
        true,
        "macos",
        move || {
            calls_for_helper.fetch_add(1, Ordering::SeqCst);
            super::super::permissions::AutomationDiagnostics::default()
        },
    )
    .await;
    assert_eq!(
        calls.load(Ordering::SeqCst),
        0,
        "host-side Automation TCC probe must not run when helper is present"
    );
    assert!(finalized_helper.automation.is_none());

    // Direct mode (no helper) on macOS still runs the host-side Automation TCC probe.
    let calls_for_direct = Arc::clone(&calls);
    let finalized_direct = finalize_probe_status_in(
        &slot,
        AUTOMATION_DEADLINES,
        status(true, true, 500),
        None,
        false,
        "macos",
        move || {
            calls_for_direct.fetch_add(1, Ordering::SeqCst);
            super::super::permissions::AutomationDiagnostics::default()
        },
    )
    .await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(finalized_direct.automation.is_some());
}

#[tokio::test(start_paused = true)]
async fn automation_probe_does_not_block_status_when_slow() {
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let mut initial = status(true, true, 500);
    initial.input_monitoring = Some(false);
    let task = tokio::spawn(finalize_probe_status(
        initial,
        None,
        false,
        "macos",
        move || {
            let _ = started_tx.send(());
            let _ = release_rx.recv();
            super::super::permissions::AutomationDiagnostics::default()
        },
    ));
    started_rx.await.expect("probe started");
    let bounded =
        tokio::spawn(
            async move { tokio::time::timeout(std::time::Duration::from_secs(5), task).await },
        );
    tokio::task::yield_now().await;
    tokio::time::advance(std::time::Duration::from_secs(5)).await;
    let result = bounded.await.expect("timeout task");
    release_tx.send(()).expect("release probe");
    assert!(
        result.is_ok(),
        "slow automation probe blocked the status answer"
    );
}

/// Blocking fake Automation check: says it started, then answers `answer` once released. It makes
/// no OS permission call.
fn held_automation_check(
    answer: super::super::permissions::AutomationGrantStatus,
) -> (
    impl FnOnce() -> super::super::permissions::AutomationDiagnostics + Send + 'static,
    tokio::sync::oneshot::Receiver<()>,
    std::sync::mpsc::Sender<()>,
) {
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let check = move || {
        let _ = started_tx.send(());
        let _ = release_rx.recv();
        super::super::permissions::AutomationDiagnostics::from_targets(vec![
            super::super::permissions::AutomationTargetStatus {
                bundle_id: "com.example.target".into(),
                status: answer,
            },
        ])
    };
    (check, started_rx, release_tx)
}

/// Runs one direct-mode macOS finalize on `slot` with a held check and returns its Automation
/// answer once the soft deadline passed. The check proves it started before time moves.
async fn automation_answer_after_soft_deadline(
    slot: &ProbeSlot<super::super::permissions::AutomationDiagnostics>,
    check: impl FnOnce() -> super::super::permissions::AutomationDiagnostics + Send + 'static,
    started: tokio::sync::oneshot::Receiver<()>,
) -> super::super::permissions::AutomationDiagnostics {
    let slot = slot.clone();
    let task = tokio::spawn(async move {
        finalize_probe_status_in(
            &slot,
            AUTOMATION_DEADLINES,
            status(true, true, 500),
            None,
            false,
            "macos",
            check,
        )
        .await
    });
    started.await.expect("the automation check started");
    tokio::time::advance(AUTOMATION_DEADLINES.soft).await;
    task.await
        .expect("finalize task")
        .automation
        .expect("an automation answer")
}

#[tokio::test(start_paused = true)]
async fn a_slow_automation_check_answers_pending_at_the_soft_deadline_never_granted() {
    use super::super::permissions::AutomationGrantStatus;
    let slot = ProbeSlot::new();
    let (check, started, release) = held_automation_check(AutomationGrantStatus::Granted);
    let answer = automation_answer_after_soft_deadline(&slot, check, started).await;
    assert_eq!(answer.status, AutomationGrantStatus::Pending);
    assert_eq!(answer.waited_ms, Some(2_000));
    let note = answer
        .diagnostic_note("GOAT 2")
        .expect("pending is surfaced");
    assert!(note.contains("still running after 2s"), "{note}");
    let wire_status = serde_json::to_value(&answer).unwrap();
    assert_eq!(wire_status["status"], "pending");
    release.send(()).expect("release the check");
}

#[tokio::test(start_paused = true)]
async fn past_the_hard_deadline_the_automation_check_times_out_and_is_not_started_again() {
    use super::super::permissions::AutomationGrantStatus;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let slot = ProbeSlot::new();
    let (check, started, release) = held_automation_check(AutomationGrantStatus::Granted);
    let first = automation_answer_after_soft_deadline(&slot, check, started).await;
    assert_eq!(first.status, AutomationGrantStatus::Pending);
    tokio::time::advance(AUTOMATION_DEADLINES.hard).await;
    let second_checks = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&second_checks);
    let second = finalize_probe_status_in(
        &slot,
        AUTOMATION_DEADLINES,
        status(true, true, 500),
        None,
        false,
        "macos",
        move || {
            counted.fetch_add(1, Ordering::SeqCst);
            super::super::permissions::AutomationDiagnostics::from_targets(vec![
                super::super::permissions::AutomationTargetStatus {
                    bundle_id: "com.example.target".into(),
                    status: AutomationGrantStatus::Granted,
                },
            ])
        },
    )
    .await
    .automation
    .expect("an automation answer");
    assert_eq!(second.status, AutomationGrantStatus::TimedOut);
    assert_ne!(second.status, AutomationGrantStatus::Granted);
    assert!(
        second
            .diagnostic_note("GOAT 2")
            .is_some_and(|note| note.contains("did not answer within")),
        "{second:?}"
    );
    assert_eq!(
        second_checks.load(Ordering::SeqCst),
        0,
        "a stuck check is reused, never joined by a second one"
    );
    assert_eq!(slot.started_probes(), 1);
    release.send(()).expect("release the check");
}

#[tokio::test(start_paused = true)]
async fn a_late_automation_answer_is_the_next_checks_answer() {
    use super::super::permissions::AutomationGrantStatus;
    let slot = ProbeSlot::new();
    let (check, started, release) = held_automation_check(AutomationGrantStatus::Denied);
    let first = automation_answer_after_soft_deadline(&slot, check, started).await;
    assert_eq!(first.status, AutomationGrantStatus::Pending);
    release.send(()).expect("release the check");
    slot.settled().await;
    let next = finalize_probe_status_in(
        &slot,
        AUTOMATION_DEADLINES,
        status(true, true, 500),
        None,
        false,
        "macos",
        || panic!("the recorded late answer is used; no new check starts"),
    )
    .await
    .automation
    .expect("an automation answer");
    assert_eq!(next.status, AutomationGrantStatus::Denied);
    assert_eq!(slot.started_probes(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_fast_automation_check_answers_as_before() {
    use super::super::permissions::AutomationGrantStatus;
    let slot = ProbeSlot::new();
    for _ in 0..2 {
        let answer = finalize_probe_status_in(
            &slot,
            AUTOMATION_DEADLINES,
            status(true, true, 500),
            None,
            false,
            "macos",
            || {
                super::super::permissions::AutomationDiagnostics::from_targets(vec![
                    super::super::permissions::AutomationTargetStatus {
                        bundle_id: "com.example.target".into(),
                        status: AutomationGrantStatus::Granted,
                    },
                ])
            },
        )
        .await
        .automation
        .expect("an automation answer");
        assert_eq!(answer.status, AutomationGrantStatus::Granted);
        assert_eq!(answer.waited_ms, None);
    }
    assert_eq!(slot.started_probes(), 2, "every check reads again");
}

/// Through the helper, a check whose Accessibility / Screen Recording reads have not answered by
/// the soft deadline reads as pending; past the hard deadline as unreachable; neither grants.
#[tokio::test(start_paused = true)]
async fn a_slow_helper_check_answers_pending_then_timed_out_never_granted() {
    let slot = ProbeSlot::new();
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (_release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
    let before = tokio::time::Instant::now();
    let first = tokio::spawn({
        let slot = slot.clone();
        async move {
            bounded_driver_probe(
                &slot,
                PROBE_DEADLINES,
                PROBE_SOFT_DEADLINE,
                true,
                move || async move {
                    let _ = started_tx.send(());
                    let _ = release_rx.await;
                    Probe::Answered(status(true, true, 4242))
                },
            )
            .await
        }
    });
    started_rx.await.expect("the helper check started");
    assert_eq!(
        tokio::time::Instant::now(),
        before,
        "the check started before the clock moved"
    );
    tokio::time::advance(PROBE_SOFT_DEADLINE).await;
    let pending = first.await.expect("the first check");
    let Probe::Pending {
        reason,
        through_helper,
    } = &pending
    else {
        panic!("expected a pending check, got {pending:?}");
    };
    assert!(*through_helper);
    assert_eq!(reason, "permission check still running after 8s");
    let v = wire(&answer_with_meta_for_os(
        &pending,
        &goat("si.goat.goat2.dev"),
        1,
        &StatusMeta::default(),
        "macos",
    ));
    assert_eq!(v["state"], "helper_unreachable");
    assert_eq!(v["accessibility"], "unknown");
    assert_eq!(v["screenRecording"], "unknown");
    assert_eq!(v["driverState"], "installed");
    let next = v["nextStep"].as_str().unwrap();
    assert!(next.contains("still checking"), "{next}");
    assert!(
        !next.contains("Quit and reopen") && !next.contains("System Settings"),
        "a running check never asks for a relaunch or a re-grant: {next}"
    );
    assert_eq!(
        v["diagnosticReason"],
        "permission check still running after 8s"
    );

    tokio::time::advance(PROBE_HARD_DEADLINE).await;
    let timed_out = bounded_driver_probe(
        &slot,
        PROBE_DEADLINES,
        PROBE_SOFT_DEADLINE,
        true,
        || async { panic!("a stuck check is reused, never joined by a second one") },
    )
    .await;
    assert!(
        matches!(&timed_out, Probe::HelperUnreachable(reason) if reason == "permission check did not answer within 25s"),
        "{timed_out:?}"
    );
    assert_eq!(slot.started_probes(), 1);
    // Direct mode: the driver itself is what did not answer.
    let direct = ProbeSlot::new();
    let (_hold_tx, hold_rx) = tokio::sync::oneshot::channel::<()>();
    let direct_pending = bounded_driver_probe(
        &direct,
        PROBE_DEADLINES,
        PROBE_SOFT_DEADLINE,
        false,
        move || async move {
            let _ = hold_rx.await;
            Probe::Answered(status(true, true, 500))
        },
    )
    .await;
    let v = wire(&answer_with_meta_for_os(
        &direct_pending,
        &goat("si.goat.goat2.dev"),
        1,
        &StatusMeta::default(),
        "macos",
    ));
    assert_eq!(v["state"], "driver_unavailable");
    assert_eq!(v["accessibility"], "unknown");
}

/// Computer use readiness waits for the whole check: a check that answers between the soft and
/// the hard deadline is that caller's answer.
#[tokio::test(start_paused = true)]
async fn a_full_wait_takes_an_answer_after_the_soft_deadline() {
    let slot = ProbeSlot::new();
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
    let task = tokio::spawn({
        let slot = slot.clone();
        async move {
            bounded_driver_probe(
                &slot,
                PROBE_DEADLINES,
                PROBE_DEADLINES.hard,
                true,
                move || async move {
                    let _ = started_tx.send(());
                    let _ = release_rx.await;
                    Probe::Answered(status(true, true, 4242))
                },
            )
            .await
        }
    });
    started_rx.await.expect("the helper check started");
    tokio::time::advance(PROBE_SOFT_DEADLINE + Duration::from_secs(1)).await;
    release_tx.send(()).expect("release the check");
    assert!(matches!(task.await.unwrap(), Probe::Answered(_)));
}

/// PR-074 review P1: a grant a check recorded after its Peek caller left is never an app
/// action's answer. After the 10 s readiness reuse the person revoked the grants; a Full wait
/// checks again and reads them missing.
#[tokio::test(start_paused = true)]
async fn a_full_wait_never_takes_a_grant_recorded_for_a_peek() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let slot = ProbeSlot::new();
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
    let before = tokio::time::Instant::now();
    let peek = driver_check(&slot, ProbeWait::Peek, true, move || async move {
        let _ = started_tx.send(());
        let _ = release_rx.await;
        Probe::Answered(status(true, true, 500))
    })
    .await;
    assert!(matches!(peek, Probe::Pending { .. }), "{peek:?}");
    started_rx.await.expect("the peeked check started");
    assert_eq!(
        tokio::time::Instant::now(),
        before,
        "the check started before the clock moved"
    );
    release_tx.send(()).expect("release the check");
    slot.settled().await;
    // Past the 10 s an app action's readiness answer is reused for.
    tokio::time::advance(Duration::from_secs(11)).await;
    let fresh = Arc::new(AtomicUsize::new(0));
    let calls = Arc::clone(&fresh);
    let full = driver_check(&slot, ProbeWait::Full, true, move || {
        calls.fetch_add(1, Ordering::SeqCst);
        async { Probe::Answered(status(false, false, 500)) }
    })
    .await;
    assert_eq!(
        fresh.load(Ordering::SeqCst),
        1,
        "an app action's readiness started no fresh check: {full:?}"
    );
    assert_eq!(slot.started_probes(), 2);
    let answer = answer_with_meta_for_os(
        &full,
        &goat("si.goat.goat2.dev"),
        1,
        &StatusMeta::default(),
        "macos",
    );
    assert_eq!(answer.state, ComputerUseReadiness::PermissionMissing);
}

#[test]
fn cross_os_serves_and_panes_avoid_macos_urls_on_windows_and_linux() {
    assert!(serves_for_os("macos"));
    assert!(serves_for_os("windows"));
    assert!(serves_for_os("linux"));
    assert!(!serves_for_os("freebsd"));

    let mac_panes = panes_for_os("macos");
    assert!(
        mac_panes
            .accessibility
            .url
            .starts_with("x-apple.systempreferences:")
    );
    assert!(
        mac_panes
            .screen_recording
            .url
            .starts_with("x-apple.systempreferences:")
    );

    let win_panes = panes_for_os("windows");
    assert!(
        !win_panes
            .accessibility
            .url
            .contains("x-apple.systempreferences")
    );
    assert!(
        !win_panes
            .screen_recording
            .url
            .contains("x-apple.systempreferences")
    );
    assert!(win_panes.accessibility.url.starts_with("ms-settings:"));
    assert!(win_panes.screen_recording.url.starts_with("ms-settings:"));

    let linux_panes = panes_for_os("linux");
    assert!(
        !linux_panes
            .accessibility
            .url
            .contains("x-apple.systempreferences")
    );
    assert!(
        !linux_panes
            .screen_recording
            .url
            .contains("x-apple.systempreferences")
    );

    // Full wire roundtrip with Windows & Linux PermissionStatus payloads.
    let win_status: PermissionStatus = serde_json::from_value(json!({
        "elevated": false,
        "integrity_level": "Medium",
        "integrity_level_rid": 8192,
        "uia": true,
        "post_message": true
    }))
    .unwrap();
    let win_answer = answer_with_meta_for_os(
        &Probe::Answered(win_status),
        &HostTcc::NotApplicable,
        123,
        &StatusMeta {
            enabled: Some(true),
            ..Default::default()
        },
        "windows",
    );
    let win_wire = wire(&win_answer);
    assert_eq!(win_wire["platform"], "windows");
    assert_eq!(win_wire["state"], "ready");
    assert_eq!(win_wire["accessibility"], "unknown");
    assert_eq!(win_wire["screenRecording"], "unknown");
    assert_eq!(win_wire["needsRestart"], false);
    assert!(
        !win_wire["panes"]["accessibility"]["url"]
            .as_str()
            .unwrap()
            .contains("x-apple")
    );

    let linux_status: PermissionStatus = serde_json::from_value(json!({
        "x11": true,
        "wayland": true,
        "wayland_enabled": true,
        "atspi": true,
        "portal_capture": true
    }))
    .unwrap();
    let linux_answer = answer_with_meta_for_os(
        &Probe::Answered(linux_status),
        &HostTcc::NotApplicable,
        124,
        &StatusMeta {
            enabled: Some(true),
            ..Default::default()
        },
        "linux",
    );
    let linux_wire = wire(&linux_answer);
    assert_eq!(linux_wire["platform"], "linux");
    assert_eq!(linux_wire["state"], "ready");
    assert_eq!(linux_wire["accessibility"], "unknown");
    assert_eq!(linux_wire["screenRecording"], "unknown");
    assert_eq!(linux_wire["needsRestart"], false);
    assert!(
        !linux_wire["panes"]["accessibility"]["url"]
            .as_str()
            .unwrap()
            .contains("x-apple")
    );
}

#[test]
fn windows_secure_desktop_and_non_macos_needs_restart_and_copy_isolation() {
    let win_status: PermissionStatus = serde_json::from_value(json!({
        "elevated": false,
        "uia": true,
        "inputDesktop": "Winlogon",
        "connectState": "active"
    }))
    .unwrap();
    let preflight = super::super::permissions::probe_windows_preflight_with_status(
        None,
        None,
        win_status.windows.as_deref(),
    );
    assert!(preflight.secure_desktop);
    let answer = answer_with_meta_for_os(
        &Probe::Answered(win_status),
        &HostTcc::NotApplicable,
        500,
        &StatusMeta {
            enabled: Some(true),
            secure_desktop: preflight.secure_desktop,
            platform_preflight: Some(preflight),
            ..Default::default()
        },
        "windows",
    );
    let serialized = serde_json::to_string(&wire(&answer)).unwrap();
    assert_eq!(answer.state, ComputerUseReadiness::DriverUnavailable);
    assert_eq!(answer.needs_restart, Some(false));
    assert!(
        !serialized.contains("macOS")
            && !serialized.contains("System Settings")
            && !serialized.contains("x-apple.systempreferences"),
        "Windows answer leaked macOS copy: {serialized}"
    );
    assert!(
        answer
            .diagnostic_reason
            .as_deref()
            .unwrap_or("")
            .contains("Winlogon")
    );

    // Even with a macOS-shaped missing ScreenRecording status evaluated under Windows/Linux,
    // `needs_restart` stays false and copy stays non-macOS.
    for os in ["windows", "linux"] {
        let mut missing_sr = status(true, false, 500);
        missing_sr.input_monitoring = Some(false);
        let ans = answer_with_meta_for_os(
            &Probe::Answered(missing_sr),
            &HostTcc::NotApplicable,
            501,
            &StatusMeta {
                enabled: Some(true),
                ..Default::default()
            },
            os,
        );
        assert_eq!(ans.needs_restart, Some(false));
        let s = serde_json::to_string(&wire(&ans)).unwrap();
        assert!(!s.contains("macOS"), "{os}: {s}");
        assert!(!s.contains("System Settings"), "{os}: {s}");
        assert!(!s.contains("x-apple.systempreferences"), "{os}: {s}");
    }
}

/// The real driver answers the probe (its manifest allows check_permissions alone). From a
/// terminal or an agent shell the host is not a GOAT app, so the state is identity_unverified;
/// inside GOAT 2 (Dev) it is ready or permission_missing.
#[tokio::test]
#[ignore = "real macOS driver: needs GOAT2_CUA_DRIVER (scripts/fetch-cua-driver.sh)"]
async fn the_real_driver_answers_the_probe() {
    let dir = tempfile::tempdir().unwrap();
    let launch = launch_for(dir.path()).expect("set GOAT2_CUA_DRIVER");
    let p = read(Some(launch)).await;
    eprintln!("{}", serde_json::to_string(&p).unwrap());
    assert_ne!(p.state, ComputerUseReadiness::DriverUnavailable);
    wire(&p);
}

#[tokio::test]
async fn host_tcc_cache_never_pins_unlinked_bundle_and_rechecks_positive_path() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let cache = HostTccCache::new();
    let probes = Arc::new(AtomicUsize::new(0));

    // 1. UnlinkedBundle is never cached permanently.
    let p1 = Arc::clone(&probes);
    let first = cache
        .get_or_probe(
            move || {
                p1.fetch_add(1, Ordering::SeqCst);
                (
                    HostTcc::UnlinkedBundle {
                        pid: 77,
                        last_errno: 2,
                    },
                    None,
                )
            },
            |_| Some((1, 100)),
        )
        .await;
    assert_eq!(
        first,
        HostTcc::UnlinkedBundle {
            pid: 77,
            last_errno: 2
        }
    );

    let p2 = Arc::clone(&probes);
    let second = cache
        .get_or_probe(
            move || {
                p2.fetch_add(1, Ordering::SeqCst);
                (
                    HostTcc::Responsible {
                        pid: 77,
                        bundle_id: Some("si.goat.goat2".into()),
                        team_id: Some("U9ATA49N28".into()),
                    },
                    Some(ExeIdentity {
                        path: std::path::PathBuf::from(
                            "/Applications/GOAT 2.app/Contents/MacOS/GOAT 2",
                        ),
                        dev_ino: Some((1, 100)),
                    }),
                )
            },
            |_| Some((1, 100)),
        )
        .await;
    assert_eq!(probes.load(Ordering::SeqCst), 2);
    assert!(matches!(
        second,
        HostTcc::Responsible {
            bundle_id: Some(_),
            ..
        }
    ));

    // 2. While path still matches (dev, ino) on disk, positive Responsible answer is reused without re-probing.
    let p3 = Arc::clone(&probes);
    let third = cache
        .get_or_probe(
            move || {
                p3.fetch_add(1, Ordering::SeqCst);
                (HostTcc::Unknown, None)
            },
            |_| Some((1, 100)),
        )
        .await;
    assert_eq!(probes.load(Ordering::SeqCst), 2);
    assert_eq!(third, second);

    // 3. Atomic bundle swap (same pathname, NEW inode (1, 200)) invalidates cache and re-probes!
    let p4 = Arc::clone(&probes);
    let swapped = cache
        .get_or_probe(
            move || {
                p4.fetch_add(1, Ordering::SeqCst);
                (
                    HostTcc::UnlinkedBundle {
                        pid: 77,
                        last_errno: 2,
                    },
                    None,
                )
            },
            |_| Some((1, 200)),
        )
        .await;
    assert_eq!(probes.load(Ordering::SeqCst), 3);
    assert_eq!(
        swapped,
        HostTcc::UnlinkedBundle {
            pid: 77,
            last_errno: 2
        }
    );

    // 4. Unlinked executable (None / ENOENT) also re-probes cleanly.
    let p5 = Arc::clone(&probes);
    let fourth = cache
        .get_or_probe(
            move || {
                p5.fetch_add(1, Ordering::SeqCst);
                (
                    HostTcc::UnlinkedBundle {
                        pid: 77,
                        last_errno: 2,
                    },
                    None,
                )
            },
            |_| None,
        )
        .await;
    assert_eq!(probes.load(Ordering::SeqCst), 4);
    assert_eq!(
        fourth,
        HostTcc::UnlinkedBundle {
            pid: 77,
            last_errno: 2
        }
    );

    // 4. answer_with_meta_for_os emits honest update-restart guidance, never terminal copy.
    let perm_status: PermissionStatus = serde_json::from_value(json!({
        "accessibility": true,
        "screen_recording": true,
        "source": { "attribution": "host", "embedded": true, "pid": 88, "responsible_pid": 77 }
    }))
    .unwrap();
    let ans = answer_with_meta_for_os(
        &Probe::Answered(perm_status),
        &fourth,
        100,
        &StatusMeta::default(),
        "macos",
    );
    assert_eq!(ans.state, ComputerUseReadiness::IdentityUnverified);
    let step = ans.next_step.expect("next_step present");
    assert!(step.contains("updated or moved on disk"));
    assert!(step.contains("Quit and reopen"));
    assert!(!step.contains("terminal"));
}

/// The Settings read itself: a check already running for this launch is joined (no second
/// driver), answered as pending at the soft deadline, and flagged so callers keep what they knew.
#[tokio::test(start_paused = true)]
async fn the_settings_read_joins_a_running_check_and_answers_pending() {
    let dir = tempfile::tempdir().unwrap();
    let helper_app = HelperApp {
        app: dir.path().join("Never Started.app"),
        executable: dir.path().join("never-started"),
        bundle_id: "si.goat.goat2.dev.computer-use".into(),
        source: super::super::helper::HelperSource::Bundled,
    };
    let launch = DriverLaunch::through(helper_app, dir.path().join("probe"));
    let slot = launch_slot(&launch);
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (_release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
    let running = tokio::spawn({
        let slot = slot.clone();
        async move {
            bounded_driver_probe(
                &slot,
                PROBE_DEADLINES,
                PROBE_DEADLINES.hard,
                true,
                move || async move {
                    let _ = started_tx.send(());
                    let _ = release_rx.await;
                    Probe::Answered(status(true, true, 4242))
                },
            )
            .await
        }
    });
    started_rx.await.expect("the running check started");

    let read = read_for_settings(Some(launch), true, None).await;
    assert!(read.check_pending);
    assert_eq!(read.input_monitoring, None);
    assert_eq!(
        read.permissions.state,
        ComputerUseReadiness::HelperUnreachable
    );
    assert_eq!(
        read.permissions.accessibility,
        ComputerUseGrant::Undetermined
    );
    assert_eq!(
        read.permissions.screen_recording,
        ComputerUseGrant::Undetermined
    );
    assert!(
        read.permissions
            .next_step
            .as_deref()
            .is_some_and(|step| step.contains("still checking")),
        "{:?}",
        read.permissions.next_step
    );
    assert_eq!(
        slot.started_probes(),
        1,
        "the Settings read never starts a second driver"
    );
    wire(&read.permissions);
    running.abort();
}

/// Regression (#5637): when the disclaimed macOS helper bundle's own preflight in `hello`
/// reports `screenRecording: true` (and `accessibility: true`) while the child `cua-driver`'s
/// `check_permissions` returns a false-negative `screen_recording: false` with valid helper
/// attribution, `probe` must reconcile the attributed helper grant and report `Ready` /
/// `Granted` instead of sticking on Screen Recording "Not allowed".
#[cfg(target_os = "macos")]
#[tokio::test]
async fn helper_hello_screen_recording_grant_reconciles_driver_false_negative() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("fake-helper-mcp");
    let bundle_id = "si.goat.goat2.nightly.computer-use";
    let version = super::super::pin::DRIVER_VERSION;
    crate::cua::test_script::write_fake_executable(
        &exe,
        format!(
            r#"#!/usr/bin/env python3
import json, os, sys

helper_pid = os.getpid()
driver_pid = helper_pid + 1000
sys.stderr.write(json.dumps({{
    "type": "hello",
    "protocol": 1,
    "pid": helper_pid,
    "bundleId": {bundle_id:?},
    "features": ["watch", "frames", "framesPrivacy", "captureCheck", "sessions", "overlayAck"],
    "accessibility": True,
    "screenRecording": True,
    "inputMonitoring": True,
}}) + "\n")
sys.stderr.flush()

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    req_id = msg.get("id")
    if method == "initialize":
        resp = {{
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {{
                "protocolVersion": "2025-06-18",
                "capabilities": {{"tools": {{}}}},
                "serverInfo": {{"name": "cua-driver", "version": {version:?}}},
            }},
        }}
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
    elif method == "tools/call":
        resp = {{
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {{
                "content": [{{"type": "text", "text": "ok"}}],
                "structuredContent": {{
                    "accessibility": True,
                    "screen_recording": False,
                    "direct_capture_status": "not_checked",
                    "source": {{
                        "attribution": "host",
                        "embedded": True,
                        "pid": driver_pid,
                        "responsible_pid": helper_pid,
                        "responsible_bundle_id": {bundle_id:?},
                    }},
                }},
            }},
        }}
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
"#
        ),
    );
    let helper_app = HelperApp {
        app: dir.path().join("GOAT 2 Computer Use (Nightly).app"),
        executable: exe,
        bundle_id: bundle_id.into(),
        source: super::super::helper::HelperSource::Bundled,
    };
    let launch = DriverLaunch::through(helper_app.clone(), dir.path().join("probe"));
    let probed = probe(&launch).await;
    let host = HostTcc::Responsible {
        pid: 500,
        bundle_id: Some("si.goat.goat2.nightly".into()),
        team_id: Some(super::super::permissions::GOAT_DEVELOPER_ID_TEAM.into()),
    };
    let meta = StatusMeta {
        enabled: Some(true),
        helper: Some(helper_app),
        ..Default::default()
    };
    let answer = answer_with_meta_for_os(&probed, &host, 100, &meta, "macos");
    assert_eq!(answer.state, ComputerUseReadiness::Ready, "{answer:?}");
    assert_eq!(answer.accessibility, ComputerUseGrant::Granted);
    assert_eq!(answer.screen_recording, ComputerUseGrant::Granted);
    assert_eq!(answer.next_step, None);
}

#[tokio::test]
async fn helper_hello_reconciliation_preserves_revocation_unattributed_and_legacy_behavior() {
    let slot = ProbeSlot::new();
    let host = HostTcc::Responsible {
        pid: 500,
        bundle_id: Some("si.goat.goat2.nightly".into()),
        team_id: Some(super::super::permissions::GOAT_DEVELOPER_ID_TEAM.into()),
    };

    // 1. Genuine denial / revocation: both helper and driver report screen_recording=false -> Missing.
    let denied = finalize_probe_status_in(
        &slot,
        AUTOMATION_DEADLINES,
        status(true, false, 4242),
        Some(super::super::driver::HelperHello {
            pid: 4242,
            bundle_id: "si.goat.goat2.nightly.computer-use".into(),
            features: vec!["sessions".into(), "overlayAck".into()],
            accessibility: Some(true),
            screen_recording: Some(false),
            input_monitoring: Some(true),
        }),
        true,
        "macos",
        super::super::permissions::AutomationDiagnostics::default,
    )
    .await;
    assert!(!denied.screen_recording);
    let denied_ans = answer_with_meta_for_os(
        &Probe::Answered(denied),
        &host,
        100,
        &StatusMeta::default(),
        "macos",
    );
    assert_eq!(denied_ans.state, ComputerUseReadiness::PermissionMissing);
    assert_eq!(denied_ans.screen_recording, ComputerUseGrant::Missing);

    // 2. Security negative case: driver responsible_pid does NOT match helper pid -> never promotes.
    let mismatched = finalize_probe_status_in(
        &slot,
        AUTOMATION_DEADLINES,
        status(true, false, 9999),
        Some(super::super::driver::HelperHello {
            pid: 4242,
            bundle_id: "si.goat.goat2.nightly.computer-use".into(),
            features: vec!["sessions".into(), "overlayAck".into()],
            accessibility: Some(true),
            screen_recording: Some(true),
            input_monitoring: Some(true),
        }),
        true,
        "macos",
        super::super::permissions::AutomationDiagnostics::default,
    )
    .await;
    assert!(!mismatched.screen_recording);
    let mismatched_ans = answer_with_meta_for_os(
        &Probe::Answered(mismatched),
        &host,
        100,
        &StatusMeta::default(),
        "macos",
    );
    assert_eq!(
        mismatched_ans.state,
        ComputerUseReadiness::IdentityUnverified
    );
    assert_eq!(
        mismatched_ans.screen_recording,
        ComputerUseGrant::Undetermined
    );

    // 3. Verified GOAT host sees Ready/Granted after helper reconciliation, while a terminal
    //    host stays IdentityUnverified even when helper reconciles.
    let reconciled = finalize_probe_status_in(
        &slot,
        AUTOMATION_DEADLINES,
        status(true, false, 4242),
        Some(super::super::driver::HelperHello {
            pid: 4242,
            bundle_id: "si.goat.goat2.nightly.computer-use".into(),
            features: vec!["sessions".into(), "overlayAck".into()],
            accessibility: Some(true),
            screen_recording: Some(true),
            input_monitoring: Some(true),
        }),
        true,
        "macos",
        super::super::permissions::AutomationDiagnostics::default,
    )
    .await;
    assert!(reconciled.screen_recording);
    assert_eq!(reconciled.screen_recording_grant, Some(true));
    let verified_ans = answer_with_meta_for_os(
        &Probe::Answered(reconciled.clone()),
        &host,
        100,
        &StatusMeta::default(),
        "macos",
    );
    assert_eq!(verified_ans.state, ComputerUseReadiness::Ready);
    assert_eq!(verified_ans.accessibility, ComputerUseGrant::Granted);
    assert_eq!(verified_ans.screen_recording, ComputerUseGrant::Granted);

    let terminal_ans = answer_with_meta_for_os(
        &Probe::Answered(reconciled),
        &goat("com.apple.Terminal"),
        100,
        &StatusMeta::default(),
        "macos",
    );
    assert_eq!(terminal_ans.state, ComputerUseReadiness::IdentityUnverified);
    assert_eq!(
        terminal_ans.screen_recording,
        ComputerUseGrant::Undetermined
    );

    // 4. Older helper without hello grants keeps driver's false result untouched.
    let older = finalize_probe_status_in(
        &slot,
        AUTOMATION_DEADLINES,
        status(true, false, 4242),
        Some(super::super::driver::HelperHello {
            pid: 4242,
            bundle_id: "si.goat.goat2.nightly.computer-use".into(),
            features: vec!["sessions".into(), "overlayAck".into()],
            accessibility: None,
            screen_recording: None,
            input_monitoring: None,
        }),
        true,
        "macos",
        super::super::permissions::AutomationDiagnostics::default,
    )
    .await;
    assert!(!older.screen_recording);

    // 5. One-way reconciliation never demotes a positive driver grant when helper reports false.
    let no_demote = finalize_probe_status_in(
        &slot,
        AUTOMATION_DEADLINES,
        status(true, true, 4242),
        Some(super::super::driver::HelperHello {
            pid: 4242,
            bundle_id: "si.goat.goat2.nightly.computer-use".into(),
            features: vec!["sessions".into(), "overlayAck".into()],
            accessibility: Some(false),
            screen_recording: Some(false),
            input_monitoring: Some(true),
        }),
        true,
        "macos",
        super::super::permissions::AutomationDiagnostics::default,
    )
    .await;
    assert!(no_demote.accessibility);
    assert!(no_demote.screen_recording);

    // 6. Accessibility false negative from driver also reconciles when helper preflight is true.
    let acc_reconciled = finalize_probe_status_in(
        &slot,
        AUTOMATION_DEADLINES,
        status(false, true, 4242),
        Some(super::super::driver::HelperHello {
            pid: 4242,
            bundle_id: "si.goat.goat2.nightly.computer-use".into(),
            features: vec!["sessions".into(), "overlayAck".into()],
            accessibility: Some(true),
            screen_recording: Some(true),
            input_monitoring: Some(true),
        }),
        true,
        "macos",
        super::super::permissions::AutomationDiagnostics::default,
    )
    .await;
    assert!(acc_reconciled.accessibility);
    assert_eq!(acc_reconciled.accessibility_grant, Some(true));

    // 7. Non-macOS platforms never run macOS helper reconciliation.
    for os in ["linux", "windows"] {
        let non_mac = finalize_probe_status_in(
            &slot,
            AUTOMATION_DEADLINES,
            status(true, false, 4242),
            Some(super::super::driver::HelperHello {
                pid: 4242,
                bundle_id: "si.goat.goat2.nightly.computer-use".into(),
                features: vec!["sessions".into(), "overlayAck".into()],
                accessibility: Some(true),
                screen_recording: Some(true),
                input_monitoring: Some(true),
            }),
            true,
            os,
            super::super::permissions::AutomationDiagnostics::default,
        )
        .await;
        assert!(!non_mac.screen_recording, "{os}");
    }

    // 8. Disallowed/legacy bundle_id, pid == 0, or mismatched responsible_bundle_id never promote.
    let legacy_helper = finalize_probe_status_in(
        &slot,
        AUTOMATION_DEADLINES,
        status(true, false, 4242),
        Some(super::super::driver::HelperHello {
            pid: 4242,
            bundle_id: "si.goat.desktop.nightly.computer-use".into(),
            features: vec!["sessions".into(), "overlayAck".into()],
            accessibility: Some(true),
            screen_recording: Some(true),
            input_monitoring: Some(true),
        }),
        true,
        "macos",
        super::super::permissions::AutomationDiagnostics::default,
    )
    .await;
    assert!(!legacy_helper.screen_recording);

    let zero_pid = finalize_probe_status_in(
        &slot,
        AUTOMATION_DEADLINES,
        status(true, false, 0),
        Some(super::super::driver::HelperHello {
            pid: 0,
            bundle_id: "si.goat.goat2.nightly.computer-use".into(),
            features: vec!["sessions".into(), "overlayAck".into()],
            accessibility: Some(true),
            screen_recording: Some(true),
            input_monitoring: Some(true),
        }),
        true,
        "macos",
        super::super::permissions::AutomationDiagnostics::default,
    )
    .await;
    assert!(!zero_pid.screen_recording);

    let wrong_bundle_source: PermissionStatus = serde_json::from_value(json!({
        "accessibility": true,
        "screen_recording": false,
        "source": {
            "attribution": "host",
            "embedded": true,
            "pid": 31688,
            "responsible_pid": 4242,
            "responsible_bundle_id": "com.example.other"
        }
    }))
    .unwrap();
    let wrong_bundle = finalize_probe_status_in(
        &slot,
        AUTOMATION_DEADLINES,
        wrong_bundle_source,
        Some(super::super::driver::HelperHello {
            pid: 4242,
            bundle_id: "si.goat.goat2.nightly.computer-use".into(),
            features: vec!["sessions".into(), "overlayAck".into()],
            accessibility: Some(true),
            screen_recording: Some(true),
            input_monitoring: Some(true),
        }),
        true,
        "macos",
        super::super::permissions::AutomationDiagnostics::default,
    )
    .await;
    assert!(!wrong_bundle.screen_recording);
}

#[test]
fn packaged_nightly_hello_requires_two_real_distinct_processes() {
    let host = goat("si.goat.goat2.nightly");
    let bundle = "si.goat.goat2.nightly.computer-use";
    for (pid, expected) in [
        (900_u64, ComputerUseReadiness::Ready),
        (0, ComputerUseReadiness::IdentityUnverified),
        (u64::MAX, ComputerUseReadiness::IdentityUnverified),
        (4242, ComputerUseReadiness::IdentityUnverified),
    ] {
        let mut probe = status(true, false, 4242);
        let source = probe.source.as_mut().unwrap();
        source["pid"] = json!(pid);
        source["responsible_bundle_id"] = json!(bundle);
        probe.helper = Some(super::super::driver::HelperHello {
            pid: 4242,
            bundle_id: bundle.into(),
            features: vec![],
            accessibility: Some(true),
            screen_recording: Some(true),
            input_monitoring: None,
        });
        reconcile_helper_grants(&mut probe);
        let answer = answer_with_meta_for_os(
            &Probe::Answered(probe),
            &host,
            100,
            &StatusMeta::default(),
            "macos",
        );
        assert_eq!(answer.state, expected, "driver pid {pid}");
    }
}

#[tokio::test]
async fn windows_failed_preflight_task_cannot_report_ready_grants() {
    let task = tokio::spawn(std::future::pending());
    task.abort();
    let result = completed_preflight("windows", task.await);
    let answer = answer_with_meta_for_os(
        &Probe::Answered(status(true, true, 500)),
        &HostTcc::NotApplicable,
        100,
        &StatusMeta {
            enabled: Some(true),
            platform_preflight: result,
            ..Default::default()
        },
        "windows",
    );
    assert_eq!(answer.state, ComputerUseReadiness::DriverUnavailable);
    assert!(answer.next_step.as_deref().unwrap().contains("preflight"));
    assert!(completed_preflight("windows", Ok(None)).is_none());
}
