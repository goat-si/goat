//! `DeviceService` device shutdown and erase, detail, actions, screenshots, agent targets and thread release.
use super::*;

impl DeviceService {
    /// An Android emulator session whose `emulator-*` serial is no longer listed as running has
    /// already exited (killed outside GOAT); closing it needs no shutdown.
    pub(super) fn android_emulator_already_exited(
        devices: &[DeviceSummary],
        session: &DeviceSession,
    ) -> bool {
        session.platform == DevicePlatform::Android
            && operations::is_android_emulator_serial(&session.device_id)
            && !devices
                .iter()
                .any(|d| d.host_id == session.host_id && d.id == session.device_id && d.booted)
    }

    /// The `emulator-*` serial recorded when a session was opened by AVD name, whether or not that
    /// emulator is still running.
    pub(super) fn recorded_android_avd_serial(
        &self,
        host_id: &str,
        avd_name: &str,
    ) -> Option<String> {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .android_avd_aliases
            .get(&(host_id.to_owned(), avd_name.to_owned()))
            .cloned()
    }

    pub async fn shutdown_device(
        &self,
        host_id: Option<&str>,
        device_id: &str,
    ) -> Result<(), DeviceError> {
        self.shutdown_device_with_policy(host_id, device_id, ShutdownPolicy::OwnedOnly)
            .await
    }

    pub async fn shutdown_device_explicit(
        &self,
        host_id: Option<&str>,
        device_id: &str,
    ) -> Result<(), DeviceError> {
        self.shutdown_device_with_policy(host_id, device_id, ShutdownPolicy::ExplicitUserStop)
            .await
    }

    pub(super) async fn prepare_shutdown_device(
        &self,
        host_id: Option<&str>,
        device_id: &str,
        policy: ShutdownPolicy,
    ) -> Result<(LocalHostReady, DeviceSummary), DeviceError> {
        let host = Self::ensure_local_host_id(host_id)?;
        let canonical_id = self.resolve_device_alias(host, device_id);
        let device_id = canonical_id.as_str();
        {
            let inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(device) = inner
                .state
                .devices
                .iter()
                .find(|d| d.host_id == host && d.id == device_id && d.physical)
            {
                return Err(DeviceError::action_unavailable(
                    "shutdown",
                    device.platform,
                    "unsupported",
                ));
            }
        }
        if !operations::is_android_emulator_serial(device_id) {
            operations::validate_simulator_uuid(device_id)?;
        }
        let (ready, device) = self.resolve_device(host_id, device_id).await?;
        if device.physical {
            return Err(DeviceError::action_unavailable(
                "shutdown",
                device.platform,
                "unsupported",
            ));
        }
        match device.platform {
            DevicePlatform::Ios => {
                operations::validate_simulator_uuid(&device.id)?;
                if policy == ShutdownPolicy::OwnedOnly && !self.is_booted_by_goat(&device) {
                    return Err(DeviceError::action_unavailable(
                        "shutdown",
                        device.platform,
                        "unsupported",
                    ));
                }
            }
            DevicePlatform::Android => {
                if !operations::is_android_emulator_serial(&device.id)
                    || (policy == ShutdownPolicy::OwnedOnly && !self.is_booted_by_goat(&device))
                {
                    return Err(DeviceError::action_unavailable(
                        "shutdown",
                        device.platform,
                        "unsupported",
                    ));
                }
            }
        }
        Ok((ready, device))
    }

