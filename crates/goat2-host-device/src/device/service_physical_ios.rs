//! `DeviceService` physical iOS resolution, agent tokens, discovered-device records and control policy.
use super::*;

impl DeviceService {
    pub(crate) fn resolve_physical_ios(
        &self,
    ) -> Result<Arc<crate::physical_ios::PhysicalIosService>, crate::physical_ios::PhysicalIosError>
    {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if guard.shutting_down || !guard.config.enable_device_support {
            return Err(crate::physical_ios::PhysicalIosError::SidecarUnavailable(
                "Device support is off".into(),
            ));
        }
        if let Some(svc) = &guard.physical_ios {
            return Ok(svc.clone());
        }
        let factory = self
            .physical_ios_factory
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let svc = factory()?;
        svc.set_block_sensitive_apps(self.block_sensitive_apps());
        svc.set_protected_apps(self.protected_apps());
        // USB iPhones and iPads not revoked by a person get agent control on discovery (owner 2026-12-09).
        let inner = Arc::downgrade(&self.inner);
        svc.set_usb_control_default(Arc::new(move |udid: &str| {
            inner.upgrade().is_some_and(|inner| {
                let guard = inner.lock().unwrap_or_else(|p| p.into_inner());
                usb_control_allowed(&guard.config, &ios_control_key(udid))
            })
        }));
        guard.physical_ios = Some(svc.clone());
        Ok(svc)
    }

    /// Replace the physical iOS factory and drop the cached service, so the next resolve builds
    /// from `factory` (tests: a failing or fake physical iOS service).
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_physical_ios_factory_for_test(&self, factory: PhysicalIosFactory) {
        *self
            .physical_ios_factory
            .write()
            .unwrap_or_else(|p| p.into_inner()) = factory;
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .physical_ios = None;
    }

    pub(super) fn map_physical_ios_error(
        op: &'static str,
        host: &str,
        device_id: &str,
        err: crate::physical_ios::PhysicalIosError,
    ) -> DeviceError {
        use crate::physical_ios::PhysicalIosError;
        // The sidecar's own reason (sanitized) for an upstream failure, so "Device operation
        // failed" names what failed on the device side.
        let headline = match err.public_detail() {
            Some(detail) => format!("{}: {detail}", err.public_message()),
            None => err.public_message().to_owned(),
        };
        let message = match physical_ios_recovery_hint(err.code()) {
            Some(hint) => format!("{headline} {hint}"),
            None => headline,
        };
        let public = err.public_message();
        match err {
            PhysicalIosError::NotFound => DeviceError::not_found(host, device_id),
            PhysicalIosError::DevicePaused
            | PhysicalIosError::ControlDisabled
            | PhysicalIosError::BlockedBundle
            | PhysicalIosError::Forbidden
            | PhysicalIosError::OperatorOnly
            | PhysicalIosError::Unauthorized => DeviceError::permission_denied(err.code(), message),
            PhysicalIosError::SidecarUnavailable(_) => {
                DeviceError::host_unavailable(host, err.public_message())
            }
            // The person's next step on this machine (Linux usbmuxd), for agents and diagnostics.
            PhysicalIosError::NeedsSetup(recovery) => {
                DeviceError::host_unavailable(host, format!("{public}. {}", recovery.hint()))
            }
            // Timeout, device_busy and lock_state_unknown: retry shortly.
            e if e.retryable() => DeviceError::operation_failed(op, e.code(), message, true),
            _ => DeviceError::operation_failed(op, err.code(), message, false),
        }
    }

    pub(super) async fn lookup_physical_ios_device(
        &self,
        op: &'static str,
        host: &str,
        device_id: &str,
    ) -> Result<Option<(Arc<crate::physical_ios::PhysicalIosService>, DeviceSummary)>, DeviceError>
    {
        if !self.is_enabled_and_active() {
            return Ok(None);
        }
        let (cached, has_phys) = {
            let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            let dev = guard
                .physical_ios_devices
                .iter()
                .find(|d| d.host_id == host && d.id.eq_ignore_ascii_case(device_id))
                .cloned();
            (dev, guard.physical_ios.is_some())
        };
        if let Some(dev) = cached {
            let phys = self
                .resolve_physical_ios()
                .map_err(|e| Self::map_physical_ios_error(op, host, device_id, e))?;
            return Ok(Some((phys, dev)));
        }
        if !has_phys && !self.should_poll_physical_ios_on_list().await {
            return Ok(None);
        }
        let Ok(phys) = self.resolve_physical_ios() else {
            return Ok(None);
        };
        if let Ok(devices) = phys.list_devices().await {
            self.record_physical_ios_devices(&phys, &devices);
            let matched = {
                let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
                guard
                    .physical_ios_devices
                    .iter()
                    .find(|d| d.host_id == host && d.id.eq_ignore_ascii_case(device_id))
                    .cloned()
            };
            if let Some(dev) = matched {
                return Ok(Some((phys, dev)));
            }
        }
        Ok(None)
    }

