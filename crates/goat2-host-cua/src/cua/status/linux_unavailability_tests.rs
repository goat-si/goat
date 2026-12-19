//! End-to-end preservation of Linux unavailability reasons across `status::answer`,
//! `status::completed_preflight`, `linux_display`, and `linux_session` (`G2-DSK-5` 3c).

use super::*;
use crate::cua::permissions::{
    LinuxPreflightSnapshot, PlatformPreflightDiagnostics, evaluate_linux_preflight,
    linux_preflight_next_step,
};

const ALL_LINUX_BLOCKING_CODES: &[&str] = &[
    "no_display",
    "display_unavailable",
    "dbus_session_unavailable",
    "xdg_runtime_dir_invalid",
    "wayland_session_unsupported",
    "wayland_backend_disabled",
];

#[test]
fn answer_preserves_linux_preflight_next_step_for_driver_unavailable_and_helper_unreachable() {
    for &code in ALL_LINUX_BLOCKING_CODES {
        let expected_step = linux_preflight_next_step(code);
        let preflight = PlatformPreflightDiagnostics {
            blocking_issues: vec![format!("Linux blocked with {code}")],
            blocking_code: Some(code),
            next_step: Some(expected_step.to_owned()),
            ..Default::default()
        };
        for probe in [
            Probe::Failed,
            Probe::HelperUnreachable("helper failed".into()),
            Probe::Answered(serde_json::from_value(json!({"x11": true})).unwrap()),
        ] {
            let meta = StatusMeta {
                enabled: Some(true),
                platform_preflight: Some(preflight.clone()),
                ..Default::default()
            };
            let perms =
                answer_with_meta_for_os(&probe, &HostTcc::NotApplicable, 100, &meta, "linux");
            assert_eq!(
                perms.next_step.as_deref(),
                Some(expected_step),
                "code={code} probe={probe:?} lost Linux preflight next_step"
            );
            assert!(
                perms
                    .diagnostic_reason
                    .as_deref()
                    .is_some_and(|d| d.contains(code)),
                "code={code} probe={probe:?} lost diagnostic reason: {:?}",
                perms.diagnostic_reason
            );
        }
    }

    // Probe::NoDriver keeps the missing-driver guidance instead of blaming a headless session.
    let headless = evaluate_linux_preflight(&LinuxPreflightSnapshot::default());
    let perms = answer_with_meta_for_os(
        &Probe::NoDriver,
        &HostTcc::NotApplicable,
        100,
        &StatusMeta {
            enabled: Some(true),
            platform_preflight: Some(headless),
            ..Default::default()
        },
        "linux",
    );
    assert!(
        perms
            .next_step
            .as_deref()
            .is_some_and(|s| s.contains("no computer use driver")),
        "NoDriver should keep driver-missing guidance: {:?}",
        perms.next_step
    );
}

#[tokio::test]
async fn completed_preflight_preserves_linux_task_failure_diagnostics() {
    let err = tokio::spawn(async {
        panic!("simulated preflight panic");
    })
    .await
    .unwrap_err();
    let diag = completed_preflight("linux", Err(err))
        .expect("Linux preflight task failure must return diagnostics");
    assert_eq!(diag.blocking_code, Some("linux_preflight_failed"));
    assert!(diag.has_blocking());
    assert!(
        diag.blocking_issues
            .iter()
            .any(|msg| msg.contains("Linux desktop preflight did not finish")),
        "{:?}",
        diag.blocking_issues
    );
    assert!(diag.next_step.is_some());
}

