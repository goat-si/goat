//! Computer use and desktop app commands, handoff take over and code join errors.

use super::*;

/// C5-47: list the always-allowed desktop apps of `thread_id` (reserved read, boxed off the
/// command dispatcher stack).
pub(super) async fn list_computer_use_apps(host: &Host, thread_id: ThreadId) -> CommandReply {
    let Some(desk) = host.cua_desk().cloned() else {
        return Err(command_error(
            Reason::NotAvailable,
            "computer use apps are not available on this host",
        ));
    };
    let tid = thread_id.clone();
    let apps = tokio::task::spawn_blocking(move || desk.always_allowed_apps(&tid))
        .await
        .map_err(|_| command_error(Reason::Internal, "could not read computer use apps"))?
        .map_err(|err| match err {
            crate::cua::desk::DeskError::NotFound => command_error(
                Reason::ThreadNotFound,
                format!("thread {thread_id} not found"),
            ),
            crate::cua::desk::DeskError::Unavailable => command_error(
                Reason::NotAvailable,
                "computer use apps are not available on this host",
            ),
            crate::cua::desk::DeskError::Conflict | crate::cua::desk::DeskError::Store(_) => {
                command_error(Reason::Internal, "could not read computer use apps")
            }
        })?;
    Ok(CommandValue {
        computer_use_apps: Some(Box::new(goat2_contracts::ComputerUseApps {
            thread_id,
            apps: apps
                .into_iter()
                .map(|app| goat2_contracts::ComputerUseApp { app })
                .collect(),
        })),
        ..CommandValue::default()
    })
}

/// C5-47: revoke an always-allowed desktop app of `thread_id` (keyed UI-only write, idempotent on
/// absent grants, boxed off the `execute_2` stack).
pub(super) async fn revoke_computer_use_app(
    host: &Host,
    thread_id: ThreadId,
    app: String,
) -> Executed {
    let Some(desk) = host.cua_desk().cloned() else {
        return Err(Refused::passing(
            Reason::NotAvailable,
            "computer use apps are not available on this host",
        ));
    };
    let tid = thread_id.clone();
    let apps = tokio::task::spawn_blocking(move || desk.revoke(&tid, &app))
        .await
        .map_err(|_| Refused::passing(Reason::Internal, "could not revoke computer use app"))?
        .map_err(|err| match err {
            crate::cua::desk::DeskError::NotFound => Refused::passing(
                Reason::ThreadNotFound,
                format!("thread {thread_id} not found"),
            ),
            crate::cua::desk::DeskError::Unavailable => Refused::passing(
                Reason::NotAvailable,
                "computer use apps are not available on this host",
            ),
            crate::cua::desk::DeskError::Conflict => Refused {
                error: CommandError {
                    code: goat2_contracts::AgentSurfaceErrorCode::Conflict,
                    reason: "conflict".to_owned(),
                    message: "thread changed while revoking computer use app; retry".to_owned(),
                    retryable: true,
                    details: None,
                },
                passing: true,
                reconcile_fork: false,
            },
            crate::cua::desk::DeskError::Store(_) => {
                Refused::passing(Reason::Internal, "could not revoke computer use app")
            }
        })?;
    Ok(CommandValue {
        computer_use_apps: Some(Box::new(goat2_contracts::ComputerUseApps {
            thread_id,
            apps: apps
                .into_iter()
                .map(|app| goat2_contracts::ComputerUseApp { app })
                .collect(),
        })),
        ..CommandValue::default()
    })
}

