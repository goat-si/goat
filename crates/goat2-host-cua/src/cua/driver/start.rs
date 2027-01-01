//! Starting a [CuaDriver]: the public constructors and the shared helper session start.

use super::*;

impl CuaDriver {
    /// The wire transport backing this running driver.
    pub fn transport(&self) -> DriverTransport {
        match &self.backend {
            DriverBackend::McpStdio(_) => DriverTransport::McpStdio,
            DriverBackend::EmbeddedDaemon(_) => DriverTransport::EmbeddedDaemon,
        }
    }

    /// The macOS helper owns the native cursor when this driver was launched through it.
    pub fn helper_owns_overlay(&self) -> bool {
        self.helper.is_some()
    }

    /// Write `manifest_text` to the private state dir, start the driver and check its version.
    pub async fn start(launch: &DriverLaunch, manifest_text: &str) -> Result<Self, CuaError> {
        Self::start_with_callbacks(launch, manifest_text, None).await
    }

    /// Start the driver with explicit `--compact` / `--read-only` MCP session flags enforced on
    /// both the Rust transport layer and GOAT's Swift helper (never forwarded to external
    /// `cua-driver` argv).
    pub async fn start_with_mcp_flags(
        launch: &DriverLaunch,
        transport: DriverTransport,
        manifest_text: &str,
        callbacks: DriverCallbacks,
        extra_env: &[(String, String)],
        mcp_flags: McpSessionFlags,
    ) -> Result<Self, CuaError> {
        Self::start_with_transport_phase_and_flags(
            launch,
            transport,
            manifest_text,
            callbacks,
            extra_env,
            None,
            mcp_flags,
        )
        .await
    }

    /// Start the driver with an optional immediate emergency-stop callback wired to the helper's
    /// fd 3 overlay/safety channel (`{"personStop": ...}`).
    pub async fn start_with_callbacks(
        launch: &DriverLaunch,
        manifest_text: &str,
        on_emergency_stop: Option<EmergencyStopCallback>,
    ) -> Result<Self, CuaError> {
        Self::start_with_driver_callbacks(
            launch,
            manifest_text,
            DriverCallbacks {
                on_emergency_stop,
                ..DriverCallbacks::default()
            },
        )
        .await
    }

    /// Start the driver with an optional emergency-stop callback and allowlisted display-mask
    /// environment entries (`CUA_DRIVER_ALLOWED_PIDS`, `CUA_DRIVER_EXCLUDED_BUNDLES`).
    pub async fn start_with_options(
        launch: &DriverLaunch,
        manifest_text: &str,
        on_emergency_stop: Option<EmergencyStopCallback>,
        extra_env: &[(String, String)],
    ) -> Result<Self, CuaError> {
        Self::start_with_driver_callbacks_and_options(
            launch,
            manifest_text,
            DriverCallbacks {
                on_emergency_stop,
                ..DriverCallbacks::default()
            },
            extra_env,
        )
        .await
    }

    /// Start the driver with fd 3 overlay/safety callbacks (`personStop`, `humanInput`, and
    /// overlay command `ack` tracking).
    pub async fn start_with_driver_callbacks(
        launch: &DriverLaunch,
        manifest_text: &str,
        callbacks: DriverCallbacks,
    ) -> Result<Self, CuaError> {
        Self::start_with_driver_callbacks_and_options(launch, manifest_text, callbacks, &[]).await
    }

    /// Start the driver with fd 3 overlay/safety callbacks and allowlisted display-mask
    /// environment entries (`CUA_DRIVER_ALLOWED_PIDS`, `CUA_DRIVER_EXCLUDED_BUNDLES`).
    ///
    /// Keeps `DriverTransport::McpStdio` by default for compatibility with existing engine callers;
    /// callers opting into direct embedded daemon transport pass [DriverTransport::EmbeddedDaemon]
    /// (or [DriverLaunch::default_transport]) to [CuaDriver::start_with_transport].
    pub async fn start_with_driver_callbacks_and_options(
        launch: &DriverLaunch,
        manifest_text: &str,
        callbacks: DriverCallbacks,
        extra_env: &[(String, String)],
    ) -> Result<Self, CuaError> {
        Self::start_with_transport(
            launch,
            DriverTransport::McpStdio,
            manifest_text,
            callbacks,
            extra_env,
        )
        .await
    }

