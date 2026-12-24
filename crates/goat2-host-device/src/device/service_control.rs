//! `DeviceService` operator pause and resume, physical Android control grants and readiness polling.
use super::*;

impl DeviceService {
    /// Operator-only pause of any device session (physical iOS, physical Android, iOS Simulator,
    /// or Android Emulator) without closing its session card or killing the owning thread.
    pub async fn pause_device(
        &self,
        host_id: Option<&str>,
        device_id: &str,
    ) -> Result<DeviceServiceState, DeviceError> {
        #[cfg(feature = "native-rust-ios")]
        let companion = (host_id.unwrap_or(LOCAL_DEVICE_HOST_ID) == LOCAL_DEVICE_HOST_ID)
            .then(|| self.raise_android_bridge_pause(device_id))
            .flatten();
        let paused = self.pause_known_device(host_id, device_id, true).await?;
        // The phone hears about it last: this host already sends it nothing.
        #[cfg(feature = "native-rust-ios")]
        if let Some(companion) = companion {
            tokio::spawn(async move {
                let _ = companion.send_pause().await;
            });
        }
        Ok(paused)
    }

    /// Records a pause and tells the engines about it. `new`: a person's pause, which a resume that
    /// is still under way must not undo.
    pub(super) async fn pause_known_device(
        &self,
        host_id: Option<&str>,
        device_id: &str,
        new: bool,
    ) -> Result<DeviceServiceState, DeviceError> {
        let host = host_id.unwrap_or(LOCAL_DEVICE_HOST_ID).to_owned();
        let target = {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            let resolved_id = resolve_device_alias_locked(&guard, &host, device_id);
            let device_id = resolved_id.as_str();
            let key = (host.clone(), device_id.to_owned());
            let matched_ios = if host == LOCAL_DEVICE_HOST_ID {
                guard
                    .physical_ios_devices
                    .iter()
                    .chain(guard.state.devices.iter())
                    .find(|d| {
                        d.host_id == LOCAL_DEVICE_HOST_ID
                            && d.platform == DevicePlatform::Ios
                            && d.physical
                            && d.id.eq_ignore_ascii_case(device_id)
                    })
                    .map(|d| d.id.clone())
            } else {
                None
            };
            if let Some(udid) = matched_ios {
                Ok((udid, guard.physical_ios.clone()))
            } else {
                let known = guard
                    .state
                    .devices
                    .iter()
                    .any(|d| d.host_id == host && d.id == device_id)
                    || guard
                        .state
                        .sessions
                        .iter()
                        .any(|s| s.host_id == host && s.device_id == device_id);
                if !known {
                    return Err(DeviceError::not_found(&host, device_id));
                }
                // Counted where it is recorded: a resume begins before both or after both.
                #[cfg(feature = "native-rust-ios")]
                if new && host == LOCAL_DEVICE_HOST_ID {
                    self.raise_android_bridge_pause(device_id);
                }
                #[cfg(not(feature = "native-rust-ios"))]
                let _ = new;
                guard.paused_devices.insert(key);
                for d in &mut guard.state.devices {
                    if d.host_id == host && d.id == device_id {
                        d.paused = Some(true);
                        d.wait_auth = None;
                    }
                }
                guard.state.revision += 1;
                let emitted = self.emit_state(&guard.state);
                Err((resolved_id, emitted))
            }
        };
        let (canonical_ios_udid, phys) = match target {
            Ok(phys_target) => phys_target,
            Err((paused_id, emitted)) => {
                // Propagate operator pause AFTER releasing `self.inner` so the adapter's
                // `notify_pause_state_changed()` -> `devices.notify_state_changed()` callback
                // can never self-deadlock on `self.inner.lock()` (#6793).
                if host == LOCAL_DEVICE_HOST_ID
                    && let Some(bridge) = self.phone_bridge()
                {
                    bridge.pause_device(&paused_id).await;
                }
                return Ok(emitted);
            }
        };
        if host == LOCAL_DEVICE_HOST_ID
            && let Some(bridge) = self.phone_bridge()
        {
            bridge.pause_device(&canonical_ios_udid).await;
        }
        if let Some(phys) = phys {
            let res = phys.pause(&canonical_ios_udid).await;
            if res.is_ok() {
                self.update_physical_ios_policy(&canonical_ios_udid, Some(true), None);
            }
            self.sync_physical_ios_policy(&phys, &canonical_ios_udid);
            res.map_err(|err| {
                DeviceError::operation_failed(
                    "pause device",
                    "command_failed",
                    err.to_string(),
                    true,
                )
            })?;
            return Ok(self.state().await);
        }
        self.update_physical_ios_policy(&canonical_ios_udid, Some(true), None);
        Ok(self.state().await)
    }

