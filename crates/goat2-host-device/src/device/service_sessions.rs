//! `DeviceService` readiness, refresh, list, configure, and device session open and close.
use super::service_absence::ListedCompletely;
use super::*;

impl DeviceService {
    pub(super) async fn readiness(
        &self,
        host_id: Option<&str>,
    ) -> Result<LocalHostReady, DeviceError> {
        let _lifecycle = self.lifecycle_lock.lock().await;
        self.readiness_locked(Self::ensure_local_host_id(host_id)?)
            .await
    }

    /// [Self::readiness] for a caller that already holds the lifecycle lock.
    pub(super) async fn readiness_locked(
        &self,
        host: &'static str,
    ) -> Result<LocalHostReady, DeviceError> {
        if !self.is_enabled() {
            return Err(DeviceError::host_unavailable(
                host,
                "Device support is off. Enable it in Settings → Devices → Device support or the Device panel before installing or starting device tools.",
            ));
        }
        let result = self
            .host
            .ensure_ready(&|status, detail| {
                self.set_host_status(host, DeviceHostStatusEntry::simple(status, detail));
            })
            .await;
        match result {
            Ok(ready) => {
                let current_status = self
                    .inner
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .state
                    .host_statuses
                    .get(host)
                    .map(|e| e.status);
                if current_status != Some(DeviceHostStatus::Ready) {
                    self.set_host_status(
                        host,
                        DeviceHostStatusEntry::simple(DeviceHostStatus::Ready, None),
                    );
                }
                Ok(ready)
            }
            Err(err) => {
                self.set_host_status(
                    host,
                    DeviceHostStatusEntry::simple(
                        DeviceHostStatus::Failed,
                        Some(err.message.clone()),
                    ),
                );
                Err(err)
            }
        }
    }

    pub(super) async fn readiness_if_supported(
        &self,
        host_id: Option<&str>,
    ) -> Result<Option<LocalHostReady>, DeviceError> {
        if !self.is_enabled() {
            return Ok(None);
        }
        let host = Self::ensure_local_host_id(host_id)?;
        let summary = self.host.summary().await;
        if !summary.platforms.iter().any(|p| p.available) {
            return Ok(None);
        }
        self.readiness(Some(host)).await.map(Some)
    }

    pub(super) async fn refresh(
        &self,
        ready: &LocalHostReady,
    ) -> Result<DeviceServiceState, DeviceError> {
        self.refresh_listing(ready).await.map(|(state, _)| state)
    }

