use super::*;

/// The answer for one probe (pure, so every state is tested without a driver).
pub fn answer(probe: &Probe, host: &HostTcc, checked_at: u64) -> ComputerUsePermissions {
    answer_with_meta(probe, host, checked_at, &StatusMeta::default())
}

/// Like [answer], populating additive helper and toggle fields from `meta`.
pub fn answer_with_meta(
    probe: &Probe,
    host: &HostTcc,
    checked_at: u64,
    meta: &StatusMeta,
) -> ComputerUsePermissions {
    answer_with_meta_for_os(probe, host, checked_at, meta, std::env::consts::OS)
}

/// Like [answer_with_meta], parameterized by target OS (`"macos"` / `"windows"` / `"linux"`) for
/// deterministic cross-OS status tests (`WL-303`).
pub fn answer_with_meta_for_os(
    probe: &Probe,
    host: &HostTcc,
    checked_at: u64,
    meta: &StatusMeta,
    os: &str,
) -> ComputerUsePermissions {
    use ComputerUseGrant::{Granted, Missing, Undetermined};
    // Through the helper the grants, and so the name a person looks for, are the helper's.
    let app = match probe {
        Probe::Answered(PermissionStatus {
            helper: Some(helper),
            ..
        }) => super::super::driver::helper_display_name(&helper.bundle_id),
        _ => meta
            .helper
            .as_ref()
            .map(|h| h.display_name())
            .unwrap_or_else(|| app_name(host)),
    };
    let grant_for = |status: &PermissionStatus, explicit: Option<bool>, value: bool| match explicit
    {
        Some(true) => Granted,
        Some(false) => Missing,
        None if status.is_non_macos_platform() => Undetermined,
        None => {
            if value {
                Granted
            } else {
                Missing
            }
        }
    };
    let (mut state, accessibility, screen_recording, mut next_step) = match probe {
        Probe::NoDriver
            if meta.driver_missing
                == Some(super::super::driver_setup::DriverMissingCause::NotInstalled) =>
        {
            (
                ComputerUseReadiness::DriverUnavailable,
                Undetermined,
                Undetermined,
                Some(DRIVER_NOT_INSTALLED_NEXT_STEP.to_owned()),
            )
        }
        Probe::NoDriver => (
            ComputerUseReadiness::DriverUnavailable,
            Undetermined,
            Undetermined,
            Some(format!(
                "This build of {app} has no computer use driver. Install a build of {app} that includes computer use, then check again."
            )),
        ),
        Probe::HelperUnreachable(_) => (
            ComputerUseReadiness::HelperUnreachable,
            Undetermined,
            Undetermined,
            Some(format!(
                "Helper did not answer. Quit and reopen {app}, then check again."
            )),
        ),
        // Still running past the soft deadline: nothing was read yet, so no grant is shown and
        // nobody is sent to re-grant or relaunch anything.
        Probe::Pending { through_helper, .. } => (
            if *through_helper {
                ComputerUseReadiness::HelperUnreachable
            } else {
                ComputerUseReadiness::DriverUnavailable
            },
            Undetermined,
            Undetermined,
            Some(format!(
                "{app} is still checking computer use permissions. Check again in a moment."
            )),
        ),
        Probe::Failed => (
            ComputerUseReadiness::DriverUnavailable,
            Undetermined,
            Undetermined,
            Some(format!(
                "The computer use driver in {app} did not answer. Quit and reopen {app}, then check again."
            )),
        ),
        Probe::Answered(_) if matches!(host, HostTcc::UnlinkedBundle { .. }) => (
            ComputerUseReadiness::IdentityUnverified,
            Undetermined,
            Undetermined,
            Some(format!(
                "{app} was updated or moved on disk while running. Quit and reopen {app} to restore Computer Use permissions."
            )),
        ),
        Probe::Answered(status)
            if *host != HostTcc::NotApplicable && !status.host_attributed(host) =>
        {
            (
                ComputerUseReadiness::IdentityUnverified,
                Undetermined,
                Undetermined,
                Some(format!(
                    "Computer use is not running under {app}, so its permissions cannot be checked. Open {app} itself (not from a terminal or another app), then check again."
                )),
            )
        }
        Probe::Answered(status) => {
            let missing = status.missing();
            let state = if missing.is_empty() {
                ComputerUseReadiness::Ready
            } else {
                ComputerUseReadiness::PermissionMissing
            };
            let next_step = (!missing.is_empty()).then(|| {
                let mut steps = grant_steps_for_os(&missing, app, os);
                // Through the helper no restart is needed: every check starts a fresh helper and
                // the host restarts the driver once the grants arrive (G36).
                if status.helper.is_some() {
                    steps.retain(|step| !step.starts_with("Quit and reopen"));
                }
                steps.push("Then check again.".into());
                steps.join(" ")
            });
            (
                state,
                grant_for(status, status.accessibility_grant, status.accessibility),
                grant_for(
                    status,
                    status.screen_recording_grant,
                    status.screen_recording,
                ),
                next_step,
            )
        }
    };
    let secure_desktop = meta.secure_desktop
        || meta
            .platform_preflight
            .as_ref()
            .is_some_and(|preflight| preflight.secure_desktop);
    if let Some(preflight) = meta.platform_preflight.as_ref()
        && preflight.has_blocking()
        && (state == ComputerUseReadiness::Ready
            || (matches!(
                state,
                ComputerUseReadiness::DriverUnavailable | ComputerUseReadiness::HelperUnreachable
            ) && !matches!(probe, Probe::NoDriver | Probe::Pending { .. })))
    {
        if state == ComputerUseReadiness::Ready {
            state = ComputerUseReadiness::DriverUnavailable;
        }
        if let Some(step) = preflight.next_step.clone() {
            next_step = Some(step);
        }
    } else if secure_desktop && state == ComputerUseReadiness::Ready {
        state = ComputerUseReadiness::DriverUnavailable;
        if next_step.is_none() {
            next_step = Some(
                "Unlock the Windows screen or dismiss the Windows security prompt, then check again."
                    .to_owned(),
            );
        }
    }
    let uses_helper = meta.helper.is_some()
        || matches!(
            probe,
            Probe::Answered(PermissionStatus {
                helper: Some(_),
                ..
            })
        );
    let helper_source = meta.helper.as_ref().map(|h| h.source.to_contract());
    let helper_path = meta
        .helper
        .as_ref()
        .and_then(|h| clean_wire_line(&h.app.to_string_lossy(), 4096));
    let show_in_finder_path = helper_path.clone().or_else(|| {
        meta.host_app_path
            .as_ref()
            .and_then(|p| clean_wire_line(&p.to_string_lossy(), 4096))
    });
    // WL-108 / WL-210: Screen Recording restart requirement is strictly macOS TCC behavior.
    let needs_restart = if meta.enabled.is_some() || meta.helper.is_some() {
        Some(
            os == "macos"
                && !uses_helper
                && matches!(
                    probe,
                    Probe::Answered(status)
                        if (*host == HostTcc::NotApplicable || status.host_attributed(host))
                            && !status.is_non_macos_platform()
                            && !status.screen_recording
                ),
        )
    } else {
        None
    };
    let probe_diagnostic = match probe {
        Probe::HelperUnreachable(reason) => Some(reason.clone()),
        Probe::Pending { reason, .. } => Some(reason.clone()),
        Probe::Answered(status)
            if os == "macos"
                && (*host == HostTcc::NotApplicable || status.host_attributed(host))
                && status.input_monitoring == Some(false) =>
        {
            Some(super::super::permissions::input_monitoring_warning(app))
        }
        _ => None,
    };
    let combined_diagnostic = match (
        meta.diagnostic_reason.as_deref(),
        probe_diagnostic.as_deref(),
    ) {
        (Some(meta_note), Some(probe_note)) => Some(format!("{meta_note}; {probe_note}")),
        (Some(meta_note), None) => Some(meta_note.to_owned()),
        (None, Some(probe_note)) => Some(probe_note.to_owned()),
        (None, None) => None,
    };
    let auto_note = if os == "macos" {
        match probe {
            Probe::Answered(status) => status
                .automation
                .as_ref()
                .and_then(|a| a.diagnostic_note(app)),
            _ => None,
        }
    } else {
        None
    };
    let combined_diagnostic = match (combined_diagnostic, auto_note) {
        (Some(a), Some(b)) => Some(format!("{a}; {b}")),
        (a, b) => a.or(b),
    };
    let platform_note = meta
        .platform_preflight
        .as_ref()
        .and_then(super::super::permissions::PlatformPreflightDiagnostics::diagnostic_note)
        .or_else(|| {
            secure_desktop.then(|| {
                "Windows secure desktop / lock screen active; computer use is paused until Default desktop returns."
                    .to_owned()
            })
        });
    let combined_diagnostic = match (combined_diagnostic, platform_note) {
        (Some(a), Some(b)) => Some(format!("{a}; {b}")),
        (a, b) => a.or(b),
    };
    let diagnostic_reason = combined_diagnostic
        .as_deref()
        .and_then(|s| clean_wire_line(s, 1024));

    ComputerUsePermissions {
        grantee: grantee(probe, host, meta.helper.as_ref()),
        platform: platform_for_os(os),
        state,
        accessibility,
        screen_recording,
        next_step,
        panes: panes_for_os(os),
        checked_at,
        enabled: meta.enabled,
        helper_source,
        helper_path,
        show_in_finder_path,
        needs_restart,
        diagnostic_reason,
        driver_state: Some(driver_state(probe, meta.driver_missing)),
        linux_session: (os == "linux")
            .then(|| {
                meta.platform_preflight
                    .as_ref()
                    .and_then(|p| p.linux_session.clone())
            })
            .flatten(),
    }
}

