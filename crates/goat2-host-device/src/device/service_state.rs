//! `DeviceService` presence and idle watchers, hub leases, media watches, published state, aliases and enablement.
use super::*;

impl DeviceService {
    pub(crate) fn android_keep_awake(&self) -> &Arc<android_keep_awake::AndroidKeepAwake> {
        &self.android_keep_awake
    }

    #[cfg(test)]
    pub(crate) fn set_presence_probe_for_test(&self, probe: PresenceProbe) {
        *self
            .presence_probe
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = probe;
    }

    #[cfg(test)]
    pub(crate) fn set_simulator_probe_for_test(&self, probe: SimulatorProbe) {
        *self
            .simulator_probe
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = probe;
    }

    /// Bounded "plug in and see it" discovery: every `PRESENCE_WATCH_INTERVAL`, while device
    /// support is on and a client is subscribed to device events or a device session is open, compare the
    /// attached-phone fingerprint and refresh the device list only when it changed, or when a session's
    /// device may be gone. No work at all when disabled, or unwatched without a session; aborted on drop
    /// and stopped by shutdown.
    pub(super) fn start_presence_watch(self: &Arc<Self>) {
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let weak = Arc::downgrade(self);
        let abort = handle
            .spawn(async move {
                let mut last = None;
                loop {
                    tokio::time::sleep(PRESENCE_WATCH_INTERVAL).await;
                    let Some(svc) = weak.upgrade() else {
                        break;
                    };
                    if svc
                        .inner
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .shutting_down
                    {
                        break;
                    }
                    // Finish Android restores a failure or a previous host left pending, even
                    // with nobody watching (the device may have just come back).
                    if svc.android_keep_awake.has_pending() {
                        svc.android_keep_awake.retry_pending().await;
                    }
                    svc.presence_tick(&mut last).await;
                }
            })
            .abort_handle();
        *self
            .presence_watch
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = Some(abort);
    }

    /// One presence check. Returns whether it refreshed the device list. The first check after
    /// a client starts listening only records a baseline (that client already listed devices).
    /// A paired phone cannot subscribe, so an open session is enough to keep checking.
    pub(crate) async fn presence_tick(&self, last: &mut Option<DevicePresence>) -> bool {
        let watched = self.events_tx.receiver_count() > 0
            && self
                .discovery_requested
                .load(std::sync::atomic::Ordering::SeqCst);
        let sessions = self.local_sessions();
        if !self.is_enabled_and_active() || (!watched && sessions.is_empty()) {
            *last = None;
            return false;
        }
        let now = self.presence_now().await;
        let changed = last.as_ref().is_some_and(|prev| prev != &now)
            || self.needs_absence_listing(&sessions, &now).await;
        *last = Some(now);
        if changed && let Err(err) = self.list(false, None).await {
            tracing::warn!(error = %err.message, "device presence refresh failed");
        }
        changed
    }

    pub(super) fn start_idle_sweeper(self: &Arc<Self>) {
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let sweep_interval = self
            .idle_config
            .agent_idle_timeout
            .min(self.idle_config.hub_idle_timeout)
            .checked_div(2)
            .unwrap_or(Duration::from_secs(30))
            .clamp(Duration::from_millis(20), Duration::from_secs(30));
        let weak = Arc::downgrade(self);
        let abort = handle
            .spawn(async move {
                loop {
                    tokio::time::sleep(sweep_interval).await;
                    let Some(svc) = weak.upgrade() else {
                        break;
                    };
                    svc.reclaim_idle_if_due().await;
                }
            })
            .abort_handle();
        *self.idle_sweeper.lock().unwrap_or_else(|p| p.into_inner()) = Some(abort);
    }

    pub(crate) async fn acquire_hub_lease(&self) -> HubLeaseGuard {
        loop {
            let mut rx = {
                let mut state = self.idle.hub.lock().unwrap_or_else(|p| p.into_inner());
                if !state.stopping {
                    state.active_leases += 1;
                    state.last_activity = Instant::now();
                    return HubLeaseGuard {
                        tracker: self.idle.clone(),
                    };
                }
                self.idle.hub_stopping.subscribe()
            };
            let _ = rx.wait_for(|&stopping| !stopping).await;
        }
    }

