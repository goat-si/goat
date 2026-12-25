use serde_json::json;

use super::*;

/// The GOAT 2 (Dev) app as the host reads it: responsible pid 500, its bundle id (ad-hoc dev).
fn app() -> HostTcc {
    HostTcc::Responsible {
        pid: 500,
        bundle_id: Some("si.goat.goat2.dev".into()),
        team_id: None,
    }
}

/// The same responsible pid, but the process is some other app (a terminal).
fn terminal() -> HostTcc {
    HostTcc::Responsible {
        pid: 500,
        bundle_id: Some("com.apple.Terminal".into()),
        team_id: None,
    }
}

// A real answer of the driver (embedded, pen-macmini 2026-11-30; 4691caa3 and the pinned
// 0.69.0-goat.1 answer the same), started from an agent tool's shell: the driver says
// "host", but its responsible process is itself (responsible_pid == pid).
const REAL_SELF_RESPONSIBLE: &str = r#"{"accessibility": true, "direct_capture_error": null, "direct_capture_status": "not_checked", "screen_recording": false, "screen_recording_capturable": null, "source": {"attribution": "host", "direct_runtime": false, "disclaim_env": false, "embedded": true, "executable": "/x/cua-driver", "host_bundle_id": "", "parent_pid": 31687, "pid": 31688, "responsible_bundle_id": null, "responsible_executable": "/x/cua-driver", "responsible_pid": 31688, "responsible_ppid": 31687}}"#;

/// An answer whose responsible process is `responsible_pid`.
fn answer(accessibility: bool, screen_recording: bool, responsible_pid: u64) -> PermissionStatus {
    serde_json::from_value(json!({
        "accessibility": accessibility, "screen_recording": screen_recording,
        "source": {"attribution": "host", "embedded": true, "pid": 31688,
                   "responsible_pid": responsible_pid,
                   "responsible_executable": "/Applications/Some.app/Contents/MacOS/Some"}
    }))
    .unwrap()
}

/// G36: through the helper, the grants are the helper service's: the driver must report the
/// helper's pid as its responsible process, the helper must be a GOAT 2 helper, and the
/// host must still run inside a GOAT app.
#[test]
fn gatekeeper_and_automation_diagnostics_are_non_breaking() {
    let accepted =
        parse_spctl_assessment("", "/path: accepted\nsource=Notarized Developer ID\n", true);
    assert_eq!(
        accepted,
        GatekeeperAssessment::Accepted {
            source: Some("Notarized Developer ID".into())
        }
    );
    let rejected = parse_spctl_assessment("", "/path: rejected\nsource=Unnotarized\n", false);
    assert!(!rejected.is_blocking("si.goat.goat2", GatekeeperPolicy::Advisory));
    assert!(rejected.is_blocking("si.goat.goat2", GatekeeperPolicy::EnforceRelease));
    assert!(!rejected.is_blocking("si.goat.goat2.dev", GatekeeperPolicy::EnforceRelease));
    assert!(
        rejected
            .diagnostic_note("si.goat.goat2")
            .unwrap()
            .contains("rejected")
    );
    let info = CodeSignatureInfo {
        bundle_id: "si.goat.goat2.dev".into(),
        cdhash: "abc".into(),
        team_id: None,
    };
    assert_eq!(
        assess_gatekeeper(
            std::path::Path::new("/absent"),
            &info,
            BundleTrustMode::AllowAdHocDevOnly
        ),
        GatekeeperAssessment::SkippedAdHocDev
    );
    for (code, expected) in [
        (0, AutomationGrantStatus::Granted),
        (-1743, AutomationGrantStatus::Denied),
        (-1744, AutomationGrantStatus::NotDetermined),
        (-600, AutomationGrantStatus::AppNotRunning),
        (4, AutomationGrantStatus::Unknown),
    ] {
        assert_eq!(automation_status_from_osstatus(code), expected);
    }
    let diag = AutomationDiagnostics::from_targets(vec![
        AutomationTargetStatus {
            bundle_id: "com.example.target".into(),
            status: AutomationGrantStatus::Denied,
        },
        AutomationTargetStatus {
            bundle_id: "com.example.ok".into(),
            status: AutomationGrantStatus::Granted,
        },
    ]);
    assert_eq!(diag.status, AutomationGrantStatus::Denied);
    let note = diag.diagnostic_note("GOAT").unwrap();
    assert!(
        note.contains("com.example.target")
            && note.contains("System Settings > Privacy & Security > Automation")
            && !note.contains("com.example.ok")
    );
    assert_eq!(
        AutomationDiagnostics::default().status,
        AutomationGrantStatus::Unknown
    );
}

#[test]
fn through_the_helper_only_the_helper_service_counts() {
    let helper = |pid: u32, id: &str| super::super::driver::HelperHello {
        pid,
        bundle_id: id.into(),
        features: Vec::new(),
        accessibility: None,
        screen_recording: None,
        input_monitoring: None,
    };
    let mut status = answer(true, true, 900);
    status.helper = Some(helper(900, "si.goat.goat2.dev.computer-use"));
    assert!(status.host_attributed(&app()));
    assert!(
        status
            .not_ready("GOAT 2 Computer Use (Dev)", &app())
            .is_none()
    );
    // Not the helper's grants: the host app's, a terminal's, or the driver's own.
    for responsible in [500, 777, 31688] {
        let mut other = answer(true, true, responsible);
        other.helper = Some(helper(900, "si.goat.goat2.dev.computer-use"));
        assert!(!other.host_attributed(&app()), "{responsible}");
    }
    // Legacy v1 helper bundle IDs and unrelated bundle IDs are rejected strictly.
    for id in [
        "si.goat.desktop.dev.computer-use",
        "si.goat.desktop.nightly.computer-use",
        "si.goat.desktop.computer-use",
        "com.example.helper",
        "si.goat.goat2.dev",
    ] {
        let mut other = answer(true, true, 900);
        other.helper = Some(helper(900, id));
        assert!(!other.host_attributed(&app()), "{id}");
    }
    // GOAT 2 release, nightly, and dev helpers are accepted.
    for id in [
        "si.goat.goat2.computer-use",
        "si.goat.goat2.nightly.computer-use",
        "si.goat.goat2.dev.computer-use",
    ] {
        let mut valid = answer(true, true, 900);
        valid.helper = Some(helper(900, id));
        assert!(valid.host_attributed(&app()), "{id}");
    }
    // The host itself must run in a GOAT app.
    assert!(!status.host_attributed(&terminal()));
    assert!(!status.host_attributed(&HostTcc::Unknown));
    // A driver naming another responsible bundle.
    let mut named: PermissionStatus = serde_json::from_value(json!({
        "accessibility": true, "screen_recording": true,
        "source": {"attribution": "host", "embedded": true, "pid": 31688,
                   "responsible_pid": 900, "responsible_bundle_id": "si.goat.goat2.dev"}
    }))
    .unwrap();
    named.helper = Some(helper(900, "si.goat.goat2.dev.computer-use"));
    assert!(!named.host_attributed(&app()));
    // The helper field never comes from the driver's answer.
    let forged: PermissionStatus = serde_json::from_value(json!({
        "accessibility": true, "screen_recording": true,
        "helper": {"pid": 900, "bundle_id": "si.goat.goat2.dev.computer-use"},
        "source": {"attribution": "host", "embedded": true, "pid": 31688, "responsible_pid": 900}
    }))
    .unwrap();
    assert!(forged.helper.is_none());
    assert!(!forged.host_attributed(&app()));
}

#[test]
fn a_driver_that_is_its_own_responsible_process_proves_nothing_about_the_app() {
    let status: PermissionStatus = serde_json::from_str(REAL_SELF_RESPONSIBLE).unwrap();
    assert!(status.accessibility, "the booleans look fine...");
    // ...but they are the driver's own, even if the host happened to be that pid.
    assert!(!status.host_attributed(&app()));
    assert!(!status.host_attributed(&HostTcc::Responsible {
        pid: 31688,
        bundle_id: Some("si.goat.goat2.dev".into()),
        team_id: None,
    }));
    let error = status.not_ready("GOAT 2 (Dev)", &app()).expect("not ready");
    assert_eq!(error.reason, "computer_use_identity_unverified");
    let details = error.details.unwrap();
    assert_eq!(details["responsibleExecutable"], json!("/x/cua-driver"));
    assert!(
        details["nextStep"]
            .as_str()
            .unwrap()
            .contains("from GOAT 2 (Dev)")
    );
}

#[test]
fn grants_of_another_responsible_app_such_as_a_terminal_are_refused() {
    // Round-2 review counterexample: responsible pid > 1 and not the driver, but not GOAT.
    let terminal = answer(true, true, 777);
    assert!(!terminal.host_attributed(&app()));
    assert_eq!(
        terminal.not_ready("GOAT 2 (Dev)", &app()).unwrap().reason,
        "computer_use_identity_unverified"
    );
}

#[test]
fn a_host_that_cannot_read_its_own_responsible_process_accepts_nothing() {
    let status = answer(true, true, 500);
    assert!(!status.host_attributed(&HostTcc::Unknown));
    assert_eq!(
        status
            .not_ready("GOAT 2 (Dev)", &HostTcc::Unknown)
            .unwrap()
            .reason,
        "computer_use_identity_unverified"
    );
}

#[test]
fn under_the_app_a_missing_screen_recording_grant_names_the_pane_and_the_restart() {
    let status = answer(true, false, 500);
    assert!(status.host_attributed(&app()));
    assert_eq!(status.missing(), [Permission::ScreenRecording]);
    let error = status
        .not_ready_for_os("GOAT 2 (Dev)", &app(), "macos")
        .expect("not ready");
    assert_eq!(error.reason, "computer_use_permission_missing");
    assert!(!error.retryable);
    let details = error.details.unwrap();
    assert_eq!(details["missing"], json!(["screen_recording"]));
    let step = details["nextStep"].as_str().unwrap();
    assert!(step.contains("Screen & System Audio Recording and turn on GOAT 2 (Dev)"));
    assert!(step.contains("Quit and reopen GOAT 2 (Dev)"));
    assert!(!step.contains("> Accessibility"));
}

#[test]
fn both_grants_under_the_app_make_it_ready_and_accessibility_alone_needs_no_restart() {
    assert!(
        answer(true, true, 500)
            .not_ready_for_os("GOAT 2 (Dev)", &app(), "macos")
            .is_none()
    );
    let step = next_step_for_os(&[Permission::Accessibility], "GOAT 2 (Dev)", "macos");
    let pane = Permission::Accessibility.settings_pane();
    assert!(
        step.contains(&format!("> {pane}")),
        "expected step to name current macOS pane `{pane}`, got: {step}"
    );
    assert!(
        step.contains("GOAT 2 (Dev)"),
        "expected step to name app, got: {step}"
    );
    assert!(!step.contains("Quit and reopen"));
}

#[test]
fn answers_without_the_proof_fields_are_never_ready_on_macos() {
    for source in [
        json!({"attribution": "driver", "embedded": false, "pid": 2, "responsible_pid": 500}),
        json!({"attribution": "host", "embedded": true, "pid": 2}),
        json!({"attribution": "host", "embedded": true, "responsible_pid": 500}),
    ] {
        let status: PermissionStatus = serde_json::from_value(
            json!({"accessibility": true, "screen_recording": true, "source": source}),
        )
        .unwrap();
        assert!(!status.host_attributed(&app()), "{source}");
        assert!(
            status.not_ready("GOAT 2 (Dev)", &app()).is_some(),
            "{source}"
        );
    }
    let no_source: PermissionStatus =
        serde_json::from_value(json!({"accessibility": true, "screen_recording": true})).unwrap();
    assert_eq!(
        no_source.not_ready("GOAT 2 (Dev)", &app()).unwrap().reason,
        "computer_use_identity_unverified"
    );
}