    async fn refresh_listing(
        &self,
        ready: &LocalHostReady,
    ) -> Result<(DeviceServiceState, ListedCompletely), DeviceError> {
        let summary = self.host.summary().await;
        let ios_avail = summary
            .platforms
            .iter()
            .any(|p| p.platform == DevicePlatform::Ios && p.available);
        let android_avail = summary
            .platforms
            .iter()
            .any(|p| p.platform == DevicePlatform::Android && p.available);
        let avds_avail = android_avail && toolchain::android_avds_available();
        let listed = operations::list_devices_with_avds(
            self.host.http(),
            &ready.origin,
            LOCAL_DEVICE_HOST_ID,
            ios_avail,
            android_avail,
            avds_avail,
            self.host.android_tools(),
        )
        .await?;
        let refreshed_summary = self.host.summary().await;

        let lifecycle = self.lifecycle_lock.lock().await;
        if !self.is_enabled() {
            return Ok((self.state().await, ListedCompletely::default()));
        }
        let complete = |platform| !listed.incomplete_platforms.contains(&platform);
        let listed_completely = ListedCompletely {
            simulators: ios_avail && complete(DevicePlatform::Ios),
            android: android_avail
                && complete(DevicePlatform::Android)
                && !listed.android_discovery_incomplete,
            iphones: false,
        };
        self.publish(true, |state, details| {
            let has_incomplete =
                !listed.incomplete_platforms.is_empty() || listed.android_discovery_incomplete;
            if let Some(ref detail) = listed.detail
                && has_incomplete
            {
                details.insert(LOCAL_DEVICE_HOST_ID.to_owned(), detail.clone());
            } else {
                details.remove(LOCAL_DEVICE_HOST_ID);
            }
            let mut merged: Vec<DeviceSummary> = state
                .devices
                .iter()
                .filter(|d| {
                    d.host_id != LOCAL_DEVICE_HOST_ID
                        || (d.platform == DevicePlatform::Ios && d.physical)
                        || listed.incomplete_platforms.contains(&d.platform)
                })
                .cloned()
                .collect();
            // Next to rows kept from the last complete listing, only devices those do not name yet.
            let kept = merged.len();
            for device in &listed.devices {
                let known = listed.incomplete_platforms.contains(&device.platform)
                    && merged[..kept].iter().any(|d| {
                        d.host_id == device.host_id
                            && d.platform == device.platform
                            && (d.id == device.id || d.name == device.name)
                    });
                if !known {
                    merged.push(device.clone());
                }
            }
            let mut seen = std::collections::HashSet::new();
            merged.retain(|d| seen.insert((d.host_id.clone(), d.id.clone())));
            let mut next = state.clone();
            next.hosts = vec![refreshed_summary];
            next.host_status = DeviceHostStatus::Ready;
            next.host_status_detail = listed.detail.clone();
            next.devices = merged;
            next.host_statuses.insert(
                LOCAL_DEVICE_HOST_ID.to_owned(),
                DeviceHostStatusEntry {
                    status: DeviceHostStatus::Ready,
                    detail: listed.detail.clone(),
                    android_discovery_incomplete: listed
                        .android_discovery_incomplete
                        .then_some(true),
                    incomplete_platforms: (!listed.incomplete_platforms.is_empty())
                        .then(|| listed.incomplete_platforms.clone()),
                },
            );
            next
        });
        drop(lifecycle);
        // Every discovery pass (list, open, close, shutdown) settles physical Android control at once, so a
        // grant dropped here never outlives it at the phone engine.
        self.settle_android_grants().await;
        Ok((self.state().await, listed_completely))
    }

    pub async fn list(
        &self,
        inspect_only: bool,
        retry_host_id: Option<&str>,
    ) -> Result<DeviceServiceState, DeviceError> {
        let _hub_lease = self.acquire_hub_lease().await;
        if let Some(host_id) = retry_host_id {
            Self::ensure_local_host_id(Some(host_id))?;
        }
        if inspect_only {
            let summary = self.host.summary().await;
            return Ok(self.publish(false, |state, _| {
                let mut next = state.clone();
                next.hosts = vec![summary];
                next
            }));
        }
        if !self.is_enabled_and_active() {
            return Ok(self.state().await);
        }
        self.discovery_requested
            .store(true, std::sync::atomic::Ordering::SeqCst);

        let open_before = self.local_sessions();
        let mut listed = ListedCompletely::default();
        let attempt: Result<(), DeviceError> = async {
            let ready = self.readiness_if_supported(retry_host_id).await?;
            if let Some(ready) = ready {
                (_, listed) = self.refresh_listing(&ready).await?;
            } else {
                let summary = self.host.summary().await;
                self.publish(false, |state, _| {
                    let mut next = state.clone();
                    next.hosts = vec![summary];
                    next
                });
            }
            Ok(())
        }
        .await;

        if let Err(err) = attempt {
            self.set_host_status(
                LOCAL_DEVICE_HOST_ID,
                DeviceHostStatusEntry::simple(DeviceHostStatus::Failed, Some(err.message)),
            );
        }
        if self.should_poll_physical_ios_on_list().await {
            match self.resolve_physical_ios() {
                Ok(phys) => match phys.list_devices().await {
                    Ok(devices) => {
                        self.record_physical_ios_devices(&phys, &devices);
                        self.clear_physical_ios_host_status();
                        listed.iphones = true;
                    }
                    Err(err) => {
                        tracing::warn!(error = %err, "physical iOS device discovery failed");
                        self.set_host_status(
                            PHYSICAL_IOS_DEVICE_HOST_ID,
                            DeviceHostStatusEntry::simple(
                                DeviceHostStatus::Failed,
                                Some(format!("Physical iOS discovery failed: {err}")),
                            ),
                        );
                    }
                },
                Err(err) => {
                    tracing::warn!(error = %err, "physical iOS sidecar initialization failed");
                    self.set_host_status(
                        PHYSICAL_IOS_DEVICE_HOST_ID,
                        DeviceHostStatusEntry::simple(
                            DeviceHostStatus::Failed,
                            Some(format!("Physical iOS unavailable: {err}")),
                        ),
                    );
                }
            }
        }
        self.end_sessions_of_gone_devices(&open_before, listed)
            .await;
        Ok(self.state().await)
    }