    /// Operator-only resume of any paused device session (physical iOS, physical Android,
    /// iOS Simulator, or Android Emulator).
    pub async fn resume_device(
        &self,
        host_id: Option<&str>,
        device_id: &str,
    ) -> Result<DeviceServiceState, DeviceError> {
        #[cfg(feature = "native-rust-ios")]
        let resume = (host_id.unwrap_or(LOCAL_DEVICE_HOST_ID) == LOCAL_DEVICE_HOST_ID)
            .then(|| self.begin_android_bridge_resume(device_id))
            .flatten();
        #[cfg(not(feature = "native-rust-ios"))]
        let resume = None;
        self.resume_device_from(host_id, device_id, resume).await
    }

    /// [Self::resume_device], with the resume of a connected companion phone that began earlier.
    pub(super) async fn resume_device_from(
        &self,
        host_id: Option<&str>,
        device_id: &str,
        resume: Option<BridgeResume>,
    ) -> Result<DeviceServiceState, DeviceError> {
        let host = host_id.unwrap_or(LOCAL_DEVICE_HOST_ID).to_owned();
        #[cfg(feature = "native-rust-ios")]
        if let Some(resume) = &resume {
            resume.ask().await?;
        }
        #[cfg(not(feature = "native-rust-ios"))]
        let _ = resume;
        let target = {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            #[cfg(feature = "native-rust-ios")]
            if host == LOCAL_DEVICE_HOST_ID {
                self.finish_android_bridge_resume(device_id, resume.as_ref())?;
            }
            let resolved_id = resolve_device_alias_locked(&guard, &host, device_id);
            let resolved_str = resolved_id.as_str();
            let key = (host.clone(), resolved_id.clone());
            let matched_ios = if host == LOCAL_DEVICE_HOST_ID {
                guard
                    .physical_ios_devices
                    .iter()
                    .chain(guard.state.devices.iter())
                    .find(|d| {
                        d.host_id == LOCAL_DEVICE_HOST_ID
                            && d.platform == DevicePlatform::Ios
                            && d.physical
                            && d.id.eq_ignore_ascii_case(resolved_str)
                    })
                    .map(|d| d.id.clone())
            } else {
                None
            };
            if let Some(udid) = matched_ios {
                Ok((udid, guard.physical_ios.clone()))
            } else {
                let removed = guard.paused_devices.remove(&key);
                let known = guard
                    .state
                    .devices
                    .iter()
                    .any(|d| d.host_id == host && d.id == resolved_str)
                    || guard
                        .state
                        .sessions
                        .iter()
                        .any(|s| s.host_id == host && s.device_id == resolved_str);
                if !removed && !known {
                    return Err(DeviceError::not_found(&host, resolved_str));
                }
                Err(resolved_id)
            }
        };
        match target {
            Err(resolved_id) => {
                self.resume_phone_device(&resolved_id).await;
                // Paused or stopped again while the engine resumed: that one counts.
                #[cfg(feature = "native-rust-ios")]
                if is_companion_phone(&resolved_id) {
                    self.keep_recorded_pause(&resolved_id).await;
                }
                let next = self.publish(false, |cur, _| {
                    let mut next = cur.clone();
                    for d in &mut next.devices {
                        if d.host_id == host && d.id == resolved_id {
                            d.paused = None;
                        }
                    }
                    next
                });
                Ok(next)
            }
            Ok((canonical_ios_udid, phys)) => {
                if let Some(phys) = phys {
                    let res = phys.resume(&canonical_ios_udid).await;
                    if res.is_ok() {
                        self.resume_phone_device(&canonical_ios_udid).await;
                        let rev_before = self
                            .inner
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .state
                            .revision;
                        self.update_physical_ios_policy(&canonical_ios_udid, Some(false), None);
                        self.sync_physical_ios_policy(&phys, &canonical_ios_udid);
                        let rev_after = self
                            .inner
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .state
                            .revision;
                        if rev_after == rev_before && self.phone_bridge().is_some() {
                            self.notify_state_changed();
                        }
                    } else {
                        self.sync_physical_ios_policy(&phys, &canonical_ios_udid);
                    }
                    res.map_err(|err| {
                        DeviceError::operation_failed(
                            "resume device",
                            "command_failed",
                            err.to_string(),
                            true,
                        )
                    })?;
                    return Ok(self.state().await);
                }
                self.resume_phone_device(&canonical_ios_udid).await;
                let rev_before = self
                    .inner
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .state
                    .revision;
                self.update_physical_ios_policy(&canonical_ios_udid, Some(false), None);
                let rev_after = self
                    .inner
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .state
                    .revision;
                if rev_after == rev_before {
                    self.publish(false, |cur, _| {
                        let mut next = cur.clone();
                        for d in &mut next.devices {
                            if d.host_id == LOCAL_DEVICE_HOST_ID
                                && d.platform == DevicePlatform::Ios
                                && d.physical
                                && d.id.eq_ignore_ascii_case(&canonical_ios_udid)
                            {
                                d.paused = Some(false);
                                d.wait_auth = None;
                            }
                        }
                        next
                    });
                }
                Ok(self.state().await)
            }
        }
    }