    /// Start the driver over an explicit [DriverTransport] (`McpStdio` for macOS `.app` helpers or
    /// `EmbeddedDaemon` for direct Windows/Linux/unpackaged macOS launches).
    pub async fn start_with_transport(
        launch: &DriverLaunch,
        transport: DriverTransport,
        manifest_text: &str,
        callbacks: DriverCallbacks,
        extra_env: &[(String, String)],
    ) -> Result<Self, CuaError> {
        Self::start_with_transport_and_phase(
            launch,
            transport,
            manifest_text,
            callbacks,
            extra_env,
            None,
        )
        .await
    }

    /// Like [CuaDriver::start_with_transport], updating `phase` as startup progresses across
    /// `spawn` -> `endpoint_ready` -> `metadata` so external timeouts report the exact phase.
    pub async fn start_with_transport_and_phase(
        launch: &DriverLaunch,
        transport: DriverTransport,
        manifest_text: &str,
        callbacks: DriverCallbacks,
        extra_env: &[(String, String)],
        phase: Option<&StartupPhaseTracker>,
    ) -> Result<Self, CuaError> {
        Self::start_with_transport_phase_and_flags(
            launch,
            transport,
            manifest_text,
            callbacks,
            extra_env,
            phase,
            McpSessionFlags::default(),
        )
        .await
    }

    /// Like [CuaDriver::start_with_transport_and_phase], propagating `--compact` / `--read-only`
    /// flags into GOAT's helper and Rust dispatch enforcement across both transports.
    pub async fn start_with_transport_phase_and_flags(
        launch: &DriverLaunch,
        transport: DriverTransport,
        manifest_text: &str,
        callbacks: DriverCallbacks,
        extra_env: &[(String, String)],
        phase: Option<&StartupPhaseTracker>,
        mcp_flags: McpSessionFlags,
    ) -> Result<Self, CuaError> {
        if let Some(tracker) = phase {
            tracker.set(DriverStartupPhase::Spawn);
        }
        match transport {
            DriverTransport::McpStdio => {
                Self::start_mcp_stdio(
                    launch,
                    manifest_text,
                    callbacks,
                    extra_env,
                    phase,
                    mcp_flags,
                )
                .await
            }
            DriverTransport::EmbeddedDaemon => {
                Self::start_embedded_daemon(launch, manifest_text, extra_env, phase, mcp_flags)
                    .await
            }
        }
    }
}

impl CuaDriver {
    /// Starts a driver session multiplexed over a shared `GOAT Computer Use.app` service via
    /// `openSession` + per-session `"mcp"` and `"overlay"` Unix socket channels (`DF-106`),
    /// sharing one helper service process across concurrent sessions instead of spawning a new
    /// helper app per session.
    #[cfg(unix)]
    pub async fn start_shared_helper_session(
        launch: &DriverLaunch,
        manifest_text: &str,
        callbacks: DriverCallbacks,
        extra_env: &[(String, String)],
        manager: &crate::cua::helper::HelperServiceManager,
    ) -> Result<Self, CuaError> {
        Self::start_shared_helper_session_with_flags(
            launch,
            manifest_text,
            callbacks,
            extra_env,
            manager,
            McpSessionFlags::default(),
        )
        .await
    }