    pub async fn update_tool(
        &self,
        tool: DeviceToolKind,
    ) -> Result<DeviceServiceState, DeviceError> {
        let _lifecycle = self.lifecycle_lock.lock().await;
        self.host.install_tool(tool).await?;
        let summary = self.host.summary().await;
        Ok(self.publish(false, |state, _| {
            let mut next = state.clone();
            next.hosts = vec![summary];
            next
        }))
    }

    pub async fn configure(
        &self,
        input: DeviceConfigureInput,
    ) -> Result<DeviceServiceState, DeviceError> {
        {
            let _lifecycle = self.lifecycle_lock.lock().await;
            // Held until the new config is in memory: a phone control change saved meanwhile then
            // writes this config with its own choice on top (see [Self::save_config_now]).
            let _save = self.config_save_lock.lock().await;
            let mut next_cfg = self
                .inner
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .config
                .clone();
            if let Some(v) = input.enabled {
                next_cfg.enable_device_support = v;
            }
            if let Some(v) = input.agent_access_enabled {
                next_cfg.enable_agent_device_access = v;
            }
            if let Some(v) = input.onboarding_completed {
                next_cfg.onboarding_completed = v;
            }
            service_phone_guards::apply_guard_input(&mut next_cfg, &input)?;
            if let Some(overrides) = input.project_agent_access {
                for (pid, val) in overrides {
                    match val {
                        Some(allowed) => {
                            next_cfg.project_agent_access.insert(pid, allowed);
                        }
                        None => {
                            next_cfg.project_agent_access.remove(&pid);
                        }
                    }
                }
            }
            {
                // A person's phone control choices are not part of this request: keep the current ones.
                let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
                next_cfg.physical_control_revoked = guard.config.physical_control_revoked.clone();
                next_cfg.usb_control_default = guard.config.usb_control_default;
            }
            save_persisted_config(&self.data_dir, &next_cfg).await?;

            // Publish config first while holding lifecycle_lock so any waiting agent_target sees revocation immediately.
            let (old_phys, revoke_phys) = {
                let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
                next_cfg.physical_control_revoked = guard.config.physical_control_revoked.clone();
                guard.config = next_cfg.clone();
                guard.discovery_details.clear();
                if !next_cfg.enable_device_support {
                    guard.physical_ios_devices.clear();
                    guard.physical_ios_agent_tokens.clear();
                    guard.physical_ios_wait_auth.clear();
                    guard.android_avd_aliases.clear();
                    clear_android_control_grants_locked(&mut guard);
                    (guard.physical_ios.take(), None)
                } else {
                    let before = guard.physical_ios_agent_tokens.len();
                    guard
                        .physical_ios_agent_tokens
                        .retain(|_, pid| config_allows_project(&next_cfg, pid.as_deref()));
                    let any = next_cfg.enable_agent_device_access
                        || next_cfg.project_agent_access.values().any(|&v| v);
                    let revoke = (before != guard.physical_ios_agent_tokens.len() || !any)
                        .then(|| guard.physical_ios.clone())
                        .flatten();
                    (None, revoke)
                }
            };
            if let Some(phys) = revoke_phys {
                phys.revoke_agent_sessions_and_fence().await;
            }
            if !next_cfg.enable_device_support {
                self.discovery_requested
                    .store(false, std::sync::atomic::Ordering::SeqCst);
                self.stop_media();
                if let Some(phys) = old_phys {
                    phys.shutdown().await;
                }
                #[cfg(feature = "native-rust-ios")]
                if let Some(daemon) = &self.shared_phone_daemon {
                    // Stop the shared child even if only screen.phone() had started it, without
                    // sealing NativeDaemon so toggling Device Support back on recovers cleanly.
                    daemon.stop().await;
                }
                self.host.shutdown().await;
                remove_all_physical_ios_agent_configs(&self.data_dir);
            } else {
                let _ = self.media_stop_tx.send(false);
                let any_agent_allowed = next_cfg.enable_agent_device_access
                    || next_cfg.project_agent_access.values().any(|&v| v);
                if !any_agent_allowed {
                    remove_all_physical_ios_agent_configs(&self.data_dir);
                } else {
                    let allowed = |pid: Option<&str>| config_allows_project(&next_cfg, pid);
                    reconcile_physical_ios_agent_configs(&self.data_dir, allowed).await;
                }
            }
            let enabled = next_cfg.enable_device_support;
            let agent = next_cfg.enable_agent_device_access;
            let onboarded = next_cfg.onboarding_completed;
            let guards = self.apply_phone_guards(&next_cfg);
            let project_overrides = (!next_cfg.project_agent_access.is_empty())
                .then(|| next_cfg.project_agent_access.clone());
            self.publish(!enabled, |state, _| {
                let mut next = state.clone();
                next.host_status = if enabled {
                    DeviceHostStatus::Idle
                } else {
                    DeviceHostStatus::Disabled
                };
                next.host_status_detail = None;
                next.host_statuses.clear();
                if !enabled {
                    next.devices.clear();
                    next.sessions.clear();
                    next.booting_devices = Some(Vec::new());
                }
                next.agent_access_enabled = agent;
                next.block_sensitive_apps = guards.block_sensitive_apps;
                next.phone_secure_screen_curtain = guards.phone_secure_screen_curtain;
                next.protected_apps = service_phone_guards::shown(&guards.protected_apps);
                next.project_agent_access = project_overrides.clone();
                next.onboarding_completed = onboarded;
                next
            });
        }
        self.list(false, None).await
    }

