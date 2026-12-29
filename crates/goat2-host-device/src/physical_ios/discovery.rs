//! Discovery, USB control defaults, pairing/tailnet hosts, screenshots, observation, and
//! read-only inspection methods on [`PhysicalIosService`].

use std::sync::atomic::Ordering;
use std::time::Instant;

use goat2_host_kit::locked::Locked as _;

use super::*;

/// Complete listings in a row without a device before its control sessions end.
const ABSENT_AFTER_LISTINGS: u8 = 2;

/// One entry per UDID, the USB one when a device shows on both USB and Wi-Fi (its Wi-Fi host is kept),
/// so the USB default and the device list never depend on the order discovery reported them in.
fn prefer_usb(devices: Vec<PhysicalDeviceInfo>) -> Vec<PhysicalDeviceInfo> {
    let mut out: Vec<PhysicalDeviceInfo> = Vec::with_capacity(devices.len());
    for device in devices {
        match out
            .iter_mut()
            .find(|o| o.udid.eq_ignore_ascii_case(&device.udid))
        {
            Some(kept)
                if kept.transport != TransportKind::Usb
                    && device.transport == TransportKind::Usb =>
            {
                let wifi_host = kept.wifi_host.take();
                *kept = device;
                if kept.wifi_host.is_none() {
                    kept.wifi_host = wifi_host;
                }
            }
            Some(_) => {}
            None => out.push(device),
        }
    }
    out
}

impl PhysicalIosService {
    /// Applies the USB default after a discovery pass (plan 2026-12-09 S12): a USB device with no policy,
    /// or whose automatic control ended when it left USB, gets control when the default allows it; an
    /// automatic control whose device is no longer on USB (now Wi-Fi only, or gone) ends at once: its
    /// epoch is bumped, leases and live touches are revoked and its HID is released. A person's own
    /// choices (Disable, Enable) and pauses are never changed here. Before the first pass nothing is
    /// granted, so a device opened before discovery stays read-only.
    async fn apply_usb_control_default(&self, devices: &[PhysicalDeviceInfo]) {
        let Some(decide) = self.usb_control_default.locked().clone() else {
            return;
        };
        // Keyed like a person's choice (`validate_udid` upper-cases), so both meet in one policy.
        // Never auto-grant USB control to a device whose Developer Mode is disabled (#6351).
        let usb: std::collections::HashSet<String> = devices
            .iter()
            .filter(|d| d.transport == TransportKind::Usb && d.developer_mode != Some(false))
            .map(|d| d.udid.to_ascii_uppercase())
            .collect();
        let allowed: Vec<&String> = usb.iter().filter(|udid| decide(udid)).collect();
        let mut ended = Vec::new();
        {
            let mut policies = self.policies.locked();
            for udid in allowed {
                let policy = policies.entry(udid.clone()).or_insert(DevicePolicy {
                    allow_control: false,
                    paused: false,
                    auto_usb: true,
                    pauses: 0,
                });
                if policy.auto_usb {
                    policy.allow_control = true;
                }
            }
            for (udid, policy) in policies.iter_mut() {
                if policy.auto_usb && policy.allow_control && !usb.contains(udid) {
                    policy.allow_control = false;
                    ended.push(udid.clone());
                }
            }
        }
        for udid in ended {
            self.end_device_control(&udid).await;
        }
    }

    /// Ends every control session on one device: epoch, live touches, leases, open sockets, then the
    /// sidecar's lease and HID. The person's policy is left alone. A sidecar that does not confirm
    /// keeps the device in `pending_revokes`, and the next listing asks again.
    pub(super) async fn end_device_control(&self, udid: &str) {
        let epoch = self.bump_control_epoch(udid);
        self.clear_active_live_touches_for_device(udid);
        self.leases.locked().revoke_udid(udid);
        self.revoke_device(udid);
        self.pending_revokes.locked().insert(udid.to_owned());
        self.confirm_revoke(udid, epoch).await;
        let _ = self.backend.release_hid(udid).await;
    }