    pub(super) async fn shutdown_device_with_policy(
        &self,
        host_id: Option<&str>,
        device_id: &str,
        policy: ShutdownPolicy,
    ) -> Result<(), DeviceError> {
        let _hub_lease = self.acquire_hub_lease().await;
        let (ready, device) = self
            .prepare_shutdown_device(host_id, device_id, policy)
            .await?;
        let running = device.platform != DevicePlatform::Android
            || self
                .confirm_emulator_before_shutdown(&ready, &device)
                .await?;
        if running {
            if device.platform == DevicePlatform::Android {
                self.android_keep_awake.restore_now(&device.id).await;
            }
            operations::shutdown_device(
                self.host.http(),
                &ready.origin,
                &device.host_id,
                &device.id,
                device.platform,
            )
            .await?;
        }
        self.mark_device_stopped(&device.host_id, &device.id);
        if !device.physical && device.host_id == LOCAL_DEVICE_HOST_ID {
            let operator_paused = self
                .inner
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .paused_devices
                .iter()
                .any(|(h, id)| h == &device.host_id && id.eq_ignore_ascii_case(&device.id));
            if !operator_paused && let Some(bridge) = self.phone_bridge() {
                bridge.clear_ephemeral_pause(&device.id).await;
            }
        }
        let _ = self.refresh(&ready).await;
        Ok(())
    }

    pub async fn erase_device(
        &self,
        host_id: Option<&str>,
        device_id: &str,
    ) -> Result<(), DeviceError> {
        let _hub_lease = self.acquire_hub_lease().await;
        // Strict UUID + discovered iOS simulator check so bulk simctl selectors ("all", "booted") can never execute.
        operations::validate_simulator_uuid(device_id)?;
        let (ready, device) = self.resolve_device(host_id, device_id).await?;
        if device.platform != DevicePlatform::Ios || device.physical {
            return Err(DeviceError::action_unavailable(
                "erase",
                device.platform,
                "unsupported",
            ));
        }
        operations::erase_device(
            self.host.http(),
            Some(&ready.origin),
            &device.host_id,
            &device.id,
            device.platform,
            device.booted,
        )
        .await?;
        self.mark_device_stopped(&device.host_id, &device.id);
        if !device.physical && device.host_id == LOCAL_DEVICE_HOST_ID {
            let operator_paused = self
                .inner
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .paused_devices
                .iter()
                .any(|(h, id)| h == &device.host_id && id.eq_ignore_ascii_case(&device.id));
            if !operator_paused && let Some(bridge) = self.phone_bridge() {
                bridge.clear_ephemeral_pause(&device.id).await;
            }
        }
        let _ = self.refresh(&ready).await;
        Ok(())
    }

    pub(super) async fn resolve_device(
        &self,
        host_id: Option<&str>,
        device_id: &str,
    ) -> Result<(LocalHostReady, DeviceSummary), DeviceError> {
        let host = Self::ensure_local_host_id(host_id)?;
        operations::validate_udid(device_id)?;
        // The hub and adb never see a companion phone, so nothing here may start them for one.
        if is_companion_phone(device_id) {
            return Err(DeviceError::action_unavailable(
                "action",
                DevicePlatform::Android,
                "companion_phone",
            ));
        }
        let ready = self.readiness(Some(host)).await?;
        let state = self.state().await;
        let resolved = self.resolve_device_alias(host, device_id);
        if let Some(dev) = state
            .devices
            .iter()
            .find(|d| d.host_id == host && d.id == resolved)
            .cloned()
        {
            return Ok((ready, dev));
        }
        let refreshed = self.refresh(&ready).await?;
        let resolved = self.resolve_device_alias(host, device_id);
        let dev = refreshed
            .devices
            .into_iter()
            .find(|d| d.host_id == host && d.id == resolved)
            .ok_or_else(|| DeviceError::not_found(host, device_id))?;
        Ok((ready, dev))
    }

    pub async fn detail(
        &self,
        host_id: Option<&str>,
        device_id: &str,
    ) -> Result<DeviceDetail, DeviceError> {
        let _hub_lease = self.acquire_hub_lease().await;
        let (ready, device) = self
            .resolve_simctl_or_adb_device("detail", host_id, device_id)
            .await?;
        operations::read_detail(&ready.helpers, &device.host_id, device.platform, &device.id).await
    }