    pub(super) async fn register_session(
        &self,
        host: &str,
        session: DeviceSession,
    ) -> Result<DeviceSession, DeviceError> {
        let target =
            AgentSessionTarget::new(&session.thread_id, &session.host_id, &session.device_id);
        self.agent_releaser
            .exclusive(&target, || async {
                let _lifecycle = self.lifecycle_lock.lock().await;
                if !self.is_enabled() {
                    return Err(DeviceError::host_unavailable(
                        host,
                        "Device support was turned off while the device was opening.",
                    ));
                }
                // Checked and published under the shutdown gate, so a close that is shutting
                // this device down never misses a session registered meanwhile.
                let gate = self.shutdown_gate.lock().unwrap_or_else(|p| p.into_inner());
                if gate.contains(&(session.host_id.clone(), session.device_id.clone())) {
                    return Err(DeviceError::operation_failed(
                        "open",
                        "shutting_down",
                        "This device is shutting down; open it again once it has stopped.",
                        true,
                    ));
                }
                self.publish(false, |cur, _| {
                    let mut next = cur.clone();
                    next.sessions.retain(|s| {
                        !(s.thread_id == session.thread_id
                            && s.host_id == session.host_id
                            && s.device_id == session.device_id)
                    });
                    next.sessions.push(session.clone());
                    next
                });
                drop(gate);
                Ok(())
            })
            .await?;
        Ok(session)
    }