#[cfg(target_os = "linux")]
#[test]
fn linux_display_preserves_specific_diagnostic_causes() {
    use crate::cua::permissions::linux_display::local_display;

    let empty_err = local_display(&[]).expect_err("empty env must fail with no_display");
    assert_eq!(empty_err.code, "no_display");
    assert_eq!(empty_err.cause, "no_display");

    let missing_rt = local_display(&[("WAYLAND_DISPLAY".into(), "wayland-0".into())])
        .expect_err("relative WAYLAND_DISPLAY without XDG_RUNTIME_DIR must fail");
    assert_eq!(missing_rt.code, "xdg_runtime_dir_invalid");
    assert_eq!(missing_rt.cause, "xdg_runtime_dir_invalid");

    let dir = tempfile::tempdir().unwrap();
    let wayland_unreachable = local_display(&[
        (
            "XDG_RUNTIME_DIR".into(),
            dir.path().to_string_lossy().into_owned(),
        ),
        ("WAYLAND_DISPLAY".into(), "wayland-nonexistent".into()),
    ])
    .expect_err("missing Wayland socket must fail");
    assert_eq!(wayland_unreachable.code, "display_unavailable");
    assert_eq!(wayland_unreachable.cause, "wayland_socket_unreachable");

    let bad_syntax = local_display(&[("DISPLAY".into(), ":notanumber".into())])
        .expect_err("invalid DISPLAY syntax must fail");
    assert_eq!(bad_syntax.code, "display_unavailable");
    assert_eq!(bad_syntax.cause, "invalid_display_syntax");

    let x11_unreachable = local_display(&[("DISPLAY".into(), ":99999999".into())])
        .expect_err("unreachable X11 display must fail");
    assert_eq!(x11_unreachable.code, "display_unavailable");
    assert_eq!(x11_unreachable.cause, "x11_socket_unreachable");
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn record_linux_display_blocks_session_for_all_linux_blocking_codes() {
    use crate::cua::approvals::AppAnswer;
    use crate::cua::driver::LinuxDesktop;
    use crate::cua::engine::{ApprovalDesk, CuaAppEngine};
    use crate::screen::app_port::AppReadiness;
    use goat2_contracts::{RunId, ThreadId};
    use std::sync::Arc;

    #[derive(Default)]
    struct TestDesk;
    #[async_trait::async_trait]
    impl ApprovalDesk for TestDesk {
        async fn ask(&self, _: &ThreadId, _: &RunId, _: &str) -> Result<(), ()> {
            Ok(())
        }
        async fn answer(&self, _: &ThreadId, _: &RunId, _: &str) -> Option<AppAnswer> {
            None
        }
    }

    for &code in ALL_LINUX_BLOCKING_CODES {
        let engine = CuaAppEngine::new(None, None, Arc::new(TestDesk));
        let desktop = Arc::new(LinuxDesktop {
            display: None,
            env: vec![("DISPLAY".into(), "localhost:10".into())],
        });
        let returned = engine.record_linux_display(
            desktop,
            AppReadiness::NotReady {
                code,
                next_step: linux_preflight_next_step(code),
            },
        );
        assert_eq!(
            returned,
            AppReadiness::NotReady {
                code,
                next_step: linux_preflight_next_step(code),
            }
        );
        let refusal = engine
            .linux_display_refusal()
            .expect("all Linux blocking codes must transition session to Blocked");
        assert_eq!(
            refusal.code(),
            code,
            "blocked Linux session must preserve exact blocking code {code}"
        );
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn linux_display_a_joiner_never_inherits_another_displays_answer() {
    use super::super::driver::LinuxDesktop;
    use std::sync::Arc;

    let desktop = |display: &str| {
        Arc::new(LinuxDesktop {
            display: None,
            env: vec![("DISPLAY".into(), display.to_owned())],
        })
    };
    let first = desktop("localhost:10");
    let second = desktop("localhost:11");
    let slot = ProbeSlot::new();
    let (release, held) = tokio::sync::oneshot::channel();
    let peek = driver_check(&slot, ProbeWait::Peek, false, move || async move {
        let answer = Probe::Answered(serde_json::from_value(json!({"x11": true})).unwrap());
        held.await.unwrap();
        LaunchProbe {
            answer,
            desktop: Some(first),
        }
    })
    .await;
    assert!(matches!(peek, Probe::Pending { .. }));
    let join = second
        .clone()
        .scope(driver_check(&slot, ProbeWait::Full, false, || async {
            panic!("the same launch slot must stay single-owner")
        }));
    tokio::pin!(join);
    assert!(futures_util::poll!(&mut join).is_pending());
    release.send(()).unwrap();
    assert!(matches!(join.await, Probe::Failed));
    assert_eq!(slot.started_probes(), 1);

    let answer = second
        .clone()
        .scope(driver_check(
            &slot,
            ProbeWait::Full,
            false,
            move || async move {
                LaunchProbe {
                    answer: Probe::Answered(serde_json::from_value(json!({"x11": true})).unwrap()),
                    desktop: Some(second),
                }
            },
        ))
        .await;
    assert!(matches!(answer, Probe::Answered(_)));
}