    async fn confirm_revoke(&self, udid: &str, epoch: u64) {
        match self.backend.revoke_control(udid, epoch).await {
            Ok(()) => {
                self.pending_revokes.locked().remove(udid);
            }
            Err(err) => tracing::warn!(
                code = err.code(),
                "ending control failed at the sidecar; the next listing retries"
            ),
        }
    }

    /// After a complete listing: retries unconfirmed revokes, then ends the control sessions of a
    /// device missing from two listings in a row. One missed listing (a Wi-Fi dropout) changes
    /// nothing, and a person's permission survives, so a replug only needs a new claim.
    async fn end_absent_device_control(&self, devices: &[PhysicalDeviceInfo]) {
        let present: std::collections::HashSet<String> = devices
            .iter()
            .map(|d| d.udid.to_ascii_uppercase())
            .collect();
        let pending: Vec<String> = self.pending_revokes.locked().iter().cloned().collect();
        for udid in pending {
            let epoch = self.control_epoch(&udid);
            self.confirm_revoke(&udid, epoch).await;
        }
        let gone: Vec<String> = {
            let mut missing = self.missing_listings.locked();
            for udid in &present {
                missing.insert(udid.clone(), 0);
            }
            for (udid, count) in missing.iter_mut() {
                if !present.contains(udid) {
                    *count += 1;
                }
            }
            let gone = missing
                .iter()
                .filter(|(_, count)| **count >= ABSENT_AFTER_LISTINGS)
                .map(|(udid, _)| udid.clone())
                .collect();
            missing.retain(|_, count| *count < ABSENT_AFTER_LISTINGS);
            gone
        };
        for udid in gone {
            // Automatic USB control already ended on the first listing without the device.
            if self.device_policy(&udid).allow_control {
                self.end_device_control(&udid).await;
            }
        }
    }

    pub async fn list_devices(&self) -> Result<Vec<PhysicalDeviceInfo>, PhysicalIosError> {
        let _activity = self.activity_gate.read().await;
        self.list_devices_inner(None).await
    }

    pub(super) async fn list_devices_inner(
        &self,
        stream_for: Option<&str>,
    ) -> Result<Vec<PhysicalDeviceInfo>, PhysicalIosError> {
        self.ensure_running()?;
        let mut devices = prefer_usb(match stream_for {
            Some(id) => self.backend.list_devices_for_stream(id).await?,
            None => self.backend.list_devices().await?,
        });
        // A listing for one stream may be partial, so only a full one says a device is gone.
        if stream_for.is_none() {
            self.end_absent_device_control(&devices).await;
        }
        self.apply_usb_control_default(&devices).await;
        self.ensure_running()?;
        *self.last_list_activity.locked() = Some(Instant::now());
        for d in &mut devices {
            let p = self.device_policy(&d.udid);
            d.paused = p.paused || self.backend.is_privacy_curtain_active(&d.udid);
            d.allow_control = p.allow_control && d.developer_mode != Some(false);
            if let Some(host) = self.wifi_hosts.locked().get(&d.udid) {
                d.wifi_host = Some(host);
            }
        }
        Ok(devices)
    }

    /// Returns `true` when any `physical-ios-service` control lease on `id` is stale/idle and
    /// safe to release via CAS without preempting an active human touch or paused device.
    pub async fn can_reclaim_stale_service_lease(&self, id: &str) -> bool {
        let Ok(id) = validate_udid(id) else {
            return false;
        };
        if self.ensure_running().is_err() {
            return false;
        }
        let policy = self.device_policy(&id);
        if policy.paused || !policy.allow_control {
            return false;
        }
        self.backend.can_reclaim_stale_service_lease(&id).await
    }