/// G37: zero-TCC-prompt desktop apps & visible windows listing for the composer `@` picker
/// (reserved read, boxed off the command dispatcher stack).
pub(super) async fn list_desktop_apps(host: &Host, thread_id: Option<ThreadId>) -> CommandReply {
    if !host.serves_desktop_apps() {
        return Err(command_error(
            Reason::NotAvailable,
            "desktop apps listing is not available on this host",
        ));
    }
    let desk = host.cua_desk().cloned();
    let provider = host.desktop_apps_provider().cloned();
    let settings = host.inner.settings.get();
    let computer_use_disabled_by_setting = !settings.computer_use_enabled
        || settings
            .disabled_built_in_skills
            .iter()
            .any(|s| s == "computer-use");
    let has_app_engine = host.inner.opts.app_engine.is_some();
    let computer_use_enabled = has_app_engine && !computer_use_disabled_by_setting;
    #[cfg(target_os = "macos")]
    let provider = if provider.is_none() {
        crate::cua::desktop_apps::packaged_provider(&host.inner.opts.data_dir, computer_use_enabled)
            .await
    } else {
        provider
    };
    let home_dir = host.inner.opts.skills_home_dir.clone();
    let assets = host.inner.files.assets().clone();

    let listing = tokio::task::spawn_blocking(move || {
        let always_allowed = match (&desk, &thread_id) {
            (Some(d), Some(tid)) => d.always_allowed_apps(tid).unwrap_or_default(),
            _ => Vec::new(),
        };
        let ctx = crate::cua::desktop_apps::ListDesktopAppsContext {
            thread_id,
            always_allowed_apps: &always_allowed,
            computer_use_enabled,
            computer_use_disabled_by_setting,
            has_app_engine,
            home_dir: home_dir.as_deref(),
        };
        let mut listing = crate::cua::desktop_apps::list_desktop_apps(&ctx, provider.as_deref());
        crate::cua::desktop_apps::enrich_desktop_app_icons(&mut listing.apps, &assets);
        listing
    })
    .await
    .map_err(|_| command_error(Reason::Internal, "could not list desktop apps"))?;

    Ok(CommandValue {
        desktop_apps: Some(Box::new(listing)),
        ..CommandValue::default()
    })
}

/// Lane CM-5: resolves a native desktop app icon (`.app` path, bundle/app id, or display name)
/// without triggering OS permission prompts, caches bounded 64x64 PNGs under
/// `<dataDir>/cache/native-app-icons/`, and mints a `/api/assets/{token}/native-app-icon.png` URL.
pub(super) async fn native_app_icon_url(
    host: &Host,
    app: goat2_contracts::NativeAppIconRef,
) -> CommandReply {
    let assets = host.inner.files.assets().clone();
    let provider = host.desktop_apps_provider().cloned();
    let home_dir = host.inner.opts.skills_home_dir.clone();

    let minted = tokio::task::spawn_blocking(move || {
        let bundle_path = crate::cua::desktop_apps::find_app_bundle_path(
            &app,
            home_dir.as_deref(),
            provider.as_deref(),
        )
        .ok_or(crate::assets::AssetError::NotFound)?;
        assets.mint_native_app_icon_for_bundle(&bundle_path, true)
    })
    .await
    .map_err(|_| command_error(Reason::Internal, "native app icon lookup did not finish"))?;

    match minted {
        Ok(url) => Ok(CommandValue {
            asset_url: Some(Box::new(url)),
            ..CommandValue::default()
        }),
        Err(crate::assets::AssetError::Outside | crate::assets::AssetError::InvalidId) => Err(
            command_error(Reason::InvalidRequest, "invalid native app bundle path"),
        ),
        Err(crate::assets::AssetError::NotFound) => Err(command_error(
            Reason::AttachmentNotFound,
            "native app icon was not found",
        )),
        Err(_) => Err(command_error(
            Reason::Internal,
            "could not resolve native app icon",
        )),
    }
}