    pub async fn open(&self, input: DeviceOpenInput) -> Result<DeviceSession, DeviceError> {
        let _hub_lease = self.acquire_hub_lease().await;
        let host = Self::ensure_local_host_id(input.host_id.as_deref())?;
        operations::validate_udid(&input.device_id)?;
        #[cfg(feature = "native-rust-ios")]
        if let Some(opened) = self.open_android_bridge(&input).await {
            return opened;
        }
        if input.platform == DevicePlatform::Ios
            && let Some((phys, device)) = self
                .lookup_physical_ios_device("open", host, &input.device_id)
                .await?
        {
            if let Err(err) = phys.check_open_readiness(&device.id).await {
                if matches!(
                    err,
                    crate::physical_ios::PhysicalIosError::DeveloperModeDisabled
                ) {
                    self.update_physical_ios_policy(&device.id, None, Some(false));
                }
                // The cached row outlived the phone: drop it, so the panel stops offering it.
                if matches!(err, crate::physical_ios::PhysicalIosError::NotFound)
                    && let Ok(devices) = phys.list_devices().await
                {
                    self.record_physical_ios_devices(&phys, &devices);
                }
                return Err(Self::map_physical_ios_error("open", host, &device.id, err));
            }
            let session = DeviceSession {
                thread_id: input.thread_id,
                host_id: host.to_owned(),
                device_id: device.id,
                platform: device.platform,
                opened_at: crate::util::now_rfc3339(),
            };
            return self.register_session(host, session).await;
        }
        let avail = self.host.platform_availability(input.platform);
        if !avail.available {
            return Err(DeviceError::platform_unavailable(
                host,
                input.platform,
                avail
                    .reason
                    .unwrap_or_else(|| "Platform toolchain missing.".to_owned()),
            ));
        }
        // Every adb client (adb, the hub, the phone sidecar) must reach one server: a setting GOAT cannot follow
        // refuses Android here instead of letting one of them fall back to another server (#6553).
        if input.platform == DevicePlatform::Android
            && let Err(message) = super::android_env::adb_server_addr()
        {
            return Err(DeviceError::platform_unavailable(
                host,
                input.platform,
                message,
            ));
        }

        let ready = self.readiness(Some(host)).await?;
        let mut state = self.refresh(&ready).await?;
        let requested_id = input.device_id.clone();
        let resolved_id = self.resolve_device_alias(host, &requested_id);
        let is_listed = |state: &DeviceServiceState| {
            state
                .devices
                .iter()
                .any(|d| d.host_id == host && d.id == resolved_id)
        };
        // A phone on a loose cable is gone for a moment: wait for one GOAT or adb still knows.
        if input.platform == DevicePlatform::Android
            && !is_listed(&state)
            && self.await_android_phone(host, &resolved_id).await?
        {
            state = self.state().await;
        }
        let mut device = state
            .devices
            .iter()
            .find(|d| d.host_id == host && d.id == resolved_id)
            .cloned()
            .ok_or_else(|| DeviceError::not_found(host, &input.device_id))?;
        let pre_boot_id = device.id.clone();

        if !device.booted && input.boot.unwrap_or(true) {
            operations::refuse_physical_ios("boot", &device)?;
            let booting = BootingDevice {
                device: device.clone(),
                thread_id: input.thread_id.clone(),
            };
            self.set_booting_device(host, &device.id, Some(booting));
            let boot_res = self
                .host
                .boot_device(&ready.origin, host, &device, &state.devices)
                .await;
            self.set_booting_device(host, &device.id, None);
            let booted_id = boot_res?;
            if !device.physical {
                let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
                let records = inner.state.booted_by.get_or_insert_with(Vec::new);
                records.retain(|r| {
                    !(r.host_id == host && (r.device_id == device.id || r.device_id == booted_id))
                });
                records.push(DeviceBootRecord {
                    host_id: host.to_owned(),
                    device_id: booted_id.clone(),
                    device_name: device.name.clone(),
                    thread_id: input.thread_id.clone(),
                });
            }
            let refreshed = self.refresh(&ready).await?;
            let incomplete = refreshed
                .host_statuses
                .get(host)
                .and_then(|s| s.incomplete_platforms.as_ref())
                .is_some_and(|p| p.contains(&device.platform));
            if incomplete {
                return Err(DeviceError::not_found(host, &booted_id));
            }
            device = refreshed
                .devices
                .iter()
                .find(|d| d.host_id == host && d.id == booted_id)
                .or_else(|| {
                    refreshed
                        .devices
                        .iter()
                        .find(|d| d.host_id == host && d.id == device.id)
                })
                .cloned()
                .ok_or_else(|| DeviceError::not_found(host, &booted_id))?;
            if !device.physical {
                let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
                // A simulator keeps GOAT's ownership only while the record written right after the
                // boot is still there and it is still listed running: a discovery that saw it
                // stopped pruned that record, and a later boot is the person's. Read under the same
                // lock as the write, so no discovery lands in between.
                let still_owned = device.platform == DevicePlatform::Android
                    || (inner
                        .state
                        .booted_by
                        .as_deref()
                        .unwrap_or(&[])
                        .iter()
                        .any(|r| r.host_id == host && r.device_id == booted_id)
                        && inner
                            .state
                            .devices
                            .iter()
                            .any(|d| d.host_id == host && d.id == booted_id && d.booted));
                if still_owned {
                    let records = inner.state.booted_by.get_or_insert_with(Vec::new);
                    records.retain(|r| !(r.host_id == host && r.device_id == booted_id));
                    records.push(DeviceBootRecord {
                        host_id: host.to_owned(),
                        device_id: booted_id,
                        device_name: device.name.clone(),
                        thread_id: input.thread_id.clone(),
                    });
                }
            }
            if device.platform == DevicePlatform::Android && !device.physical {
                self.record_android_avd_alias(host, &pre_boot_id, &device.id);
                self.record_android_avd_alias(host, &requested_id, &device.id);
                self.record_android_avd_alias(host, &device.name, &device.id);
            }
        } else if device.booted {
            operations::attach_device(self.host.http(), &ready.origin, &device).await?;
            if device.platform == DevicePlatform::Android && !device.physical {
                self.record_android_avd_alias(host, &requested_id, &device.id);
                self.record_android_avd_alias(host, &device.name, &device.id);
            }
        }

        let session = DeviceSession {
            thread_id: input.thread_id,
            host_id: host.to_owned(),
            device_id: device.id,
            platform: device.platform,
            opened_at: crate::util::now_rfc3339(),
        };
        self.register_session(host, session).await
    }