    /// Checks whether a physical iOS device is ready to open (`device.open`), refusing with
    /// [`PhysicalIosError::DeveloperModeDisabled`] when Developer Mode is off (#6351).
    pub async fn check_open_readiness(&self, id: &str) -> Result<(), PhysicalIosError> {
        let _activity = self.activity_gate.read().await;
        let id = validate_udid(id)?;
        self.ensure_running()?;
        let res = self.backend.check_open_readiness(&id).await;
        if matches!(res, Err(PhysicalIosError::DeveloperModeDisabled)) {
            let revoked = {
                let mut policies = self.policies.locked();
                policies.get_mut(&id).is_some_and(|policy| {
                    if policy.auto_usb && policy.allow_control {
                        policy.allow_control = false;
                        true
                    } else {
                        false
                    }
                })
            };
            if revoked {
                self.end_device_control(&id).await;
            }
        }
        res
    }

    pub(crate) async fn operator_screenshot(
        &self,
        id: &str,
    ) -> Result<PhysicalScreenshot, PhysicalIosError> {
        self.capture(id, InputSource::Operator).await
    }

    pub async fn screenshot_png(&self, id: &str) -> Result<Vec<u8>, PhysicalIosError> {
        self.capture(id, InputSource::Agent)
            .await
            .map(|(png, _)| png)
    }

    async fn capture(
        &self,
        id: &str,
        source: InputSource,
    ) -> Result<PhysicalScreenshot, PhysicalIosError> {
        let _activity = self.activity_gate.read().await;
        let id = validate_udid(id)?;
        self.ensure_for(&id, false, source)?;
        self.has_device_activity.store(true, Ordering::Release);
        self.idle.record_activity_at(&id, Instant::now());
        // Serialize on the same device lock, but never share operator pixels with agent waiters.
        let flights = match source {
            InputSource::Agent => &self.screenshots,
            InputSource::Operator => &self.operator_screenshots,
        };
        let shot = flights
            .run(&id, || async {
                let lock = self.screenshot_lock(&id);
                let _guard = lock.lock().await;
                self.ensure_for(&id, false, source)?;
                match source {
                    InputSource::Agent => {
                        self.ensure_agent_may_see(&id).await?;
                        let png = self.backend.screenshot_png(&id).await?;
                        self.ensure_agent_may_see(&id).await?;
                        Ok((png, None))
                    }
                    InputSource::Operator => self.backend.operator_screenshot(&id).await,
                }
            })
            .await?;
        self.ensure_for(&id, false, source)?;
        Ok(shot)
    }

    pub async fn observe(
        &self,
        id: &str,
        opts: ObserveOptions,
    ) -> Result<ObserveResult, PhysicalIosError> {
        let _activity = self.activity_gate.read().await;
        self.observe_inner(id, opts).await
    }

    pub(super) async fn observe_inner(
        &self,
        id: &str,
        opts: ObserveOptions,
    ) -> Result<ObserveResult, PhysicalIosError> {
        let id = validate_udid(id)?;
        self.ensure(&id, false)?;
        let shot_lock = opts.include_image.then(|| self.screenshot_lock(&id));
        let _shot_guard = match shot_lock.as_ref() {
            Some(lock) => Some(lock.lock().await),
            None => None,
        };
        self.ensure(&id, false)?;
        self.has_device_activity.store(true, Ordering::Release);
        self.idle.record_activity_at(&id, Instant::now());
        let result = self.backend.observe(&id, opts).await?;
        self.observations
            .locked()
            .insert(id.clone(), result.clone());
        self.idle.record_activity_at(&id, Instant::now());
        Ok(result)
    }

    pub async fn wait_stable(
        &self,
        id: &str,
        opts: WaitStableOptions,
    ) -> Result<WaitStableResult, PhysicalIosError> {
        let _activity = self.activity_gate.read().await;
        let id = validate_udid(id)?;
        self.ensure(&id, false)?;
        self.backend.wait_stable(&id, opts).await
    }