pub(super) async fn surface_icon_url(host: &Host, icon_hash: String) -> CommandReply {
    let assets = host.inner.files.assets().clone();
    let minted = tokio::task::spawn_blocking(move || assets.mint_surface_icon(&icon_hash))
        .await
        .map_err(|_| command_error(Reason::Internal, "surface icon lookup did not finish"))?;
    match minted {
        Ok(url) => Ok(CommandValue {
            asset_url: Some(Box::new(url)),
            ..CommandValue::default()
        }),
        Err(crate::assets::AssetError::InvalidId) => Err(command_error(
            Reason::InvalidRequest,
            "invalid surface icon hash",
        )),
        Err(crate::assets::AssetError::NotFound) => Err(command_error(
            Reason::AttachmentNotFound,
            "surface icon was not found",
        )),
        Err(_) => Err(command_error(
            Reason::Internal,
            "could not resolve surface icon",
        )),
    }
}

/// `handoff_take_over`: validates the thread, open request, and `Handoff` kind (failing closed),
/// yields any active agent screen/cursor/device automation for the thread while keeping the open
/// handoff request open until the person resolves it, and returns the structured takeover result.
pub(super) async fn handoff_take_over(
    host: &Host,
    thread_id: &goat2_contracts::ThreadId,
    request_id: &goat2_contracts::RequestId,
) -> CommandReply {
    let target = {
        let fold = host.inner.store.fold(thread_id).ok_or_else(|| {
            command_error(
                Reason::ThreadNotFound,
                format!("thread {thread_id} not found"),
            )
        })?;
        let request = fold
            .open_requests
            .iter()
            .find(|q| q.request_id == *request_id)
            .ok_or_else(|| command_error(Reason::RequestNotFound, "request is not open"))?;
        if request.kind != goat2_contracts::RequestKind::Handoff {
            return Err(command_error(
                Reason::InvalidRequest,
                "only a handoff request can be taken over",
            ));
        }
        request.handoff.as_ref().map(|h| h.target.clone())
    };
    // Cancel any in-flight screen cell and hide active browser/desktop cursor phases for the
    // thread so the person takes clean control without triggering a host-wide emergency stop.
    host.inner.screen.supervisor().cancel(thread_id.as_str());
    if let Some(engine) = host.inner.opts.app_engine.as_ref() {
        engine.clear_thread_cursors(thread_id.as_str());
    }
    if matches!(
        target.as_ref(),
        Some(goat2_contracts::HandoffTarget::Known(
            goat2_contracts::HandoffTargetKnown::Phone { .. }
        ))
    ) || matches!(
        target.as_ref(),
        Some(goat2_contracts::HandoffTarget::Unknown(u)) if u.kind() == "device"
    ) {
        host.inner
            .screen
            .devices()
            .release_thread(thread_id.as_str())
            .await;
    }
    Ok(CommandValue {
        handoff_take_over: Some(Box::new(goat2_contracts::HandoffTakeOverResult {
            request_id: request_id.clone(),
            target,
            taken_over: true,
        })),
        ..CommandValue::default()
    })
}

impl Host {
    /// Whether a host-wide computer-use emergency stop is currently active.
    pub fn is_computer_use_emergency_stopped(&self) -> bool {
        self.inner
            .screen
            .computer_use_state()
            .borrow()
            .emergency_stopped
            || self
                .inner
                .opts
                .app_engine
                .as_ref()
                .is_some_and(|engine| engine.control_state().emergency_stopped)
    }

    /// Notifies the computer-use engine of OS session lock/unlock transitions.
    pub async fn on_computer_use_session_lock(&self, locked: bool, reasons: &[String]) {
        if let Some(engine) = self.inner.opts.app_engine.as_ref() {
            engine.on_session_lock(locked, reasons).await;
        }
    }

    /// Invalidates any cached computer-use readiness answer so the next check probes live.
    pub fn invalidate_computer_use_readiness(&self) {
        if let Some(engine) = self.inner.opts.app_engine.as_ref() {
            engine.invalidate_readiness();
        }
    }