    pub fn issue_physical_ios_agent_token(
        &self,
        project_id: Option<&str>,
    ) -> Result<String, DeviceError> {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if guard.shutting_down
            || !guard.config.enable_device_support
            || !config_allows_project(&guard.config, project_id)
        {
            return Err(DeviceError::permission_denied(
                "device_access_disabled",
                "Agent device access is turned off.",
            ));
        }
        if let Some((token, _)) = guard
            .physical_ios_agent_tokens
            .iter()
            .find(|(_, pid)| pid.as_deref() == project_id)
        {
            return Ok(token.clone());
        }
        loop {
            let token = format!(
                "{}{}",
                uuid::Uuid::new_v4().simple(),
                uuid::Uuid::new_v4().simple()
            );
            if token != self.ui_token && !guard.physical_ios_agent_tokens.contains_key(&token) {
                guard
                    .physical_ios_agent_tokens
                    .insert(token.clone(), project_id.map(str::to_owned));
                return Ok(token);
            }
        }
    }

    pub(crate) fn verify_physical_ios_agent_token(&self, presented: &str) -> Option<String> {
        if presented.is_empty()
            || crate::http_guard::constant_time_token_eq(presented, &self.ui_token)
        {
            return None;
        }
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if guard.shutting_down || !guard.config.enable_device_support {
            return None;
        }
        let mut result = None;
        for (token, pid) in &guard.physical_ios_agent_tokens {
            if crate::http_guard::constant_time_token_eq(presented, token)
                && config_allows_project(&guard.config, pid.as_deref())
            {
                result = Some(
                    pid.as_ref()
                        .map_or_else(|| "agent:default".to_owned(), |p| format!("agent:{p}")),
                );
            }
        }
        result
    }

    pub(crate) fn record_physical_ios_devices(
        &self,
        phys: &Arc<crate::physical_ios::PhysicalIosService>,
        devices: &[crate::physical_ios::PhysicalDeviceInfo],
    ) {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if guard.shutting_down
            || !guard.config.enable_device_support
            || !guard
                .physical_ios
                .as_ref()
                .is_some_and(|cur| Arc::ptr_eq(cur, phys))
        {
            return;
        }
        let mut seen = std::collections::HashSet::new();
        guard.physical_ios_devices = devices
            .iter()
            .filter(|d| seen.insert(d.udid.clone()))
            .map(|d| DeviceSummary {
                host_id: LOCAL_DEVICE_HOST_ID.to_owned(),
                id: d.udid.clone(),
                platform: DevicePlatform::Ios,
                name: d.name.clone(),
                version: d.ios_version.clone(),
                booted: true,
                physical: true,
                transport: Some(
                    match d.transport {
                        crate::physical_ios::TransportKind::Usb => "usb",
                        crate::physical_ios::TransportKind::Wifi => "wifi",
                    }
                    .to_owned(),
                ),
                paused: Some(d.paused),
                allow_control: Some(d.allow_control),
                locked: d.locked,
                wait_auth: guard
                    .physical_ios_wait_auth
                    .get(&d.udid.to_ascii_uppercase())
                    .cloned(),
            })
            .collect();
        let prev = guard.state.clone();
        let mut next = prev.clone();
        next.devices.retain(|d| {
            !(d.host_id == LOCAL_DEVICE_HOST_ID && d.platform == DevicePlatform::Ios && d.physical)
        });
        next.devices.extend(guard.physical_ios_devices.clone());
        let mut keys = std::collections::HashSet::new();
        next.devices
            .retain(|d| keys.insert((d.host_id.clone(), d.id.clone())));
        next.revision += 1;
        let next = with_boot_records(&prev, next, true);
        self.agent_releaser.track(&prev.sessions, &next.sessions);
        guard.state = next;
        let _ = self.emit_state(&guard.state);
    }

    /// Synchronize physical iOS `paused` / `allowControl` policy changes into `DeviceServiceState`
    /// and broadcast an SSE update so Web panels never display stale policy state.
    pub(crate) fn update_physical_ios_policy(
        &self,
        udid: &str,
        paused: Option<bool>,
        allow_control: Option<bool>,
    ) {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if guard.shutting_down || !guard.config.enable_device_support {
            return;
        }
        let key = udid.to_ascii_uppercase();
        let mut changed = false;
        if paused == Some(false) && guard.physical_ios_wait_auth.remove(&key).is_some() {
            changed = true;
        }
        for d in &mut guard.physical_ios_devices {
            if d.id.eq_ignore_ascii_case(udid) {
                if let Some(p) = paused {
                    if d.paused != Some(p) {
                        d.paused = Some(p);
                        changed = true;
                    }
                    if !p && d.wait_auth.take().is_some() {
                        changed = true;
                    }
                }
                if let Some(ac) = allow_control
                    && d.allow_control != Some(ac)
                {
                    d.allow_control = Some(ac);
                    changed = true;
                }
            }
        }
        for d in &mut guard.state.devices {
            if d.host_id == LOCAL_DEVICE_HOST_ID
                && d.platform == DevicePlatform::Ios
                && d.physical
                && d.id.eq_ignore_ascii_case(udid)
            {
                if let Some(p) = paused {
                    if d.paused != Some(p) {
                        d.paused = Some(p);
                        changed = true;
                    }
                    if !p && d.wait_auth.take().is_some() {
                        changed = true;
                    }
                }
                if let Some(ac) = allow_control
                    && d.allow_control != Some(ac)
                {
                    d.allow_control = Some(ac);
                    changed = true;
                }
            }
        }
        if changed {
            guard.state.revision += 1;
            let _ = self.emit_state(&guard.state);
        }
    }