    /// Operator-only resume of a physical Android device halted by emergency stop.
    pub async fn resume_physical_android(
        &self,
        host_id: Option<&str>,
        serial: &str,
    ) -> Result<DeviceServiceState, DeviceError> {
        if is_companion_phone(serial) {
            return self.resume_device(host_id, serial).await;
        }
        let host = host_id.unwrap_or(LOCAL_DEVICE_HOST_ID).to_owned();
        let key = (host.clone(), serial.to_owned());
        {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            let known = guard.state.devices.iter().any(|d| {
                d.host_id == host
                    && d.id == serial
                    && d.platform == DevicePlatform::Android
                    && d.physical
            });
            if !guard.paused_devices.remove(&key) && !known {
                return Err(DeviceError::not_found(&host, serial));
            }
        }
        self.resume_phone_device(serial).await;
        let next = self.publish(false, |cur, _| {
            let mut next = cur.clone();
            for d in &mut next.devices {
                if d.host_id == host && d.id == serial && d.platform == DevicePlatform::Android {
                    d.paused = None;
                }
            }
            next
        });
        Ok(next)
    }

    /// Operator-only grant (`allow_control = true`) or revoke of agent control for a physical
    /// Android phone (`POST /api/device/android/control-mode`). Agents never reach this: the
    /// route takes only the UI bearer, and the phone engine's `claimControl` only reads the result
    /// through the published device state.
    ///
    /// Rejects unknown serials and emulators. A grant records `hardware_serial` (adb's `ro.serialno`
    /// for this transport, when the caller could read it). A revoke runs
    /// [`revoke_android_grants_locked`] and tells the phone engine to end any control lease before
    /// returning.
    pub async fn set_physical_android_control(
        &self,
        host_id: Option<&str>,
        serial: &str,
        allow_control: bool,
        hardware_serial: Option<String>,
        observed_generation: u64,
    ) -> Result<DeviceServiceState, DeviceError> {
        let host = Self::ensure_local_host_id(host_id)?;
        // Before anything adb: a companion phone has no serial that adb could ever identify.
        #[cfg(feature = "native-rust-ios")]
        if self.is_android_bridge(serial) {
            return self.set_android_bridge_control(serial, allow_control).await;
        }
        let check = |guard: &DeviceServiceInner| -> Result<(), DeviceError> {
            if guard.shutting_down || !guard.config.enable_device_support {
                return Err(DeviceError::permission_denied(
                    "device_support_disabled",
                    "Device support is off. Turn it on before changing device control.",
                ));
            }
            let Some(device) = guard.state.devices.iter().find(|d| {
                d.host_id == host && d.id == serial && d.platform == DevicePlatform::Android
            }) else {
                return Err(DeviceError::not_found(host, serial));
            };
            if !device.physical {
                return Err(DeviceError::invalid_input(
                    "Control mode applies only to physical Android devices.",
                ));
            }
            Ok(())
        };
        let changed = || {
            DeviceError::operation_failed(
                "control mode",
                "control_changed",
                "Device control was revoked while this request was in flight. Try again.",
                true,
            )
        };
        let hardware_serial = hardware_serial.filter(|s| !s.is_empty());
        if allow_control {
            // A person's Enable clears a saved revoke of this phone. It is saved before memory changes, so
            // memory never grants more than disk would, and a failed save leaves nothing behind.
            let mut keys = android_control_keys(serial);
            keys.push(android_unidentified_key(serial));
            keys.extend(hardware_serial.as_deref().map(android_hardware_key));
            let _save = self.config_save_lock.lock().await;
            let mut cfg = {
                let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
                check(&guard)?;
                if guard.android_control_generation != observed_generation {
                    return Err(changed());
                }
                guard.config.clone()
            };
            let saved_revokes = cfg.physical_control_revoked.len();
            for key in &keys {
                cfg.physical_control_revoked.remove(key);
            }
            if cfg.physical_control_revoked.len() != saved_revokes {
                save_persisted_config(&self.data_dir, &cfg).await?;
            }
            {
                let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
                check(&guard)?;
                // A revoke that landed while the file was written keeps its key in memory and saves it
                // again once this save lock is released.
                if guard.android_control_generation != observed_generation {
                    return Err(changed());
                }
                for key in &keys {
                    guard.config.physical_control_revoked.remove(key);
                }
                guard
                    .android_control_grants
                    .insert((host.to_owned(), serial.to_owned()), hardware_serial);
            }
            drop(_save);
            return Ok(self.publish(false, |cur, _| cur.clone()));
        }
        let revoked = {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            check(&guard)?;
            // The revoked phone's own identity: its grant's hardware serial, else the route's; never another
            // grant's (a revoke without identity also drops unrelated grants, fail closed).
            let identity = guard
                .android_control_grants
                .get(&(host.to_owned(), serial.to_owned()))
                .cloned()
                .flatten()
                .or(hardware_serial);
            let mut revoked = revoke_android_grants_locked(&mut guard, host, serial);
            if !revoked.iter().any(|s| s == serial) {
                revoked.push(serial.to_owned());
            }
            // Recorded under the same lock as the grant removal, so no discovery pass can grant it again;
            // saved below, after the phone engine's control has ended. Without an identity yet a persisted
            // fence holds every automatic grant until it is read (or a person enables this phone).
            // Only this phone's own keys are saved: other grants dropped with it (fail closed) are not a
            // person's revoke of those phones, and the fence below holds them until this identity is known.
            guard
                .config
                .physical_control_revoked
                .extend(android_control_keys(serial));
            guard
                .config
                .physical_control_revoked
                .insert(match &identity {
                    Some(hw) => android_hardware_key(hw),
                    None => android_unidentified_key(serial),
                });
            revoked
        };
        let next = self.publish(false, |cur, _| cur.clone());
        self.revoke_phone_control(&revoked).await;
        self.resolve_android_identity_fences().await;
        self.save_config_now().await?;
        Ok(next)
    }