    /// A person clicked Allow in Settings: the resolved computer use helper raises macOS's
    /// prompts for its own missing grants, which also adds its switch to System Settings. Only
    /// macOS prompts; the readiness cache is dropped so the next check reads the new grants.
    pub async fn request_computer_use_permissions(
        &self,
    ) -> crate::cua::permission_request::PermissionRequestOutcome {
        use crate::cua::permission_request::{
            PermissionRequestOutcome, request_helper_permissions,
        };
        if std::env::consts::OS != "macos" || !crate::cua::status::serves() {
            return PermissionRequestOutcome::Unsupported;
        }
        let data_dir = &self.inner.opts.data_dir;
        let busy = crate::cua::driver::is_helper_busy();
        let (launch, _) = crate::cua::status::resolve_launch_for(data_dir, busy).await;
        let host_exe = std::env::current_exe().ok();
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        let outcome =
            request_helper_permissions(launch.as_ref(), host_exe.as_deref(), data_dir, deadline)
                .await;
        self.invalidate_computer_use_readiness();
        outcome
    }

    /// Live computer-use activity and safety state snapshot.
    pub fn cua_activity_state(&self) -> crate::screen::app_port::CuaActivityState {
        if let Some(engine) = self.inner.opts.app_engine.as_ref() {
            let mut state = engine.cua_activity_state();
            if state.audit_error.is_none() {
                state.audit_error = self.cua_desk().and_then(|desk| desk.audit_error_code());
            }
            return state;
        }
        let emergency_stopped = self
            .inner
            .screen
            .computer_use_state()
            .borrow()
            .emergency_stopped;
        crate::screen::app_port::CuaActivityState {
            active: false,
            emergency_stopped,
            session_locked: false,
            escape_tap_available: false,
            audit_error: self.cua_desk().and_then(|desk| desk.audit_error_code()),
        }
    }

    /// Subscribes to live computer-use activity and safety state transitions.
    pub fn watch_cua_activity(
        &self,
    ) -> Option<tokio::sync::watch::Receiver<crate::screen::app_port::CuaActivityState>> {
        self.inner
            .opts
            .app_engine
            .as_ref()
            .and_then(|engine| engine.watch_cua_activity())
    }

    /// Probes live computer-use permissions through the cryptographically verified helper/driver
    /// and syncs the probed Input Monitoring status back into the engine's live activity state.
    pub async fn read_computer_use_permissions(&self) -> goat2_contracts::ComputerUsePermissions {
        let enabled = self.inner.settings.get().computer_use_enabled;
        let busy = crate::cua::driver::is_helper_busy();
        let (launch, diagnostic) =
            crate::cua::status::resolve_launch_for(&self.inner.opts.data_dir, busy).await;
        // A host that can install the pinned driver itself shows Install driver and its own next
        // step; the resolver's lookup note (cache paths, the CLI command) would only repeat it.
        let diagnostic = if launch.is_none()
            && crate::cua::driver_setup::DriverMissingCause::for_this_host(true)
                == crate::cua::driver_setup::DriverMissingCause::NotInstalled
        {
            None
        } else {
            diagnostic
        };
        let audit_diagnostic = self.cua_desk().and_then(|desk| desk.audit_diagnostic());
        let diagnostic = match (audit_diagnostic, diagnostic) {
            (Some(audit), Some(helper)) => Some(format!("{audit}; {helper}")),
            (a, b) => a.or(b),
        };
        let has_helper = launch.as_ref().is_some_and(|l| l.helper.is_some());
        // Settings never blocks on a stuck permission read: past the soft deadline it answers
        // that the check is still running, and the next check reuses that same check.
        let probed = crate::cua::status::read_for_settings(launch, enabled, diagnostic).await;
        // A check still running read no Input Monitoring answer: keep the tap state it had.
        if let Some(engine) = self.inner.opts.app_engine.as_ref()
            && !probed.check_pending
        {
            engine.update_escape_tap_available(has_helper && probed.input_monitoring == Some(true));
        }
        let mut perms = probed.permissions;
        if probed.secure_desktop && perms.diagnostic_reason.is_none() {
            perms.diagnostic_reason = Some(
                "Windows secure desktop / lock screen active; computer use is paused until the Default desktop returns."
                    .to_owned(),
            );
        }
        // Never waits on the permission check read above, whose own pending state it never repeats (#5726).
        let app = self.screen_app_snapshot(&ThreadId::new("_host")).await;
        perms.diagnostic_reason = perms.diagnostic_reason.or(app.settings_diagnostic());
        perms
    }