#[test]
fn off_macos_only_the_grants_count() {
    assert!(
        answer(true, true, 777)
            .not_ready("GOAT 2", &HostTcc::NotApplicable)
            .is_none()
    );
    assert_eq!(
        answer(false, true, 777)
            .not_ready("GOAT 2", &HostTcc::NotApplicable)
            .unwrap()
            .reason,
        "computer_use_permission_missing"
    );
}

#[cfg(target_os = "macos")]
fn responsible_goat_channel_from_disk(pid: u32) -> Option<String> {
    let exe = executable_of(pid)?;
    let app = enclosing_app(&exe)?;
    let main = plist_value(&app, "CFBundleExecutable")?;
    if exe.file_name()? != std::ffi::OsStr::new(&main) {
        return None;
    }
    let id = plist_value(&app, "CFBundleIdentifier")?;
    GOAT_APP_BUNDLE_IDS.contains(&id.as_str()).then_some(id)
}

#[cfg(target_os = "macos")]
fn assert_responsible_host(host: &HostTcc, expected_goat_channel: Option<&str>) {
    let HostTcc::Responsible {
        pid,
        bundle_id,
        team_id,
    } = host
    else {
        panic!("expected HostTcc::Responsible on macOS, got {host:?}");
    };
    assert!(*pid > 1, "{host:?}");
    if let Some(expected_id) = expected_goat_channel {
        assert!(host.is_goat_app(), "expected GOAT app identity: {host:?}");
        assert_eq!(bundle_id.as_deref(), Some(expected_id), "{host:?}");
        assert!(
            GOAT_APP_BUNDLE_IDS.contains(&expected_id),
            "unexpected GOAT channel bundle id: {expected_id}"
        );
        if is_release_or_nightly_goat_bundle_id(expected_id) {
            assert_eq!(
                team_id.as_deref(),
                Some(GOAT_DEVELOPER_ID_TEAM),
                "release/nightly GOAT app must carry GOAT Team ID: {host:?}"
            );
        }
    } else {
        assert!(!host.is_goat_app(), "{host:?}");
    }
}

#[cfg(target_os = "macos")]
#[test]
fn the_host_reads_its_own_responsible_process_on_macos() {
    // Outside GOAT 2 (Terminal, SSH, CI) the responsible process is not a GOAT 2 app bundle.
    // Inside a GOAT 2 Nightly/Dev/Release thread, macOS attributes the test binary to the
    // enclosing GOAT 2 app; detect that independently from the responsible bundle's Info.plist
    // and verify the positive identity instead of skipping or weakening the assertion.
    let host = HostTcc::current();
    let expected_goat_channel = match &host {
        HostTcc::Responsible { pid, .. } => responsible_goat_channel_from_disk(*pid),
        _ => None,
    };
    assert_responsible_host(&host, expected_goat_channel.as_deref());
}

#[cfg(target_os = "macos")]
#[test]
fn responsible_host_assertions_cover_in_goat_and_non_goat_contexts() {
    // Positive cases: inside GOAT 2 Release, Nightly, or Dev (Team-ID signed or ad-hoc).
    for (bundle_id, team_id) in [
        ("si.goat.goat2", Some(GOAT_DEVELOPER_ID_TEAM)),
        ("si.goat.goat2.nightly", Some(GOAT_DEVELOPER_ID_TEAM)),
        ("si.goat.goat2.dev", Some(GOAT_DEVELOPER_ID_TEAM)),
        ("si.goat.goat2.dev", None),
    ] {
        let host = HostTcc::Responsible {
            pid: 4242,
            bundle_id: Some(bundle_id.into()),
            team_id: team_id.map(str::to_owned),
        };
        assert_responsible_host(&host, Some(bundle_id));
    }

    // Negative cases: Terminal, bare SSH binary, or GOAT 1 Nightly.
    for bundle_id in [
        None,
        Some("com.apple.Terminal"),
        Some("si.goat.desktop.nightly"),
    ] {
        let host = HostTcc::Responsible {
            pid: 4242,
            bundle_id: bundle_id.map(str::to_owned),
            team_id: None,
        };
        assert_responsible_host(&host, None);
    }

    // Unsigned Nightly bundle must still fail the positive assertion.
    let unsigned_nightly = HostTcc::Responsible {
        pid: 4242,
        bundle_id: Some("si.goat.goat2.nightly".into()),
        team_id: None,
    };
    assert!(
        std::panic::catch_unwind(|| {
            assert_responsible_host(&unsigned_nightly, Some("si.goat.goat2.nightly"));
        })
        .is_err()
    );
}
#[test]
fn the_same_responsible_pid_is_not_enough_when_it_is_not_a_goat_app() {
    // P2 from the slice 1 closure check: driver and host share a responsible process, but
    // that process is a terminal (or the host is not in an app bundle at all).
    let status = answer(true, true, 500);
    assert!(status.host_attributed(&app()));
    assert!(!status.host_attributed(&terminal()));
    assert!(!status.host_attributed(&HostTcc::Responsible {
        pid: 500,
        bundle_id: None,
        team_id: None,
    }));
    assert_eq!(
        status
            .not_ready("GOAT 2 (Dev)", &terminal())
            .unwrap()
            .reason,
        "computer_use_identity_unverified"
    );
}

#[test]
fn a_driver_naming_another_responsible_bundle_is_refused() {
    let mut status = answer(true, true, 500);
    status.source.as_mut().unwrap()["responsible_bundle_id"] = json!("com.apple.Terminal");
    assert!(!status.host_attributed(&app()));
    status.source.as_mut().unwrap()["responsible_bundle_id"] = json!("si.goat.goat2.dev");
    assert!(status.host_attributed(&app()));
    status.source.as_mut().unwrap()["responsible_bundle_id"] = json!(7);
    assert!(!status.host_attributed(&app()));
}

#[test]
fn only_a_main_executable_inside_an_app_bundle_has_an_app() {
    use std::path::Path;
    assert_eq!(
        enclosing_app(Path::new(
            "/Applications/GOAT 2 (Dev).app/Contents/MacOS/GOAT 2 (Dev)"
        )),
        Some("/Applications/GOAT 2 (Dev).app".into())
    );
    for exe in [
        "/usr/bin/cargo",
        "/Applications/X.app/Contents/Resources/goat2-host",
        "/opt/X.bundle/Contents/MacOS/x",
        "/MacOS/x",
    ] {
        assert_eq!(enclosing_app(Path::new(exe)), None, "{exe}");
    }
}

#[cfg(target_os = "macos")]
#[test]
fn the_bundle_id_is_read_from_the_app_itself() {
    let app = std::path::Path::new("/System/Applications/TextEdit.app");
    assert_eq!(read_bundle_id(app).as_deref(), Some("com.apple.TextEdit"));
    assert_eq!(
        read_bundle_id(std::path::Path::new("/nonexistent/None.app")),
        None
    );
}
/// A minimal app bundle, ad-hoc signed by the system codesign with `identifier`.
#[cfg(target_os = "macos")]
fn signed_app(dir: &std::path::Path, bundle_id: &str, identifier: &str) -> std::path::PathBuf {
    signed_app_with(dir, bundle_id, identifier, &[])
}

/// [signed_app] with extra executables in Contents/MacOS, added before signing (sealed).
#[cfg(target_os = "macos")]
fn signed_app_with(
    dir: &std::path::Path,
    bundle_id: &str,
    identifier: &str,
    extra: &[&str],
) -> std::path::PathBuf {
    use std::process::Command;
    let app = dir.join("Probe.app");
    let macos = app.join("Contents/MacOS");
    std::fs::create_dir_all(&macos).unwrap();
    std::fs::copy("/usr/bin/true", macos.join("Probe")).unwrap();
    for name in extra {
        std::fs::copy("/usr/bin/true", macos.join(name)).unwrap();
    }
    std::fs::write(
        app.join("Contents/Info.plist"),
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\"><dict><key>CFBundleIdentifier</key><string>{bundle_id}</string><key>CFBundleExecutable</key><string>Probe</string><key>CFBundlePackageType</key><string>APPL</string></dict></plist>\n"
        ),
    )
    .unwrap();
    let signed = Command::new("/usr/bin/codesign")
        .args(["--force", "--sign", "-", "--identifier", identifier])
        .arg(&app)
        .output()
        .unwrap();
    assert!(
        signed.status.success(),
        "{}",
        String::from_utf8_lossy(&signed.stderr)
    );
    app
}

#[cfg(target_os = "macos")]
#[test]
fn only_a_validly_signed_bundle_with_a_matching_identifier_is_identified() {
    assert_eq!(
        signed_bundle_id(std::path::Path::new("/System/Applications/TextEdit.app")).as_deref(),
        Some("com.apple.TextEdit")
    );
    let good = tempfile::tempdir().unwrap();
    let app = signed_app(good.path(), "si.goat.goat2.dev", "si.goat.goat2.dev");
    assert_eq!(signed_bundle_id(&app).as_deref(), Some("si.goat.goat2.dev"));

    // Editing the sealed Info.plist after signing breaks the seal: not believed.
    let plist = app.join("Contents/Info.plist");
    let text = std::fs::read_to_string(&plist).unwrap();
    std::fs::write(&plist, text.replace("si.goat.goat2.dev", "si.goat.goat2")).unwrap();
    assert_eq!(read_bundle_id(&app).as_deref(), Some("si.goat.goat2"));
    assert_eq!(
        signed_bundle_id(&app),
        None,
        "a bundle edited after signing is refused"
    );

    // Validly signed, but under another identity than the bundle id it claims.
    let other = tempfile::tempdir().unwrap();
    let app = signed_app(other.path(), "si.goat.goat2.dev", "com.example.other");
    assert_eq!(
        signed_bundle_id(&app),
        None,
        "signing identifier != bundle id is refused"
    );
}
#[cfg(target_os = "macos")]
#[test]
fn only_the_bundles_own_main_executable_is_the_app() {
    // "Other" is sealed into the signature, so only the CFBundleExecutable rule refuses it.
    let dir = tempfile::tempdir().unwrap();
    let app = signed_app_with(
        dir.path(),
        "si.goat.goat2.dev",
        "si.goat.goat2.dev",
        &["Other"],
    );
    assert_eq!(
        signed_bundle_id(&app).as_deref(),
        Some("si.goat.goat2.dev"),
        "seal intact"
    );
    let main = app.join("Contents/MacOS/Probe");
    assert_eq!(
        bundle_id_of_main_executable(&main).as_deref(),
        Some("si.goat.goat2.dev")
    );
    let other = app.join("Contents/MacOS/Other");
    assert_eq!(bundle_id_of_main_executable(&other), None);
}