    /// Revokes control for a physical Android transport that is leaving adb (`adb disconnect`),
    /// whether or not its row is still listed, with the same fail-closed alias rule as an operator
    /// revoke. Returns the serials whose grant was dropped.
    pub async fn revoke_physical_android_control(
        &self,
        host_id: Option<&str>,
        serial: &str,
    ) -> Vec<String> {
        let Ok(host) = Self::ensure_local_host_id(host_id) else {
            return Vec::new();
        };
        let revoked = {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            revoke_android_grants_locked(&mut guard, host, serial)
        };
        if !revoked.is_empty() {
            self.publish(false, |cur, _| cur.clone());
        }
        let mut notify = revoked.clone();
        if !notify.iter().any(|s| s == serial) {
            notify.push(serial.to_owned());
        }
        self.revoke_phone_control(&notify).await;
        revoked
    }

    /// The current Android control revocation generation; pass it back to
    /// [`Self::set_physical_android_control`] so a grant prepared before a revoke is refused.
    pub fn android_control_generation(&self) -> u64 {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .android_control_generation
    }

    /// Whether any physical Android phone on `host_id` holds an operator control grant.
    pub fn has_physical_android_control_grants(&self, host_id: Option<&str>) -> bool {
        let host = host_id.unwrap_or(LOCAL_DEVICE_HOST_ID);
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .android_control_grants
            .keys()
            .any(|(h, _)| h == host)
    }

    /// Saves the in-memory device config as it is now. Every save path takes [Self::config_save_lock], so
    /// the last write always carries the latest person's choices.
    pub(super) async fn save_config_now(&self) -> Result<(), DeviceError> {
        let _save = self.config_save_lock.lock().await;
        let cfg = self
            .inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .config
            .clone();
        save_persisted_config(&self.data_dir, &cfg).await
    }