    /// Structured diagnostic explaining why `screen.app()` is or is not available on this host.
    pub async fn screen_app_diagnostic(
        &self,
        thread: &ThreadId,
    ) -> crate::screen::app_port::AppAvailabilityDiagnostic {
        self.screen_app_availability(thread, false).await
    }

    /// Like [Self::screen_app_diagnostic], but never waits on a permission check that has not
    /// answered (it reads as pending): the entry beside a finished `screen.run` cell and in the
    /// Settings answer ([crate::screen::app_port::AppEngine::availability_snapshot]).
    pub async fn screen_app_snapshot(
        &self,
        thread: &ThreadId,
    ) -> crate::screen::app_port::AppAvailabilityDiagnostic {
        self.screen_app_availability(thread, true).await
    }

    async fn screen_app_availability(
        &self,
        thread: &ThreadId,
        snapshot: bool,
    ) -> crate::screen::app_port::AppAvailabilityDiagnostic {
        let settings = self.inner.settings.get();
        if !settings.computer_use_enabled {
            return crate::screen::app_port::AppAvailabilityDiagnostic {
                available: false,
                reason: crate::screen::app_port::AppAvailabilityReason::DisabledInSettings,
                code: "computer_use_disabled".to_owned(),
                message: crate::cua::engine::COMPUTER_USE_DISABLED_MESSAGE.to_owned(),
                next_step: Some(crate::cua::engine::COMPUTER_USE_DISABLED_NEXT_STEP.to_owned()),
            };
        }
        let Some(engine) = self.inner.opts.app_engine.as_ref() else {
            let state = self.inner.screen.computer_use_state().borrow().clone();
            if state.emergency_stopped {
                return crate::screen::app_port::AppAvailabilityDiagnostic {
                    available: false,
                    reason: crate::screen::app_port::AppAvailabilityReason::EmergencyStopped,
                    code: "computer_use_emergency_stopped".to_owned(),
                    message: state.reason.unwrap_or_else(|| {
                        crate::cua::leases::EMERGENCY_STOP_ESC_REASON.to_owned()
                    }),
                    next_step: Some(
                        "Resume computer use explicitly before making a new request.".to_owned(),
                    ),
                };
            }
            return crate::screen::app_port::AppAvailabilityDiagnostic {
                available: false,
                reason: crate::screen::app_port::AppAvailabilityReason::DriverUnavailable,
                code: "computer_use_driver_missing".to_owned(),
                message: "No desktop app engine is configured on this host.".to_owned(),
                next_step: Some(
                    "Install a GOAT 2 build that includes computer use, then try again.".to_owned(),
                ),
            };
        };
        if snapshot {
            engine.availability_snapshot(thread).await
        } else {
            engine.availability_diagnostic(thread).await
        }
    }
}