    /// [Self::resolve_device] for what runs as `xcrun simctl` or adb commands. A physical iPhone has
    /// none, and a UDID handed to simctl fails with a misleading error or an empty answer. Refuse from
    /// the known physical rows before starting the hub, and again after resolving.
    async fn resolve_simctl_or_adb_device(
        &self,
        operation: &'static str,
        host_id: Option<&str>,
        device_id: &str,
    ) -> Result<(LocalHostReady, DeviceSummary), DeviceError> {
        let host = Self::ensure_local_host_id(host_id)?;
        if self.is_known_physical_ios(host, device_id) {
            return Err(DeviceError::action_unavailable(
                operation,
                DevicePlatform::Ios,
                "unsupported",
            ));
        }
        let (ready, device) = self.resolve_device(host_id, device_id).await?;
        operations::refuse_physical_ios(operation, &device)?;
        Ok((ready, device))
    }

    pub async fn run_action(
        &self,
        mut input: DeviceActionInput,
    ) -> Result<DeviceDetail, DeviceError> {
        let _hub_lease = self.acquire_hub_lease().await;
        let (ready, device) = self
            .resolve_simctl_or_adb_device("action", input.host_id(), input.device_id())
            .await?;
        if input.device_id() != device.id {
            input.set_device_id(device.id.clone());
        }
        operations::run_action(
            &ready.helpers,
            ready.node_path.as_deref(),
            device.platform,
            &input,
        )
        .await?;
        operations::read_detail(&ready.helpers, &device.host_id, device.platform, &device.id).await
    }

    pub(super) fn is_known_physical_ios(&self, host: &str, device_id: &str) -> bool {
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let matches = |d: &DeviceSummary| {
            d.host_id == host
                && d.id.eq_ignore_ascii_case(device_id)
                && d.platform == DevicePlatform::Ios
                && d.physical
        };
        guard.physical_ios_devices.iter().any(matches) || guard.state.devices.iter().any(matches)
    }

    pub async fn screenshot(
        &self,
        host_id: Option<&str>,
        device_id: &str,
    ) -> Result<DeviceScreenshot, DeviceError> {
        let _hub_lease = self.acquire_hub_lease().await;
        let host = Self::ensure_local_host_id(host_id)?;
        operations::validate_udid(device_id)?;
        if let Some((phys, device)) = self
            .lookup_physical_ios_device("screenshot", host, device_id)
            .await?
        {
            let png = phys
                .screenshot_png(&device.id)
                .await
                .map_err(|e| Self::map_physical_ios_error("screenshot", host, &device.id, e))?;
            return operations::screenshot_from_png_bytes(&png);
        }
        let (ready, device) = self.resolve_device(host_id, device_id).await?;
        operations::screenshot(self.host.http(), &ready.origin, &device).await
    }

    /// [Self::screenshot] for an agent: refused while an app that agents stay out of is on the
    /// screen, before and after the picture, and while an Android phone does not say what is.
    pub async fn screenshot_for_agent(
        &self,
        host_id: Option<&str>,
        device_id: &str,
    ) -> Result<DeviceScreenshot, DeviceError> {
        let host = Self::ensure_local_host_id(host_id)?;
        operations::validate_udid(device_id)?;
        let guarded = self.phone_guards.has_app_rules()
            && self
                .lookup_physical_ios_device("screenshot", host, device_id)
                .await?
                .is_none();
        if !guarded {
            // An iPhone or iPad is checked by its own service.
            return self.screenshot(host_id, device_id).await;
        }
        let (_, device) = self.resolve_device(host_id, device_id).await?;
        if device.platform != DevicePlatform::Android {
            return self.screenshot(host_id, device_id).await;
        }
        self.agent_may_see_android(host, &device.id).await?;
        let shot = self.screenshot(host_id, &device.id).await?;
        self.agent_may_see_android(host, &device.id).await?;
        Ok(shot)
    }