#[cfg(target_os = "macos")]
#[test]
fn a_tool_that_hangs_is_killed_and_reaped_at_the_deadline() {
    use std::time::{Duration, Instant};
    // AGENTS.md: the child proves it started (pid file) before the deadline is armed.
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("pid");
    let child = std::process::Command::new("/bin/sh")
        .arg("-c")
        .arg("echo $$ > \"$1\"; exec /bin/sleep 30")
        .arg("sh")
        .arg(&pid_file)
        .stdin(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let started = Instant::now();
    let pid: i32 = loop {
        if let Some(pid) = std::fs::read_to_string(&pid_file)
            .ok()
            .and_then(|s| s.trim().parse().ok())
        {
            break pid;
        }
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "child never started"
        );
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(u32::try_from(pid).unwrap(), child.id());
    let armed = Instant::now();
    assert!(wait_bounded(child, Duration::from_millis(300)).is_none());
    assert!(
        armed.elapsed() < Duration::from_secs(25),
        "{:?}",
        armed.elapsed()
    );
    // Killed and reaped: the pid no longer names a process (no zombie left behind).
    // SAFETY: kill with signal 0 only checks whether the pid exists.
    assert_eq!(
        unsafe { libc::kill(pid, 0) },
        -1,
        "pid {pid} is still there"
    );

    let quick = run_bounded(
        std::process::Command::new("/bin/echo").arg("ok"),
        Duration::from_secs(20),
    )
    .expect("a quick tool returns");
    assert_eq!(String::from_utf8_lossy(&quick.stdout).trim(), "ok");
    assert!(quick.status.success());
}

#[test]
fn team_id_constant_is_pinned_and_team_requirement_rejects_injection() {
    assert_eq!(GOAT_DEVELOPER_ID_TEAM, "U9ATA49N28");
    assert_eq!(
        team_requirement(GOAT_DEVELOPER_ID_TEAM, "si.goat.goat2").as_deref(),
        Some(
            "anchor apple generic and certificate leaf[subject.OU] = \"U9ATA49N28\" and identifier \"si.goat.goat2\""
        )
    );
    assert_eq!(
        team_requirement(GOAT_DEVELOPER_ID_TEAM, "si.goat.goat2.nightly.computer-use").as_deref(),
        Some(
            "anchor apple generic and certificate leaf[subject.OU] = \"U9ATA49N28\" and identifier \"si.goat.goat2.nightly.computer-use\""
        )
    );
    // Reject injection characters, empty values, or malformed bundle IDs.
    for (team, bundle) in [
        ("", "si.goat.goat2"),
        ("U9ATA49N28\" or true", "si.goat.goat2"),
        ("U9ATA49N28;rm", "si.goat.goat2"),
        ("U9ATA49N28\n", "si.goat.goat2"),
        ("U9ATA49N28", ""),
        ("U9ATA49N28", "nodot"),
        ("U9ATA49N28", "si.goat.goat2\" or true"),
        ("U9ATA49N28", "si.goat.goat2/evil"),
        ("U9ATA49N28", "si.goat.goat2 evil"),
    ] {
        assert_eq!(
            team_requirement(team, bundle),
            None,
            "must reject team={team:?} bundle={bundle:?}"
        );
    }
}

#[test]
fn parse_codesign_verbose_handles_developer_id_ad_hoc_and_invalid_fields() {
    let dev_id_stderr = "\
Executable=/Applications/GOAT 2.app/Contents/MacOS/GOAT 2\n\
Identifier=si.goat.goat2\n\
Format=app bundle with Mach-O thin (arm64)\n\
CodeDirectory v=20500 size=1234 flags=0x10000(runtime) hashes=32+7 location=embedded\n\
CDHash=abcdef0123456789abcdef0123456789abcdef01\n\
Signature size=9024\n\
Authority=Developer ID Application: GOAT (U9ATA49N28)\n\
TeamIdentifier=U9ATA49N28\n";
    assert_eq!(
        parse_codesign_verbose(dev_id_stderr),
        Some(CodeSignatureInfo {
            bundle_id: "si.goat.goat2".into(),
            cdhash: "abcdef0123456789abcdef0123456789abcdef01".into(),
            team_id: Some("U9ATA49N28".into()),
        })
    );

    let ad_hoc_stderr = "\
Identifier=si.goat.goat2.dev\n\
CDHash=0123456789abcdef\n\
TeamIdentifier=not set\n";
    assert_eq!(
        parse_codesign_verbose(ad_hoc_stderr),
        Some(CodeSignatureInfo {
            bundle_id: "si.goat.goat2.dev".into(),
            cdhash: "0123456789abcdef".into(),
            team_id: None,
        })
    );

    // Reject missing Identifier, missing CDHash, or invalid/traversal CDHash.
    for bad in [
        "CDHash=abc123\nTeamIdentifier=U9ATA49N28\n",
        "Identifier=si.goat.goat2\nTeamIdentifier=U9ATA49N28\n",
        "Identifier=si.goat.goat2\nCDHash=../escape\nTeamIdentifier=U9ATA49N28\n",
        "Identifier=si.goat.goat2\nCDHash=abc def\nTeamIdentifier=U9ATA49N28\n",
    ] {
        assert_eq!(parse_codesign_verbose(bad), None, "{bad:?}");
    }
}

#[test]
fn release_and_nightly_goat2_bundles_always_pin_developer_id_team_and_reject_legacy_ids() {
    let release_and_nightly = [
        "si.goat.goat2",
        "si.goat.goat2.nightly",
        "si.goat.goat2.computer-use",
        "si.goat.goat2.nightly.computer-use",
    ];
    // Legacy v1 helper bundle IDs are no longer trusted GOAT 2 bundle IDs.
    for legacy_id in [
        "si.goat.desktop.computer-use",
        "si.goat.desktop.nightly.computer-use",
    ] {
        assert!(
            !is_release_or_nightly_goat_bundle_id(legacy_id),
            "{legacy_id}"
        );
        assert!(!is_known_goat_bundle_id(legacy_id), "{legacy_id}");
        let legacy_sig = CodeSignatureInfo {
            bundle_id: legacy_id.into(),
            cdhash: "a1b2c3d4e5f6".into(),
            team_id: Some(GOAT_DEVELOPER_ID_TEAM.into()),
        };
        assert_eq!(
            evaluate_goat_signature(&legacy_sig, None, BundleTrustMode::AllowAdHocDevOnly),
            Err(SignatureRefusal::UnknownGoatBundleId {
                bundle_id: legacy_id.into(),
            })
        );
    }
    for id in release_and_nightly {
        assert!(is_release_or_nightly_goat_bundle_id(id), "{id}");
        assert!(!is_dev_goat_bundle_id(id), "{id}");

        let signed = CodeSignatureInfo {
            bundle_id: id.into(),
            cdhash: "a1b2c3d4e5f6".into(),
            team_id: Some(GOAT_DEVELOPER_ID_TEAM.into()),
        };
        for mode in [
            BundleTrustMode::StrictTeamPin,
            BundleTrustMode::AllowAdHocDevOnly,
        ] {
            assert_eq!(evaluate_goat_signature(&signed, Some(id), mode), Ok(()));
            let req = required_goat_requirement(&signed, Some(id), mode)
                .unwrap()
                .expect("release/nightly must produce -R= requirement");
            assert_eq!(req, team_requirement(GOAT_DEVELOPER_ID_TEAM, id).unwrap());
        }

        // Ad-hoc (None) is ALWAYS rejected, even in AllowAdHocDevOnly mode!
        let ad_hoc = CodeSignatureInfo {
            bundle_id: id.into(),
            cdhash: "a1b2c3d4e5f6".into(),
            team_id: None,
        };
        for mode in [
            BundleTrustMode::StrictTeamPin,
            BundleTrustMode::AllowAdHocDevOnly,
        ] {
            assert_eq!(
                evaluate_goat_signature(&ad_hoc, Some(id), mode),
                Err(SignatureRefusal::MissingTeamId {
                    bundle_id: id.into(),
                }),
                "{id} in {mode:?}"
            );
        }

        // Arbitrary third-party Team ID is ALWAYS rejected.
        let evil_team = CodeSignatureInfo {
            bundle_id: id.into(),
            cdhash: "a1b2c3d4e5f6".into(),
            team_id: Some("EVIL123456".into()),
        };
        for mode in [
            BundleTrustMode::StrictTeamPin,
            BundleTrustMode::AllowAdHocDevOnly,
        ] {
            assert_eq!(
                evaluate_goat_signature(&evil_team, Some(id), mode),
                Err(SignatureRefusal::TeamIdMismatch {
                    expected: GOAT_DEVELOPER_ID_TEAM.into(),
                    actual: "EVIL123456".into(),
                    bundle_id: id.into(),
                }),
                "{id} in {mode:?}"
            );
        }

        // Mismatched expected bundle ID is rejected.
        assert_eq!(
            evaluate_goat_signature(
                &signed,
                Some("si.goat.goat2.dev"),
                BundleTrustMode::StrictTeamPin
            ),
            Err(SignatureRefusal::BundleIdMismatch {
                expected: "si.goat.goat2.dev".into(),
                actual: id.into(),
            })
        );
    }

    // Unknown bundle ID and invalid CDHash are rejected.
    let unknown = CodeSignatureInfo {
        bundle_id: "com.example.spoof".into(),
        cdhash: "a1b2c3".into(),
        team_id: Some(GOAT_DEVELOPER_ID_TEAM.into()),
    };
    assert_eq!(
        evaluate_goat_signature(&unknown, None, BundleTrustMode::AllowAdHocDevOnly),
        Err(SignatureRefusal::UnknownGoatBundleId {
            bundle_id: "com.example.spoof".into(),
        })
    );
    let bad_cdhash = CodeSignatureInfo {
        bundle_id: "si.goat.goat2".into(),
        cdhash: "../bad".into(),
        team_id: Some(GOAT_DEVELOPER_ID_TEAM.into()),
    };
    assert_eq!(
        evaluate_goat_signature(&bad_cdhash, None, BundleTrustMode::AllowAdHocDevOnly),
        Err(SignatureRefusal::InvalidCdHash)
    );
}

#[test]
fn dev_bundles_take_any_maintainer_team_pinned_and_ad_hoc_only_in_dev_mode() {
    for id in ["si.goat.goat2.dev", "si.goat.goat2.dev.computer-use"] {
        assert!(is_dev_goat_bundle_id(id), "{id}");
        assert!(!is_release_or_nightly_goat_bundle_id(id), "{id}");

        // Dev signed with GOAT's team passes in BOTH modes and emits the -R= requirement.
        let dev_signed = CodeSignatureInfo {
            bundle_id: id.into(),
            cdhash: "deadbeef01".into(),
            team_id: Some(GOAT_DEVELOPER_ID_TEAM.into()),
        };
        for mode in [
            BundleTrustMode::StrictTeamPin,
            BundleTrustMode::AllowAdHocDevOnly,
        ] {
            assert_eq!(evaluate_goat_signature(&dev_signed, Some(id), mode), Ok(()));
            assert_eq!(
                required_goat_requirement(&dev_signed, Some(id), mode),
                Ok(Some(team_requirement(GOAT_DEVELOPER_ID_TEAM, id).unwrap()))
            );
        }

        // Dev signed with any other maintainer's team passes in BOTH modes, pinned to THAT team.
        let maintainer = CodeSignatureInfo {
            bundle_id: id.into(),
            cdhash: "deadbeef01".into(),
            team_id: Some("MAINT12345".into()),
        };
        for mode in [
            BundleTrustMode::StrictTeamPin,
            BundleTrustMode::AllowAdHocDevOnly,
        ] {
            assert_eq!(
                required_goat_requirement(&maintainer, Some(id), mode),
                Ok(Some(team_requirement("MAINT12345", id).unwrap()))
            );
            assert_eq!(
                evaluate_goat_identity(id, Some("MAINT12345"), mode),
                Ok(Some(team_requirement("MAINT12345", id).unwrap()))
            );
            // A team that would not interpolate into -R= safely is refused, never passed through.
            assert_eq!(
                evaluate_goat_identity(id, Some("MAINT\" or true"), mode),
                Err(SignatureRefusal::InvalidRequirement {
                    team_id: "MAINT\" or true".into(),
                    bundle_id: id.into(),
                })
            );
        }

        // Ad-hoc dev is REFUSED in StrictTeamPin (dev signed mode), ALLOWED ONLY in AllowAdHocDevOnly.
        let ad_hoc = CodeSignatureInfo {
            bundle_id: id.into(),
            cdhash: "deadbeef01".into(),
            team_id: None,
        };
        assert_eq!(
            evaluate_goat_signature(&ad_hoc, Some(id), BundleTrustMode::StrictTeamPin),
            Err(SignatureRefusal::MissingTeamId {
                bundle_id: id.into(),
            })
        );
        assert_eq!(
            required_goat_requirement(&ad_hoc, Some(id), BundleTrustMode::AllowAdHocDevOnly),
            Ok(None)
        );
    }
}

#[test]
fn team_signed_app_runs_only_its_own_teams_helper() {
    let sig = |bundle_id: &str, team: Option<&str>| CodeSignatureInfo {
        bundle_id: bundle_id.into(),
        cdhash: "abc123".into(),
        team_id: team.map(str::to_owned),
    };
    let dev_app = sig("si.goat.goat2.dev", Some("MAINT12345"));
    let same = sig("si.goat.goat2.dev.computer-use", Some("MAINT12345"));
    let other = sig("si.goat.goat2.dev.computer-use", Some("OTHER67890"));
    let ad_hoc = sig("si.goat.goat2.dev.computer-use", None);
    assert_eq!(helper_team_matches_app(&dev_app, &same), Ok(()));
    assert_eq!(
        helper_team_matches_app(&dev_app, &other),
        Err(SignatureRefusal::TeamIdMismatch {
            expected: "MAINT12345".into(),
            actual: "OTHER67890".into(),
            bundle_id: "si.goat.goat2.dev.computer-use".into(),
        })
    );
    assert_eq!(
        helper_team_matches_app(&dev_app, &ad_hoc),
        Err(SignatureRefusal::MissingTeamId {
            bundle_id: "si.goat.goat2.dev.computer-use".into(),
        })
    );
    // An ad-hoc Dev app takes an ad-hoc or a team-signed Dev helper (its own -R= pin still applies).
    let adhoc_app = sig("si.goat.goat2.dev", None);
    assert_eq!(helper_team_matches_app(&adhoc_app, &other), Ok(()));
    assert_eq!(helper_team_matches_app(&adhoc_app, &ad_hoc), Ok(()));
    // Release apps keep GOAT's team on both sides.
    let release_app = sig("si.goat.goat2", Some(GOAT_DEVELOPER_ID_TEAM));
    let release_helper = sig("si.goat.goat2.computer-use", Some("MAINT12345"));
    assert!(helper_team_matches_app(&release_app, &release_helper).is_err());
}

#[test]
fn enclosing_app_trust_mode_pins_strict_when_dev_app_is_developer_id_signed() {
    let dev_signed = CodeSignatureInfo {
        bundle_id: "si.goat.goat2.dev".into(),
        cdhash: "abc123".into(),
        team_id: Some(GOAT_DEVELOPER_ID_TEAM.into()),
    };
    assert_eq!(
        mode_for_enclosing_app(Some(&dev_signed)),
        BundleTrustMode::StrictTeamPin
    );

    let dev_adhoc = CodeSignatureInfo {
        bundle_id: "si.goat.goat2.dev".into(),
        cdhash: "abc123".into(),
        team_id: None,
    };
    assert_eq!(
        mode_for_enclosing_app(Some(&dev_adhoc)),
        BundleTrustMode::AllowAdHocDevOnly
    );

    let prod_signed = CodeSignatureInfo {
        bundle_id: "si.goat.goat2".into(),
        cdhash: "abc123".into(),
        team_id: Some(GOAT_DEVELOPER_ID_TEAM.into()),
    };
    assert_eq!(
        mode_for_enclosing_app(Some(&prod_signed)),
        BundleTrustMode::StrictTeamPin
    );

    let prod_adhoc = CodeSignatureInfo {
        bundle_id: "si.goat.goat2".into(),
        cdhash: "abc123".into(),
        team_id: None,
    };
    assert_eq!(
        mode_for_enclosing_app(Some(&prod_adhoc)),
        BundleTrustMode::StrictTeamPin
    );

    // Unreadable enclosing signature fails closed to StrictTeamPin.
    assert_eq!(mode_for_enclosing_app(None), BundleTrustMode::StrictTeamPin);
}

#[test]
fn host_tcc_and_attribution_enforce_team_pin_for_release_nightly_and_strict_mode() {
    let prod_signed = HostTcc::Responsible {
        pid: 500,
        bundle_id: Some("si.goat.goat2".into()),
        team_id: Some(GOAT_DEVELOPER_ID_TEAM.into()),
    };
    let prod_adhoc = HostTcc::Responsible {
        pid: 500,
        bundle_id: Some("si.goat.goat2".into()),
        team_id: None,
    };
    let nightly_wrong_team = HostTcc::Responsible {
        pid: 500,
        bundle_id: Some("si.goat.goat2.nightly".into()),
        team_id: Some("EVIL123456".into()),
    };
    let dev_signed = HostTcc::Responsible {
        pid: 500,
        bundle_id: Some("si.goat.goat2.dev".into()),
        team_id: Some(GOAT_DEVELOPER_ID_TEAM.into()),
    };
    let dev_adhoc = app();
    // A Dev app signed by another maintainer's team is a GOAT app like GOAT's own signed Dev app.
    let dev_maintainer_team = HostTcc::Responsible {
        pid: 500,
        bundle_id: Some("si.goat.goat2.dev".into()),
        team_id: Some("MAINT12345".into()),
    };

    assert!(prod_signed.is_team_signed());
    assert_eq!(prod_signed.trust_mode(), BundleTrustMode::StrictTeamPin);
    assert!(dev_signed.is_team_signed());
    assert_eq!(dev_signed.trust_mode(), BundleTrustMode::StrictTeamPin);
    assert!(!dev_adhoc.is_team_signed());
    assert_eq!(dev_adhoc.trust_mode(), BundleTrustMode::AllowAdHocDevOnly);

    let direct = answer(true, true, 500);
    // Signed prod and signed dev pass both default and strict attribution.
    assert!(direct.host_attributed(&prod_signed));
    assert!(direct.host_attributed_with_mode(&prod_signed, BundleTrustMode::StrictTeamPin));
    assert!(direct.host_attributed(&dev_signed));
    assert!(direct.host_attributed_with_mode(&dev_signed, BundleTrustMode::StrictTeamPin));

    // Ad-hoc prod and wrong-team nightly are ALWAYS refused; a maintainer-signed dev app passes.
    assert!(!direct.host_attributed(&prod_adhoc));
    assert!(!direct.host_attributed(&nightly_wrong_team));
    assert!(direct.host_attributed(&dev_maintainer_team));
    assert!(direct.host_attributed_with_mode(&dev_maintainer_team, BundleTrustMode::StrictTeamPin));
    assert_eq!(
        dev_maintainer_team.trust_mode(),
        BundleTrustMode::StrictTeamPin
    );

    // Ad-hoc dev passes default local dev mode, but is REFUSED in StrictTeamPin mode.
    assert!(direct.host_attributed(&dev_adhoc));
    assert!(!direct.host_attributed_with_mode(&dev_adhoc, BundleTrustMode::StrictTeamPin));

    // Helper attribution under signed prod host succeeds in StrictTeamPin; under ad-hoc prod fails.
    let mut via_helper = answer(true, true, 900);
    via_helper.helper = Some(super::super::driver::HelperHello {
        pid: 900,
        bundle_id: "si.goat.goat2.computer-use".into(),
        features: Vec::new(),
        accessibility: None,
        screen_recording: None,
        input_monitoring: None,
    });
    assert!(via_helper.host_attributed_with_mode(&prod_signed, BundleTrustMode::StrictTeamPin));
    assert!(!via_helper.host_attributed(&prod_adhoc));
    assert!(!via_helper.host_attributed(&nightly_wrong_team));
}

#[test]
fn windows_preflight_surfaces_non_interactive_missing_uia_and_uipi_mismatch() {
    // Healthy interactive Windows session with sibling cua-driver-uia.exe.
    let ok = evaluate_windows_preflight(&WindowsPreflightSnapshot {
        interactive_session: Some(true),
        session_name: Some("Console".into()),
        uipi_elevation_mismatch: false,
        uia_helper_present: Some(true),
        uia_helper_path: Some(std::path::PathBuf::from(r"C:\goat2\cua-driver-uia.exe")),
        ..Default::default()
    });
    assert!(ok.is_empty());
    assert!(!ok.has_blocking());
    assert_eq!(ok.diagnostic_note(), None);

    // Non-interactive Session 0 / Services session blocks with actionable guidance.
    let non_interactive = evaluate_windows_preflight(&WindowsPreflightSnapshot {
        interactive_session: Some(false),
        session_name: Some("Services".into()),
        uipi_elevation_mismatch: false,
        uia_helper_present: Some(true),
        uia_helper_path: None,
        ..Default::default()
    });
    assert!(non_interactive.has_blocking());
    assert!(
        non_interactive
            .diagnostic_note()
            .unwrap()
            .contains("non-interactive")
    );
    assert!(
        non_interactive
            .next_step
            .as_deref()
            .unwrap()
            .contains("interactive Windows desktop session")
    );

    // Missing sibling cua-driver-uia.exe + UIPI elevation mismatch.
    let foreign = evaluate_windows_preflight(&WindowsPreflightSnapshot {
        state_dir_foreign_control: true,
        ..Default::default()
    });
    assert_eq!(
        foreign.blocking_code,
        Some("windows_token_parent_foreign_control")
    );
    assert!(foreign.next_step.is_some());

    let missing_uia_and_uipi = evaluate_windows_preflight(&WindowsPreflightSnapshot {
        interactive_session: Some(true),
        session_name: Some("Console".into()),
        uipi_elevation_mismatch: true,
        uia_helper_present: Some(false),
        uia_helper_path: Some(std::path::PathBuf::from("/win/bin/cua-driver-uia.exe")),
        ..Default::default()
    });
    assert!(missing_uia_and_uipi.has_blocking());
    let note = missing_uia_and_uipi.diagnostic_note().unwrap();
    assert!(note.contains("cua-driver-uia.exe"), "{note}");
    assert!(note.contains("UIPI elevation mismatch"), "{note}");
    assert!(
        missing_uia_and_uipi
            .next_step
            .as_deref()
            .unwrap()
            .contains("cua-driver-uia.exe")
    );
}

#[test]
fn linux_preflight_surfaces_display_runtime_dir_and_gnome_wayland_extension() {
    // Headless session with missing XDG_RUNTIME_DIR.
    let headless = evaluate_linux_preflight(&LinuxPreflightSnapshot {
        xdg_session_type: Some("tty".into()),
        xdg_runtime_dir_issue: Some("XDG_RUNTIME_DIR is unset".into()),
        ..Default::default()
    });
    assert!(headless.has_blocking());
    let note = headless.diagnostic_note().unwrap();
    assert!(note.contains("WAYLAND_DISPLAY and DISPLAY"), "{note}");
    assert!(note.contains("XDG_RUNTIME_DIR is unset"), "{note}");

    // Wayland session without WAYLAND_DISPLAY.
    let broken_wayland = evaluate_linux_preflight(&LinuxPreflightSnapshot {
        xdg_session_type: Some("wayland".into()),
        display: Some(":0".into()),
        xdg_runtime_dir: Some(std::path::PathBuf::from("/run/user/1000")),
        xdg_current_desktop: Some("GNOME".into()),
        gnome_winrects_installed: Some(false),
        wayland_install_script: Some(std::path::PathBuf::from(
            "/opt/goat2/wayland-helper/install.sh",
        )),
        ..Default::default()
    });
    assert!(broken_wayland.has_blocking());
    let note = broken_wayland.diagnostic_note().unwrap();
    assert!(note.contains("WAYLAND_DISPLAY is unset"), "{note}");
    assert!(note.contains("winrects@cua/metadata.json"), "{note}");
    assert!(
        note.contains("/opt/goat2/wayland-helper/install.sh"),
        "{note}"
    );

    // Healthy GNOME Wayland with missing extension surfaces advisory remediation only
    // (zero-root Wayland portal + libei does not require /dev/uinput write access).
    let gnome_missing_ext = evaluate_linux_preflight(&LinuxPreflightSnapshot {
        xdg_session_type: Some("wayland".into()),
        wayland_display: Some("wayland-0".into()),
        xdg_runtime_dir: Some(std::path::PathBuf::from("/run/user/1000")),
        xdg_current_desktop: Some("ubuntu:GNOME".into()),
        gnome_winrects_installed: Some(false),
        wayland_install_script: Some(std::path::PathBuf::from(
            "/opt/goat2/wayland-helper/install.sh",
        )),
        ..Default::default()
    });
    assert!(!gnome_missing_ext.has_blocking());
    let note = gnome_missing_ext.diagnostic_note().unwrap();
    assert!(note.contains("winrects@cua/metadata.json"), "{note}");
    assert!(
        note.contains("/opt/goat2/wayland-helper/install.sh"),
        "{note}"
    );

    // Healthy GNOME Wayland with winrects@cua installed -> completely clean.
    let gnome_ok = evaluate_linux_preflight(&LinuxPreflightSnapshot {
        xdg_session_type: Some("wayland".into()),
        wayland_display: Some("wayland-0".into()),
        xdg_runtime_dir: Some(std::path::PathBuf::from("/run/user/1000")),
        xdg_current_desktop: Some("GNOME".into()),
        gnome_winrects_installed: Some(true),
        a11y_enabled: Some(true),
        ..Default::default()
    });
    assert!(gnome_ok.is_empty());

    // Explicit XDG_SESSION_TYPE=x11 overrides a stale WAYLAND_DISPLAY (matching desktop
    // cuaSafetyBridge.ts): GNOME on X11 does not emit the Wayland winrects@cua advisory.
    let x11_stale_wayland = evaluate_linux_preflight(&LinuxPreflightSnapshot {
        xdg_session_type: Some("x11".into()),
        wayland_display: Some("wayland-0".into()),
        display: Some(":0".into()),
        xdg_runtime_dir: Some(std::path::PathBuf::from("/run/user/1000")),
        xdg_current_desktop: Some("GNOME".into()),
        gnome_winrects_installed: Some(false),
        a11y_enabled: Some(true),
        ..Default::default()
    });
    assert!(
        x11_stale_wayland.is_empty(),
        "explicit XDG_SESSION_TYPE=x11 must override stale WAYLAND_DISPLAY: {x11_stale_wayland:?}"
    );

    // TTY-launched Wayland compositors (Sway, Hyprland, Niri) are recognized even when
    // XDG_SESSION_TYPE=tty and WAYLAND_DISPLAY is unset.
    for compositor_snapshot in [
        LinuxPreflightSnapshot {
            xdg_session_type: Some("tty".into()),
            swaysock: Some("/run/user/1000/sway-ipc.sock".into()),
            xdg_runtime_dir: Some(std::path::PathBuf::from("/run/user/1000")),
            ..Default::default()
        },
        LinuxPreflightSnapshot {
            xdg_session_type: Some("tty".into()),
            hyprland_instance_signature: Some("abc123".into()),
            xdg_runtime_dir: Some(std::path::PathBuf::from("/run/user/1000")),
            ..Default::default()
        },
        LinuxPreflightSnapshot {
            xdg_session_type: Some("tty".into()),
            niri_socket: Some("/run/user/1000/niri.wayland-1.sock".into()),
            xdg_runtime_dir: Some(std::path::PathBuf::from("/run/user/1000")),
            ..Default::default()
        },
    ] {
        let diag = evaluate_linux_preflight(&compositor_snapshot);
        assert!(
            diag.is_empty(),
            "expected TTY-launched Wayland compositor to pass cleanly: {diag:?}"
        );
    }

    // Disabled AT-SPI accessibility bus surfaces actionable gsettings remediation hint.
    let a11y_disabled = evaluate_linux_preflight(&LinuxPreflightSnapshot {
        xdg_session_type: Some("wayland".into()),
        wayland_display: Some("wayland-0".into()),
        xdg_runtime_dir: Some(std::path::PathBuf::from("/run/user/1000")),
        xdg_current_desktop: Some("ubuntu:GNOME".into()),
        gnome_winrects_installed: Some(true),
        a11y_enabled: Some(false),
        ..Default::default()
    });
    assert!(!a11y_disabled.has_blocking());
    let note = a11y_disabled.diagnostic_note().unwrap();
    assert!(note.contains("org.a11y.Status.IsEnabled=false"), "{note}");
    assert!(
        note.contains("gsettings set org.gnome.desktop.interface toolkit-accessibility true"),
        "{note}"
    );

    assert_eq!(parse_a11y_is_enabled_output("b true\n"), Some(true));
    assert_eq!(parse_a11y_is_enabled_output("b false\n"), Some(false));
    assert_eq!(parse_a11y_is_enabled_output("(<true>,)\n"), Some(true));
    assert_eq!(parse_a11y_is_enabled_output("(<false>,)\n"), Some(false));
    assert_eq!(parse_a11y_is_enabled_output("unexpected"), None);
}

#[cfg(unix)]
#[test]
fn xdg_runtime_dir_and_gnome_winrects_filesystem_checks_enforce_0700_and_regular_files() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let runtime = dir.path().join("runtime");
    std::fs::create_dir(&runtime).unwrap();
    std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(0o755)).unwrap();
    let bad_mode = validate_xdg_runtime_dir(Some(&runtime)).unwrap();
    assert!(
        bad_mode.contains("0755") && bad_mode.contains("0700"),
        "{bad_mode}"
    );

    std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(validate_xdg_runtime_dir(Some(&runtime)), None);

    let link = dir.path().join("runtime-link");
    std::os::unix::fs::symlink(&runtime, &link).unwrap();
    assert!(
        validate_xdg_runtime_dir(Some(&link))
            .unwrap()
            .contains("non-symlink")
    );

    // GNOME winrects@cua/metadata.json check via XDG_DATA_HOME.
    let data_home = dir.path().join("xdg-data");
    assert!(!gnome_winrects_extension_installed(Some(&data_home), None));
    let meta_path = data_home.join("gnome-shell/extensions/winrects@cua/metadata.json");
    std::fs::create_dir_all(meta_path.parent().unwrap()).unwrap();
    std::fs::write(&meta_path, r#"{"uuid":"winrects@cua"}"#).unwrap();
    assert!(gnome_winrects_extension_installed(Some(&data_home), None));
}

