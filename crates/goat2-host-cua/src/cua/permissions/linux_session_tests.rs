//! The Linux desktop session checks Settings shows, read from the session alone (no driver
//! answer): a working X11/GNOME desktop reads ready before any driver is installed, and each
//! check fails on its own cause.

use goat2_contracts::{ComputerUseDisplayServer as Ds, ComputerUseProbeStatus as St};

use super::*;

fn s(v: &str) -> Option<String> {
    Some(v.to_owned())
}

/// lidge: GNOME on X11 at :1, a session bus, AT-SPI on, /dev/uinput root-only, no driver yet.
fn gnome_x11() -> LinuxPreflightSnapshot {
    LinuxPreflightSnapshot {
        xdg_session_type: s("x11"),
        display: s(":1"),
        xdg_current_desktop: s("ubuntu:GNOME"),
        dbus_session_bus_present: Some(true),
        a11y_enabled: Some(true),
        uinput_writable: Some(false),
        is_xvfb: Some(false),
        ..LinuxPreflightSnapshot::default()
    }
}

fn session(snapshot: &LinuxPreflightSnapshot) -> goat2_contracts::ComputerUseLinuxSession {
    evaluate_linux_preflight(snapshot)
        .linux_session
        .expect("every Linux preflight reports its session checks")
}

#[test]
fn a_working_x11_desktop_reads_ready_without_a_driver() {
    let got = session(&gnome_x11());
    assert_eq!(got.display_server, Ds::X11);
    assert_eq!(got.session, St::Ready);
    assert_eq!(got.atspi, St::Ready);
    assert_eq!(got.capture, St::Ready);
    // Foreground input works; background input needs a writable /dev/uinput.
    assert_eq!(got.input, St::Limited);
    assert_eq!(got.uinput_writable, Some(false));

    let with_uinput = session(&LinuxPreflightSnapshot {
        uinput_writable: Some(true),
        ..gnome_x11()
    });
    assert_eq!(with_uinput.input, St::Ready);
    assert_eq!(with_uinput.uinput_writable, Some(true));
}

#[test]
fn a_headless_session_is_unavailable_everywhere() {
    let got = session(&LinuxPreflightSnapshot {
        xdg_session_type: s("tty"),
        dbus_session_bus_present: Some(false),
        ..LinuxPreflightSnapshot::default()
    });
    assert_eq!(got.display_server, Ds::Headless);
    for status in [got.session, got.atspi, got.capture, got.input] {
        assert_eq!(status, St::Unavailable);
    }
}

#[test]
fn each_check_fails_on_its_own_cause() {
    let no_bus = session(&LinuxPreflightSnapshot {
        dbus_session_bus_present: Some(false),
        ..gnome_x11()
    });
    assert_eq!(no_bus.session, St::ActionNeeded);
    assert_eq!(no_bus.atspi, St::Unavailable);
    assert_eq!(no_bus.capture, St::Ready);

    let a11y_off = session(&LinuxPreflightSnapshot {
        a11y_enabled: Some(false),
        ..gnome_x11()
    });
    assert_eq!(a11y_off.session, St::Ready);
    assert_eq!(a11y_off.atspi, St::ActionNeeded);

    let a11y_unknown = session(&LinuxPreflightSnapshot {
        a11y_enabled: None,
        ..gnome_x11()
    });
    assert_eq!(a11y_unknown.atspi, St::Waiting);
    // A driver that answered decides over the bus property.
    let driver_says_atspi = session(&LinuxPreflightSnapshot {
        a11y_enabled: None,
        atspi_ok: Some(true),
        ..gnome_x11()
    });
    assert_eq!(driver_says_atspi.atspi, St::Ready);

    let xvfb = session(&LinuxPreflightSnapshot {
        is_xvfb: Some(true),
        ..gnome_x11()
    });
    assert_eq!(xvfb.capture, St::Limited);

    let bad_runtime_dir = session(&LinuxPreflightSnapshot {
        xdg_runtime_dir_issue: s("XDG_RUNTIME_DIR is unset"),
        ..gnome_x11()
    });
    assert_eq!(bad_runtime_dir.session, St::ActionNeeded);
}