    async fn agent_may_see_android(&self, host: &str, serial: &str) -> Result<(), DeviceError> {
        use crate::physical_ios::PhysicalIosError;
        let refused = match self.host.android_tools().apps_on_screen(serial).await {
            None => PhysicalIosError::ForegroundUnknown,
            Some(apps) if apps.iter().any(|app| self.phone_guards.denies(app)) => {
                PhysicalIosError::BlockedBundle
            }
            Some(_) => return Ok(()),
        };
        Err(Self::map_physical_ios_error(
            "screenshot",
            host,
            serial,
            refused,
        ))
    }

    pub(super) fn is_physical_ios_target(
        &self,
        target: &AgentSessionTarget,
        issued_config: Option<&Path>,
    ) -> bool {
        let phys_dir = physical_ios_agent_configs_dir(&self.data_dir);
        if issued_config.is_some_and(|p| p.starts_with(&phys_dir)) {
            return true;
        }
        if physical_ios_agent_config_paths(
            &self.data_dir,
            &target.thread_id,
            &target.host_id,
            &target.device_id,
        )
        .iter()
        .any(|path| path.is_file())
        {
            return true;
        }
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard
            .physical_ios_devices
            .iter()
            .any(|d| d.host_id == target.host_id && d.id.eq_ignore_ascii_case(&target.device_id))
            || guard.state.devices.iter().any(|d| {
                d.host_id == target.host_id
                    && d.id.eq_ignore_ascii_case(&target.device_id)
                    && d.physical
                    && d.platform == DevicePlatform::Ios
            })
    }