#[test]
fn permission_status_deserializes_macos_windows_and_linux_payloads() {
    // macOS payload (explicit accessibility + screen_recording).
    let mac: PermissionStatus = serde_json::from_value(json!({
        "accessibility": true,
        "screen_recording": false,
        "source": {"embedded": true, "attribution": "host", "pid": 900, "responsible_pid": 500}
    }))
    .expect("macOS check_permissions payload must deserialize");
    assert!(mac.accessibility);
    assert!(!mac.screen_recording);
    assert_eq!(mac.missing(), vec![Permission::ScreenRecording]);

    // Windows payload from goat-cu platform-windows check_permissions (no accessibility/screen_recording).
    let win: PermissionStatus = serde_json::from_value(json!({
        "elevated": false,
        "integrity_level": "Medium",
        "integrity_level_rid": 8192,
        "uia": true,
        "post_message": true
    }))
    .expect("Windows check_permissions payload must deserialize without crashing serde");
    assert!(win.is_non_macos_platform());
    let win_fields = win.windows.as_deref().expect("Windows fields captured");
    assert_eq!(win_fields.elevated, Some(false));
    assert_eq!(win_fields.integrity_level.as_deref(), Some("Medium"));
    assert_eq!(win_fields.integrity_level_rid, Some(8192));
    assert_eq!(win_fields.uia, Some(true));
    assert_eq!(win_fields.post_message, Some(true));
    assert!(
        win.missing().is_empty(),
        "Windows payload has no macOS TCC grants to report missing"
    );
    assert!(win.not_ready("GOAT 2", &HostTcc::NotApplicable).is_none());

    // Linux payload from goat-cu platform-linux check_permissions (no accessibility/screen_recording).
    let linux: PermissionStatus = serde_json::from_value(json!({
        "x11": true,
        "wayland": true,
        "wayland_enabled": true,
        "atspi": true,
        "portal_capture": true,
        "xsend_event": true
    }))
    .expect("Linux check_permissions payload must deserialize without crashing serde");
    assert!(linux.is_non_macos_platform());
    let linux_fields = linux.linux.as_deref().expect("Linux fields captured");
    assert_eq!(linux_fields.x11, Some(true));
    assert_eq!(linux_fields.wayland, Some(true));
    assert_eq!(linux_fields.wayland_enabled, Some(true));
    assert_eq!(linux_fields.atspi, Some(true));
    assert_eq!(linux_fields.portal_capture, Some(true));
    assert_eq!(linux_fields.xsend_event, Some(true));
    assert!(
        linux.missing().is_empty(),
        "Linux payload has no macOS TCC grants to report missing"
    );
    assert!(linux.not_ready("GOAT 2", &HostTcc::NotApplicable).is_none());
}