    pub async fn wait_auth(
        &self,
        id: &str,
        opts: WaitAuthOptions,
    ) -> Result<WaitAuthResult, PhysicalIosError> {
        let _activity = self.activity_gate.read().await;
        let id = validate_udid(id)?;
        self.ensure(&id, false)?;
        self.backend.wait_auth(&id, opts).await
    }

    pub async fn pair_wifi_with_host(
        &self,
        id: &str,
        wifi_host: Option<&str>,
    ) -> Result<PairWifiResult, PhysicalIosError> {
        let request = PairWifiRequest {
            wifi_host: wifi_host.map(str::to_owned),
            ..Default::default()
        };
        self.pair_wifi_as_asked(id, &request).await
    }

    /// Pairs as a person asked. The caller made sure that a person asked for a tailnet address or
    /// a new trust.
    pub async fn pair_wifi_as_asked(
        &self,
        id: &str,
        request: &PairWifiRequest,
    ) -> Result<PairWifiResult, PhysicalIosError> {
        let _activity = self.activity_gate.read().await;
        let id = validate_udid(id)?;
        self.ensure(&id, false)?;
        let turned_off = self.times_turned_off(&id);
        let verified = request.verify(&self.tailnet).await?;
        let result = self
            .backend
            .pair_verified_wifi(&id, verified.as_ref(), request.renew_trust)
            .await?;
        let asked = verified.as_ref().map(VerifiedWifiHost::host);
        if result.paired
            && let Some(addr) = result.address.as_deref().or(asked)
            && (validate_lan_wifi_host(addr).is_ok() || asked == Some(addr))
        {
            self.wifi_hosts.locked().insert(id.clone(), addr.to_owned());
        }
        if verified.is_some_and(|host| host.is_tailnet())
            && self.times_turned_off(&id) != turned_off
        {
            // The person turned it off while this pairing was running.
            self.forget_tailnet_host(&id).await?;
            return Err(PhysicalIosError::RemoteVpnBlocked);
        }
        Ok(result)
    }

    /// Stops using the tailnet address of a device. An address on the local network stays.
    pub async fn forget_tailnet_host(&self, id: &str) -> Result<(), PhysicalIosError> {
        *self
            .tailnet_turned_off
            .locked()
            .entry(id.to_ascii_uppercase())
            .or_default() += 1;
        self.wifi_hosts.locked().forget_tailnet(id);
        self.backend.forget_tailnet_host(id).await
    }

    /// How often a person turned the tailnet address of this device off.
    fn times_turned_off(&self, id: &str) -> u64 {
        self.tailnet_turned_off
            .locked()
            .get(&id.to_ascii_uppercase())
            .copied()
            .unwrap_or(0)
    }

    #[cfg(test)]
    pub(crate) fn with_tailnet(mut self, tailnet: TailnetGate) -> Self {
        self.tailnet = tailnet;
        self
    }

    pub async fn pair_wifi(&self, id: &str) -> Result<PairWifiResult, PhysicalIosError> {
        self.pair_wifi_with_host(id, None).await
    }

    pub async fn list_apps(&self, id: &str) -> Result<Vec<InstalledAppInfo>, PhysicalIosError> {
        let _activity = self.activity_gate.read().await;
        let id = validate_udid(id)?;
        self.ensure(&id, false)?;
        Ok(self.mark_blocked_apps(self.backend.list_apps(&id).await?))
    }

    pub async fn springboard_icons(
        &self,
        id: &str,
    ) -> Result<SpringBoardIconState, PhysicalIosError> {
        let _activity = self.activity_gate.read().await;
        let id = validate_udid(id)?;
        self.ensure(&id, false)?;
        self.backend.springboard_icons(&id).await
    }

    pub async fn ax_elements(&self, id: &str) -> Result<serde_json::Value, PhysicalIosError> {
        let _activity = self.activity_gate.read().await;
        let id = validate_udid(id)?;
        self.ensure(&id, false)?;
        self.backend.ax_elements(&id).await
    }
}