    pub async fn close(&self, input: DeviceCloseInput) -> Result<(), DeviceError> {
        self.close_if(input, || true).await
    }

    pub(super) async fn close_if<F>(
        &self,
        input: DeviceCloseInput,
        still_applies: F,
    ) -> Result<(), DeviceError>
    where
        F: FnOnce() -> bool,
    {
        let closing: Vec<DeviceSession>;
        let release_control_targets: Vec<String>;
        let mut ephemeral_pause_clear_ids: Vec<String> = Vec::new();
        {
            let _close = self.close_lock.lock().await;
            if !still_applies() {
                return Ok(());
            }
            let state = self.state().await;
            closing = state
                .sessions
                .iter()
                .filter(|s| {
                    s.thread_id == input.thread_id
                        && input.host_id.as_deref().is_none_or(|h| s.host_id == h)
                        && input.device_id.as_deref().is_none_or(|d| {
                            s.device_id == d
                                // Only a simulator or iPhone id is the same in any case; adb serials are not.
                                || (s.platform == DevicePlatform::Ios
                                    && s.device_id.eq_ignore_ascii_case(d))
                                || self.resolve_device_alias(&s.host_id, d) == s.device_id
                                // AND-19: an emulator killed outside GOAT is listed again under its
                                // AVD name, so the name no longer resolves to the serial the session
                                // still holds; the alias recorded at open does.
                                || self.recorded_android_avd_serial(&s.host_id, d).as_deref()
                                    == Some(s.device_id.as_str())
                        })
                })
                .cloned()
                .collect();
            if input.shutdown == Some(true) {
                self.shut_down_closing_devices(&state, &closing).await?;
            }
            let mut local_targets: Vec<String> = closing
                .iter()
                .filter(|s| s.host_id == LOCAL_DEVICE_HOST_ID)
                .map(|s| s.device_id.clone())
                .collect();
            let is_local_scope = input
                .host_id
                .as_deref()
                .is_none_or(|h| h == LOCAL_DEVICE_HOST_ID);
            if local_targets.is_empty() && is_local_scope {
                if let Some(dev_id) = input.device_id.as_deref() {
                    local_targets.push(self.resolve_device_alias(LOCAL_DEVICE_HOST_ID, dev_id));
                } else {
                    local_targets.extend(
                        state
                            .devices
                            .iter()
                            .filter(|d| d.host_id == LOCAL_DEVICE_HOST_ID)
                            .map(|d| d.id.clone()),
                    );
                }
            }
            local_targets.sort();
            local_targets.dedup();
            release_control_targets = local_targets;
            if !closing.is_empty() {
                let next_state = self.publish(false, |cur, _| {
                    let mut next = cur.clone();
                    next.sessions.retain(|s| !closing.contains(s));
                    next
                });
                let paused_snapshot = self
                    .inner
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .paused_devices
                    .clone();
                for session in &closing {
                    let still_open = next_state
                        .sessions
                        .iter()
                        .any(|s| s.host_id == session.host_id && s.device_id == session.device_id);
                    if !still_open {
                        self.clear_android_avd_aliases_for_serial(
                            &session.host_id,
                            &session.device_id,
                        );
                        let is_physical = state
                            .devices
                            .iter()
                            .chain(next_state.devices.iter())
                            .any(|d| {
                                d.host_id == session.host_id
                                    && d.id.eq_ignore_ascii_case(&session.device_id)
                                    && d.physical
                            })
                            || self.is_known_physical_ios(&session.host_id, &session.device_id);
                        // Fail-closed virtual-device check (#6793): a disconnected physical
                        // Android phone disappears from `devices`, so require positive virtual
                        // identity (emulator serial or simulator UUID/virtual entry) on this host.
                        let is_local_virtual =
                            session.host_id == LOCAL_DEVICE_HOST_ID
                                && !is_physical
                                && match session.platform {
                                    DevicePlatform::Android => {
                                        operations::is_android_emulator_serial(&session.device_id)
                                    }
                                    DevicePlatform::Ios => {
                                        state.devices.iter().chain(next_state.devices.iter()).any(
                                            |d| {
                                                d.host_id == session.host_id
                                                    && d.id.eq_ignore_ascii_case(&session.device_id)
                                                    && !d.physical
                                            },
                                        ) || operations::validate_simulator_uuid(&session.device_id)
                                            .is_ok()
                                    }
                                };
                        let operator_paused = paused_snapshot.iter().any(|(h, id)| {
                            h == &session.host_id && id.eq_ignore_ascii_case(&session.device_id)
                        });
                        if is_local_virtual
                            && !operator_paused
                            && !ephemeral_pause_clear_ids.contains(&session.device_id)
                        {
                            ephemeral_pause_clear_ids.push(session.device_id.clone());
                        }
                    }
                }
            }
        }
        if let Some(bridge) = self.phone_bridge() {
            for device_id in &release_control_targets {
                bridge
                    .release_thread_control(device_id, &input.thread_id)
                    .await;
            }
            for device_id in ephemeral_pause_clear_ids {
                bridge.clear_ephemeral_pause(&device_id).await;
            }
        }
        self.flush_agent_sessions(&input.thread_id).await
    }