#[test]
fn spctl_cache_dedupes_by_cdhash_policy_warns_once_and_separates_advisory_unnotarized() {
    let mut cache = SpctlAssessmentCache::new();
    let mut invocations = 0usize;
    let dev_id_info = CodeSignatureInfo {
        bundle_id: "si.goat.goat2.dev.computer-use".into(),
        cdhash: "deadbeef01234567".into(),
        team_id: Some(GOAT_DEVELOPER_ID_TEAM.into()),
    };

    // 1. Same (cdhash, policy) invokes spctl runner exactly once across repeated calls.
    for _ in 0..10 {
        let res = cache.get_or_assess(&dev_id_info.cdhash, GatekeeperPolicy::Advisory, || {
            invocations += 1;
            parse_spctl_assessment(
                "",
                "/path: rejected\nsource=Unnotarized Developer ID\n",
                false,
            )
            .classify_for_policy(&dev_id_info, GatekeeperPolicy::Advisory)
        });
        assert!(
            matches!(res, GatekeeperAssessment::Advisory { .. }),
            "DF-701: local Developer ID unnotarized under Advisory must be Advisory, got {res:?}"
        );
        assert!(!res.is_blocking(&dev_id_info.bundle_id, GatekeeperPolicy::Advisory));
        let note = res.diagnostic_note(&dev_id_info.bundle_id).unwrap();
        assert!(note.contains("advisory"), "{note}");
    }
    assert_eq!(invocations, 1, "spctl must run once per (cdhash, policy)");

    // 2. Different policy on the same cdhash runs once more and caches separately.
    let release_info = CodeSignatureInfo {
        bundle_id: "si.goat.goat2.computer-use".into(),
        cdhash: "deadbeef01234567".into(),
        team_id: Some(GOAT_DEVELOPER_ID_TEAM.into()),
    };
    let enforced = cache.get_or_assess(
        &release_info.cdhash,
        GatekeeperPolicy::EnforceRelease,
        || {
            invocations += 1;
            parse_spctl_assessment(
                "",
                "/path: rejected\nsource=Unnotarized Developer ID\n",
                false,
            )
            .classify_for_policy(&release_info, GatekeeperPolicy::EnforceRelease)
        },
    );
    assert!(matches!(enforced, GatekeeperAssessment::Rejected { .. }));
    assert!(enforced.is_blocking(&release_info.bundle_id, GatekeeperPolicy::EnforceRelease));
    assert_eq!(invocations, 2);

    // 3. Warn rate-limit fires strictly once per (cdhash, pid), suppressing 121x spam.
    let pid = 4242;
    let mut warns = 0usize;
    for _ in 0..121 {
        if cache.record_warn_once(&dev_id_info.cdhash, pid) {
            warns += 1;
        }
    }
    assert_eq!(
        warns, 1,
        "Gatekeeper WARN must fire once per (cdhash, process)"
    );
    assert!(
        cache.record_warn_once("differentcdhash99", pid),
        "different cdhash gets its own single warning"
    );
}