    /// Reclaim idle `expo-device-hub` and idle physical iOS streams once no sessions, in-flight
    /// operations, or media streams remain. Serializes stop claims with lease admission so an
    /// active operation can never lose its hub mid-flight. Of running devices it stops only
    /// unused Android emulators GOAT booted (`emulator_idle`).
    pub async fn reclaim_idle_if_due(&self) {
        self.reclaim_idle_emulators().await;
        let (phys, protected) = {
            let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            (
                guard.physical_ios.clone(),
                session_protected_physical_ios(&guard),
            )
        };
        if let Some(phys) = phys {
            phys.reclaim_idle_at_protecting(Instant::now(), &protected)
                .await;
        }
        if !self.idle.is_hub_due(self.idle_config.hub_idle_timeout) {
            return;
        }
        let _lifecycle = self.lifecycle_lock.lock().await;
        let state = self.state().await;
        if !state.sessions.is_empty() || self.agent_releaser.has_pending() {
            return;
        }

        let booting_empty = state.booting_devices.as_ref().is_none_or(Vec::is_empty);
        if self.is_enabled()
            && booting_empty
            && let Some(_hub_claim) = self
                .idle
                .try_claim_hub_stop(self.idle_config.hub_idle_timeout)
            && self.host.hub_origin().await.is_some()
        {
            self.host.stop_hub().await;
            self.publish(false, |cur, _| {
                let mut next = cur.clone();
                if next.host_status == DeviceHostStatus::Ready {
                    next.host_status = DeviceHostStatus::Idle;
                }
                next.host_statuses.remove(LOCAL_DEVICE_HOST_ID);
                next
            });
        }
    }

    pub fn media_stop_watch(&self) -> watch::Receiver<bool> {
        self.media_stop_tx.subscribe()
    }

    /// Changes each time device media is stopped (support turned off, host shutdown); the hub proxy revokes every
    /// media ticket on each change.
    pub fn media_revocation_watch(&self) -> watch::Receiver<u64> {
        self.media_revocations.subscribe()
    }

    pub(super) fn stop_media(&self) {
        #[cfg(feature = "native-rust-ios")]
        self.close_android_bridges();
        let _ = self.media_stop_tx.send(true);
        self.media_revocations
            .send_modify(|n| *n = n.wrapping_add(1));
    }

    pub fn ui_token(&self) -> &str {
        &self.ui_token
    }

    /// Record the local GOAT host HTTP origin (e.g. `http://127.0.0.1:<port>`) so
    /// physical iOS agent configs (`physical-ios-<session>.json`) include `baseUrl`.
    pub fn set_local_host_base_url(&self, base_url: impl Into<String>) {
        let normalized = base_url.into().trim().trim_end_matches('/').to_owned();
        let value = (!normalized.is_empty()).then_some(normalized);
        *self
            .local_host_base_url
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = value;
    }

    /// Resolve the local GOAT host HTTP origin (`http://127.0.0.1:<port>`), preferring
    /// an explicitly configured URL and falling back to `<data_dir>/host.json`'s `port`.
    pub fn local_host_base_url(&self) -> Option<String> {
        if let Some(url) = self
            .local_host_base_url
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
        {
            return Some(url);
        }
        read_local_host_base_url_from_host_json(&self.data_dir)
    }

    pub fn diagnostics(&self) -> DeviceHostDiagnostics {
        self.host.diagnostics()
    }

    pub fn attach_phone_bridge(&self, bridge: Arc<dyn PhoneEngineBridge>) {
        *self.phone_bridge.write().unwrap_or_else(|p| p.into_inner()) = Some(bridge);
    }

