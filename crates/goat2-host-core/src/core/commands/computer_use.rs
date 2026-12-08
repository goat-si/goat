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
        computer_use_apps: Some(goat2_contracts::ComputerUseApps {
            thread_id,
            apps: apps
                .into_iter()
                .map(|app| goat2_contracts::ComputerUseApp { app })
                .collect(),
        }),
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
        computer_use_apps: Some(goat2_contracts::ComputerUseApps {
            thread_id,
            apps: apps
                .into_iter()
                .map(|app| goat2_contracts::ComputerUseApp { app })
                .collect(),
        }),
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
    let home_dir = host.inner.opts.skills_home_dir.clone();
    let assets = host.inner.assets.clone();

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
        desktop_apps: Some(listing),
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
    let assets = host.inner.assets.clone();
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
            asset_url: Some(url),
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
    host.inner.screen.cancel(thread_id.as_str());
    if let Some(engine) = host.inner.opts.app_engine.as_ref() {
        engine.clear_thread_cursors(thread_id.as_str());
    }
    if matches!(
        target.as_ref(),
        Some(goat2_contracts::HandoffTarget::Unknown(u))
            if matches!(u.kind(), "phone" | "device")
    ) {
        host.inner.devices.release_thread(thread_id.as_str()).await;
    }
    Ok(CommandValue {
        handoff_take_over: Some(goat2_contracts::HandoffTakeOverResult {
            request_id: request_id.clone(),
            target,
            taken_over: true,
        }),
        ..CommandValue::default()
    })
}

struct ActiveStopGuard {
    clock: Arc<std::sync::Mutex<crate::core::EmergencyStopClock>>,
}

impl Drop for ActiveStopGuard {
    fn drop(&mut self) {
        let mut guard = self
            .clock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.active_stops = guard.active_stops.saturating_sub(1);
    }
}

struct ActiveResumeGuard {
    clock: Arc<std::sync::Mutex<crate::core::EmergencyStopClock>>,
}

impl Drop for ActiveResumeGuard {
    fn drop(&mut self) {
        let mut guard = self
            .clock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.resume_in_progress = false;
    }
}

impl Host {
    /// Whether a host-wide computer-use emergency stop is currently active.
    pub fn is_computer_use_emergency_stopped(&self) -> bool {
        self.inner.computer_use_state.borrow().emergency_stopped
            || self
                .inner
                .opts
                .app_engine
                .as_ref()
                .is_some_and(|engine| engine.control_state().emergency_stopped)
    }

    /// Immediately halts all active computer-use sessions and leases on this host (e.g., on
    /// physical Esc or Stop all) and requires explicit human resume before automation continues.
    pub async fn emergency_stop_computer_use(&self, reason: &str) -> Vec<ThreadId> {
        let normalized = if reason.trim().is_empty() {
            crate::cua::leases::EMERGENCY_STOP_ESC_REASON.to_owned()
        } else {
            reason.trim().to_owned()
        };
        let stopped_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        let immediate_state = goat2_contracts::ComputerUseControlState {
            emergency_stopped: true,
            reason: Some(normalized.clone()),
            stopped_at: Some(stopped_at),
        };
        // Increment the stop epoch and publish `emergency_stopped == true` synchronously before
        // cancelling in-flight cells or awaiting the control lock so neither concurrent admissions
        // nor an in-flight resume can ever overwrite this stop.
        let stop_epoch = {
            let mut clock = self
                .inner
                .computer_use_stop_clock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            clock.stop_epoch = clock.stop_epoch.wrapping_add(1);
            clock.active_stops = clock.active_stops.saturating_add(1);
            clock.latest_stop_state = Some(immediate_state.clone());
            let _ = self
                .inner
                .computer_use_state
                .send_replace(immediate_state.clone());
            clock.stop_epoch
        };
        let _active_stop = ActiveStopGuard {
            clock: self.inner.computer_use_stop_clock.clone(),
        };
        let mut halted_screen_threads = self.inner.screen.cancel_screen_cells();

        let _control_guard = self.inner.computer_use_control_lock.lock().await;
        // Re-cancel any screen cells that may have been racing before the control lock settled.
        halted_screen_threads.extend(self.inner.screen.cancel_screen_cells());

        let (mut halted, mut state) = match self.inner.opts.app_engine.as_ref() {
            Some(engine) => {
                let halted = engine.emergency_stop_all(&normalized).await;
                (halted, engine.control_state())
            }
            None => (Vec::new(), immediate_state.clone()),
        };
        if !state.emergency_stopped {
            state = immediate_state;
        }
        let halted_phone_threads = self.inner.devices.emergency_stop_physical_sessions().await;
        for tid in halted_phone_threads {
            let tid = ThreadId::new(tid);
            if !halted.contains(&tid) {
                halted.push(tid);
            }
        }
        if let Some(phone_engine) = self.inner.opts.phone_engine.as_ref() {
            let _ = phone_engine.emergency_stop_all().await;
            self.inner.devices.notify_state_changed();
        }
        for tid in halted_screen_threads {
            if tid.starts_with("repl-session:") {
                continue;
            }
            let tid = ThreadId::new(tid);
            if !halted.contains(&tid) {
                halted.push(tid);
            }
        }
        {
            let mut clock = self
                .inner
                .computer_use_stop_clock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if clock.stop_epoch == stop_epoch && state.emergency_stopped {
                clock.latest_stop_state = Some(state.clone());
                let _ = self.inner.computer_use_state.send_replace(state);
            }
        }
        halted
    }