#[test]
fn windows_preflight_blocks_elevated_unknown_elevation_secure_desktop_and_disconnected_rdp() {
    // 1. Elevated driver (ADR-0023 violation) blocks.
    let elevated_status: PermissionStatus = serde_json::from_value(json!({
        "elevated": true,
        "integrity_level": "High",
        "integrity_level_rid": 12288,
        "uia": true,
        "input_desktop": "Default",
        "connect_state": "active"
    }))
    .unwrap();
    let elevated_diag =
        probe_windows_preflight_with_status(None, None, elevated_status.windows.as_deref());
    assert!(elevated_diag.has_blocking());
    assert!(
        elevated_diag
            .diagnostic_note()
            .unwrap()
            .contains("Administrator")
    );

    // 2. Windows driver answered without `elevated` -> fail-closed blocking.
    let unknown_elev: PermissionStatus = serde_json::from_value(json!({
        "uia": true,
        "post_message": true
    }))
    .unwrap();
    let unknown_diag =
        probe_windows_preflight_with_status(None, None, unknown_elev.windows.as_deref());
    assert!(unknown_diag.has_blocking());
    assert!(
        unknown_diag
            .diagnostic_note()
            .unwrap()
            .contains("fail-closed")
    );

    // 3. Secure desktop (`Winlogon` / UAC) blocks and sets `secure_desktop = true`.
    let locked_status: PermissionStatus = serde_json::from_value(json!({
        "elevated": false,
        "uia": true,
        "inputDesktop": "Winlogon",
        "connectState": "active"
    }))
    .unwrap();
    let locked_diag =
        probe_windows_preflight_with_status(None, None, locked_status.windows.as_deref());
    assert!(locked_diag.has_blocking());
    assert!(locked_diag.secure_desktop);
    assert!(locked_diag.diagnostic_note().unwrap().contains("Winlogon"));

    // 4. Disconnected RDP session blocks.
    let disconnected_status: PermissionStatus = serde_json::from_value(json!({
        "elevated": false,
        "uia": true,
        "input_desktop": "Default",
        "connect_state": "disconnected"
    }))
    .unwrap();
    let disc_diag =
        probe_windows_preflight_with_status(None, None, disconnected_status.windows.as_deref());
    assert!(disc_diag.has_blocking());
    assert!(!disc_diag.secure_desktop);
    assert!(
        disc_diag
            .diagnostic_note()
            .unwrap()
            .contains("disconnected")
    );

    // 5. Healthy unelevated Default desktop with UIA passes cleanly.
    let healthy_status: PermissionStatus = serde_json::from_value(json!({
        "elevated": false,
        "uia": true,
        "input_desktop": "Default",
        "connect_state": "active",
        "session_interactive": true
    }))
    .unwrap();
    let healthy_diag =
        probe_windows_preflight_with_status(None, None, healthy_status.windows.as_deref());
    // The host's own token counts too: on an elevated runner the healthy driver answer still blocks.
    let host_elevated = crate::cua::uipi::host_elevated() == Some(true);
    assert_eq!(healthy_diag.has_blocking(), host_elevated);
    assert!(!healthy_diag.secure_desktop);
}

#[test]
fn windows_elevation_counts_the_hosts_own_token_before_the_driver_answers() {
    let r = resolve_elevation;
    // An elevated host blocks whatever the driver says or before it says anything.
    assert_eq!(r(None, None, None, Some(true), false), Some(true));
    assert_eq!(
        r(Some(false), Some(false), None, Some(true), true),
        Some(true)
    );
    // Any answer of "elevated" blocks, even against another source's "not elevated".
    assert_eq!(r(Some(true), None, None, Some(false), true), Some(true));
    assert_eq!(r(None, Some(true), None, Some(false), true), Some(true));
    assert_eq!(
        r(Some(false), None, Some(true), Some(false), true),
        Some(true)
    );
    assert_eq!(r(None, None, Some(true), None, false), Some(true));
    // The driver's own "not elevated" passes.
    assert_eq!(r(Some(false), None, None, Some(false), true), Some(false));
    // A driver that answered without its elevation stays unknown: no other "not elevated"
    // (the driver source, the helper, the host token) stands in for it.
    assert_eq!(r(None, None, Some(false), Some(false), true), None);
    assert_eq!(r(None, Some(false), Some(false), Some(false), true), None);
    // Before the driver answers, an unelevated host token adds no proof either.
    assert_eq!(r(None, None, None, Some(false), false), None);
    assert_eq!(r(None, None, None, None, false), None);
    assert_eq!(r(None, Some(false), None, Some(false), false), None);
    assert_eq!(r(None, None, Some(false), Some(false), false), Some(false));

    let blocked = evaluate_windows_preflight(&WindowsPreflightSnapshot {
        elevated: r(None, None, None, Some(true), false),
        ..WindowsPreflightSnapshot::default()
    });
    assert!(blocked.has_blocking());
    assert!(blocked.diagnostic_note().unwrap().contains("Administrator"));
}

/// Live on this Windows machine: the preflight reads the host's own token, and the probe with no
/// driver answer blocks exactly when this process runs elevated.
#[cfg(windows)]
#[test]
fn windows_live_preflight_reads_the_hosts_own_elevation() {
    let host = crate::cua::uipi::host_elevated().expect("own token is readable on Windows");
    let diag = probe_windows_preflight(None, None);
    let elevation_blocked = diag
        .blocking_issues
        .iter()
        .any(|issue| issue.contains("Administrator"));
    assert_eq!(elevation_blocked, host);
}

#[test]
fn linux_preflight_blocks_gnome50_missing_dbus_disabled_wayland_and_reports_uinput_xvfb_atspi() {
    assert_eq!(parse_gnome_shell_major("GNOME Shell 50.1\n"), Some(50));
    assert_eq!(parse_gnome_shell_major("GNOME Shell 49.0"), Some(49));
    assert_eq!(parse_gnome_shell_major("not gnome"), None);

    // 1. GNOME 50+ on pure Wayland with winrects@cua blocks and suppresses `install.sh` guidance.
    let gnome50 = evaluate_linux_preflight(&LinuxPreflightSnapshot {
        xdg_session_type: Some("wayland".into()),
        wayland_display: Some("wayland-0".into()),
        xdg_current_desktop: Some("ubuntu:GNOME".into()),
        gnome_shell_major: Some(50),
        gnome_winrects_installed: Some(false),
        gnome_winrects_present: Some(true),
        dbus_session_bus_present: Some(true),
        ..Default::default()
    });
    assert!(gnome50.has_blocking());
    assert!(
        gnome50
            .next_step
            .as_deref()
            .unwrap()
            .contains("gnome-extensions uninstall winrects@cua")
    );
    let note = gnome50.diagnostic_note().unwrap();
    assert!(note.contains("GNOME Shell 50"), "{note}");
    assert!(
        !note.contains("install.sh"),
        "GNOME 50+ must suppress winrects install.sh advisory: {note}"
    );

    // 2. Missing DBUS_SESSION_BUS_ADDRESS blocks.
    let no_dbus = evaluate_linux_preflight(&LinuxPreflightSnapshot {
        xdg_session_type: Some("x11".into()),
        display: Some(":0".into()),
        dbus_session_bus_present: Some(false),
        ..Default::default()
    });
    assert!(no_dbus.has_blocking());
    assert!(
        no_dbus
            .diagnostic_note()
            .unwrap()
            .contains("DBUS_SESSION_BUS_ADDRESS")
    );

    // 3. X11 non-writable /dev/uinput + Xvfb + missing gdbus AT-SPI advisories.
    let x11_diag = evaluate_linux_preflight(&LinuxPreflightSnapshot {
        xdg_session_type: Some("x11".into()),
        display: Some(":99".into()),
        dbus_session_bus_present: Some(true),
        uinput_writable: Some(false),
        is_xvfb: Some(true),
        atspi_ok: Some(false),
        gdbus_available: Some(false),
        ..Default::default()
    });
    assert!(!x11_diag.has_blocking());
    let note = x11_diag.diagnostic_note().unwrap();
    assert!(note.contains("/dev/uinput"), "{note}");
    assert!(note.contains("Xvfb"), "{note}");
    assert!(note.contains("gdbus"), "{note}");

    // 4. SSH env hydrated via `merge_linux_systemd_display_env` passes `probe_linux_preflight_from_env`.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let rt = tempfile::tempdir().unwrap();
        std::fs::set_permissions(rt.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut env: Vec<(String, String)> = Vec::new();
        let systemd_out = format!(
            "WAYLAND_DISPLAY=wayland-0\nXDG_SESSION_TYPE=wayland\nXDG_RUNTIME_DIR={}\nDBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/1000/bus\n",
            rt.path().display()
        );
        super::super::driver::merge_linux_systemd_display_env(&mut env, &systemd_out);
        let linux_status = LinuxPermissionStatus {
            wayland: Some(true),
            wayland_enabled: Some(true),
            atspi: Some(true),
            toolkit_accessibility: Some(true),
            ..Default::default()
        };
        let diag = probe_linux_preflight_from_env(
            &env,
            None,
            None,
            Some(&linux_status),
            None,
            None,
            None,
            Some(true),
        );
        assert!(
            !diag.has_blocking(),
            "hydrated SSH env should pass: {diag:?}"
        );
    }
}

#[test]
fn non_macos_grant_steps_and_errors_never_leak_macos_copy() {
    for os in ["windows", "linux"] {
        let steps = grant_steps_for_os(
            &[Permission::Accessibility, Permission::ScreenRecording],
            "GOAT 2",
            os,
        )
        .join(" ");
        assert!(!steps.contains("macOS"), "{os}: {steps}");
        assert!(!steps.contains("System Settings"), "{os}: {steps}");
        let err = not_ready_error_for_os(&[Permission::ScreenRecording], "GOAT 2", os);
        assert!(!err.message.contains("macOS"), "{os}: {}", err.message);
    }
}

#[test]
fn bundle_display_name_and_sanitization_derive_channel_app_names() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("GOAT 2 Computer Use (Nightly).app");
    std::fs::create_dir_all(app.join("Contents")).unwrap();
    std::fs::write(
        app.join("Contents/Info.plist"),
        r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>CFBundleDisplayName</key>
  <string>GOAT 2 Computer Use (Nightly)</string>
  <key>CFBundleName</key>
  <string>Fallback Name</string>
</dict></plist>"#,
    )
    .unwrap();
    assert_eq!(
        read_bundle_display_name(&app).as_deref(),
        Some("GOAT 2 Computer Use (Nightly)")
    );
    assert_eq!(
        sanitize_helper_app_dir_name("GOAT 2 Computer Use (Nightly)").as_deref(),
        Some("GOAT 2 Computer Use (Nightly).app")
    );
    assert_eq!(
        sanitize_helper_app_dir_name("GOAT 2 Computer Use.app").as_deref(),
        Some("GOAT 2 Computer Use.app")
    );
    assert_eq!(sanitize_helper_app_dir_name("../evil"), None);
    assert_eq!(sanitize_helper_app_dir_name("a/b"), None);
    assert_eq!(sanitize_helper_app_dir_name("   "), None);
}