/// The next step of a host with no driver yet that can install the pinned one itself.
pub const DRIVER_NOT_INSTALLED_NEXT_STEP: &str = "The computer use driver is not installed on this host yet. Select Install driver in Settings > Computer use (or run `goat2 computer-use install-driver` on this host), then check again. Installing it does not turn computer use on.";

/// `driverState`: any probe that reached a driver or helper means one is installed; with none,
/// only a [super::super::driver_setup::DriverMissingCause::NotInstalled] host can install it here.
pub(super) fn driver_state(
    probe: &Probe,
    missing: Option<super::super::driver_setup::DriverMissingCause>,
) -> goat2_contracts::ComputerUseDriverState {
    use goat2_contracts::ComputerUseDriverState as S;
    match probe {
        Probe::NoDriver
            if missing == Some(super::super::driver_setup::DriverMissingCause::NotInstalled) =>
        {
            S::NotInstalled
        }
        Probe::NoDriver => S::Missing,
        Probe::HelperUnreachable(_)
        | Probe::Pending { .. }
        | Probe::Failed
        | Probe::Answered(_) => S::Installed,
    }
}

/// The app whose grants the answer reports (C5-44 `grantee`): through the helper the helper
/// (G36, `DF-507`), else the GOAT app the host runs in; absent when the host cannot name it.
pub(super) fn grantee(
    probe: &Probe,
    host: &HostTcc,
    meta_helper: Option<&HelperApp>,
) -> Option<goat2_contracts::computer_use_permissions::ComputerUseGrantee> {
    if matches!(probe, Probe::Answered(_))
        && *host != HostTcc::NotApplicable
        && !status_attributed(probe, host)
    {
        return None;
    }
    match probe {
        // Named only for a host that is a GOAT app itself (grantee light check P3): from a
        // terminal the answer is identity_unverified and names no app.
        Probe::Answered(PermissionStatus {
            helper: Some(helper),
            ..
        }) if host.is_goat_app() && status_attributed(probe, host) => Some(
            goat2_contracts::computer_use_permissions::ComputerUseGrantee {
                bundle_id: helper.bundle_id.clone(),
                name: super::super::driver::helper_display_name(&helper.bundle_id).to_owned(),
            },
        ),
        Probe::NoDriver | Probe::HelperUnreachable(_) | Probe::Pending { .. } | Probe::Failed
            if host.is_goat_app()
                && meta_helper.is_some_and(|h| {
                    super::super::driver::HELPER_BUNDLE_IDS.contains(&h.bundle_id.as_str())
                }) =>
        {
            let helper = meta_helper?;
            Some(
                goat2_contracts::computer_use_permissions::ComputerUseGrantee {
                    bundle_id: helper.bundle_id.clone(),
                    name: helper.display_name().to_owned(),
                },
            )
        }
        _ => match host {
            HostTcc::Responsible {
                bundle_id: Some(id),
                ..
            } if host.is_goat_app() => Some(
                goat2_contracts::computer_use_permissions::ComputerUseGrantee {
                    bundle_id: id.clone(),
                    name: app_name(host).to_owned(),
                },
            ),
            _ => None,
        },
    }
}

/// Whether the probe's grants are provably the reported app's (H3b review P3-2: an
/// identity_unverified answer names no grantee).
pub(super) fn status_attributed(probe: &Probe, host: &HostTcc) -> bool {
    matches!(probe, Probe::Answered(status) if status.host_attributed(host))
}