    /// Finishes the release of every session that thread no longer has open.
    pub(super) async fn flush_agent_sessions(&self, thread_id: &str) -> Result<(), DeviceError> {
        // Release any scoped physical-iOS credential files; simulators/emulators require no
        // external CLI close subprocess.
        self.agent_releaser
            .flush(
                thread_id,
                || async { self.state().await.sessions },
                |target| {
                    let issued_config = self.agent_releaser.target_config(&target);
                    let is_physical_ios =
                        self.is_physical_ios_target(&target, issued_config.as_deref());
                    let known_configs = physical_ios_agent_config_paths(
                        &self.data_dir,
                        &target.thread_id,
                        &target.host_id,
                        &target.device_id,
                    );
                    async move {
                        if is_physical_ios {
                            if let Some(path) = issued_config.as_deref() {
                                let _ = tokio::fs::remove_file(path).await;
                            }
                            for path in &known_configs {
                                if issued_config.as_deref() != Some(path.as_path()) {
                                    let _ = tokio::fs::remove_file(path).await;
                                }
                            }
                            return Ok(AgentCloseResult::Closed);
                        }
                        Ok(AgentCloseResult::Absent)
                    }
                },
            )
            .await
    }

    /// Shutdown half of `device.close({ shutdown: true })`, run under `close_lock` before the
    /// closing sessions are dropped, so a failed shutdown leaves them open for a retry.
    ///
    /// The closing thread may stop a simulator or emulator a person started only while it is
    /// the device's only holder; a device shared with another thread must be GOAT-booted, and
    /// a physical device is always refused
    /// by `prepare_shutdown_device`. Devices being stopped sit in `shutdown_gate` until the
    /// shutdown ends and session admission refuses them, so no thread can open one between the
    /// holder check and the shutdown; a holder that registered before the gate closed makes the
    /// close refuse `in_use` when the sole-holder permission was what allowed it.
    pub(super) async fn shut_down_closing_devices(
        &self,
        state: &DeviceServiceState,
        closing: &[DeviceSession],
    ) -> Result<(), DeviceError> {
        let held_elsewhere = |sessions: &[DeviceSession], session: &DeviceSession| {
            sessions.iter().any(|s| {
                s.thread_id != session.thread_id
                    && s.host_id == session.host_id
                    && s.device_id == session.device_id
            })
        };
        let mut targets: Vec<(&DeviceSession, ShutdownPolicy)> = Vec::new();
        for session in closing {
            if Self::android_emulator_already_exited(&state.devices, session)
                || targets
                    .iter()
                    .any(|(t, _)| t.host_id == session.host_id && t.device_id == session.device_id)
            {
                continue;
            }
            let policy = if held_elsewhere(&state.sessions, session) {
                ShutdownPolicy::OwnedOnly
            } else {
                ShutdownPolicy::ExplicitUserStop
            };
            let _ = self
                .prepare_shutdown_device(Some(&session.host_id), &session.device_id, policy)
                .await?;
            targets.push((session, policy));
        }
        if targets.is_empty() {
            return Ok(());
        }
        let keys: Vec<(String, String)> = targets
            .iter()
            .map(|(s, _)| (s.host_id.clone(), s.device_id.clone()))
            .collect();
        {
            let mut gate = self.shutdown_gate.lock().unwrap_or_else(|p| p.into_inner());
            let sessions = self
                .inner
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .state
                .sessions
                .clone();
            if let Some((session, _)) = targets.iter().find(|(s, policy)| {
                *policy == ShutdownPolicy::ExplicitUserStop && held_elsewhere(&sessions, s)
            }) {
                return Err(DeviceError::action_unavailable(
                    "shutdown",
                    session.platform,
                    "in_use",
                ));
            }
            gate.extend(keys.iter().cloned());
        }
        // Clears the gate however this ends: success, failure, or the close being cancelled
        // (client gone, deadline, task abort) while a shutdown is in flight.
        let _gate = ShutdownGateEntries {
            gate: &self.shutdown_gate,
            keys,
        };
        let mut result = Ok(());
        for (session, policy) in &targets {
            result = self
                .shutdown_device_with_policy(Some(&session.host_id), &session.device_id, *policy)
                .await;
            // The session's own emulator is already gone; the one on its port now is left alone.
            if result
                .as_ref()
                .is_err_and(|e| e.reason == service_emulator_identity::EMULATOR_REPLACED)
            {
                result = Ok(());
            }
            if result.is_err() {
                break;
            }
        }
        result
    }
}