#[test]
fn parse_plist_xml_string_never_bleeds_across_empty_or_non_string_values() {
    let empty_display = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>CFBundleDisplayName</key>
  <string/>
  <key>CFBundleName</key>
  <string>Fallback</string>
</dict></plist>"#;
    assert_eq!(
        parse_plist_xml_string(empty_display, "CFBundleDisplayName"),
        None,
        "self-closing <string/> must not bleed into the next sibling key's <string>"
    );
    assert_eq!(
        parse_plist_xml_string(empty_display, "CFBundleName").as_deref(),
        Some("Fallback")
    );

    let non_string_display = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>CFBundleDisplayName</key>
  <true/>
  <key>CFBundleIdentifier</key>
  <string>si.goat.goat2.computer-use</string>
</dict></plist>"#;
    assert_eq!(
        parse_plist_xml_string(non_string_display, "CFBundleDisplayName"),
        None,
        "non-string value must not bleed into a sibling key's <string>"
    );

    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("Fallback.app");
    std::fs::create_dir_all(app.join("Contents")).unwrap();
    std::fs::write(app.join("Contents/Info.plist"), empty_display).unwrap();
    assert_eq!(read_bundle_display_name(&app).as_deref(), Some("Fallback"));

    let app_bad = dir.path().join("Bad.app");
    std::fs::create_dir_all(app_bad.join("Contents")).unwrap();
    std::fs::write(app_bad.join("Contents/Info.plist"), non_string_display).unwrap();
    assert_eq!(read_bundle_display_name(&app_bad), None);
}

#[test]
fn screen_recording_guide_gate_emits_once_per_session_with_exact_display_name_and_bundle_path() {
    let gate = ScreenRecordingGuideGate::new();
    let bundle = std::path::Path::new(
        "/Applications/GOAT 2 (Nightly).app/Contents/Helpers/GOAT 2 Computer Use (Nightly).app",
    );

    let first = gate
        .evaluate(
            "sess-1",
            false,
            "GOAT 2 Computer Use (Nightly)",
            Some(bundle),
        )
        .expect("first denied call returns guide details");
    assert!(first.show_permission_guide);
    assert_eq!(first.display_name, "GOAT 2 Computer Use (Nightly)");
    assert_eq!(
        first.bundle_path.as_deref(),
        Some(
            "/Applications/GOAT 2 (Nightly).app/Contents/Helpers/GOAT 2 Computer Use (Nightly).app"
        )
    );
    assert_eq!(first.settings_pane, "Screen & System Audio Recording");
    assert!(first.next_step.contains("GOAT 2 Computer Use (Nightly)"));
    assert!(
        first
            .next_step
            .contains("Contents/Helpers/GOAT 2 Computer Use (Nightly).app")
    );

    // Repeated calls in the same session suppress the guide flag to prevent TCC prompt loops.
    let second = gate
        .evaluate(
            "sess-1",
            false,
            "GOAT 2 Computer Use (Nightly)",
            Some(bundle),
        )
        .expect("subsequent denied call still returns details");
    assert!(!second.show_permission_guide);
    assert_eq!(second.display_name, first.display_name);

    // An independent session still shows the guide once.
    let err = gate.to_surface_error("sess-2", "GOAT 2 Computer Use (Nightly)", Some(bundle));
    let details = err.details.expect("error details");
    assert_eq!(details["showPermissionGuide"], json!(true));
    assert_eq!(
        details["displayName"],
        json!("GOAT 2 Computer Use (Nightly)")
    );
    assert_eq!(
        details["bundlePath"],
        json!(
            "/Applications/GOAT 2 (Nightly).app/Contents/Helpers/GOAT 2 Computer Use (Nightly).app"
        )
    );
    let err_repeat = gate.to_surface_error("sess-2", "GOAT 2 Computer Use (Nightly)", Some(bundle));
    assert_eq!(
        err_repeat.details.unwrap()["showPermissionGuide"],
        json!(false)
    );

    // Granting permission clears the session gate so a future revocation can guide once again.
    assert!(
        gate.evaluate(
            "sess-1",
            true,
            "GOAT 2 Computer Use (Nightly)",
            Some(bundle)
        )
        .is_none()
    );
    let after_revoke = gate
        .evaluate(
            "sess-1",
            false,
            "GOAT 2 Computer Use (Nightly)",
            Some(bundle),
        )
        .unwrap();
    assert!(after_revoke.show_permission_guide);
}
/// The session part of the Linux preflight that readiness runs before it starts any driver
/// (pure: an env list and XDG_RUNTIME_DIR's metadata; no X11 or Wayland server needed).
#[test]
fn linux_session_gate_refuses_headless_sessions_and_keeps_real_desktops() {
    let runtime = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(runtime.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let runtime_dir = runtime.path().to_string_lossy().into_owned();
    let env = |pairs: &[(&str, &str)]| -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    };
    let bus = ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/user/1000/bus");
    let rt = ("XDG_RUNTIME_DIR", runtime_dir.as_str());
    for (pairs, expected) in [
        // SSH or a headless service: no display at all, whatever else is set.
        (vec![], Some("no_display")),
        (
            vec![bus, rt, ("XDG_SESSION_TYPE", "tty")],
            Some("no_display"),
        ),
        (vec![bus, rt, ("DISPLAY", "  ")], Some("no_display")),
        // A session type without its display variable.
        (
            vec![bus, rt, ("XDG_SESSION_TYPE", "wayland"), ("DISPLAY", ":0")],
            Some("display_unavailable"),
        ),
        (
            vec![
                bus,
                rt,
                ("XDG_SESSION_TYPE", "x11"),
                ("WAYLAND_DISPLAY", "wayland-0"),
            ],
            Some("display_unavailable"),
        ),
        // A display but no session bus, or no usable runtime dir.
        (
            vec![rt, ("DISPLAY", ":0")],
            Some("dbus_session_unavailable"),
        ),
        (
            vec![bus, ("DISPLAY", ":0")],
            Some("xdg_runtime_dir_invalid"),
        ),
        (
            vec![
                bus,
                ("DISPLAY", ":0"),
                ("XDG_RUNTIME_DIR", "/nonexistent/goat2-r4"),
            ],
            Some("xdg_runtime_dir_invalid"),
        ),
        // Real desktops pass: X11, Wayland, XWayland, and compositors launched from a TTY.
        (
            vec![bus, rt, ("XDG_SESSION_TYPE", "x11"), ("DISPLAY", ":0")],
            None,
        ),
        (
            vec![
                bus,
                rt,
                ("XDG_SESSION_TYPE", "wayland"),
                ("WAYLAND_DISPLAY", "wayland-0"),
            ],
            None,
        ),
        (
            vec![
                bus,
                rt,
                ("XDG_SESSION_TYPE", "wayland"),
                ("WAYLAND_DISPLAY", "wayland-0"),
                ("DISPLAY", ":0"),
            ],
            None,
        ),
        (
            vec![
                bus,
                rt,
                ("XDG_SESSION_TYPE", "tty"),
                ("SWAYSOCK", "/run/sway.sock"),
            ],
            None,
        ),
        (vec![bus, rt, ("HYPRLAND_INSTANCE_SIGNATURE", "abc")], None),
        (vec![bus, rt, ("NIRI_SOCKET", "/run/niri.sock")], None),
    ] {
        assert_eq!(linux_session_gate(&env(&pairs)), expected, "{pairs:?}");
    }

    // An SSH shell hydrated from `systemctl --user show-environment` passes like the desktop.
    let mut ssh = env(&[("XDG_SESSION_TYPE", "tty")]);
    assert_eq!(linux_session_gate(&ssh), Some("no_display"));
    let systemd = format!(
        "DISPLAY=:0\nXDG_SESSION_TYPE=x11\nDBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/1000/bus\nXDG_RUNTIME_DIR={runtime_dir}\n"
    );
    ssh.retain(|(k, _)| k != "XDG_SESSION_TYPE");
    super::super::driver::merge_linux_systemd_display_env(&mut ssh, &systemd);
    assert_eq!(linux_session_gate(&ssh), None, "{ssh:?}");

    // Every gate code has its own next step.
    for code in [
        "no_display",
        "display_unavailable",
        "dbus_session_unavailable",
        "xdg_runtime_dir_invalid",
        "wayland_session_unsupported",
        "wayland_backend_disabled",
    ] {
        let step = linux_preflight_next_step(code);
        assert!(step.contains("nothing was sent"), "{code}: {step}");
        assert_ne!(step, linux_preflight_next_step("other"), "{code}");
        assert_eq!(
            crate::cua::refusal_routing::classify_refusal_tier(Some(code), code),
            crate::cua::refusal_routing::RefusalTier::HardBlock,
            "{code}"
        );
    }
}

#[test]
fn linux_preflight_names_the_driver_dependent_blocks() {
    let wayland = LinuxPreflightSnapshot {
        xdg_session_type: Some("wayland".into()),
        wayland_display: Some("wayland-0".into()),
        xdg_current_desktop: Some("GNOME".into()),
        dbus_session_bus_present: Some(true),
        ..LinuxPreflightSnapshot::default()
    };
    let gnome50 = evaluate_linux_preflight(&LinuxPreflightSnapshot {
        gnome_shell_major: Some(50),
        ..wayland.clone()
    });
    assert_eq!(gnome50.blocking_code, Some("wayland_session_unsupported"));
    let disabled = evaluate_linux_preflight(&LinuxPreflightSnapshot {
        gnome_shell_major: Some(47),
        wayland_enabled: Some(false),
        ..wayland.clone()
    });
    assert_eq!(disabled.blocking_code, Some("wayland_backend_disabled"));
    let ready = evaluate_linux_preflight(&LinuxPreflightSnapshot {
        gnome_shell_major: Some(47),
        wayland_enabled: Some(true),
        ..wayland
    });
    assert!(!ready.has_blocking());
    assert_eq!(ready.blocking_code, None);
    // The first blocking issue names the code.
    let headless = evaluate_linux_preflight(&LinuxPreflightSnapshot {
        dbus_session_bus_present: Some(false),
        xdg_runtime_dir_issue: Some("XDG_RUNTIME_DIR is unset".into()),
        ..LinuxPreflightSnapshot::default()
    });
    assert_eq!(headless.blocking_code, Some("no_display"));
}

#[test]
fn unlinked_bundle_lookup_emits_bundle_unlinked_error_and_fails_closed() {
    let (tcc, path) =
        HostTcc::from_responsible_lookup(4242, ExecutableLookup::Unlinked { errno: 2 }, |_| {
            unreachable!("signature reader must not run for unlinked executable")
        });
    assert_eq!(
        tcc,
        HostTcc::UnlinkedBundle {
            pid: 4242,
            last_errno: 2
        }
    );
    assert!(path.is_none());
    assert!(!tcc.is_goat_app());
    assert!(!tcc.is_goat_app_with_mode(BundleTrustMode::StrictTeamPin));

    let status = answer(true, true, 4242);
    assert!(!status.host_attributed(&tcc));

    let err = status
        .not_ready_for_os("GOAT 2", &tcc, "macos")
        .expect("unlinked bundle must fail closed");
    assert_eq!(err.code, crate::api::ErrorCode::Unavailable);
    assert_eq!(err.reason, "computer_use_bundle_unlinked");
    let details = err.details.expect("details present");
    assert_eq!(details["reason"], "bundle_unlinked_or_moved");
    assert_eq!(details["pid"], 4242);
    assert_eq!(details["lastErrno"], 2);
    let next_step = details["nextStep"].as_str().expect("nextStep string");
    assert!(next_step.contains("updated or moved on disk"));
    assert!(next_step.contains("Quit and reopen GOAT 2"));
    assert!(!next_step.contains("terminal"));
}

#[test]
fn boot_baseline_detects_atomic_inode_swap_before_first_cua_probe() {
    let exe_path = std::path::PathBuf::from("/Applications/GOAT 2.app/Contents/MacOS/GOAT 2");
    let boot = (
        4242u32,
        super::status::ExeIdentity {
            path: exe_path.clone(),
            dev_ino: Some((1, 1001)),
        },
    );
    assert!(!super::status::boot_baseline_drifted(
        &boot,
        4242,
        &exe_path,
        Some((1, 1001))
    ));
    // Atomic renameatx_np replaces the bundle at the exact same pathname with a new inode.
    assert!(super::status::boot_baseline_drifted(
        &boot,
        4242,
        &exe_path,
        Some((1, 2002))
    ));
    // Unlinked pathname (ENOENT -> None) also triggers drift.
    assert!(super::status::boot_baseline_drifted(
        &boot, 4242, &exe_path, None
    ));
}