    /// Settles physical Android control after a discovery pass (plan 2026-12-09 S12): ends the phone
    /// engine's control of phones whose grant discovery dropped (unplugged, or moved from USB to Wi-Fi);
    /// re-reads the hardware serial of granted phones and, when another phone answers behind the same adb
    /// serial, revokes the grant and keeps that phone read-only until a person enables it; records the hardware
    /// serial of grants made without one; resolves revokes whose phone identity was not known yet; and grants
    /// agent control to phones on USB that a person has not revoked (by adb serial or hardware serial), only
    /// once that hardware serial was read (unreadable: no grant) and while no revoke waits for its identity.
    /// One settle runs at a time; a revoke in flight (the generation moved) stops new grants until the next pass.
    pub(super) async fn settle_android_grants(&self) {
        let _settle = self.android_settle_lock.lock().await;
        self.release_replaced_emulator_sessions().await;
        // Delivered before they leave the queue, so a cancelled settle never loses one.
        let dropped = self
            .inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .pending_android_revokes
            .clone();
        self.revoke_phone_control(&dropped).await;
        {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            guard
                .pending_android_revokes
                .retain(|s| !dropped.contains(s));
        }
        self.resolve_android_identity_fences().await;
        let (known, unknown, candidates, generation) = {
            let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            let mut known = Vec::new();
            let mut unknown = Vec::new();
            for (key, hw) in &guard.android_control_grants {
                if is_companion_phone(&key.1) {
                    continue;
                }
                match hw {
                    Some(hw) => known.push((key.clone(), hw.clone())),
                    None => unknown.push(key.clone()),
                }
            }
            let candidates: Vec<(String, String)> = guard
                .state
                .devices
                .iter()
                .filter(|d| {
                    is_usb_android_phone(d)
                        && !guard
                            .android_control_grants
                            .contains_key(&(d.host_id.clone(), d.id.clone()))
                        && usb_control_allowed(&guard.config, &android_control_key(&d.id))
                })
                .map(|d| (d.host_id.clone(), d.id.clone()))
                .collect();
            (known, unknown, candidates, guard.android_control_generation)
        };

        let mut ended = Vec::new();
        for ((host, serial), hw) in known {
            let Some(now) = self.android_hardware_serial(&serial).await else {
                continue;
            };
            if now == hw {
                continue;
            }
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            if guard
                .android_control_grants
                .get(&(host.clone(), serial.clone()))
                .is_some_and(|slot| slot.as_deref() == Some(hw.as_str()))
            {
                guard.android_control_grants.remove(&(host, serial.clone()));
                guard.android_control_generation = guard.android_control_generation.wrapping_add(1);
                guard
                    .config
                    .physical_control_revoked
                    .insert(android_hardware_key(&now));
                ended.push(serial);
            }
        }
        for (host, serial) in unknown {
            let Some(hw) = self.android_hardware_serial(&serial).await else {
                continue;
            };
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            if guard.android_control_generation != generation {
                break;
            }
            if let Some(slot) = guard.android_control_grants.get_mut(&(host, serial))
                && slot.is_none()
            {
                *slot = Some(hw);
            }
        }
        let mut granted = false;
        for (host, serial) in candidates {
            let Some(hw) = self.android_hardware_serial(&serial).await else {
                continue;
            };
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            if guard.android_control_generation != generation
                || android_identity_fenced(&guard.config)
            {
                break;
            }
            let still_listed = guard
                .state
                .devices
                .iter()
                .any(|d| d.host_id == host && d.id == serial && is_usb_android_phone(d));
            if still_listed
                && usb_control_allowed(&guard.config, &android_control_key(&serial))
                && !guard
                    .config
                    .physical_control_revoked
                    .contains(&android_hardware_key(&hw))
            {
                guard
                    .android_control_grants
                    .entry((host, serial))
                    .or_insert(Some(hw));
                granted = true;
            }
        }
        if granted || !ended.is_empty() {
            self.publish(false, |cur, _| cur.clone());
        }
        self.revoke_phone_control(&ended).await;
        if !ended.is_empty()
            && let Err(err) = self.save_config_now().await
        {
            // Memory keeps the phone read-only; the next change saves it again.
            tracing::warn!(error = %err.message, "could not save a changed Android phone identity");
        }
    }