/// Settings > Computer use > Install driver: installs (or verifies again) the pinned, SHA-256
/// verified driver into this host's data dir, the same step as `goat2 computer-use install-driver`
/// here. It never turns computer use on and never grants an OS permission. A keyed write for UI
/// clients only (phones refuse it as local-UI-only; agents have no tool for it); another machine
/// reaches it over Pen 2 with thread-control trust there. One install at a time per host.
pub(super) async fn install_computer_use_driver(host: &Host) -> Executed {
    static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _turn = ONE_AT_A_TIME.lock().await;
    let host_exe = std::env::current_exe().ok();
    let system = crate::cua::provision::SystemProvisionOps;
    let ops: &dyn crate::cua::provision::ProvisionOps =
        match host.inner.opts.cua_driver_provision_ops.as_deref() {
            Some(ops) => ops,
            None => &system,
        };
    let result = crate::cua::driver_setup::install_pinned_driver(
        &host.inner.opts.data_dir,
        host_exe.as_deref(),
        crate::cua::provision::TargetPlatform::current(),
        ops,
    )
    .await;
    driver_install_outcome(result).map_err(|refused| *refused)
}

/// The command answer for one install result. Refusals carry the typed summary and next step
/// only (raw provisioning errors can name host paths), and pass: nothing usable was written, so
/// a retry with the same key runs again. The refusal is boxed (it is large for a plain return).
pub(super) fn driver_install_outcome(
    result: Result<
        crate::cua::provision::ProvisionedDriver,
        crate::cua::driver_setup::DriverInstallError,
    >,
) -> Result<CommandValue, Box<Refused>> {
    use crate::cua::driver_setup::DriverInstallError;
    use crate::cua::provision::ProvisionSource;
    use goat2_contracts::ComputerUseDriverSource;
    match result {
        Ok(driver) => {
            tracing::info!(
                target: "goat2_host::cua",
                platform = driver.platform.key(),
                "computer use driver installed from Settings"
            );
            Ok(CommandValue {
                computer_use_driver_install: Some(Box::new(
                    goat2_contracts::ComputerUseDriverInstall {
                        driver_version: crate::cua::pin::DRIVER_VERSION.to_owned(),
                        source: match driver.source {
                            ProvisionSource::Bundled => ComputerUseDriverSource::Bundled,
                            ProvisionSource::BundledMaterialized => {
                                ComputerUseDriverSource::BundledMaterialized
                            }
                            ProvisionSource::VerifiedCache => {
                                ComputerUseDriverSource::VerifiedCache
                            }
                            ProvisionSource::AutoInstalled => ComputerUseDriverSource::Installed,
                        },
                    },
                )),
                ..CommandValue::default()
            })
        }
        Err(err) => {
            // From Settings the retry is the button, not the CLI command the shared next step names.
            let next_step = match &err {
                DriverInstallError::Failed(
                    crate::cua::provision::ProvisionError::PackagedDriverUnavailable(_),
                )
                | DriverInstallError::Unsupported(_)
                | DriverInstallError::HostNotFound => err.next_step(),
                DriverInstallError::Failed(_) => {
                    "Check that this host can reach github.com over HTTPS, then select Install driver again."
                }
            };
            let message = format!("{} {next_step}", err.safe_summary());
            match err {
                DriverInstallError::Unsupported(_) | DriverInstallError::HostNotFound => {
                    Err(Box::new(Refused::passing(Reason::NotAvailable, message)))
                }
                DriverInstallError::Failed(detail) => {
                    tracing::warn!(target: "goat2_host::cua", "computer use driver install failed: {detail}");
                    Err(Box::new(Refused {
                        error: CommandError {
                            code: Reason::Internal.code(),
                            reason: DRIVER_INSTALL_FAILED.to_owned(),
                            message,
                            retryable: true,
                            details: None,
                        },
                        passing: true,
                        reconcile_fork: false,
                    }))
                }
            }
        }
    }
}

/// The refusal reason of a failed driver install (download, SHA-256, extraction, files).
pub(crate) const DRIVER_INSTALL_FAILED: &str = "computer_use_driver_install_failed";

#[cfg(any(test, feature = "test-support"))]
impl Host {
    pub fn set_machine_for_test(&self, machine: goat2_contracts::MachineRef) {
        let _ = self.inner.mesh.machine().set(Ok(machine));
    }
}

#[cfg(test)]
#[path = "computer_use_install_tests.rs"]
mod install_tests;