/// Live on lidge (pinned cua-driver 0.73.1-goat.9, GNOME on X11): Linux `check_permissions`
/// answers `accessibility_enabled_env` as a boolean. The answer still reads (it used to fail
/// whole, so every check after a fresh install said the driver did not answer).
#[test]
fn linux_check_permissions_of_the_pinned_driver_reads() {
    let status: PermissionStatus = serde_json::from_value(json!({
        "accessibility_enabled_env": false,
        "atspi": true,
        "atspi_bus_address": "unix:path=/run/user/1000/at-spi/bus_1",
        "dbus_session_bus_address": "unix:path=/run/user/1000/bus",
        "toolkit_accessibility": true,
        "wayland": false,
        "wayland_enabled": false,
        "x11": true,
        "xsend_event": true
    }))
    .expect("the pinned driver's Linux answer reads");
    let linux = status.linux.as_deref().expect("Linux fields");
    assert_eq!(linux.atspi, Some(true));
    assert_eq!(linux.x11, Some(true));
    assert_eq!(linux.accessibility_enabled_env.as_deref(), Some("0"));
    assert!(status.is_non_macos_platform());

    // A string still reads as before; a non-string address is dropped, never fatal.
    let older: PermissionStatus = serde_json::from_value(json!({
        "x11": true, "accessibility_enabled_env": "1", "atspi_bus_address": false
    }))
    .unwrap();
    let older = older.linux.as_deref().unwrap();
    assert_eq!(older.accessibility_enabled_env.as_deref(), Some("1"));
    assert_eq!(older.atspi_bus_address, None);
}

/// Part 90 G-08: the control grant's pane per macOS version (Apple developer news "Updates to
/// Device Control and Data Access", 2026-11-16).
#[test]
fn macos_control_pane_follows_the_27_rename_and_27_3_split() {
    use super::{MacosTccPaneKind as K, parse_macos_product_version as parse};
    assert_eq!(parse("27.3"), Some((27, 3)));
    assert_eq!(
        parse(
            "27.3.1
"
        ),
        Some((27, 3))
    );
    assert_eq!(parse("26"), Some((26, 0)));
    assert_eq!(parse(""), None);
    assert_eq!(parse("27.x"), None);
    for (version, kind, name) in [
        (None, K::LegacyAccessibility, "Accessibility"),
        (Some((26, 4)), K::LegacyAccessibility, "Accessibility"),
        (
            Some((27, 0)),
            K::DeviceControlAndDataAccess,
            "Device Control and Data Access",
        ),
        (
            Some((27, 2)),
            K::DeviceControlAndDataAccess,
            "Device Control and Data Access",
        ),
        (
            Some((27, 3)),
            K::SystemAndAppProtection,
            "System & App Protection Override",
        ),
        (
            Some((28, 0)),
            K::SystemAndAppProtection,
            "System & App Protection Override",
        ),
    ] {
        assert_eq!(K::for_version(version), kind, "{version:?}");
        assert_eq!(kind.display_name(), name);
        assert!(
            kind.settings_url()
                .starts_with("x-apple.systempreferences:com.apple.preference.security")
        );
    }
    // 27.3 opens Privacy & Security itself: the old anchor lands on the assistive-only list.
    assert!(
        !K::SystemAndAppProtection
            .settings_url()
            .contains("Privacy_Accessibility")
    );
    assert!(
        K::DeviceControlAndDataAccess
            .settings_url()
            .ends_with("?Privacy_Accessibility")
    );
}

#[test]
fn permission_status_guidance_tracks_macos_27_0_and_27_3_panes() {
    assert_eq!(
        Permission::Accessibility.settings_pane_for_macos_version(Some((26, 4))),
        "Accessibility"
    );
    assert_eq!(
        Permission::Accessibility.settings_pane_for_macos_version(Some((27, 0))),
        "Device Control and Data Access"
    );
    assert_eq!(
        Permission::Accessibility.settings_pane_for_macos_version(Some((27, 2))),
        "Device Control and Data Access"
    );
    assert_eq!(
        Permission::Accessibility.settings_pane_for_macos_version(Some((27, 3))),
        "System & App Protection Override"
    );

    let steps_270 = grant_steps_for_macos_version(
        &[Permission::Accessibility],
        "GOAT Computer Use",
        Some((27, 1)),
    );
    assert_eq!(steps_270.len(), 1);
    assert!(steps_270[0].contains("Device Control and Data Access"));
    assert!(steps_270[0].contains("turn on GOAT Computer Use"));

    let steps_273 = grant_steps_for_macos_version(
        &[Permission::Accessibility, Permission::ScreenRecording],
        "GOAT Computer Use",
        Some((27, 3)),
    );
    assert_eq!(steps_273.len(), 3);
    assert!(steps_273[0].contains("System & App Protection Override"));
    assert!(steps_273[0].contains("+ button"));
    assert!(steps_273[1].contains("Screen & System Audio Recording"));
}

#[cfg(unix)]
#[test]
fn umbriel_socket_and_hyprland_plugin_abi_preflight_wiring() {
    use std::os::unix::fs::PermissionsExt;

    let runtime = tempfile::tempdir().unwrap();
    std::fs::set_permissions(runtime.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let runtime_dir = runtime.path().to_string_lossy().into_owned();

    let env = vec![
        ("XDG_SESSION_TYPE".into(), "tty".into()),
        (
            "DBUS_SESSION_BUS_ADDRESS".into(),
            "unix:path=/run/user/1000/bus".into(),
        ),
        ("XDG_RUNTIME_DIR".into(), runtime_dir),
        (
            "UMBRIEL_SOCKET".into(),
            "/run/user/1000/umbriel.sock".into(),
        ),
    ];
    assert_eq!(linux_session_gate(&env), None);

    let diag = probe_linux_preflight_from_env(&env, None, None, None, None, None, None, None);
    assert!(
        !diag.has_blocking(),
        "UMBRIEL_SOCKET should pass preflight: {diag:?}"
    );
    assert_eq!(
        diag.linux_session.as_ref().map(|s| &s.display_server),
        Some(&goat2_contracts::ComputerUseDisplayServer::Wayland)
    );
    assert_eq!(
        diag.linux_session.as_ref().map(|s| &s.session),
        Some(&goat2_contracts::ComputerUseProbeStatus::Ready)
    );

    // Hyprland >= 0.57 plugin ABI mismatch in driver_source surfaces a non-blocking advisory.
    for source in [
        serde_json::json!({
            "hyprland_plugin_abi_note": "linux-hyprland-plugin-abi: CWindow::getPID symbol missing on Hyprland 0.57"
        }),
        serde_json::json!({
            "compositor_note": "Hyprland plugin failed: undefined symbol CWindow::getPID (linux-hyprland-plugin-abi)"
        }),
    ] {
        let abi_diag =
            probe_linux_preflight_from_env(&env, None, Some(&source), None, None, None, None, None);
        assert!(
            !abi_diag.has_blocking(),
            "Hyprland plugin ABI note must be non-blocking: {abi_diag:?}"
        );
        let note = abi_diag.diagnostic_note().expect("expected advisory note");
        assert!(note.contains("linux-hyprland-plugin-abi"), "{note}");
        assert!(note.contains("window->backend().pid()"), "{note}");
    }

    // Unrelated compositor_note must not trigger the Hyprland plugin ABI advisory.
    let unrelated = probe_linux_preflight_from_env(
        &env,
        None,
        Some(&serde_json::json!({"compositor_note": "compositor healthy"})),
        None,
        None,
        None,
        None,
        None,
    );
    assert!(
        unrelated.diagnostic_note().is_none(),
        "unrelated compositor_note must not emit Hyprland ABI advisory: {unrelated:?}"
    );

    // Direct LinuxPreflightSnapshot check for umbriel_socket + hyprland_plugin_abi_note.
    let direct = evaluate_linux_preflight(&LinuxPreflightSnapshot {
        xdg_session_type: Some("tty".into()),
        umbriel_socket: Some("/run/user/1000/umbriel.sock".into()),
        xdg_runtime_dir: Some(runtime.path().to_path_buf()),
        hyprland_plugin_abi_note: Some("CWindow::getPID symbol missing".into()),
        ..Default::default()
    });
    assert!(!direct.has_blocking());
    assert_eq!(
        direct.linux_session.as_ref().map(|s| &s.display_server),
        Some(&goat2_contracts::ComputerUseDisplayServer::Wayland)
    );
    let direct_note = direct.diagnostic_note().expect("direct advisory note");
    assert!(direct_note.contains("linux-hyprland-plugin-abi"));
    assert!(direct_note.contains("window->backend().pid()"));
}

#[test]
fn gnome_50_without_winrects_is_limited_and_not_blocked() {
    let gnome50 = |present: Option<bool>| {
        evaluate_linux_preflight(&LinuxPreflightSnapshot {
            xdg_session_type: Some("wayland".into()),
            wayland_display: Some("wayland-0".into()),
            xdg_current_desktop: Some("GNOME".into()),
            gnome_shell_major: Some(51),
            gnome_winrects_installed: Some(false),
            gnome_winrects_present: present,
            wayland_enabled: Some(true),
            dbus_session_bus_present: Some(true),
            ..Default::default()
        })
    };
    let free = gnome50(Some(false));
    assert!(!free.has_blocking(), "{free:?}");
    assert_eq!(free.next_step, None);
    let note = free.diagnostic_note().unwrap();
    assert!(
        note.contains("GNOME Shell 51") && note.contains("limited"),
        "{note}"
    );
    // The extension that must not run there is never offered.
    assert!(
        !note.contains("install.sh") && !note.contains("winrects"),
        "{note}"
    );
    // Not knowing is treated like having it, and each case says what to do.
    for (present, step) in [
        (Some(true), "uninstall winrects@cua"),
        (None, "XDG_DATA_DIRS"),
    ] {
        let blocked = gnome50(present);
        assert_eq!(blocked.blocking_code, Some("wayland_session_unsupported"));
        assert!(
            blocked.next_step.as_deref().unwrap().contains(step),
            "{blocked:?}"
        );
    }
}

#[test]
fn winrects_is_looked_for_in_every_extension_folder() {
    let dir = tempfile::tempdir().unwrap();
    let at = |name: &str| dir.path().join(name).to_string_lossy().into_owned();
    let env = |pairs: &[(&str, &str)]| -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    };
    let (home, system) = (at("home"), format!("{}:{}", at("a"), at("b")));
    let session = env(&[("HOME", &home), ("XDG_DATA_DIRS", &system)]);
    assert_eq!(gnome_winrects_present(&session), Some(false));
    assert_eq!(
        gnome_winrects_present(&env(&[("XDG_DATA_DIRS", &system)])),
        None
    );
    for folder in ["b", "home/.local/share"] {
        let extension = dir
            .path()
            .join(folder)
            .join("gnome-shell/extensions/winrects@cua");
        // An empty or broken copy counts too.
        std::fs::create_dir_all(&extension).unwrap();
        assert_eq!(gnome_winrects_present(&session), Some(true), "{folder}");
        std::fs::remove_dir(&extension).unwrap();
    }
    // A path that cannot be looked into is not an absent extension.
    std::fs::write(dir.path().join("a"), "a file").unwrap();
    let unreadable = gnome_winrects_present(&session);
    assert!(unreadable.is_none() || cfg!(windows), "{unreadable:?}");
}
