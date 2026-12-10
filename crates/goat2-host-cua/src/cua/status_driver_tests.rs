//! Settings > Computer use without a driver yet (#4145 follow-up): a host that can install the
//! pinned driver itself says so and offers the install; only a host that cannot keeps the old
//! "no driver" answer. Driver state and the Linux session checks travel with every answer.

use goat2_contracts::{
    ComputerUseDisplayServer, ComputerUseDriverState, ComputerUseLinuxSession,
    ComputerUseProbeStatus, ComputerUseReadiness,
};

use super::super::driver_setup::DriverMissingCause;
use super::super::permissions::PlatformPreflightDiagnostics;
use super::*;

fn x11_session() -> ComputerUseLinuxSession {
    ComputerUseLinuxSession {
        display_server: ComputerUseDisplayServer::X11,
        session: ComputerUseProbeStatus::Ready,
        atspi: ComputerUseProbeStatus::Ready,
        capture: ComputerUseProbeStatus::Ready,
        input: ComputerUseProbeStatus::Limited,
        uinput_writable: Some(false),
    }
}

fn meta(cause: Option<DriverMissingCause>) -> StatusMeta {
    StatusMeta {
        enabled: Some(true),
        driver_missing: cause,
        platform_preflight: Some(PlatformPreflightDiagnostics {
            linux_session: Some(x11_session()),
            ..Default::default()
        }),
        ..Default::default()
    }
}

#[test]
fn an_installable_linux_host_offers_the_install_and_never_claims_the_build_has_no_driver() {
    for os in ["linux", "windows"] {
        let p = answer_with_meta_for_os(
            &Probe::NoDriver,
            &HostTcc::NotApplicable,
            1,
            &meta(Some(DriverMissingCause::NotInstalled)),
            os,
        );
        assert_eq!(p.state, ComputerUseReadiness::DriverUnavailable, "{os}");
        assert_eq!(
            p.driver_state,
            Some(ComputerUseDriverState::NotInstalled),
            "{os}"
        );
        let step = p.next_step.as_deref().unwrap();
        assert!(!step.contains("has no computer use driver"), "{os}: {step}");
        assert!(step.contains("Install driver"), "{os}: {step}");
        assert!(
            step.contains("does not turn computer use on"),
            "{os}: {step}"
        );
        serde_json::to_value(&p).expect("contract accepts the answer");
    }
}

#[test]
fn a_host_that_cannot_install_keeps_the_no_driver_answer_as_missing() {
    for cause in [
        None,
        Some(DriverMissingCause::Unknown),
        Some(DriverMissingCause::BundledDriverIncomplete),
        Some(DriverMissingCause::UnsupportedPlatform),
    ] {
        let p = answer_with_meta_for_os(
            &Probe::NoDriver,
            &HostTcc::NotApplicable,
            1,
            &meta(cause),
            "linux",
        );
        assert_eq!(
            p.driver_state,
            Some(ComputerUseDriverState::Missing),
            "{cause:?}"
        );
        assert!(
            !p.next_step.as_deref().unwrap().contains("Install driver"),
            "{cause:?}"
        );
    }
}

#[test]
fn an_answering_driver_reads_as_installed() {
    let status: PermissionStatus = serde_json::from_value(serde_json::json!({
        "accessibility": true,
        "screen_recording": true,
        "source": {"embedded": true, "attribution": "host", "pid": 900, "responsible_pid": 900}
    }))
    .unwrap();
    for probe in [Probe::Answered(status), Probe::Failed] {
        let p = answer_with_meta_for_os(&probe, &HostTcc::NotApplicable, 1, &meta(None), "linux");
        assert_eq!(p.driver_state, Some(ComputerUseDriverState::Installed));
    }
}

#[test]
fn linux_session_checks_travel_with_the_answer_before_any_driver_is_installed() {
    let p = answer_with_meta_for_os(
        &Probe::NoDriver,
        &HostTcc::NotApplicable,
        1,
        &meta(Some(DriverMissingCause::NotInstalled)),
        "linux",
    );
    assert_eq!(p.linux_session, Some(x11_session()));
    // Only Linux reports them.
    let w = answer_with_meta_for_os(
        &Probe::NoDriver,
        &HostTcc::NotApplicable,
        1,
        &meta(Some(DriverMissingCause::NotInstalled)),
        "windows",
    );
    assert_eq!(w.linux_session, None);
}