    pub(super) async fn write_physical_ios_agent_config(
        &self,
        thread_id: &str,
        host: &str,
        udid: &str,
        project_id: Option<&str>,
        token: &str,
    ) -> Result<PathBuf, DeviceError> {
        use tokio::io::AsyncWriteExt;

        let dir = physical_ios_agent_configs_dir(&self.data_dir);
        tokio::fs::create_dir_all(&dir).await.map_err(|err| {
            DeviceError::operation_failed(
                "agent_target",
                "config_failed",
                format!("Could not create physical iOS config directory: {err}"),
                true,
            )
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            tokio::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))
                .await
                .map_err(|err| {
                    DeviceError::operation_failed(
                        "agent_target",
                        "config_failed",
                        format!(
                            "Could not set permissions on physical iOS config directory: {err}"
                        ),
                        true,
                    )
                })?;
        }
        let session = agent_device_session(thread_id, host, udid);
        let scope = project_id.unwrap_or("default");
        let path = physical_ios_agent_config_path(&self.data_dir, thread_id, host, udid);
        let tmp = dir.join(format!(
            "physical-ios-{session}.{}.tmp",
            uuid::Uuid::new_v4().simple()
        ));
        let base_url = self.local_host_base_url();
        let mut config_obj = serde_json::json!({
            "udid": udid,
            "hostId": host,
            "threadId": thread_id,
            "projectId": project_id,
            "projectScope": scope,
            "basePath": format!("/api/device/physical-ios/{udid}"),
            "bearerToken": token,
        });
        if let Some(base_url) = base_url
            && let Some(map) = config_obj.as_object_mut()
        {
            map.insert("baseUrl".to_owned(), serde_json::Value::String(base_url));
        }
        let payload = serde_json::to_vec_pretty(&config_obj).map_err(|err| {
            DeviceError::operation_failed(
                "agent_target",
                "config_failed",
                format!("Could not encode physical iOS agent config: {err}"),
                false,
            )
        })?;
        let mut opts = tokio::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            opts.mode(0o600);
        }
        let mut file = opts.open(&tmp).await.map_err(|err| {
            DeviceError::operation_failed(
                "agent_target",
                "config_failed",
                format!("Could not create physical iOS agent config: {err}"),
                true,
            )
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Err(err) = file
                .set_permissions(std::fs::Permissions::from_mode(0o600))
                .await
            {
                drop(file);
                let _ = tokio::fs::remove_file(&tmp).await;
                return Err(DeviceError::operation_failed(
                    "agent_target",
                    "config_failed",
                    format!("Could not set permissions on physical iOS agent config: {err}"),
                    true,
                ));
            }
        }
        if let Err(err) = file.write_all(&payload).await {
            drop(file);
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(DeviceError::operation_failed(
                "agent_target",
                "config_failed",
                format!("Could not write physical iOS agent config: {err}"),
                true,
            ));
        }
        if let Err(err) = file.sync_all().await {
            drop(file);
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(DeviceError::operation_failed(
                "agent_target",
                "config_failed",
                format!("Could not sync physical iOS agent config: {err}"),
                true,
            ));
        }
        drop(file);
        if let Err(err) = tokio::fs::rename(&tmp, &path).await {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(DeviceError::operation_failed(
                "agent_target",
                "config_failed",
                format!("Could not persist physical iOS agent config: {err}"),
                true,
            ));
        }
        Ok(path)
    }

    pub async fn agent_target(
        &self,
        thread_id: &str,
        host_id: &str,
        device_id: &str,
        platform: DevicePlatform,
        project_id: Option<&str>,
    ) -> Result<AgentDeviceTargetInfo, DeviceError> {
        let _hub_lease = self.acquire_hub_lease().await;
        let host = Self::ensure_local_host_id(Some(host_id))?;
        operations::validate_udid(device_id)?;
        let canonical_id = self.resolve_device_alias(host, device_id);
        let device_id = canonical_id.as_str();
        if platform == DevicePlatform::Ios
            && let Some((_phys, device)) = self
                .lookup_physical_ios_device("agent_target", host, device_id)
                .await?
        {
            if !self.agent_access_allowed_for(project_id).await {
                return Err(DeviceError::permission_denied(
                    "device_access_disabled",
                    "Agent device access is turned off.",
                ));
            }
            let token = self.issue_physical_ios_agent_token(project_id)?;
            let config_path = self
                .write_physical_ios_agent_config(thread_id, host, &device.id, project_id, &token)
                .await?;
            let target = AgentSessionTarget::new(thread_id, host, &device.id);
            self.agent_releaser
                .record_target_config(&target, config_path.clone());
            let cfg_str = config_path.to_string_lossy().into_owned();
            let base_path = format!("/api/device/physical-ios/{}", device.id);
            let endpoint_summary = match self.local_host_base_url() {
                Some(base_url) => format!("baseUrl: {base_url}, basePath: {base_path}"),
                None => format!("basePath: {base_path}"),
            };
            let target_args = vec![
                "--platform".to_owned(),
                "ios".to_owned(),
                "--physical".to_owned(),
                "--udid".to_owned(),
                device.id.clone(),
                "--config".to_owned(),
                cfg_str.clone(),
            ];
            let quick_start = format!(
                "The user is watching {} ({}) in the Device panel.\n\
                 Physical iOS/iPadOS uses GOAT's CoreDevice Phone Use bridge (drive with screen.phone() inside goat_screen_run, or call the bridge endpoints below).\n\
                 Scoped agent credentials are stored in {cfg_str} (mode 0600, {endpoint_summary}).\n\
                 Core endpoints:\n\
                 - POST {base_path}/observe          (optional booleans: includeOcr, includeAx, axIncludeFrames, includeImage, includeGrid; empty {{}} allowed)\n\
                 - POST {base_path}/act              (body: {{\"command\": {{\"type\": \"...\", ...}}}} — e.g. {{\"command\": {{\"type\": \"launchApp\", \"bundleId\": \"com.apple.Preferences\"}}}}, {{\"command\": {{\"type\": \"tap\", \"x\": 0.5, \"y\": 0.5}}}}, {{\"command\": {{\"type\": \"tapRef\", \"refId\": \"@e1\"}}}}, {{\"command\": {{\"type\": \"typeText\", \"text\": \"hello\"}}}} [PasteboardCmdV default], axPress, swipe, keyPress, button)\n\
                 - POST {base_path}/wait-stable      (wait for UI settle)\n\
                 - POST {base_path}/wait-auth        (pause for Face ID / Touch ID / passcode and auto-resume)\n\
                 - GET  {base_path}/screenshot       (or call goat_device_screenshot)\n\
                 Tier 1 (Default — Hands-Free Execution): Assume the user cannot touch their phone. Exhaust permitted tools end-to-end; sensitive-app blocking is opt-in (off by default once agent control is enabled).\n\
                 For Korean/CJK/Unicode text on physical iOS, PasteboardCmdV is default; verify committed state via observe/screenshot readback.",
                device.name, device.version
            );
            return Ok(AgentDeviceTargetInfo {
                command: "physical-ios-bridge".to_owned(),
                target_args,
                quick_start,
            });
        }
        {
            let _lifecycle = self.lifecycle_lock.lock().await;
            if !self.agent_access_allowed_for(project_id).await {
                return Err(DeviceError::permission_denied(
                    "device_access_disabled",
                    "Agent device access is turned off.",
                ));
            }
            let summary = self.host.summary().await;
            if !summary.platforms.iter().any(|p| p.available) {
                return Err(DeviceError::host_unavailable(
                    host,
                    "Device support needs an available iOS Simulator or Android toolchain on this host.",
                ));
            }
            let session_open = self
                .inner
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .state
                .sessions
                .iter()
                .any(|s| s.thread_id == thread_id && s.host_id == host && s.device_id == device_id);
            if !session_open {
                return Err(DeviceError::operation_failed(
                    "agent_target",
                    "device_not_open",
                    "The device session is not open for this thread.",
                    false,
                ));
            }
        }
        let state = self.state().await;
        let device = state
            .devices
            .into_iter()
            .find(|d| d.host_id == host && d.id == device_id)
            .unwrap_or_else(|| DeviceSummary {
                host_id: host.to_owned(),
                id: device_id.to_owned(),
                platform,
                name: device_id.to_owned(),
                version: String::new(),
                booted: true,
                physical: false,
                transport: None,
                paused: None,
                allow_control: None,
                locked: None,
                wait_auth: None,
            });
        let quick_start = device_quick_start(&device);
        Ok(AgentDeviceTargetInfo {
            command: String::new(),
            target_args: Vec::new(),
            quick_start,
        })
    }

    pub async fn release_thread(&self, thread_id: &str) {
        self.release_thread_if(thread_id, || true).await;
    }

    /// Immediately pauses and revokes every active phone automation session when a host-wide
    /// Computer Use Emergency Stop fires: physical iOS and Android, iOS Simulators, Android
    /// Emulators, and devices on another host. Returns the halted threads.
    pub async fn emergency_stop_physical_sessions(&self) -> Vec<String> {
        // First, so a resume that still waits for a companion phone's answer comes to nothing.
        #[cfg(feature = "native-rust-ios")]
        self.raise_all_android_bridge_pauses();
        let (phys, ios_udids, halted_threads) = {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            let had_tokens = !guard.physical_ios_agent_tokens.is_empty();
            guard.physical_ios_agent_tokens.clear();
            guard.physical_ios_wait_auth.clear();
            let physical_ids: std::collections::HashSet<(String, String)> = guard
                .state
                .devices
                .iter()
                .filter(|d| d.physical)
                .map(|d| (d.host_id.clone(), d.id.clone()))
                .collect();
            // Every device with a live session is halted too, whatever it is (iOS Simulator,
            // Android Emulator, physical) and wherever it runs (this host or another one).
            let session_ids: std::collections::HashSet<(String, String)> = guard
                .state
                .sessions
                .iter()
                .map(|s| (s.host_id.clone(), s.device_id.clone()))
                .collect();
            let mut threads: Vec<String> = guard
                .state
                .sessions
                .iter()
                .map(|s| s.thread_id.clone())
                .collect();
            threads.sort();
            threads.dedup();
            let udids: Vec<String> = guard
                .physical_ios_devices
                .iter()
                .map(|d| d.id.clone())
                .collect();
            for d in &mut guard.physical_ios_devices {
                d.paused = Some(true);
                d.wait_auth = None;
            }
            for d in &mut guard.state.devices {
                if d.physical || session_ids.contains(&(d.host_id.clone(), d.id.clone())) {
                    d.paused = Some(true);
                    d.wait_auth = None;
                }
            }
            // Kept across discovery refreshes until the operator resumes (overlay_paused_devices).
            guard.paused_devices.extend(session_ids.iter().cloned());
            let halted_android: Vec<(String, String)> = guard
                .state
                .devices
                .iter()
                .filter(|d| d.physical && d.platform == DevicePlatform::Android)
                .map(|d| (d.host_id.clone(), d.id.clone()))
                .collect();
            // Counted again where it is recorded: a resume begins before both or after both.
            #[cfg(feature = "native-rust-ios")]
            self.raise_all_android_bridge_pauses();
            guard.paused_devices.extend(halted_android.iter().cloned());
            let phys = if had_tokens || !udids.is_empty() || guard.physical_ios.is_some() {
                guard.physical_ios.clone()
            } else {
                None
            };
            if !udids.is_empty()
                || !halted_android.is_empty()
                || !physical_ids.is_empty()
                || !session_ids.is_empty()
                || !threads.is_empty()
            {
                guard.state.revision += 1;
                let _ = self.emit_state(&guard.state);
            }
            (phys, udids, threads)
        };
        if let Some(phys) = phys {
            phys.revoke_agent_sessions_and_fence().await;
            for udid in &ios_udids {
                let _ = phys.pause(udid).await;
            }
        }
        remove_all_physical_ios_agent_configs(&self.data_dir);
        halted_threads
    }

    /// Release all device sessions owned by `thread_id`, re-checking `still_applies` under
    /// `close_lock` so a thread that un-settles or reopens a device while waiting on the lock
    /// is never clobbered.
    pub async fn release_thread_if<F>(&self, thread_id: &str, still_applies: F)
    where
        F: FnOnce() -> bool,
    {
        let _ = self
            .close_if(
                DeviceCloseInput {
                    host_id: None,
                    thread_id: thread_id.to_owned(),
                    device_id: None,
                    shutdown: Some(false),
                },
                still_applies,
            )
            .await;
    }

    pub async fn shutdown_all(&self) {
        let early_phys = {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            guard.shutting_down = true;
            guard.physical_ios_devices.clear();
            guard.physical_ios_agent_tokens.clear();
            guard.android_avd_aliases.clear();
            clear_android_control_grants_locked(&mut guard);
            guard.physical_ios.take()
        };
        self.stop_media();
        if let Some(phys) = &early_phys {
            phys.revoke_sessions();
        }
        for slot in [&self.idle_sweeper, &self.presence_watch] {
            if let Some(handle) = slot.lock().unwrap_or_else(|p| p.into_inner()).take() {
                handle.abort();
            }
        }
        let _lifecycle = self.lifecycle_lock.lock().await;
        let late_phys = self
            .inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .physical_ios
            .take();
        if let Some(phys) = early_phys {
            phys.shutdown().await;
        }
        if let Some(phys) = late_phys {
            phys.shutdown().await;
        }
        #[cfg(feature = "native-rust-ios")]
        if let Some(daemon) = &self.shared_phone_daemon {
            daemon.shutdown().await;
        }
        // Put every Android phone's screen settings back before the host goes away.
        let _ = tokio::time::timeout(
            Duration::from_secs(15),
            self.android_keep_awake.restore_all(),
        )
        .await;
        self.host.shutdown().await;
        remove_all_physical_ios_agent_configs(&self.data_dir);
    }
}