    /// Replaces each revoke fence (a person's revoke whose phone identity was unknown) with the phone's
    /// hardware serial once adb can read it on that serial, and saves. Fences of phones not reachable stay,
    /// and hold automatic Android grants, until then or until a person enables that phone.
    pub(super) async fn resolve_android_identity_fences(&self) {
        let fenced: Vec<String> = self
            .inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .config
            .physical_control_revoked
            .iter()
            .filter_map(|k| {
                k.strip_prefix(ANDROID_UNIDENTIFIED_PREFIX)
                    .map(str::to_owned)
            })
            .collect();
        let mut resolved = false;
        for serial in fenced {
            let Some(hw) = self.android_hardware_serial(&serial).await else {
                continue;
            };
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            let revoked = &mut guard.config.physical_control_revoked;
            if revoked.remove(&android_unidentified_key(&serial)) {
                revoked.insert(android_hardware_key(&hw));
                resolved = true;
            }
        }
        if resolved && let Err(err) = self.save_config_now().await {
            tracing::warn!(error = %err.message, "could not save a resolved Android revoke");
        }
    }

    pub(super) async fn android_hardware_serial(&self, serial: &str) -> Option<String> {
        // Test builds (this crate's and the dependents' `test-support` ones) never reach a real adb unless
        // they set a probe; then no hardware serial is read and no automatic grant is made.
        #[cfg(any(test, feature = "test-support"))]
        if self
            .android_adb_probe
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .is_none()
        {
            return None;
        }
        let raw = self
            .android_read(serial, phone_relay::AndroidRead::HardwareSerial)
            .await?;
        let hw = String::from_utf8_lossy(&raw).trim().to_owned();
        (!hw.is_empty()).then_some(hw)
    }

    /// A person's Enable/Disable of agent control for a physical iPhone or iPad (Settings, the Device
    /// panel, another machine's Settings). Disable is recorded and applied on the phone first, then saved;
    /// a failed save leaves the phone read-only and returns the error. Enable is saved first, then applied.
    pub(crate) async fn set_physical_ios_control(
        &self,
        phys: &Arc<crate::physical_ios::PhysicalIosService>,
        udid: &str,
        allow_control: bool,
    ) -> Result<(), crate::physical_ios::PhysicalIosError> {
        let _serial = self.ios_control_lock.lock().await;
        let key = ios_control_key(udid);
        let saved = |res: Result<(), DeviceError>| {
            res.map_err(|e| crate::physical_ios::PhysicalIosError::SettingsFailed(e.message))
        };
        if allow_control {
            // Saved before memory changes: discovery never grants a revoked phone while the save is pending,
            // and a failed save leaves nothing behind.
            let _save = self.config_save_lock.lock().await;
            let mut cfg = self
                .inner
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .config
                .clone();
            if cfg.physical_control_revoked.remove(&key) {
                saved(save_persisted_config(&self.data_dir, &cfg).await)?;
                self.inner
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .config
                    .physical_control_revoked
                    .remove(&key);
            }
            drop(_save);
            return phys.set_control_mode(udid, true).await;
        }
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .config
            .physical_control_revoked
            .insert(key);
        let applied = phys.set_control_mode(udid, false).await;
        let stored = saved(self.save_config_now().await);
        applied.and(stored)
    }

    /// The hardware serial recorded with a physical Android phone's control grant, if any.
    pub fn android_grant_hardware_serial(
        &self,
        host_id: Option<&str>,
        serial: &str,
    ) -> Option<String> {
        let host = host_id.unwrap_or(LOCAL_DEVICE_HOST_ID);
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .android_control_grants
            .get(&(host.to_owned(), serial.to_owned()))
            .cloned()
            .flatten()
    }

    pub(super) async fn revoke_phone_control(&self, device_ids: &[String]) {
        if device_ids.is_empty() {
            return;
        }
        if let Some(bridge) = self.phone_bridge() {
            for id in device_ids {
                bridge.revoke_device_control(id).await;
            }
        }
    }

    pub(super) async fn should_poll_physical_ios_on_list(&self) -> bool {
        self.physical_ios_injected
            || self
                .inner
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .physical_ios
                .is_some()
            || (crate::physical_ios::is_sidecar_venv_installed(
                &self.data_dir.join("device/physical-ios"),
                false,
            ) && crate::physical_ios::detect_usbmuxd().available)
            || (self
                .allow_usbmuxd_auto_poll
                .load(std::sync::atomic::Ordering::Acquire)
                && has_attached_usb_ios_devices().await)
    }
}