#[test]
fn wayland_sessions_wait_for_the_portal_and_gnome_50_is_limited() {
    let wayland = LinuxPreflightSnapshot {
        xdg_session_type: s("wayland"),
        wayland_display: s("wayland-0"),
        xdg_current_desktop: s("GNOME"),
        dbus_session_bus_present: Some(true),
        a11y_enabled: Some(true),
        gnome_shell_major: Some(48),
        ..LinuxPreflightSnapshot::default()
    };
    let got = session(&wayland);
    assert_eq!(got.display_server, Ds::Wayland);
    assert_eq!(got.session, St::Ready);
    assert_eq!(got.capture, St::Waiting);
    assert_eq!(got.input, St::Waiting);
    assert_eq!(got.uinput_writable, None);

    let xwayland = session(&LinuxPreflightSnapshot {
        display: s(":0"),
        uinput_writable: Some(false),
        ..wayland.clone()
    });
    assert_eq!(xwayland.display_server, Ds::Xwayland);
    assert_eq!(xwayland.capture, St::Waiting);
    assert_eq!(xwayland.input, St::Limited);

    let gnome50 = |winrects: bool| {
        session(&LinuxPreflightSnapshot {
            gnome_shell_major: Some(50),
            gnome_winrects_present: Some(winrects),
            ..wayland.clone()
        })
    };
    let blocked = gnome50(true);
    assert_eq!(blocked.session, St::ActionNeeded);
    assert_eq!(
        (blocked.capture, blocked.input),
        (St::Unavailable, St::Unavailable)
    );
    let limited = gnome50(false);
    assert_eq!(limited.session, St::Ready);
    assert_eq!((limited.capture, limited.input), (St::Limited, St::Limited));
}

#[cfg(target_os = "linux")]
#[test]
fn linux_display_driver_denial_overrides_a_present_x_display() {
    let runtime = tempfile::tempdir().unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(runtime.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut env = vec![
        ("DISPLAY".into(), "localhost:10.0".into()),
        (
            "XDG_RUNTIME_DIR".into(),
            runtime.path().to_string_lossy().into_owned(),
        ),
        (
            "DBUS_SESSION_BUS_ADDRESS".into(),
            "unix:path=/unused".into(),
        ),
    ];
    for mixed in [false, true] {
        if mixed {
            env.push(("WAYLAND_DISPLAY".into(), "wayland-1".into()));
        }
        for x11 in [Some(false), Some(true), None] {
            let status = LinuxPermissionStatus {
                x11,
                wayland_enabled: Some(false),
                atspi: Some(true),
                ..Default::default()
            };
            let diag = probe_linux_preflight_from_env(
                &env,
                None,
                None,
                Some(&status),
                None,
                Some(true),
                None,
                None,
            );
            if x11 == Some(false) {
                assert_eq!(diag.blocking_code, Some("display_unavailable"));
                let checks = diag.linux_session.unwrap();
                assert_eq!(checks.session, St::ActionNeeded);
                assert_eq!(checks.capture, St::Unavailable);
                assert_eq!(checks.input, St::Unavailable);
                assert_eq!(checks.atspi, St::Ready);
                assert!(diag.next_step.unwrap().contains("XAUTHORITY"));
            } else {
                assert!(!diag.has_blocking());
            }
        }
    }
}

#[test]
fn linux_display_mismatch_cannot_show_ready_input_or_capture() {
    let checks = session(&LinuxPreflightSnapshot {
        xdg_session_type: s("wayland"),
        uinput_writable: Some(true),
        ..gnome_x11()
    });
    assert_eq!(checks.session, St::ActionNeeded);
    assert_eq!(checks.capture, St::Unavailable);
    assert_eq!(checks.input, St::Unavailable);
    let step = linux_preflight_next_step("display_unavailable");
    for term in ["unset", "restart", "XAUTHORITY"] {
        assert!(step.contains(term), "{step}");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn linux_display_native_portal_and_atspi_are_independent() {
    use std::os::unix::fs::PermissionsExt;
    let runtime = tempfile::tempdir().unwrap();
    std::fs::set_permissions(runtime.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let env = [
        (
            "XDG_RUNTIME_DIR".into(),
            runtime.path().to_string_lossy().into_owned(),
        ),
        (
            "DBUS_SESSION_BUS_ADDRESS".into(),
            "unix:path=/unused".into(),
        ),
        ("WAYLAND_DISPLAY".into(), "wayland-1".into()),
    ];
    for (portal, expected) in [(None, St::Waiting), (Some(false), St::ActionNeeded)] {
        let status = LinuxPermissionStatus {
            x11: Some(false),
            wayland: Some(true),
            wayland_enabled: Some(true),
            atspi: Some(true),
            portal_capture: portal,
            ..Default::default()
        };
        let diag =
            probe_linux_preflight_from_env(&env, None, None, Some(&status), None, None, None, None);
        assert!(!diag.has_blocking());
        assert_eq!(
            diag.advisory_notes
                .iter()
                .any(|s| s.contains("ScreenCast portal")),
            portal == Some(false)
        );
        let checks = diag.linux_session.unwrap();
        assert_eq!(checks.atspi, St::Ready);
        assert_eq!(checks.capture, expected);
        assert_eq!(checks.input, St::Waiting);
    }
}