    /// Track active on-device authentication wait state for a physical iOS UDID and broadcast SSE.
    pub(crate) fn set_physical_ios_wait_auth(&self, udid: &str, wait_auth: Option<DeviceWaitAuth>) {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if guard.shutting_down || !guard.config.enable_device_support {
            return;
        }
        let key = udid.to_ascii_uppercase();
        let mut changed = match &wait_auth {
            Some(wa) => {
                guard
                    .physical_ios_wait_auth
                    .insert(key, wa.clone())
                    .as_ref()
                    != Some(wa)
            }
            None => guard.physical_ios_wait_auth.remove(&key).is_some(),
        };
        for d in &mut guard.physical_ios_devices {
            if d.id.eq_ignore_ascii_case(udid) && d.wait_auth != wait_auth {
                d.wait_auth = wait_auth.clone();
                changed = true;
            }
        }
        for d in &mut guard.state.devices {
            if d.host_id == LOCAL_DEVICE_HOST_ID
                && d.platform == DevicePlatform::Ios
                && d.physical
                && d.id.eq_ignore_ascii_case(udid)
                && d.wait_auth != wait_auth
            {
                d.wait_auth = wait_auth.clone();
                changed = true;
            }
        }
        if changed {
            guard.state.revision += 1;
            let _ = self.emit_state(&guard.state);
        }
    }

    /// Publish a physical iOS device's authoritative pause/control policy to
    /// `/api/device/state` and SSE right after an operator flips it (GAP-2), including after a
    /// partial failure where the policy already changed.
    pub(crate) fn sync_physical_ios_policy(
        &self,
        phys: &Arc<crate::physical_ios::PhysicalIosService>,
        id: &str,
    ) {
        let policy = phys.device_policy(id);
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if guard.shutting_down
            || !guard
                .physical_ios
                .as_ref()
                .is_some_and(|cur| Arc::ptr_eq(cur, phys))
        {
            return;
        }
        let mut changed = false;
        let mut apply = |d: &mut DeviceSummary| {
            if d.paused != Some(policy.paused) || d.allow_control != Some(policy.allow_control) {
                d.paused = Some(policy.paused);
                d.allow_control = Some(policy.allow_control);
                changed = true;
            }
        };
        guard
            .physical_ios_devices
            .iter_mut()
            .filter(|d| d.id.eq_ignore_ascii_case(id))
            .for_each(&mut apply);
        guard
            .state
            .devices
            .iter_mut()
            .filter(|d| {
                d.host_id == LOCAL_DEVICE_HOST_ID
                    && d.platform == DevicePlatform::Ios
                    && d.physical
                    && d.id.eq_ignore_ascii_case(id)
            })
            .for_each(&mut apply);
        if !changed {
            return;
        }
        guard.state.revision += 1;
        let _ = self.emit_state(&guard.state);
    }

    /// Returns `true` when an existing `"physical-ios-service"` control lease on `device_id` is
    /// stale/idle (no active human touch or in-flight input, not paused, control allowed) and
    /// safe for an agent claim to release via CAS.
    pub async fn can_reclaim_stale_physical_ios_service_lease(&self, device_id: &str) -> bool {
        let (phys, resolved_id) = {
            let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            if guard.shutting_down || !guard.config.enable_device_support {
                return false;
            }
            let resolved = resolve_device_alias_locked(&guard, LOCAL_DEVICE_HOST_ID, device_id);
            let matching: Vec<_> = guard
                .state
                .devices
                .iter()
                .filter(|d| {
                    d.host_id == LOCAL_DEVICE_HOST_ID
                        && (d.id.eq_ignore_ascii_case(device_id)
                            || d.id.eq_ignore_ascii_case(&resolved))
                })
                .collect();
            if matching.is_empty()
                || matching.iter().any(|d| d.paused == Some(true))
                || matching
                    .iter()
                    .any(|d| d.physical && d.allow_control != Some(true))
            {
                return false;
            }
            (guard.physical_ios.clone(), resolved)
        };
        match phys {
            Some(phys) => phys.can_reclaim_stale_service_lease(&resolved_id).await,
            // No active PhysicalIosService in this host process => no in-flight operator touch;
            // any daemon-side `physical-ios-service` lease is orphaned from a prior process.
            None => true,
        }
    }
}