    /// Like [Self::start_shared_helper_session], propagating `--compact` / `--read-only` mode
    /// flags into `openSession` and enforcing them on every `CuaDriver` call.
    #[cfg(unix)]
    pub async fn start_shared_helper_session_with_flags(
        launch: &DriverLaunch,
        manifest_text: &str,
        callbacks: DriverCallbacks,
        extra_env: &[(String, String)],
        manager: &crate::cua::helper::HelperServiceManager,
        mcp_flags: McpSessionFlags,
    ) -> Result<Self, CuaError> {
        let Some(helper_app) = launch.helper.as_ref() else {
            return Err(CuaError::Start(
                "shared helper session requires a configured helper app".into(),
            ));
        };
        let (manifest_path, manifest_sha) = launch
            .write_capability_manifest(manifest_text)
            .map_err(|e| CuaError::Start(format!("writing the capability manifest: {e}")))?;
        let active_helper = ActiveHelperGuard::acquire(Some(helper_app));
        let lease = manager
            .open_agent_session_with_flags(helper_app, &manifest_path, extra_env, mcp_flags)
            .await
            .map_err(CuaError::Start)?;
        let descriptor = lease.descriptor().clone();
        let (mcp_stream, mcp_info) =
            crate::cua::helper::attach_session_channel(&descriptor, "mcp", Duration::from_secs(5))
                .await
                .map_err(CuaError::Start)?;

        let overlay_acks: PendingOverlayAcks = Default::default();
        let (overlay_tx, overlay_tasks) = match crate::cua::helper::attach_session_channel(
            &descriptor,
            "overlay",
            Duration::from_secs(2),
        )
        .await
        {
            Ok((overlay_stream, _)) => {
                attach_overlay_tokio_stream(overlay_stream, callbacks, &overlay_acks)
            }
            Err(err) => {
                tracing::debug!(
                    target: "goat2_host::cua::driver",
                    "shared helper session overlay attach skipped: {err}"
                );
                (None, OverlayTaskGuard(Vec::new()))
            }
        };

        let (read_half, write_half) = tokio::io::split(mcp_stream);
        let client = ().serve((read_half, write_half)).await.map_err(|e| {
            CuaError::Start(format!(
                "startup_phase=metadata: shared session MCP initialize failed: {e}"
            ))
        })?;
        let version = client
            .peer_info()
            .and_then(|info| info.server_info.as_ref().map(|i| i.version.clone()))
            .unwrap_or_default();
        let helper_hello = HelperHello {
            pid: mcp_info.service_pid,
            bundle_id: mcp_info
                .bundle_id
                .unwrap_or_else(|| descriptor.bundle_id.clone()),
            features: descriptor.features.clone(),
            accessibility: None,
            screen_recording: None,
            input_monitoring: None,
        };
        if let Err(why) = crate::cua::helper::require_goat2_helper_features(&helper_hello) {
            drop(overlay_tasks);
            let _ = client.cancel().await;
            lease.close().await;
            return Err(CuaError::Start(why));
        }

        let (abort_tx, abort_rx) = tokio::sync::watch::channel(false);
        let driver = Self {
            backend: DriverBackend::McpStdio(client),
            manifest: std::sync::Mutex::new(AppliedDriverManifest {
                text: manifest_text.to_owned(),
                sha256: manifest_sha,
            }),
            manifest_state_dir: Some(launch.state_dir.clone()),
            advertised_tool_params: tokio::sync::OnceCell::new(),
            ax_revision_reads: tokio::sync::OnceCell::new(),
            pid: mcp_info.driver_pid,
            version,
            helper: Some(helper_hello),
            abort_tx,
            abort_rx,
            #[cfg(not(target_os = "macos"))]
            transport_eof: None,
            overlay_tx,
            overlay_seq: std::sync::atomic::AtomicU64::new(0),
            overlay_acks,
            _overlay_tasks: overlay_tasks,
            _group: None,
            #[cfg(target_os = "macos")]
            child_lifecycle: None,
            #[cfg(windows)]
            win_lifecycle: None,
            _active_helper: Some(active_helper),
            shared_session: Some(lease),
            mcp_flags: std::sync::atomic::AtomicU8::new(mcp_flags.to_bits()),
            window_privacy: Default::default(),
            #[cfg(test)]
            in_memory_test_driver: false,
        };
        if driver.version != launch.expected_version() {
            let got = driver.version.clone();
            driver.shutdown().await;
            return Err(CuaError::Version { got });
        }
        Ok(driver)
    }
}