    /// Explicitly resumes computer use on this host after an emergency stop.
    pub async fn resume_computer_use_emergency_stop(&self) -> bool {
        let _control_guard = self.inner.computer_use_control_lock.lock().await;
        let (was_stopped, epoch_before) = {
            let mut clock = self
                .inner
                .computer_use_stop_clock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if clock.active_stops > 0 {
                return false;
            }
            clock.resume_in_progress = true;
            (
                self.inner.computer_use_state.borrow().emergency_stopped,
                clock.stop_epoch,
            )
        };
        let _active_resume = ActiveResumeGuard {
            clock: self.inner.computer_use_stop_clock.clone(),
        };
        let (resumed, state) = match self.inner.opts.app_engine.as_ref() {
            Some(engine) => {
                let resumed = engine.resume_emergency_stop().await;
                (resumed, engine.control_state())
            }
            None => (
                was_stopped,
                goat2_contracts::ComputerUseControlState::default(),
            ),
        };
        let mut phone_was_stopped = false;
        if let Some(phone_engine) = self.inner.opts.phone_engine.as_ref() {
            phone_was_stopped = phone_engine.is_emergency_stopped();
            let _ = phone_engine.resume_all().await;
        }
        self.inner.devices.resume_all_devices().await;
        let superseded = {
            let mut clock = self
                .inner
                .computer_use_stop_clock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let engine_state = self
                .inner
                .opts
                .app_engine
                .as_ref()
                .map(|engine| engine.control_state());
            let engine_stopped = engine_state
                .as_ref()
                .is_some_and(|current| current.emergency_stopped);
            let newer_stop =
                clock.stop_epoch != epoch_before || clock.active_stops > 0 || engine_stopped;
            clock.resume_in_progress = false;
            if !newer_stop {
                let _ = self.inner.computer_use_state.send_replace(state);
            } else {
                let restored = engine_state
                    .filter(|current| current.emergency_stopped)
                    .or_else(|| {
                        clock
                            .latest_stop_state
                            .clone()
                            .filter(|saved| saved.emergency_stopped)
                    })
                    .unwrap_or_else(|| {
                        let stopped_at = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map_or(0, |d| d.as_millis() as u64);
                        goat2_contracts::ComputerUseControlState {
                            emergency_stopped: true,
                            reason: Some(crate::cua::leases::EMERGENCY_STOP_ESC_REASON.to_owned()),
                            stopped_at: Some(stopped_at),
                        }
                    });
                clock.latest_stop_state = Some(restored.clone());
                let _ = self.inner.computer_use_state.send_replace(restored);
            }
            newer_stop
        };
        if superseded {
            // A newer emergency stop arrived while this resume was awaiting phone/device layers;
            // re-enforce the stop across all layers and never publish the stale resumed snapshot.
            let _ = self.inner.screen.cancel_screen_cells();
            let _ = self.inner.devices.emergency_stop_physical_sessions().await;
            if let Some(phone_engine) = self.inner.opts.phone_engine.as_ref() {
                let _ = phone_engine.emergency_stop_all().await;
                self.inner.devices.notify_state_changed();
            }
            return false;
        }
        was_stopped || resumed || phone_was_stopped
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

    /// Live computer-use activity and safety state snapshot.
    pub fn cua_activity_state(&self) -> crate::screen::app_port::CuaActivityState {
        if let Some(engine) = self.inner.opts.app_engine.as_ref() {
            let mut state = engine.cua_activity_state();
            if state.audit_error.is_none() {
                state.audit_error = self.cua_desk().and_then(|desk| desk.audit_error_code());
            }
            return state;
        }
        let emergency_stopped = self.inner.computer_use_state.borrow().emergency_stopped;
        crate::screen::app_port::CuaActivityState {
            active: false,
            emergency_stopped,
            session_locked: false,
            escape_tap_available: crate::cua::permissions::input_monitoring_granted(),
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
        let audit_diagnostic = self.cua_desk().and_then(|desk| desk.audit_diagnostic());
        let diagnostic = match (audit_diagnostic, diagnostic) {
            (Some(audit), Some(helper)) => Some(format!("{audit}; {helper}")),
            (a, b) => a.or(b),
        };
        let has_helper = launch.as_ref().is_some_and(|l| l.helper.is_some());
        let probed =
            crate::cua::status::read_with_meta_and_input_monitoring(launch, enabled, diagnostic)
                .await;
        if let Some(engine) = self.inner.opts.app_engine.as_ref() {
            if let Some(avail) = probed.input_monitoring {
                engine.update_escape_tap_available(avail);
            } else if has_helper || !cfg!(target_os = "macos") {
                engine.update_escape_tap_available(false);
            }
        }
        let mut perms = probed.permissions;
        if probed.secure_desktop && perms.diagnostic_reason.is_none() {
            perms.diagnostic_reason = Some(
                "Windows secure desktop / lock screen active; computer use is paused until the Default desktop returns."
                    .to_owned(),
            );
        }
        let app_diag = self.screen_app_diagnostic(&ThreadId::new("_host")).await;
        if perms.diagnostic_reason.is_none() && !app_diag.available && !app_diag.message.is_empty()
        {
            perms.diagnostic_reason = Some(app_diag.message);
        }
        perms
    }

    /// Structured diagnostic explaining why `screen.app()` is or is not available on this host.
    pub async fn screen_app_diagnostic(
        &self,
        thread: &ThreadId,
    ) -> crate::screen::app_port::AppAvailabilityDiagnostic {
        let settings = self.inner.settings.get();
        if !settings.computer_use_enabled {
            return crate::screen::app_port::AppAvailabilityDiagnostic {
                available: false,
                reason: crate::screen::app_port::AppAvailabilityReason::DisabledInSettings,
                code: "computer_use_disabled".to_owned(),
                message: "Computer use is turned off in Settings > Computer use.".to_owned(),
                next_step: Some(
                    "Turn on Computer Use in Settings > Computer use, then try again.".to_owned(),
                ),
            };
        }
        let Some(engine) = self.inner.opts.app_engine.as_ref() else {
            let state = self.inner.computer_use_state.borrow().clone();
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
        engine.availability_diagnostic(thread).await
    }
}

#[cfg(any(test, feature = "test-support"))]
impl Host {
    pub fn set_machine_for_test(&self, machine: goat2_contracts::MachineRef) {
        let _ = self.inner.machine.set(Ok(machine));
    }
}

/// How a code join command failed, as a command error.
pub(super) fn code_join_error(e: crate::code_join::CodeJoinError) -> goat2_contracts::CommandError {
    match e {
        crate::code_join::CodeJoinError::Invalid(m) => command_error(Reason::InvalidRequest, m),
        crate::code_join::CodeJoinError::Unavailable(m) => command_error(Reason::NotAvailable, m),
        crate::code_join::CodeJoinError::UnknownJoin => command_error(
            Reason::InvalidRequest,
            "No code join with that id is waiting here (it ended or was abandoned).",
        ),
    }
}