    /// Why a device is paused, as [PhoneEngineBridge::pause_source] names it. A pause recorded here
    /// is a person's.
    pub fn pause_source(&self, host_id: &str, device_id: &str) -> Option<&'static str> {
        if self.is_paused_here(host_id, device_id) {
            return Some("operator");
        }
        if host_id != LOCAL_DEVICE_HOST_ID {
            return None;
        }
        let bridge = self.phone_bridge();
        bridge
            .and_then(|bridge| bridge.pause_source(device_id))
            .or_else(|| {
                // The iPhone panel's own pause.
                let inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
                let mut iphones = inner.physical_ios_devices.iter();
                iphones
                    .any(|d| d.id.eq_ignore_ascii_case(device_id) && d.paused == Some(true))
                    .then_some("operator")
            })
    }

    fn is_paused_here(&self, host_id: &str, device_id: &str) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .paused_devices
            .iter()
            .any(|(host, id)| host == host_id && id.eq_ignore_ascii_case(device_id))
    }

    /// Ends the pause of a running local emulator or simulator when no person is known to have paused
    /// it (#7070). True when it ended. Never for a physical phone.
    pub async fn recover_transition_pause(
        &self,
        host_id: &str,
        device_id: &str,
        may_start: bool,
    ) -> bool {
        let runs = host_id == LOCAL_DEVICE_HOST_ID
            && self.is_enabled_and_active()
            && self
                .inner
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .state
                .devices
                .iter()
                .any(|d| d.host_id == host_id && d.id == device_id && d.booted && !d.physical);
        if !runs || self.is_paused_here(host_id, device_id) {
            return false;
        }
        let Some(bridge) = self.phone_bridge() else {
            return false;
        };
        let ended = bridge.recover_transition_pause(device_id, may_start).await;
        // Paused in the panel meanwhile: that one counts.
        if ended && self.is_paused_here(host_id, device_id) {
            bridge.pause_device(device_id).await;
            return false;
        }
        ended
    }

    /// Whether [Self::resume_all_devices] resumes the phone engine too.
    pub fn has_phone_bridge(&self) -> bool {
        self.phone_bridge().is_some()
    }

    pub(super) fn phone_bridge(&self) -> Option<Arc<dyn PhoneEngineBridge>> {
        self.phone_bridge
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub(super) fn with_phone_bridge_overlay(&self, state: &mut DeviceServiceState) {
        let Some(bridge) = self.phone_bridge() else {
            return;
        };
        let emergency = bridge.is_emergency_stopped();
        for dev in &mut state.devices {
            if emergency || bridge.is_device_stopped(&dev.id) {
                dev.paused = Some(true);
            }
        }
    }

    pub(super) fn emit_state(&self, state: &DeviceServiceState) -> DeviceServiceState {
        let mut out = state.clone();
        self.with_phone_bridge_overlay(&mut out);
        let _ = self.events_tx.send(out.clone());
        out
    }

    /// A person's tap or typing on a device from a live preview: forwarded to the phone engine so
    /// agent mutations on that device yield. Returns true when it opened a new yield episode.
    pub fn note_human_device_input(&self, device_id: &str, typing: bool) -> bool {
        let sink = self
            .human_input_sink
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        sink.is_some_and(|sink| sink(device_id, typing))
    }

    /// Connects live-preview person input to the phone engine (see [HumanInputSink]).
    pub fn attach_human_input_sink(&self, sink: HumanInputSink) {
        *self
            .human_input_sink
            .write()
            .unwrap_or_else(|p| p.into_inner()) = Some(sink);
    }

    /// Broadcast an updated state snapshot (with any attached phone-engine overlay applied)
    /// to `/api/device/state` consumers and SSE subscribers.
    pub fn notify_state_changed(&self) {
        self.publish(false, |cur, _| cur.clone());
    }

    /// Forward a single-device resume to the attached phone engine bridge, if any.
    pub async fn resume_phone_device(&self, device_id: &str) {
        if let Some(bridge) = self.phone_bridge() {
            bridge.resume_device(device_id).await;
        }
    }

    /// Resume all paused devices (physical iOS, physical Android, simulators, emulators),
    /// clear attached phone-engine stops, and publish updated state.
    pub async fn resume_all_devices(&self) {
        let (phys, ios_udids, asked, resumes) = {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            // A paused companion phone has to answer first. Nothing here waits for that: a pause or
            // an emergency stop that a person makes meanwhile must not be undone.
            #[cfg(feature = "native-rust-ios")]
            let resumes = self.begin_android_bridge_resumes();
            #[cfg(feature = "native-rust-ios")]
            let asked: Vec<String> = resumes.iter().map(|r| r.device_id().to_owned()).collect();
            #[cfg(not(feature = "native-rust-ios"))]
            let (resumes, asked): ((), Vec<String>) = ((), Vec::new());
            let phys = guard.physical_ios.clone();
            let mut ios_udids = Vec::new();
            let mut seen_ios = std::collections::HashSet::new();
            for d in guard
                .physical_ios_devices
                .iter()
                .chain(guard.state.devices.iter().filter(|d| {
                    d.host_id == LOCAL_DEVICE_HOST_ID
                        && d.platform == DevicePlatform::Ios
                        && d.physical
                }))
            {
                if seen_ios.insert(d.id.to_ascii_uppercase()) {
                    ios_udids.push(d.id.clone());
                }
            }
            guard.paused_devices = asked
                .iter()
                .map(|id| (LOCAL_DEVICE_HOST_ID.to_owned(), id.clone()))
                .collect();
            guard.physical_ios_wait_auth.clear();
            for d in &mut guard.physical_ios_devices {
                d.paused = Some(false);
                d.wait_auth = None;
            }
            for d in &mut guard.state.devices {
                if d.platform == DevicePlatform::Ios && d.physical {
                    d.paused = Some(false);
                } else if !asked.contains(&d.id) {
                    d.paused = None;
                }
                d.wait_auth = None;
            }
            (phys, ios_udids, asked, resumes)
        };
        let ios_pauses: Vec<u64> = match &phys {
            Some(phys) => ios_udids.iter().map(|id| phys.pause_count(id)).collect(),
            None => Vec::new(),
        };
        // The engine first: it keeps what a person pauses from here on.
        if let Some(bridge) = self.phone_bridge() {
            bridge.resume_all().await;
            for id in &asked {
                bridge.pause_device(id).await;
            }
        }
        if let Some(phys) = phys {
            for (udid, pauses) in ios_udids.iter().zip(ios_pauses) {
                // Not when everything was stopped again meanwhile, or could not be resumed.
                if !self
                    .phone_bridge()
                    .is_some_and(|bridge| bridge.is_emergency_stopped())
                {
                    let _ = phys.resume_unless_paused_since(udid, pauses).await;
                }
                self.sync_physical_ios_policy(&phys, udid);
            }
        }
        self.publish(false, |cur, _| cur.clone());
        #[cfg(feature = "native-rust-ios")]
        self.finish_resumes_later(resumes);
        #[cfg(not(feature = "native-rust-ios"))]
        let () = resumes;
    }

    pub async fn state(&self) -> DeviceServiceState {
        let mut state = self
            .inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .state
            .clone();
        self.with_phone_bridge_overlay(&mut state);
        state
    }

    pub fn subscribe(&self) -> broadcast::Receiver<DeviceServiceState> {
        self.events_tx.subscribe()
    }

    pub async fn agent_access_allowed(&self) -> bool {
        self.agent_access_allowed_for(None).await
    }

    /// Whether agents may reach devices in at least one place: device support on, and agent access
    /// on globally or for some project. Gates goat_screen_run listing (0 B when everything is off).
    pub async fn any_agent_access_allowed(&self) -> bool {
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard.config.enable_device_support
            && (guard.config.enable_agent_device_access
                || guard.config.project_agent_access.values().any(|&v| v))
    }

    /// Live per-project check matching v1 `resolveProjectSettings(settings, projectId)`.
    pub async fn agent_access_allowed_for(&self, project_id: Option<&str>) -> bool {
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard.config.enable_device_support && config_allows_project(&guard.config, project_id)
    }

    pub async fn hub_origin(&self) -> Option<String> {
        self.host.hub_origin().await
    }

    pub async fn sessions_for_thread(&self, thread_id: &str) -> Vec<DeviceSession> {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .state
            .sessions
            .iter()
            .filter(|s| s.thread_id == thread_id)
            .cloned()
            .collect()
    }

    pub(crate) fn has_active_or_pending_session_for(&self, device_id: &str) -> bool {
        let inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        inner
            .state
            .sessions
            .iter()
            .any(|s| s.device_id == device_id)
            || self.agent_releaser.has_pending_for(device_id)
    }

    pub(super) fn is_booted_by_goat(&self, device: &DeviceSummary) -> bool {
        let inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let same = |host: &str, id: &str, name: &str| {
            host == device.host_id
                && (id == device.id
                    || (device.platform == DevicePlatform::Android
                        && !device.name.is_empty()
                        && name == device.name))
        };
        // A boot still in flight has not made the device GOAT's yet: the person may have booted it
        // meanwhile, and a failed boot leaves it theirs.
        if inner
            .state
            .booting_devices
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .any(|b| same(&b.device.host_id, &b.device.id, &b.device.name))
        {
            return false;
        }
        inner
            .state
            .booted_by
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .any(|rec| same(&rec.host_id, &rec.device_id, &rec.device_name))
    }

    pub(super) fn publish<F>(&self, devices_updated: bool, update: F) -> DeviceServiceState
    where
        F: FnOnce(&DeviceServiceState, &mut HashMap<String, String>) -> DeviceServiceState,
    {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let prev = guard.state.clone();
        let mut next = update(&prev, &mut guard.discovery_details);
        #[cfg(feature = "native-rust-ios")]
        service_android_bridge::overlay_android_bridges(&mut next, &guard.android_bridge_rows);
        overlay_paused_devices(&mut next, &guard.paused_devices);
        // A physical Android transport that leaves discovery ends every grant in flight for it: a
        // grant waiting on adb must not land on the phone once it reconnects.
        if devices_updated {
            let left: Vec<(String, String)> = prev
                .devices
                .iter()
                .filter(|d| {
                    d.platform == DevicePlatform::Android
                        && d.physical
                        // A companion phone is on no cable, and its leaving says nothing about adb.
                        && !is_companion_phone(&d.id)
                        && !next.devices.iter().any(|n| {
                            n.host_id == d.host_id
                                && n.id == d.id
                                && n.platform == DevicePlatform::Android
                                && n.physical
                        })
                })
                .map(|d| (d.host_id.clone(), d.id.clone()))
                .collect();
            if !left.is_empty() {
                guard.android_control_generation = guard.android_control_generation.wrapping_add(1);
            }
            service_reconnect::note_left_phones(&mut guard.left_android_phones, left, &next);
        }
        if devices_updated && !guard.android_control_grants.is_empty() {
            let mut dropped = Vec::new();
            guard.android_control_grants.retain(|(h, serial), _| {
                let keep = next.devices.iter().any(|d| {
                    d.host_id == *h
                        && d.id == *serial
                        && d.platform == DevicePlatform::Android
                        && d.physical
                });
                if !keep {
                    dropped.push(serial.clone());
                }
                keep
            });
            guard.pending_android_revokes.extend(dropped);
        }
        overlay_android_control(&mut next, &guard.android_control_grants);
        next.revision = prev.revision + 1;
        let replaced = service_emulator_identity::end_replaced_emulator_sessions(
            &mut guard.emulator_session_avds,
            &mut next,
            devices_updated,
        );
        let mut next = with_boot_records(&prev, next, devices_updated);
        if devices_updated {
            service_emulator_identity::forget_replaced_emulator_boots(&mut next);
        }
        guard.android_avd_aliases.retain(|(h, _), serial| {
            !replaced
                .iter()
                .any(|s| s.host_id == *h && s.device_id == *serial)
        });
        guard.replaced_emulator_sessions.extend(replaced);
        self.agent_releaser.track(&prev.sessions, &next.sessions);
        if devices_updated && !guard.android_avd_aliases.is_empty() {
            guard.android_avd_aliases.retain(|(h, _), serial| {
                next.devices
                    .iter()
                    .any(|d| d.host_id == *h && d.id == *serial && d.booted)
                    || next
                        .sessions
                        .iter()
                        .any(|s| s.host_id == *h && s.device_id == *serial)
            });
        }
        guard.state = next;
        self.emit_state(&guard.state)
    }

    pub(super) fn clear_physical_ios_host_status(&self) {
        let present = self
            .inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .state
            .host_statuses
            .contains_key(PHYSICAL_IOS_DEVICE_HOST_ID);
        if !present {
            return;
        }
        self.publish(false, |state, details| {
            let mut next = state.clone();
            details.remove(PHYSICAL_IOS_DEVICE_HOST_ID);
            next.host_statuses.remove(PHYSICAL_IOS_DEVICE_HOST_ID);
            next
        });
    }

    pub(super) fn set_host_status(
        &self,
        host_id: &str,
        entry: DeviceHostStatusEntry,
    ) -> DeviceServiceState {
        self.publish(false, |state, details| {
            with_host_status(state.clone(), host_id, entry, details)
        })
    }

    pub(super) fn set_booting_device(
        &self,
        host_id: &str,
        device_id: &str,
        entry: Option<BootingDevice>,
    ) {
        self.publish(false, |cur, _| {
            let mut next = cur.clone();
            let mut list: Vec<BootingDevice> = cur
                .booting_devices
                .as_deref()
                .unwrap_or(&[])
                .iter()
                .filter(|e| e.device.host_id != host_id || e.device.id != device_id)
                .cloned()
                .collect();
            if let Some(item) = entry {
                list.push(item);
            }
            next.booting_devices = Some(list);
            next
        });
    }

    pub fn resolve_device_alias(&self, host_id: &str, device_id: &str) -> String {
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        resolve_device_alias_locked(&guard, host_id, device_id)
    }

    pub(super) fn record_android_avd_alias(&self, host_id: &str, alias: &str, serial: &str) {
        if alias.is_empty() || alias == serial {
            return;
        }
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let name_count = guard
            .state
            .devices
            .iter()
            .filter(|d| {
                d.host_id == host_id
                    && d.platform == DevicePlatform::Android
                    && !d.physical
                    && d.booted
                    && d.name == alias
            })
            .count();
        let key = (host_id.to_owned(), alias.to_owned());
        if name_count > 1 {
            guard.android_avd_aliases.remove(&key);
            return;
        }
        guard.android_avd_aliases.insert(key, serial.to_owned());
    }

    pub(super) fn clear_android_avd_aliases_for_serial(&self, host_id: &str, serial: &str) {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard
            .android_avd_aliases
            .retain(|(h, _), mapped| !(h == host_id && mapped == serial));
    }

    pub(super) fn mark_device_stopped(&self, host: &str, device_id: &str) {
        self.clear_android_avd_aliases_for_serial(host, device_id);
        self.publish(true, |cur, _| {
            let mut next = cur.clone();
            for dev in &mut next.devices {
                if dev.host_id == host && dev.id == device_id {
                    dev.booted = false;
                }
            }
            next.sessions
                .retain(|s| !(s.host_id == host && s.device_id == device_id));
            next
        });
    }

    pub(super) fn ensure_local_host_id(host_id: Option<&str>) -> Result<&'static str, DeviceError> {
        match host_id {
            None | Some(LOCAL_DEVICE_HOST_ID) => Ok(LOCAL_DEVICE_HOST_ID),
            Some(other) => Err(DeviceError::host_unavailable(other, "Unknown host.")),
        }
    }

    pub(super) fn is_enabled(&self) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .config
            .enable_device_support
    }

    pub fn is_enabled_and_active(&self) -> bool {
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard.config.enable_device_support && !guard.shutting_down
    }
}
